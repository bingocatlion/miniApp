//! Expiring direct PUTs into staging and promotion of verified attachments.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use diesel::{
    sql_types::{BigInt, Binary, Bool, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use im_protocol::{
    protocol::{
        FileConfirmUploadRequest, FileEncryptTypeValue, FilePresignedUploadRequest,
        FilePresignedUploadResponse,
    },
    ProtocolError, ProtocolResult, RpcContext,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    envelope::{sync::with_envelope_scope, EnvelopeStorageError},
    protocol::file_access::{ConfirmedFile, FileDirectUploadHost},
};

use super::{
    catalog::{self, invalid, DirectIntent, UploadIntent},
    catalog_error, error, media_type, negotiated_scope, scoped_request_id, storage_unavailable,
    valid_upload_names, AttachmentFileHost, ObjectKey, PRIVATE_BUCKET,
};

const MAX_DIRECT_UPLOAD_BYTES: i64 = 32 * 1024 * 1024;
const DEFAULT_URL_TTL_SECONDS: u64 = 120;
const MAX_URL_TTL_SECONDS: u64 = 300;
const SIGNING_EXPIRY_MARGIN_SECONDS: i64 = 5;

#[derive(QueryableByName)]
struct DirectObject {
    #[diesel(sql_type = BigInt)]
    byte_size: i64,
    #[diesel(sql_type = Binary)]
    sha256: Vec<u8>,
    #[diesel(sql_type = Nullable<Text>)]
    direct_md5: Option<String>,
    #[diesel(sql_type = Bool)]
    ready: bool,
    #[diesel(sql_type = Text)]
    mime_type: String,
}

impl FileDirectUploadHost for AttachmentFileHost {
    /// Direct upload uses the same persisted catalog as message attachments.
    fn supports_persisted_files(&self) -> bool {
        true
    }

    /// Signs a short-lived PUT after reserving the uploader's conversation and expected bytes.
    fn presign_upload(
        &self,
        context: &RpcContext,
        request: FilePresignedUploadRequest,
    ) -> ProtocolResult<FilePresignedUploadResponse> {
        let scope = negotiated_scope(context)?;
        if request.bucket != PRIVATE_BUCKET {
            return Err(error(400, "ATTACHMENT_BUCKET_INVALID"));
        }
        if !(1..=MAX_DIRECT_UPLOAD_BYTES).contains(&request.size) {
            return Err(error(413, "ATTACHMENT_SIZE_INVALID"));
        }
        if request.expires_in == Some(0)
            || request.encryption_key.is_some()
            || request
                .encrypt_type
                .is_some_and(|kind| kind != FileEncryptTypeValue::FileEncryptTypeNone as i32)
            || request.media_metadata.is_some()
            || request.media_relation.is_some()
            || !valid_upload_names(&request.filename, &request.client_file_id)
        {
            return Err(error(400, "ATTACHMENT_UPLOAD_INVALID"));
        }
        let target = request
            .conversation
            .as_ref()
            .ok_or_else(|| error(400, "CONVERSATION_INVALID"))?;
        let fingerprint = request
            .sha256
            .as_deref()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| error(400, "ATTACHMENT_DIGEST_REQUIRED"))?;
        let md5 = request.md5.as_deref().map(str::to_ascii_lowercase);
        if md5.as_ref().is_some_and(|digest| {
            digest.len() != 32 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(error(400, "ATTACHMENT_UPLOAD_INVALID"));
        }
        let reserve = catalog::reserve(
            &self.pool,
            &scope,
            &UploadIntent {
                request_id: scoped_request_id(&scope, &request.client_file_id),
                target,
                filename: &request.filename,
                mime: "application/octet-stream",
                size: request.size,
                fingerprint,
                multipart: None,
                direct: Some(DirectIntent {
                    md5: md5.as_deref(),
                }),
            },
        )?;
        let signed_at = SystemTime::now();
        let now = signed_at
            .duration_since(UNIX_EPOCH)
            .map_err(|_| storage_unavailable())?
            .as_secs() as i64;
        let remaining = reserve.expires_at - now - SIGNING_EXPIRY_MARGIN_SECONDS;
        if remaining <= 0 {
            return Err(error(404, "ATTACHMENT_NOT_AVAILABLE"));
        }
        let ttl = request
            .expires_in
            .unwrap_or(DEFAULT_URL_TTL_SECONDS)
            .min(MAX_URL_TTL_SECONDS)
            .min(remaining as u64);
        let (url, required_headers) = self.store.presign_staging_put(
            ObjectKey::for_actor(&scope, reserve.id),
            request.size,
            &fingerprint,
            md5.as_deref(),
            signed_at,
            Duration::from_secs(ttl),
        )?;
        tracing::debug!(
            app_id = scope.app_id,
            size = request.size,
            ttl,
            "authorized direct attachment staging"
        );
        Ok(FilePresignedUploadResponse {
            file_id: reserve.id.to_string(),
            upload_url: url.into(),
            expires_at: now + ttl as i64,
            method: "PUT".into(),
            required_headers,
        })
    }

    /// Promotes only read-back, digest-checked bytes and makes that object eligible for message send.
    fn confirm_upload(
        &self,
        context: &RpcContext,
        request: FileConfirmUploadRequest,
    ) -> ProtocolResult<ConfirmedFile> {
        let scope = negotiated_scope(context)?;
        if request.bucket != PRIVATE_BUCKET {
            return Err(error(400, "ATTACHMENT_BUCKET_INVALID"));
        }
        if request.media_metadata.is_some() || request.media_relation.is_some() {
            return Err(error(400, "ATTACHMENT_UPLOAD_INVALID"));
        }
        let id =
            Uuid::parse_str(&request.file_id).map_err(|_| error(400, "ATTACHMENT_ID_INVALID"))?;
        let key = ObjectKey::for_actor(&scope, id);
        let mut conn = self.pool.get().map_err(|_| storage_unavailable())?;
        let mime = with_envelope_scope(&mut conn, &scope, |tx| {
            let staged = diesel::sql_query(
                "SELECT byte_size,expected_sha256::bytea AS sha256,direct_md5,
                        verified_at IS NOT NULL AS ready,mime_type
                 FROM ab_im.im_attachment_objects
                 WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND uploader_user_id=$4
                   AND direct_upload AND multipart_upload_id IS NULL
                   AND NOT direct_stage_reclaimed AND stage_expires_at>clock_timestamp()
                 FOR UPDATE",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<SqlUuid, _>(id)
            .bind::<BigInt, _>(scope.user_id)
            .get_result::<DirectObject>(tx)
            .optional()?
            .ok_or_else(|| invalid("ATTACHMENT_NOT_AVAILABLE"))?;
            if staged.ready {
                return Ok(staged.mime_type);
            }
            let mime = self.promote_direct(
                key,
                staged.byte_size,
                &staged.sha256,
                staged.direct_md5.as_deref(),
                request.etag.as_deref(),
            )?;
            let changed = diesel::sql_query(
                "UPDATE ab_im.im_attachment_objects
                 SET verified_at=statement_timestamp(),sha256=expected_sha256,mime_type=$4
                 WHERE tenant_id=$1 AND app_id=$2 AND id=$3
                   AND stage_expires_at>statement_timestamp()",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<SqlUuid, _>(id)
            .bind::<Text, _>(mime)
            .execute(tx)?;
            if changed == 1 {
                Ok(mime.to_owned())
            } else {
                Err(invalid("ATTACHMENT_NOT_AVAILABLE"))
            }
        })
        .map_err(catalog_error)?;
        tracing::debug!(
            app_id = scope.app_id,
            "confirmed verified direct attachment"
        );
        Ok(ConfirmedFile {
            file_id: id.to_string(),
            storage_path: id.to_string(),
            verified_mime_type: Some(mime),
        })
    }
}

impl AttachmentFileHost {
    /// Separates client-writable staging from the permanent immutable key used by messages.
    pub(super) fn promote_direct(
        &self,
        key: ObjectKey,
        byte_size: i64,
        sha256: &[u8],
        md5: Option<&str>,
        etag: Option<&str>,
    ) -> Result<&'static str, EnvelopeStorageError> {
        if !(1..=MAX_DIRECT_UPLOAD_BYTES).contains(&byte_size) {
            return Err(EnvelopeStorageError::Internal(
                "direct object size out of bounds".into(),
            ));
        }
        let size = byte_size as u64;
        let bytes = self
            .store
            .read_staging(key, size, etag)
            .map_err(|failure| match failure {
                ProtocolError::RpcError { code: 409, message } => invalid(&message),
                _ => EnvelopeStorageError::Internal("direct object readback failed".into()),
            })?;
        if Sha256::digest(&bytes).as_slice() != sha256
            || md5.is_some_and(|md5| md5 != format!("{:x}", md5::compute(&bytes)))
        {
            return Err(invalid("ATTACHMENT_DIGEST_MISMATCH"));
        }
        let mime = media_type(&bytes);
        self.store
            .put_if_absent(key, &bytes)
            .map_err(|_| EnvelopeStorageError::Internal("direct object promotion failed".into()))?;
        drop(bytes);
        let stored = self.store.read(key, size, None).map_err(|_| {
            EnvelopeStorageError::Internal("promoted direct object readback failed".into())
        })?;
        if Sha256::digest(stored).as_slice() != sha256 {
            return Err(EnvelopeStorageError::Internal(
                "promoted direct object digest differs".into(),
            ));
        }
        Ok(mime)
    }
}
