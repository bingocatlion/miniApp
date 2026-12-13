#![cfg(feature = "server")]

use std::sync::Arc;

use im_protocol::protocol::{
    ApiMethodId, FileDownloadRequest, FileDownloadResponse, FileIdFormatValue, FileMediaMetadata,
    FileStorageModeValue, FileUploadRequest, FileUploadResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::protocol::file_transfer::{
    DownloadedFile, DownloadedRange, FileDownloadHandler, FileTransferActor, FileTransferHost,
    FileTransferMedia, FileUploadHandler, UploadedFile,
};
use prost::Message;
use uuid::Uuid;

struct StorageHost;

impl FileTransferHost for StorageHost {
    fn resolve_actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor> {
        assert_eq!(context.user_id(), Some(7));
        Ok(FileTransferActor {
            tenant_id: Uuid::from_u128(1),
            user_id: 17,
        })
    }

    fn upload(
        &self,
        _context: &RpcContext,
        actor: FileTransferActor,
        request: FileUploadRequest,
    ) -> ProtocolResult<UploadedFile> {
        assert_eq!(actor.tenant_id, Uuid::from_u128(1));
        assert_eq!(actor.user_id, 17);
        assert_eq!(request.bucket, "videos");
        assert_eq!(request.client_file_id, "client-selected-id");
        assert_eq!(request.data, b"clip");
        assert_eq!(request.media_metadata.unwrap().duration_ms, Some(20));
        Ok(UploadedFile {
            file_id: "1700000123_Hash_0_2_File".into(),
            storage_path: "videos/File".into(),
            file_size: 4,
            md5: "storage-md5".into(),
            download_url: Some("/download/File".into()),
            storage_mode: FileStorageModeValue::FileStorageModeLocal,
            verified_mime_type: Some("audio/webm".into()),
            media: FileTransferMedia {
                metadata: Some(FileMediaMetadata {
                    duration_ms: Some(21),
                    ..Default::default()
                }),
                relation: None,
            },
        })
    }

    fn download(
        &self,
        _context: &RpcContext,
        actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        range: Option<(i64, i64)>,
    ) -> ProtocolResult<DownloadedFile> {
        assert_eq!(actor.tenant_id, Uuid::from_u128(1));
        assert_eq!(actor.user_id, 17);
        assert_eq!(file_id, "opaque-file");
        assert_eq!(bucket, "public");
        assert_eq!(range, Some((12, 20)));
        Ok(DownloadedFile {
            data: vec![7, 8, 9],
            range: Some(DownloadedRange {
                start: 12,
                end: 14,
                total_size: u64::MAX,
            }),
            content_type: None,
            media: FileTransferMedia::default(),
        })
    }
}

/// Builds an authenticated test context for the selected file method.
fn context(method: ApiMethodId) -> RpcContext {
    RpcContext::builder()
        .connection_id("transfer".into())
        .session_id(1)
        .device_id(9)
        .user_id(Some(7))
        .request_id(42)
        .method_id(method as i32)
        .build()
}

/// The shared handler keeps the requested range separate from the range returned by storage.
#[test]
fn download_uses_verified_actor_and_returns_actual_range() {
    let handler = FileDownloadHandler::new(Arc::new(StorageHost));
    let context = context(ApiMethodId::ApiFileDownload);
    let mut request = FileDownloadRequest {
        file_id: "opaque-file".into(),
        bucket: None,
        range_start: Some(12),
        range_end: None,
    };
    assert!(matches!(
        handler.handle(&context, &request.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 400, message })
            if message == "range_start and range_end must be both set"
    ));

    request.range_end = Some(20);
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
    assert_eq!(
        FileDownloadResponse::decode(bytes.as_slice()).unwrap(),
        FileDownloadResponse {
            data: vec![7, 8, 9],
            is_partial: true,
            range_start: Some(12),
            range_end: Some(14),
            total_size: Some(i64::MAX),
            ..Default::default()
        }
    );
}

/// The upload response describes the stored object and its persisted media.
#[test]
fn upload_encodes_committed_identity_and_persisted_media() {
    let handler = FileUploadHandler::new(Arc::new(StorageHost));
    let context = context(ApiMethodId::ApiFileUpload);
    let request = FileUploadRequest {
        bucket: "videos".into(),
        client_file_id: "client-selected-id".into(),
        data: b"clip".to_vec(),
        media_metadata: Some(FileMediaMetadata {
            duration_ms: Some(20),
            ..Default::default()
        }),
        ..Default::default()
    };
    let bytes = handler.handle(&context, &request.encode_to_vec()).unwrap();
    let response = FileUploadResponse::decode(bytes.as_slice()).unwrap();
    assert_eq!(response.file_id, "1700000123_Hash_0_2_File");
    assert_eq!(response.storage_path, "videos/File");
    assert_eq!(response.file_size, 4);
    assert_eq!(response.md5, "storage-md5");
    assert_eq!(response.verified_mime_type.as_deref(), Some("audio/webm"));
    assert_eq!(response.download_url.as_deref(), Some("/download/File"));
    assert_eq!(
        response.storage_mode(),
        FileStorageModeValue::FileStorageModeLocal
    );
    let metadata = response.file_id_meta.unwrap();
    assert_eq!(metadata.file_id, response.file_id);
    assert_eq!(
        metadata.format(),
        FileIdFormatValue::FileIdFormatLegacyV1Underscore
    );
    assert_eq!(response.media_metadata.unwrap().duration_ms, Some(21));
}
