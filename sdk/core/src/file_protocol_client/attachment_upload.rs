use super::*;
use im_protocol::{
    attachment_media::standalone_attachment_mime,
    protocol::{FilePartInfo, FilePresignedPartUrl, MediaType},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::Future;

const DIRECT_PART_BYTES: usize = 5 * 1024 * 1024;

/// In-memory progress for retrying one immutable attachment upload in the same workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentMultipartCheckpoint {
    /// Server-confirmed attachment ID.
    pub file_id: String,
    /// Server-confirmed opaque upload handle.
    pub upload_id: String,
    /// ETags for contiguous accepted parts, beginning with part one.
    pub etags: Vec<String>,
}

/// Short-lived permission and file slice for one directly uploaded part.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentMultipartPut {
    /// Attachment namespace to which this PUT must be confined.
    pub file_id: String,
    /// Signed object-store URL for this part.
    pub url: String,
    /// Exact one-based part number.
    pub part_number: i32,
    /// Unix seconds until the grant expires.
    pub expires_at: i64,
    /// Offset of these bytes in the original file.
    pub offset: usize,
    /// Exact size of this part in bytes.
    pub length: usize,
}

impl FileProtocolClient {
    /// Transfers a private attachment as direct storage parts and retains accepted ETags across retries.
    pub async fn upload_message_attachment_direct_multipart<F>(
        &self,
        request: FileUploadRequest,
        resume: Option<AttachmentMultipartCheckpoint>,
        mut put: impl FnMut(AttachmentMultipartPut) -> F,
        cancelled: impl Fn() -> bool,
        progress: impl Fn(usize),
        checkpoint: impl Fn(&AttachmentMultipartCheckpoint),
    ) -> Result<(String, MediaType)>
    where
        F: Future<Output = Result<String>>,
    {
        let mime = attachment_mime(&request)?;
        let check_running = || {
            if cancelled() {
                Err(SdkError::operation_cancelled())
            } else {
                Ok(())
            }
        };
        check_running()?;
        let size = request.data.len();
        let total_parts = size.div_ceil(DIRECT_PART_BYTES);
        let session = self
            .presigned_multipart_init(FilePresignedMultipartInitRequest {
                bucket: request.bucket.clone(),
                filename: request.filename,
                size: size as i64,
                client_file_id: request.client_file_id,
                conversation: request.conversation,
                sha256: Some(Sha256::digest(&request.data).to_vec()),
                ..Default::default()
            })
            .await?;
        if !valid_id(&session.file_id) || !valid_id(&session.upload_id) {
            return Err(invalid_receipt());
        }
        let mut state = match resume {
            Some(saved)
                if saved.file_id == session.file_id
                    && saved.upload_id == session.upload_id
                    && saved.etags.len() <= total_parts
                    && saved.etags.iter().all(|etag| valid_part_etag(etag)) =>
            {
                saved
            }
            Some(_) => return Err(invalid_receipt()),
            None => AttachmentMultipartCheckpoint {
                file_id: session.file_id,
                upload_id: session.upload_id,
                etags: Vec::new(),
            },
        };
        let result = async {
            check_running()?;
            if session.part_size != DIRECT_PART_BYTES as u64
                || session.total_parts != total_parts as i32
                || (!session.part_urls.is_empty()
                    && (session.part_urls.len() != total_parts
                        || session
                            .part_urls
                            .iter()
                            .enumerate()
                            .any(|(index, grant)| !valid_part_grant(grant, index as i32 + 1))))
                || (session.part_urls.is_empty() && state.etags.len() != total_parts)
            {
                return Err(invalid_receipt());
            }
            checkpoint(&state);
            let already_uploaded = (state.etags.len() * DIRECT_PART_BYTES).min(size);
            if already_uploaded != 0 {
                progress(already_uploaded);
            }
            for (index, grant) in session
                .part_urls
                .into_iter()
                .enumerate()
                .skip(state.etags.len())
            {
                check_running()?;
                let offset = index * DIRECT_PART_BYTES;
                let length = (size - offset).min(DIRECT_PART_BYTES);
                let number = grant.part_number;
                let mut receipt = put(part_put(&state.file_id, grant, offset, length)).await;
                check_running()?;
                if matches!(
                    receipt,
                    Err(SdkError {
                        diagnostic: crate::SdkErrorKind::Network(_),
                        ..
                    })
                ) {
                    let renewed = self
                        .refresh_attachment_part(&state, &request.bucket, number)
                        .await;
                    check_running()?;
                    receipt = put(part_put(&state.file_id, renewed?, offset, length)).await;
                    check_running()?;
                }
                let etag = receipt?;
                if !valid_part_etag(&etag) {
                    return Err(invalid_receipt());
                }
                state.etags.push(etag);
                checkpoint(&state);
                progress(offset + length);
            }
            check_running()?;
            let parts = state
                .etags
                .iter()
                .enumerate()
                .map(|(index, etag)| FilePartInfo {
                    part_number: index as i32 + 1,
                    etag: etag.clone(),
                    size: Some((size - index * DIRECT_PART_BYTES).min(DIRECT_PART_BYTES) as i64),
                })
                .collect();
            let confirmed = self
                .confirm_multipart(FileConfirmMultipartRequest {
                    bucket: request.bucket,
                    file_id: state.file_id.clone(),
                    upload_id: state.upload_id.clone(),
                    parts,
                    ..Default::default()
                })
                .await?;
            if confirmed.status != "completed" || confirmed.file_id != state.file_id {
                return Err(invalid_receipt());
            }
            Ok((
                state.file_id.clone(),
                attachment_kind(mime, confirmed.verified_mime_type.as_deref()),
            ))
        }
        .await;
        if cancelled() {
            let _ = self
                .abort_direct_attachment_multipart(&state.file_id, &state.upload_id)
                .await;
            return Err(SdkError::operation_cancelled());
        }
        result
    }

    /// Obtains one renewed part URL without replacing the authorized storage session.
    async fn refresh_attachment_part(
        &self,
        state: &AttachmentMultipartCheckpoint,
        bucket: &str,
        number: i32,
    ) -> Result<FilePresignedPartUrl> {
        let response = self
            .presigned_multipart_refresh(FilePresignedMultipartRefreshRequest {
                bucket: bucket.into(),
                file_id: state.file_id.clone(),
                upload_id: state.upload_id.clone(),
                part_numbers: vec![number],
                expires_in: None,
            })
            .await?;
        if response.file_id != state.file_id
            || response.upload_id != state.upload_id
            || response.part_urls.len() != 1
        {
            return Err(invalid_receipt());
        }
        response
            .part_urls
            .into_iter()
            .next()
            .filter(|grant| valid_part_grant(grant, number))
            .ok_or_else(invalid_receipt)
    }

    /// Cancels a previously staged direct attachment on the current authenticated file connection.
    pub async fn abort_direct_attachment_multipart(
        &self,
        file_id: &str,
        upload_id: &str,
    ) -> Result<()> {
        if !valid_id(file_id) || !valid_id(upload_id) {
            return Err(invalid_receipt());
        }
        let receipt = self
            .multipart_abort(FileMultipartAbortRequest {
                bucket: "private".into(),
                file_id: file_id.into(),
                upload_id: upload_id.into(),
            })
            .await?;
        if !receipt.success {
            return Err(invalid_receipt());
        }
        Ok(())
    }

    /// Stages the object via the host's browser transport and then confirms it through Wire2.
    pub async fn upload_message_attachment_direct<F>(
        &self,
        request: FileUploadRequest,
        put: impl FnOnce(FilePresignedUploadResponse) -> F,
        cancelled: impl Fn() -> bool,
        progress: impl Fn(usize),
    ) -> Result<(String, MediaType)>
    where
        F: Future<Output = Result<Option<String>>>,
    {
        let mime = attachment_mime(&request)?;
        if cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        let size = request.data.len();
        let digest = Sha256::digest(request.data);
        let grant = self
            .presigned_upload(FilePresignedUploadRequest {
                bucket: request.bucket.clone(),
                filename: request.filename,
                size: size as i64,
                client_file_id: request.client_file_id,
                conversation: request.conversation,
                sha256: Some(digest.to_vec()),
                ..Default::default()
            })
            .await?;
        if grant.method != "PUT"
            || grant.upload_url.is_empty()
            || uuid::Uuid::parse_str(&grant.file_id).map_or(true, |id| id.is_nil())
        {
            return Err(invalid_receipt());
        }
        if cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        tracing::debug!(size, "received private attachment PUT grant");
        let file_id = grant.file_id.clone();
        let put_result = put(grant).await;
        if cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        let confirmed = self
            .confirm_upload(FileConfirmUploadRequest {
                bucket: request.bucket,
                file_id: file_id.clone(),
                etag: put_result?,
                ..Default::default()
            })
            .await?;
        if cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        if confirmed.status != "completed" || confirmed.file_id != file_id {
            return Err(invalid_receipt());
        }
        tracing::debug!(size, "confirmed staged direct attachment");
        progress(size);
        Ok((
            file_id,
            attachment_kind(mime, confirmed.verified_mime_type.as_deref()),
        ))
    }

    /// Stages and confirms one private attachment for a stable client upload ID.
    pub async fn upload_message_attachment(
        &self,
        request: FileUploadRequest,
        cancelled: impl Fn() -> bool,
        progress: impl Fn(usize),
    ) -> Result<(String, MediaType)> {
        let size = request.data.len();
        let mime = attachment_mime(&request)?;
        if cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        tracing::debug!(size, "staging scoped IM attachment");
        let (file_id, verified_mime) = if size <= ATTACHMENT_RANGE_BYTES as usize {
            let response = self.upload(request).await?;
            if response.file_size != size as i64 || response.download_url.is_some() {
                return Err(invalid_receipt());
            }
            progress(size);
            (response.file_id, response.verified_mime_type)
        } else {
            let completed = self
                .upload_attachment_parts(request, &cancelled, &progress)
                .await?;
            (completed.file_id, completed.verified_mime_type)
        };
        if cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        if uuid::Uuid::parse_str(&file_id).map_or(true, |id| id.is_nil()) {
            return Err(invalid_receipt());
        }
        tracing::debug!(size, "confirmed scoped IM attachment");
        Ok((file_id, attachment_kind(mime, verified_mime.as_deref())))
    }

    /// Replays the same immutable upload intent and receives a matching receipt for each part.
    async fn upload_attachment_parts(
        &self,
        request: FileUploadRequest,
        cancelled: &impl Fn() -> bool,
        progress: &impl Fn(usize),
    ) -> Result<FileMultipartCompleteResponse> {
        let session = self
            .multipart_init(FileMultipartInitRequest {
                bucket: request.bucket.clone(),
                filename: request.filename,
                size: request.data.len() as i64,
                client_file_id: request.client_file_id,
                conversation: request.conversation,
                sha256: Some(Sha256::digest(&request.data).to_vec()),
                ..Default::default()
            })
            .await?;
        let chunk_size = ATTACHMENT_RANGE_BYTES as usize;
        let part_count = request.data.len().div_ceil(chunk_size);
        if session.part_size != chunk_size as u64
            || session.total_parts != part_count as i32
            || uuid::Uuid::parse_str(&session.file_id).map_or(true, |id| id.is_nil())
            || uuid::Uuid::parse_str(&session.upload_id).map_or(true, |id| id.is_nil())
        {
            return Err(invalid_receipt());
        }
        let mut parts = Vec::with_capacity(part_count);
        for (index, chunk) in request.data.chunks(chunk_size).enumerate() {
            if cancelled() {
                self.abort_attachment_parts(&session, &request.bucket).await;
                return Err(SdkError::operation_cancelled());
            }
            let part_number = index as i32 + 1;
            let response = self
                .multipart_upload_part(FileMultipartUploadPartRequest {
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    part_number,
                    part_data: chunk.to_vec(),
                })
                .await;
            if cancelled() {
                self.abort_attachment_parts(&session, &request.bucket).await;
                return Err(SdkError::operation_cancelled());
            }
            let part = response?.part.ok_or_else(invalid_receipt)?;
            if part.part_number != part_number
                || part.size != Some(chunk.len() as i64)
                || part.etag != hex::encode(Sha256::digest(chunk))
            {
                return Err(invalid_receipt());
            }
            parts.push(part);
            progress(index * chunk_size + chunk.len());
        }
        if cancelled() {
            self.abort_attachment_parts(&session, &request.bucket).await;
            return Err(SdkError::operation_cancelled());
        }
        let completed = self
            .multipart_complete(FileMultipartCompleteRequest {
                file_id: session.file_id.clone(),
                upload_id: session.upload_id,
                bucket: request.bucket,
                parts,
            })
            .await?;
        if completed.file_id != session.file_id {
            return Err(invalid_receipt());
        }
        Ok(completed)
    }

    /// Releases an interrupted staging session when its file bearer still responds.
    async fn abort_attachment_parts(&self, session: &FileMultipartInitResponse, bucket: &str) {
        let _ = self
            .multipart_abort(FileMultipartAbortRequest {
                file_id: session.file_id.clone(),
                upload_id: session.upload_id.clone(),
                bucket: bucket.to_owned(),
            })
            .await;
    }
}

/// Accepts only canonical UUIDs from the attachment gateway.
fn valid_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| !id.is_nil() && id.to_string() == value)
}

/// Validates the selected part before delivering its address to the browser.
fn valid_part_grant(grant: &FilePresignedPartUrl, number: i32) -> bool {
    grant.part_number == number && !grant.upload_url.is_empty() && grant.expires_at > 0
}

/// Checks that a stored ETag can be reused as an exact, bounded receipt.
fn valid_part_etag(etag: &str) -> bool {
    let value = etag.trim_matches('"');
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Projects the grant and the original file range without copying the attachment bytes.
fn part_put(
    file_id: &str,
    grant: FilePresignedPartUrl,
    offset: usize,
    length: usize,
) -> AttachmentMultipartPut {
    AttachmentMultipartPut {
        file_id: file_id.into(),
        url: grant.upload_url,
        part_number: grant.part_number,
        expires_at: grant.expires_at,
        offset,
        length,
    }
}

/// Validates the upload scope and determines the MIME type from the original bytes.
fn attachment_mime(request: &FileUploadRequest) -> Result<&'static str> {
    if !(1..=MAX_ATTACHMENT_BYTES as usize).contains(&request.data.len())
        || request.bucket != "private"
        || request.conversation.is_none()
    {
        return Err(SdkError::InvalidInput(
            "invalid private attachment upload".into(),
        ));
    }
    Ok(standalone_attachment_mime(&request.data))
}

/// Uses inline media only when the recorded type matches the bytes or when older gateways recognize the format.
fn attachment_kind(local_mime: &str, verified_mime: Option<&str>) -> MediaType {
    let fallback = match local_mime {
        "audio/webm" | "video/webm" => "application/octet-stream",
        _ => local_mime,
    };
    if verified_mime.unwrap_or(fallback) != local_mime {
        return MediaType::File;
    }
    match local_mime.split_once('/') {
        Some(("image", _)) => MediaType::Photo,
        Some(("video", _)) => MediaType::Video,
        Some(("audio", _)) => MediaType::Audio,
        _ => MediaType::File,
    }
}

/// Reports a mismatched file response without exposing storage coordinates.
fn invalid_receipt() -> SdkError {
    SdkError::Serialization("private attachment upload receipt did not match".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{ConversationKind, ConversationRef};
    use std::sync::Mutex;

    const FILE: &str = "7f68b841-9d19-4773-8dd3-d2117967f4e9";
    const UPLOAD: &str = "7f68b841-9d19-4773-8dd3-d2117967f4ea";
    const WEBM_AUDIO: &[u8] = &[
        0x1a, 0x45, 0xdf, 0xa3, 0x87, 0x42, 0x82, 0x84, b'w', b'e', b'b', b'm', 0x18, 0x53, 0x80,
        0x67, 0x8a, 0x16, 0x54, 0xae, 0x6b, 0x85, 0xae, 0x83, 0x83, 0x81, 0x02,
    ];

    #[derive(Default)]
    struct AttachmentTransport {
        methods: Mutex<Vec<i32>>,
        verified_mime_type: Option<&'static str>,
        direct_bytes: Option<Vec<u8>>,
        multipart_digest: Option<[u8; 32]>,
    }

    #[async_trait::async_trait(?Send)]
    impl SessionRpcTransport for AttachmentTransport {
        /// Files require typed RPC responses.
        async fn call(&self, _: i32, _: Vec<u8>) -> Result<i64> {
            panic!("unexpected file call without a response");
        }

        /// Enforces scoped upload fields and returns verifiable immutable receipts.
        async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
            self.methods.lock().unwrap().push(request.method_id);
            assert_eq!(
                request.invoke_mode,
                ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
            );
            let input = request.params.as_slice();
            Ok(match ApiMethodId::try_from(request.method_id).unwrap() {
                ApiMethodId::ApiFileUpload => {
                    let upload = FileUploadRequest::decode(input).unwrap();
                    assert_eq!(upload.bucket, "private");
                    assert_eq!(upload.client_file_id, "retry-id");
                    assert_eq!(upload.conversation.unwrap().user_hi, 42);
                    FileUploadResponse {
                        file_id: FILE.into(),
                        file_size: upload.data.len() as i64,
                        verified_mime_type: self.verified_mime_type.map(str::to_owned),
                        ..Default::default()
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFilePresignedUpload => {
                    let grant = FilePresignedUploadRequest::decode(input).unwrap();
                    let data = self.direct_bytes.as_deref().unwrap_or(b"fixture");
                    assert_eq!(grant.bucket, "private");
                    assert_eq!(grant.client_file_id, "retry-id");
                    assert_eq!(grant.size, data.len() as i64);
                    assert_eq!(grant.sha256.unwrap(), Sha256::digest(data).as_slice());
                    assert_eq!(grant.conversation.unwrap().user_hi, 42);
                    FilePresignedUploadResponse {
                        file_id: FILE.into(),
                        method: "PUT".into(),
                        upload_url: "https://upload.example.test/fixture".into(),
                        expires_at: 1_999_000_000,
                        ..Default::default()
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileConfirmUpload => {
                    let confirmation = FileConfirmUploadRequest::decode(input).unwrap();
                    assert_eq!(confirmation.bucket, "private");
                    assert_eq!(confirmation.file_id, FILE);
                    assert_eq!(confirmation.etag, None);
                    FileConfirmUploadResponse {
                        file_id: FILE.into(),
                        status: "completed".into(),
                        verified_mime_type: self.verified_mime_type.map(str::to_owned),
                        ..Default::default()
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileMultipartInit => {
                    let init = FileMultipartInitRequest::decode(input).unwrap();
                    assert_eq!(init.client_file_id, "retry-id");
                    assert_eq!(init.size, 262_145);
                    let digest = self
                        .multipart_digest
                        .unwrap_or_else(|| Sha256::digest(vec![0; 262_145]).into());
                    assert_eq!(init.sha256.unwrap(), digest);
                    FileMultipartInitResponse {
                        file_id: FILE.into(),
                        upload_id: UPLOAD.into(),
                        part_size: 262_144,
                        total_parts: 2,
                        ..Default::default()
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileMultipartUploadPart => {
                    let part = FileMultipartUploadPartRequest::decode(input).unwrap();
                    assert_eq!(
                        (part.file_id.as_str(), part.upload_id.as_str()),
                        (FILE, UPLOAD)
                    );
                    FileMultipartUploadPartResponse {
                        part: Some(FilePartInfo {
                            part_number: part.part_number,
                            size: Some(part.part_data.len() as i64),
                            etag: hex::encode(Sha256::digest(&part.part_data)),
                        }),
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileMultipartComplete => {
                    let complete = FileMultipartCompleteRequest::decode(input).unwrap();
                    assert_eq!(
                        complete
                            .parts
                            .iter()
                            .map(|part| part.size.unwrap())
                            .collect::<Vec<_>>(),
                        [262_144, 1]
                    );
                    FileMultipartCompleteResponse {
                        file_id: FILE.into(),
                        verified_mime_type: self.verified_mime_type.map(str::to_owned),
                        ..Default::default()
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileMultipartAbort => {
                    let abort = FileMultipartAbortRequest::decode(input).unwrap();
                    assert_eq!(
                        (abort.file_id.as_str(), abort.upload_id.as_str()),
                        (FILE, UPLOAD)
                    );
                    FileMultipartAbortResponse { success: true }.encode_to_vec()
                }
                method => panic!("unexpected file method {method:?}"),
            })
        }
    }

    /// Builds a fixture for ordinary or multipart upload on the same conversation.
    fn input(data: Vec<u8>) -> FileUploadRequest {
        FileUploadRequest {
            bucket: "private".into(),
            filename: "fixture.bin".into(),
            client_file_id: "retry-id".into(),
            data,
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: 41,
                user_hi: 42,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// Keeps a new SDK able to send WebM when the older gateway has no MIME receipt.
    #[tokio::test]
    async fn should_send_webm_as_file_when_the_gateway_does_not_confirm_its_type() {
        let rpc = FileProtocolClient::with_transport(Arc::new(AttachmentTransport::default()));
        assert_eq!(standalone_attachment_mime(WEBM_AUDIO), "audio/webm");
        let received = rpc
            .upload_message_attachment(input(WEBM_AUDIO.to_vec()), || false, |_| {})
            .await
            .unwrap();
        assert_eq!(received, (FILE.to_owned(), MediaType::File));
    }

    /// Promotes WebM to inline audio only if the upload receipt matches the original bytes.
    #[tokio::test]
    async fn should_use_the_verified_file_type_only_when_it_matches() {
        for (verified_mime_type, data, expected) in [
            (Some("audio/webm"), WEBM_AUDIO, MediaType::Audio),
            (Some("video/webm"), WEBM_AUDIO, MediaType::File),
            (
                Some("application/octet-stream"),
                WEBM_AUDIO,
                MediaType::File,
            ),
            (Some("audio/webm"), &b"fixture"[..], MediaType::File),
            (None, &b"\x89PNG\r\n\x1a\n"[..], MediaType::Photo),
        ] {
            let rpc = FileProtocolClient::with_transport(Arc::new(AttachmentTransport {
                verified_mime_type,
                ..Default::default()
            }));
            let received = rpc
                .upload_message_attachment(input(data.to_vec()), || false, |_| {})
                .await
                .unwrap();
            assert_eq!(received, (FILE.to_owned(), expected));
        }
    }

    /// Simulates one file connection while the browser uploads into the external storage.
    #[derive(Default)]
    struct DirectPartsTransport {
        methods: Mutex<Vec<ApiMethodId>>,
        digest: Option<[u8; 32]>,
        verified_mime_type: Option<&'static str>,
    }

    #[async_trait::async_trait(?Send)]
    impl SessionRpcTransport for DirectPartsTransport {
        async fn call(&self, _: i32, _: Vec<u8>) -> Result<i64> {
            panic!("multipart uploads require typed replies")
        }

        async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
            let method = ApiMethodId::try_from(request.method_id).unwrap();
            self.methods.lock().unwrap().push(method);
            let input = request.params.as_slice();
            let part = |number| FilePresignedPartUrl {
                part_number: number,
                upload_url: format!("https://storage.example.test/{number}"),
                expires_at: 4_102_444_800,
            };
            Ok(match method {
                ApiMethodId::ApiFilePresignedMultipartInit => {
                    let init = FilePresignedMultipartInitRequest::decode(input).unwrap();
                    assert_eq!(init.client_file_id, "retry-id");
                    assert_eq!(init.conversation.unwrap().user_hi, 42);
                    let digest = self
                        .digest
                        .unwrap_or_else(|| Sha256::digest(vec![9; DIRECT_PART_BYTES + 1]).into());
                    assert_eq!(init.sha256.as_deref(), Some(digest.as_slice()));
                    FilePresignedMultipartInitResponse {
                        file_id: FILE.into(),
                        upload_id: UPLOAD.into(),
                        part_size: DIRECT_PART_BYTES as u64,
                        total_parts: 2,
                        part_urls: vec![part(1), part(2)],
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFilePresignedMultipartRefresh => {
                    let refresh = FilePresignedMultipartRefreshRequest::decode(input).unwrap();
                    assert_eq!(refresh.file_id, FILE);
                    assert_eq!(refresh.upload_id, UPLOAD);
                    assert_eq!(refresh.part_numbers, [2]);
                    FilePresignedMultipartRefreshResponse {
                        file_id: FILE.into(),
                        upload_id: UPLOAD.into(),
                        part_urls: vec![part(2)],
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileConfirmMultipart => {
                    let confirm = FileConfirmMultipartRequest::decode(input).unwrap();
                    assert_eq!(confirm.file_id, FILE);
                    assert_eq!(confirm.upload_id, UPLOAD);
                    assert_eq!(
                        confirm.parts,
                        [
                            FilePartInfo {
                                part_number: 1,
                                etag: "first-receipt".into(),
                                size: Some(DIRECT_PART_BYTES as i64)
                            },
                            FilePartInfo {
                                part_number: 2,
                                etag: "second-receipt".into(),
                                size: Some(1)
                            }
                        ]
                    );
                    FileConfirmMultipartResponse {
                        file_id: FILE.into(),
                        status: "completed".into(),
                        message: None,
                        verified_mime_type: self.verified_mime_type.map(str::to_owned),
                    }
                    .encode_to_vec()
                }
                ApiMethodId::ApiFileMultipartAbort => {
                    let abort = FileMultipartAbortRequest::decode(input).unwrap();
                    assert_eq!(abort.file_id, FILE);
                    assert_eq!(abort.upload_id, UPLOAD);
                    assert_eq!(abort.bucket, "private");
                    FileMultipartAbortResponse { success: true }.encode_to_vec()
                }
                other => panic!("unexpected method {other:?}"),
            })
        }
    }

    /// Applies the same WebM receipt policy to both multipart paths and single-object direct PUT.
    #[tokio::test]
    async fn should_use_the_confirmed_webm_type_across_large_and_direct_uploads() {
        let mut video = WEBM_AUDIO.to_vec();
        *video.last_mut().unwrap() = 1;
        assert_eq!(standalone_attachment_mime(&video), "video/webm");
        let mut proxy_parts = video.clone();
        proxy_parts.resize(262_145, 0);
        let mut direct_parts = video.clone();
        direct_parts.resize(DIRECT_PART_BYTES + 1, 9);
        for (verified_mime_type, expected) in [
            (None, MediaType::File),
            (Some("application/octet-stream"), MediaType::File),
            (Some("video/webm"), MediaType::Video),
        ] {
            let transport = Arc::new(AttachmentTransport {
                verified_mime_type,
                direct_bytes: Some(video.clone()),
                multipart_digest: Some(Sha256::digest(&proxy_parts).into()),
                ..Default::default()
            });
            let client = FileProtocolClient::with_transport(transport.clone());
            let direct = client
                .upload_message_attachment_direct(
                    input(video.clone()),
                    |_| std::future::ready(Ok(None)),
                    || false,
                    |_| {},
                )
                .await
                .unwrap();
            assert_eq!(direct, (FILE.to_owned(), expected));
            let multipart = client
                .upload_message_attachment(input(proxy_parts.clone()), || false, |_| {})
                .await
                .unwrap();
            assert_eq!(multipart, (FILE.to_owned(), expected));
            assert_eq!(
                transport.methods.lock().unwrap().last(),
                Some(&(ApiMethodId::ApiFileMultipartComplete as i32))
            );

            let transport = Arc::new(DirectPartsTransport {
                digest: Some(Sha256::digest(&direct_parts).into()),
                verified_mime_type,
                ..Default::default()
            });
            let client = FileProtocolClient::with_transport(transport.clone());
            let multipart = client
                .upload_message_attachment_direct_multipart(
                    input(direct_parts.clone()),
                    None,
                    |grant| {
                        let receipt =
                            ["first-receipt", "second-receipt"][grant.part_number as usize - 1];
                        std::future::ready(Ok(receipt.into()))
                    },
                    || false,
                    |_| {},
                    |_| {},
                )
                .await
                .unwrap();
            assert_eq!(multipart, (FILE.to_owned(), expected));
            assert_eq!(
                transport.methods.lock().unwrap().last(),
                Some(&ApiMethodId::ApiFileConfirmMultipart)
            );
        }
    }

    /// A dropped connection preserves the accepted first part and resumes on a new file client.
    #[tokio::test]
    async fn should_resume_direct_multipart_after_an_interrupted_part_without_repeating_accepted_bytes(
    ) {
        let transport = Arc::new(DirectPartsTransport::default());
        let first_client = FileProtocolClient::with_transport(transport.clone());
        let bytes = vec![9; DIRECT_PART_BYTES + 1];
        let saved = std::cell::RefCell::new(None);
        let attempts = std::cell::RefCell::new(Vec::new());
        let failure = first_client
            .upload_message_attachment_direct_multipart(
                input(bytes.clone()),
                None,
                |grant| {
                    attempts.borrow_mut().push(grant.part_number);
                    std::future::ready(if grant.part_number == 1 {
                        Ok("first-receipt".into())
                    } else {
                        Err(SdkError::Network("offline".into()))
                    })
                },
                || false,
                |_| {},
                |checkpoint| *saved.borrow_mut() = Some(checkpoint.clone()),
            )
            .await;
        assert!(
            matches!(failure, Err(SdkError { diagnostic: crate::SdkErrorKind::Network(message), .. }) if message == "offline")
        );
        assert_eq!(*attempts.borrow(), [1, 2, 2]);
        let before_retry = saved.borrow().clone().unwrap();
        assert_eq!(before_retry.etags, ["first-receipt"]);

        let replacement = FileProtocolClient::with_transport(transport.clone());
        let progress = std::cell::RefCell::new(Vec::new());
        let result = replacement
            .upload_message_attachment_direct_multipart(
                input(bytes),
                Some(before_retry),
                |grant| {
                    assert_eq!(
                        (grant.offset, grant.length, grant.part_number),
                        (DIRECT_PART_BYTES, 1, 2)
                    );
                    std::future::ready(Ok("second-receipt".into()))
                },
                || false,
                |value| progress.borrow_mut().push(value),
                |_| {},
            )
            .await
            .unwrap();
        assert_eq!(result, (FILE.into(), MediaType::File));
        assert_eq!(
            *progress.borrow(),
            [DIRECT_PART_BYTES, DIRECT_PART_BYTES + 1]
        );
        assert_eq!(
            *transport.methods.lock().unwrap(),
            [
                ApiMethodId::ApiFilePresignedMultipartInit,
                ApiMethodId::ApiFilePresignedMultipartRefresh,
                ApiMethodId::ApiFilePresignedMultipartInit,
                ApiMethodId::ApiFileConfirmMultipart
            ]
        );
    }

    /// Cancels the storage session instead of promoting a part that finishes after the user discards it.
    #[tokio::test]
    async fn should_abort_direct_multipart_when_browser_put_is_cancelled() {
        let transport = Arc::new(DirectPartsTransport::default());
        let client = FileProtocolClient::with_transport(transport.clone());
        let cancelled = std::cell::Cell::new(false);
        let result = client
            .upload_message_attachment_direct_multipart(
                input(vec![9; DIRECT_PART_BYTES + 1]),
                None,
                |_| {
                    cancelled.set(true);
                    std::future::ready(Ok("late-receipt".into()))
                },
                || cancelled.get(),
                |_| panic!("cancelled PUT should not report progress"),
                |_| {},
            )
            .await;
        assert!(matches!(
            result,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            })
        ));
        assert_eq!(
            *transport.methods.lock().unwrap(),
            [
                ApiMethodId::ApiFilePresignedMultipartInit,
                ApiMethodId::ApiFileMultipartAbort
            ]
        );
    }

    /// Confirms the original object after an allowed conditional replay without a returned ETag.
    #[tokio::test]
    async fn should_confirm_the_original_direct_upload_with_a_missing_put_receipt() {
        let transport = Arc::new(AttachmentTransport::default());
        let rpc = FileProtocolClient::with_transport(transport.clone());
        let reported = std::cell::Cell::new(0);
        let file = rpc
            .upload_message_attachment_direct(
                input(b"fixture".to_vec()),
                |grant| async move {
                    assert_eq!(grant.file_id, FILE);
                    Ok(None)
                },
                || false,
                |bytes| reported.set(bytes),
            )
            .await
            .unwrap();
        assert_eq!(file, (FILE.into(), MediaType::File));
        assert_eq!(reported.get(), 7);
        assert_eq!(
            *transport.methods.lock().unwrap(),
            [
                ApiMethodId::ApiFilePresignedUpload as i32,
                ApiMethodId::ApiFileConfirmUpload as i32
            ]
        );
    }

    /// Does not promote a staged object when a cancelled browser PUT completes late.
    #[tokio::test]
    async fn should_not_confirm_a_cancelled_direct_upload() {
        let transport = Arc::new(AttachmentTransport::default());
        let rpc = FileProtocolClient::with_transport(transport.clone());
        let cancelled = std::cell::Cell::new(false);
        let result = rpc
            .upload_message_attachment_direct(
                input(b"fixture".to_vec()),
                |_| async {
                    cancelled.set(true);
                    Ok(None)
                },
                || cancelled.get(),
                |_| panic!("cancelled upload reported success"),
            )
            .await;
        assert!(matches!(
            result,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            })
        ));
        assert_eq!(
            *transport.methods.lock().unwrap(),
            [ApiMethodId::ApiFilePresignedUpload as i32]
        );
    }

    /// Reports only accepted bytes for the ordinary and proxy multipart contracts.
    #[tokio::test]
    async fn should_route_attachment_upload_at_the_file_transport_boundary() {
        let rpc = FileProtocolClient::with_transport(Arc::new(AttachmentTransport::default()));
        let progress = std::cell::RefCell::new(Vec::new());
        let png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(
            rpc.upload_message_attachment(
                input(png),
                || false,
                |size| progress.borrow_mut().push(size)
            )
            .await
            .unwrap(),
            (FILE.into(), MediaType::Photo)
        );
        assert_eq!(
            rpc.upload_message_attachment(
                input(vec![0; 262_145]),
                || false,
                |size| progress.borrow_mut().push(size)
            )
            .await
            .unwrap(),
            (FILE.into(), MediaType::File)
        );
        assert_eq!(*progress.borrow(), [8, 262_144, 262_145]);
    }

    /// Cancels known multipart reservations before they can finalize.
    #[tokio::test]
    async fn should_abort_attachment_multipart_on_cancellation() {
        let transport = Arc::new(AttachmentTransport::default());
        let rpc = FileProtocolClient::with_transport(transport.clone());
        let cancelled = std::cell::Cell::new(false);
        let result = rpc
            .upload_message_attachment(
                input(vec![0; 262_145]),
                || cancelled.get(),
                |_| cancelled.set(true),
            )
            .await;
        assert!(matches!(
            result,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            })
        ));
        let methods = transport.methods.lock().unwrap();
        assert_eq!(
            methods.as_slice(),
            [
                ApiMethodId::ApiFileMultipartInit as i32,
                ApiMethodId::ApiFileMultipartUploadPart as i32,
                ApiMethodId::ApiFileMultipartAbort as i32,
            ]
        );
    }
}
