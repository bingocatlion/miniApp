//! File management FFI wrappers
//!
//! This module provides FFI wrappers for file operations.

use crate::auth::AuthManager;
use crate::error::{convert_result, FfiResult};
#[cfg(feature = "im")]
use crate::helpers::FileRuntimeDiagnostic;
use crate::helpers::{
    FileInfo, FileOperation, FileOperationStatus, FileSendRecord, FileTransferKind,
    FileTransferStatus, FileTransferTask, MediaTask, MediaTaskStatus, NetworkStats, StorageStats,
};
use crate::runtime::InstanceRuntime;
use mp_sdk_core::file::{
    FileAccessOptions as CoreFileAccessOptions,
    FileCacheCleanupPolicy as CoreFileCacheCleanupPolicy,
    FileCacheCleanupStrategy as CoreFileCacheCleanupStrategy,
    FileCacheLookupOptions as CoreFileCacheLookupOptions,
    FileCacheSearchQuery as CoreFileCacheSearchQuery, FileClient as CoreFileClient,
    FileManager as CoreFileManager, FileUploadOptions as CoreFileUploadOptions,
    FileVariantKind as CoreFileVariantKind, FileVariantSpec as CoreFileVariantSpec,
    MediaAccessOptions as CoreMediaAccessOptions,
    PlatformMediaCompositionProcessor as CorePlatformMediaCompositionProcessor,
    PlatformMediaCompositionRequest as CorePlatformMediaCompositionRequest,
    PlatformMediaCompositionResult as CorePlatformMediaCompositionResult,
    PlatformMediaProcessor as CorePlatformMediaProcessor,
    PlatformVideoUploadProcessRequest as CorePlatformVideoUploadProcessRequest,
    PlatformVideoUploadProcessResult as CorePlatformVideoUploadProcessResult, ProgressCallback,
    VideoUploadOptions as CoreVideoUploadOptions,
};
use mp_sdk_core::file_models::{
    generate_file_id as core_generate_file_id, ContentType, EncryptType,
};
use mp_sdk_core::{
    FileSendRecord as CoreFileSendRecord, FileTransferKind as CoreFileTransferKind,
    FileTransferStatus as CoreFileTransferStatus, FileTransferTask as CoreFileTransferTask,
    MediaTask as CoreMediaTask, MediaTaskStatus as CoreMediaTaskStatus,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

/// Progress listener trait for FFI with enhanced callbacks
pub trait ProgressListener: Send + Sync {
    fn on_progress(&self, current: u64, total: u64);
    fn on_progress_with_speed(&self, current: u64, total: u64, speed_bytes_per_sec: f64);
    fn on_stage_changed(&self, stage_name: String, stage_description: String);
    fn on_error(&self, error_message: String);
    fn on_completed(&self);
    fn on_cancelled(&self);
}

/// File operation listener trait for FFI
pub trait FileOperationListener: Send + Sync {
    fn on_operation_started(&self, operation: FileOperation);
    fn on_operation_progress(&self, operation: FileOperation);
    fn on_operation_completed(&self, operation: FileOperation);
    fn on_operation_failed(&self, operation: FileOperation, error_message: String);
    fn on_operation_cancelled(&self, operation: FileOperation);
}

/// Platform native media processor implemented by Android/iOS glue.
pub trait PlatformMediaProcessor: Send + Sync {
    fn probe_capabilities_json(&self) -> FfiResult<String>;
    fn process_video_upload_json(&self, request_json: String) -> FfiResult<String>;
    fn cancel_media_task(&self, task_id: String) -> FfiResult<()>;
}

/// Platform native media composition processor implemented by Android/iOS/macOS glue.
pub trait PlatformMediaCompositionProcessor: Send + Sync {
    fn probe_composition_capabilities_json(&self) -> FfiResult<String>;
    fn compose_media_json(&self, request_json: String) -> FfiResult<String>;
    fn cancel_composition_task(&self, task_id: String) -> FfiResult<bool>;
}

/// Adapter to convert FFI ProgressListener to core ProgressCallback
struct ProgressListenerAdapter {
    listener: Arc<dyn ProgressListener>,
}

impl ProgressCallback for ProgressListenerAdapter {
    fn on_progress(&self, current: u64, total: u64) {
        self.listener.on_progress(current, total);

        // Calculate speed (simplified - in real implementation would track over time)
        let speed = if current > 0 && total > 0 {
            (current as f64) / 1.0 // Placeholder calculation
        } else {
            0.0
        };

        self.listener.on_progress_with_speed(current, total, speed);

        // Notify stage changes
        if current == 0 {
            self.listener
                .on_stage_changed("starting".to_string(), "Starting operation".to_string());
        } else if current == total {
            self.listener.on_completed();
        }
    }
}

pub(crate) struct PlatformMediaProcessorAdapter {
    pub(crate) processor: Arc<dyn PlatformMediaProcessor>,
}

pub(crate) struct PlatformMediaCompositionProcessorAdapter {
    pub(crate) processor: Arc<dyn PlatformMediaCompositionProcessor>,
}

fn platform_media_ffi_error(error: crate::error::SdkError) -> mp_sdk_core::SdkError {
    if error.failure().code == 9016 {
        return mp_sdk_core::SdkError::api_failure(9016, "native codecs unavailable".into());
    }
    mp_sdk_core::SdkError::file_operation(format!("platform media processor error: {error}"))
}

impl PlatformMediaProcessorAdapter {
    /// Runs both video operations through the existing UniFFI callback signature.
    async fn encode(
        &self,
        request: &(impl serde::Serialize + Sync),
    ) -> mp_sdk_core::SdkResult<CorePlatformVideoUploadProcessResult> {
        let request_json = serde_json::to_string(request)
            .map_err(|err| mp_sdk_core::SdkError::serialization(err.to_string()))?;
        let processor = self.processor.clone();
        let response_json =
            tokio::task::spawn_blocking(move || processor.process_video_upload_json(request_json))
                .await
                .map_err(|_| {
                    mp_sdk_core::SdkError::Internal("platform video worker stopped".into())
                })?
                .map_err(platform_media_ffi_error)?;
        serde_json::from_str(&response_json)
            .map_err(|err| mp_sdk_core::SdkError::serialization(err.to_string()))
    }
}

#[async_trait::async_trait]
impl CorePlatformMediaProcessor for PlatformMediaProcessorAdapter {
    /// Encodes and generates a cover for an existing upload or compression caller.
    async fn process_video_upload(
        &self,
        request: CorePlatformVideoUploadProcessRequest,
    ) -> mp_sdk_core::SdkResult<CorePlatformVideoUploadProcessResult> {
        self.encode(&request).await
    }

    /// Identifies an explicit transcode without extending the foreign callback ABI.
    async fn transcode_video(
        &self,
        request: CorePlatformVideoUploadProcessRequest,
    ) -> mp_sdk_core::SdkResult<CorePlatformVideoUploadProcessResult> {
        #[derive(serde::Serialize)]
        struct TranscodeRequest {
            operation: &'static str,
            #[serde(flatten)]
            request: CorePlatformVideoUploadProcessRequest,
        }
        self.encode(&TranscodeRequest {
            operation: "transcode",
            request,
        })
        .await
    }

    /// Forwards cancellation on a separate worker from the blocking encoder callback.
    async fn cancel_media_task(&self, task_id: &str) -> mp_sdk_core::SdkResult<()> {
        let processor = self.processor.clone();
        let task_id = task_id.to_owned();
        tokio::task::spawn_blocking(move || processor.cancel_media_task(task_id))
            .await
            .map_err(|_| {
                mp_sdk_core::SdkError::Internal("platform video cancellation worker stopped".into())
            })?
            .map_err(platform_media_ffi_error)
    }
}

#[async_trait::async_trait]
impl CorePlatformMediaCompositionProcessor for PlatformMediaCompositionProcessorAdapter {
    async fn uses_sdk_webm_frames(&self) -> bool {
        let processor = self.processor.clone();
        tokio::task::spawn_blocking(move || {
            processor
                .probe_composition_capabilities_json()
                .ok()
                .and_then(|caps| serde_json::from_str::<serde_json::Value>(&caps).ok())
                .is_some_and(|caps| caps["app_session"]["webm_frame_source"] == "sdk_png_v1")
        })
        .await
        .unwrap_or(false)
    }

    async fn compose_media(
        &self,
        request: CorePlatformMediaCompositionRequest,
    ) -> mp_sdk_core::SdkResult<CorePlatformMediaCompositionResult> {
        let request_json = serde_json::to_string(&request)
            .map_err(|err| mp_sdk_core::SdkError::serialization(err.to_string()))?;
        let processor = self.processor.clone();
        let response_json =
            tokio::task::spawn_blocking(move || processor.compose_media_json(request_json))
                .await
                .map_err(|_| {
                    mp_sdk_core::SdkError::Internal("platform composition worker stopped".into())
                })?
                .map_err(platform_media_ffi_error)?;
        serde_json::from_str(&response_json)
            .map_err(|err| mp_sdk_core::SdkError::serialization(err.to_string()))
    }

    async fn cancel_composition_task(&self, task_id: &str) -> mp_sdk_core::SdkResult<bool> {
        let processor = self.processor.clone();
        let task_id = task_id.to_owned();
        tokio::task::spawn_blocking(move || processor.cancel_composition_task(task_id))
            .await
            .map_err(|_| {
                mp_sdk_core::SdkError::Internal("platform composition cancel worker stopped".into())
            })?
            .map_err(platform_media_ffi_error)
    }
}

#[derive(Debug, Clone)]
struct ChunkUploadSession {
    filename: String,
    total_size: u64,
    metadata: Option<HashMap<String, String>>,
    chunks: HashMap<u32, Vec<u8>>,
    created_at: u64,
    paused: bool,
}

#[derive(Debug, Default, Clone)]
struct NetworkStatsState {
    bytes_sent: u64,
    bytes_received: u64,
    requests_sent: u32,
    requests_received: u32,
    failed_requests: u32,
    total_response_time_ms: f64,
    response_samples: u32,
    last_activity_at: u64,
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn build_local_file_info(
    file_id: String,
    filename: String,
    size: u64,
    metadata: Option<HashMap<String, String>>,
    created_at: u64,
) -> FileInfo {
    FileInfo {
        id: file_id,
        filename,
        original_filename: None,
        size,
        mime_type: Some("application/octet-stream".to_string()),
        checksum: None,
        created_at,
        modified_at: None,
        metadata,
        is_encrypted: false,
        encryption_key_id: None,
    }
}

fn cleanup_strategy_from_i32(value: i32) -> CoreFileCacheCleanupStrategy {
    match value {
        1 => CoreFileCacheCleanupStrategy::OldestFirst,
        2 => CoreFileCacheCleanupStrategy::LargestFirst,
        3 => CoreFileCacheCleanupStrategy::LeastActiveScene,
        _ => CoreFileCacheCleanupStrategy::LeastRecentlyUsed,
    }
}

fn parse_optional_json(value: Option<String>) -> FfiResult<Option<serde_json::Value>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return Ok(None);
    }
    serde_json::from_str(trimmed)
        .map(Some)
        .map_err(|_| crate::error::SdkError::invalid_input())
}

fn parse_file_variant_spec_json(value: Option<String>) -> FfiResult<Option<CoreFileVariantSpec>> {
    let Some(json) = parse_optional_json(value)? else {
        return Ok(None);
    };
    if json.is_null() {
        return Ok(None);
    }
    let object = json
        .as_object()
        .ok_or_else(crate::error::SdkError::invalid_input)?;
    let kind = object
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or("original")
        .trim()
        .to_ascii_lowercase();
    let variant_kind = match kind.as_str() {
        "" | "original" => CoreFileVariantKind::Original,
        "center_crop" | "centercrop" | "crop" => CoreFileVariantKind::CenterCrop,
        "compress" => CoreFileVariantKind::Compress,
        "webm_first_frame_png" | "webm_first_frame" => CoreFileVariantKind::WebmFirstFramePng,
        "webm_frame_sequence" => CoreFileVariantKind::WebmFrameSequence,
        custom => CoreFileVariantKind::Custom(custom.to_string()),
    };
    let width = object
        .get("width")
        .and_then(|value| value.as_u64())
        .map(u32::try_from)
        .transpose()
        .map_err(|_| crate::error::SdkError::invalid_input())?;
    let height = object
        .get("height")
        .and_then(|value| value.as_u64())
        .map(u32::try_from)
        .transpose()
        .map_err(|_| crate::error::SdkError::invalid_input())?;
    let quality = object
        .get("quality")
        .and_then(|value| value.as_u64())
        .map(u8::try_from)
        .transpose()
        .map_err(|_| crate::error::SdkError::invalid_input())?;
    let format = object
        .get("format")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);

    if matches!(variant_kind, CoreFileVariantKind::CenterCrop)
        && (width.is_none() || height.is_none())
    {
        return Err(crate::error::SdkError::invalid_input());
    }

    Ok(Some(CoreFileVariantSpec {
        kind: variant_kind,
        width,
        height,
        format,
        quality,
    }))
}

fn parse_cache_lookup_options_json(value: Option<String>) -> FfiResult<CoreFileCacheLookupOptions> {
    let Some(json) = parse_optional_json(value)? else {
        return Ok(CoreFileCacheLookupOptions::default());
    };
    if json.is_null() {
        return Ok(CoreFileCacheLookupOptions::default());
    }
    let object = json
        .as_object()
        .ok_or_else(crate::error::SdkError::invalid_input)?;
    let mut options = CoreFileCacheLookupOptions::default();
    options.bucket = object
        .get("bucket")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    options.force_refresh = object
        .get("force_refresh")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if let Some(ttl) = object
        .get("negative_cache_ttl_secs")
        .and_then(|value| value.as_u64())
    {
        options.negative_cache_ttl_secs = ttl;
    }
    options.chunk_size = object.get("chunk_size").and_then(|value| value.as_u64());
    Ok(options)
}

fn parse_typed_optional_json<T>(value: Option<String>) -> FfiResult<Option<T>>
where
    T: serde::de::DeserializeOwned,
{
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return Ok(None);
    }
    serde_json::from_str(trimmed)
        .map(Some)
        .map_err(|_| crate::error::SdkError::invalid_input())
}

fn parse_typed_json_or_default<T>(value: Option<String>) -> FfiResult<T>
where
    T: serde::de::DeserializeOwned + Default,
{
    Ok(parse_typed_optional_json(value)?.unwrap_or_default())
}

fn to_json_string<T: serde::Serialize>(value: &T) -> FfiResult<String> {
    serde_json::to_string(value).map_err(|_| crate::error::SdkError::serialization_error())
}

fn transfer_kind_from_core(kind: CoreFileTransferKind) -> FileTransferKind {
    match kind {
        CoreFileTransferKind::Upload => FileTransferKind::Upload,
        CoreFileTransferKind::Download => FileTransferKind::Download,
    }
}

fn transfer_kind_to_core(kind: FileTransferKind) -> CoreFileTransferKind {
    match kind {
        FileTransferKind::Upload => CoreFileTransferKind::Upload,
        FileTransferKind::Download => CoreFileTransferKind::Download,
    }
}

fn transfer_status_from_core(status: CoreFileTransferStatus) -> FileTransferStatus {
    match status {
        CoreFileTransferStatus::Pending => FileTransferStatus::Pending,
        CoreFileTransferStatus::Running => FileTransferStatus::Running,
        CoreFileTransferStatus::Pausing => FileTransferStatus::Pausing,
        CoreFileTransferStatus::Paused => FileTransferStatus::Paused,
        CoreFileTransferStatus::Cancelling => FileTransferStatus::Cancelling,
        CoreFileTransferStatus::Cancelled => FileTransferStatus::Cancelled,
        CoreFileTransferStatus::Completed => FileTransferStatus::Completed,
        CoreFileTransferStatus::Failed => FileTransferStatus::Failed,
    }
}

fn transfer_status_to_core(status: FileTransferStatus) -> CoreFileTransferStatus {
    match status {
        FileTransferStatus::Pending => CoreFileTransferStatus::Pending,
        FileTransferStatus::Running => CoreFileTransferStatus::Running,
        FileTransferStatus::Pausing => CoreFileTransferStatus::Pausing,
        FileTransferStatus::Paused => CoreFileTransferStatus::Paused,
        FileTransferStatus::Cancelling => CoreFileTransferStatus::Cancelling,
        FileTransferStatus::Cancelled => CoreFileTransferStatus::Cancelled,
        FileTransferStatus::Completed => CoreFileTransferStatus::Completed,
        FileTransferStatus::Failed => CoreFileTransferStatus::Failed,
    }
}

/// Projects a transfer snapshot into the shared native bindings record.
pub(crate) fn transfer_task_from_core(task: CoreFileTransferTask) -> FileTransferTask {
    FileTransferTask {
        task_id: task.task_id,
        kind: transfer_kind_from_core(task.kind),
        status: transfer_status_from_core(task.status),
        file_id: task.file_id,
        filename: task.filename,
        local_path: task.local_path,
        bucket: task.bucket,
        total_bytes: task.total_bytes,
        transferred_bytes: task.transferred_bytes,
        error_message: task.error_message,
        failure_code: task.failure_code,
        dedupe_key: task.dedupe_key,
        created_at: task.created_at.max(0) as u64,
        updated_at: task.updated_at.max(0) as u64,
    }
}

fn file_send_record_from_core(record: CoreFileSendRecord) -> FileSendRecord {
    FileSendRecord {
        record_id: record.record_id,
        file_id: record.file_id,
        recipient: record.recipient,
        caption: record.caption,
        message_id: record.message_id,
        transfer_task_id: record.transfer_task_id,
        status: record.status,
        error_message: record.error_message,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

/// Maps media task statuses consistently across the cached-file and app-session facades.
pub(crate) fn media_status_from_core(status: CoreMediaTaskStatus) -> MediaTaskStatus {
    match status {
        CoreMediaTaskStatus::Pending => MediaTaskStatus::Pending,
        CoreMediaTaskStatus::Running => MediaTaskStatus::Running,
        CoreMediaTaskStatus::Cancelled => MediaTaskStatus::Cancelled,
        CoreMediaTaskStatus::Completed => MediaTaskStatus::Completed,
        CoreMediaTaskStatus::Failed => MediaTaskStatus::Failed,
    }
}

fn media_task_from_core(task: CoreMediaTask) -> MediaTask {
    MediaTask {
        task_id: task.task_id,
        op: task.op,
        status: media_status_from_core(task.status),
        progress: task.progress,
        input_file_id: task.input_file_id,
        output_file_id: task.output_file_id,
        output_local_path: task.output_local_path,
        result_json: task.result_json,
        error: task.error,
        created_at_ms: task.created_at_ms,
        updated_at_ms: task.updated_at_ms,
    }
}

fn transferred_bytes(session: &ChunkUploadSession) -> u64 {
    session
        .chunks
        .values()
        .map(|chunk| chunk.len() as u64)
        .sum()
}

fn operation_from_chunk_session(upload_id: &str, session: &ChunkUploadSession) -> FileOperation {
    let transferred = transferred_bytes(session);
    let progress = if session.total_size == 0 {
        0.0
    } else {
        (transferred as f64 / session.total_size as f64) * 100.0
    };
    FileOperation {
        id: upload_id.to_string(),
        file_id: String::new(),
        filename: session.filename.clone(),
        status: if session.paused {
            FileOperationStatus::Pending
        } else {
            FileOperationStatus::InProgress
        },
        total_bytes: session.total_size,
        transferred_bytes: transferred,
        progress_percentage: progress.min(100.0),
        started_at: session.created_at,
        completed_at: None,
        error_message: None,
        is_resumable: true,
        resume_offset: Some(transferred.min(session.total_size)),
    }
}

/// FFI wrapper for FileClient
pub struct FileClient {
    runtime: InstanceRuntime,
    inner: Arc<CoreFileClient>,
    operation_listener: Arc<tokio::sync::RwLock<Option<Arc<dyn FileOperationListener>>>>,
    local_files: Arc<RwLock<HashMap<String, FileInfo>>>,
    chunk_uploads: Arc<RwLock<HashMap<String, ChunkUploadSession>>>,
}

impl FileClient {
    /// Returns the executor shared with the authentication manager.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Get access to the inner FileClient
    pub fn inner(&self) -> &Arc<CoreFileClient> {
        &self.inner
    }

    /// Create a new file client (UDL constructor)
    pub fn new(api_endpoint: String, auth_manager: Arc<AuthManager>) -> FfiResult<Self> {
        let inner_auth = auth_manager.inner().clone();
        let runtime = auth_manager.runtime().clone();
        let file_client = CoreFileClient::from_endpoint(api_endpoint, inner_auth)?;

        Ok(Self {
            runtime,
            inner: Arc::new(file_client),
            operation_listener: Arc::new(tokio::sync::RwLock::new(None)),
            local_files: Arc::new(RwLock::new(HashMap::new())),
            chunk_uploads: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    /// Set the app_id propagated through file upload/download requests.
    pub fn set_app_id(&self, app_id: i64) -> FfiResult<()> {
        if app_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        self.inner.set_app_id(app_id);
        Ok(())
    }

    /// Get the current app_id propagated through file upload/download requests.
    pub fn app_id(&self) -> i64 {
        self.inner.app_id()
    }

    /// Drain diagnostic events captured by the dedicated file-transfer runtime.
    #[cfg(feature = "im")]
    pub fn drain_file_runtime_diagnostics(&self) -> FfiResult<Vec<FileRuntimeDiagnostic>> {
        Ok(self
            .inner
            .drain_file_runtime_diagnostics()
            .into_iter()
            .map(FileRuntimeDiagnostic::from)
            .collect())
    }

    /// Upload a file with progress tracking
    pub async fn upload_with_progress(
        &self,
        file_data: Vec<u8>,
        filename: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        self.upload_file_with_metadata(file_data, filename, None, progress_listener)
            .await
    }

    /// Generate a 48-byte Base64URL file id for upload initialization.
    pub fn generate_file_id(
        &self,
        app_id: i64,
        user_id: i64,
        encrypt_type: i32,
        content_type: i32,
        bucket: String,
    ) -> FfiResult<String> {
        if app_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        if user_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        let enc = EncryptType::from_u8(encrypt_type.clamp(0, 255) as u8);
        let ct = ContentType::from_u8(content_type.clamp(0, 255) as u8);
        Ok(core_generate_file_id(app_id, user_id, enc, ct, &bucket))
    }

    /// Upload file with metadata
    pub async fn upload_file_with_metadata(
        &self,
        file_data: Vec<u8>,
        filename: String,
        metadata: Option<HashMap<String, String>>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let local_files = Arc::clone(&self.local_files);
        let data = bytes::Bytes::from(file_data);
        let file_size = data.len() as u64;
        let created_at = now_ms();

        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });

                let file_id = inner
                    .upload_with_progress(data, &filename, callback)
                    .await?;
                let file_info = build_local_file_info(
                    file_id.clone(),
                    filename,
                    file_size,
                    metadata,
                    created_at,
                );
                local_files.write().await.insert(file_id.clone(), file_info);
                Ok(file_id)
            })
            .await?;
        convert_result(result)
    }

    /// Download a file with progress tracking
    pub async fn download_with_progress(
        &self,
        file_id: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<Vec<u8>> {
        let inner = Arc::clone(&self.inner);

        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });

                inner.download_with_progress(&file_id, callback).await
            })
            .await?;
        convert_result(result.map(|bytes| bytes.to_vec()))
    }

    /// Download a range of bytes from a file
    pub async fn download_range(
        &self,
        file_id: String,
        start_byte: u64,
        end_byte: u64,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<Vec<u8>> {
        let start =
            i64::try_from(start_byte).map_err(|_| crate::error::SdkError::invalid_input())?;
        let end = i64::try_from(end_byte).map_err(|_| crate::error::SdkError::invalid_input())?;
        if end < start {
            return Err(crate::error::SdkError::invalid_input());
        }
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .download_range_with_progress(&file_id, Some(start), Some(end), callback)
                    .await
            })
            .await?;
        convert_result(result.map(|bytes| bytes.to_vec()))
    }

    /// Start chunked upload
    pub async fn start_chunked_upload(
        &self,
        filename: String,
        total_size: u64,
        metadata: Option<HashMap<String, String>>,
    ) -> FfiResult<String> {
        if filename.trim().is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        if total_size == 0 {
            return Err(crate::error::SdkError::invalid_input());
        }

        let upload_id = format!(
            "upload_{}_{}_{}",
            filename,
            chrono::Utc::now().timestamp_millis(),
            uuid::Uuid::new_v4().to_string()[..8].to_string()
        );
        let session = ChunkUploadSession {
            filename,
            total_size,
            metadata,
            chunks: HashMap::new(),
            created_at: now_ms(),
            paused: false,
        };
        self.chunk_uploads
            .write()
            .await
            .insert(upload_id.clone(), session);
        Ok(upload_id)
    }

    /// Upload a chunk
    pub async fn upload_chunk(
        &self,
        upload_id: String,
        chunk_index: u32,
        chunk_data: Vec<u8>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<()> {
        if chunk_data.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut uploads = self.chunk_uploads.write().await;
        let session = uploads
            .get_mut(&upload_id)
            .ok_or_else(crate::error::SdkError::not_found)?;
        if session.paused {
            return Err(crate::error::SdkError::operation_cancelled());
        }
        session.chunks.insert(chunk_index, chunk_data);

        if let Some(listener) = progress_listener {
            let transferred = transferred_bytes(session);
            let total_size = session.total_size;
            drop(uploads);
            listener.on_progress(transferred, total_size);
        }
        Ok(())
    }

    /// Complete chunked upload
    pub async fn complete_chunked_upload(&self, upload_id: String) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let local_files = Arc::clone(&self.local_files);
        let session = self
            .chunk_uploads
            .write()
            .await
            .remove(&upload_id)
            .ok_or_else(crate::error::SdkError::not_found)?;
        let ChunkUploadSession {
            filename,
            total_size,
            metadata,
            created_at,
            chunks,
            ..
        } = session;
        let data = self
            .runtime
            .run_blocking(move || {
                let size: usize = chunks.values().map(Vec::len).sum();
                if size == 0 || size as u64 > total_size {
                    return Err(crate::error::SdkError::invalid_input());
                }
                let mut ordered: Vec<_> = chunks.into_iter().collect();
                ordered.sort_by_key(|(index, _)| *index);
                let mut merged = Vec::with_capacity(size);
                for (_, chunk) in ordered {
                    merged.extend_from_slice(&chunk);
                }
                Ok(bytes::Bytes::from(merged))
            })
            .await??;
        let result = self
            .runtime
            .run_local(move || async move {
                let file_id = inner
                    .upload_with_progress::<ProgressListenerAdapter>(data, &filename, None)
                    .await?;
                let file_info = build_local_file_info(
                    file_id.clone(),
                    filename,
                    total_size,
                    metadata,
                    created_at,
                );
                local_files.write().await.insert(file_id.clone(), file_info);
                Ok(file_id)
            })
            .await?;
        convert_result(result)
    }

    /// Abort chunked upload
    pub async fn abort_chunked_upload(&self, upload_id: String) -> FfiResult<()> {
        self.chunk_uploads
            .write()
            .await
            .remove(&upload_id)
            .map(|_| ())
            .ok_or_else(crate::error::SdkError::not_found)
    }

    /// Get file information
    pub async fn get_file_info(&self, file_id: String) -> FfiResult<FileInfo> {
        self.local_files
            .read()
            .await
            .get(&file_id)
            .cloned()
            .ok_or_else(crate::error::SdkError::not_found)
    }

    /// List files
    pub async fn list_files(
        &self,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> FfiResult<Vec<FileInfo>> {
        let page_limit = limit.unwrap_or(50) as usize;
        let offset = cursor
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.parse::<usize>())
            .transpose()
            .map_err(|_| crate::error::SdkError::invalid_input())?
            .unwrap_or(0);

        let mut files: Vec<FileInfo> = self.local_files.read().await.values().cloned().collect();
        files.sort_by(|left, right| right.created_at.cmp(&left.created_at));
        Ok(files.into_iter().skip(offset).take(page_limit).collect())
    }

    /// Delete file
    pub async fn delete_file(&self, file_id: String) -> FfiResult<()> {
        let removed = self.local_files.write().await.remove(&file_id);
        if removed.is_some() {
            Ok(())
        } else {
            Err(crate::error::SdkError::not_found())
        }
    }

    /// Copy file
    pub async fn copy_file(&self, file_id: String, new_filename: String) -> FfiResult<String> {
        if new_filename.trim().is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut files = self.local_files.write().await;
        let mut cloned = files
            .get(&file_id)
            .cloned()
            .ok_or_else(crate::error::SdkError::not_found)?;
        cloned.id = format!("copy_{}", uuid::Uuid::new_v4());
        cloned.filename = new_filename;
        cloned.created_at = now_ms();
        cloned.modified_at = Some(cloned.created_at);

        let new_file_id = cloned.id.clone();
        files.insert(new_file_id.clone(), cloned);
        Ok(new_file_id)
    }

    /// Update file metadata
    pub async fn update_file_metadata(
        &self,
        file_id: String,
        metadata: HashMap<String, String>,
    ) -> FfiResult<()> {
        let mut files = self.local_files.write().await;
        let file_info = files
            .get_mut(&file_id)
            .ok_or_else(crate::error::SdkError::not_found)?;
        file_info.metadata = Some(metadata);
        file_info.modified_at = Some(now_ms());
        Ok(())
    }

    /// Cancel an ongoing operation
    pub async fn cancel_operation(&self, operation_id: String) -> FfiResult<()> {
        convert_result(self.inner.cancel_operation(&operation_id).await)
    }

    /// Pause operation
    pub async fn pause_operation(&self, operation_id: String) -> FfiResult<()> {
        let mut uploads = self.chunk_uploads.write().await;
        let session = uploads
            .get_mut(&operation_id)
            .ok_or_else(crate::error::SdkError::not_found)?;
        session.paused = true;
        Ok(())
    }

    /// Resume operation
    pub async fn resume_operation(&self, operation_id: String) -> FfiResult<()> {
        let mut uploads = self.chunk_uploads.write().await;
        let session = uploads
            .get_mut(&operation_id)
            .filter(|session| session.paused)
            .ok_or_else(crate::error::SdkError::not_found)?;
        session.paused = false;
        Ok(())
    }

    /// Get active operations
    pub async fn get_active_operations(&self) -> Vec<FileOperation> {
        self.chunk_uploads
            .read()
            .await
            .iter()
            .map(|(upload_id, session)| operation_from_chunk_session(upload_id, session))
            .collect()
    }

    /// Get operation status
    pub async fn get_operation_status(&self, operation_id: String) -> FfiResult<FileOperation> {
        if let Some(session) = self.chunk_uploads.read().await.get(&operation_id) {
            return Ok(operation_from_chunk_session(&operation_id, session));
        }

        if let Some(file) = self.local_files.read().await.get(&operation_id).cloned() {
            return Ok(FileOperation {
                id: operation_id,
                file_id: file.id,
                filename: file.filename,
                status: FileOperationStatus::Completed,
                total_bytes: file.size,
                transferred_bytes: file.size,
                progress_percentage: 100.0,
                started_at: file.created_at,
                completed_at: Some(file.modified_at.unwrap_or(file.created_at)),
                error_message: None,
                is_resumable: false,
                resume_offset: None,
            });
        }

        Err(crate::error::SdkError::not_found())
    }

    /// Set file operation listener
    pub fn set_file_operation_listener(&self, listener: Option<Arc<dyn FileOperationListener>>) {
        let operation_listener = self.operation_listener.clone();
        self.executor().spawn(async move {
            let mut guard = operation_listener.write().await;
            *guard = listener;
        });
    }

    /// Calculate file checksum
    pub async fn calculate_file_checksum(&self, file_data: Vec<u8>) -> FfiResult<String> {
        self.runtime
            .run_blocking(move || file_checksum(&file_data))
            .await
    }

    /// Verify file integrity
    pub async fn verify_file_integrity(
        &self,
        file_id: String,
        expected_checksum: String,
    ) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                inner
                    .download_with_progress::<ProgressListenerAdapter>(&file_id, None)
                    .await
            })
            .await?;
        let bytes = convert_result(result)?;
        let actual_checksum = self
            .runtime
            .run_blocking(move || file_checksum(&bytes))
            .await?;
        if actual_checksum.eq_ignore_ascii_case(expected_checksum.trim()) {
            Ok(())
        } else {
            Err(crate::error::SdkError::file_operation_error())
        }
    }
}

/// Computes a lowercase SHA-256 checksum for file contents.
fn file_checksum(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}

/// FFI wrapper for FileManager
pub struct FileManager {
    runtime: InstanceRuntime,
    inner: Arc<CoreFileManager>,
    operation_listener: Arc<tokio::sync::RwLock<Option<Arc<dyn FileOperationListener>>>>,
    cached_files: Arc<RwLock<HashMap<String, FileInfo>>>,
    synced_files: Arc<RwLock<HashSet<String>>>,
    recent_operations: Arc<RwLock<HashMap<String, FileOperation>>>,
    cache_limit: Arc<AtomicU64>,
    chunk_size: Arc<AtomicU32>,
    max_concurrent_operations: Arc<AtomicU32>,
    network_state: Arc<Mutex<NetworkStatsState>>,
    total_capacity: u64,
}

impl FileManager {
    /// Returns the executor used by this file handle.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Get access to the inner FileManager
    pub fn inner(&self) -> &Arc<CoreFileManager> {
        &self.inner
    }

    /// Drain diagnostic events captured by the dedicated file-transfer runtime.
    #[cfg(feature = "im")]
    pub fn drain_file_runtime_diagnostics(&self) -> FfiResult<Vec<FileRuntimeDiagnostic>> {
        Ok(self
            .inner
            .drain_file_runtime_diagnostics()
            .into_iter()
            .map(FileRuntimeDiagnostic::from)
            .collect())
    }

    /// Opens the file cache on the owning SDK runtime and returns a file manager.
    pub async fn create(file_client: Arc<FileClient>) -> FfiResult<Self> {
        let app_id = file_client.app_id();
        Self::create_for_app(file_client, app_id).await
    }

    /// Opens the native media cache in the host's directory without configuring remote access.
    pub async fn open_local(storage_root: String) -> FfiResult<Self> {
        if !std::path::Path::new(&storage_root).is_absolute() {
            return Err(crate::SdkError::invalid_input());
        }
        tracing::debug!("opening native local media cache");
        let runtime = InstanceRuntime::default();
        let result = runtime
            .run(async move {
                let client = CoreFileClient::for_local_media()?;
                CoreFileManager::new_with_storage_path(client, Some(storage_root)).await
            })
            .await?;
        Ok(Self::from_core(convert_result(result)?, runtime))
    }

    /// Opens the manager with the app scope captured when the request was accepted.
    pub(crate) async fn create_for_app(
        file_client: Arc<FileClient>,
        app_id: i64,
    ) -> FfiResult<Self> {
        let inner_client = file_client.inner().as_ref().clone();
        let runtime = file_client.runtime.clone();
        let result = runtime
            .run(async move {
                CoreFileManager::new_with_storage_options_and_app_id(
                    inner_client,
                    None,
                    None,
                    app_id,
                )
                .await
            })
            .await?;
        Ok(Self::from_core(convert_result(result)?, runtime))
    }

    /// Wraps an initialized manager using the runtime shared with the file client.
    fn from_core(file_manager: CoreFileManager, runtime: InstanceRuntime) -> Self {
        Self {
            runtime,
            inner: Arc::new(file_manager),
            operation_listener: Arc::new(tokio::sync::RwLock::new(None)),
            cached_files: Arc::new(RwLock::new(HashMap::new())),
            synced_files: Arc::new(RwLock::new(HashSet::new())),
            recent_operations: Arc::new(RwLock::new(HashMap::new())),
            cache_limit: Arc::new(AtomicU64::new(100 * 1024 * 1024)),
            chunk_size: Arc::new(AtomicU32::new(1024 * 1024)),
            max_concurrent_operations: Arc::new(AtomicU32::new(5)),
            network_state: Arc::new(Mutex::new(NetworkStatsState::default())),
            total_capacity: 1024 * 1024 * 1024,
        }
    }

    /// Uploads a large file with chunking support.
    pub async fn upload_large_file(
        &self,
        file_data: Vec<u8>,
        filename: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        self.upload_compat_file(file_data, filename, None, progress_listener)
            .await
    }

    /// Uploads a file and records compatibility metadata and statistics.
    async fn upload_compat_file(
        &self,
        file_data: Vec<u8>,
        filename: String,
        metadata: Option<HashMap<String, String>>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let cached_files = Arc::clone(&self.cached_files);
        let synced_files = Arc::clone(&self.synced_files);
        let recent_operations = Arc::clone(&self.recent_operations);
        let network_state = Arc::clone(&self.network_state);
        let data = bytes::Bytes::from(file_data);
        let total_size = data.len() as u64;
        let started_at = now_ms();
        let operation_id = format!("upload:{}", uuid::Uuid::new_v4());

        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                let request_start = std::time::Instant::now();
                let result = inner.upload_large_file(data, &filename, callback).await;
                let elapsed_ms = request_start.elapsed().as_millis() as f64;

                let file_id = match result {
                    Ok(file_id) => file_id,
                    Err(err) => {
                        let mut state = network_state.lock().await;
                        state.requests_sent = state.requests_sent.saturating_add(1);
                        state.failed_requests = state.failed_requests.saturating_add(1);
                        state.last_activity_at = now_ms();
                        return Err(err);
                    }
                };

                let created_at = now_ms();
                let file_info = build_local_file_info(
                    file_id.clone(),
                    filename.clone(),
                    total_size,
                    metadata,
                    created_at,
                );
                let mut cached = cached_files.write().await;
                let mut synced = synced_files.write().await;
                let mut operations = recent_operations.write().await;
                let mut state = network_state.lock().await;
                cached.insert(file_id.clone(), file_info);
                synced.insert(file_id.clone());
                operations.insert(
                    operation_id.clone(),
                    FileOperation {
                        id: operation_id,
                        file_id: file_id.clone(),
                        filename,
                        status: FileOperationStatus::Completed,
                        total_bytes: total_size,
                        transferred_bytes: total_size,
                        progress_percentage: 100.0,
                        started_at,
                        completed_at: Some(created_at),
                        error_message: None,
                        is_resumable: false,
                        resume_offset: None,
                    },
                );

                state.bytes_sent = state.bytes_sent.saturating_add(total_size);
                state.requests_sent = state.requests_sent.saturating_add(1);
                state.requests_received = state.requests_received.saturating_add(1);
                state.total_response_time_ms += elapsed_ms;
                state.response_samples = state.response_samples.saturating_add(1);
                state.last_activity_at = now_ms();

                Ok(file_id)
            })
            .await?;
        convert_result(result)
    }

    /// Import bytes into the SDK cache and return a cached handle JSON payload.
    pub async fn prepare_local_file_from_bytes_json(
        &self,
        file_data: Vec<u8>,
        filename: String,
        mime_type: Option<String>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .prepare_local_file_from_bytes(
                        bytes::Bytes::from(file_data),
                        &filename,
                        mime_type.as_deref(),
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Copy a native local file into the SDK cache and return a cached handle JSON payload.
    pub async fn prepare_local_file_from_path_json(
        &self,
        local_path: String,
        mime_type: Option<String>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .prepare_local_file_from_path(&local_path, mime_type.as_deref())
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Upload an SDK-cached local file and return a FileUploadResult JSON payload.
    pub async fn upload_cached_file_json(
        &self,
        local_file_id: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_optional_json::<CoreFileUploadOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .upload_cached_file(&local_file_id, options, callback)
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Enqueue an SDK-cached local file upload task and return a FileResourceTask JSON payload.
    pub async fn enqueue_upload_cached_file_json(
        &self,
        local_file_id: String,
        options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_optional_json::<CoreFileUploadOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_upload_cached_file(&local_file_id, options)
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Import bytes into the SDK cache, upload the cached copy, and return JSON.
    pub async fn prepare_and_upload_file_from_bytes_json(
        &self,
        file_data: Vec<u8>,
        filename: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_optional_json::<CoreFileUploadOptions>(upload_options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .prepare_and_upload_file_from_bytes(
                        bytes::Bytes::from(file_data),
                        &filename,
                        mime_type.as_deref(),
                        options,
                        callback,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Import bytes into cache and upload as a recoverable FileResourceTask.
    pub async fn enqueue_prepare_and_upload_file_from_bytes_json(
        &self,
        file_data: Vec<u8>,
        filename: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_optional_json::<CoreFileUploadOptions>(upload_options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_prepare_and_upload_file_from_bytes(
                        bytes::Bytes::from(file_data),
                        &filename,
                        mime_type.as_deref(),
                        options,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Import a native local path into the SDK cache, upload the cached copy, and return JSON.
    pub async fn prepare_and_upload_file_from_path_json(
        &self,
        local_path: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_optional_json::<CoreFileUploadOptions>(upload_options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .prepare_and_upload_file_from_path(
                        &local_path,
                        mime_type.as_deref(),
                        options,
                        callback,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Import a local path into cache and upload as a recoverable FileResourceTask.
    pub async fn enqueue_prepare_and_upload_file_from_path_json(
        &self,
        local_path: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_optional_json::<CoreFileUploadOptions>(upload_options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_prepare_and_upload_file_from_path(
                        &local_path,
                        mime_type.as_deref(),
                        options,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Return a usable local file handle by file_id, downloading or deriving variants as needed.
    pub async fn get_or_prepare_file_json(
        &self,
        file_id: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreFileAccessOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner.get_or_prepare_file(&file_id, options, callback).await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Enqueue a native get-or-prepare download task to a local path and return task JSON.
    pub async fn enqueue_get_or_prepare_file_to_path_json(
        &self,
        file_id: String,
        local_path: String,
        options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreFileAccessOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_get_or_prepare_file_to_path(&file_id, &local_path, options)
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Pause a high-level file resource task.
    pub async fn pause_file_resource_task(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.pause_file_resource_task(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Resume a high-level file resource task.
    pub async fn resume_file_resource_task(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.resume_file_resource_task(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Cancel a high-level file resource task and clean local temporary sidecars.
    pub async fn cancel_file_resource_task(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.cancel_file_resource_task(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Return a high-level file resource task JSON payload.
    pub async fn get_file_resource_task_json(&self, task_id: String) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.get_file_resource_task(&task_id).await })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Return all high-level file resource tasks as JSON.
    pub async fn list_file_resource_tasks_json(&self) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.list_file_resource_tasks().await })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Return a high-level file resource task request snapshot JSON payload.
    pub async fn get_file_resource_task_request_json(
        &self,
        task_id: String,
    ) -> FfiResult<Option<String>> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.get_file_resource_task_request_json(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Remove a high-level file resource task and its request snapshot.
    pub async fn remove_file_resource_task(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.remove_file_resource_task(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Release a temporary usable file handle created by get_or_prepare_file_json.
    pub async fn release_usable_file(&self, handle_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.release_usable_file(&handle_id).await })
            .await?;
        convert_result(result)
    }

    /// Return a usable media resource JSON payload by primary file_id.
    pub async fn get_or_prepare_media_json(
        &self,
        file_id: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreMediaAccessOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .get_or_prepare_media(&file_id, options, callback)
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Prepare a media resource as a recoverable FileResourceTask.
    pub async fn enqueue_get_or_prepare_media_json(
        &self,
        file_id: String,
        options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreMediaAccessOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner.enqueue_get_or_prepare_media(&file_id, options).await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Upload video and cover cached files as a single ordered media relation workflow.
    pub async fn prepare_and_upload_video_with_cover_json(
        &self,
        video_local_file_id: String,
        cover_local_file_id: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreVideoUploadOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .prepare_and_upload_video_with_cover(
                        &video_local_file_id,
                        &cover_local_file_id,
                        options,
                        callback,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Upload video and cover cached files as a recoverable FileResourceTask.
    pub async fn enqueue_prepare_and_upload_video_with_cover_json(
        &self,
        video_local_file_id: String,
        cover_local_file_id: String,
        options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreVideoUploadOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_prepare_and_upload_video_with_cover(
                        &video_local_file_id,
                        &cover_local_file_id,
                        options,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Upload video after extracting its cover from the final upload video in SDK cache.
    pub async fn prepare_and_upload_video_extracting_cover_json(
        &self,
        video_local_file_id: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreVideoUploadOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .prepare_and_upload_video_extracting_cover(
                        &video_local_file_id,
                        options,
                        callback,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Upload video after cover extraction as a recoverable FileResourceTask.
    pub async fn enqueue_prepare_and_upload_video_extracting_cover_json(
        &self,
        video_local_file_id: String,
        options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = parse_typed_json_or_default::<CoreVideoUploadOptions>(options_json)?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_prepare_and_upload_video_extracting_cover(
                        &video_local_file_id,
                        options,
                    )
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Registers or clears the platform-native media processor.
    pub async fn set_platform_media_processor(
        &self,
        processor: Option<Arc<dyn PlatformMediaProcessor>>,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(processor) = processor {
            self.inner
                .register_platform_media_processor(Arc::new(PlatformMediaProcessorAdapter {
                    processor,
                }))
                .await;
        } else {
            self.inner.clear_platform_media_processor().await;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = processor;
    }

    /// Registers or clears the platform-native media composition processor.
    pub async fn set_platform_media_composition_processor(
        &self,
        processor: Option<Arc<dyn PlatformMediaCompositionProcessor>>,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(processor) = processor {
            self.inner
                .register_platform_media_composition_processor(Arc::new(
                    PlatformMediaCompositionProcessorAdapter { processor },
                ))
                .await;
        } else {
            self.inner
                .clear_platform_media_composition_processor()
                .await;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = processor;
    }

    /// Uploads a large file and attaches the supplied metadata to its local record.
    pub async fn upload_large_file_with_options(
        &self,
        file_data: Vec<u8>,
        filename: String,
        metadata: Option<HashMap<String, String>>,
        _enable_compression: bool,
        _enable_encryption: bool,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        self.upload_compat_file(file_data, filename, metadata, progress_listener)
            .await
    }

    /// Downloads a file and records the result in the compatibility cache and statistics.
    pub async fn download_file(
        &self,
        file_id: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<Vec<u8>> {
        let inner = Arc::clone(&self.inner);
        let cached_files = Arc::clone(&self.cached_files);
        let synced_files = Arc::clone(&self.synced_files);
        let recent_operations = Arc::clone(&self.recent_operations);
        let network_state = Arc::clone(&self.network_state);
        let started_at = now_ms();
        let operation_id = format!("download:{}", uuid::Uuid::new_v4());
        let file_id_for_op = file_id.clone();

        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                let request_start = std::time::Instant::now();
                let result = inner.download_file(&file_id, callback).await;
                let elapsed_ms = request_start.elapsed().as_millis() as f64;
                let bytes = match result {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        let mut state = network_state.lock().await;
                        state.requests_sent = state.requests_sent.saturating_add(1);
                        state.failed_requests = state.failed_requests.saturating_add(1);
                        state.last_activity_at = now_ms();
                        return Err(err);
                    }
                };
                let size = bytes.len() as u64;
                let now = now_ms();

                // Leave no partially recorded download if the foreign future is cancelled.
                let mut cached = cached_files.write().await;
                let mut synced = synced_files.write().await;
                let mut operations = recent_operations.write().await;
                let mut state = network_state.lock().await;
                cached.insert(
                    file_id.clone(),
                    build_local_file_info(
                        file_id.clone(),
                        format!("file_{}", file_id),
                        size,
                        None,
                        now,
                    ),
                );
                synced.insert(file_id.clone());
                operations.insert(
                    operation_id.clone(),
                    FileOperation {
                        id: operation_id,
                        file_id: file_id_for_op,
                        filename: format!("file_{}", file_id),
                        status: FileOperationStatus::Completed,
                        total_bytes: size,
                        transferred_bytes: size,
                        progress_percentage: 100.0,
                        started_at,
                        completed_at: Some(now),
                        error_message: None,
                        is_resumable: false,
                        resume_offset: None,
                    },
                );

                state.bytes_received = state.bytes_received.saturating_add(size);
                state.requests_sent = state.requests_sent.saturating_add(1);
                state.requests_received = state.requests_received.saturating_add(1);
                state.total_response_time_ms += elapsed_ms;
                state.response_samples = state.response_samples.saturating_add(1);
                state.last_activity_at = now_ms();

                Ok(bytes.to_vec())
            })
            .await?;
        convert_result(result)
    }

    /// Enqueue an upload task and return immediately with task metadata.
    pub async fn enqueue_upload_file(
        &self,
        file_data: Vec<u8>,
        filename: String,
    ) -> FfiResult<FileTransferTask> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_upload_file(bytes::Bytes::from(file_data), &filename)
                    .await
            })
            .await?;
        convert_result(result).map(transfer_task_from_core)
    }

    /// Enqueue a download task and return immediately with task metadata.
    pub async fn enqueue_download_file(&self, file_id: String) -> FfiResult<FileTransferTask> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.enqueue_download_file(&file_id).await })
            .await?;
        convert_result(result).map(transfer_task_from_core)
    }

    /// Enqueue a native download task that writes to a local path.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn enqueue_download_file_to_path(
        &self,
        file_id: String,
        local_path: String,
    ) -> FfiResult<FileTransferTask> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .enqueue_download_file_to_path(&file_id, &local_path)
                    .await
            })
            .await?;
        convert_result(result).map(transfer_task_from_core)
    }

    /// Pause a transfer task.
    pub async fn pause_transfer(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.pause_transfer(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Resume a transfer task.
    pub async fn resume_transfer(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.resume_transfer(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Cancel a transfer task.
    pub async fn cancel_transfer(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.cancel_transfer(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Retry a transfer task.
    pub async fn retry_transfer(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.retry_transfer(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Remove a non-running transfer task and release retained request context.
    pub async fn remove_transfer(&self, task_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.remove_transfer(&task_id).await })
            .await?;
        convert_result(result)
    }

    /// Pause all upload tasks.
    pub async fn pause_all_uploads(&self) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.pause_all_uploads().await })
            .await?;
        convert_result(result)
    }

    /// Resume all upload tasks.
    pub async fn resume_all_uploads(&self) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.resume_all_uploads().await })
            .await?;
        convert_result(result)
    }

    /// Pause all download tasks.
    pub async fn pause_all_downloads(&self) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.pause_all_downloads().await })
            .await?;
        convert_result(result)
    }

    /// Resume all download tasks.
    pub async fn resume_all_downloads(&self) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.resume_all_downloads().await })
            .await?;
        convert_result(result)
    }

    /// Get a transfer task snapshot.
    pub async fn get_transfer_task(&self, task_id: String) -> FfiResult<FileTransferTask> {
        convert_result(self.inner.get_transfer_task(&task_id).await).map(transfer_task_from_core)
    }

    /// List transfer tasks.
    pub async fn list_transfer_tasks(
        &self,
        kind: Option<FileTransferKind>,
        status: Option<FileTransferStatus>,
    ) -> Vec<FileTransferTask> {
        self.inner
            .list_transfer_tasks(
                kind.map(transfer_kind_to_core),
                status.map(transfer_status_to_core),
            )
            .await
            .into_iter()
            .map(transfer_task_from_core)
            .collect()
    }

    /// Record an app-level file message send for later querying.
    pub async fn record_file_send(
        &self,
        file_id: String,
        recipient: String,
        caption: Option<String>,
        message_id: Option<String>,
        transfer_task_id: Option<String>,
    ) -> FfiResult<FileSendRecord> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .record_file_send(
                        &file_id,
                        &recipient,
                        caption.as_deref(),
                        message_id.as_deref(),
                        transfer_task_id.as_deref(),
                    )
                    .await
            })
            .await?;
        convert_result(result).map(file_send_record_from_core)
    }

    /// Update a file send record status.
    pub async fn update_file_send_record_status(
        &self,
        record_id: String,
        status: String,
        message_id: Option<String>,
        error_message: Option<String>,
    ) -> FfiResult<FileSendRecord> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .update_file_send_record_status(
                        &record_id,
                        &status,
                        message_id.as_deref(),
                        error_message.as_deref(),
                    )
                    .await
            })
            .await?;
        convert_result(result).map(file_send_record_from_core)
    }

    /// Get one file send record.
    pub async fn get_file_send_record(&self, record_id: String) -> FfiResult<FileSendRecord> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.get_file_send_record(&record_id).await })
            .await?;
        convert_result(result).map(file_send_record_from_core)
    }

    /// List file send records by optional file_id/status.
    pub async fn list_file_send_records(
        &self,
        file_id: Option<String>,
        status: Option<String>,
    ) -> FfiResult<Vec<FileSendRecord>> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move {
                inner
                    .list_file_send_records(file_id.as_deref(), status.as_deref())
                    .await
            })
            .await?;
        convert_result(result).map(|records| {
            records
                .into_iter()
                .map(file_send_record_from_core)
                .collect()
        })
    }

    /// Remove one file send record.
    pub async fn remove_file_send_record(&self, record_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.remove_file_send_record(&record_id).await })
            .await?;
        convert_result(result)
    }

    /// Remove all send records linked to a file_id.
    pub async fn remove_file_send_records_for_file(&self, file_id: String) -> FfiResult<u64> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(
                async move { inner.remove_file_send_records_for_file(&file_id).await },
            )
            .await?;
        convert_result(result).map(|count| count as u64)
    }

    /// Set upload file-level concurrency.
    pub async fn set_upload_concurrency(&self, max_uploads: u32) {
        self.inner
            .set_upload_concurrency(max_uploads as usize)
            .await;
    }

    /// Set download file-level concurrency.
    pub async fn set_download_concurrency(&self, max_downloads: u32) {
        self.inner
            .set_download_concurrency(max_downloads as usize)
            .await;
    }

    /// Downloads a file and writes the resulting bytes to the requested path.
    pub async fn download_file_to_path(
        &self,
        file_id: String,
        local_path: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<Vec<u8>> {
        let bytes = self.download_file(file_id, progress_listener).await?;
        self.runtime
            .run_blocking(move || {
                std::fs::write(&local_path, &bytes)
                    .map_err(|_| crate::error::SdkError::file_operation_error())?;
                Ok(bytes)
            })
            .await?
    }

    /// Refreshes progress for an interrupted upload.
    pub async fn resume_upload(
        &self,
        upload_id: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);

        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner.resume_upload(&upload_id, callback).await
            })
            .await?;
        convert_result(result)
    }

    /// Retries a download using the same file identifier and cache.
    pub async fn resume_download(
        &self,
        download_id: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<()> {
        self.download_file(download_id, progress_listener)
            .await
            .map(|_| ())
    }

    /// Download file in chunks with resumable sidecar state and write to local path.
    pub async fn download_file_chunked_to_path(
        &self,
        file_id: String,
        local_path: String,
        chunk_size: u64,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<()> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (file_id, local_path, chunk_size, progress_listener);
            return Err(crate::error::SdkError::feature_not_supported());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let inner = Arc::clone(&self.inner);
            let result = self
                .runtime
                .run_local(move || async move {
                    let callback =
                        progress_listener.map(|listener| ProgressListenerAdapter { listener });
                    inner
                        .download_chunked_with_resume(&file_id, &local_path, chunk_size, callback)
                        .await
                })
                .await?;
            convert_result(result)
        }
    }

    /// Get resumable operations
    pub async fn get_resumable_operations(&self) -> Vec<FileOperation> {
        self.recent_operations
            .read()
            .await
            .values()
            .filter(|op| op.is_resumable || matches!(op.status, FileOperationStatus::Pending))
            .cloned()
            .collect()
    }

    /// Uploads the batch in input order and returns the first encountered error.
    pub async fn upload_multiple_files(
        &self,
        files_data: Vec<Vec<u8>>,
        filenames: Vec<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<Vec<String>> {
        if files_data.len() != filenames.len() {
            return Err(crate::error::SdkError::invalid_input());
        }

        let inner = Arc::clone(&self.inner);

        let result = self
            .runtime
            .run_local(move || async move {
                let mut file_ids = Vec::with_capacity(filenames.len());

                for (data, filename) in files_data.into_iter().zip(filenames) {
                    let bytes = bytes::Bytes::from(data);
                    let callback = progress_listener
                        .clone()
                        .map(|listener| ProgressListenerAdapter { listener });
                    file_ids.push(inner.upload_large_file(bytes, &filename, callback).await?);
                }

                Ok(file_ids)
            })
            .await?;
        convert_result(result)
    }

    /// Downloads the batch in input order and returns the first encountered error.
    pub async fn download_multiple_files(
        &self,
        file_ids: Vec<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<Vec<Vec<u8>>> {
        let inner = Arc::clone(&self.inner);

        let result = self
            .runtime
            .run_local(move || async move {
                let mut files_data = Vec::with_capacity(file_ids.len());

                for file_id in file_ids {
                    let callback = progress_listener
                        .clone()
                        .map(|listener| ProgressListenerAdapter { listener });
                    let bytes = inner.download_file(&file_id, callback).await?;
                    files_data.push(bytes.to_vec());
                }

                Ok(files_data)
            })
            .await?;
        convert_result(result)
    }

    /// Removes multiple compatibility cache records.
    pub async fn delete_multiple_files(&self, file_ids: Vec<String>) -> FfiResult<()> {
        if file_ids.is_empty() {
            return Ok(());
        }
        let mut cache = self.cached_files.write().await;
        let mut synced = self.synced_files.write().await;
        for file_id in file_ids {
            cache.remove(&file_id);
            synced.remove(&file_id);
        }
        Ok(())
    }

    /// Clears the core cache and local compatibility records before returning.
    pub async fn clear_cache(&self) {
        let inner = Arc::clone(&self.inner);
        let cached_files = Arc::clone(&self.cached_files);
        let synced_files = Arc::clone(&self.synced_files);
        let _ = self
            .runtime
            .run_to_completion(async move {
                let _ = inner.clear_cache().await;
                let mut cached = cached_files.write().await;
                let mut synced = synced_files.write().await;
                cached.clear();
                synced.clear();
            })
            .await;
    }

    /// Removes the compatibility cache record for a file.
    pub async fn clear_cache_for_file(&self, file_id: String) {
        let mut cached = self.cached_files.write().await;
        let mut synced = self.synced_files.write().await;
        cached.remove(&file_id);
        synced.remove(&file_id);
    }

    /// Returns the total size of the in-memory and persistent caches.
    pub async fn get_cache_size(&self) -> u64 {
        let inner = Arc::clone(&self.inner);
        self.runtime
            .run(async move { inner.get_cache_size().await })
            .await
            .unwrap_or_default()
    }

    /// Get cache limit
    pub fn get_cache_limit(&self) -> u64 {
        self.cache_limit.load(Ordering::Relaxed)
    }

    /// Set cache limit
    pub fn set_cache_limit(&self, limit: u64) {
        if limit == 0 {
            return;
        }
        self.cache_limit.store(limit, Ordering::Relaxed);
    }

    /// Prunes compatibility records to the configured limit and applies the core cache policy.
    pub async fn optimize_cache(&self) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let cached_files = Arc::clone(&self.cached_files);
        let limit = self.cache_limit.load(Ordering::Relaxed);
        self.runtime
            .run_to_completion(async move {
                let mut files = cached_files.write().await;
                let mut entries: Vec<(String, FileInfo)> = files
                    .iter()
                    .map(|(file_id, info)| (file_id.clone(), info.clone()))
                    .collect();
                entries.sort_by(|(_, left), (_, right)| right.created_at.cmp(&left.created_at));

                let mut kept = HashMap::new();
                let mut used = 0u64;
                for (file_id, info) in entries {
                    if used.saturating_add(info.size) > limit {
                        continue;
                    }
                    used = used.saturating_add(info.size);
                    kept.insert(file_id, info);
                }

                *files = kept;
                let _ = inner.enforce_cache_cleanup_policy().await;
            })
            .await
    }

    /// Configure cache cleanup policy.
    ///
    /// strategy: 0=LeastRecentlyUsed, 1=OldestFirst, 2=LargestFirst, 3=LeastActiveScene
    pub async fn set_cache_cleanup_policy(
        &self,
        max_size_bytes: u64,
        target_size_bytes: u64,
        strategy: i32,
        keep_recent_files: u32,
    ) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        self.runtime
            .run_to_completion(async move {
                let policy = CoreFileCacheCleanupPolicy {
                    max_size_bytes,
                    target_size_bytes,
                    strategy: cleanup_strategy_from_i32(strategy),
                    keep_recent_files: keep_recent_files as usize,
                };
                inner.set_cache_cleanup_policy(policy).await;
            })
            .await
    }

    /// Execute cache cleanup policy and return deleted file count.
    pub async fn apply_cache_cleanup_policy(&self) -> FfiResult<u64> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.enforce_cache_cleanup_policy().await })
            .await?;
        convert_result(result).map(|deleted| deleted as u64)
    }

    /// Get rich cache statistics as JSON.
    pub async fn get_cache_stats_report_json(&self) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.get_cache_stats_report().await })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Reconcile cache index with physical cache files and return a JSON report.
    pub async fn reconcile_cache_index_json(&self) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.reconcile_cache_index().await })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Search cached files and return compact JSON result.
    pub async fn search_cached_files_json(
        &self,
        keyword: Option<String>,
        bucket: Option<String>,
        domain: Option<String>,
        scene_key: Option<String>,
        mime_prefix: Option<String>,
        limit: u32,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move {
                let query = CoreFileCacheSearchQuery {
                    keyword,
                    bucket,
                    domain,
                    scene_key,
                    mime_prefix,
                    limit: limit.max(1) as usize,
                };
                inner.search_cached_files(query).await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Probe the local cache by file_id and optional variant JSON.
    pub async fn probe_cached_file_json(
        &self,
        file_id: String,
        variant_json: Option<String>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let variant = parse_file_variant_spec_json(variant_json)?;
        let result = self
            .runtime
            .run(async move { inner.probe_cached_file(&file_id, variant).await })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Return a cached file handle, downloading and indexing the original file on cache miss.
    pub async fn get_or_download_cached_file_json(
        &self,
        file_id: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let options = parse_cache_lookup_options_json(options_json)?;
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .get_or_download_cached_file(&file_id, options, callback)
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Return a cached derived variant, creating it from the downloaded original on cache miss.
    pub async fn get_or_download_cached_variant_json(
        &self,
        file_id: String,
        variant_json: String,
        options_json: Option<String>,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let variant = parse_file_variant_spec_json(Some(variant_json))?
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        let options = parse_cache_lookup_options_json(options_json)?;
        let result = self
            .runtime
            .run_local(move || async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .get_or_download_cached_variant(&file_id, variant, options, callback)
                    .await
            })
            .await?;
        to_json_string(&convert_result(result)?)
    }

    /// Remove a single cached variant for a source file.
    pub async fn remove_cached_variant_json(
        &self,
        file_id: String,
        variant_json: String,
    ) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let variant = parse_file_variant_spec_json(Some(variant_json))?
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        let result = self
            .runtime
            .run_to_completion(async move { inner.remove_cached_variant(&file_id, variant).await })
            .await?;
        convert_result(result)
    }

    /// Remove the original cache entry and all derived variants for a source file.
    pub async fn remove_cached_file_family(&self, file_id: String) -> FfiResult<()> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.remove_cached_file_family(&file_id).await })
            .await?;
        convert_result(result)
    }

    /// Crop cached image by file_id and return local derived image path.
    pub async fn crop_cached_image(
        &self,
        file_id: String,
        target_width: u32,
        target_height: u32,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move {
                inner
                    .crop_cached_image(&file_id, target_width, target_height)
                    .await
            })
            .await?;
        convert_result(result)
    }

    /// Compress cached image by file_id and return local derived image path.
    pub async fn compress_cached_image(&self, file_id: String, quality: u8) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.compress_cached_image(&file_id, quality).await })
            .await?;
        convert_result(result)
    }

    /// Return linked FFmpeg/media engine probe JSON.
    pub fn ffmpeg_probe_json(&self) -> String {
        self.inner.ffmpeg_probe_json()
    }

    /// Return media composition schema and engine capabilities JSON.
    pub fn media_composition_capabilities_json(&self) -> String {
        self.inner.media_composition_capabilities_json()
    }

    /// Import an app-local media file into SDK cache and return its cached file_id.
    pub async fn import_local_media_file(
        &self,
        local_path: String,
        file_id_hint: Option<String>,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                inner
                    .import_local_media_file(&local_path, file_id_hint.as_deref())
                    .await
            })
            .await?;
        convert_result(result)
    }

    /// Probe cached media and return a task/result JSON payload.
    pub async fn probe_cached_media_json(&self, file_id: String) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move { inner.probe_cached_media_json(&file_id).await })
            .await?;
        convert_result(result)
    }

    /// Decode cached WebM first frame and return local PNG path.
    pub async fn decode_cached_webm_first_frame_png(&self, file_id: String) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move { inner.decode_cached_webm_first_frame_png(&file_id).await })
            .await?;
        convert_result(result)
    }

    /// Decode cached WebM into a PNG frame sequence manifest JSON.
    pub async fn decode_cached_webm_frame_sequence_json(
        &self,
        file_id: String,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move {
                inner
                    .decode_cached_webm_frame_sequence_json(
                        &file_id,
                        max_frames,
                        fallback_frame_interval_ms,
                    )
                    .await
            })
            .await?;
        convert_result(result)
    }

    /// Decode cached WebM into a raw RGBA frame sequence manifest JSON.
    pub async fn decode_cached_webm_rgba_frame_sequence_json(
        &self,
        file_id: String,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> FfiResult<String> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run(async move {
                inner
                    .decode_cached_webm_rgba_frame_sequence_json(
                        &file_id,
                        max_frames,
                        fallback_frame_interval_ms,
                    )
                    .await
            })
            .await?;
        convert_result(result)
    }

    /// Runs a media task described by JSON and returns its terminal state.
    pub async fn enqueue_media_task_json(&self, request_json: String) -> FfiResult<MediaTask> {
        self.enqueue_media_task_json_with_progress(request_json, None)
            .await
    }

    /// Runs a media composition task described by JSON.
    pub async fn enqueue_media_composition_json(
        &self,
        request_json: String,
    ) -> FfiResult<MediaTask> {
        self.enqueue_media_task_json(request_json).await
    }

    /// Runs a media task with progress notifications and records its terminal state.
    pub async fn enqueue_media_task_json_with_progress(
        &self,
        request_json: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<MediaTask> {
        let inner = Arc::clone(&self.inner);
        let result = self
            .runtime
            .run_to_completion(async move {
                let callback =
                    progress_listener.map(|listener| ProgressListenerAdapter { listener });
                inner
                    .enqueue_media_task_json_with_progress(&request_json, callback)
                    .await
            })
            .await?;
        convert_result(result).map(media_task_from_core)
    }

    /// Runs a media composition task with optional progress notifications.
    pub async fn enqueue_media_composition_json_with_progress(
        &self,
        request_json: String,
        progress_listener: Option<Arc<dyn ProgressListener>>,
    ) -> FfiResult<MediaTask> {
        self.enqueue_media_task_json_with_progress(request_json, progress_listener)
            .await
    }

    /// Return media task JSON by id.
    pub async fn get_media_task_json(&self, task_id: String) -> FfiResult<String> {
        convert_result(self.inner.get_media_task_json(&task_id).await)
    }

    /// List media tasks as JSON by optional status string.
    pub async fn list_media_tasks_json(&self, status: Option<String>) -> FfiResult<String> {
        convert_result(self.inner.list_media_tasks_json(status.as_deref()).await)
    }

    /// Cancel a queued/running media task.
    pub async fn cancel_media_task(&self, task_id: String) -> FfiResult<()> {
        convert_result(self.inner.cancel_media_task(&task_id).await)
    }

    /// Lists compatibility cache records in reverse creation order.
    pub async fn get_cached_files(&self) -> Vec<FileInfo> {
        let mut files: Vec<FileInfo> = self.cached_files.read().await.values().cloned().collect();
        files.sort_by(|left, right| right.created_at.cmp(&left.created_at));
        files
    }

    /// Marks the existing compatibility cache records as synced.
    pub async fn sync_with_server(&self) -> FfiResult<()> {
        let cached = self.cached_files.read().await;
        self.synced_files
            .write()
            .await
            .extend(cached.keys().cloned());
        Ok(())
    }

    /// Marks a compatibility cache record as synced.
    pub async fn sync_file(&self, file_id: String) -> FfiResult<()> {
        let cached = self.cached_files.read().await;
        if cached.contains_key(&file_id) {
            self.synced_files.write().await.insert(file_id);
            Ok(())
        } else {
            Err(crate::error::SdkError::not_found())
        }
    }

    /// Reports whether a compatibility cache record is marked as synced.
    pub async fn is_file_synced(&self, file_id: String) -> bool {
        self.synced_files.read().await.contains(&file_id)
    }

    /// Reports size and count for the cache and compatibility records.
    pub async fn get_storage_stats(&self) -> StorageStats {
        let total_size = self.total_capacity;
        let cache_size = self.get_cache_size().await;
        let (used_size, file_count) = {
            let files = self.cached_files.read().await;
            let used = files.values().map(|info| info.size).sum::<u64>();
            (used, files.len() as u32)
        };
        let available_size = total_size.saturating_sub(used_size);
        let usage_percentage = if total_size == 0 {
            0.0
        } else {
            (used_size as f64 / total_size as f64) * 100.0
        };

        StorageStats {
            total_size,
            used_size,
            available_size,
            file_count,
            message_count: 0,
            cache_size,
            usage_percentage,
        }
    }

    /// Reports network statistics for the compatibility transfer methods.
    pub async fn get_network_stats(&self) -> NetworkStats {
        let state = self.network_state.lock().await;
        let average_response_time_ms = if state.response_samples == 0 {
            0.0
        } else {
            state.total_response_time_ms / f64::from(state.response_samples)
        };
        NetworkStats {
            bytes_sent: state.bytes_sent,
            bytes_received: state.bytes_received,
            requests_sent: state.requests_sent,
            requests_received: state.requests_received,
            failed_requests: state.failed_requests,
            average_response_time_ms,
            last_activity_at: state.last_activity_at,
        }
    }

    /// Set chunk size
    pub fn set_chunk_size(&self, chunk_size: u32) {
        if chunk_size > 0 {
            self.chunk_size.store(chunk_size, Ordering::Relaxed);
        }
    }

    /// Get chunk size
    pub fn get_chunk_size(&self) -> u32 {
        self.chunk_size.load(Ordering::Relaxed)
    }

    /// Set max concurrent operations
    pub fn set_max_concurrent_operations(&self, max_operations: u32) {
        if max_operations > 0 {
            self.max_concurrent_operations
                .store(max_operations, Ordering::Relaxed);
        }
    }

    /// Get max concurrent operations
    pub fn get_max_concurrent_operations(&self) -> u32 {
        self.max_concurrent_operations.load(Ordering::Relaxed)
    }

    /// Set file operation listener
    pub fn set_file_operation_listener(&self, listener: Option<Arc<dyn FileOperationListener>>) {
        let operation_listener = self.operation_listener.clone();
        self.executor().spawn(async move {
            let mut guard = operation_listener.write().await;
            *guard = listener;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An async host can manage a local upload before there is any server request.
    #[tokio::test]
    async fn should_manage_file_chunks_on_a_foreign_executor() {
        let endpoint = "http://127.0.0.1:1".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let files = FileClient::new(endpoint, auth).unwrap();
        let upload = files
            .start_chunked_upload("part.bin".into(), 4, None)
            .await
            .unwrap();

        files
            .upload_chunk(upload.clone(), 0, vec![1, 2], None)
            .await
            .unwrap();
        let state = files.get_operation_status(upload.clone()).await.unwrap();
        assert_eq!(state.transferred_bytes, 2);
        assert_eq!(state.total_bytes, 4);

        files.pause_operation(upload.clone()).await.unwrap();
        assert!(matches!(
            files
                .upload_chunk(upload.clone(), 1, vec![3, 4], None)
                .await,
            Err(crate::error::SdkError::OperationCancelled { .. })
        ));
        files.resume_operation(upload.clone()).await.unwrap();
        files
            .upload_chunk(upload.clone(), 1, vec![3, 4], None)
            .await
            .unwrap();
        assert_eq!(files.get_active_operations().await[0].transferred_bytes, 4);
        files.abort_chunked_upload(upload.clone()).await.unwrap();
        assert!(matches!(
            files.get_operation_status(upload).await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
    }

    /// Metadata operations share the same async local catalogue.
    #[tokio::test]
    async fn should_update_copy_and_delete_file_metadata_on_a_foreign_executor() {
        let endpoint = "http://127.0.0.1:1".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let files = FileClient::new(endpoint, auth).unwrap();
        let original = "original".to_owned();
        let metadata = HashMap::from([("source".to_owned(), "test".to_owned())]);
        files.local_files.write().await.insert(
            original.clone(),
            build_local_file_info(original.clone(), "part.bin".into(), 4, None, 1),
        );
        files
            .update_file_metadata(original.clone(), metadata.clone())
            .await
            .unwrap();
        let copy = files
            .copy_file(original.clone(), "copy.bin".into())
            .await
            .unwrap();
        assert_eq!(
            files.get_file_info(copy.clone()).await.unwrap().metadata,
            Some(metadata)
        );
        assert_eq!(files.list_files(Some(1), None).await.unwrap()[0].id, copy);
        files.delete_file(original.clone()).await.unwrap();
        assert!(matches!(
            files.get_file_info(original).await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
    }
    #[cfg(feature = "im")]
    use async_trait::async_trait;
    #[cfg(feature = "im")]
    use im_protocol::protocol::{
        ApiInvokeModeValue, ApiMethodId, ApiRequest, FileDownloadRequest, FileDownloadResponse,
        FileGetFsConfigResponse, FileIdFormatValue, FileStorageModeValue, FileUploadRequest,
        FileUploadResponse,
    };
    #[cfg(feature = "im")]
    use mp_sdk_core::errors::SdkError as CoreRuntimeError;
    #[cfg(feature = "im")]
    use mp_sdk_core::group_channel_session::SessionRpcTransport;
    #[cfg(feature = "im")]
    use prost::Message;
    #[cfg(feature = "im")]
    use std::path::Path;
    use std::sync::Mutex as StdMutex;

    struct MockFfiCompositionProcessor;

    impl PlatformMediaCompositionProcessor for MockFfiCompositionProcessor {
        fn probe_composition_capabilities_json(&self) -> FfiResult<String> {
            Ok(r#"{"mock":true}"#.to_string())
        }

        fn compose_media_json(&self, request_json: String) -> FfiResult<String> {
            let request: serde_json::Value = serde_json::from_str(&request_json)
                .map_err(|_| crate::error::SdkError::invalid_input())?;
            let output_path = request["output_local_path"]
                .as_str()
                .ok_or_else(crate::error::SdkError::invalid_input)?;
            std::fs::write(output_path, b"ffi-platform-composition")
                .map_err(|_| crate::error::SdkError::file_operation_error())?;
            Ok(serde_json::json!({
                "engine": "ffi-mock-platform-composition",
                "output_local_path": output_path,
                "mime_type": "video/mp4",
                "result_json": "{\"ffi_mock\":true}"
            })
            .to_string())
        }

        fn cancel_composition_task(&self, _task_id: String) -> FfiResult<bool> {
            Ok(true)
        }
    }

    #[test]
    fn parses_cache_variant_json_for_center_crop() {
        let variant = parse_file_variant_spec_json(Some(
            r#"{"kind":"center_crop","width":120,"height":90,"format":"png","quality":85}"#
                .to_string(),
        ))
        .expect("parse variant")
        .expect("variant");

        assert_eq!(variant.kind, CoreFileVariantKind::CenterCrop);
        assert_eq!(variant.width, Some(120));
        assert_eq!(variant.height, Some(90));
        assert_eq!(variant.format.as_deref(), Some("png"));
        assert_eq!(variant.quality, Some(85));
        assert_eq!(variant.variant_key(), "center_crop:120x90:png:q85");
    }

    #[test]
    fn rejects_center_crop_variant_without_dimensions() {
        let err = parse_file_variant_spec_json(Some(r#"{"kind":"center_crop"}"#.to_string()))
            .expect_err("center crop requires dimensions");
        assert!(matches!(err, crate::error::SdkError::InvalidInput { .. }));
    }

    #[test]
    fn parses_cache_lookup_options_json_with_defaults() {
        let options = parse_cache_lookup_options_json(Some(
            r#"{"bucket":"avatars","force_refresh":true,"negative_cache_ttl_secs":60,"chunk_size":4096}"#
                .to_string(),
        ))
        .expect("parse options");

        assert_eq!(options.bucket.as_deref(), Some("avatars"));
        assert!(options.force_refresh);
        assert_eq!(options.negative_cache_ttl_secs, 60);
        assert_eq!(options.chunk_size, Some(4096));

        let defaults = parse_cache_lookup_options_json(None).expect("default options");
        assert!(!defaults.force_refresh);
        assert!(defaults.negative_cache_ttl_secs > 0);
        assert!(defaults.chunk_size.is_none());
    }

    /// Creates a file manager in an async test's runtime.
    async fn test_file_manager() -> FileManager {
        let auth = Arc::new(
            crate::auth::AuthManager::create("http://127.0.0.1:1".to_owned())
                .await
                .expect("auth manager"),
        );
        let file_client =
            Arc::new(FileClient::new("http://127.0.0.1:1".to_string(), auth).expect("file client"));
        FileManager::create(file_client)
            .await
            .expect("file manager")
    }

    /// A host task can enqueue and control a queued transfer without blocking Tokio.
    #[tokio::test]
    async fn should_control_file_manager_transfers_from_a_foreign_executor() {
        let files = test_file_manager().await;
        files.pause_all_uploads().await.unwrap();
        let queued = files
            .enqueue_upload_file(vec![1, 2, 3], "queued.bin".into())
            .await
            .unwrap();
        let task_id = queued.task_id;
        files.pause_transfer(task_id.clone()).await.unwrap();
        assert!(matches!(
            files
                .get_transfer_task(task_id.clone())
                .await
                .unwrap()
                .status,
            FileTransferStatus::Paused
        ));
        let matching = files
            .list_transfer_tasks(
                Some(FileTransferKind::Upload),
                Some(FileTransferStatus::Paused),
            )
            .await;
        assert!(matching.iter().any(|task| task.task_id == task_id));
        files.resume_transfer(task_id.clone()).await.unwrap();
        files.cancel_transfer(task_id.clone()).await.unwrap();
        files.remove_transfer(task_id.clone()).await.unwrap();
        assert!(!files
            .list_transfer_tasks(None, None)
            .await
            .iter()
            .any(|task| task.task_id == task_id));
        assert!(matches!(
            files.get_transfer_task(task_id).await,
            Err(crate::error::SdkError::FileOperationError { .. })
        ));
    }

    /// File-resource admission and snapshot reads are safe on an async host.
    #[tokio::test]
    async fn should_enqueue_and_read_file_resource_tasks_from_a_foreign_executor() {
        let files = test_file_manager().await;
        files.pause_all_downloads().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("queued-resource.bin");
        let json = files
            .enqueue_get_or_prepare_file_to_path_json(
                "ffi-queued-resource".into(),
                path.to_string_lossy().into_owned(),
                None,
            )
            .await
            .unwrap();
        let queued: serde_json::Value = serde_json::from_str(&json).unwrap();
        let task_id = queued["task_id"].as_str().unwrap().to_owned();
        let found = files
            .get_file_resource_task_json(task_id.clone())
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&found).unwrap()["task_id"],
            task_id
        );
        let request = files
            .get_file_resource_task_request_json(task_id.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(request.contains("ffi-queued-resource"));
        assert!(files
            .list_file_resource_tasks_json()
            .await
            .unwrap()
            .contains(&task_id));
        files.inner().shutdown().await.unwrap();
    }

    /// A host task can record, query and remove a file's send history.
    #[tokio::test]
    async fn should_manage_file_send_records_from_a_foreign_executor() {
        let files = test_file_manager().await;
        let file_id = "ffi-send-record".to_owned();
        let record = files
            .record_file_send(
                file_id.clone(),
                "user:42".into(),
                Some("caption".into()),
                None,
                None,
            )
            .await
            .unwrap();
        let record_id = record.record_id;
        let updated = files
            .update_file_send_record_status(
                record_id.clone(),
                "sent".into(),
                Some("msg-1".into()),
                None,
            )
            .await
            .unwrap();
        assert_eq!(updated.message_id.as_deref(), Some("msg-1"));
        let listed = files
            .list_file_send_records(Some(file_id.clone()), Some("sent".into()))
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            files
                .get_file_send_record(record_id.clone())
                .await
                .unwrap()
                .record_id,
            listed[0].record_id
        );
        assert_eq!(
            files
                .remove_file_send_records_for_file(file_id)
                .await
                .unwrap(),
            1
        );
        assert!(matches!(
            files.get_file_send_record(record_id).await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
    }

    /// Local bytes and paths can be prepared from a foreign async task.
    #[tokio::test]
    async fn should_prepare_bytes_and_paths_from_a_foreign_executor() {
        let files = test_file_manager().await;
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.txt");
        tokio::fs::write(&source, b"from path").await.unwrap();
        let bytes = files
            .prepare_local_file_from_bytes_json(b"from bytes".to_vec(), "bytes.txt".into(), None)
            .await
            .unwrap();
        let path = files
            .prepare_local_file_from_path_json(source.to_string_lossy().into_owned(), None)
            .await
            .unwrap();
        for (encoded, expected) in [(bytes, b"from bytes".as_slice()), (path, b"from path")] {
            let handle: serde_json::Value = serde_json::from_str(&encoded).unwrap();
            let local_path = handle["local_path"].as_str().unwrap();
            assert_eq!(tokio::fs::read(local_path).await.unwrap(), expected);
        }
    }

    /// A foreign async caller can initialize file handles before transferring data.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn ffi_file_runtime_diagnostics_empty_without_file_runtime() {
        let auth = Arc::new(
            crate::auth::AuthManager::create("http://127.0.0.1:1".to_owned())
                .await
                .expect("auth manager"),
        );
        let file_client =
            Arc::new(FileClient::new("http://127.0.0.1:1".to_string(), auth).expect("file client"));
        let manager = FileManager::create(file_client.clone())
            .await
            .expect("file manager");

        assert!(file_client
            .drain_file_runtime_diagnostics()
            .expect("client diagnostics")
            .is_empty());
        assert!(manager
            .drain_file_runtime_diagnostics()
            .expect("manager diagnostics")
            .is_empty());
    }

    #[cfg(feature = "im")]
    struct RecordingFileRpcTransport {
        requests: StdMutex<Vec<ApiRequest>>,
        file_id: String,
    }

    #[cfg(feature = "im")]
    impl RecordingFileRpcTransport {
        fn new() -> Self {
            Self {
                requests: StdMutex::new(Vec::new()),
                file_id: format!("ffi-file-rpc-{}", uuid::Uuid::new_v4()),
            }
        }

        fn requests(&self) -> Vec<ApiRequest> {
            self.requests.lock().expect("poison").clone()
        }
    }

    #[cfg(feature = "im")]
    #[async_trait(?Send)]
    impl SessionRpcTransport for RecordingFileRpcTransport {
        async fn call(
            &self,
            method_id: i32,
            _payload: Vec<u8>,
        ) -> mp_sdk_core::errors::Result<i64> {
            Err(CoreRuntimeError::InternalError(format!(
                "unexpected raw file RPC call for method_id={method_id}"
            )))
        }

        async fn call_api_request_with_response(
            &self,
            request: ApiRequest,
        ) -> mp_sdk_core::errors::Result<Vec<u8>> {
            let method_id = request.method_id;
            let params = request.params.clone();
            self.requests.lock().expect("poison").push(request);
            match method_id {
                value if value == ApiMethodId::ApiFileCheckMd5 as i32 => {
                    Err(CoreRuntimeError::api(404, "force upload path".to_string()))
                }
                value if value == ApiMethodId::ApiFileGetFsConfig as i32 => {
                    Ok(FileGetFsConfigResponse {
                        storage_mode: FileStorageModeValue::FileStorageModeLocal as i32,
                        max_file_size: 1024 * 1024,
                        allowed_mime_types: vec![],
                        multipart_threshold: 1024 * 1024,
                        buckets: vec![],
                        file_id_format: FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket
                            as i32,
                    }
                    .encode_to_vec())
                }
                value if value == ApiMethodId::ApiFileUpload as i32 => Ok(FileUploadResponse {
                    file_id: self.file_id.clone(),
                    storage_path: format!("/tmp/{}", self.file_id),
                    file_size: 3,
                    md5: "md5".to_string(),
                    download_url: None,
                    storage_mode: FileStorageModeValue::FileStorageModeLocal as i32,
                    file_id_meta: None,
                    media_metadata: None,
                    media_relation: None,
                    verified_mime_type: None,
                }
                .encode_to_vec()),
                value if value == ApiMethodId::ApiFileDownload as i32 => {
                    let request = FileDownloadRequest::decode(params.as_slice()).unwrap();
                    if request.file_id.starts_with("ffi-missing-") {
                        return Err(CoreRuntimeError::api(404, "fixture file missing".into()));
                    }
                    let data = b"abc";
                    let range_end = request.range_end.map(|end| end.min(2));
                    let range =
                        request.range_start.unwrap_or(0) as usize..=range_end.unwrap_or(2) as usize;
                    let bytes = data.get(range).ok_or_else(|| {
                        CoreRuntimeError::api(416, "unsupported fixture range".into())
                    })?;
                    Ok(FileDownloadResponse {
                        data: bytes.to_vec(),
                        is_partial: request.range_start.is_some(),
                        range_start: request.range_start,
                        range_end,
                        total_size: Some(data.len() as i64),
                        ..Default::default()
                    }
                    .encode_to_vec())
                }
                _ => Err(CoreRuntimeError::api(
                    500,
                    format!("unexpected method_id={method_id}"),
                )),
            }
        }
    }

    #[cfg(feature = "im")]
    fn start_auth_mock_server() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind auth mock");
        let addr = listener.local_addr().expect("auth mock addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                use std::io::{Read, Write};
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let body = r#"{"code":0,"data":{"access_token":"token","expires_in":3600,"token_type":"Bearer","user_id":"1001"}}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    /// Authenticates and creates a client with the recording file RPC transport.
    #[cfg(feature = "im")]
    async fn file_rpc_fixture() -> (FileClient, Arc<RecordingFileRpcTransport>) {
        let endpoint = "http://127.0.0.1:1".to_owned();
        let auth = Arc::new(AuthManager::new(start_auth_mock_server()).unwrap());
        auth.login("tester".into(), "password".into())
            .await
            .unwrap();
        let files = FileClient::new(endpoint, auth).unwrap();
        files.set_app_id(1).unwrap();
        let transport = Arc::new(RecordingFileRpcTransport::new());
        files
            .inner()
            .set_protocol_client(mp_sdk_core::FileProtocolClient::with_transport(
                transport.clone(),
            ))
            .await;
        files
            .inner()
            .set_file_transport_mode(mp_sdk_core::config::FileTransportMode::Rpc)
            .await;
        (files, transport)
    }

    /// Collects progress reported by native compatibility transfers.
    #[derive(Default)]
    struct RecordingTransferProgress {
        samples: StdMutex<Vec<(u64, u64)>>,
        on_update: Option<Box<dyn Fn(u64, u64) + Send + Sync>>,
    }

    impl ProgressListener for RecordingTransferProgress {
        /// Records progress for inspection by the foreign caller.
        fn on_progress(&self, current: u64, total: u64) {
            self.samples.lock().unwrap().push((current, total));
            if let Some(callback) = &self.on_update {
                callback(current, total);
            }
        }

        /// Ignores supplemental speed estimates.
        fn on_progress_with_speed(&self, _current: u64, _total: u64, _speed_bytes_per_sec: f64) {}

        /// Ignores stage notifications.
        fn on_stage_changed(&self, _stage_name: String, _stage_description: String) {}

        /// Ignores listener errors because the transfer result is asserted separately.
        fn on_error(&self, _error_message: String) {}

        /// Ignores completion notifications.
        fn on_completed(&self) {}

        /// Ignores cancellation notifications.
        fn on_cancelled(&self) {}
    }

    /// A foreign task can download to disk, reuse cache and batch requests.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_download_via_file_manager_from_a_foreign_executor() {
        let (client, transport) = file_rpc_fixture().await;
        let files = FileManager::create(Arc::new(client)).await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let direct = directory.path().join("direct.txt");
        let chunked = directory.path().join("chunked.txt");
        let progress = Arc::new(RecordingTransferProgress::default());
        let file_id = format!("ffi-download-{}", uuid::Uuid::new_v4());
        assert_eq!(
            files
                .download_file_to_path(
                    file_id.clone(),
                    direct.to_string_lossy().into_owned(),
                    Some(progress.clone()),
                )
                .await
                .unwrap(),
            b"abc"
        );
        assert_eq!(tokio::fs::read(direct).await.unwrap(), b"abc");
        assert_eq!(progress.samples.lock().unwrap().last(), Some(&(3, 3)));
        files.resume_download(file_id.clone(), None).await.unwrap();
        let batch = vec![format!("{file_id}-first"), format!("{file_id}-second")];
        assert_eq!(
            files
                .download_multiple_files(batch.clone(), None)
                .await
                .unwrap(),
            vec![b"abc".to_vec(), b"abc".to_vec()]
        );
        files
            .download_file_chunked_to_path(
                file_id.clone(),
                chunked.to_string_lossy().into_owned(),
                256 * 1024,
                None,
            )
            .await
            .unwrap();
        assert_eq!(tokio::fs::read(&chunked).await.unwrap(), b"abc");
        assert!(!chunked.with_extension("resume.json").exists());
        let requests = transport
            .requests()
            .into_iter()
            .filter(|request| request.method_id == ApiMethodId::ApiFileDownload as i32)
            .map(|request| FileDownloadRequest::decode(request.params.as_slice()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[0].file_id, file_id);
        assert_eq!(requests[1].file_id, batch[0]);
        assert_eq!(requests[2].file_id, batch[1]);
        assert_eq!(requests[3].file_id, file_id);
        assert_eq!(requests[3].range_start, Some(0));
        let missing_id = format!("ffi-missing-{file_id}");
        assert!(matches!(
            files.download_file(missing_id, None).await,
            Err(crate::error::SdkError::FileOperationError { .. })
        ));
        assert!(crate::error::last_error_detail()
            .unwrap()
            .contains("fixture file missing"));
        crate::error::clear_last_error_detail();
        let state = files.network_state.lock().await;
        assert_eq!(state.bytes_received, 6);
        assert_eq!((state.requests_sent, state.requests_received), (3, 2));
        assert_eq!(state.failed_requests, 1);
        drop(state);
        assert_eq!(files.recent_operations.read().await.len(), 2);
    }

    /// A foreign task can upload files and retain compatibility metadata.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_upload_via_file_manager_from_a_foreign_executor() {
        let (client, transport) = file_rpc_fixture().await;
        let files = FileManager::create(Arc::new(client)).await.unwrap();
        let progress = Arc::new(RecordingTransferProgress::default());
        let metadata = HashMap::from([("source".to_owned(), "compatibility".to_owned())]);

        let direct = files
            .upload_large_file(b"abc".to_vec(), "direct.txt".into(), Some(progress.clone()))
            .await
            .unwrap();
        assert_eq!(progress.samples.lock().unwrap().last(), Some(&(3, 3)));
        let options = files
            .upload_large_file_with_options(
                b"abc".to_vec(),
                "options.txt".into(),
                Some(metadata.clone()),
                true,
                true,
                None,
            )
            .await
            .unwrap();
        assert_eq!(direct, transport.file_id);
        assert_eq!(direct, options);
        let batch = files
            .upload_multiple_files(
                vec![b"abc".to_vec(), b"xyz".to_vec()],
                vec!["first.txt".into(), "second.txt".into()],
                None,
            )
            .await
            .unwrap();
        assert_eq!(batch, vec![direct.clone(); 2]);
        assert!(matches!(
            files
                .upload_multiple_files(vec![b"abc".to_vec()], Vec::new(), None)
                .await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
        assert!(matches!(
            files.resume_upload("missing-upload".into(), None).await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
        assert!(crate::error::last_error_detail()
            .unwrap()
            .contains("missing-upload"));
        crate::error::clear_last_error_detail();

        let requests = transport
            .requests()
            .into_iter()
            .filter(|request| request.method_id == ApiMethodId::ApiFileUpload as i32)
            .map(|request| FileUploadRequest::decode(request.params.as_slice()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            requests
                .iter()
                .map(|request| request.filename.as_str())
                .collect::<Vec<_>>(),
            vec!["direct.txt", "options.txt", "first.txt", "second.txt"]
        );
        let cached = files.cached_files.read().await;
        assert_eq!(cached[&direct].filename, "options.txt");
        assert_eq!(cached[&direct].metadata.as_ref(), Some(&metadata));
        assert!(!cached[&direct].is_encrypted);
        drop(cached);
        let state = files.network_state.lock().await;
        assert_eq!(state.bytes_sent, 6);
        assert_eq!((state.requests_sent, state.requests_received), (2, 2));
        drop(state);
        assert_eq!(files.recent_operations.read().await.len(), 2);
    }

    /// A foreign task can inspect and clean an isolated on-disk cache.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_manage_file_cache_from_a_foreign_executor() {
        let (client, _) = file_rpc_fixture().await;
        let directory = tempfile::tempdir().unwrap();
        let core = CoreFileManager::new_with_storage_path(
            client.inner().as_ref().clone(),
            Some(directory.path().to_string_lossy().into_owned()),
        )
        .await
        .unwrap();
        let files = FileManager::from_core(core, client.runtime.clone());
        let file_id = "ffi-async-cache-original".to_owned();
        files.download_file(file_id.clone(), None).await.unwrap();

        let handle = files
            .probe_cached_file_json(file_id.clone(), None)
            .await
            .unwrap();
        let handle: serde_json::Value = serde_json::from_str(&handle).unwrap();
        let local_path = handle["local_path"].as_str().unwrap();
        assert_eq!(tokio::fs::read(local_path).await.unwrap(), b"abc");
        let hits = files
            .search_cached_files_json(Some(file_id.clone()), None, None, None, None, 1)
            .await
            .unwrap();
        let hits: serde_json::Value = serde_json::from_str(&hits).unwrap();
        assert_eq!(hits[0]["file_id"], file_id);
        assert_eq!(files.get_cached_files().await[0].id, file_id);
        assert_eq!(files.get_storage_stats().await.file_count, 1);
        assert_eq!(files.get_network_stats().await.bytes_received, 3);
        assert!(files.is_file_synced(file_id.clone()).await);
        assert!(files.get_cache_size().await >= 3);
        let report = files.get_cache_stats_report_json().await.unwrap();
        let report: serde_json::Value = serde_json::from_str(&report).unwrap();
        assert_eq!(report["total_files"], 1);
        assert_eq!(report["total_size_bytes"], 3);
        let original = files
            .get_or_download_cached_variant_json(
                file_id.clone(),
                r#"{"kind":"original"}"#.into(),
                None,
                None,
            )
            .await
            .unwrap();
        let original: serde_json::Value = serde_json::from_str(&original).unwrap();
        assert_eq!(original["local_path"], local_path);
        files
            .delete_multiple_files(vec![file_id.clone()])
            .await
            .unwrap();
        assert!(files.get_cached_files().await.is_empty());
        assert!(!files.is_file_synced(file_id.clone()).await);
        assert!(Path::new(local_path).is_file());

        files.set_cache_cleanup_policy(2, 0, 2, 0).await.unwrap();
        assert_eq!(files.apply_cache_cleanup_policy().await.unwrap(), 1);
        assert!(!Path::new(local_path).exists());
        let downloaded = files
            .get_or_download_cached_file_json(file_id.clone(), None, None)
            .await
            .unwrap();
        let downloaded: serde_json::Value = serde_json::from_str(&downloaded).unwrap();
        let downloaded_path = downloaded["local_path"].as_str().unwrap();
        assert_eq!(tokio::fs::read(downloaded_path).await.unwrap(), b"abc");

        files.clear_cache().await;
        assert!(!Path::new(downloaded_path).exists());
        assert_eq!(files.get_cache_size().await, 0);
        assert_eq!(
            files.probe_cached_file_json(file_id, None).await.unwrap(),
            "null"
        );
    }

    /// Imports, probes and checks decode errors from a foreign async task.
    #[tokio::test]
    async fn should_import_and_probe_media_from_a_foreign_executor() {
        let files = test_file_manager().await;
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("fixture.webm");
        tokio::fs::write(&source, b"placeholder").await.unwrap();
        let file_id = format!("ffi-media-{}", uuid::Uuid::new_v4());
        assert_eq!(
            files
                .import_local_media_file(
                    source.to_string_lossy().into_owned(),
                    Some(file_id.clone()),
                )
                .await
                .unwrap(),
            file_id
        );
        let handle = files
            .probe_cached_file_json(file_id.clone(), None)
            .await
            .unwrap();
        let handle: serde_json::Value = serde_json::from_str(&handle).unwrap();
        let local_path = handle["local_path"].as_str().unwrap();
        assert_eq!(tokio::fs::read(local_path).await.unwrap(), b"placeholder");
        let task = files
            .probe_cached_media_json(file_id.clone())
            .await
            .unwrap();
        let task: serde_json::Value = serde_json::from_str(&task).unwrap();
        assert_eq!(task["input_file_id"], file_id);
        assert_eq!(task["status"], "failed");

        let missing = format!("{file_id}-missing");
        assert!(matches!(
            files
                .decode_cached_webm_first_frame_png(missing.clone())
                .await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
        assert!(matches!(
            files
                .decode_cached_webm_frame_sequence_json(missing.clone(), 2, 33)
                .await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
        assert!(matches!(
            files
                .decode_cached_webm_rgba_frame_sequence_json(missing, 2, 33)
                .await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
        files.remove_cached_file_family(file_id).await.unwrap();
    }

    /// The async binding can decode an actual VP9 asset with linked FFmpeg.
    #[cfg(feature = "ffmpeg-linked")]
    #[tokio::test]
    async fn should_decode_linked_webm_from_a_foreign_executor() {
        let files = test_file_manager().await;
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("preview-vp9.webm");
        tokio::fs::write(
            &source,
            include_bytes!("../../core/tests/fixtures/media/preview-vp9.webm"),
        )
        .await
        .unwrap();
        let id = files
            .import_local_media_file(source.to_string_lossy().into_owned(), None)
            .await
            .unwrap();
        let probe = files.probe_cached_media_json(id.clone()).await.unwrap();
        let probe: serde_json::Value = serde_json::from_str(&probe).unwrap();
        assert_eq!(probe["status"], "completed");
        let first = files
            .decode_cached_webm_first_frame_png(id.clone())
            .await
            .unwrap();
        assert!(tokio::fs::read(first)
            .await
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n"));
        let png = files
            .decode_cached_webm_frame_sequence_json(id.clone(), 2, 33)
            .await
            .unwrap();
        let rgba = files
            .decode_cached_webm_rgba_frame_sequence_json(id.clone(), 2, 33)
            .await
            .unwrap();
        let png: serde_json::Value = serde_json::from_str(&png).unwrap();
        assert_eq!(png["source_file_id"], id);
        let path = png["frames"][0].as_str().unwrap();
        assert!(tokio::fs::read(path)
            .await
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n"));
        let rgba: serde_json::Value = serde_json::from_str(&rgba).unwrap();
        assert_eq!(rgba["source_file_id"], id);
        assert_eq!(rgba["format"], "rgba8_unpremultiplied");
        let frame = &rgba["frames"][0];
        let path = frame["path"].as_str().unwrap();
        let pixels = frame["width"].as_u64().unwrap() * frame["height"].as_u64().unwrap();
        assert_eq!(
            tokio::fs::read(path).await.unwrap().len() as u64,
            pixels * 4
        );
        files.remove_cached_file_family(id).await.unwrap();
    }

    /// A foreign async caller can upload and download through the file RPC executor.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_transfer_files_via_rpc_from_a_foreign_executor() {
        let (files, transport) = file_rpc_fixture().await;

        assert_eq!(
            files
                .upload_with_progress(b"abc".to_vec(), "ffi-async.txt".into(), None)
                .await
                .unwrap(),
            transport.file_id
        );
        assert_eq!(
            files
                .get_file_info(transport.file_id.clone())
                .await
                .unwrap()
                .size,
            3
        );
        assert!(transport
            .requests()
            .iter()
            .any(|request| request.method_id == ApiMethodId::ApiFileUpload as i32));
        assert_eq!(
            files
                .download_with_progress(transport.file_id.clone(), None)
                .await
                .unwrap(),
            b"abc"
        );
        assert_eq!(
            files
                .download_range(transport.file_id.clone(), 1, 2, None)
                .await
                .unwrap(),
            b"bc"
        );
        assert!(matches!(
            files
                .download_range(transport.file_id.clone(), 2, 1, None)
                .await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
    }

    /// An async host can upload a filesystem path and reuse its cached handle.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_upload_paths_and_cached_files_from_a_foreign_executor() {
        let (client, transport) = file_rpc_fixture().await;
        let files = FileManager::create(Arc::new(client)).await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("payload.txt");
        tokio::fs::write(&source, b"abc").await.unwrap();
        let uploaded = files
            .prepare_and_upload_file_from_path_json(
                source.to_string_lossy().into_owned(),
                Some("text/plain".into()),
                None,
                None,
            )
            .await
            .unwrap();
        let uploaded: serde_json::Value = serde_json::from_str(&uploaded).unwrap();
        let local_id = uploaded["local_file_id"].as_str().unwrap().to_owned();
        assert_eq!(uploaded["server_file_id"], transport.file_id);
        assert_eq!(uploaded["size"], 3);
        let cached = files
            .upload_cached_file_json(local_id, None, None)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&cached).unwrap()["server_file_id"],
            transport.file_id
        );
        assert!(transport
            .requests()
            .iter()
            .any(|request| request.method_id == ApiMethodId::ApiFileUpload as i32));
    }

    /// A foreign async host can upload bytes and open the cached server file.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_upload_bytes_and_resolve_usable_file_from_a_foreign_executor() {
        let (client, _) = file_rpc_fixture().await;
        let files = FileManager::create(Arc::new(client)).await.unwrap();
        let result = files
            .prepare_and_upload_file_from_bytes_json(
                b"abc".to_vec(),
                "usable.txt".into(),
                Some("text/plain".into()),
                None,
                None,
            )
            .await
            .unwrap();
        let uploaded: serde_json::Value = serde_json::from_str(&result).unwrap();
        let file_id = uploaded["server_file_id"].as_str().unwrap();
        let usable = files
            .get_or_prepare_file_json(file_id.into(), None, None)
            .await
            .unwrap();
        let usable: serde_json::Value = serde_json::from_str(&usable).unwrap();
        assert_eq!(
            tokio::fs::read(usable["local_path"].as_str().unwrap())
                .await
                .unwrap(),
            b"abc"
        );
        files
            .release_usable_file(usable["handle_id"].as_str().unwrap().into())
            .await
            .unwrap();
    }

    /// Media resources and video validation are safe on a foreign async host.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_resolve_media_and_validate_video_from_a_foreign_executor() {
        let (client, _) = file_rpc_fixture().await;
        let files = FileManager::create(Arc::new(client)).await.unwrap();
        let uploaded = files
            .prepare_and_upload_file_from_bytes_json(
                b"abc".to_vec(),
                "media.txt".into(),
                Some("text/plain".into()),
                None,
                None,
            )
            .await
            .unwrap();
        let uploaded: serde_json::Value = serde_json::from_str(&uploaded).unwrap();
        let file_id = uploaded["server_file_id"].as_str().unwrap().to_owned();
        let media = files
            .get_or_prepare_media_json(file_id.clone(), None, None)
            .await
            .unwrap();
        let media: serde_json::Value = serde_json::from_str(&media).unwrap();
        assert_eq!(media["primary_file_id"], file_id);
        let primary = &media["primary"];
        assert_eq!(
            tokio::fs::read(primary["local_path"].as_str().unwrap())
                .await
                .unwrap(),
            b"abc"
        );
        files
            .release_usable_file(primary["handle_id"].as_str().unwrap().into())
            .await
            .unwrap();
        assert!(matches!(
            files
                .prepare_and_upload_video_with_cover_json(String::new(), "cover".into(), None, None)
                .await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
        assert!(matches!(
            files
                .prepare_and_upload_video_extracting_cover_json(String::new(), None, None)
                .await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
    }

    /// Completing locally staged chunks sends them in order and verifies the result asynchronously.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn should_complete_chunks_and_check_integrity_from_a_foreign_executor() {
        let (files, transport) = file_rpc_fixture().await;
        let upload = files
            .start_chunked_upload("parts.bin".into(), 3, None)
            .await
            .unwrap();
        files
            .upload_chunk(upload.clone(), 1, b"bc".to_vec(), None)
            .await
            .unwrap();
        files
            .upload_chunk(upload.clone(), 0, b"a".to_vec(), None)
            .await
            .unwrap();
        let file_id = files.complete_chunked_upload(upload).await.unwrap();
        let request = transport
            .requests()
            .into_iter()
            .find(|request| request.method_id == ApiMethodId::ApiFileUpload as i32)
            .unwrap();
        let request =
            im_protocol::protocol::FileUploadRequest::decode(request.params.as_slice()).unwrap();
        assert_eq!(request.data, b"abc");
        assert!(files.get_active_operations().await.is_empty());
        let checksum = files
            .calculate_file_checksum(b"abc".to_vec())
            .await
            .unwrap();
        files
            .verify_file_integrity(file_id.clone(), checksum)
            .await
            .unwrap();
        assert!(matches!(
            files.verify_file_integrity(file_id, "invalid".into()).await,
            Err(crate::error::SdkError::FileOperationError { .. })
        ));
    }

    /// Checks that the async file binding uses Wire2 file RPC without updates.
    #[cfg(feature = "im")]
    #[tokio::test]
    async fn ffi_file_upload_routes_through_core_file_rpc_without_updates_request() {
        let (file_client, transport) = file_rpc_fixture().await;
        let file_id = file_client
            .upload_with_progress(b"abc".to_vec(), "ffi.txt".to_owned(), None)
            .await
            .expect("ffi upload through core file RPC");

        assert_eq!(file_id, transport.file_id);
        let requests = transport.requests();
        assert!(
            requests
                .iter()
                .any(|request| request.method_id == ApiMethodId::ApiFileUpload as i32),
            "expected FFI upload to reach core FileProtocolClient upload path: {requests:?}"
        );
        for request in requests {
            assert_eq!(
                request.invoke_mode,
                ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
            );
            assert_eq!(request.invoke_layer, 0);
        }
    }

    #[tokio::test]
    async fn exposes_media_composition_capabilities_through_ffi_wrapper() {
        let manager = test_file_manager().await;
        let capabilities: serde_json::Value =
            serde_json::from_str(&manager.media_composition_capabilities_json())
                .expect("capabilities json");
        assert_eq!(capabilities["schema_version"], 1);
        assert_eq!(capabilities["output"]["default_container"], "mp4");
    }

    /// Runs composition through the public binding from a foreign executor.
    #[tokio::test]
    async fn media_composition_alias_routes_to_core_media_task_api() {
        let manager = test_file_manager().await;
        let request = serde_json::json!({
            "op": "compose",
            "output": {
                "container": "mov",
                "video_codec": "h264",
                "audio_codec": "aac",
                "orientation_policy": "bake"
            },
            "timeline": {
                "duration_ms": 1000,
                "canvas": {"width": 640, "height": 360},
                "tracks": [
                    {
                        "id": "main-video",
                        "kind": "video",
                        "source": {"kind": "cached_file", "file_id": "video-id"},
                        "transform": {
                            "coordinate_space": "normalized",
                            "opacity": 1.0
                        }
                    }
                ]
            }
        });
        let task = manager
            .enqueue_media_composition_json(request.to_string())
            .await
            .expect("enqueue composition alias");
        assert_eq!(task.op, "compose");
        assert_eq!(task.status, MediaTaskStatus::Failed);
        assert!(
            task.error
                .as_deref()
                .unwrap_or_default()
                .contains("UnsupportedCodec"),
            "alias should route through composition validation: {:?}",
            task.error
        );
        let result = manager
            .get_media_task_json(task.task_id.clone())
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(result["task_id"], task.task_id);
        let failed = manager
            .list_media_tasks_json(Some("failed".into()))
            .await
            .unwrap();
        let failed: serde_json::Value = serde_json::from_str(&failed).unwrap();
        assert_eq!(failed[0]["task_id"], task.task_id);
        manager
            .cancel_media_task(task.task_id.clone())
            .await
            .unwrap();
        let result = manager.get_media_task_json(task.task_id).await.unwrap();
        let result: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(result["status"], "failed");
        assert!(matches!(
            manager.cancel_media_task("missing-media-task".into()).await,
            Err(crate::error::SdkError::NotFound { .. })
        ));
    }

    /// Reports progress and completes a native composition through the binding.
    #[tokio::test]
    async fn platform_media_composition_processor_registration_routes_force_native_requests() {
        let manager = test_file_manager().await;
        manager
            .set_platform_media_composition_processor(Some(Arc::new(MockFfiCompositionProcessor)))
            .await;
        let source_handle_json = manager
            .prepare_local_file_from_bytes_json(
                b"mock-video".to_vec(),
                "source.mp4".to_string(),
                Some("video/mp4".to_string()),
            )
            .await
            .expect("prepare source video");
        let source_handle: serde_json::Value =
            serde_json::from_str(&source_handle_json).expect("source handle parses");
        let source_file_id = source_handle["file_id"]
            .as_str()
            .expect("source file_id")
            .to_string();
        let request = serde_json::json!({
            "op": "compose",
            "engine_policy": "ForcePlatformNative",
            "output": {
                "container": "mp4",
                "video_codec": "h264",
                "audio_codec": "aac",
                "orientation_policy": "bake"
            },
            "timeline": {
                "duration_ms": 1000,
                "canvas": {"width": 640, "height": 360},
                "tracks": [
                    {
                        "id": "main-video",
                        "kind": "video",
                        "source": {"kind": "cached_file", "file_id": source_file_id},
                        "transform": {
                            "coordinate_space": "normalized",
                            "opacity": 1.0
                        }
                    }
                ]
            }
        });
        let progress = Arc::new(RecordingTransferProgress::default());
        let task = manager
            .enqueue_media_composition_json_with_progress(
                request.to_string(),
                Some(progress.clone()),
            )
            .await
            .expect("enqueue platform composition");
        assert_eq!(task.status, MediaTaskStatus::Completed);
        let result: serde_json::Value =
            serde_json::from_str(task.result_json.as_deref().expect("result json"))
                .expect("result parses");
        assert_eq!(result["engine"]["name"], "ffi-mock-platform-composition");
        assert_eq!(progress.samples.lock().unwrap().last(), Some(&(100, 100)));
        manager.set_platform_media_composition_processor(None).await;
        let without_processor = manager
            .enqueue_media_composition_json(request.to_string())
            .await
            .unwrap();
        assert_eq!(without_processor.status, MediaTaskStatus::Failed);
        assert!(without_processor
            .error
            .unwrap()
            .contains("platform_media_composition_processor_not_registered"));
    }

    /// A task records a terminal state even if the host stops waiting for its result.
    #[tokio::test]
    async fn should_finish_media_task_when_foreign_future_is_dropped() {
        use std::sync::mpsc;
        use std::time::Duration;
        use tokio::sync::Notify;

        let manager = test_file_manager().await;
        let started = Arc::new(Notify::new());
        let finished = Arc::new(Notify::new());
        let (release, proceed) = mpsc::channel();
        let proceed = StdMutex::new(proceed);
        let worker_started = started.clone();
        let worker_finished = finished.clone();
        let progress = Arc::new(RecordingTransferProgress {
            on_update: Some(Box::new(move |current, _| match current {
                0 => {
                    worker_started.notify_one();
                    proceed
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap();
                }
                100 => worker_finished.notify_one(),
                _ => (),
            })),
            ..Default::default()
        });
        let mut operation = Box::pin(manager.enqueue_media_task_json_with_progress(
            r#"{"op":"fixture-unsupported"}"#.into(),
            Some(progress),
        ));
        tokio::select! {
            result = &mut operation => panic!("media task exited before it was released: {result:?}"),
            ready = tokio::time::timeout(Duration::from_secs(3), started.notified()) => {
                ready.expect("media task accepted")
            }
        }
        drop(operation);
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), finished.notified())
            .await
            .expect("accepted operation reached a terminal state");
        let failed = manager
            .list_media_tasks_json(Some("failed".into()))
            .await
            .unwrap();
        let failed: serde_json::Value = serde_json::from_str(&failed).unwrap();
        assert_eq!(failed[0]["op"], "fixture-unsupported");
    }
}
