//! Wire2 RPCs for hosts that provide authenticated file storage.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, FileDownloadRequest, FileDownloadResponse, FileMediaMetadata, FileMediaRelation,
    FileStorageModeValue, FileUploadRequest, FileUploadResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use uuid::Uuid;

use super::file_metadata::file_id_meta;

/// The tenant and storage account verified by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTransferActor {
    pub tenant_id: Uuid,
    pub user_id: i64,
}

/// Media information saved with the file.
#[derive(Default)]
pub struct FileTransferMedia {
    pub metadata: Option<FileMediaMetadata>,
    pub relation: Option<FileMediaRelation>,
}

/// The committed upload receipt returned by the host.
pub struct UploadedFile {
    pub file_id: String,
    pub storage_path: String,
    pub file_size: i64,
    pub md5: String,
    pub download_url: Option<String>,
    pub storage_mode: FileStorageModeValue,
    pub media: FileTransferMedia,
    pub verified_mime_type: Option<String>,
}

/// An inclusive byte range returned by storage.
pub struct DownloadedRange {
    pub start: u64,
    pub end: u64,
    pub total_size: u64,
}

/// The bytes and actual range returned by the host.
pub struct DownloadedFile {
    pub data: Vec<u8>,
    pub range: Option<DownloadedRange>,
    /// Trusted MIME type, when the storage adapter can supply one.
    pub content_type: Option<String>,
    pub media: FileTransferMedia,
}

/// Resolves the caller and applies the host's authorization and storage policy.
pub trait FileTransferHost: Send + Sync {
    /// Verifies the authenticated protocol account and resolves its local storage identity.
    fn resolve_actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor>;

    /// Stores an upload and returns the metadata that was persisted.
    fn upload(
        &self,
        context: &RpcContext,
        actor: FileTransferActor,
        request: FileUploadRequest,
    ) -> ProtocolResult<UploadedFile>;

    /// Downloads a complete file or an inclusive byte range.
    fn download(
        &self,
        context: &RpcContext,
        actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        range: Option<(i64, i64)>,
    ) -> ProtocolResult<DownloadedFile>;
}

/// Handles compatibility uploads through a host-provided storage adapter.
pub struct FileUploadHandler {
    host: Arc<dyn FileTransferHost>,
}

impl FileUploadHandler {
    /// Uses the same adapter for caller resolution and storage access.
    pub fn new(host: Arc<dyn FileTransferHost>) -> Self {
        Self { host }
    }
}

impl RpcHandler for FileUploadHandler {
    /// Decodes the upload and encodes the committed receipt.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = FileUploadRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let actor = self.host.resolve_actor(context)?;
        let result = self.host.upload(context, actor, request)?;
        Ok(FileUploadResponse {
            file_id_meta: file_id_meta(&result.file_id),
            file_id: result.file_id,
            storage_path: result.storage_path,
            file_size: result.file_size,
            md5: result.md5,
            download_url: result.download_url,
            storage_mode: result.storage_mode as i32,
            media_metadata: result.media.metadata,
            media_relation: result.media.relation,
            verified_mime_type: result.verified_mime_type,
        }
        .encode_to_vec())
    }

    /// Returns the registered Wire2 method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileUpload as i32
    }

    /// Retains the compatibility deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

/// Handles compatibility downloads through a host-provided storage adapter.
pub struct FileDownloadHandler {
    host: Arc<dyn FileTransferHost>,
}

impl FileDownloadHandler {
    /// Uses the same adapter for caller resolution and storage access.
    pub fn new(host: Arc<dyn FileTransferHost>) -> Self {
        Self { host }
    }
}

impl RpcHandler for FileDownloadHandler {
    /// Decodes a download and encodes the result returned by storage.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = FileDownloadRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let actor = self.host.resolve_actor(context)?;
        let bucket = request.bucket.as_deref().unwrap_or("public");
        let requested_range = match (request.range_start, request.range_end) {
            (Some(start), Some(end)) => Some((start, end)),
            (None, None) => None,
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "range_start and range_end must be both set".into(),
                });
            }
        };
        let downloaded =
            self.host
                .download(context, actor, &request.file_id, bucket, requested_range)?;
        let range = downloaded.range.as_ref();
        let saturating = |value| i64::try_from(value).unwrap_or(i64::MAX);
        Ok(FileDownloadResponse {
            data: downloaded.data,
            content_type: downloaded.content_type,
            is_partial: range.is_some(),
            range_start: range.map(|range| saturating(range.start)),
            range_end: range.map(|range| saturating(range.end)),
            total_size: range.map(|range| saturating(range.total_size)),
            media_metadata: downloaded.media.metadata,
            media_relation: downloaded.media.relation,
        }
        .encode_to_vec())
    }

    /// Returns the registered Wire2 method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileDownload as i32
    }

    /// Retains the compatibility deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}
