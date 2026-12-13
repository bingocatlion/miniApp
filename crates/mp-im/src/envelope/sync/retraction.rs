//! Redacts retained sends and edits before they can republish withdrawn content.

use std::collections::HashMap;

use diesel::sql_types::{Array, BigInt, Text, Uuid};
use diesel::{PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::{
    protocol::{uk_update, ConversationKind, MessageAnnotations, StoredMessage, UkUpdate},
    wire2::retraction::withdrawn_envelope,
};

use super::{AuthSessionScope, EnvelopeStorageError};

type OriginalKey = (String, i64, i64, i64);

#[derive(QueryableByName)]
struct WithdrawalRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = BigInt)]
    conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    sender_user_id: i64,
    #[diesel(sql_type = BigInt)]
    random_id: i64,
    #[diesel(sql_type = BigInt)]
    retracted_at_conv_seq: i64,
}

/// Checks all canonical keys in one bounded query within the authorized history snapshot.
pub(super) fn redact_retained_updates(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    updates: &mut [UkUpdate],
) -> Result<(), EnvelopeStorageError> {
    let mut keys = Vec::new();
    let (mut ids, mut sequences, mut authors, mut random_ids) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (index, update) in updates.iter().enumerate() {
        let Some(uk_update::Kind::UpdateMessage(update)) = update.kind.as_ref() else {
            continue;
        };
        let Some(key) = update.message.as_ref().and_then(original_key) else {
            continue;
        };
        ids.push(key.0.clone());
        sequences.push(key.1);
        authors.push(key.2);
        random_ids.push(key.3);
        keys.push((index, key));
    }
    if keys.is_empty() {
        return Ok(());
    }
    let positions: HashMap<OriginalKey, i64> = diesel::sql_query(
        "SELECT DISTINCT m.conversation_id,m.conv_seq,m.sender_user_id,m.random_id,m.retracted_at_conv_seq
         FROM unnest($3::text[],$4::bigint[],$5::bigint[],$6::bigint[]) AS requested(conversation,seq,author,random)
         JOIN ab_im.im_messages m
           ON (m.conversation_id,m.conv_seq,m.sender_user_id,m.random_id) =
              (requested.conversation,requested.seq,requested.author,requested.random)
         WHERE m.tenant_id=$1 AND m.app_id=$2 AND m.retracted_at_conv_seq>0",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Array<Text>, _>(ids)
    .bind::<Array<BigInt>, _>(sequences)
    .bind::<Array<BigInt>, _>(authors)
    .bind::<Array<BigInt>, _>(random_ids)
    .load::<WithdrawalRow>(tx)?
    .into_iter()
    .map(|row| ((row.conversation_id, row.conv_seq, row.sender_user_id, row.random_id), row.retracted_at_conv_seq))
    .collect();
    for (index, key) in keys {
        let Some(&position) = positions.get(&key) else {
            continue;
        };
        let Some(uk_update::Kind::UpdateMessage(update)) = updates[index].kind.as_mut() else {
            continue;
        };
        let Some(message) = update.message.as_mut() else {
            continue;
        };
        message.envelope = message.envelope.as_ref().map(withdrawn_envelope);
        message.mentioned = false;
        message.annotations = Some(MessageAnnotations {
            retracted_at_conv_seq: position,
            ..Default::default()
        });
    }
    Ok(())
}

/// Maps a canonical message's stored identity to a conversation key without deriving any authorization.
fn original_key(message: &StoredMessage) -> Option<OriginalKey> {
    let conversation = message.envelope.as_ref()?.conversation.as_ref()?;
    let key = message.key.as_ref()?;
    let id = match ConversationKind::try_from(conversation.kind).ok()? {
        ConversationKind::Dm => {
            super::super::send::dm_conversation_id(conversation.user_lo, conversation.user_hi)
        }
        ConversationKind::Chat => format!("chat:{}", conversation.id),
        _ => return None,
    };
    Some((id, key.conv_seq, key.author_user_id, key.random_id))
}
