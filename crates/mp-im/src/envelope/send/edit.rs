//! Author-owned text edits committed with the original message and account positions.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Integer, Text, Uuid};
use im_protocol::protocol::{
    message_content, message_envelope, EditContent, MessageAnnotations, MessageContent,
    MessageEditRevision, RelationKind, StoredMessage,
};
use prost::Message;

use super::{
    invalid, mutation, AuthSessionScope, EnvelopeStorageError, PlainBatch, PlainSendOutcome,
    PreparedMessage, Utc, MAX_PLAIN_CONTENT_BYTES,
};

/// Routes only the canonical edit relation to the transaction that changes an existing row.
pub(super) fn is_edit(message: &PreparedMessage) -> bool {
    message
        .envelope
        .relation
        .as_ref()
        .is_some_and(|relation| relation.kind == RelationKind::Edit as i32)
}

/// Accepts a plain replacement body without permitting an edit to change message metadata.
pub(super) fn validate_content(
    input: &EditContent,
    wrapper: &MessageContent,
) -> Result<(), EnvelopeStorageError> {
    let replacement = input
        .content
        .as_deref()
        .ok_or_else(|| invalid("EDIT_CONTENT_INVALID"))?;
    let Some(message_content::Kind::Text(text)) = replacement.kind.as_ref() else {
        return Err(invalid("EDIT_CONTENT_INVALID"));
    };
    if text.text.trim().is_empty() {
        return Err(invalid("MESSAGE_EMPTY"));
    }
    if text.text.chars().count() > 4_096 {
        return Err(invalid("MESSAGE_TOO_LARGE"));
    }
    if !text.entities.is_empty()
        || !mutation::undecorated(wrapper)
        || !mutation::undecorated(replacement)
    {
        return Err(invalid("EDIT_CONTENT_INVALID"));
    }
    Ok(())
}

/// Writes the replacement, allocates its relation position and appends each visible reader's update.
pub(super) fn apply(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    operation_seq: i64,
    recipients: Vec<i64>,
) -> Result<PlainSendOutcome, EnvelopeStorageError> {
    let requested = &batch.messages[0].envelope;
    let Some(message_envelope::Payload::Plain(body)) = requested.payload.as_ref() else {
        return Err(invalid("EDIT_CONTENT_INVALID"));
    };
    let Some(message_content::Kind::Edit(edit)) = body.kind.as_ref() else {
        return Err(invalid("EDIT_CONTENT_INVALID"));
    };
    let original = mutation::MutationTarget::load(tx, scope, batch, recipients)?;
    if original.retracted_at_conv_seq != 0 {
        return Err(invalid("MESSAGE_NOT_FOUND"));
    }
    let Some(message_envelope::Payload::Plain(mut replacement)) = original.envelope.payload.clone()
    else {
        return Err(invalid("EDIT_FORBIDDEN"));
    };
    if !matches!(replacement.kind, Some(message_content::Kind::Text(_))) {
        return Err(invalid("EDIT_FORBIDDEN"));
    }
    replacement.kind = edit
        .content
        .as_deref()
        .and_then(|content| content.kind.clone());
    // Forward provenance remains server-attested on the original and is projected separately.
    replacement.origin = None;
    let encoded = replacement.encode_to_vec();
    if encoded.len() > MAX_PLAIN_CONTENT_BYTES {
        return Err(invalid("MESSAGE_TOO_LARGE"));
    }
    let revision = original
        .edit_revision
        .checked_add(1)
        .ok_or_else(|| EnvelopeStorageError::Internal("message revision exhausted".into()))?;
    let date = Utc::now().max(original.date);
    diesel::sql_query(
        "UPDATE ab_im.im_messages SET edited_content=$5,edit_date_ms=$6,edit_revision=$7,as_of_conv_seq=$8
         WHERE (tenant_id,app_id,conversation_id,conv_seq)=($1,$2,$3,$4)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(original.key.conv_seq)
    .bind::<Binary, _>(encoded)
    .bind::<BigInt, _>(date.timestamp_millis())
    .bind::<Integer, _>(revision)
    .bind::<BigInt, _>(operation_seq)
    .execute(tx)?;
    tracing::debug!(
        app_id = scope.app_id,
        revision,
        operation_seq,
        readers = original.recipients.len(),
        "committing PLAIN text revision"
    );
    mutation::finish(
        tx,
        scope,
        batch,
        operation_seq,
        date,
        &original.recipients,
        |_| StoredMessage {
            key: Some(original.key.clone()),
            date_ms: original.date.timestamp_millis(),
            envelope: Some(original.envelope.clone()),
            annotations: Some(MessageAnnotations {
                live_edit: Some(MessageEditRevision {
                    content: Some(replacement.clone()),
                    edit_date_ms: date.timestamp_millis(),
                    revision,
                    as_of_conv_seq: operation_seq,
                    reply_count: original.reply_count,
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
}
