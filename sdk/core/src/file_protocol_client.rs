//! File protocol client
//!
//! 基于 im-protocol 的 `API_FILE_*` 方法（560~572）提供文件能力调用。

use std::sync::Arc;

use im_protocol::protocol::{
    ApiInvokeModeValue, ApiMethodId, ApiRequest, FileCheckMd5Request, FileCheckMd5Response,
    FileConfirmMultipartRequest, FileConfirmMultipartResponse, FileConfirmUploadRequest,
    FileConfirmUploadResponse, FileDownloadRequest, FileDownloadResponse, FileGetFsConfigRequest,
    FileGetFsConfigResponse, FileMultipartAbortRequest, FileMultipartAbortResponse,
    FileMultipartCompleteRequest, FileMultipartCompleteResponse, FileMultipartInitRequest,
    FileMultipartInitResponse, FileMultipartUploadPartRequest, FileMultipartUploadPartResponse,
    FilePresignedDownloadRequest, FilePresignedDownloadResponse, FilePresignedMultipartInitRequest,
    FilePresignedMultipartInitResponse, FilePresignedMultipartRefreshRequest,
    FilePresignedMultipartRefreshResponse, FilePresignedUploadRequest, FilePresignedUploadResponse,
    FileUploadRequest, FileUploadResponse,
};
use prost::Message;

use crate::errors::{Result, SdkError};
use crate::group_channel_session::SessionRpcTransport;
use crate::im_protocol_adapter::{
    FileProtocolRuntime, FileRuntimeDiagnostic, ProtocolClientRuntime,
};

const FILE_RPC_TIMEOUT_SECS: i32 = 300;

/// 协议文件客户端
#[derive(Clone)]
pub struct FileProtocolClient {
    rpc_transport: Arc<dyn SessionRpcTransport>,
    file_runtime: Option<Arc<FileProtocolRuntime>>,
}

impl std::fmt::Debug for FileProtocolClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileProtocolClient").finish_non_exhaustive()
    }
}

impl FileProtocolClient {
    /// 使用自定义 RPC transport 创建
    pub fn with_transport(rpc_transport: Arc<dyn SessionRpcTransport>) -> Self {
        Self {
            rpc_transport,
            file_runtime: None,
        }
    }

    /// 从协议 runtime 创建。
    ///
    /// 文件 RPC 不允许复用主消息 runtime。该旧入口保留为显式失败，
    /// 避免文件上传下载污染普通消息连接。
    #[deprecated(
        since = "0.1.0",
        note = "use from_file_runtime/with_transport with a dedicated file-transfer runtime"
    )]
    pub fn from_runtime(runtime: &ProtocolClientRuntime) -> Self {
        let _ = runtime;
        Self::with_transport(Arc::new(RejectedMainRuntimeFileTransport))
    }

    /// 从文件专用 runtime 创建
    pub fn from_file_runtime(runtime: &FileProtocolRuntime) -> Self {
        let file_runtime = Arc::new(runtime.clone());
        Self {
            rpc_transport: Arc::new(file_runtime.rpc_transport()),
            file_runtime: Some(file_runtime),
        }
    }

    /// Drain diagnostic events captured by the dedicated file runtime.
    pub fn drain_diagnostics(&self) -> Vec<FileRuntimeDiagnostic> {
        self.file_runtime
            .as_ref()
            .map(|runtime| runtime.drain_diagnostics())
            .unwrap_or_default()
    }

    async fn call_with_response<Req, Resp>(
        &self,
        method_id: ApiMethodId,
        request: Req,
    ) -> Result<Resp>
    where
        Req: Message,
        Resp: Message + Default,
    {
        let payload = request.encode_to_vec();
        let api_request = file_api_request(method_id, payload);
        let response = self
            .rpc_transport
            .call_api_request_with_response(api_request)
            .await?;
        Resp::decode(response.as_slice()).map_err(|err| {
            SdkError::Serialization(format!(
                "decode {} failed: {}",
                method_id.as_str_name(),
                err
            ))
        })
    }

    pub async fn get_fs_config(&self) -> Result<FileGetFsConfigResponse> {
        self.call_with_response(ApiMethodId::ApiFileGetFsConfig, FileGetFsConfigRequest {})
            .await
    }

    pub async fn check_md5(&self, request: FileCheckMd5Request) -> Result<FileCheckMd5Response> {
        self.call_with_response(ApiMethodId::ApiFileCheckMd5, request)
            .await
    }

    pub async fn upload(&self, request: FileUploadRequest) -> Result<FileUploadResponse> {
        self.call_with_response(ApiMethodId::ApiFileUpload, request)
            .await
    }

    pub async fn download(&self, request: FileDownloadRequest) -> Result<FileDownloadResponse> {
        self.call_with_response(ApiMethodId::ApiFileDownload, request)
            .await
    }

    pub async fn multipart_init(
        &self,
        request: FileMultipartInitRequest,
    ) -> Result<FileMultipartInitResponse> {
        self.call_with_response(ApiMethodId::ApiFileMultipartInit, request)
            .await
    }

    pub async fn multipart_upload_part(
        &self,
        request: FileMultipartUploadPartRequest,
    ) -> Result<FileMultipartUploadPartResponse> {
        self.call_with_response(ApiMethodId::ApiFileMultipartUploadPart, request)
            .await
    }

    pub async fn multipart_complete(
        &self,
        request: FileMultipartCompleteRequest,
    ) -> Result<FileMultipartCompleteResponse> {
        self.call_with_response(ApiMethodId::ApiFileMultipartComplete, request)
            .await
    }

    pub async fn multipart_abort(
        &self,
        request: FileMultipartAbortRequest,
    ) -> Result<FileMultipartAbortResponse> {
        self.call_with_response(ApiMethodId::ApiFileMultipartAbort, request)
            .await
    }

    pub async fn presigned_upload(
        &self,
        request: FilePresignedUploadRequest,
    ) -> Result<FilePresignedUploadResponse> {
        self.call_with_response(ApiMethodId::ApiFilePresignedUpload, request)
            .await
    }

    pub async fn presigned_download(
        &self,
        request: FilePresignedDownloadRequest,
    ) -> Result<FilePresignedDownloadResponse> {
        self.call_with_response(ApiMethodId::ApiFilePresignedDownload, request)
            .await
    }

    pub async fn presigned_multipart_init(
        &self,
        request: FilePresignedMultipartInitRequest,
    ) -> Result<FilePresignedMultipartInitResponse> {
        self.call_with_response(ApiMethodId::ApiFilePresignedMultipartInit, request)
            .await
    }

    pub async fn presigned_multipart_refresh(
        &self,
        request: FilePresignedMultipartRefreshRequest,
    ) -> Result<FilePresignedMultipartRefreshResponse> {
        self.call_with_response(ApiMethodId::ApiFilePresignedMultipartRefresh, request)
            .await
    }

    pub async fn confirm_upload(
        &self,
        request: FileConfirmUploadRequest,
    ) -> Result<FileConfirmUploadResponse> {
        self.call_with_response(ApiMethodId::ApiFileConfirmUpload, request)
            .await
    }

    pub async fn confirm_multipart(
        &self,
        request: FileConfirmMultipartRequest,
    ) -> Result<FileConfirmMultipartResponse> {
        self.call_with_response(ApiMethodId::ApiFileConfirmMultipart, request)
            .await
    }
}

fn file_api_request(method_id: ApiMethodId, params: Vec<u8>) -> ApiRequest {
    let now = crate::time::utc_now();
    ApiRequest {
        request_id: now.timestamp_micros(),
        method: method_id.as_str_name().to_string(),
        method_id: method_id as i32,
        params,
        request_time: now.timestamp_millis(),
        timeout: FILE_RPC_TIMEOUT_SECS,
        app_id: 0,
        invoke_mode: ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
        invoke_layer: 0,
        invoke_scope: None,
    }
}

#[derive(Debug, Default)]
struct RejectedMainRuntimeFileTransport;

#[async_trait::async_trait(?Send)]
impl SessionRpcTransport for RejectedMainRuntimeFileTransport {
    async fn call(&self, method_id: i32, _payload: Vec<u8>) -> Result<i64> {
        Err(SdkError::Config(format!(
            "file RPC method_id={method_id} requires a dedicated file-transfer runtime"
        )))
    }

    async fn call_with_response(&self, method_id: i32, _payload: Vec<u8>) -> Result<Vec<u8>> {
        Err(SdkError::Config(format!(
            "file RPC method_id={method_id} requires a dedicated file-transfer runtime"
        )))
    }

    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        Err(SdkError::Config(format!(
            "file RPC method_id={} requires a dedicated file-transfer runtime",
            request.method_id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use im_protocol::protocol::{
        ApiInvokeModeValue, ApiRequest, FileBucketInfo, FileBucketPolicyValue, FileIdFormatValue,
    };
    use im_protocol::protocol::{FilePartInfo, FilePresignedPartUrl};

    struct MockTransport {
        last_method: Mutex<Option<i32>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                last_method: Mutex::new(None),
            }
        }
    }

    struct RecordingApiRequestTransport {
        last_request: Mutex<Option<ApiRequest>>,
    }

    impl RecordingApiRequestTransport {
        fn new() -> Self {
            Self {
                last_request: Mutex::new(None),
            }
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for RecordingApiRequestTransport {
        async fn call(&self, method_id: i32, _payload: Vec<u8>) -> Result<i64> {
            Err(SdkError::InternalError(format!(
                "unexpected raw file rpc call for method_id={method_id}"
            )))
        }

        async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
            *self.last_request.lock().expect("poison") = Some(request);
            Ok(FileGetFsConfigResponse::default().encode_to_vec())
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for MockTransport {
        async fn call(&self, method_id: i32, _payload: Vec<u8>) -> Result<i64> {
            *self.last_method.lock().expect("poison") = Some(method_id);
            Ok(1)
        }

        async fn call_with_response(&self, method_id: i32, _payload: Vec<u8>) -> Result<Vec<u8>> {
            *self.last_method.lock().expect("poison") = Some(method_id);

            if method_id == ApiMethodId::ApiFileGetFsConfig as i32 {
                let response = FileGetFsConfigResponse {
                    storage_mode: 1,
                    max_file_size: 1024,
                    allowed_mime_types: vec!["image/png".to_string()],
                    multipart_threshold: 512,
                    buckets: vec![FileBucketInfo {
                        name: "public".to_string(),
                        policy: FileBucketPolicyValue::FileBucketPolicyPublic as i32,
                    }],
                    file_id_format: FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket
                        as i32,
                };
                return Ok(response.encode_to_vec());
            }

            if method_id == ApiMethodId::ApiFileMultipartUploadPart as i32 {
                let response = FileMultipartUploadPartResponse {
                    part: Some(FilePartInfo {
                        part_number: 1,
                        etag: "etag-1".to_string(),
                        size: Some(10),
                    }),
                };
                return Ok(response.encode_to_vec());
            }

            if method_id == ApiMethodId::ApiFilePresignedMultipartRefresh as i32 {
                let response = FilePresignedMultipartRefreshResponse {
                    file_id: "fid".to_string(),
                    upload_id: "uid".to_string(),
                    part_urls: vec![FilePresignedPartUrl {
                        part_number: 2,
                        upload_url: "https://storage.example.test/part-2".to_string(),
                        expires_at: 123,
                    }],
                };
                return Ok(response.encode_to_vec());
            }

            Err(SdkError::api(500, "unexpected method".to_string()))
        }
    }

    #[tokio::test]
    async fn get_fs_config_uses_api_file_method() {
        let transport = Arc::new(MockTransport::new());
        let client = FileProtocolClient::with_transport(transport.clone());

        let response = client.get_fs_config().await.expect("get fs config");
        assert_eq!(response.max_file_size, 1024);
        assert_eq!(
            *transport.last_method.lock().expect("poison"),
            Some(ApiMethodId::ApiFileGetFsConfig as i32)
        );
    }

    #[tokio::test]
    async fn file_rpc_request_forces_without_updates() {
        let transport = Arc::new(RecordingApiRequestTransport::new());
        let client = FileProtocolClient::with_transport(transport.clone());

        let _ = client.get_fs_config().await.expect("get fs config");

        let request = transport
            .last_request
            .lock()
            .expect("poison")
            .clone()
            .expect("api request");
        assert_eq!(request.method_id, ApiMethodId::ApiFileGetFsConfig as i32);
        assert_eq!(
            request.invoke_mode,
            ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
        );
        assert_eq!(request.invoke_layer, 0);
    }

    #[test]
    fn drain_diagnostics_without_file_runtime_is_empty() {
        let transport = Arc::new(MockTransport::new());
        let client = FileProtocolClient::with_transport(transport);

        assert!(client.drain_diagnostics().is_empty());
    }

    #[tokio::test]
    async fn multipart_upload_part_decodes_response() {
        let transport = Arc::new(MockTransport::new());
        let client = FileProtocolClient::with_transport(transport.clone());

        let response = client
            .multipart_upload_part(FileMultipartUploadPartRequest {
                file_id: "fid".to_string(),
                upload_id: "uid".to_string(),
                part_number: 1,
                part_data: vec![1, 2, 3],
            })
            .await
            .expect("multipart upload part");

        assert_eq!(
            response.part.as_ref().map(|p| p.etag.as_str()),
            Some("etag-1")
        );
        assert_eq!(
            *transport.last_method.lock().expect("poison"),
            Some(ApiMethodId::ApiFileMultipartUploadPart as i32)
        );
    }

    #[tokio::test]
    async fn presigned_multipart_refresh_uses_api_file_method() {
        let transport = Arc::new(MockTransport::new());
        let client = FileProtocolClient::with_transport(transport.clone());

        let response = client
            .presigned_multipart_refresh(FilePresignedMultipartRefreshRequest {
                bucket: "default".to_string(),
                file_id: "fid".to_string(),
                upload_id: "uid".to_string(),
                part_numbers: vec![2],
                expires_in: Some(900),
            })
            .await
            .expect("refresh part urls");

        assert_eq!(response.part_urls.len(), 1);
        assert_eq!(response.part_urls[0].part_number, 2);
        assert_eq!(
            *transport.last_method.lock().expect("poison"),
            Some(ApiMethodId::ApiFilePresignedMultipartRefresh as i32)
        );
    }
}
