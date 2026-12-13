//! Resolves reference-only forwards within the canonical send transaction.

use std::borrow::Cow;

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use im_protocol::protocol::{
    message_content, message_entity, message_envelope, ForwardContent, ForwardOrigin,
    MessageContent, MessageEntity, MessageEnvelope, MessageKey,
};
use prost::Message;
use uuid::Uuid;

use super::{
    attachment, invalid, prepare_message, AuthSessionScope, EnvelopeStorageError, PlainTarget,
    PreparedMessage, MAX_PLAIN_CONTENT_BYTES,
};

/// Requires an exact source key and rejects client-supplied decoration on a reference.
pub(super) fn validate_input(
    scope: &AuthSessionScope,
    input: &ForwardContent,
    content: &MessageContent,
    reply: bool,
) -> Result<(), EnvelopeStorageError> {
    if reply
        || content.group_id != 0
        || content.noforwards
        || !content.mentioned_user_ids.is_empty()
        || !input
            .source
            .as_ref()
            .is_some_and(|key| key.conv_seq > 0 && key.author_user_id > 0 && key.random_id != 0)
    {
        return Err(invalid("FORWARD_INVALID"));
    }
    let from = input
        .from
        .as_ref()
        .ok_or_else(|| invalid("FORWARD_INVALID"))?;
    PlainTarget::resolve(scope, from).map_err(|_| invalid("FORWARD_SOURCE_UNAVAILABLE"))?;
    Ok(())
}

#[derive(QueryableByName)]
struct SourceRow {
    #[diesel(sql_type = Binary)]
    envelope: Vec<u8>,
    #[diesel(sql_type = Nullable<Binary>)]
    edited_content: Option<Vec<u8>>,
    #[diesel(sql_type = Timestamptz)]
    sent_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    attachment_id: Option<Uuid>,
    #[diesel(sql_type = Text)]
    author_name: String,
}

/// Loads the exact visible source after deduplication and applies the normal target content rules.
pub(super) fn resolve<'a>(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    destination: PlainTarget,
    request: &'a PreparedMessage,
) -> Result<Cow<'a, PreparedMessage>, EnvelopeStorageError> {
    let Some(message_envelope::Payload::Plain(body)) = request.envelope.payload.as_ref() else {
        return Ok(Cow::Borrowed(request));
    };
    let Some(message_content::Kind::Forward(input)) = body.kind.as_ref() else {
        return Ok(Cow::Borrowed(request));
    };
    let from = input
        .from
        .as_ref()
        .ok_or_else(|| invalid("FORWARD_INVALID"))?;
    let key = input
        .source
        .as_ref()
        .ok_or_else(|| invalid("FORWARD_INVALID"))?;
    let source_id = PlainTarget::resolve(scope, from)
        .map_err(|_| invalid("FORWARD_SOURCE_UNAVAILABLE"))?
        .id();
    let row = source_row(tx, scope, &source_id, key)?;
    let source = MessageEnvelope::decode(row.envelope.as_slice())
        .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))?;
    if source.conversation.as_ref() != Some(from)
        || source.random_id != key.random_id
        || source.sender_user_id != key.author_user_id
    {
        return Err(EnvelopeStorageError::Internal(
            "forward source envelope does not match stored key".into(),
        ));
    }
    let Some(message_envelope::Payload::Plain(mut content)) = source.payload else {
        return Err(invalid("FORWARD_SOURCE_UNAVAILABLE"));
    };
    if content.noforwards {
        return Err(invalid("FORWARD_FORBIDDEN"));
    }
    if let Some(edited) = row.edited_content.as_deref() {
        content.kind = MessageContent::decode(edited)
            .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))?
            .kind;
    }
    let prior = content.origin.take().filter(|origin| origin.attested);
    let origin = if input.drop_author {
        ForwardOrigin {
            attested: true,
            ..Default::default()
        }
    } else {
        prior.unwrap_or_else(|| ForwardOrigin {
            conversation: Some(from.clone()),
            source: Some(key.clone()),
            author_user_id: key.author_user_id,
            author_name: row.author_name,
            date_ms: row.sent_at.timestamp_millis(),
            attested: true,
        })
    };
    sanitize_content(&mut content, input.drop_caption)?;
    let mut envelope = request.envelope.clone();
    envelope.sender_kind = 0;
    envelope.relation = None;
    envelope.payload = Some(message_envelope::Payload::Plain(content));
    let members = match destination {
        PlainTarget::Private { lo, hi } => Some([lo, hi]),
        PlainTarget::Group(_) => None,
    };
    let mut result = prepare_message(scope, members, envelope)?;
    if result.attachment_id != row.attachment_id {
        return Err(invalid("ATTACHMENT_NOT_AVAILABLE"));
    }
    if let Some(id) = row.attachment_id {
        attachment::hold_committed(tx, scope, id)?;
    }
    if let Some(message_envelope::Payload::Plain(content)) = result.envelope.payload.as_mut() {
        content.origin = Some(origin);
        if content.encoded_len() > MAX_PLAIN_CONTENT_BYTES {
            return Err(invalid("MESSAGE_TOO_LARGE"));
        }
    }
    result.payload_sha256 = request.payload_sha256;
    result.forwarded = true;
    Ok(Cow::Owned(result))
}

/// Filters private reply data, album IDs and mention notifications from a new conversation.
fn sanitize_content(
    content: &mut MessageContent,
    drop_caption: bool,
) -> Result<(), EnvelopeStorageError> {
    content.group_id = 0;
    content.reply_quote = None;
    content.external_author = None;
    content.mentioned_user_ids.clear();
    let entities = match content.kind.as_mut() {
        Some(message_content::Kind::Text(text)) => &mut text.entities,
        Some(message_content::Kind::Media(media)) => {
            if drop_caption {
                media.caption.clear();
                media.caption_entities.clear();
            }
            &mut media.caption_entities
        }
        _ => return Err(invalid("FORWARD_FORBIDDEN")),
    };
    entities.retain(|entity: &MessageEntity| {
        !matches!(
            entity.kind.as_ref(),
            Some(message_entity::Kind::MessageEntityMentionName(_))
        )
    });
    Ok(())
}

/// Checks the source conversation and the original message coordinates in one scoped read.
fn source_row(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    source: &str,
    key: &MessageKey,
) -> Result<SourceRow, EnvelopeStorageError> {
    diesel::sql_query(include_str!("forward_source.sql"))
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Text, _>(source)
        .bind::<BigInt, _>(key.conv_seq)
        .bind::<BigInt, _>(key.author_user_id)
        .bind::<BigInt, _>(key.random_id)
        .get_result(tx)
        .optional()?
        .ok_or_else(|| invalid("FORWARD_SOURCE_UNAVAILABLE"))
}
