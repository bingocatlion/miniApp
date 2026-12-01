//! Wire2 filesystem discovery, deduplication and signed file transfers.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, FileBucketInfo, FileCheckMd5Request, FileCheckMd5Response,
    FileConfirmMultipartRequest, FileConfirmMultipartResponse, FileConfirmUploadRequest,
    FileConfirmUploadResponse, FileGetFsConfigRequest, FileGetFsConfigResponse, FileIdFormatValue,
    FilePresignedDownloadRequest, FilePresignedDownloadResponse, FilePresignedMultipartInitRequest,
    FilePresignedMultipartInitResponse, FilePresignedMultipartRefreshRequest,
    FilePresignedMultipartRefreshResponse, FilePresignedUploadRequest, FilePresignedUploadResponse,
    FileStorageModeValue,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

/// Storage configuration visible to an authenticated file client.
pub struct FileCapabilities {
    pub storage_mode: FileStorageModeValue,
    pub max_file_size: u64,
    pub allowed_mime_types: Vec<String>,
    pub multipart_threshold: u64,
    pub buckets: Vec<FileBucketInfo>,
}

/// Existing object selected by the host within the authenticated scope.
pub struct MatchingFile {
    pub file_id: String,
    pub encryption_key: Option<String>,
}

/// Object finalized by a direct upload confirmation.
pub struct ConfirmedFile {
    pub file_id: String,
    pub storage_path: String,
}

/// Provides filesystem capabilities, scoped metadata and signed object operations.
pub trait FileAccessHost: Send + Sync {
    /// Returns whether metadata lookup and upload confirmation are available.
    fn supports_persisted_files(&self) -> bool;

    /// Reports the storage setup visible to the authenticated caller.
    fn file_capabilities(&self, context: &RpcContext) -> ProtocolResult<FileCapabilities>;

    /// Finds an existing object with the supplied checksum in the authenticated scope.
    fn check_md5(
        &self,
        context: &RpcContext,
        request: FileCheckMd5Request,
    ) -> ProtocolResult<Option<MatchingFile>>;

    /// Prepares a signed single-file upload.
    fn presign_upload(
        &self,
        context: &RpcContext,
        request: FilePresignedUploadRequest,
    ) -> ProtocolResult<FilePresignedUploadResponse>;

    /// Prepares authenticated access to an existing object.
    fn presign_download(
        &self,
        context: &RpcContext,
        request: FilePresignedDownloadRequest,
    ) -> ProtocolResult<FilePresignedDownloadResponse>;

    /// Creates an upload session with signed part URLs.
    fn presign_multipart_init(
        &self,
        context: &RpcContext,
        request: FilePresignedMultipartInitRequest,
    ) -> ProtocolResult<FilePresignedMultipartInitResponse>;

    /// Reissues URLs for the requested parts of an existing upload.
    fn presign_multipart_refresh(
        &self,
        context: &RpcContext,
        request: FilePresignedMultipartRefreshRequest,
    ) -> ProtocolResult<FilePresignedMultipartRefreshResponse>;

    /// Confirms an object uploaded directly to storage.
    fn confirm_upload(
        &self,
        context: &RpcContext,
        request: FileConfirmUploadRequest,
    ) -> ProtocolResult<ConfirmedFile>;

    /// Finalizes a multipart object uploaded directly to storage.
    fn confirm_multipart(
        &self,
        context: &RpcContext,
        request: FileConfirmMultipartRequest,
    ) -> ProtocolResult<ConfirmedFile>;
}

/// Connects the typed operation to its compatibility Wire2 method and deadline.
macro_rules! file_handler {
    ($(#[$doc:meta])* $handler:ident, $method:ident, $timeout:literal, $operation:ident) => {
        $(#[$doc])*
        pub struct $handler {
            host: Arc<dyn FileAccessHost>,
        }

        impl $handler {
            /// Uses the configured file service for this method.
            pub fn new(host: Arc<dyn FileAccessHost>) -> Self {
                Self { host }
            }
        }

        impl RpcHandler for $handler {
            /// Invokes the file operation for the authenticated request.
            fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
                $operation(self.host.as_ref(), context, params)
            }

            /// Returns the existing compatibility method ID.
            fn method_id(&self) -> i32 {
                ApiMethodId::$method as i32
            }

            /// Retains the compatibility deadline.
            fn timeout(&self) -> Duration {
                Duration::from_secs($timeout)
            }
        }
    };
}

file_handler!(
    /// Reports the filesystem capabilities.
    FileGetFsConfigHandler, ApiFileGetFsConfig, 10, get_fs_config
);

file_handler!(
    /// Checks for prior storage of the same content.
    FileCheckMd5Handler, ApiFileCheckMd5, 10, check_md5
);

file_handler!(
    /// Prepares a direct single-file upload.
    FilePresignedUploadHandler, ApiFilePresignedUpload, 30, presign_upload
);

file_handler!(
    /// Prepares direct access to a stored object.
    FilePresignedDownloadHandler, ApiFilePresignedDownload, 30, presign_download
);

file_handler!(
    /// Initializes a direct multipart upload.
    FilePresignedMultipartInitHandler, ApiFilePresignedMultipartInit, 30, presign_multipart_init
);

file_handler!(
    /// Refreshes direct multipart URLs.
    FilePresignedMultipartRefreshHandler, ApiFilePresignedMultipartRefresh, 30, presign_multipart_refresh
);

file_handler!(
    /// Confirms a direct single-file upload.
    FileConfirmUploadHandler, ApiFileConfirmUpload, 30, confirm_upload
);

file_handler!(
    /// Confirms a direct multipart upload.
    FileConfirmMultipartHandler, ApiFileConfirmMultipart, 30, confirm_multipart
);

/// Reports the legacy ID format alongside the host storage capabilities.
fn get_fs_config(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    reply(params, |_: FileGetFsConfigRequest| {
        let cfg = host.file_capabilities(context)?;
        Ok(FileGetFsConfigResponse {
            storage_mode: cfg.storage_mode as i32,
            max_file_size: cfg.max_file_size,
            allowed_mime_types: cfg.allowed_mime_types,
            multipart_threshold: cfg.multipart_threshold,
            buckets: cfg.buckets,
            file_id_format: FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket as i32,
        })
    })
}

/// Preserves the empty lookup response for hosts without file metadata storage.
fn check_md5(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    if !host.supports_persisted_files() {
        return Ok(FileCheckMd5Response::default().encode_to_vec());
    }
    reply(params, |request| {
        Ok(match host.check_md5(context, request)? {
            Some(file) => FileCheckMd5Response {
                exists: true,
                file_id: Some(file.file_id),
                encryption_key: file.encryption_key,
            },
            None => FileCheckMd5Response::default(),
        })
    })
}

/// Encodes the signed upload receipt supplied by the host.
fn presign_upload(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    reply(params, |request| host.presign_upload(context, request))
}

/// Encodes the signed download receipt supplied by the host.
fn presign_download(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    reply(params, |request| host.presign_download(context, request))
}

/// Encodes the host multipart session and its initial signed URLs.
fn presign_multipart_init(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    reply(params, |request| {
        host.presign_multipart_init(context, request)
    })
}

/// Encodes the renewed part URLs in the order supplied by the host.
fn presign_multipart_refresh(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    reply(params, |request| {
        host.presign_multipart_refresh(context, request)
    })
}

/// Returns a completed receipt only after the host confirms the object.
fn confirm_upload(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    if !host.supports_persisted_files() {
        return Err(ProtocolError::RpcError {
            code: 501,
            message: "confirm upload requires database feature".into(),
        });
    }
    reply(params, |request| {
        let file = host.confirm_upload(context, request)?;
        Ok(FileConfirmUploadResponse {
            file_id: file.file_id,
            status: "completed".into(),
            message: Some(file.storage_path),
        })
    })
}

/// Returns a completed receipt after the host finalizes the parts.
fn confirm_multipart(
    host: &dyn FileAccessHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    if !host.supports_persisted_files() {
        return Err(ProtocolError::RpcError {
            code: 501,
            message: "confirm multipart requires database feature".into(),
        });
    }
    reply(params, |request| {
        let file = host.confirm_multipart(context, request)?;
        Ok(FileConfirmMultipartResponse {
            file_id: file.file_id,
            status: "completed".into(),
            message: Some(file.storage_path),
        })
    })
}

/// Decodes one typed request and encodes a successful reply.
fn reply<Request, Response>(
    params: &[u8],
    run: impl FnOnce(Request) -> ProtocolResult<Response>,
) -> ProtocolResult<Vec<u8>>
where
    Request: Message + Default,
    Response: Message,
{
    let request =
        Request::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    Ok(run(request)?.encode_to_vec())
}
