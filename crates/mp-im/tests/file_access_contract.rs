#![cfg(feature = "server")]

use std::sync::Arc;

use im_protocol::protocol::*;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::protocol::file_access::*;
use prost::Message;

struct Storage {
    persisted_files: bool,
}

impl FileDirectUploadHost for Storage {
    fn supports_persisted_files(&self) -> bool {
        self.persisted_files
    }

    fn presign_upload(
        &self,
        _: &RpcContext,
        request: FilePresignedUploadRequest,
    ) -> ProtocolResult<FilePresignedUploadResponse> {
        assert_eq!(request.expires_in, Some(60));
        Ok(FilePresignedUploadResponse {
            file_id: request.client_file_id,
            upload_url: "/put".into(),
            expires_at: 1234,
            method: "PUT".into(),
            ..Default::default()
        })
    }

    fn confirm_upload(
        &self,
        _: &RpcContext,
        request: FileConfirmUploadRequest,
    ) -> ProtocolResult<ConfirmedFile> {
        assert_eq!(request.etag.as_deref(), Some("test-etag"));
        Ok(confirmed_file(request.file_id))
    }
}

impl FileAccessHost for Storage {
    fn file_capabilities(&self, context: &RpcContext) -> ProtocolResult<FileCapabilities> {
        assert_eq!(context.app_id(), Some(42));
        Ok(FileCapabilities {
            storage_mode: FileStorageModeValue::FileStorageModeDirectS3,
            max_file_size: 200,
            allowed_mime_types: vec!["video/mp4".into()],
            multipart_threshold: 20,
            buckets: vec![FileBucketInfo {
                name: "videos".into(),
                policy: FileBucketPolicyValue::FileBucketPolicyPrivate as i32,
            }],
        })
    }

    fn check_md5(
        &self,
        context: &RpcContext,
        request: FileCheckMd5Request,
    ) -> ProtocolResult<Option<MatchingFile>> {
        assert_eq!(context.user_id(), Some(7));
        assert_eq!(request.bucket, "videos");
        Ok((request.md5 == "present").then(|| MatchingFile {
            file_id: "stored-file".into(),
            encryption_key: Some("test-key".into()),
        }))
    }

    fn presign_download(
        &self,
        _: &RpcContext,
        request: FilePresignedDownloadRequest,
    ) -> ProtocolResult<FilePresignedDownloadResponse> {
        Ok(FilePresignedDownloadResponse {
            file_id: request.file_id,
            download_url: "/get".into(),
            expires_at: 2345,
            method: "GET".into(),
            direct_url: None,
        })
    }
}

impl mp_im::protocol::file_access::FileDirectMultipartUploadHost for Storage {
    fn presign_multipart_init(
        &self,
        _: &RpcContext,
        request: FilePresignedMultipartInitRequest,
    ) -> ProtocolResult<FilePresignedMultipartInitResponse> {
        assert_eq!(request.size, 20);
        Ok(FilePresignedMultipartInitResponse {
            file_id: request.client_file_id,
            upload_id: "session-1".into(),
            part_size: 10,
            total_parts: 2,
            part_urls: vec![signed_part(1)],
        })
    }

    fn presign_multipart_refresh(
        &self,
        _: &RpcContext,
        request: FilePresignedMultipartRefreshRequest,
    ) -> ProtocolResult<FilePresignedMultipartRefreshResponse> {
        Ok(FilePresignedMultipartRefreshResponse {
            file_id: request.file_id,
            upload_id: request.upload_id,
            part_urls: request.part_numbers.into_iter().map(signed_part).collect(),
        })
    }

    fn confirm_multipart(
        &self,
        _: &RpcContext,
        request: FileConfirmMultipartRequest,
    ) -> ProtocolResult<ConfirmedFile> {
        assert_eq!(request.upload_id, "session-1");
        assert_eq!(request.parts[0].etag, "test-etag");
        Ok(confirmed_file(request.file_id))
    }
}

/// Makes a deterministic URL receipt for a stored part.
fn signed_part(part_number: i32) -> FilePresignedPartUrl {
    FilePresignedPartUrl {
        part_number,
        upload_url: format!("/part/{part_number}"),
        expires_at: 1234,
    }
}

/// Returns the path of a successfully completed test object.
fn confirmed_file(file_id: String) -> ConfirmedFile {
    ConfirmedFile {
        storage_path: format!("videos/{file_id}"),
        file_id,
        verified_mime_type: Some("audio/webm".into()),
    }
}

/// Calls the same handler interface used by the RPC registry.
fn call<R: Message + Default>(handler: impl RpcHandler, request: impl Message) -> R {
    let bytes = handler
        .handle(&context(handler.method_id()), &request.encode_to_vec())
        .unwrap();
    R::decode(bytes.as_slice()).unwrap()
}

/// Creates the verified app and account scope handed to the file host.
fn context(method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("file-access".into())
        .session_id(1)
        .device_id(9)
        .user_id(Some(7))
        .app_id(Some(42))
        .request_id(1)
        .method_id(method_id)
        .build()
}

/// A direct transfer client can discover storage, sign operations and confirm completion.
#[test]
fn file_access_handlers_keep_storage_receipts_and_database_fallbacks() {
    let host = Arc::new(Storage {
        persisted_files: true,
    });
    let cfg: FileGetFsConfigResponse = call(
        FileGetFsConfigHandler::new(host.clone()),
        FileGetFsConfigRequest {},
    );
    assert_eq!(
        cfg.storage_mode(),
        FileStorageModeValue::FileStorageModeDirectS3
    );
    assert_eq!(
        cfg.file_id_format(),
        FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket
    );
    assert_eq!(cfg.allowed_mime_types, ["video/mp4"]);
    assert_eq!(
        cfg.buckets[0].policy(),
        FileBucketPolicyValue::FileBucketPolicyPrivate
    );
    let make_md5_request = |md5: &str| FileCheckMd5Request {
        bucket: "videos".into(),
        md5: md5.into(),
    };
    let lookup: FileCheckMd5Response = call(
        FileCheckMd5Handler::new(host.clone()),
        make_md5_request("present"),
    );
    assert!(lookup.exists);
    assert_eq!(lookup.file_id.as_deref(), Some("stored-file"));
    assert_eq!(lookup.encryption_key.as_deref(), Some("test-key"));
    let missing: FileCheckMd5Response = call(
        FileCheckMd5Handler::new(host.clone()),
        make_md5_request("absent"),
    );
    assert_eq!(missing, FileCheckMd5Response::default());

    let upload: FilePresignedUploadResponse = call(
        FilePresignedUploadHandler::new(host.clone()),
        FilePresignedUploadRequest {
            client_file_id: "single".into(),
            expires_in: Some(60),
            ..Default::default()
        },
    );
    assert_eq!(upload.method, "PUT");
    assert_eq!(upload.expires_at, 1234);
    let download: FilePresignedDownloadResponse = call(
        FilePresignedDownloadHandler::new(host.clone()),
        FilePresignedDownloadRequest {
            file_id: upload.file_id.clone(),
            ..Default::default()
        },
    );
    assert_eq!(download.download_url, "/get");
    assert_eq!(download.method, "GET");

    let init: FilePresignedMultipartInitResponse = call(
        FilePresignedMultipartInitHandler::new(host.clone()),
        FilePresignedMultipartInitRequest {
            client_file_id: "multi".into(),
            size: 20,
            ..Default::default()
        },
    );
    assert_eq!(init.part_size, 10);
    assert_eq!(init.part_urls, [signed_part(1)]);
    let refresh: FilePresignedMultipartRefreshResponse = call(
        FilePresignedMultipartRefreshHandler::new(host.clone()),
        FilePresignedMultipartRefreshRequest {
            file_id: init.file_id.clone(),
            upload_id: init.upload_id.clone(),
            part_numbers: vec![2, 1],
            ..Default::default()
        },
    );
    assert_eq!(refresh.part_urls, [signed_part(2), signed_part(1)]);

    let single: FileConfirmUploadResponse = call(
        FileConfirmUploadHandler::new(host.clone()),
        FileConfirmUploadRequest {
            file_id: upload.file_id,
            etag: Some("test-etag".into()),
            ..Default::default()
        },
    );
    assert_eq!(single.status, "completed");
    assert_eq!(single.message.as_deref(), Some("videos/single"));
    assert_eq!(single.verified_mime_type.as_deref(), Some("audio/webm"));
    let multi: FileConfirmMultipartResponse = call(
        FileConfirmMultipartHandler::new(host),
        FileConfirmMultipartRequest {
            file_id: init.file_id,
            upload_id: init.upload_id,
            parts: vec![FilePartInfo {
                part_number: 1,
                etag: "test-etag".into(),
                size: None,
            }],
            ..Default::default()
        },
    );
    assert_eq!(multi.status, "completed");
    assert_eq!(multi.message.as_deref(), Some("videos/multi"));
    assert_eq!(multi.verified_mime_type.as_deref(), Some("audio/webm"));

    let host = Arc::new(Storage {
        persisted_files: false,
    });
    let lookup = FileCheckMd5Handler::new(host.clone());
    let invalid_protobuf = &[0xff];
    assert_eq!(
        lookup
            .handle(&context(lookup.method_id()), invalid_protobuf)
            .unwrap(),
        Vec::<u8>::new()
    );
    for (handler, expected) in [
        (
            Box::new(FileConfirmUploadHandler::new(host.clone())) as Box<dyn RpcHandler>,
            "confirm upload requires database feature",
        ),
        (
            Box::new(FileConfirmMultipartHandler::new(host)),
            "confirm multipart requires database feature",
        ),
    ] {
        assert!(matches!(
            handler.handle(&context(handler.method_id()), invalid_protobuf),
            Err(ProtocolError::RpcError { code: 501, message }) if message == expected
        ));
    }
}
