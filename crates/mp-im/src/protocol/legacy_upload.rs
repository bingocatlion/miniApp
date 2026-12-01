//! Legacy upload.* protocol support for a host's file store.

mod read;

use std::collections::{hash_map::Entry, BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, FileMultipartCompleteRequest, FileMultipartUploadPartRequest, FilePartInfo,
    UploadSaveBigFilePartRequest, UploadSaveBigFilePartResponse, UploadSaveFilePartRequest,
    UploadSaveFilePartResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use parking_lot::Mutex;
use prost::Message;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::routing::MethodMeta;

use super::file_multipart::MultipartUploadSession;
use super::file_transfer::FileTransferActor;

/// Supplies the authenticated account and existing multipart storage for legacy uploads.
pub trait LegacyUploadHost: Send + Sync {
    /// Resolves the verified protocol identity to the tenant and storage account.
    fn actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor>;

    /// Lists bucket names visible to the compatibility transport.
    fn buckets(&self) -> ProtocolResult<Vec<String>>;

    /// Creates a storage upload for the selected bucket and legacy file ID.
    fn start(
        &self,
        actor: FileTransferActor,
        bucket: &str,
        client_file_id: &str,
    ) -> ProtocolResult<MultipartUploadSession>;

    /// Writes one part of an active session.
    fn save_part(&self, request: FileMultipartUploadPartRequest) -> ProtocolResult<FilePartInfo>;

    /// Finalizes the object using the recorded part receipts.
    fn complete(&self, request: FileMultipartCompleteRequest) -> ProtocolResult<()>;

    /// Reads an inclusive byte range through the host's storage policy.
    fn read_range(
        &self,
        actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        start: i64,
        end: i64,
    ) -> ProtocolResult<Vec<u8>>;
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct LegacyAlias {
    tenant_id: Uuid,
    app_id: Option<i64>,
    client_file_id: String,
}

impl LegacyAlias {
    /// Keys a client file ID to its tenant and protocol app.
    fn new(actor: FileTransferActor, context: &RpcContext, client_file_id: &str) -> Self {
        Self {
            tenant_id: actor.tenant_id,
            app_id: context.app_id().filter(|id| *id > 0),
            client_file_id: client_file_id.into(),
        }
    }
}

#[derive(Eq, Hash, PartialEq)]
struct LegacyFile {
    alias: LegacyAlias,
    user_id: i64,
}

struct AcceptedPart {
    digest: [u8; 32],
    receipt: FilePartInfo,
}

struct ActiveUpload {
    storage: MultipartUploadSession,
    bucket: String,
    total_parts: Option<i32>,
    parts: BTreeMap<i32, AcceptedPart>,
}

#[derive(Default)]
struct UploadRecord {
    active: Option<ActiveUpload>,
    completed_file_id: Option<String>,
}

enum CompletedAlias {
    Unique { user_id: i64, file_id: String },
    Ambiguous,
}

#[derive(Default)]
struct UploadDirectory {
    files: HashMap<LegacyFile, Arc<Mutex<UploadRecord>>>,
    completed: HashMap<LegacyAlias, CompletedAlias>,
}

impl UploadDirectory {
    /// Makes a completed legacy ID readable by recipients until another account reuses it.
    fn publish_completed(&mut self, alias: LegacyAlias, user_id: i64, file_id: &str) {
        match self.completed.entry(alias) {
            Entry::Vacant(entry) => {
                entry.insert(CompletedAlias::Unique {
                    user_id,
                    file_id: file_id.into(),
                });
            }
            Entry::Occupied(mut entry) => match entry.get_mut() {
                CompletedAlias::Unique {
                    user_id: owner,
                    file_id: stored,
                } if *owner == user_id => *stored = file_id.into(),
                alias => *alias = CompletedAlias::Ambiguous,
            },
        }
    }
}

struct LegacyUpload {
    host: Arc<dyn LegacyUploadHost>,
    directory: Mutex<UploadDirectory>,
}

impl LegacyUpload {
    /// Resolves an owned alias or a unique completed attachment in the same tenant and app.
    fn backend_file_id(
        &self,
        actor: FileTransferActor,
        context: &RpcContext,
        raw_id: &str,
    ) -> String {
        let key = LegacyFile {
            alias: LegacyAlias::new(actor, context, raw_id),
            user_id: actor.user_id,
        };
        let (record, completed) = {
            let directory = self.directory.lock();
            let completed = match directory.completed.get(&key.alias) {
                Some(CompletedAlias::Unique { file_id, .. }) => Some(file_id.clone()),
                _ => None,
            };
            (directory.files.get(&key).cloned(), completed)
        };
        if let Some(record) = record {
            let record = record.lock();
            if let Some(active) = &record.active {
                return active.storage.file_id.clone();
            }
            if let Some(file_id) = &record.completed_file_id {
                return file_id.clone();
            }
        }
        completed.unwrap_or_else(|| raw_id.into())
    }

    /// Serializes writes for one file and keeps accepted receipts until completion succeeds.
    fn save(
        &self,
        context: &RpcContext,
        client_file_id: &str,
        part_number: i32,
        total_parts: Option<i32>,
        bytes: Vec<u8>,
    ) -> ProtocolResult<()> {
        let actor = self.host.actor(context)?;
        let alias = LegacyAlias::new(actor, context, client_file_id);
        let key = LegacyFile {
            alias: alias.clone(),
            user_id: actor.user_id,
        };
        let record = self.directory.lock().files.entry(key).or_default().clone();
        let mut record = record.lock();
        if record.active.is_none() {
            let bucket = pick_upload_bucket(&self.host.buckets()?);
            let storage = self.host.start(actor, &bucket, client_file_id)?;
            record.active = Some(ActiveUpload {
                storage,
                bucket,
                total_parts: None,
                parts: BTreeMap::new(),
            });
        }
        let Some(active) = record.active.as_mut() else {
            return Err(ProtocolError::InternalError(
                "upload session missing".into(),
            ));
        };

        let bytes_len = bytes.len();
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if !active
            .parts
            .get(&part_number)
            .is_some_and(|part| part.digest == digest)
        {
            let receipt = self.host.save_part(FileMultipartUploadPartRequest {
                file_id: active.storage.file_id.clone(),
                upload_id: active.storage.upload_id.clone(),
                part_number,
                part_data: bytes,
            })?;
            active
                .parts
                .insert(part_number, AcceptedPart { digest, receipt });
        }

        if let Some(total) = total_parts {
            active.total_parts = Some(total);
        }
        let reached_total = active
            .total_parts
            .is_some_and(|total| active.parts.len() >= total as usize);
        let short_chunk =
            total_parts.is_none() && (bytes_len as u64) < active.storage.part_size.max(1);
        if reached_total || short_chunk {
            self.host.complete(FileMultipartCompleteRequest {
                file_id: active.storage.file_id.clone(),
                upload_id: active.storage.upload_id.clone(),
                bucket: active.bucket.clone(),
                parts: active
                    .parts
                    .values()
                    .map(|part| part.receipt.clone())
                    .collect(),
            })?;
            self.directory
                .lock()
                .publish_completed(alias, actor.user_id, &active.storage.file_id);
            record.completed_file_id = Some(active.storage.file_id.clone());
            record.active = None;
        }
        Ok(())
    }
}

/// Preserves the legacy preference order for a newly allocated upload.
fn pick_upload_bucket(fs_buckets: &[String]) -> String {
    for preferred in ["default", "public", "private"] {
        if fs_buckets.iter().any(|candidate| candidate == preferred) {
            return preferred.into();
        }
    }
    fs_buckets
        .first()
        .cloned()
        .unwrap_or_else(|| "default".into())
}

/// Adapts small-file numbering and short-chunk completion to the shared session.
fn save_small(
    upload: &LegacyUpload,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let req: UploadSaveFilePartRequest = decode(params)?;
    let file_id = req.file_id.trim();
    let part_number = req.file_part.checked_add(1).filter(|part| *part > 0);
    match part_number {
        Some(part) if !file_id.is_empty() && !req.bytes.is_empty() => {
            upload.save(context, file_id, part, None, req.bytes)?;
            Ok(UploadSaveFilePartResponse { result: true }.encode_to_vec())
        }
        _ => Err(bad_request("file_id/file_part/bytes are required")),
    }
}

/// Adapts big-file numbering and explicit totals to the shared session.
fn save_big(upload: &LegacyUpload, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
    let req: UploadSaveBigFilePartRequest = decode(params)?;
    let file_id = req.file_id.trim();
    let part_number = req.file_part.checked_add(1).filter(|part| *part > 0);
    match part_number {
        Some(part) if !file_id.is_empty() && req.file_total_parts > 0 && !req.bytes.is_empty() => {
            upload.save(
                context,
                file_id,
                part,
                Some(req.file_total_parts),
                req.bytes,
            )?;
            Ok(UploadSaveBigFilePartResponse { result: true }.encode_to_vec())
        }
        _ => Err(bad_request(
            "file_id/file_part/file_total_parts/bytes are required",
        )),
    }
}

/// Decodes a legacy protobuf method request.
fn decode<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))
}

/// Encodes a stable legacy parameter error.
fn bad_request(message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

type LegacyOperation = fn(&LegacyUpload, &RpcContext, &[u8]) -> ProtocolResult<Vec<u8>>;

struct LegacyRpc {
    upload: Arc<LegacyUpload>,
    method: ApiMethodId,
    deadline: Duration,
    operation: LegacyOperation,
}

impl RpcHandler for LegacyRpc {
    /// Applies the registered compatibility operation.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        (self.operation)(&self.upload, context, params)
    }

    /// Returns the existing compatibility method ID.
    fn method_id(&self) -> i32 {
        self.method as i32
    }

    /// Returns the existing compatibility deadline.
    fn timeout(&self) -> Duration {
        self.deadline
    }
}

/// Returns the eight authenticated legacy upload handlers with one scoped session directory.
pub fn legacy_upload_handlers(
    host: Arc<dyn LegacyUploadHost>,
) -> Vec<(MethodMeta, Box<dyn RpcHandler>)> {
    use ApiMethodId::*;
    let upload = Arc::new(LegacyUpload {
        host,
        directory: Mutex::default(),
    });
    let methods: [(_, _, _, _, LegacyOperation); 8] = [
        (
            ApiUploadSavefilepart,
            "upload.saveFilePart",
            true,
            30,
            save_small,
        ),
        (
            ApiUploadSavebigfilepart,
            "upload.saveBigFilePart",
            true,
            30,
            save_big,
        ),
        (
            ApiUploadGetfile,
            "upload.getFile",
            false,
            30,
            read::get_file,
        ),
        (
            ApiUploadGetwebfile,
            "upload.getWebFile",
            false,
            30,
            read::get_web_file,
        ),
        (
            ApiUploadGetfilehashes,
            "upload.getFileHashes",
            false,
            10,
            read::get_file_hashes,
        ),
        (
            ApiUploadGetcdnfile,
            "upload.getCdnFile",
            false,
            10,
            read::get_cdn_file,
        ),
        (
            ApiUploadReuploadcdnfile,
            "upload.reuploadCdnFile",
            false,
            10,
            read::reupload_cdn_file,
        ),
        (
            ApiUploadGetcdnfilehashes,
            "upload.getCdnFileHashes",
            false,
            10,
            read::get_cdn_file_hashes,
        ),
    ];
    methods
        .into_iter()
        .map(|(method, name, mutating, seconds, operation)| {
            super::file_gateway::registered(
                name,
                mutating,
                LegacyRpc {
                    upload: upload.clone(),
                    method,
                    deadline: Duration::from_secs(seconds),
                    operation,
                },
            )
        })
        .collect()
}
