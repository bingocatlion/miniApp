//! Authenticated multipart uploads over the shared file RPCs.

mod presigned;
mod staging;

use im_protocol::{
    protocol::{
        FileEncryptTypeValue, FileMultipartAbortRequest, FileMultipartCompleteRequest,
        FileMultipartInitRequest, FileMultipartUploadPartRequest, FilePartInfo,
        FileStorageModeValue,
    },
    ProtocolResult, RpcContext,
};
use sha2::{Digest, Sha256};

use super::{
    catalog::{self, invalid, MultipartIntent, UploadIntent},
    error, media_type, negotiated_scope, scoped_request_id, storage_unavailable,
    valid_upload_names, AttachmentFileHost, ObjectKey, MAX_IN_BAND_ATTACHMENT_BYTES,
    PRIVATE_BUCKET,
};
use crate::{
    envelope::EnvelopeStorageError,
    protocol::file_multipart::{
        CompletedMultipartUpload, MultipartUploadHost, MultipartUploadSession,
    },
};
use staging::{Part, UploadKey};

const PART_BYTES: usize = MAX_IN_BAND_ATTACHMENT_BYTES;
const MAX_PROXY_BYTES: i64 = 32 * 1024 * 1024;
const STORAGE_MODE: FileStorageModeValue = FileStorageModeValue::FileStorageModeProxyS3;

impl MultipartUploadHost for AttachmentFileHost {
    /// Reserves an immutable upload intent and returns the same chunk plan on retry.
    fn initialize(
        &self,
        context: &RpcContext,
        request: FileMultipartInitRequest,
    ) -> ProtocolResult<MultipartUploadSession> {
        let scope = negotiated_scope(context)?;
        check_bucket(&request.bucket)?;
        if !(1..=MAX_PROXY_BYTES).contains(&request.size) {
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
        let intent = UploadIntent {
            request_id: scoped_request_id(&scope, &request.client_file_id),
            target,
            filename: &request.filename,
            mime: "application/octet-stream",
            size: request.size,
            fingerprint,
            multipart: Some(MultipartIntent {
                md5: md5.as_deref(),
            }),
            direct: None,
        };
        let reserved = catalog::reserve(&self.pool, &scope, &intent)?;
        let upload_id = reserved.upload_id.ok_or_else(storage_unavailable)?;
        tracing::debug!(
            app_id = scope.app_id,
            size = request.size,
            "reserved multipart attachment"
        );
        Ok(MultipartUploadSession {
            file_id: reserved.id.to_string(),
            upload_id: upload_id.to_string(),
            part_size: PART_BYTES as u64,
            total_parts: part_count(request.size),
            storage_mode: STORAGE_MODE,
            media_relation: None,
        })
    }

    /// Stages exactly one planned chunk, accepting repeat submissions with the same bytes.
    fn upload_part(
        &self,
        context: &RpcContext,
        request: FileMultipartUploadPartRequest,
    ) -> ProtocolResult<FilePartInfo> {
        let scope = negotiated_scope(context)?;
        let upload = UploadKey::parse(&request.file_id, &request.upload_id)?;
        staging::with_upload(&self.pool, &scope, &upload, Some(false), |tx, session| {
            if session.aborted {
                return Err(invalid("ATTACHMENT_UPLOAD_ABORTED"));
            }
            let number = request.part_number;
            let total_parts = part_count(session.byte_size);
            if !(1..=total_parts).contains(&number) {
                return Err(invalid("ATTACHMENT_PART_INVALID"));
            }
            let size = if number == total_parts {
                session.byte_size - i64::from(total_parts - 1) * PART_BYTES as i64
            } else {
                PART_BYTES as i64
            };
            if request.part_data.len() as i64 != size {
                return Err(invalid("ATTACHMENT_PART_INVALID"));
            }
            let fingerprint: [u8; 32] = Sha256::digest(&request.part_data).into();
            if let Some(existing) = staging::get_part(tx, &scope, upload.id, number)? {
                if existing.sha256.as_slice() != fingerprint {
                    return Err(invalid("ATTACHMENT_PART_CONFLICT"));
                }
            } else {
                if session.ready {
                    return Err(invalid("ATTACHMENT_UPLOAD_COMPLETE"));
                }
                staging::insert_part(
                    tx,
                    &scope,
                    upload.id,
                    number,
                    &request.part_data,
                    &fingerprint,
                )?;
            }
            tracing::debug!(
                app_id = scope.app_id,
                number,
                size,
                "staged multipart attachment chunk"
            );
            Ok(FilePartInfo {
                part_number: number,
                etag: hex::encode(fingerprint),
                size: Some(size),
            })
        })
    }

    /// Checks all receipts, writes and verifies the assembled object, then confirms the catalog.
    fn complete(
        &self,
        context: &RpcContext,
        mut request: FileMultipartCompleteRequest,
    ) -> ProtocolResult<CompletedMultipartUpload> {
        let scope = negotiated_scope(context)?;
        check_bucket(&request.bucket)?;
        let upload = UploadKey::parse(&request.file_id, &request.upload_id)?;
        request.parts.sort_unstable_by_key(|part| part.part_number);
        staging::with_upload(&self.pool, &scope, &upload, Some(false), |tx, session| {
            if session.aborted {
                return Err(invalid("ATTACHMENT_UPLOAD_ABORTED"));
            }
            let total_parts = part_count(session.byte_size) as usize;
            if request.parts.len() != total_parts {
                return Err(invalid("ATTACHMENT_PARTS_INCOMPLETE"));
            }
            let stored = staging::get_parts(tx, &scope, upload.id)?;
            check_receipts(&request.parts, &stored)?;
            let mime = if session.ready {
                session.mime_type
            } else {
                let mut bytes = Vec::with_capacity(session.byte_size as usize);
                for part in stored {
                    let data = part
                        .part_data
                        .ok_or_else(|| internal("missing staged part data"))?;
                    bytes.extend(data);
                }
                let fingerprint = Sha256::digest(&bytes);
                if bytes.len() != session.byte_size as usize
                    || fingerprint.as_slice() != session.sha256
                    || session
                        .md5
                        .as_ref()
                        .is_some_and(|md5| *md5 != format!("{:x}", md5::compute(&bytes)))
                {
                    return Err(invalid("ATTACHMENT_DIGEST_MISMATCH"));
                }
                let mime = media_type(&bytes);
                let key = ObjectKey::for_actor(&scope, upload.id);
                self.store
                    .put_if_absent(key, &bytes)
                    .map_err(|_| internal("multipart object write failed"))?;
                drop(bytes);
                let verified = self
                    .store
                    .read(key, session.byte_size as u64, None)
                    .map_err(|_| internal("multipart object readback failed"))?;
                if Sha256::digest(verified) != fingerprint {
                    return Err(internal("multipart object verification failed"));
                }
                staging::confirm(tx, &scope, upload.id, mime)?;
                mime.to_owned()
            };
            tracing::debug!(
                app_id = scope.app_id,
                size = session.byte_size,
                "confirmed multipart attachment"
            );
            Ok(CompletedMultipartUpload {
                file_id: upload.id.to_string(),
                storage_path: upload.id.to_string(),
                storage_mode: STORAGE_MODE,
                verified_mime_type: Some(mime),
            })
        })
    }

    /// Cancels an unfinished upload and releases its staging bytes in the same database transaction.
    fn abort(
        &self,
        context: &RpcContext,
        request: FileMultipartAbortRequest,
    ) -> ProtocolResult<()> {
        let scope = negotiated_scope(context)?;
        check_bucket(&request.bucket)?;
        let upload = UploadKey::parse(&request.file_id, &request.upload_id)?;
        staging::with_upload(&self.pool, &scope, &upload, None, |tx, session| {
            if session.ready {
                return Err(invalid("ATTACHMENT_UPLOAD_COMPLETE"));
            }
            if !session.aborted {
                if session.direct_upload {
                    let key = ObjectKey::for_actor(&scope, upload.id);
                    self.store
                        .abort_staging_uploads(key)
                        .map_err(|_| internal("direct multipart abort failed"))?;
                    self.store
                        .delete_staging(key)
                        .map_err(|_| internal("direct multipart staging deletion failed"))?;
                }
                staging::abort(tx, &scope, upload.id)?;
                tracing::debug!(app_id = scope.app_id, "cancelled multipart attachment");
            }
            Ok(())
        })
    }
}

/// Accepts only the standalone private bucket alias.
fn check_bucket(bucket: &str) -> ProtocolResult<()> {
    if bucket != PRIVATE_BUCKET {
        return Err(error(400, "ATTACHMENT_BUCKET_INVALID"));
    }
    Ok(())
}

/// Returns the number of Wire2 chunks in the validated file size.
fn part_count(size: i64) -> i32 {
    ((size as usize).div_ceil(PART_BYTES)) as i32
}

/// Compares the complete caller manifest with the ordered, immutable storage receipts.
fn check_receipts(receipts: &[FilePartInfo], stored: &[Part]) -> Result<(), EnvelopeStorageError> {
    if receipts.len() != stored.len() {
        return Err(invalid("ATTACHMENT_PARTS_INCOMPLETE"));
    }
    if receipts.iter().zip(stored).any(|(receipt, part)| {
        receipt.part_number != part.part_number
            || receipt.etag != hex::encode(&part.sha256)
            || receipt
                .size
                .is_some_and(|size| size != i64::from(part.byte_size))
    }) {
        return Err(invalid("ATTACHMENT_PART_CONFLICT"));
    }
    Ok(())
}

/// Maps a storage failure without exposing access credentials or object bytes.
fn internal(reason: &str) -> EnvelopeStorageError {
    EnvelopeStorageError::Internal(reason.to_owned())
}
