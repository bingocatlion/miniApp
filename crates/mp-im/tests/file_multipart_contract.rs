#![cfg(feature = "server")]

use std::sync::Arc;
use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, FileMediaRelation, FileMultipartAbortRequest, FileMultipartAbortResponse,
    FileMultipartCompleteRequest, FileMultipartCompleteResponse, FileMultipartInitRequest,
    FileMultipartInitResponse, FileMultipartUploadPartRequest, FileMultipartUploadPartResponse,
    FilePartInfo, FileStorageModeValue,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::protocol::file_multipart::{
    CompletedMultipartUpload, FileMultipartAbortHandler, FileMultipartCompleteHandler,
    FileMultipartInitHandler, FileMultipartUploadPartHandler, MultipartUploadHost,
    MultipartUploadSession,
};
use prost::Message;

struct Storage;

impl MultipartUploadHost for Storage {
    fn initialize(
        &self,
        context: &RpcContext,
        request: FileMultipartInitRequest,
    ) -> ProtocolResult<MultipartUploadSession> {
        assert_eq!(context.user_id(), Some(7));
        assert_eq!(request.bucket, "videos");
        assert_eq!(request.size, 11);
        Ok(MultipartUploadSession {
            file_id: "stored-file".into(),
            upload_id: "upload-1".into(),
            part_size: 8,
            total_parts: 2,
            storage_mode: FileStorageModeValue::FileStorageModeProxyS3,
            media_relation: Some(FileMediaRelation {
                source_uuid: "persisted-source".into(),
                ..Default::default()
            }),
        })
    }

    fn upload_part(
        &self,
        context: &RpcContext,
        request: FileMultipartUploadPartRequest,
    ) -> ProtocolResult<FilePartInfo> {
        assert_eq!(context.user_id(), Some(7));
        assert_eq!(request.file_id, "stored-file");
        assert_eq!(request.upload_id, "upload-1");
        assert_eq!(request.part_number, 2);
        assert_eq!(request.part_data, b"end");
        Ok(FilePartInfo {
            part_number: 2,
            etag: "stored-etag".into(),
            size: Some(3),
        })
    }

    fn complete(
        &self,
        context: &RpcContext,
        request: FileMultipartCompleteRequest,
    ) -> ProtocolResult<CompletedMultipartUpload> {
        assert_eq!(context.user_id(), Some(7));
        assert_eq!(request.upload_id, "upload-1");
        assert_eq!(request.parts.len(), 1);
        assert_eq!(request.parts[0].etag, "stored-etag");
        assert_eq!(request.parts[0].size, Some(3));
        Ok(CompletedMultipartUpload {
            file_id: request.file_id,
            storage_path: "videos/stored-file".into(),
            storage_mode: FileStorageModeValue::FileStorageModeProxyS3,
            verified_mime_type: Some("video/webm".into()),
        })
    }

    fn abort(
        &self,
        context: &RpcContext,
        request: FileMultipartAbortRequest,
    ) -> ProtocolResult<()> {
        assert_eq!(context.user_id(), Some(7));
        assert_eq!(request.file_id, "stored-file");
        if request.upload_id == "upload-2" {
            Ok(())
        } else {
            Err(ProtocolError::RpcError {
                code: 409,
                message: "already completed".into(),
            })
        }
    }
}

/// Exercises the same typed handler entry point used by the host registry.
fn call<Out: Message + Default>(
    handler: &impl RpcHandler,
    method: ApiMethodId,
    request: impl Message,
) -> ProtocolResult<Out> {
    assert_eq!(handler.method_id(), method as i32);
    assert_eq!(handler.timeout(), Duration::from_secs(30));
    let context = RpcContext::builder()
        .connection_id("multipart".into())
        .session_id(1)
        .device_id(9)
        .user_id(Some(7))
        .request_id(42)
        .method_id(method as i32)
        .build();
    let bytes = handler.handle(&context, &request.encode_to_vec())?;
    Ok(Out::decode(bytes.as_slice()).unwrap())
}

/// All four compatibility methods keep the authenticated context and host receipts.
#[test]
fn multipart_handlers_preserve_file_session_and_storage_results() {
    let host = Arc::new(Storage);
    let initialized: FileMultipartInitResponse = call(
        &FileMultipartInitHandler::new(host.clone()),
        ApiMethodId::ApiFileMultipartInit,
        FileMultipartInitRequest {
            bucket: "videos".into(),
            size: 11,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(initialized.part_size, 8);
    assert_eq!(initialized.total_parts, 2);
    assert_eq!(
        initialized.storage_mode(),
        FileStorageModeValue::FileStorageModeProxyS3
    );
    assert_eq!(
        initialized.media_relation.unwrap().source_uuid,
        "persisted-source"
    );

    let uploaded: FileMultipartUploadPartResponse = call(
        &FileMultipartUploadPartHandler::new(host.clone()),
        ApiMethodId::ApiFileMultipartUploadPart,
        FileMultipartUploadPartRequest {
            file_id: initialized.file_id.clone(),
            upload_id: initialized.upload_id.clone(),
            part_number: 2,
            part_data: b"end".to_vec(),
        },
    )
    .unwrap();
    let part = uploaded.part.unwrap();
    assert_eq!(part.part_number, 2);
    assert_eq!(part.size, Some(3));

    let completed: FileMultipartCompleteResponse = call(
        &FileMultipartCompleteHandler::new(host.clone()),
        ApiMethodId::ApiFileMultipartComplete,
        FileMultipartCompleteRequest {
            file_id: initialized.file_id,
            upload_id: initialized.upload_id.clone(),
            bucket: "videos".into(),
            parts: vec![part],
        },
    )
    .unwrap();
    assert_eq!(completed.storage_path, "videos/stored-file");
    assert_eq!(completed.verified_mime_type.as_deref(), Some("video/webm"));
    assert_eq!(
        completed.storage_mode(),
        FileStorageModeValue::FileStorageModeProxyS3
    );

    let abort_handler = FileMultipartAbortHandler::new(host);
    let mut abort_request = FileMultipartAbortRequest {
        file_id: completed.file_id,
        upload_id: initialized.upload_id,
        bucket: "videos".into(),
    };
    assert!(matches!(
        call::<FileMultipartAbortResponse>(
            &abort_handler,
            ApiMethodId::ApiFileMultipartAbort,
            abort_request.clone(),
        ),
        Err(ProtocolError::RpcError { code: 409, message }) if message == "already completed"
    ));
    abort_request.upload_id = "upload-2".into();
    assert!(
        call::<FileMultipartAbortResponse>(
            &abort_handler,
            ApiMethodId::ApiFileMultipartAbort,
            abort_request,
        )
        .unwrap()
        .success
    );
}
