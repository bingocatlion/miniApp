//! Shared compatibility registration for Wire2 file operations.

use std::sync::Arc;

use im_protocol::server::rpc::RpcHandler;

use crate::routing::MethodMeta;

use super::file_access::{
    FileAccessHost, FileCheckMd5Handler, FileConfirmMultipartHandler, FileConfirmUploadHandler,
    FileGetFsConfigHandler, FilePresignedDownloadHandler, FilePresignedMultipartInitHandler,
    FilePresignedMultipartRefreshHandler, FilePresignedUploadHandler,
};
use super::file_multipart::{
    FileMultipartAbortHandler, FileMultipartCompleteHandler, FileMultipartInitHandler,
    FileMultipartUploadPartHandler, MultipartUploadHost,
};
use super::file_transfer::{FileDownloadHandler, FileTransferHost, FileUploadHandler};

/// Returns the authenticated compatibility file handlers and their audit policies.
///
/// A host may provide the same storage adapter for all three ports.
pub fn file_handlers(
    access: Arc<dyn FileAccessHost>,
    transfer: Arc<dyn FileTransferHost>,
    multipart: Arc<dyn MultipartUploadHost>,
) -> Vec<(MethodMeta, Box<dyn RpcHandler>)> {
    vec![
        registered(
            "file.getFsConfig",
            false,
            FileGetFsConfigHandler::new(access.clone()),
        ),
        registered(
            "file.checkMd5",
            false,
            FileCheckMd5Handler::new(access.clone()),
        ),
        registered(
            "file.upload",
            true,
            FileUploadHandler::new(transfer.clone()),
        ),
        registered("file.download", false, FileDownloadHandler::new(transfer)),
        registered(
            "file.multipartInit",
            true,
            FileMultipartInitHandler::new(multipart.clone()),
        ),
        registered(
            "file.multipartUploadPart",
            true,
            FileMultipartUploadPartHandler::new(multipart.clone()),
        ),
        registered(
            "file.multipartComplete",
            true,
            FileMultipartCompleteHandler::new(multipart.clone()),
        ),
        registered(
            "file.multipartAbort",
            true,
            FileMultipartAbortHandler::new(multipart),
        ),
        registered(
            "file.presignedUpload",
            true,
            FilePresignedUploadHandler::new(access.clone()),
        ),
        registered(
            "file.presignedDownload",
            false,
            FilePresignedDownloadHandler::new(access.clone()),
        ),
        registered(
            "file.presignedMultipartInit",
            true,
            FilePresignedMultipartInitHandler::new(access.clone()),
        ),
        registered(
            "file.presignedMultipartRefresh",
            true,
            FilePresignedMultipartRefreshHandler::new(access.clone()),
        ),
        registered(
            "file.confirmUpload",
            true,
            FileConfirmUploadHandler::new(access.clone()),
        ),
        registered(
            "file.confirmMultipart",
            true,
            FileConfirmMultipartHandler::new(access),
        ),
    ]
}

/// Applies the common authentication policy and uses the handler's method ID.
pub(super) fn registered(
    name: &str,
    mutating: bool,
    handler: impl RpcHandler + 'static,
) -> (MethodMeta, Box<dyn RpcHandler>) {
    let metadata = MethodMeta {
        method_id: handler.method_id(),
        name: name.into(),
        mutating,
        requires_auth: true,
        revoke_time_limit: None,
    };
    (metadata, Box::new(handler))
}
