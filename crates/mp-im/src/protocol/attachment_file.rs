//! Scoped byte transfer for standalone IM attachments.

mod catalog;
mod direct;
mod multipart;
mod reclaim;
mod store;

use im_protocol::{
    attachment_media::standalone_attachment_mime as media_type,
    protocol::{FileEncryptTypeValue, FileStorageModeValue, FileUploadRequest},
    ProtocolError, ProtocolResult, RpcContext,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::envelope::{attachment::read_attachment, rpc::PgPool, EnvelopeStorageError};

use super::{
    auth_scope::{auth_session_scope_from_context, AuthSessionScope},
    file_transfer::{
        DownloadedFile, DownloadedRange, FileTransferActor, FileTransferHost, UploadedFile,
    },
};
use catalog::UploadIntent;
use store::{ObjectKey, S3Store};

/// Upper bound for one proxy upload or one range response on the Wire2 file connection.
pub const MAX_IN_BAND_ATTACHMENT_BYTES: usize = 256 * 1024;
const PRIVATE_BUCKET: &str = "private";

/// Provisioned private object store for the standalone gateway.
pub struct AttachmentS3Config {
    /// Path-style S3 endpoint.
    pub endpoint: String,
    /// Server-selected object bucket.
    pub bucket: String,
    /// S3 signing region.
    pub region: String,
    /// Storage service identity.
    pub access_key: String,
    /// Storage service signing material.
    pub secret_key: String,
}

/// Implements the existing file RPCs for negotiated standalone IM accounts.
pub struct AttachmentFileHost {
    pool: PgPool,
    store: S3Store,
}

impl AttachmentFileHost {
    /// Opens the configured blocking storage adapter before starting the gateway's async listener.
    pub fn new(pool: PgPool, config: AttachmentS3Config) -> Result<Self, String> {
        Ok(Self {
            pool,
            store: S3Store::new(config)?,
        })
    }
}

impl FileTransferHost for AttachmentFileHost {
    /// Uses only the verified identity of the negotiated Wire2 request.
    fn resolve_actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor> {
        let scope = negotiated_scope(context)?;
        Ok(FileTransferActor {
            tenant_id: scope.tenant_id,
            user_id: scope.user_id,
        })
    }

    /// Reserves an object, writes it privately, verifies its stored bytes and confirms the receipt.
    fn upload(
        &self,
        context: &RpcContext,
        _actor: FileTransferActor,
        request: FileUploadRequest,
    ) -> ProtocolResult<UploadedFile> {
        let scope = negotiated_scope(context)?;
        let intent = upload_intent(&scope, &request)?;
        let md5 = format!("{:x}", md5::compute(&request.data));
        if request
            .md5
            .as_ref()
            .is_some_and(|expected| !expected.eq_ignore_ascii_case(&md5))
        {
            return Err(error(400, "ATTACHMENT_MD5_MISMATCH"));
        }
        let id = catalog::reserve(&self.pool, &scope, &intent)?.id;
        let key = ObjectKey::for_actor(&scope, id);
        let mime = catalog::materialize(&self.pool, &scope, id, &intent, || {
            self.store.put_if_absent(key, &request.data)?;
            let stored = self.store.read(key, intent.size as u64, None)?;
            if Sha256::digest(stored).as_slice() == intent.fingerprint {
                Ok(())
            } else {
                Err(storage_unavailable())
            }
        })?;
        tracing::debug!(
            app_id = scope.app_id,
            size = intent.size,
            "confirmed IM attachment upload"
        );
        let id = id.to_string();
        Ok(UploadedFile {
            file_id: id.clone(),
            storage_path: id,
            file_size: intent.size,
            md5,
            download_url: None,
            storage_mode: FileStorageModeValue::FileStorageModeProxyS3,
            media: Default::default(),
            verified_mime_type: Some(mime),
        })
    }

    /// Resolves the committed message authorization before contacting object storage.
    fn download(
        &self,
        context: &RpcContext,
        _actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        range: Option<(i64, i64)>,
    ) -> ProtocolResult<DownloadedFile> {
        let scope = negotiated_scope(context)?;
        if bucket != PRIVATE_BUCKET {
            return Err(error(400, "ATTACHMENT_BUCKET_INVALID"));
        }
        let id = Uuid::parse_str(file_id).map_err(|_| error(400, "ATTACHMENT_ID_INVALID"))?;
        let mut conn = self.pool.get().map_err(|_| storage_unavailable())?;
        let metadata = read_attachment(&mut conn, &scope, id)
            .map_err(catalog_error)?
            .ok_or_else(|| error(404, "ATTACHMENT_NOT_AVAILABLE"))?;
        drop(conn);
        let object_size = u64::try_from(metadata.byte_size).map_err(|_| storage_unavailable())?;
        let range = download_range(range, object_size)?;
        let key = ObjectKey::for_actor(&scope, id);
        let data = self.store.read(key, object_size, range.as_ref())?;
        if range.is_none() && Sha256::digest(&data).as_slice() != metadata.sha256 {
            return Err(storage_unavailable());
        }
        tracing::debug!(
            app_id = scope.app_id,
            size = data.len(),
            partial = range.is_some(),
            "read committed IM attachment"
        );
        Ok(DownloadedFile {
            data,
            range,
            content_type: Some(metadata.mime_type),
            media: Default::default(),
        })
    }
}

/// Rejects compatibility sessions before selecting the standalone file catalog.
fn negotiated_scope(context: &RpcContext) -> ProtocolResult<AuthSessionScope> {
    if !context.message_envelope_v2() {
        return Err(error(403, "ATTACHMENT_REQUIRES_ENVELOPE_V2"));
    }
    auth_session_scope_from_context(context)
}

/// Validates the upload shape, derives its unguessable scoped retry ID and identifies safe media.
fn upload_intent<'a>(
    scope: &AuthSessionScope,
    request: &'a FileUploadRequest,
) -> ProtocolResult<UploadIntent<'a>> {
    if request.bucket != PRIVATE_BUCKET {
        return Err(error(400, "ATTACHMENT_BUCKET_INVALID"));
    }
    if request.data.is_empty() || request.data.len() > MAX_IN_BAND_ATTACHMENT_BYTES {
        return Err(error(413, "ATTACHMENT_SIZE_INVALID"));
    }
    if request.encryption_key.is_some()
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
    Ok(UploadIntent {
        request_id: scoped_request_id(scope, &request.client_file_id),
        target,
        filename: &request.filename,
        mime: media_type(&request.data),
        size: request.data.len() as i64,
        fingerprint: Sha256::digest(&request.data).into(),
        multipart: None,
        direct: None,
    })
}

/// Validates that the display name and retry key meet the attachment contract.
fn valid_upload_names(filename: &str, client_file_id: &str) -> bool {
    (1..=255).contains(&filename.chars().count())
        && !filename
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
        && (1..=128).contains(&client_file_id.len())
        && client_file_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Derives the same tenant-, app- and actor-scoped retry key for all proxy upload modes.
fn scoped_request_id(scope: &AuthSessionScope, client_file_id: &str) -> Uuid {
    let mut identity = Sha256::new();
    identity.update(b"standalone-im-attachment-v1\0");
    identity.update(scope.tenant_id.as_bytes());
    identity.update(scope.app_id.to_be_bytes());
    identity.update(scope.user_id.to_be_bytes());
    identity.update(client_file_id.as_bytes());
    let mut uuid_bytes = [0; 16];
    uuid_bytes.copy_from_slice(&identity.finalize()[..16]);
    uuid::Builder::from_custom_bytes(uuid_bytes).into_uuid()
}

/// Validates an inclusive range and keeps every response within the in-band transport cap.
fn download_range(
    request: Option<(i64, i64)>,
    size: u64,
) -> ProtocolResult<Option<DownloadedRange>> {
    let Some((start, end)) = request else {
        if size > MAX_IN_BAND_ATTACHMENT_BYTES as u64 {
            return Err(error(416, "ATTACHMENT_RANGE_REQUIRED"));
        }
        return Ok(None);
    };
    if start < 0 || end < start || start as u64 >= size {
        return Err(error(416, "ATTACHMENT_RANGE_INVALID"));
    }
    let start = start as u64;
    let end = (end as u64).min(size - 1);
    if end - start + 1 > MAX_IN_BAND_ATTACHMENT_BYTES as u64 {
        return Err(error(416, "ATTACHMENT_RANGE_INVALID"));
    }
    Ok(Some(DownloadedRange {
        start,
        end,
        total_size: size,
    }))
}

/// Maps catalog policy failures to the same public error without rendering private DB state.
fn catalog_error(failure: EnvelopeStorageError) -> ProtocolError {
    if let EnvelopeStorageError::Validation(reason) = failure {
        return match reason.as_str() {
            "ATTACHMENT_UPLOAD_CONFLICT" => error(409, "ATTACHMENT_UPLOAD_CONFLICT"),
            "ATTACHMENT_UPLOAD_ABORTED" => error(409, "ATTACHMENT_UPLOAD_ABORTED"),
            "ATTACHMENT_UPLOAD_COMPLETE" => error(409, "ATTACHMENT_UPLOAD_COMPLETE"),
            "ATTACHMENT_PART_CONFLICT" => error(409, "ATTACHMENT_PART_CONFLICT"),
            "ATTACHMENT_PARTS_INCOMPLETE" => error(409, "ATTACHMENT_PARTS_INCOMPLETE"),
            "ATTACHMENT_PART_INVALID" => error(400, "ATTACHMENT_PART_INVALID"),
            "ATTACHMENT_UPLOAD_INCOMPLETE" => error(409, "ATTACHMENT_UPLOAD_INCOMPLETE"),
            "ATTACHMENT_ETAG_MISMATCH" => error(409, "ATTACHMENT_ETAG_MISMATCH"),
            "ATTACHMENT_DIGEST_MISMATCH" => error(422, "ATTACHMENT_DIGEST_MISMATCH"),
            "CONVERSATION_INVALID" => error(400, "CONVERSATION_INVALID"),
            "CONVERSATION_NOT_ALLOWED" => error(403, "CONVERSATION_NOT_ALLOWED"),
            "GROUP_SEND_FORBIDDEN" => error(403, "GROUP_SEND_FORBIDDEN"),
            _ => error(404, "ATTACHMENT_NOT_AVAILABLE"),
        };
    }
    storage_unavailable()
}

/// Produces a retriable storage failure without external URLs or credentials.
fn storage_unavailable() -> ProtocolError {
    error(503, "ATTACHMENT_STORAGE_UNAVAILABLE")
}

/// Creates a bounded error for the existing RPC envelope.
fn error(code: i32, message: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}
