//! Coordinates authorized S3 multipart PUTs with the attachment catalog and verification.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use im_protocol::{
    protocol::{
        FileConfirmMultipartRequest, FileEncryptTypeValue, FilePartInfo,
        FilePresignedMultipartInitRequest, FilePresignedMultipartInitResponse,
        FilePresignedMultipartRefreshRequest, FilePresignedMultipartRefreshResponse,
        FilePresignedPartUrl,
    },
    ProtocolError, ProtocolResult, RpcContext,
};

use super::super::{
    catalog::{self, invalid, DirectIntent, MultipartIntent, UploadIntent},
    error, negotiated_scope, scoped_request_id, storage_unavailable, valid_upload_names,
    AttachmentFileHost, ObjectKey,
};
use super::{
    check_bucket, internal,
    staging::{self, Session, UploadKey},
};
use crate::{
    envelope::EnvelopeStorageError,
    protocol::file_access::{ConfirmedFile, FileDirectMultipartUploadHost},
};

const PART_BYTES: i64 = 5 * 1024 * 1024;
const MAX_FILE_BYTES: i64 = 32 * 1024 * 1024;
const DEFAULT_TTL: u64 = 120;
const MAX_TTL: u64 = 300;

impl FileDirectMultipartUploadHost for AttachmentFileHost {
    /// Reserves the expected bytes and reuses the same storage upload on duplicate initialization.
    fn presign_multipart_init(
        &self,
        context: &RpcContext,
        request: FilePresignedMultipartInitRequest,
    ) -> ProtocolResult<FilePresignedMultipartInitResponse> {
        let scope = negotiated_scope(context)?;
        check_bucket(&request.bucket)?;
        if !(1..=MAX_FILE_BYTES).contains(&request.size) {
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
            .and_then(|digest| digest.try_into().ok())
            .ok_or_else(|| error(400, "ATTACHMENT_DIGEST_REQUIRED"))?;
        let md5 = request.md5.as_deref().map(str::to_ascii_lowercase);
        if md5.as_ref().is_some_and(|value| {
            value.len() != 32 || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(error(400, "ATTACHMENT_UPLOAD_INVALID"));
        }
        let reservation = catalog::reserve(
            &self.pool,
            &scope,
            &UploadIntent {
                request_id: scoped_request_id(&scope, &request.client_file_id),
                target,
                filename: &request.filename,
                mime: "application/octet-stream",
                size: request.size,
                fingerprint,
                multipart: Some(MultipartIntent {
                    md5: md5.as_deref(),
                }),
                direct: Some(DirectIntent { md5: None }),
            },
        )?;
        let file_id = reservation.id.to_string();
        let upload_id = reservation
            .upload_id
            .ok_or_else(storage_unavailable)?
            .to_string();
        let upload = UploadKey::parse(&file_id, &upload_id)?;
        let key = ObjectKey::for_actor(&scope, reservation.id);
        let total_parts = part_count(request.size);
        let part_urls =
            staging::with_upload(&self.pool, &scope, &upload, Some(true), |tx, session| {
                if session.aborted {
                    return Err(invalid("ATTACHMENT_UPLOAD_ABORTED"));
                }
                if session.ready {
                    return Ok(Vec::new());
                }
                let storage_id = match &session.s3_multipart_upload_id {
                    Some(id) => id.clone(),
                    None => {
                        let id = self.store.begin_multipart(key).map_err(storage_failure)?;
                        staging::record_storage_upload(tx, &scope, reservation.id, &id)?;
                        id
                    }
                };
                self.sign_parts(
                    key,
                    &session,
                    &storage_id,
                    1..=total_parts,
                    request.expires_in,
                )
            })?;
        tracing::debug!(
            app_id = scope.app_id,
            size = request.size,
            total_parts,
            "reserved direct multipart attachment"
        );
        Ok(FilePresignedMultipartInitResponse {
            file_id,
            upload_id,
            part_size: PART_BYTES as u64,
            total_parts,
            part_urls,
        })
    }

    /// Refreshes only the requested parts on the same scoped provider upload.
    fn presign_multipart_refresh(
        &self,
        context: &RpcContext,
        request: FilePresignedMultipartRefreshRequest,
    ) -> ProtocolResult<FilePresignedMultipartRefreshResponse> {
        let scope = negotiated_scope(context)?;
        check_bucket(&request.bucket)?;
        if request.expires_in == Some(0) {
            return Err(error(400, "ATTACHMENT_UPLOAD_INVALID"));
        }
        let upload = UploadKey::parse(&request.file_id, &request.upload_id)?;
        let mut numbers = request.part_numbers;
        let mut sorted = numbers.clone();
        sorted.sort_unstable();
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(error(400, "ATTACHMENT_PART_INVALID"));
        }
        let key = ObjectKey::for_actor(&scope, upload.id);
        let part_urls =
            staging::with_upload(&self.pool, &scope, &upload, Some(true), |_, session| {
                if session.aborted {
                    return Err(invalid("ATTACHMENT_UPLOAD_ABORTED"));
                }
                if session.ready {
                    return Err(invalid("ATTACHMENT_UPLOAD_COMPLETE"));
                }
                if numbers.is_empty() {
                    numbers.extend(1..=part_count(session.byte_size));
                }
                let storage_id = session
                    .s3_multipart_upload_id
                    .as_deref()
                    .ok_or_else(|| invalid("ATTACHMENT_UPLOAD_INCOMPLETE"))?;
                self.sign_parts(key, &session, storage_id, numbers, request.expires_in)
            })?;
        Ok(FilePresignedMultipartRefreshResponse {
            file_id: request.file_id,
            upload_id: request.upload_id,
            part_urls,
        })
    }

    /// Completes S3 parts, checks the staged full checksum, and confirms the immutable object.
    fn confirm_multipart(
        &self,
        context: &RpcContext,
        mut request: FileConfirmMultipartRequest,
    ) -> ProtocolResult<ConfirmedFile> {
        let scope = negotiated_scope(context)?;
        check_bucket(&request.bucket)?;
        if request.media_metadata.is_some() || request.media_relation.is_some() {
            return Err(error(400, "ATTACHMENT_UPLOAD_INVALID"));
        }
        let upload = UploadKey::parse(&request.file_id, &request.upload_id)?;
        request.parts.sort_unstable_by_key(|part| part.part_number);
        let key = ObjectKey::for_actor(&scope, upload.id);
        let mime = staging::with_upload(&self.pool, &scope, &upload, Some(true), |tx, session| {
            if session.aborted {
                return Err(invalid("ATTACHMENT_UPLOAD_ABORTED"));
            }
            validate_receipts(&request.parts, session.byte_size)?;
            let mime = if session.ready {
                session.mime_type
            } else {
                let storage_id = session
                    .s3_multipart_upload_id
                    .as_deref()
                    .ok_or_else(|| invalid("ATTACHMENT_UPLOAD_INCOMPLETE"))?;
                self.store
                    .complete_multipart(key, storage_id, &request.parts)
                    .map_err(storage_failure)?;
                let mime = self.promote_direct(
                    key,
                    session.byte_size,
                    &session.sha256,
                    session.md5.as_deref(),
                    None,
                )?;
                staging::confirm(tx, &scope, upload.id, mime)?;
                tracing::debug!(
                    app_id = scope.app_id,
                    parts = request.parts.len(),
                    "verified direct multipart attachment"
                );
                mime.to_owned()
            };
            Ok(mime)
        })?;
        let id = upload.id.to_string();
        Ok(ConfirmedFile {
            file_id: id.clone(),
            storage_path: id,
            verified_mime_type: Some(mime),
        })
    }
}

impl AttachmentFileHost {
    /// Binds the selected parts to the authorized staging key, byte sizes, and storage deadline.
    fn sign_parts(
        &self,
        key: ObjectKey,
        session: &Session,
        storage_id: &str,
        parts: impl IntoIterator<Item = i32>,
        expires_in: Option<u64>,
    ) -> Result<Vec<FilePresignedPartUrl>, EnvelopeStorageError> {
        let signed_at = SystemTime::now();
        let now = signed_at
            .duration_since(UNIX_EPOCH)
            .map_err(|_| internal("invalid signing clock"))?
            .as_secs() as i64;
        let remaining = session.expires_at - now - 5;
        if remaining <= 0 {
            return Err(invalid("ATTACHMENT_NOT_AVAILABLE"));
        }
        let ttl = expires_in
            .unwrap_or(DEFAULT_TTL)
            .min(MAX_TTL)
            .min(remaining as u64);
        parts
            .into_iter()
            .map(|number| {
                let size = part_size(session.byte_size, number)
                    .ok_or_else(|| invalid("ATTACHMENT_PART_INVALID"))?;
                let url = self
                    .store
                    .presign_part(
                        key,
                        storage_id,
                        number,
                        size,
                        signed_at,
                        Duration::from_secs(ttl),
                    )
                    .map_err(storage_failure)?;
                Ok(FilePresignedPartUrl {
                    part_number: number,
                    upload_url: url.into(),
                    expires_at: now + ttl as i64,
                })
            })
            .collect()
    }
}

/// Computes the number of parts after the attachment's total size has been bounded.
fn part_count(size: i64) -> i32 {
    ((size + PART_BYTES - 1) / PART_BYTES) as i32
}

/// Returns the exact byte length of an authorized part, including the shorter last part.
fn part_size(size: i64, number: i32) -> Option<i64> {
    (1..=part_count(size))
        .contains(&number)
        .then(|| (size - i64::from(number - 1) * PART_BYTES).min(PART_BYTES))
}

/// Enforces a complete ordered plan and bounds the XML payload before storage validates the ETags.
fn validate_receipts(parts: &[FilePartInfo], size: i64) -> Result<(), EnvelopeStorageError> {
    if parts.len() != part_count(size) as usize {
        return Err(invalid("ATTACHMENT_PARTS_INCOMPLETE"));
    }
    for (index, part) in parts.iter().enumerate() {
        let etag = part.etag.trim_matches('"');
        if part.part_number != index as i32 + 1
            || etag.is_empty()
            || etag.len() > 128
            || !etag.bytes().all(|byte| byte.is_ascii_graphic())
            || part
                .size
                .is_some_and(|expected| part_size(size, part.part_number) != Some(expected))
        {
            return Err(invalid("ATTACHMENT_PART_INVALID"));
        }
    }
    Ok(())
}

/// Preserves protocol validation errors without leaking provider diagnostics or URLs.
fn storage_failure(failure: ProtocolError) -> EnvelopeStorageError {
    match failure {
        ProtocolError::RpcError { code: 409, message } => invalid(&message),
        _ => internal("direct multipart storage request failed"),
    }
}
