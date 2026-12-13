//! Wire2 multipart upload handlers for hosts that provide file storage.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, FileMediaRelation, FileMultipartAbortRequest, FileMultipartAbortResponse,
    FileMultipartCompleteRequest, FileMultipartCompleteResponse, FileMultipartInitRequest,
    FileMultipartInitResponse, FileMultipartUploadPartRequest, FileMultipartUploadPartResponse,
    FilePartInfo, FileStorageModeValue,
};
use im_protocol::server::rpc::{RpcHandler, RpcServer};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

/// The identifiers and chunk plan allocated by the host for an upload.
pub struct MultipartUploadSession {
    pub file_id: String,
    pub upload_id: String,
    pub part_size: u64,
    pub total_parts: i32,
    pub storage_mode: FileStorageModeValue,
    pub media_relation: Option<FileMediaRelation>,
}

/// The durable object returned after finalizing the upload.
pub struct CompletedMultipartUpload {
    pub file_id: String,
    pub storage_path: String,
    pub storage_mode: FileStorageModeValue,
    pub verified_mime_type: Option<String>,
}

/// Applies the host's identity and storage requirements to authenticated multipart methods.
pub trait MultipartUploadHost: Send + Sync {
    /// Starts a session and returns the stored media relation.
    fn initialize(
        &self,
        context: &RpcContext,
        request: FileMultipartInitRequest,
    ) -> ProtocolResult<MultipartUploadSession>;

    /// Stores one part and returns its checksum and optional size.
    fn upload_part(
        &self,
        context: &RpcContext,
        request: FileMultipartUploadPartRequest,
    ) -> ProtocolResult<FilePartInfo>;

    /// Commits the supplied parts and returns the durable object.
    fn complete(
        &self,
        context: &RpcContext,
        request: FileMultipartCompleteRequest,
    ) -> ProtocolResult<CompletedMultipartUpload>;

    /// Cancels a session and reports any storage failure.
    fn abort(&self, context: &RpcContext, request: FileMultipartAbortRequest)
        -> ProtocolResult<()>;
}

/// Registers the four shared multipart methods on the same authenticated file dispatcher.
pub fn register_multipart_handlers(rpc: &mut RpcServer, host: Arc<dyn MultipartUploadHost>) {
    rpc.register_handler(Box::new(FileMultipartInitHandler::new(host.clone())));
    rpc.register_handler(Box::new(FileMultipartUploadPartHandler::new(host.clone())));
    rpc.register_handler(Box::new(FileMultipartCompleteHandler::new(host.clone())));
    rpc.register_handler(Box::new(FileMultipartAbortHandler::new(host)));
}

/// Starts a multipart upload.
pub struct FileMultipartInitHandler {
    host: Arc<dyn MultipartUploadHost>,
}

impl FileMultipartInitHandler {
    /// Connects the Wire2 handler to a host that provides multipart storage.
    pub fn new(host: Arc<dyn MultipartUploadHost>) -> Self {
        Self { host }
    }
}

impl RpcHandler for FileMultipartInitHandler {
    /// Decodes the request and encodes the host storage receipt.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let session = self.host.initialize(context, decode_request(params)?)?;
        Ok(FileMultipartInitResponse {
            file_id: session.file_id,
            upload_id: session.upload_id,
            part_size: session.part_size,
            total_parts: session.total_parts,
            storage_mode: session.storage_mode as i32,
            media_relation: session.media_relation,
        }
        .encode_to_vec())
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartInit as i32
    }

    /// Retains the compatibility RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

/// Stores one part of a multipart upload.
pub struct FileMultipartUploadPartHandler {
    host: Arc<dyn MultipartUploadHost>,
}

impl FileMultipartUploadPartHandler {
    /// Connects the Wire2 handler to a host that provides multipart storage.
    pub fn new(host: Arc<dyn MultipartUploadHost>) -> Self {
        Self { host }
    }
}

impl RpcHandler for FileMultipartUploadPartHandler {
    /// Decodes the request and encodes the host storage receipt.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let part = self.host.upload_part(context, decode_request(params)?)?;
        Ok(FileMultipartUploadPartResponse { part: Some(part) }.encode_to_vec())
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartUploadPart as i32
    }

    /// Retains the compatibility RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

/// Finalizes a multipart upload.
pub struct FileMultipartCompleteHandler {
    host: Arc<dyn MultipartUploadHost>,
}

impl FileMultipartCompleteHandler {
    /// Connects the Wire2 handler to a host that provides multipart storage.
    pub fn new(host: Arc<dyn MultipartUploadHost>) -> Self {
        Self { host }
    }
}

impl RpcHandler for FileMultipartCompleteHandler {
    /// Decodes the request and encodes the host storage receipt.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let completed = self.host.complete(context, decode_request(params)?)?;
        Ok(FileMultipartCompleteResponse {
            file_id: completed.file_id,
            storage_path: completed.storage_path,
            storage_mode: completed.storage_mode as i32,
            verified_mime_type: completed.verified_mime_type,
        }
        .encode_to_vec())
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartComplete as i32
    }

    /// Retains the compatibility RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

/// Cancels a multipart upload.
pub struct FileMultipartAbortHandler {
    host: Arc<dyn MultipartUploadHost>,
}

impl FileMultipartAbortHandler {
    /// Connects the Wire2 handler to a host that provides multipart storage.
    pub fn new(host: Arc<dyn MultipartUploadHost>) -> Self {
        Self { host }
    }
}

impl RpcHandler for FileMultipartAbortHandler {
    /// Decodes the request and encodes the host storage receipt.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        self.host.abort(context, decode_request(params)?)?;
        Ok(FileMultipartAbortResponse { success: true }.encode_to_vec())
    }

    /// Returns the registered compatibility method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFileMultipartAbort as i32
    }

    /// Retains the compatibility RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }
}

/// Decodes the next multipart operation before consulting the storage host.
fn decode_request<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))
}
