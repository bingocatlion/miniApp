//! Withdraws an authored PLAIN message while retaining its timeline coordinates.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Text, Uuid};
use im_protocol::{
    protocol::{
        message_content, message_envelope, MessageAnnotations, MessageContent, RelationKind,
        StoredMessage,
    },
    wire2::retraction::withdrawn_envelope,
};
use prost::Message;

use super::{
    invalid, mutation, AuthSessionScope, EnvelopeStorageError, PlainBatch, PlainSendOutcome,
    PreparedMessage, Utc,
};

/// Selects the canonical delete-for-everyone relation, independently of its original media type.
pub(super) fn is_retract(message: &PreparedMessage) -> bool {
    message
        .envelope
        .relation
        .as_ref()
        .is_some_and(|relation| relation.kind == RelationKind::Delete as i32)
}

/// Accepts one reference-only delete intent without content or mention metadata.
pub(super) fn validate_content(content: &MessageContent) -> Result<(), EnvelopeStorageError> {
    if !matches!(content.kind, Some(message_content::Kind::Delete(_)))
        || !mutation::undecorated(content)
    {
        return Err(invalid("RETRACT_CONTENT_INVALID"));
    }
    Ok(())
}

/// Scrubs the original and detaches its file references before allocating the durable account updates.
pub(super) fn apply(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    operation_seq: i64,
    recipients: Vec<i64>,
) -> Result<PlainSendOutcome, EnvelopeStorageError> {
    let original = mutation::MutationTarget::load(tx, scope, batch, recipients)?;
    if original.retracted_at_conv_seq != 0 {
        return Err(invalid("MESSAGE_ALREADY_RETRACTED"));
    }
    if !matches!(
        original.envelope.payload,
        Some(message_envelope::Payload::Plain(_))
    ) {
        return Err(invalid("RETRACT_FORBIDDEN"));
    }
    let envelope = withdrawn_envelope(&original.envelope);
    super::reaction::clear(tx, scope, &batch.id, original.key.conv_seq)?;
    diesel::sql_query(
        "UPDATE ab_im.im_messages SET envelope=$5, retracted_at_conv_seq=$6,
             edited_content=NULL,edit_date_ms=0,edit_revision=0,
             attachment_id=NULL,forwarded_attachment_id=NULL, reply_count=0,as_of_conv_seq=0,reaction_as_of_conv_seq=0
         WHERE (tenant_id,app_id,conversation_id,conv_seq)=($1,$2,$3,$4)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(original.key.conv_seq)
    .bind::<Binary, _>(envelope.encode_to_vec())
    .bind::<BigInt, _>(operation_seq)
    .execute(tx)?;
    tracing::debug!(
        app_id = scope.app_id,
        operation_seq,
        readers = original.recipients.len(),
        "committing PLAIN withdrawal"
    );
    mutation::finish(
        tx,
        scope,
        batch,
        operation_seq,
        Utc::now().max(original.date),
        &original.recipients,
        |_| StoredMessage {
            key: Some(original.key.clone()),
            date_ms: original.date.timestamp_millis(),
            envelope: Some(envelope.clone()),
            annotations: Some(MessageAnnotations {
                retracted_at_conv_seq: operation_seq,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
}
