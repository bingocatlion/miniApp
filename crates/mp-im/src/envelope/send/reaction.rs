//! Validates explicit selections on an existing PLAIN message.

use diesel::{
    prelude::*,
    sql_types::{BigInt, Text, Uuid},
};
use im_protocol::{
    protocol::{
        message_content, message_envelope, MessageAnnotations, MessageContent, RelationKind,
        StoredMessage,
    },
    wire2::reactions::supports_emoji,
};

use super::{
    invalid, mutation, AuthSessionScope, EnvelopeStorageError, PlainBatch, PlainSendOutcome,
    PreparedMessage, Utc,
};
use crate::envelope::reactions;

/// Routes an add or remove intent to the message reaction transaction.
pub(super) fn is_reaction(message: &PreparedMessage) -> bool {
    message
        .envelope
        .relation
        .as_ref()
        .is_some_and(|relation| relation.kind == RelationKind::Reaction as i32)
}

/// Limits selections to the standard palette and rejects unrelated content metadata.
pub(super) fn validate_content(content: &MessageContent) -> Result<(), EnvelopeStorageError> {
    if matches!(content.kind.as_ref(), Some(message_content::Kind::Reaction(reaction)) if supports_emoji(&reaction.emoji))
        && mutation::undecorated(content)
    {
        return Ok(());
    }
    Err(invalid("REACTION_CONTENT_INVALID"))
}

/// Persists one selection and its account projections under the locked conversation.
pub(super) fn apply(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    operation_seq: i64,
    recipients: Vec<i64>,
) -> Result<PlainSendOutcome, EnvelopeStorageError> {
    let payload = batch.messages[0].envelope.payload.as_ref();
    let Some(message_envelope::Payload::Plain(content)) = payload else {
        return Err(invalid("REACTION_CONTENT_INVALID"));
    };
    let Some(message_content::Kind::Reaction(selection)) = content.kind.as_ref() else {
        return Err(invalid("REACTION_CONTENT_INVALID"));
    };
    let original = mutation::MutationTarget::load(tx, scope, batch, recipients)?;
    if original.retracted_at_conv_seq != 0
        || !matches!(
            original.envelope.payload,
            Some(message_envelope::Payload::Plain(_))
        )
    {
        return Err(invalid("MESSAGE_NOT_FOUND"));
    }
    let live_edit = original.live_edit()?;
    let position = original.key.conv_seq;
    if selection.remove {
        diesel::sql_query(
            "DELETE FROM ab_im.im_message_reactions
             WHERE (tenant_id,app_id,conversation_id,conv_seq,user_id,emoji)=($1,$2,$3,$4,$5,$6)",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<Text, _>(&batch.id)
        .bind::<BigInt, _>(position)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Text, _>(&selection.emoji)
        .execute(tx)?;
    } else {
        diesel::sql_query(
            "INSERT INTO ab_im.im_message_reactions
             (tenant_id,app_id,conversation_id,conv_seq,user_id,emoji,applied_conv_seq)
             VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<Text, _>(&batch.id)
        .bind::<BigInt, _>(position)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Text, _>(&selection.emoji)
        .bind::<BigInt, _>(operation_seq)
        .execute(tx)?;
    }
    diesel::sql_query(
        "UPDATE ab_im.im_messages SET reaction_as_of_conv_seq=$5
         WHERE (tenant_id,app_id,conversation_id,conv_seq)=($1,$2,$3,$4)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(position)
    .bind::<BigInt, _>(operation_seq)
    .execute(tx)?;
    let snapshot =
        reactions::revisions(tx, scope, &batch.id, vec![position], &original.recipients)?
            .remove(&position)
            .ok_or_else(|| EnvelopeStorageError::Internal("reaction snapshot missing".into()))?;
    tracing::debug!(
        app_id = scope.app_id,
        operation_seq,
        readers = original.recipients.len(),
        "committing PLAIN reaction revision"
    );
    mutation::finish(
        tx,
        scope,
        batch,
        operation_seq,
        Utc::now().max(original.date),
        &original.recipients,
        |reader| StoredMessage {
            key: Some(original.key.clone()),
            date_ms: original.date.timestamp_millis(),
            envelope: Some(original.envelope.clone()),
            annotations: Some(MessageAnnotations {
                live_edit: live_edit.clone(),
                reaction_revision: Some(snapshot.for_reader(reader)),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
}

/// Removes the actor selections together with the original body during withdrawal.
pub(super) fn clear(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    sequence: i64,
) -> QueryResult<usize> {
    diesel::sql_query(
        "DELETE FROM ab_im.im_message_reactions WHERE (tenant_id,app_id,conversation_id,conv_seq)=($1,$2,$3,$4)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<BigInt, _>(sequence)
    .execute(tx)
}
