#![cfg(feature = "server")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use im_protocol::protocol::{
    input_file_location, upload_file, ApiMethodId, FileMultipartCompleteRequest,
    FileMultipartUploadPartRequest, FilePartInfo, FileStorageModeValue,
    InputDocumentFileLocationCtor, InputFileLocation, UploadGetFileRequest, UploadGetFileResponse,
    UploadSaveFilePartRequest, UploadSaveFilePartResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_im::protocol::file_multipart::MultipartUploadSession;
use mp_im::protocol::file_transfer::FileTransferActor;
use mp_im::protocol::legacy_upload::{legacy_upload_handlers, LegacyUploadHost};
use prost::Message;
use uuid::Uuid;

#[derive(Default)]
struct Store {
    state: Mutex<Stored>,
}

#[derive(Default)]
struct Stored {
    starts: usize,
    part_writes: usize,
    fail_next_completion: bool,
    payloads: HashMap<String, Vec<u8>>,
}

impl LegacyUploadHost for Store {
    fn actor(&self, context: &RpcContext) -> ProtocolResult<FileTransferActor> {
        let user_id = context.user_id().unwrap();
        Ok(FileTransferActor {
            tenant_id: Uuid::parse_str(context.tenant_id().unwrap()).unwrap(),
            user_id,
        })
    }

    fn buckets(&self) -> ProtocolResult<Vec<String>> {
        Ok(vec!["private".into()])
    }

    fn start(
        &self,
        actor: FileTransferActor,
        bucket: &str,
        client_file_id: &str,
    ) -> ProtocolResult<MultipartUploadSession> {
        assert_eq!(bucket, "private");
        assert_eq!(client_file_id, "legacy-file-1");
        let mut stored = self.state.lock().unwrap();
        stored.starts += 1;
        let file_id = format!("{}-{}", actor.user_id, stored.starts);
        Ok(MultipartUploadSession {
            upload_id: format!("session-{file_id}"),
            file_id,
            part_size: 8,
            total_parts: 1,
            storage_mode: FileStorageModeValue::FileStorageModeLocal,
            media_relation: None,
        })
    }

    fn save_part(&self, request: FileMultipartUploadPartRequest) -> ProtocolResult<FilePartInfo> {
        assert_eq!(request.part_number, 1);
        let mut stored = self.state.lock().unwrap();
        stored.part_writes += 1;
        let size = request.part_data.len() as i64;
        stored.payloads.insert(request.file_id, request.part_data);
        Ok(FilePartInfo {
            part_number: 1,
            etag: "receipt-1".into(),
            size: Some(size),
        })
    }

    fn complete(&self, request: FileMultipartCompleteRequest) -> ProtocolResult<()> {
        assert_eq!(request.bucket, "private");
        assert_eq!(request.parts[0].etag, "receipt-1");
        let mut stored = self.state.lock().unwrap();
        if std::mem::take(&mut stored.fail_next_completion) {
            return Err(ProtocolError::RpcError {
                code: 503,
                message: "storage temporarily unavailable".into(),
            });
        }
        Ok(())
    }

    fn read_range(
        &self,
        _actor: FileTransferActor,
        file_id: &str,
        bucket: &str,
        start: i64,
        end: i64,
    ) -> ProtocolResult<Vec<u8>> {
        if bucket == "private" {
            if let Some(payload) = self.state.lock().unwrap().payloads.get(file_id) {
                return Ok(payload[start as usize..=end as usize].to_vec());
            }
        }
        Err(ProtocolError::RpcError {
            code: 404,
            message: "object missing".into(),
        })
    }
}

/// Builds the authenticated scope for a registered compatibility method.
fn context(method: ApiMethodId, tenant_id: u128, app_id: i64, user_id: i64) -> RpcContext {
    RpcContext::builder()
        .connection_id("legacy-upload".into())
        .session_id(1)
        .device_id(9)
        .user_id(Some(user_id))
        .tenant_id(Some(Uuid::from_u128(tenant_id).to_string()))
        .app_id(Some(app_id))
        .request_id(42)
        .method_id(method as i32)
        .build()
}

/// Reads a legacy alias through the same handler registry that processed the upload.
fn read(
    handler: &dyn RpcHandler,
    tenant_id: u128,
    app_id: i64,
    user_id: i64,
) -> ProtocolResult<Vec<u8>> {
    let request = UploadGetFileRequest {
        location: Some(InputFileLocation {
            kind: Some(input_file_location::Kind::InputDocumentFileLocation(
                InputDocumentFileLocationCtor {
                    id: "legacy-file-1".into(),
                    ..Default::default()
                },
            )),
        }),
        limit: 2,
        ..Default::default()
    };
    let response = handler.handle(
        &context(ApiMethodId::ApiUploadGetfile, tenant_id, app_id, user_id),
        &request.encode_to_vec(),
    )?;
    let result = UploadGetFileResponse::decode(response.as_slice())
        .unwrap()
        .result
        .unwrap();
    match result.kind.unwrap() {
        upload_file::Kind::UploadFile(file) => Ok(file.bytes),
        _ => panic!("expected file payload"),
    }
}

/// Scoped legacy IDs can be reused, and a failed finalization retains the accepted part.
#[test]
fn scoped_upload_retries_only_finalization_and_routes_its_own_alias() {
    let host = Arc::new(Store::default());
    let handlers: HashMap<_, _> = legacy_upload_handlers(host.clone())
        .into_iter()
        .map(|(meta, handler)| {
            assert!(meta.requires_auth);
            (meta.method_id, handler)
        })
        .collect();
    assert_eq!(handlers.len(), 8);
    let upload = &handlers[&(ApiMethodId::ApiUploadSavefilepart as i32)];
    let download = &handlers[&(ApiMethodId::ApiUploadGetfile as i32)];
    let make_part = |bytes: &[u8]| {
        UploadSaveFilePartRequest {
            file_id: "legacy-file-1".into(),
            file_part: 0,
            bytes: bytes.to_vec(),
        }
        .encode_to_vec()
    };

    let same_file = make_part(b"aa");
    let first_scope = context(ApiMethodId::ApiUploadSavefilepart, 5, 42, 7);
    host.state.lock().unwrap().fail_next_completion = true;
    assert!(matches!(
        upload.handle(&first_scope, &same_file),
        Err(ProtocolError::RpcError { code: 503, .. })
    ));
    let response = upload.handle(&first_scope, &same_file).unwrap();
    assert!(
        UploadSaveFilePartResponse::decode(response.as_slice())
            .unwrap()
            .result
    );
    assert_eq!(read(download.as_ref(), 5, 42, 9).unwrap(), b"aa");
    assert!(matches!(
        read(download.as_ref(), 6, 42, 9),
        Err(ProtocolError::RpcError { code: 404, .. })
    ));
    for (tenant, app, user, payload) in [(5, 42, 8, b"bb"), (5, 43, 7, b"cc"), (6, 42, 7, b"dd")] {
        upload
            .handle(
                &context(ApiMethodId::ApiUploadSavefilepart, tenant, app, user),
                &make_part(payload),
            )
            .unwrap();
        assert_eq!(read(download.as_ref(), tenant, app, user).unwrap(), payload);
    }
    assert_eq!(read(download.as_ref(), 5, 42, 7).unwrap(), b"aa");
    assert!(matches!(
        read(download.as_ref(), 5, 42, 9),
        Err(ProtocolError::RpcError { code: 404, .. })
    ));
    let stored = host.state.lock().unwrap();
    assert_eq!(stored.starts, 4);
    assert_eq!(stored.part_writes, 4);
}
