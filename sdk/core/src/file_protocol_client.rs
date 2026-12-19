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

mod attachment_upload;
pub use attachment_upload::{AttachmentMultipartCheckpoint, AttachmentMultipartPut};

const FILE_RPC_TIMEOUT_SECS: i32 = 300;
const ATTACHMENT_RANGE_BYTES: i64 = 256 * 1024;
const MAX_ATTACHMENT_BYTES: i64 = 32 * 1024 * 1024;

#[cfg(test)]
mod attachment_contract {
    use super::*;
    use std::sync::Mutex;

    struct Ranges {
        requests: Mutex<Vec<FileDownloadRequest>>,
        incorrect: bool,
        total_size: i64,
        denied_start: Option<i64>,
    }

    impl Default for Ranges {
        /// Provides the original two-chunk fixture with uninterrupted access.
        fn default() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                incorrect: false,
                total_size: 262_145,
                denied_start: None,
            }
        }
    }

    #[async_trait::async_trait(?Send)]
    impl SessionRpcTransport for Ranges {
        /// Records range RPCs and returns controlled storage responses.
        async fn call(&self, _: i32, _: Vec<u8>) -> Result<i64> {
            Err(SdkError::Config("unexpected fire-and-forget call".into()))
        }

        /// Returns the fixture's policy result and bytes for the requested range.
        async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
            assert_eq!(request.method_id, ApiMethodId::ApiFileDownload as i32);
            assert_eq!(
                request.invoke_mode,
                ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
            );
            let decoded = FileDownloadRequest::decode(request.params.as_slice()).unwrap();
            let (start, end) = (decoded.range_start.unwrap(), decoded.range_end.unwrap());
            self.requests.lock().unwrap().push(decoded);
            if self.denied_start == Some(start) {
                return Err(SdkError::api_failure(
                    404,
                    "ATTACHMENT_NOT_AVAILABLE".into(),
                ));
            }
            Ok(FileDownloadResponse {
                data: (start..=end)
                    .map(|position| (position % 251) as u8)
                    .collect(),
                content_type: Some("audio/wav".into()),
                range_start: Some(start),
                range_end: Some(end - i64::from(self.incorrect)),
                total_size: Some(self.total_size),
                is_partial: true,
                ..Default::default()
            }
            .encode_to_vec())
        }
    }

    /// Uses the file-only bearer and checks both inclusive boundaries at the transport threshold.
    #[tokio::test]
    async fn should_assemble_a_message_attachment_from_exact_authorized_ranges() {
        let mock = Arc::new(Ranges::default());
        let file = FileProtocolClient::with_transport(mock.clone());
        let bytes = file
            .download_attachment("7f68b841-9d19-4773-8dd3-d2117967f4e9", 262_145, "audio/wav")
            .await
            .unwrap();
        assert_eq!(
            bytes,
            (0..262_145).map(|n| (n % 251) as u8).collect::<Vec<_>>()
        );
        let requests = mock.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            (requests[0].range_start, requests[0].range_end),
            (Some(0), Some(262_143))
        );
        assert_eq!(
            (requests[1].range_start, requests[1].range_end),
            (Some(262_144), Some(262_144))
        );
        assert_eq!(requests[0].bucket.as_deref(), Some("private"));
    }

    /// A changed range is a failed download and does not request the next range.
    #[tokio::test]
    async fn should_reject_a_changed_attachment_range_without_returning_partial_bytes() {
        let mock = Arc::new(Ranges {
            incorrect: true,
            ..Ranges::default()
        });
        let file = FileProtocolClient::with_transport(mock.clone());
        let result = file
            .download_attachment("7f68b841-9d19-4773-8dd3-d2117967f4e9", 262_145, "audio/wav")
            .await;
        assert!(matches!(
            result,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::Serialization(_),
                ..
            })
        ));
        assert_eq!(mock.requests.lock().unwrap().len(), 1);
    }

    /// Requests only the byte interval needed by a reader seeking within a message attachment.
    #[tokio::test]
    async fn should_download_only_the_requested_attachment_interval() {
        let mock = Arc::new(Ranges::default());
        let file = FileProtocolClient::with_transport(mock.clone());
        let bytes = file
            .download_attachment_range(
                "7f68b841-9d19-4773-8dd3-d2117967f4e9",
                262_145,
                "audio/wav",
                262_142..=262_144,
            )
            .await
            .unwrap();
        assert_eq!(
            bytes,
            (262_142..=262_144)
                .map(|n| (n % 251) as u8)
                .collect::<Vec<_>>()
        );
        let requests = mock.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            (
                requests[0].range_start,
                requests[0].range_end,
                requests[0].bucket.as_deref()
            ),
            (Some(262_142), Some(262_144), Some("private"))
        );
    }

    /// A browser read batch uses one file transport and preserves authorization at each wire chunk.
    #[tokio::test]
    async fn should_recheck_access_for_each_chunk_of_a_media_batch() {
        let start = 762_267;
        let size = 2_097_196;
        let end = start + 4 * ATTACHMENT_RANGE_BYTES - 1;
        let file_id = "7f68b841-9d19-4773-8dd3-d2117967f4e9";
        for denied_start in [None, Some(start + 2 * ATTACHMENT_RANGE_BYTES)] {
            let mock = Arc::new(Ranges {
                total_size: size,
                denied_start,
                ..Ranges::default()
            });
            let file = FileProtocolClient::with_transport(mock.clone());
            let result = file
                .download_attachment_range(file_id, size, "audio/wav", start..=end)
                .await;
            let expected_chunks = if denied_start.is_some() {
                assert!(matches!(
                    result,
                    Err(SdkError {
                        diagnostic: crate::SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ));
                3
            } else {
                let bytes = result.unwrap();
                assert!(bytes
                    .iter()
                    .copied()
                    .eq((start..=end).map(|position| (position % 251) as u8)));
                4
            };
            let requests = mock.requests.lock().unwrap();
            assert_eq!(requests.len(), expected_chunks);
            for (index, request) in requests.iter().enumerate() {
                let first = start + index as i64 * ATTACHMENT_RANGE_BYTES;
                assert_eq!(request.file_id, file_id);
                assert_eq!(request.bucket.as_deref(), Some("private"));
                assert_eq!(request.range_start, Some(first));
                assert_eq!(request.range_end, Some(first + ATTACHMENT_RANGE_BYTES - 1));
            }
        }
    }

    /// Rejects out-of-bounds and empty requests before starting a transfer.
    #[tokio::test]
    async fn should_reject_invalid_attachment_intervals_without_requesting_file_bytes() {
        let mock = Arc::new(Ranges::default());
        let file = FileProtocolClient::with_transport(mock.clone());
        let mut exhausted = 3..=3;
        assert_eq!(exhausted.next(), Some(3));
        let reversed = std::ops::RangeInclusive::new(3, 2);
        for requested in [-1..=0, reversed, 262_144..=262_145, exhausted] {
            let result = file
                .download_attachment_range(
                    "7f68b841-9d19-4773-8dd3-d2117967f4e9",
                    262_145,
                    "audio/wav",
                    requested,
                )
                .await;
            assert!(matches!(
                result,
                Err(SdkError {
                    diagnostic: crate::SdkErrorKind::Config(_),
                    ..
                })
            ));
        }
        assert!(mock.requests.lock().unwrap().is_empty());
    }
}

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

    /// Reads a private message attachment and validates every inclusive range against its metadata.
    pub async fn download_attachment(
        &self,
        file_id: &str,
        size: i64,
        mime: &str,
    ) -> Result<Vec<u8>> {
        self.download_attachment_range(file_id, size, mime, 0..=size.saturating_sub(1))
            .await
    }

    /// Reads an inclusive byte interval and verifies every authorized response against message metadata.
    pub async fn download_attachment_range(
        &self,
        file_id: &str,
        size: i64,
        mime: &str,
        requested: std::ops::RangeInclusive<i64>,
    ) -> Result<Vec<u8>> {
        if uuid::Uuid::parse_str(file_id).map_or(true, |id| id.is_nil())
            || !(1..=MAX_ATTACHMENT_BYTES).contains(&size)
            || mime.is_empty()
        {
            return Err(SdkError::Config(
                "invalid message attachment metadata".into(),
            ));
        }
        if requested.is_empty() || *requested.start() < 0 || *requested.end() >= size {
            return Err(SdkError::Config("range outside message attachment".into()));
        }
        let (mut start, last) = requested.into_inner();
        let length = last - start + 1;
        tracing::debug!(
            size,
            start,
            last,
            "reading private IM attachment in bounded ranges"
        );
        let mut bytes = Vec::with_capacity(length as usize);
        while start <= last {
            let end = (start + ATTACHMENT_RANGE_BYTES - 1).min(last);
            let range = self
                .download(FileDownloadRequest {
                    file_id: file_id.to_owned(),
                    bucket: Some("private".into()),
                    range_start: Some(start),
                    range_end: Some(end),
                    ..Default::default()
                })
                .await?;
            if !range.is_partial
                || range.range_start != Some(start)
                || range.range_end != Some(end)
                || range.total_size != Some(size)
                || range.content_type.as_deref() != Some(mime)
                || range.data.len() as i64 != end - start + 1
            {
                return Err(SdkError::Serialization(
                    "attachment response does not match its requested range or metadata".into(),
                ));
            }
            bytes.extend(range.data);
            start = end + 1;
        }
        tracing::debug!(length, "validated private IM attachment interval");
        Ok(bytes)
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
