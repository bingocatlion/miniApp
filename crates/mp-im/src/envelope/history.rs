//! Snapshot reads for the canonical PLAIN private timeline.

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Bool, Integer, Text, Timestamptz, Uuid};
use im_protocol::protocol::{MessageAnnotations, MessageEnvelope, MessageKey, StoredMessage};
use prost::Message;

use super::{send::dm_conversation_id, sync::with_envelope_scope, EnvelopeStorageError};
use crate::protocol::auth_scope::AuthSessionScope;

/// The position of one canonical conversation page, using full-width sequence numbers.
#[derive(Debug, Clone, Copy)]
pub enum EnvelopeHistoryPosition {
    Latest,
    Before(i64),
    After(i64),
    Around(i64),
}

/// A validated history query for one private peer in the authenticated host.
#[derive(Debug, Clone)]
pub struct EnvelopeHistoryQuery {
    pub scope: AuthSessionScope,
    pub peer_id: i64,
    pub position: EnvelopeHistoryPosition,
    pub limit: i64,
}

/// The canonical messages and conversation head captured in one read snapshot.
#[derive(Debug, Default)]
pub struct EnvelopeHistoryPage {
    pub top_conv_seq: i64,
    pub messages: Vec<StoredMessage>,
}

#[derive(QueryableByName)]
struct VisibleHead {
    #[diesel(sql_type = BigInt)]
    top_conv_seq: i64,
    #[diesel(sql_type = Bool)]
    plain: bool,
}

#[derive(QueryableByName)]
struct HistoryMessage {
    #[diesel(sql_type = BigInt)]
    conv_seq: i64,
    #[diesel(sql_type = Timestamptz)]
    date: DateTime<Utc>,
    #[diesel(sql_type = Binary)]
    envelope: Vec<u8>,
    #[diesel(sql_type = Integer)]
    reply_count: i32,
    #[diesel(sql_type = BigInt)]
    as_of_conv_seq: i64,
}

/// Captures the conversation head before reading the selected messages in the same snapshot.
pub fn read_page(
    conn: &mut PgConnection,
    query: &EnvelopeHistoryQuery,
) -> Result<EnvelopeHistoryPage, EnvelopeStorageError> {
    let scope = &query.scope;
    let conversation_id = dm_conversation_id(scope.user_id, query.peer_id);
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run(|conn| {
            with_envelope_scope(conn, scope, |tx| {
                let head = diesel::sql_query(
                    "SELECT c.top_conv_seq, c.policy = 1 AS plain
                       FROM ab_im.im_dialogs d
                       JOIN ab_im.im_conversations c USING (tenant_id, app_id, conversation_id)
                      WHERE d.tenant_id = $1 AND d.app_id = $2 AND d.conversation_id = $3
                        AND d.user_id = $4 AND $4 IN (c.user_lo, c.user_hi)",
                )
                .bind::<Uuid, _>(scope.tenant_id)
                .bind::<BigInt, _>(scope.app_id)
                .bind::<Text, _>(&conversation_id)
                .bind::<BigInt, _>(scope.user_id)
                .get_result::<VisibleHead>(tx)
                .optional()?;
                let Some(head) = head else {
                    return Ok(EnvelopeHistoryPage::default());
                };
                if !head.plain {
                    return Err(EnvelopeStorageError::Validation(
                        "IM_HISTORY_POLICY_UNSUPPORTED".into(),
                    ));
                }
                let rows = select_messages(tx, query, &conversation_id, head.top_conv_seq)?;
                let messages = rows
                    .into_iter()
                    .map(|row| {
                        project_stored_message(
                            &row.envelope,
                            row.conv_seq,
                            row.date.timestamp_millis(),
                            scope.user_id,
                            row.reply_count,
                            row.as_of_conv_seq,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(EnvelopeHistoryPage {
                    top_conv_seq: head.top_conv_seq,
                    messages,
                })
            })
        })
}

/// Selects the nearest page for each offset and normalizes the result to descending order.
fn select_messages(
    tx: &mut PgConnection,
    query: &EnvelopeHistoryQuery,
    conversation_id: &str,
    head: i64,
) -> QueryResult<Vec<HistoryMessage>> {
    use EnvelopeHistoryPosition::{After, Around, Before, Latest};
    let scope = &query.scope;
    match query.position {
        Latest => load_range(tx, scope, conversation_id, 0, head, query.limit, false),
        Before(seq) => load_range(
            tx,
            scope,
            conversation_id,
            0,
            head.min(seq - 1),
            query.limit,
            false,
        ),
        After(seq) => {
            let mut rows = load_range(tx, scope, conversation_id, seq, head, query.limit, true)?;
            rows.reverse();
            Ok(rows)
        }
        Around(seq) => {
            let following = query.limit / 2;
            let mut rows = load_range(tx, scope, conversation_id, seq, head, following, true)?;
            rows.reverse();
            rows.extend(load_range(
                tx,
                scope,
                conversation_id,
                0,
                head.min(seq),
                query.limit - following,
                false,
            )?);
            Ok(rows)
        }
    }
}

/// Reads a bounded primary-key range in its natural scan direction.
fn load_range(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    after: i64,
    through: i64,
    limit: i64,
    ascending: bool,
) -> QueryResult<Vec<HistoryMessage>> {
    if after >= through || limit == 0 {
        return Ok(Vec::new());
    }
    let order = if ascending { "ASC" } else { "DESC" };
    diesel::sql_query(format!(
        "SELECT conv_seq, date, envelope, reply_count, as_of_conv_seq FROM ab_im.im_messages
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3
            AND conv_seq > $4 AND conv_seq <= $5
          ORDER BY conv_seq {order}
          LIMIT $6"
    ))
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<BigInt, _>(after)
    .bind::<BigInt, _>(through)
    .bind::<BigInt, _>(limit)
    .load(tx)
}

/// Projects stored bytes into the reader's view for history and dialog snapshots.
pub(super) fn project_stored_message(
    data: &[u8],
    conv_seq: i64,
    date_ms: i64,
    reader_id: i64,
    reply_count: i32,
    as_of_conv_seq: i64,
) -> Result<StoredMessage, EnvelopeStorageError> {
    let envelope = MessageEnvelope::decode(data)
        .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))?;
    let out = envelope.sender_user_id == reader_id;
    Ok(StoredMessage {
        key: Some(MessageKey {
            conv_seq,
            author_user_id: envelope.sender_user_id,
            random_id: envelope.random_id,
        }),
        date_ms,
        out,
        mentioned: !out && envelope.mentioned_user_ids.contains(&reader_id),
        envelope: Some(envelope),
        annotations: (reply_count != 0 || as_of_conv_seq != 0).then_some(MessageAnnotations {
            reply_count,
            as_of_conv_seq,
            ..Default::default()
        }),
    })
}
