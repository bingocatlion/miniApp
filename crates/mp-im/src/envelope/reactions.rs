//! Projects durable reactions for authorized history rows without exposing another reader's selections.

use std::collections::HashMap;

use diesel::{
    prelude::*,
    sql_types::{Array, BigInt, Integer, Nullable, Text, Uuid},
};
use im_protocol::protocol::{MessageReactionRevision, ReactionSummary};

use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;

#[derive(QueryableByName)]
struct SummaryRow {
    #[diesel(sql_type = BigInt)]
    conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    as_of: i64,
    #[diesel(sql_type = Nullable<Text>)]
    emoji: Option<String>,
    #[diesel(sql_type = Integer)]
    count: i32,
    #[diesel(sql_type = Array<BigInt>)]
    recent: Vec<i64>,
    #[diesel(sql_type = Array<BigInt>)]
    chosen_by: Vec<i64>,
}

/// Contains aggregate selections for an already authorized partition and requested viewers.
pub(super) struct Revision {
    as_of: i64,
    counts: Vec<SummaryRow>,
}

impl Revision {
    /// Uses the server-authorized recipient ID to set the reader's chosen flag.
    pub(super) fn for_reader(&self, reader: i64) -> MessageReactionRevision {
        MessageReactionRevision {
            as_of_conv_seq: self.as_of,
            results: self
                .counts
                .iter()
                .filter_map(|row| {
                    Some(ReactionSummary {
                        emoji: row.emoji.clone()?,
                        count: row.count,
                        chosen: row.chosen_by.contains(&reader),
                        recent_user_ids: row.recent.clone(),
                    })
                })
                .collect(),
        }
    }
}

/// Loads only an authorized page or mutation target. One aggregate serves all requested readers.
pub(super) fn revisions(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    sequences: Vec<i64>,
    readers: &[i64],
) -> Result<HashMap<i64, Revision>, EnvelopeStorageError> {
    if sequences.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = diesel::sql_query(
        "SELECT m.conv_seq,m.reaction_as_of_conv_seq AS as_of,r.emoji,
                count(r.user_id)::integer AS count,
                (coalesce(array_agg(r.user_id ORDER BY r.applied_conv_seq DESC)
                    FILTER (WHERE r.user_id IS NOT NULL),'{}'::bigint[]))[1:3] AS recent,
                coalesce(array_agg(r.user_id) FILTER (WHERE r.user_id=ANY($5)),'{}'::bigint[]) AS chosen_by
           FROM ab_im.im_messages m
           LEFT JOIN ab_im.im_message_reactions r USING (tenant_id,app_id,conversation_id,conv_seq)
          WHERE m.tenant_id=$1 AND m.app_id=$2 AND m.conversation_id=$3 AND m.conv_seq=ANY($4)
            AND m.retracted_at_conv_seq=0 AND m.reaction_as_of_conv_seq>0
          GROUP BY m.conv_seq,m.reaction_as_of_conv_seq,r.emoji
          ORDER BY m.conv_seq,r.emoji COLLATE \"C\"",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<Array<BigInt>, _>(sequences)
    .bind::<Array<BigInt>, _>(readers)
    .load::<SummaryRow>(tx)?;
    let mut revisions = HashMap::new();
    for row in rows {
        revisions
            .entry(row.conv_seq)
            .or_insert_with(|| Revision {
                as_of: row.as_of,
                counts: Vec::new(),
            })
            .counts
            .push(row);
    }
    Ok(revisions)
}
