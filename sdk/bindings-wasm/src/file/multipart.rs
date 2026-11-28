//! Resumable HTTP multipart transfers for the persistent Web upload queue.

use super::*;
use mp_sdk_core::file_models::{
    CompleteMultipartRequest, FsConfigResponse, PartInfo, UploadPartResponse,
};
use mp_sdk_core::file_transfer::{
    MultipartPartStatus, MultipartTransferSession, MultipartTransferSessionStatus,
};

const CHECKPOINT_PREFIX: &str = "__uak_wasm_upload_checkpoint_v1:";

#[derive(Deserialize)]
struct UploadConfig {
    #[serde(flatten)]
    files: FsConfigResponse,
    file_id_namespace: Option<i64>,
}

#[derive(Deserialize)]
struct StartedUpload {
    file_id: String,
    upload_id: String,
    part_size: u64,
    total_parts: i32,
}

#[derive(Serialize, Deserialize)]
struct UploadCheckpoint {
    endpoint: String,
    source_digest: String,
    session: MultipartTransferSession,
}

struct UploadAttempt<'a> {
    endpoint: &'a str,
    token: &'a str,
    task_id: &'a str,
    attempt_id: &'a str,
    generation: Option<String>,
    storage: StorageManager,
}

/// Preserves the existing direct path for small files and uploads outside the persistent queue.
pub(super) async fn upload_queued_if_needed(
    endpoint: &str,
    token: &str,
    operation_id: &str,
    attempt_id: &str,
    app_id: i64,
    filename: &str,
    data: &[u8],
) -> Result<Option<String>, JsValue> {
    let Some(task) = app_transfer_task(app_id, operation_id).filter(|task| task.kind == "upload")
    else {
        return Ok(None);
    };
    let Some(storage) = with_app_transfer_storage(app_id, StorageManager::duplicate) else {
        return Ok(None);
    };
    let attempt = UploadAttempt {
        endpoint,
        token,
        task_id: operation_id,
        attempt_id,
        generation: task.queue_generation,
        storage,
    };
    attempt.upload(filename, data).await
}

impl UploadAttempt<'_> {
    /// Restores an existing session before choosing the transport for a new upload.
    async fn upload(&self, filename: &str, data: &[u8]) -> Result<Option<String>, JsValue> {
        let stored = JsFuture::from(
            self.storage
                .retrieve(TRANSFER_STORAGE_STORE.into(), checkpoint_key(self.task_id)),
        )
        .await?;
        let mut checkpoint = if stored.is_null() || stored.is_undefined() {
            let response = self.request("GET", "fs-config", None, None).await?;
            if matches!(response.status(), 404 | 405) {
                return Ok(None);
            }
            let config: UploadConfig = decode_response(response).await?;
            if !config.files.should_use_multipart(data.len() as u64) {
                return Ok(None);
            }
            if !config.files.is_file_size_allowed(data.len() as u64) {
                return Err(file_error("file exceeds the server upload limit"));
            }
            let bucket = config
                .files
                .default_bucket()
                .ok_or_else(|| file_error("no upload bucket returned"))?;
            let session = self.start(&config, bucket, filename, data.len()).await?;
            let checkpoint = UploadCheckpoint {
                endpoint: self.endpoint.into(),
                source_digest: source_digest(data),
                session,
            };
            self.save(&checkpoint).await?;
            tracing::debug!(
                parts = checkpoint.session.parts.len(),
                "started resumable Web upload"
            );
            checkpoint
        } else {
            let checkpoint: UploadCheckpoint = serde_wasm_bindgen::from_value(stored)
                .map_err(|error| file_error(error.to_string()))?;
            if checkpoint.endpoint != self.endpoint
                || checkpoint.session.task_id != self.task_id
                || checkpoint.session.filename != filename
                || checkpoint.session.total_bytes != data.len() as u64
                || checkpoint.source_digest != source_digest(data)
            {
                return Err(file_error("multipart upload source changed"));
            }
            tracing::debug!(
                acknowledged = checkpoint.session.completed_part_count(),
                "restored Web upload checkpoint"
            );
            checkpoint
        };
        if checkpoint.session.status == MultipartTransferSessionStatus::Completed {
            return Ok(Some(checkpoint.session.file_id));
        }

        let mut confirmed = Vec::with_capacity(checkpoint.session.parts.len());
        for index in 0..checkpoint.session.parts.len() {
            let part = &checkpoint.session.parts[index];
            let number = part.part_number;
            let size = part.size;
            let etag = if part.status == MultipartPartStatus::Completed {
                part.etag
                    .clone()
                    .filter(|etag| !etag.is_empty())
                    .ok_or_else(|| file_error("completed upload part has no ETag"))?
            } else {
                let start = usize::try_from(part.offset)
                    .map_err(|_| file_error("invalid upload part offset"))?;
                let length =
                    usize::try_from(size).map_err(|_| file_error("invalid upload part size"))?;
                let end = start
                    .checked_add(length)
                    .ok_or_else(|| file_error("invalid upload part size"))?;
                let bytes = data
                    .get(start..end)
                    .ok_or_else(|| file_error("invalid upload part range"))?;
                let etag = self.send_part(&checkpoint.session, number, bytes).await?;
                checkpoint
                    .session
                    .mark_part_completed(number, Some(etag.clone()))
                    .map_err(|error| file_error(error.to_string()))?;
                self.save(&checkpoint).await?;
                tracing::debug!(part_number = number, size, "saved Web upload part receipt");
                etag
            };
            confirmed.push(PartInfo {
                part_number: number,
                etag,
                size: Some(size as i64),
            });
        }
        self.finish(&checkpoint.session, confirmed).await?;
        checkpoint.session.mark_completed();
        self.save(&checkpoint).await?;
        Ok(Some(checkpoint.session.file_id))
    }

    /// Starts one server session using the deployment namespace and the requested bucket.
    async fn start(
        &self,
        config: &UploadConfig,
        bucket: &str,
        filename: &str,
        size: usize,
    ) -> Result<MultipartTransferSession, JsValue> {
        let file_id = core_generate_file_id(
            config.file_id_namespace.unwrap_or(1),
            1,
            EncryptType::None,
            upload_content_type(filename),
            bucket,
        );
        let body = serde_json::json!({
            "bucket": bucket, "filename": filename, "client_file_id": file_id, "size": size,
        });
        let initialized: StartedUpload = self.post_json("multipart/init", &body).await?;
        if initialized.file_id != file_id
            || initialized.upload_id.is_empty()
            || initialized.part_size == 0
            || initialized.total_parts <= 0
            || (size as u64).div_ceil(initialized.part_size) != initialized.total_parts as u64
        {
            return Err(file_error("server returned an invalid multipart session"));
        }
        MultipartTransferSession::new_upload(
            self.task_id.into(),
            file_id,
            initialized.upload_id,
            filename.into(),
            bucket.into(),
            size as u64,
            initialized.part_size,
        )
        .map_err(|error| file_error(error.to_string()))
    }

    /// Uploads one part using the existing authenticated multipart form endpoint.
    async fn send_part(
        &self,
        session: &MultipartTransferSession,
        number: i32,
        bytes: &[u8],
    ) -> Result<String, JsValue> {
        let form = FormData::new()?;
        form.append_with_str("file_id", &session.file_id)?;
        form.append_with_str("upload_id", &session.upload_id)?;
        form.append_with_str("part_number", &number.to_string())?;
        let chunks = js_sys::Array::of1(bytes_to_uint8_array(bytes).as_ref());
        let blob = Blob::new_with_u8_array_sequence(chunks.as_ref())?;
        form.append_with_blob_and_filename("file", &blob, "part.bin")?;
        let response: UploadPartResponse = decode_response(
            self.request("POST", "multipart/upload", Some(form.as_ref()), None)
                .await?,
        )
        .await?;
        if response.part_number != number || response.etag.trim().is_empty() {
            return Err(file_error(
                "server did not confirm the requested upload part",
            ));
        }
        Ok(response.etag)
    }

    /// Finalizes the original file using all durable part receipts.
    async fn finish(
        &self,
        session: &MultipartTransferSession,
        parts: Vec<PartInfo>,
    ) -> Result<(), JsValue> {
        #[derive(Deserialize)]
        struct CompletedFile {
            file_id: String,
        }
        let response: Result<CompletedFile, JsValue> = self
            .post_json(
                "multipart/complete",
                &CompleteMultipartRequest {
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    bucket: session.bucket.clone(),
                    parts,
                },
            )
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                // The server may have finalized and discarded the session before the response was lost.
                if matches!(self.check_committed_file(session).await, Ok(true)) {
                    return Ok(());
                }
                return Err(error);
            }
        };
        if response.file_id != session.file_id {
            return Err(file_error("server completed a different file"));
        }
        Ok(())
    }

    /// Confirms a committed file using its ID, size and upload status.
    async fn check_committed_file(
        &self,
        session: &MultipartTransferSession,
    ) -> Result<bool, JsValue> {
        #[derive(Deserialize)]
        struct FileStatus {
            file_id: String,
            file_size: u64,
            upload_status: String,
        }
        let status: FileStatus = decode_response(
            self.request("GET", &format!("{}/info", session.file_id), None, None)
                .await?,
        )
        .await?;
        Ok(status.file_id == session.file_id
            && status.file_size == session.total_bytes
            && status.upload_status == "completed")
    }

    /// Adds the same auth and cancellation handling used by the existing Web file endpoints.
    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&JsValue>,
        content_type: Option<&str>,
    ) -> Result<Response, JsValue> {
        let init = RequestInit::new();
        init.set_method(method);
        if let Some(body) = body {
            init.set_body(body);
        }
        let headers = Object::new();
        set_object_property(
            &headers,
            "Authorization",
            &JsValue::from_str(&format!("Bearer {}", self.token)),
        )?;
        if let Some(content_type) = content_type {
            set_object_property(&headers, "Content-Type", &JsValue::from_str(content_type))?;
        }
        init.set_headers(headers.as_ref());
        fetch_with_abort(
            self.task_id,
            self.attempt_id,
            &format!("{}/api/v1/files/{path}", self.endpoint),
            &init,
        )
        .await
    }

    /// Sends typed JSON to a file endpoint and unwraps the server envelope.
    async fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, JsValue> {
        let body = JsValue::from_str(
            &serde_json::to_string(body).map_err(|error| file_error(error.to_string()))?,
        );
        decode_response(
            self.request("POST", path, Some(&body), Some("application/json"))
                .await?,
        )
        .await
    }

    /// Commits the session before a subsequent part can be sent.
    async fn save(&self, checkpoint: &UploadCheckpoint) -> Result<(), JsValue> {
        let generation = self.generation.clone();
        let key = checkpoint_key(self.task_id);
        let value = to_js_serialized(checkpoint, "multipart checkpoint")?;
        self.storage
            .update_records(
                TRANSFER_STORAGE_STORE,
                vec![JsValue::from_str(&task_storage_key(self.task_id))],
                move |groups| {
                    let Some(value_on_disk) = groups.iter().flat_map(|group| group.iter()).next()
                    else {
                        return Err(file_error("upload reservation was removed"));
                    };
                    let record = StoredUploadTask::read(value_on_disk)?;
                    if record.queue_generation != generation || !unfinished_transfer(&record.status)
                    {
                        return Err(file_error("upload reservation changed"));
                    }
                    Ok(vec![RecordChange::Put(key, value)])
                },
            )
            .await
    }
}

/// Stores session metadata beside the original request in the same object store.
pub(super) fn checkpoint_key(task_id: &str) -> String {
    format!("{CHECKPOINT_PREFIX}{task_id}")
}

/// Detects any local source change, including changes that preserve size.
fn source_digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// Matches the content type inferred by the server's multipart endpoint.
fn upload_content_type(filename: &str) -> ContentType {
    let extension = std::path::Path::new(filename)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "htm" => ContentType::Text,
        "js" | "json" | "xml" => ContentType::Other,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "ico" | "bmp" | "mp4" | "webm"
        | "avi" | "mov" | "mkv" | "mp3" | "wav" | "ogg" | "flac" | "aac" | "pdf" | "doc"
        | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "zip" | "rar" | "7z" | "tar" | "gz"
        | "txt" | "html" | "css" | "md" => ContentType::from_extension(&extension),
        _ => ContentType::Unknown,
    }
}

/// Reports multipart errors through the existing file error format.
fn file_error(message: impl Into<String>) -> JsValue {
    to_js_error("FileOperationError", message)
}

/// Decodes a successful server envelope while rejecting failed HTTP or API results.
async fn decode_response<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, JsValue> {
    if !response.ok() {
        return Err(file_error(format!(
            "multipart HTTP status {}",
            response.status()
        )));
    }
    let value: serde_json::Value = serde_json::from_str(&response_text(&response).await?)
        .map_err(|error| file_error(error.to_string()))?;
    if let Some(code) = value.get("code").and_then(|code| code.as_i64()) {
        if code != 0 {
            return Err(file_error(format!("multipart API code {code}")));
        }
    }
    serde_json::from_value(value.get("data").cloned().unwrap_or(value))
        .map_err(|error| file_error(error.to_string()))
}
