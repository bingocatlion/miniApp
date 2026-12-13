//! File references accepted by the negotiated PLAIN send transaction.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Text, Uuid as SqlUuid};
use im_protocol::protocol::{
    message_content, message_envelope, FileRef, MediaAttributes, MediaContent, MediaType,
    MessageEnvelope,
};
use uuid::Uuid;

use crate::protocol::auth_scope::AuthSessionScope;

use super::{sync::with_envelope_scope, EnvelopeStorageError};

/// Verified metadata for an attachment visible to the current IM reader.
#[derive(Debug, QueryableByName)]
pub struct ReadableAttachment {
    /// Object length after storage verification.
    #[diesel(sql_type = BigInt)]
    pub byte_size: i64,
    /// Media type verified by the file host.
    #[diesel(sql_type = Text)]
    pub mime_type: String,
    /// Safe display name for the file.
    #[diesel(sql_type = Text)]
    pub original_name: String,
    /// Digest of the committed object bytes.
    #[diesel(sql_type = Binary)]
    pub sha256: Vec<u8>,
}

/// Resolves a committed attachment within the current message visibility interval.
pub fn read_attachment(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
) -> Result<Option<ReadableAttachment>, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        let metadata = diesel::sql_query(include_str!("attachment/read.sql"))
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<SqlUuid, _>(id)
            .get_result(tx)
            .optional()?;
        Ok(metadata)
    })
}

/// Extracts the object identifier from the existing unencrypted media contract.
pub(super) fn object_id(media: &MediaContent) -> Result<Uuid, EnvelopeStorageError> {
    let Some(file) = media.file.as_ref() else {
        return Err(invalid("ENVELOPE_INVALID"));
    };
    if file.key.is_some()
        || file.expires_at_ms != 0
        || media.thumbnail.is_some()
        || media.geo.is_some()
        || media.contact.is_some()
        || media.custom.is_some()
    {
        return Err(invalid("ENVELOPE_INVALID"));
    }
    if media.caption.chars().count() > 1_024 {
        return Err(invalid("MESSAGE_TOO_LARGE"));
    }
    Uuid::parse_str(&file.file_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| invalid("ENVELOPE_INVALID"))
}

/// Returns the specific group permission for supported attachments from ChatBannedRights.
pub(super) fn group_send_restriction(kind: i32) -> Option<i64> {
    match MediaType::try_from(kind) {
        Ok(MediaType::Photo) => Some(1 << 19),
        Ok(MediaType::Video) => Some(1 << 20),
        Ok(MediaType::Audio) => Some(1 << 22),
        Ok(MediaType::File) => Some(1 << 24),
        _ => None,
    }
}

#[derive(QueryableByName)]
struct ConfirmedObject {
    #[diesel(sql_type = BigInt)]
    byte_size: i64,
    #[diesel(sql_type = Text)]
    mime_type: String,
    #[diesel(sql_type = Text)]
    original_name: String,
}

/// Holds an already committed attachment against cleanup during a verified forward.
pub(super) fn hold_committed(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    id: Uuid,
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query(
        "SELECT byte_size,mime_type,original_name FROM ab_im.im_attachment_objects
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND verified_at IS NOT NULL FOR SHARE",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<SqlUuid, _>(id)
    .get_result::<ConfirmedObject>(tx)
    .optional()?
    .ok_or_else(|| invalid("ATTACHMENT_NOT_AVAILABLE"))?;
    Ok(())
}

/// Locks the object against cleanup and writes the catalog metadata into the persisted envelope.
pub(super) fn bind_confirmed(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation: &str,
    id: Uuid,
    envelope: &mut MessageEnvelope,
) -> Result<(), EnvelopeStorageError> {
    let Some(message_envelope::Payload::Plain(content)) = &mut envelope.payload else {
        return Err(EnvelopeStorageError::Internal(
            "prepared attachment is not PLAIN".into(),
        ));
    };
    let Some(message_content::Kind::Media(media)) = &mut content.kind else {
        return Err(EnvelopeStorageError::Internal(
            "prepared attachment is not media".into(),
        ));
    };
    let object: ConfirmedObject = diesel::sql_query(
        "SELECT byte_size,mime_type,original_name FROM ab_im.im_attachment_objects
         WHERE tenant_id=$1 AND app_id=$2 AND conversation_id=$3 AND uploader_user_id=$4 AND id=$5
           AND verified_at IS NOT NULL AND stage_expires_at > clock_timestamp()
         FOR SHARE",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<SqlUuid, _>(id)
    .get_result(conn)
    .optional()?
    .ok_or_else(|| invalid("ATTACHMENT_NOT_AVAILABLE"))?;
    if !allows_inline_type(media.r#type, &object.mime_type) {
        return Err(invalid("CONTENT_KIND_FORBIDDEN"));
    }
    media.file = Some(FileRef {
        file_id: id.to_string(),
        size: object.byte_size,
        mime_type: object.mime_type,
        ..Default::default()
    });
    media.attributes = Some(MediaAttributes {
        file_name: object.original_name,
        ..Default::default()
    });
    Ok(())
}

/// Uses an explicit set of browser media types and permits every format as a downloadable file.
fn allows_inline_type(kind: i32, mime: &str) -> bool {
    match MediaType::try_from(kind) {
        Ok(MediaType::Photo) => {
            matches!(
                mime,
                "image/avif" | "image/gif" | "image/jpeg" | "image/png" | "image/webp"
            )
        }
        Ok(MediaType::Video) => matches!(
            mime,
            "video/mp4" | "video/ogg" | "video/quicktime" | "video/webm"
        ),
        Ok(MediaType::Audio) => matches!(
            mime,
            "audio/aac"
                | "audio/flac"
                | "audio/mp4"
                | "audio/mpeg"
                | "audio/ogg"
                | "audio/wav"
                | "audio/webm"
                | "audio/x-wav"
        ),
        Ok(MediaType::File) => true,
        _ => false,
    }
}

/// Returns an attachment error without rendering object or storage identifiers.
fn invalid(reason: &str) -> EnvelopeStorageError {
    EnvelopeStorageError::Validation(reason.to_owned())
}
