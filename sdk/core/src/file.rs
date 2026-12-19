//! File management module
//!
//! This module provides file upload, download, and management functionality
//! with support for chunked transfers, progress tracking, and caching.

use crate::config::FileTransportMode;
use crate::file_models::{
    generate_file_id_v5 as sdk_generate_file_id_v5, ContentType, EncryptType,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::file_resource_task::FileResourceTaskKind;
use crate::file_resource_task::{
    require_task as require_file_resource_task, FileResourceTask, FileResourceTaskStatus,
    FileResourceTaskStore, MemoryFileResourceTaskStore, SdkStorageFileResourceTaskStore,
};
use crate::file_transfer::{
    FileMultipartTransferStateStore, FileTransferExecutor, FileTransferKind, FileTransferQueue,
    FileTransferRequest, FileTransferStatus, FileTransferTask,
    MemoryFileMultipartTransferStateStore, MultipartTransferSession,
    SdkStorageFileMultipartTransferStateStore, SdkStorageFileTransferTaskStore,
    TransferExecutionContext,
};
use crate::media::{MediaTask, MediaTaskRequest, MediaTaskStatus};
use crate::{auth::AuthManager, SdkError, SdkResult};
#[cfg(not(target_arch = "wasm32"))]
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use async_trait::async_trait;
#[cfg(not(target_arch = "wasm32"))]
use base64::Engine;
use bytes::Bytes;
#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
use im_protocol::client::storage::{
    ClientStorage as ImClientStorage, IndexedDbClientStorage, SessionKey as ImSessionKey,
};
// IM file RPC (`API_FILE_*` over the im-protocol connection) only exists with `im`; without it
// every file operation takes the HTTP path (f6 task 2.2).
#[cfg(feature = "im")]
use im_protocol::protocol::{
    FileCheckMd5Request, FileConfirmMultipartRequest, FileConfirmUploadRequest,
    FileDownloadRequest, FileDownloadResponse, FileMultipartAbortRequest,
    FileMultipartCompleteRequest, FileMultipartInitRequest, FileMultipartUploadPartRequest,
    FilePartInfo, FilePresignedDownloadRequest, FilePresignedMultipartInitRequest,
    FilePresignedMultipartRefreshRequest, FilePresignedUploadRequest, FileStorageModeValue,
    FileUploadRequest,
};
mod media_wire;
use media_wire::{FileMediaMetadata, FileMediaRelation, FileMediaRoleValue, FileVariantTypeValue};
#[cfg(not(target_arch = "wasm32"))]
use rand::{rngs::OsRng, RngCore};
#[cfg(not(target_arch = "wasm32"))]
use redb::ReadableTable;
use std::collections::{BTreeSet, HashMap};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc, Mutex as StdMutex,
};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

#[cfg(not(target_arch = "wasm32"))]
const MEDIA_FILE_CACHE_TABLE: &str = "media_file_cache";
#[cfg(not(target_arch = "wasm32"))]
const MEDIA_FILE_CACHE_REDB_TABLE: redb::TableDefinition<&str, &[u8]> =
    redb::TableDefinition::new("media_file_cache");
#[cfg(not(target_arch = "wasm32"))]
const MEDIA_FILE_CACHE_META_TABLE: redb::TableDefinition<&str, u64> =
    redb::TableDefinition::new("media_file_cache_meta");
#[cfg(not(target_arch = "wasm32"))]
const MEDIA_FILE_CACHE_SCHEMA_VERSION_KEY: &str = "schema_version";
#[cfg(not(target_arch = "wasm32"))]
const MEDIA_FILE_CACHE_SCHEMA_VERSION: i64 = 4;
#[cfg(target_arch = "wasm32")]
const WASM_MEDIA_CACHE_REGISTRY_KEY: &str = "__uak_file_cache_registry";
#[cfg(target_arch = "wasm32")]
const WASM_MEDIA_CACHE_META_PREFIX: &str = "__uak_file_cache_meta";
#[cfg(target_arch = "wasm32")]
const WASM_MEDIA_CACHE_PAYLOAD_PREFIX: &str = "__uak_file_cache_payload";
const APP_ID_HTTP_HEADER: &str = "X-App-Id";
const DEFAULT_HTTP_FILE_BUCKET: &str = "public";
const FILE_CACHE_ORIGINAL_VARIANT_KEY: &str = "original";
const FILE_CACHE_STATE_COMPLETED: &str = "completed";
const FILE_CACHE_STATE_NOT_FOUND: &str = "not_found";
const FILE_CACHE_CONTENT_STATE_PLAINTEXT: &str = "plaintext";
#[cfg(not(target_arch = "wasm32"))]
const FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST: &str = "encrypted_at_rest";
#[cfg(not(target_arch = "wasm32"))]
const FILE_ENCRYPT_TYPE_AES_256_GCM: i32 = 1;
#[cfg(not(target_arch = "wasm32"))]
const FILE_ENCRYPTION_ALGORITHM_AES_256_GCM: &str = "aes-256-gcm";

#[cfg(feature = "im")]
fn backend_compatible_content_type_for_filename(filename: &str) -> i32 {
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    (match ext.as_str() {
        "gif" => ContentType::Gif,
        "jpg" | "jpeg" | "png" | "webp" | "svg" | "ico" | "bmp" => ContentType::Image,
        "mp4" | "webm" | "avi" | "mov" | "mkv" => ContentType::Video,
        "mp3" | "wav" | "ogg" | "flac" | "aac" => ContentType::Audio,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" => ContentType::Document,
        "zip" | "rar" | "7z" | "tar" | "gz" => ContentType::Archive,
        "txt" | "html" | "htm" | "css" | "js" | "json" | "xml" | "md" => ContentType::Text,
        _ => ContentType::Unknown,
    }) as i32
}
#[cfg(not(target_arch = "wasm32"))]
const FILE_ENCRYPTION_ENVELOPE_V1: &[u8] = b"uakfile-aesgcm-v1";
#[cfg(not(target_arch = "wasm32"))]
const FILE_ENCRYPTION_NONCE_LEN: usize = 12;
#[cfg(not(target_arch = "wasm32"))]
const FILE_ENCRYPTION_KEY_LEN: usize = 32;
const DEFAULT_NEGATIVE_CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const FILE_SEND_RECORD_INDEX_KEY: &str = "__uak_file_send_record_index_v1";
const FILE_SEND_RECORD_KEY_PREFIX: &str = "__uak_file_send_record_v1:";

/// Progress callback trait for file operations
pub trait ProgressCallback: Send + Sync {
    fn on_progress(&self, current: u64, total: u64);
}

/// Progress handler trait for compatibility across bindings.
///
/// This mirrors the callback signature used by file transfer operations and is
/// re-exported at crate root for WASM/FFI adapter implementations.
pub trait ProgressHandler: Send + Sync {
    fn on_progress(&self, current: u64, total: u64);
}

/// App-queryable record linking a cached/uploaded file to a sent chat message.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileSendRecord {
    pub record_id: String,
    pub file_id: String,
    pub recipient: String,
    pub caption: Option<String>,
    pub message_id: Option<String>,
    pub transfer_task_id: Option<String>,
    pub status: String,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl FileSendRecord {
    fn new(
        file_id: &str,
        recipient: &str,
        caption: Option<&str>,
        message_id: Option<&str>,
        transfer_task_id: Option<&str>,
        now: i64,
    ) -> Self {
        Self {
            record_id: format!("file-send:{}", uuid::Uuid::new_v4()),
            file_id: file_id.to_string(),
            recipient: recipient.to_string(),
            caption: caption.map(ToOwned::to_owned),
            message_id: message_id.map(ToOwned::to_owned),
            transfer_task_id: transfer_task_id.map(ToOwned::to_owned),
            status: if message_id.is_some() {
                "sent"
            } else {
                "pending"
            }
            .to_string(),
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct FileSendRecordIndex {
    record_ids: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
trait FileSendRecordStore: Send + Sync + 'static {
    async fn save_record(&self, record: FileSendRecord) -> SdkResult<()>;
    async fn load_records(&self) -> SdkResult<Vec<FileSendRecord>>;
    async fn delete_record(&self, record_id: &str) -> SdkResult<()>;
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
trait FileSendRecordStore: 'static {
    async fn save_record(&self, record: FileSendRecord) -> SdkResult<()>;
    async fn load_records(&self) -> SdkResult<Vec<FileSendRecord>>;
    async fn delete_record(&self, record_id: &str) -> SdkResult<()>;
}

#[derive(Debug, Default)]
struct MemoryFileSendRecordStore {
    records: Mutex<HashMap<String, FileSendRecord>>,
}

impl MemoryFileSendRecordStore {
    fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileSendRecordStore for MemoryFileSendRecordStore {
    async fn save_record(&self, record: FileSendRecord) -> SdkResult<()> {
        self.records
            .lock()
            .await
            .insert(record.record_id.clone(), record);
        Ok(())
    }

    async fn load_records(&self) -> SdkResult<Vec<FileSendRecord>> {
        Ok(self.records.lock().await.values().cloned().collect())
    }

    async fn delete_record(&self, record_id: &str) -> SdkResult<()> {
        self.records.lock().await.remove(record_id);
        Ok(())
    }
}

struct SdkStorageFileSendRecordStore {
    storage: Arc<dyn crate::storage::SdkStorage>,
    index_updates: Mutex<()>,
}

impl SdkStorageFileSendRecordStore {
    fn new(storage: Arc<dyn crate::storage::SdkStorage>) -> Self {
        Self {
            storage,
            index_updates: Mutex::new(()),
        }
    }

    fn record_key(record_id: &str) -> String {
        format!("{FILE_SEND_RECORD_KEY_PREFIX}{record_id}")
    }

    async fn load_index(&self) -> SdkResult<BTreeSet<String>> {
        let Some(bytes) = self
            .storage
            .load_session_data(FILE_SEND_RECORD_INDEX_KEY)
            .await?
        else {
            return Ok(BTreeSet::new());
        };
        let index: FileSendRecordIndex = serde_json::from_slice(&bytes)?;
        Ok(index.record_ids.into_iter().collect())
    }

    async fn save_index(&self, record_ids: BTreeSet<String>) -> SdkResult<()> {
        let index = FileSendRecordIndex {
            record_ids: record_ids.into_iter().collect(),
        };
        let bytes = serde_json::to_vec(&index)?;
        self.storage
            .store_session_data(FILE_SEND_RECORD_INDEX_KEY, &bytes)
            .await?;
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileSendRecordStore for SdkStorageFileSendRecordStore {
    async fn save_record(&self, record: FileSendRecord) -> SdkResult<()> {
        let bytes = serde_json::to_vec(&record)?;
        let _index = self.index_updates.lock().await;
        let mut index = self.load_index().await?;
        if index.insert(record.record_id.clone()) {
            self.save_index(index).await?;
        }
        self.storage
            .store_session_data(&Self::record_key(&record.record_id), &bytes)
            .await?;
        Ok(())
    }

    async fn load_records(&self) -> SdkResult<Vec<FileSendRecord>> {
        let _index = self.index_updates.lock().await;
        let mut records = Vec::new();
        let mut valid_record_ids = BTreeSet::new();
        for record_id in self.load_index().await? {
            if let Some(bytes) = self
                .storage
                .load_session_data(&Self::record_key(&record_id))
                .await?
            {
                let record: FileSendRecord = serde_json::from_slice(&bytes)?;
                valid_record_ids.insert(record.record_id.clone());
                records.push(record);
            }
        }
        self.save_index(valid_record_ids).await?;
        Ok(records)
    }

    async fn delete_record(&self, record_id: &str) -> SdkResult<()> {
        let _index = self.index_updates.lock().await;
        self.storage
            .delete_session_data(&Self::record_key(record_id))
            .await?;
        let mut index = self.load_index().await?;
        index.remove(record_id);
        self.save_index(index).await
    }
}

struct NoopProgressCallback;

impl ProgressCallback for NoopProgressCallback {
    fn on_progress(&self, _current: u64, _total: u64) {}
}

fn notify_optional_progress(
    progress_listener: Option<&dyn ProgressCallback>,
    current: u64,
    total: u64,
) {
    if let Some(listener) = progress_listener {
        listener.on_progress(current, total);
    }
}

/// File client for basic upload/download operations
#[derive(Clone)]
pub struct FileClient {
    legacy_transport: Option<LegacyFileTransport>,
    client: reqwest::Client,
    app_id: Arc<AtomicI64>,
    active_operations: Arc<StdMutex<HashMap<String, CancellationToken>>>,
    #[cfg(not(target_arch = "wasm32"))]
    download_paths: Arc<manager_path_download::DownloadPathLocks>,
    #[cfg(feature = "im")]
    protocol_client: Arc<RwLock<Option<crate::file_protocol_client::FileProtocolClient>>>,
    file_transport_mode: Arc<RwLock<FileTransportMode>>,
    file_metadata_hints: Arc<RwLock<HashMap<String, FileMetadataHint>>>,
}

/// Endpoint and credentials used together by the compatibility file transport.
#[derive(Clone)]
struct LegacyFileTransport {
    api_endpoint: String,
    auth_manager: AuthManager,
}

/// Media description of an upload. Only the IM file RPC sends it; the HTTP upload path (the
/// only path without `im`) does not carry media metadata yet.
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(feature = "im"), allow(dead_code))]
struct FileProtocolUploadMetadata {
    media_metadata: Option<FileMediaMetadata>,
    media_relation: Option<FileMediaRelation>,
    media_role: u8,
    relation_flags: u32,
    variant_type: u8,
    variant_param_hash: u64,
    source_uuid: Option<[u8; 16]>,
}

#[cfg(feature = "im")]
impl FileProtocolUploadMetadata {
    fn media_role_or_original(&self) -> u8 {
        if self.media_role == 0 {
            FileMediaRoleValue::FileMediaRoleOriginal as u8
        } else {
            self.media_role
        }
    }

    fn variant_type_or_original(&self) -> u8 {
        if self.variant_type == 0 {
            FileVariantTypeValue::FileVariantTypeOriginal as u8
        } else {
            self.variant_type
        }
    }
}

struct ActiveFileOperation {
    operation_id: String,
    operations: Arc<StdMutex<HashMap<String, CancellationToken>>>,
}

impl ActiveFileOperation {
    async fn register(
        operations: Arc<StdMutex<HashMap<String, CancellationToken>>>,
    ) -> (Self, CancellationToken) {
        let operation_id = uuid::Uuid::new_v4().to_string();
        let cancellation_token = CancellationToken::new();
        operations
            .lock()
            .expect("active operations mutex poisoned")
            .insert(operation_id.clone(), cancellation_token.clone());
        (
            Self {
                operation_id,
                operations,
            },
            cancellation_token,
        )
    }
}

impl Drop for ActiveFileOperation {
    fn drop(&mut self) {
        self.operations
            .lock()
            .expect("active operations mutex poisoned")
            .remove(&self.operation_id);
    }
}

/// Range metadata supplied alongside raw download bytes.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum FileDownloadExtent {
    Unspecified,
    Whole,
    Partial { start: u64, end: u64, total: u64 },
    Eof(u64),
}

struct FileDownloadPayload {
    data: Bytes,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    extent: FileDownloadExtent,
}

impl FileDownloadExtent {
    /// Reads Content-Range without changing the byte-only download contract.
    fn from_http(response: &reqwest::Response, resume: bool) -> SdkResult<Self> {
        if !resume {
            return Ok(Self::Unspecified);
        }
        let status = response.status();
        if status == reqwest::StatusCode::PARTIAL_CONTENT
            || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
        {
            if let Some(value) = response.headers().get(reqwest::header::CONTENT_RANGE) {
                let raw = value
                    .to_str()
                    .map_err(|_| SdkError::file_operation("invalid Content-Range header"))?;
                return Self::parse_http_range(
                    raw,
                    status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE,
                );
            }
            return Ok(Self::Unspecified);
        }
        Ok(Self::Whole)
    }

    /// Parses an inclusive HTTP range or the total from an unsatisfied range.
    fn parse_http_range(header: &str, unsatisfied: bool) -> SdkResult<Self> {
        let invalid = || SdkError::file_operation("invalid Content-Range header");
        let (unit, range) = header.split_once(' ').ok_or_else(invalid)?;
        if !unit.eq_ignore_ascii_case("bytes") {
            return Err(invalid());
        }
        let (interval, total) = range.split_once('/').ok_or_else(invalid)?;
        let total = total.parse::<u64>().map_err(|_| invalid())?;
        if unsatisfied {
            return if interval == "*" {
                Ok(Self::Eof(total))
            } else {
                Err(invalid())
            };
        }
        let (start, end) = interval.split_once('-').ok_or_else(invalid)?;
        let start = start.parse::<u64>().map_err(|_| invalid())?;
        let end = end.parse::<u64>().map_err(|_| invalid())?;
        Ok(Self::Partial { start, end, total })
    }

    /// Converts range coordinates from the Wire2 download reply.
    #[cfg(feature = "im")]
    fn from_wire(response: &FileDownloadResponse, resume: bool) -> SdkResult<Self> {
        if !resume {
            return Ok(Self::Unspecified);
        }
        if !response.is_partial {
            return Ok(Self::Whole);
        }
        match (
            response.range_start,
            response.range_end,
            response.total_size,
        ) {
            (Some(start), Some(end), Some(total)) if start >= 0 && end >= 0 && total >= 0 => {
                Ok(Self::Partial {
                    start: start as u64,
                    end: end as u64,
                    total: total as u64,
                })
            }
            (None, None, None) => Ok(Self::Unspecified),
            _ => Err(SdkError::file_operation(
                "invalid Wire2 download range metadata",
            )),
        }
    }
}

impl FileClient {
    /// Generates client file id.
    pub async fn generate_client_file_id(
        &self,
        encrypt_type: Option<i32>,
        content_type: Option<i32>,
        bucket: &str,
    ) -> SdkResult<String> {
        let app_id = self.app_id();
        if app_id <= 0 {
            return Err(SdkError::invalid_input(
                "app_id must be set before file upload",
            ));
        }
        let session = self
            .legacy_transport()?
            .auth_manager
            .get_session_info()
            .await
            .ok_or_else(|| SdkError::auth("No authenticated session"))?;
        let user_id = session
            .user_id
            .parse::<i64>()
            .map_err(|_| SdkError::invalid_input("session user_id is not numeric"))?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("session user_id must be positive"));
        }
        let enc = EncryptType::from_u8(encrypt_type.unwrap_or(0).clamp(0, 255) as u8);
        let ct = ContentType::from_u8(content_type.unwrap_or(0).clamp(0, 255) as u8);
        Ok(sdk_generate_file_id_v5(
            app_id, user_id, enc, ct, bucket, 1, 0, 1, 0, None,
        ))
    }

    /// Generates the V5 ID with the explicit file and media variant fields.
    #[cfg(feature = "im")]
    #[expect(
        clippy::too_many_arguments,
        reason = "Forwards the V5 media fields to the shared ID encoder"
    )]
    async fn generate_client_file_id_with_media(
        &self,
        encrypt_type: Option<i32>,
        content_type: Option<i32>,
        bucket: &str,
        media_role: u8,
        relation_flags: u32,
        variant_type: u8,
        variant_param_hash: u64,
        source_uuid: Option<[u8; 16]>,
    ) -> SdkResult<String> {
        let app_id = self.app_id();
        if app_id <= 0 {
            return Err(SdkError::invalid_input(
                "app_id must be set before file upload",
            ));
        }
        let session = self
            .legacy_transport()?
            .auth_manager
            .get_session_info()
            .await
            .ok_or_else(|| SdkError::auth("No authenticated session"))?;
        let user_id = session
            .user_id
            .parse::<i64>()
            .map_err(|_| SdkError::invalid_input("session user_id is not numeric"))?;
        if user_id <= 0 {
            return Err(SdkError::invalid_input("session user_id must be positive"));
        }
        let enc = EncryptType::from_u8(encrypt_type.unwrap_or(0).clamp(0, 255) as u8);
        let ct = ContentType::from_u8(content_type.unwrap_or(0).clamp(0, 255) as u8);
        Ok(sdk_generate_file_id_v5(
            app_id,
            user_id,
            enc,
            ct,
            bucket,
            media_role,
            relation_flags,
            variant_type,
            variant_param_hash,
            source_uuid,
        ))
    }

    /// Create a new file client
    pub async fn new(api_endpoint: String, auth_manager: AuthManager) -> SdkResult<Self> {
        Self::from_endpoint(api_endpoint, auth_manager)
    }

    /// Configures a file client without connecting to its endpoint.
    pub fn from_endpoint(api_endpoint: String, auth_manager: AuthManager) -> SdkResult<Self> {
        Self::with_legacy_transport(Some(LegacyFileTransport {
            api_endpoint,
            auth_manager,
        }))
    }

    /// Configures the file cache and media tools without any remote file authority.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn for_local_media() -> SdkResult<Self> {
        Self::with_legacy_transport(None)
    }

    /// Initializes the shared cache-side file state for the selected transport.
    fn with_legacy_transport(legacy_transport: Option<LegacyFileTransport>) -> SdkResult<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        let builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)); // 5 minutes for file operations
        #[cfg(target_arch = "wasm32")]
        let builder = reqwest::Client::builder();
        let client = builder
            .build()
            .map_err(|e| SdkError::network(e.to_string()))?;

        Ok(Self {
            legacy_transport,
            client,
            app_id: Arc::new(AtomicI64::new(0)),
            active_operations: Arc::new(StdMutex::new(HashMap::new())),
            #[cfg(not(target_arch = "wasm32"))]
            download_paths: Arc::default(),
            #[cfg(feature = "im")]
            protocol_client: Arc::new(RwLock::new(None)),
            file_transport_mode: Arc::new(RwLock::new(FileTransportMode::Auto)),
            file_metadata_hints: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    /// Requires explicit legacy credentials before performing a compatibility request.
    fn legacy_transport(&self) -> SdkResult<&LegacyFileTransport> {
        self.legacy_transport.as_ref().ok_or_else(|| {
            SdkError::api_failure(9012, "remote files require an authorized AppSession".into())
        })
    }

    /// Set app_id propagated through HTTP file API requests.
    pub fn set_app_id(&self, app_id: i64) {
        self.app_id.store(app_id.max(0), Ordering::Relaxed);
    }

    /// Get current app_id propagated through HTTP file API requests.
    pub fn app_id(&self) -> i64 {
        self.app_id.load(Ordering::Relaxed).max(0)
    }

    fn app_id_header_value(&self) -> String {
        self.app_id().to_string()
    }

    /// 绑定协议文件客户端（启用 `API_FILE_*` 通道）
    #[cfg(feature = "im")]
    pub async fn set_protocol_client(
        &self,
        protocol_client: crate::file_protocol_client::FileProtocolClient,
    ) {
        let mut guard = self.protocol_client.write().await;
        *guard = Some(protocol_client);
    }

    /// 非异步尝试绑定协议文件客户端。
    ///
    /// 适用于不能 `await` 的重连路径（例如同步 rewire API）。
    #[cfg(feature = "im")]
    pub fn try_set_protocol_client(
        &self,
        protocol_client: crate::file_protocol_client::FileProtocolClient,
    ) -> SdkResult<()> {
        let mut guard = self
            .protocol_client
            .try_write()
            .map_err(|_| SdkError::internal("file protocol client lock is busy"))?;
        *guard = Some(protocol_client);
        Ok(())
    }

    /// 通过协议 runtime 绑定文件客户端
    #[cfg(feature = "im")]
    pub async fn set_protocol_runtime(
        &self,
        runtime: &crate::im_protocol_adapter::ProtocolClientRuntime,
    ) {
        let _ = runtime;
        tracing::warn!(
            target: "sdk.file",
            "main protocol runtime cannot be used for file RPC; use set_protocol_client with a dedicated file-transfer runtime"
        );
        self.clear_protocol_client().await;
    }

    /// 非异步尝试通过协议 runtime 绑定文件客户端。
    #[cfg(feature = "im")]
    pub fn try_set_protocol_runtime(
        &self,
        runtime: &crate::im_protocol_adapter::ProtocolClientRuntime,
    ) -> SdkResult<()> {
        let _ = runtime;
        Err(SdkError::config(
            "main protocol runtime cannot be used for file RPC; use set_protocol_client with a dedicated file-transfer runtime",
        ))
    }

    /// 清理协议文件客户端，回退 HTTP 模式
    #[cfg(feature = "im")]
    pub async fn clear_protocol_client(&self) {
        let mut guard = self.protocol_client.write().await;
        *guard = None;
    }

    /// Drain diagnostic events captured by the dedicated file-transfer runtime.
    #[cfg(feature = "im")]
    pub fn drain_file_runtime_diagnostics(
        &self,
    ) -> Vec<crate::im_protocol_adapter::FileRuntimeDiagnostic> {
        self.protocol_client
            .try_read()
            .ok()
            .and_then(|guard| guard.as_ref().cloned())
            .map(|client| client.drain_diagnostics())
            .unwrap_or_default()
    }

    /// Set file transport mode.
    pub async fn set_file_transport_mode(&self, mode: FileTransportMode) {
        let mut guard = self.file_transport_mode.write().await;
        *guard = mode;
    }

    /// Try to set file transport mode without awaiting.
    pub fn try_set_file_transport_mode(&self, mode: FileTransportMode) -> SdkResult<()> {
        let mut guard = self
            .file_transport_mode
            .try_write()
            .map_err(|_| SdkError::internal("file transport mode lock is busy"))?;
        *guard = mode;
        Ok(())
    }

    #[cfg(feature = "im")]
    async fn resolve_protocol_client_for_file_ops(
        &self,
    ) -> SdkResult<Option<crate::file_protocol_client::FileProtocolClient>> {
        let mode = *self.file_transport_mode.read().await;
        let protocol_client = self.protocol_client.read().await.clone();
        match mode {
            FileTransportMode::Auto => Ok(protocol_client),
            FileTransportMode::Http => Ok(None),
            FileTransportMode::Rpc => protocol_client
                .ok_or_else(|| {
                    SdkError::file_operation(
                        "file transport mode is rpc, but protocol runtime is not wired",
                    )
                })
                .map(Some),
        }
    }

    /// Checks that file operations may use HTTP (builds without `im`).
    ///
    /// Without `im` there is no protocol file client, so every operation takes the HTTP
    /// path. `FileTransportMode::Rpc` fails exactly like an `im` build whose protocol
    /// runtime is not wired (f6 task 2.2).
    #[cfg(not(feature = "im"))]
    pub(crate) async fn ensure_http_file_transport(&self) -> SdkResult<()> {
        let mode = *self.file_transport_mode.read().await;
        tracing::debug!(target: "sdk.file", ?mode, "ensure_http_file_transport");
        match mode {
            FileTransportMode::Auto | FileTransportMode::Http => Ok(()),
            FileTransportMode::Rpc => Err(SdkError::file_operation(
                "file transport mode is rpc, but protocol runtime is not wired",
            )),
        }
    }

    /// Upload a file with progress tracking
    pub async fn upload_with_progress<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        self.upload_with_progress_with_options(file_data, filename, None, None, progress_listener)
            .await
    }

    /// Upload a file with progress tracking and optional encryption metadata.
    pub async fn upload_with_progress_with_options<P>(
        &self,
        file_data: Bytes,
        filename: &str,
        encrypt_type: Option<i32>,
        encryption_key: Option<String>,
        progress_listener: Option<P>,
    ) -> SdkResult<String>
    where
        P: ProgressCallback + 'static,
    {
        self.upload_with_progress_with_media(
            file_data,
            filename,
            encrypt_type,
            encryption_key,
            None,
            progress_listener.map(|callback| Box::new(callback) as Box<dyn ProgressCallback>),
        )
        .await
    }

    /// Shares the upload state machine across the bindings' different progress callback types.
    async fn upload_with_progress_with_media(
        &self,
        file_data: Bytes,
        filename: &str,
        encrypt_type: Option<i32>,
        encryption_key: Option<String>,
        media: Option<FileProtocolUploadMetadata>,
        progress_listener: Option<Box<dyn ProgressCallback>>,
    ) -> SdkResult<String> {
        tracing::info!("Uploading file: {} ({} bytes)", filename, file_data.len());

        // Check authentication
        let transport = self.legacy_transport()?;
        if !transport.auth_manager.is_authenticated().await {
            return Err(SdkError::auth("Not authenticated"));
        }

        #[cfg(feature = "im")]
        if let Some(protocol_client) = self.resolve_protocol_client_for_file_ops().await? {
            if let Some(ref callback) = progress_listener {
                callback.on_progress(0, file_data.len() as u64);
            }

            let content_md5 = upload_content_md5(&file_data).await;
            let has_encryption_metadata =
                encrypt_type.unwrap_or_default() != 0 || encryption_key.is_some();
            if !has_encryption_metadata {
                if let Ok(check) = protocol_client
                    .check_md5(FileCheckMd5Request {
                        bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
                        md5: content_md5.clone(),
                    })
                    .await
                {
                    if check.exists && check.encryption_key.is_none() {
                        if let Some(existing_file_id) = check.file_id {
                            if let Some(ref callback) = progress_listener {
                                callback
                                    .on_progress(file_data.len() as u64, file_data.len() as u64);
                            }
                            tracing::info!(
                                "File instant-upload hit via protocol md5: {}",
                                existing_file_id
                            );
                            return Ok(existing_file_id);
                        }
                    }
                }
            }

            let fs_config = protocol_client.get_fs_config().await.map_err(|e| {
                SdkError::file_operation(format!("protocol get_fs_config failed: {}", e))
            })?;

            let content_type_hint = backend_compatible_content_type_for_filename(filename);
            let bucket_name = DEFAULT_HTTP_FILE_BUCKET;
            let media = media.unwrap_or_else(|| FileProtocolUploadMetadata {
                media_role: FileMediaRoleValue::FileMediaRoleOriginal as u8,
                variant_type: FileVariantTypeValue::FileVariantTypeOriginal as u8,
                ..Default::default()
            });
            let client_file_id = self
                .generate_client_file_id_with_media(
                    encrypt_type,
                    Some(content_type_hint),
                    bucket_name,
                    media.media_role_or_original(),
                    media.relation_flags,
                    media.variant_type_or_original(),
                    media.variant_param_hash,
                    media.source_uuid,
                )
                .await?;

            let file_id = if fs_config.storage_mode
                == FileStorageModeValue::FileStorageModeDirectS3 as i32
            {
                let presigned = protocol_client
                    .presigned_upload(FilePresignedUploadRequest {
                        bucket: bucket_name.to_string(),
                        filename: filename.to_string(),
                        size: file_data.len() as i64,
                        md5: Some(content_md5.clone()),
                        encrypt_type,
                        encryption_key: encryption_key.clone(),
                        expires_in: None,
                        client_file_id: client_file_id.clone(),
                        media_metadata: media.media_metadata.clone(),
                        media_relation: media.media_relation.clone(),
                        ..Default::default()
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!("protocol presigned upload failed: {}", e))
                    })?;

                let upload_response = self
                    .client
                    .put(&presigned.upload_url)
                    .header("Content-Type", "application/octet-stream")
                    .body(file_data.to_vec())
                    .send()
                    .await
                    .map_err(|e| SdkError::network(e.to_string()))?;

                if !upload_response.status().is_success() {
                    let status = upload_response.status();
                    let error_text = upload_response
                        .text()
                        .await
                        .unwrap_or_else(|_| "Unknown error".to_string());
                    return Err(SdkError::file_operation(format!(
                        "presigned upload failed with status {}: {}",
                        status, error_text
                    )));
                }

                let etag = upload_response
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.trim_matches('"').to_string());

                protocol_client
                    .confirm_upload(FileConfirmUploadRequest {
                        bucket: bucket_name.to_string(),
                        file_id: presigned.file_id.clone(),
                        etag,
                        media_metadata: media.media_metadata.clone(),
                        media_relation: media.media_relation.clone(),
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!("protocol confirm upload failed: {}", e))
                    })?;

                presigned.file_id
            } else {
                let response = protocol_client
                    .upload(FileUploadRequest {
                        bucket: bucket_name.to_string(),
                        filename: filename.to_string(),
                        data: file_data.to_vec(),
                        md5: Some(content_md5),
                        encrypt_type,
                        content_type: None,
                        encryption_key: encryption_key.clone(),
                        client_file_id: client_file_id.clone(),
                        media_metadata: media.media_metadata.clone(),
                        media_relation: media.media_relation.clone(),
                        conversation: None,
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!("protocol upload failed: {}", e))
                    })?;
                response.file_id
            };

            if let Some(ref callback) = progress_listener {
                callback.on_progress(file_data.len() as u64, file_data.len() as u64);
            }

            tracing::info!("File uploaded via protocol successfully: {}", file_id);
            return Ok(file_id);
        }
        #[cfg(not(feature = "im"))]
        {
            self.ensure_http_file_transport().await?;
            let _ = (&media, &encryption_key);
        }

        let (_active_operation, cancellation_token) =
            ActiveFileOperation::register(self.active_operations.clone()).await;

        // Prepare the upload
        let upload_url = format!("{}/api/v1/files/upload", transport.api_endpoint);
        let token = transport
            .auth_manager
            .get_token()
            .await
            .ok_or_else(|| SdkError::auth("No authentication token available"))?;

        // Create multipart form
        let form = reqwest::multipart::Form::new()
            .text("filename", filename.to_string())
            .text("bucket", DEFAULT_HTTP_FILE_BUCKET.to_string())
            .text(
                "client_file_id",
                self.generate_client_file_id(encrypt_type, None, DEFAULT_HTTP_FILE_BUCKET)
                    .await?,
            )
            .part(
                "file",
                reqwest::multipart::Part::bytes(file_data.to_vec())
                    .file_name(filename.to_string())
                    .mime_str("application/octet-stream")
                    .map_err(|e| {
                        SdkError::file_operation(format!("Failed to create multipart: {}", e))
                    })?,
            );

        // Initial progress callback
        if let Some(ref callback) = progress_listener {
            callback.on_progress(0, file_data.len() as u64);
        }

        // Perform the upload with cancellation support
        let request = self
            .client
            .post(&upload_url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.app_id_header_value())
            .multipart(form);

        let response = tokio::select! {
            result = request.send() => {
                result.map_err(|e| SdkError::network(e.to_string()))?
            }
            _ = cancellation_token.cancelled() => {
                return Err(crate::SdkError::operation_cancelled());
            }
        };

        // Check response status
        if !response.status().is_success() {
            let status = response.status();
            let error_text = response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".to_string());
            return Err(SdkError::file_operation(format!(
                "Upload failed with status {}: {}",
                status, error_text
            )));
        }

        // Parse response to get file ID
        let response_json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| SdkError::serialization(e.to_string()))?;
        let response_json = response_json.get("data").unwrap_or(&response_json);

        let file_id = response_json["file_id"]
            .as_str()
            .ok_or_else(|| SdkError::serialization("Missing file_id in response"))?
            .to_string();

        // Final progress callback
        if let Some(ref callback) = progress_listener {
            callback.on_progress(file_data.len() as u64, file_data.len() as u64);
        }

        tracing::info!("File uploaded successfully: {}", file_id);
        Ok(file_id)
    }

    async fn upload_with_control(
        &self,
        file_data: Bytes,
        filename: &str,
        encrypt_type: Option<i32>,
        encryption_key: Option<String>,
        control: Option<TransferExecutionContext>,
    ) -> SdkResult<String> {
        if let Some(ctx) = control.as_ref() {
            let token = ctx.interruption_token();
            tokio::select! {
                result = self.upload_with_progress_with_options::<NoopProgressCallback>(
                    file_data,
                    filename,
                    encrypt_type,
                    encryption_key,
                    None,
                ) => result,
                _ = token.cancelled() => Err(crate::SdkError::operation_cancelled()),
            }
        } else {
            self.upload_with_progress_with_options::<NoopProgressCallback>(
                file_data,
                filename,
                encrypt_type,
                encryption_key,
                None,
            )
            .await
        }
    }

    /// Download a file with progress tracking
    pub async fn download_with_progress<P>(
        &self,
        file_id: &str,
        progress_listener: Option<P>,
    ) -> SdkResult<Bytes>
    where
        P: ProgressCallback + 'static,
    {
        self.download_range_with_progress(file_id, None, None, progress_listener)
            .await
    }

    async fn download_with_control(
        &self,
        file_id: &str,
        control: Option<TransferExecutionContext>,
    ) -> SdkResult<Bytes> {
        if let Some(ctx) = control.as_ref() {
            let token = ctx.interruption_token();
            tokio::select! {
                result = self.download_with_progress::<NoopProgressCallback>(file_id, None) => result,
                _ = token.cancelled() => Err(crate::SdkError::operation_cancelled()),
            }
        } else {
            self.download_with_progress::<NoopProgressCallback>(file_id, None)
                .await
        }
    }

    /// Download a file (or byte range) with progress tracking.
    pub async fn download_range_with_progress<P>(
        &self,
        file_id: &str,
        range_start: Option<i64>,
        range_end: Option<i64>,
        progress_listener: Option<P>,
    ) -> SdkResult<Bytes>
    where
        P: ProgressCallback + 'static,
    {
        self.fetch_download(file_id, range_start, range_end, progress_listener, false)
            .await
            .map(|payload| payload.data)
    }

    /// Downloads bytes and optionally retains range data for the native checkpoint writer.
    async fn fetch_download<P>(
        &self,
        file_id: &str,
        range_start: Option<i64>,
        range_end: Option<i64>,
        progress_listener: Option<P>,
        resume: bool,
    ) -> SdkResult<FileDownloadPayload>
    where
        P: ProgressCallback + 'static,
    {
        tracing::info!("Downloading file: {}", file_id);
        use futures::StreamExt;

        // Check authentication
        let transport = self.legacy_transport()?;
        if !transport.auth_manager.is_authenticated().await {
            return Err(SdkError::auth("Not authenticated"));
        }

        #[cfg(feature = "im")]
        if let Some(protocol_client) = self.resolve_protocol_client_for_file_ops().await? {
            let fs_config = protocol_client.get_fs_config().await.map_err(|e| {
                SdkError::file_operation(format!("protocol get_fs_config failed: {}", e))
            })?;

            if fs_config.storage_mode == FileStorageModeValue::FileStorageModeDirectS3 as i32 {
                let presigned = protocol_client
                    .presigned_download(FilePresignedDownloadRequest {
                        bucket: "default".to_string(),
                        file_id: file_id.to_string(),
                        expires_in: None,
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!(
                            "protocol presigned download failed: {}",
                            e
                        ))
                    })?;

                let mut request = self.client.get(&presigned.download_url);
                if let Some(range_header) = Self::build_range_header(range_start, range_end) {
                    request = request.header("Range", range_header);
                }

                let response = request
                    .send()
                    .await
                    .map_err(|e| SdkError::network(e.to_string()))?;

                let extent = FileDownloadExtent::from_http(&response, resume)?;
                if matches!(extent, FileDownloadExtent::Eof(_)) {
                    return Ok(FileDownloadPayload {
                        data: Bytes::new(),
                        extent,
                    });
                }
                if !response.status().is_success() {
                    let status = response.status();
                    let error_text = response
                        .text()
                        .await
                        .unwrap_or_else(|_| "Unknown error".to_string());
                    return Err(SdkError::file_operation(format!(
                        "presigned download failed with status {}: {}",
                        status, error_text
                    )));
                }

                let content_length = response.content_length().unwrap_or(0);
                if let Some(ref callback) = progress_listener {
                    callback.on_progress(0, content_length);
                }

                let mut downloaded = 0u64;
                let mut data = Vec::new();
                let mut stream = response.bytes_stream();

                while let Some(chunk_result) = stream.next().await {
                    let chunk = chunk_result.map_err(|e| SdkError::network(e.to_string()))?;
                    downloaded += chunk.len() as u64;
                    data.extend_from_slice(&chunk);

                    if let Some(ref callback) = progress_listener {
                        callback.on_progress(downloaded, content_length.max(downloaded));
                    }
                }

                let result = Bytes::from(data);
                tracing::info!(
                    "File downloaded via presigned url successfully: {} bytes",
                    result.len()
                );
                return Ok(FileDownloadPayload {
                    data: result,
                    extent,
                });
            } else {
                let response = protocol_client
                    .download(FileDownloadRequest {
                        file_id: file_id.to_string(),
                        bucket: None,
                        range_start,
                        range_end,
                    })
                    .await
                    .map_err(|e| {
                        SdkError::file_operation(format!("protocol download failed: {}", e))
                    })?;

                let extent = FileDownloadExtent::from_wire(&response, resume)?;
                let total = response
                    .total_size
                    .unwrap_or(response.data.len() as i64)
                    .max(0) as u64;
                if let Some(ref callback) = progress_listener {
                    callback.on_progress(total, total);
                }

                self.remember_file_metadata_hint(
                    file_id,
                    Self::metadata_hint_from_download_response(&response),
                )
                .await;
                let result = Bytes::from(response.data);
                tracing::info!(
                    "File downloaded via protocol successfully: {} bytes",
                    result.len()
                );
                return Ok(FileDownloadPayload {
                    data: result,
                    extent,
                });
            }
        }
        #[cfg(not(feature = "im"))]
        {
            self.ensure_http_file_transport().await?;
        }

        let (_active_operation, cancellation_token) =
            ActiveFileOperation::register(self.active_operations.clone()).await;

        // Prepare the download
        let download_url = format!(
            "{}/api/v1/files/{}/download",
            transport.api_endpoint, file_id
        );
        let token = transport
            .auth_manager
            .get_token()
            .await
            .ok_or_else(|| SdkError::auth("No authentication token available"))?;

        let response = self
            .send_authenticated_download_request(
                &download_url,
                file_id,
                range_start,
                range_end,
                &token,
                cancellation_token.clone(),
            )
            .await?;

        let extent = FileDownloadExtent::from_http(&response, resume)?;
        if matches!(extent, FileDownloadExtent::Eof(_)) {
            return Ok(FileDownloadPayload {
                data: Bytes::new(),
                extent,
            });
        }
        if !response.status().is_success() {
            let status = response.status();
            let error_text = response
                .text()
                .await
                .unwrap_or_else(|_| "Unknown error".to_string());

            return Err(SdkError::file_operation(format!(
                "Download failed with status {}: {}",
                status, error_text
            )));
        }

        // Get content length for progress tracking
        let content_length = response.content_length().unwrap_or(0);

        // Initial progress callback
        if let Some(ref callback) = progress_listener {
            callback.on_progress(0, content_length);
        }

        // Download the content with progress tracking
        let mut downloaded = 0u64;
        let mut data = Vec::new();
        let mut stream = response.bytes_stream();

        while let Some(chunk_result) = stream.next().await {
            // Check for cancellation
            if cancellation_token.is_cancelled() {
                return Err(crate::SdkError::operation_cancelled());
            }

            let chunk = chunk_result.map_err(|e| SdkError::network(e.to_string()))?;
            downloaded += chunk.len() as u64;
            data.extend_from_slice(&chunk);

            // Update progress
            if let Some(ref callback) = progress_listener {
                callback.on_progress(downloaded, content_length.max(downloaded));
            }
        }

        let result = Bytes::from(data);
        tracing::info!("File downloaded successfully: {} bytes", result.len());
        Ok(FileDownloadPayload {
            data: result,
            extent,
        })
    }

    #[cfg(feature = "im")]
    async fn remember_file_metadata_hint(&self, file_id: &str, hint: FileMetadataHint) {
        if file_id.trim().is_empty() {
            return;
        }
        self.file_metadata_hints
            .write()
            .await
            .insert(file_id.to_string(), hint);
    }

    async fn take_file_metadata_hint(&self, file_id: &str) -> Option<FileMetadataHint> {
        self.file_metadata_hints.write().await.remove(file_id)
    }

    #[cfg(feature = "im")]
    fn metadata_hint_from_download_response(response: &FileDownloadResponse) -> FileMetadataHint {
        let media_metadata_json = response.media_metadata.as_ref().map(|metadata| {
            serde_json::json!({
                "duration_ms": metadata.duration_ms,
                "width": metadata.width,
                "height": metadata.height,
                "bitrate": metadata.bitrate,
                "frame_rate": metadata.frame_rate,
                "video_codec": metadata.video_codec,
                "audio_codec": metadata.audio_codec,
                "container": metadata.container,
                "rotation_degrees": metadata.rotation_degrees,
            })
            .to_string()
        });
        let media_relation_json = response.media_relation.as_ref().map(|relation| {
            serde_json::json!({
                "media_role": relation.media_role,
                "relation_flags": relation.relation_flags,
                "variant_type": relation.variant_type,
                "variant_param_hash": relation.variant_param_hash,
                "source_uuid": relation.source_uuid,
                "source_file_id": relation.source_file_id,
                "cover_file_id": relation.cover_file_id,
                "cover_params_json": relation.cover_params_json,
            })
            .to_string()
        });
        FileMetadataHint {
            mime_type: response.content_type.clone(),
            media_metadata_json,
            media_relation_json,
            ..Default::default()
        }
    }

    fn build_range_header(range_start: Option<i64>, range_end: Option<i64>) -> Option<String> {
        match (range_start, range_end) {
            (Some(start), Some(end)) if start >= 0 && end >= start => {
                Some(format!("bytes={start}-{end}"))
            }
            (Some(start), None) if start >= 0 => Some(format!("bytes={start}-")),
            (None, Some(end)) if end >= 0 => Some(format!("bytes=0-{end}")),
            _ => None,
        }
    }

    async fn send_authenticated_download_request(
        &self,
        primary_url: &str,
        file_id: &str,
        range_start: Option<i64>,
        range_end: Option<i64>,
        token: &str,
        cancellation_token: CancellationToken,
    ) -> SdkResult<reqwest::Response> {
        let primary = self.build_download_request(primary_url, range_start, range_end, token);
        let response = tokio::select! {
            result = primary.send() => {
                result.map_err(|e| SdkError::network(e.to_string()))?
            }
            _ = cancellation_token.cancelled() => {
                return Err(crate::SdkError::operation_cancelled());
            }
        };

        if response.status() != reqwest::StatusCode::NOT_FOUND {
            return Ok(response);
        }

        let legacy_url = format!(
            "{}/api/v1/file-download/{}",
            self.legacy_transport()?.api_endpoint,
            file_id
        );
        let legacy = self.build_legacy_download_request(&legacy_url, range_start, range_end, token);
        tokio::select! {
            result = legacy.send() => {
                result.map_err(|e| SdkError::network(e.to_string()))
            }
            _ = cancellation_token.cancelled() => {
                Err(crate::SdkError::operation_cancelled())
            }
        }
    }

    fn build_download_request(
        &self,
        url: &str,
        range_start: Option<i64>,
        range_end: Option<i64>,
        token: &str,
    ) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.app_id_header_value());
        if let Some(range_header) = Self::build_range_header(range_start, range_end) {
            request = request.header("Range", range_header);
        }
        request
    }

    fn build_legacy_download_request(
        &self,
        url: &str,
        range_start: Option<i64>,
        range_end: Option<i64>,
        token: &str,
    ) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {}", token))
            .header(APP_ID_HTTP_HEADER, self.app_id_header_value())
            .query(&[("bucket", DEFAULT_HTTP_FILE_BUCKET)]);
        if let Some(start) = range_start {
            request = request.query(&[("start", start)]);
        }
        if let Some(end) = range_end {
            request = request.query(&[("end", end)]);
        }
        request
    }

    /// Cancel an ongoing operation
    pub async fn cancel_operation(&self, operation_id: &str) -> SdkResult<()> {
        tracing::info!("Cancelling operation: {}", operation_id);

        let mut operations = self
            .active_operations
            .lock()
            .expect("active operations mutex poisoned");
        if let Some(token) = operations.remove(operation_id) {
            token.cancel();
            tracing::info!("Operation cancelled successfully: {}", operation_id);
        } else {
            tracing::warn!("Operation not found or already completed: {}", operation_id);
        }

        Ok(())
    }
}

/// File manager with advanced features like chunked uploads and caching
pub struct FileManager {
    file_client: FileClient,
    app_id: i64,
    cache: Arc<RwLock<std::collections::HashMap<String, Bytes>>>,
    cache_size: Arc<RwLock<u64>>,
    max_cache_size: u64,
    memory_cache_enabled: bool,
    #[cfg(not(target_arch = "wasm32"))]
    disk_cache_enabled: bool,
    #[cfg(not(target_arch = "wasm32"))]
    disk_cache_io: Arc<Mutex<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    cache_index_backend: NativeCacheIndexBackend,
    #[cfg(not(target_arch = "wasm32"))]
    disk_cache_dir: PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    disk_cache_db_path: PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    disk_cache_redb_path: PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    memory_cache_index: Arc<StdMutex<HashMap<String, MediaFileCacheRecord>>>,
    #[cfg(not(target_arch = "wasm32"))]
    temporary_usable_files: Arc<RwLock<HashMap<String, TemporaryUsableFile>>>,
    #[cfg(target_arch = "wasm32")]
    wasm_cache_backend: WasmCacheIndexBackend,
    #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
    wasm_indexeddb_blob_store: Option<std::rc::Rc<WasmIndexedDbBlobStore>>,
    #[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
    wasm_sqlite_storage: Option<std::rc::Rc<crate::storage_legacy::WasmFileCacheStorage>>,
    #[cfg(target_arch = "wasm32")]
    wasm_cache_entries: Arc<RwLock<HashMap<String, MediaFileCacheRecord>>>,
    chunk_size: usize,
    upload_sessions: Arc<RwLock<HashMap<String, UploadSession>>>,
    transfer_queue: FileTransferQueue,
    multipart_transfer_state_store: Arc<dyn FileMultipartTransferStateStore>,
    file_send_record_store: Arc<dyn FileSendRecordStore>,
    file_resource_task_store: Arc<dyn FileResourceTaskStore>,
    media_tasks: Arc<RwLock<HashMap<String, MediaTask>>>,
    media_task_cancellations: Arc<StdMutex<HashMap<String, CancellationToken>>>,
    cache_cleanup_policy: Arc<RwLock<FileCacheCleanupPolicy>>,
    search_provider: Arc<RwLock<Option<Arc<dyn FileSearchProvider>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    platform_video_transcoder: Arc<RwLock<Option<Arc<dyn PlatformVideoTranscoder>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    platform_media_processor: Arc<RwLock<Option<Arc<dyn PlatformMediaProcessor>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    platform_media_composition_processor:
        Arc<RwLock<Option<Arc<dyn PlatformMediaCompositionProcessor>>>>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    test_sdk_ffmpeg_transcode_result: Arc<RwLock<Option<PlatformVideoTranscodeResult>>>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    test_video_cover_extract_result: Arc<RwLock<Option<String>>>,
}

impl Clone for FileManager {
    fn clone(&self) -> Self {
        Self {
            file_client: self.file_client.clone(),
            app_id: self.app_id,
            cache: Arc::clone(&self.cache),
            cache_size: Arc::clone(&self.cache_size),
            max_cache_size: self.max_cache_size,
            memory_cache_enabled: self.memory_cache_enabled,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_enabled: self.disk_cache_enabled,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_io: self.disk_cache_io.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            cache_index_backend: self.cache_index_backend,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_dir: self.disk_cache_dir.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_db_path: self.disk_cache_db_path.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_redb_path: self.disk_cache_redb_path.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            memory_cache_index: Arc::clone(&self.memory_cache_index),
            #[cfg(not(target_arch = "wasm32"))]
            temporary_usable_files: Arc::clone(&self.temporary_usable_files),
            #[cfg(target_arch = "wasm32")]
            wasm_cache_backend: self.wasm_cache_backend.clone(),
            #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
            wasm_indexeddb_blob_store: self.wasm_indexeddb_blob_store.clone(),
            #[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
            wasm_sqlite_storage: self.wasm_sqlite_storage.clone(),
            #[cfg(target_arch = "wasm32")]
            wasm_cache_entries: Arc::clone(&self.wasm_cache_entries),
            chunk_size: self.chunk_size,
            upload_sessions: Arc::clone(&self.upload_sessions),
            transfer_queue: self.transfer_queue.clone(),
            multipart_transfer_state_store: Arc::clone(&self.multipart_transfer_state_store),
            file_send_record_store: Arc::clone(&self.file_send_record_store),
            file_resource_task_store: Arc::clone(&self.file_resource_task_store),
            media_tasks: Arc::clone(&self.media_tasks),
            media_task_cancellations: Arc::clone(&self.media_task_cancellations),
            cache_cleanup_policy: Arc::clone(&self.cache_cleanup_policy),
            search_provider: Arc::clone(&self.search_provider),
            #[cfg(not(target_arch = "wasm32"))]
            platform_video_transcoder: Arc::clone(&self.platform_video_transcoder),
            #[cfg(not(target_arch = "wasm32"))]
            platform_media_processor: Arc::clone(&self.platform_media_processor),
            #[cfg(not(target_arch = "wasm32"))]
            platform_media_composition_processor: Arc::clone(
                &self.platform_media_composition_processor,
            ),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            test_sdk_ffmpeg_transcode_result: Arc::clone(&self.test_sdk_ffmpeg_transcode_result),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            test_video_cover_extract_result: Arc::clone(&self.test_video_cover_extract_result),
        }
    }
}

#[derive(Clone)]
struct CoreFileTransferExecutor {
    file_client: FileClient,
    multipart_transfer_state_store: Arc<dyn FileMultipartTransferStateStore>,
    #[cfg(target_arch = "wasm32")]
    wasm_queue_cache: Option<WasmQueueDownloadCache>,
}

/// Upload session for resumable transfers
#[derive(Debug, Clone)]
#[allow(dead_code)]
struct UploadSession {
    file_id: String,
    filename: String,
    total_size: u64,
    uploaded_chunks: Vec<bool>,
    chunk_size: usize,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct MediaFileCacheRecord {
    file_id: String,
    server_file_id: Option<String>,
    bucket: String,
    #[serde(default = "default_file_domain")]
    domain: String,
    scene_key: Option<String>,
    mime_type: Option<String>,
    md5: Option<String>,
    encrypt_type: i32,
    encryption_key: Option<String>,
    content_type: Option<i32>,
    file_size: i64,
    local_path: String,
    status: String,
    source: String,
    created_at: i64,
    updated_at: i64,
    last_accessed_at: i64,
    #[serde(default)]
    source_file_id: Option<String>,
    #[serde(default = "default_original_variant_key")]
    variant_key: String,
    #[serde(default = "default_original_variant_key")]
    variant_kind: String,
    #[serde(default)]
    variant_width: Option<i64>,
    #[serde(default)]
    variant_height: Option<i64>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    quality: Option<i64>,
    #[serde(default = "default_cache_state")]
    cache_state: String,
    #[serde(default)]
    negative_cached_at: Option<i64>,
    #[serde(default = "default_cache_content_state")]
    cache_content_state: String,
    #[serde(default)]
    media_metadata_json: Option<String>,
    #[serde(default)]
    media_relation_json: Option<String>,
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[derive(Clone)]
struct CompositionPcmS16Wav {
    sample_rate: u32,
    channels: u16,
    samples: Vec<i16>,
}

impl Default for MediaFileCacheRecord {
    fn default() -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            file_id: String::new(),
            server_file_id: None,
            bucket: "default".to_string(),
            domain: default_file_domain(),
            scene_key: None,
            mime_type: None,
            md5: None,
            encrypt_type: 0,
            encryption_key: None,
            content_type: None,
            file_size: 0,
            local_path: String::new(),
            status: FILE_CACHE_STATE_COMPLETED.to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            source_file_id: None,
            variant_key: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            variant_kind: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            variant_width: None,
            variant_height: None,
            format: None,
            quality: None,
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
            negative_cached_at: None,
            cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
            media_metadata_json: None,
            media_relation_json: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct FileMetadataHint {
    bucket: Option<String>,
    domain: Option<String>,
    scene_key: Option<String>,
    mime_type: Option<String>,
    md5: Option<String>,
    encrypt_type: Option<i32>,
    encryption_key: Option<String>,
    content_type: Option<i32>,
    media_metadata_json: Option<String>,
    media_relation_json: Option<String>,
}

impl FileMetadataHint {
    fn merge(&mut self, other: FileMetadataHint) {
        self.bucket = other.bucket.or_else(|| self.bucket.take());
        self.domain = other.domain.or_else(|| self.domain.take());
        self.scene_key = other.scene_key.or_else(|| self.scene_key.take());
        self.mime_type = other.mime_type.or_else(|| self.mime_type.take());
        self.md5 = other.md5.or_else(|| self.md5.take());
        self.encrypt_type = other.encrypt_type.or(self.encrypt_type);
        self.encryption_key = other.encryption_key.or_else(|| self.encryption_key.take());
        self.content_type = other.content_type.or(self.content_type);
        self.media_metadata_json = other
            .media_metadata_json
            .or_else(|| self.media_metadata_json.take());
        self.media_relation_json = other
            .media_relation_json
            .or_else(|| self.media_relation_json.take());
    }
}

fn default_file_domain() -> String {
    "im".to_string()
}

fn default_original_variant_key() -> String {
    FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string()
}

fn default_cache_state() -> String {
    FILE_CACHE_STATE_COMPLETED.to_string()
}

fn default_cache_content_state() -> String {
    FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum FileVariantKind {
    Original,
    CenterCrop,
    Compress,
    WebmFirstFramePng,
    WebmFrameSequence,
    Custom(String),
}

impl FileVariantKind {
    fn as_key_part(&self) -> String {
        match self {
            Self::Original => "original".to_string(),
            Self::CenterCrop => "center_crop".to_string(),
            Self::Compress => "compress".to_string(),
            Self::WebmFirstFramePng => "webm_first_frame_png".to_string(),
            Self::WebmFrameSequence => "webm_frame_sequence".to_string(),
            Self::Custom(value) => FileManager::sanitize_variant_component(value),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FileVariantSpec {
    pub kind: FileVariantKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub format: Option<String>,
    pub quality: Option<u8>,
}

impl Default for FileVariantSpec {
    fn default() -> Self {
        Self::original()
    }
}

impl FileVariantSpec {
    /// Returns the original.
    pub fn original() -> Self {
        Self {
            kind: FileVariantKind::Original,
            width: None,
            height: None,
            format: None,
            quality: None,
        }
    }

    /// Returns the center crop.
    pub fn center_crop(width: u32, height: u32, format: Option<String>) -> Self {
        Self {
            kind: FileVariantKind::CenterCrop,
            width: Some(width),
            height: Some(height),
            format,
            quality: None,
        }
    }

    /// Returns the variant key.
    pub fn variant_key(&self) -> String {
        if self.kind == FileVariantKind::Original {
            return FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string();
        }

        let mut parts = vec![self.kind.as_key_part()];
        if let (Some(width), Some(height)) = (self.width, self.height) {
            parts.push(format!("{}x{}", width, height));
        }
        if let Some(format) = self
            .format
            .as_ref()
            .filter(|value| !value.trim().is_empty())
        {
            parts.push(FileManager::sanitize_variant_component(format));
        }
        if let Some(quality) = self.quality {
            parts.push(format!("q{}", quality.clamp(1, 100)));
        }
        parts.join(":")
    }

    /// Returns the derived file id.
    pub fn derived_file_id(&self, source_file_id: &str) -> String {
        if self.kind == FileVariantKind::Original {
            return source_file_id.to_string();
        }
        format!(
            "{}__variant_{}",
            source_file_id,
            FileManager::sanitize_variant_component(&self.variant_key())
        )
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FileCacheKey {
    pub bucket: String,
    pub file_id: String,
    pub variant_key: String,
}

impl FileCacheKey {
    /// Creates a new `FileCacheKey`.
    pub fn new(bucket: Option<String>, file_id: String, variant: &FileVariantSpec) -> Self {
        Self {
            bucket: bucket
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
            file_id,
            variant_key: variant.variant_key(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileCacheLookupOptions {
    pub bucket: Option<String>,
    pub force_refresh: bool,
    pub negative_cache_ttl_secs: u64,
    pub chunk_size: Option<u64>,
}

impl Default for FileCacheLookupOptions {
    fn default() -> Self {
        Self {
            bucket: None,
            force_refresh: false,
            negative_cache_ttl_secs: DEFAULT_NEGATIVE_CACHE_TTL_SECS,
            chunk_size: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedFileHandle {
    pub file_id: String,
    pub source_file_id: String,
    pub variant_key: String,
    pub local_path: String,
    pub mime_type: Option<String>,
    pub size: u64,
    pub cache_hit: bool,
    pub cache_state: String,
    pub from_negative_cache: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct FileUploadOptions {
    pub force_reupload: bool,
    pub prefer_multipart: bool,
    pub progress_token: Option<String>,
    pub metadata_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub media_relation_json: Option<String>,
    pub encrypt_policy: Option<FileEncryptPolicy>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum FileEncryptPolicy {
    None,
    Auto,
    Provided {
        encrypt_type: i32,
        key_ref: Option<String>,
        key_b64: String,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileEncryptionInfo {
    pub encrypt_type: i32,
    pub key_ref: Option<String>,
    pub algorithm: String,
    pub plaintext_md5: Option<String>,
    pub ciphertext_md5: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileUploadResult {
    pub local_file_id: String,
    pub server_file_id: String,
    pub cached_handle: CachedFileHandle,
    pub upload_task_id: Option<String>,
    pub encryption_info: Option<FileEncryptionInfo>,
    pub md5: Option<String>,
    pub size: u64,
    pub cache_state: String,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
struct FilePayloadEncryptionResult {
    ciphertext: Vec<u8>,
    encrypt_type: i32,
    key_ref: String,
    plaintext_md5: String,
    ciphertext_md5: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VideoCoverUploadOptions {
    pub cover_time_ms: u64,
    pub cover_quality: u8,
    pub cover_format: String,
    pub cover_source: String,
}

impl Default for VideoCoverUploadOptions {
    fn default() -> Self {
        Self {
            cover_time_ms: 0,
            cover_quality: 80,
            cover_format: "jpg".to_string(),
            cover_source: "sdk".to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, Default)]
pub enum VideoTranscodePolicy {
    #[default]
    Disabled,
    PreferSdkFfmpeg {
        fallback_to_platform_native: bool,
    },
    ForceSdkFfmpeg,
    ForcePlatformNative,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VideoTranscodeOptions {
    pub policy: VideoTranscodePolicy,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub resolution_preset: Option<String>,
    pub quality: Option<String>,
    pub target_bitrate: Option<u64>,
    pub video_codec: String,
    pub audio_codec: String,
    pub container: String,
    pub disable_audio: bool,
    pub keep_original_when_smaller: bool,
}

impl Default for VideoTranscodeOptions {
    fn default() -> Self {
        Self {
            policy: VideoTranscodePolicy::Disabled,
            max_width: None,
            max_height: None,
            resolution_preset: None,
            quality: None,
            target_bitrate: None,
            video_codec: "h264".to_string(),
            audio_codec: "copy".to_string(),
            container: "mp4".to_string(),
            disable_audio: false,
            keep_original_when_smaller: true,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VideoTranscodeResult {
    pub engine: String,
    pub input_file_id: String,
    pub output_file_id: String,
    pub output_local_path: String,
    pub skipped_reencode: bool,
    pub skip_reason: Option<String>,
    pub output_media_metadata_json: Option<String>,
    pub result_json: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlatformVideoTranscodeRequest {
    pub input_file_id: String,
    pub input_local_path: String,
    pub output_local_path: String,
    pub options: VideoTranscodeOptions,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlatformVideoTranscodeResult {
    pub engine: String,
    pub output_local_path: String,
    pub result_json: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlatformVideoUploadProcessRequest {
    pub task_id: String,
    pub input_file_id: String,
    pub input_local_path: String,
    pub output_video_path: String,
    pub output_cover_path: String,
    pub transcode_options: VideoTranscodeOptions,
    pub cover_options: VideoCoverUploadOptions,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlatformVideoUploadProcessResult {
    pub engine: String,
    pub output_video_path: String,
    pub output_cover_path: String,
    pub video_mime_type: Option<String>,
    pub cover_mime_type: Option<String>,
    pub video_result_json: Option<String>,
    pub cover_result_json: Option<String>,
    pub result_json: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlatformMediaCompositionRequest {
    pub task_id: String,
    pub request_json: String,
    pub output_local_path: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlatformMediaCompositionResult {
    pub engine: String,
    pub output_local_path: String,
    pub mime_type: Option<String>,
    pub result_json: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum VideoProcessingStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VideoProcessingProgress {
    pub phase: String,
    pub status: VideoProcessingStatus,
    pub current: u64,
    pub total: u64,
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait PlatformVideoTranscoder: Send + Sync {
    async fn transcode(
        &self,
        request: PlatformVideoTranscodeRequest,
    ) -> SdkResult<PlatformVideoTranscodeResult>;
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait PlatformMediaProcessor: Send + Sync {
    async fn process_video_upload(
        &self,
        request: PlatformVideoUploadProcessRequest,
    ) -> SdkResult<PlatformVideoUploadProcessResult>;

    /// Encodes explicitly selected streams using the same trusted sandbox destinations.
    async fn transcode_video(
        &self,
        request: PlatformVideoUploadProcessRequest,
    ) -> SdkResult<PlatformVideoUploadProcessResult> {
        self.process_video_upload(request).await
    }

    /// Requests cancellation of a running encoder without waiting for its result callback.
    async fn cancel_media_task(&self, _task_id: &str) -> SdkResult<()> {
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait PlatformMediaCompositionProcessor: Send + Sync {
    /// Opts into the SDK's prepared PNG sequence for scoped WebM application tracks.
    async fn uses_sdk_webm_frames(&self) -> bool {
        false
    }

    async fn compose_media(
        &self,
        request: PlatformMediaCompositionRequest,
    ) -> SdkResult<PlatformMediaCompositionResult>;

    async fn cancel_composition_task(&self, task_id: &str) -> SdkResult<bool>;
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct VideoUploadOptions {
    pub cover: VideoCoverUploadOptions,
    pub video_upload: Option<FileUploadOptions>,
    pub cover_upload: Option<FileUploadOptions>,
    pub transcode: Option<VideoTranscodeOptions>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VideoUploadResult {
    pub video: FileUploadResult,
    pub cover: FileUploadResult,
    pub cover_params_json: String,
    pub variant_param_hash: u64,
    pub source_uuid: String,
    pub transcode: Option<VideoTranscodeResult>,
    pub progress: Vec<VideoProcessingProgress>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, Default)]
pub enum FileLocalCacheSecurityPolicy {
    #[default]
    PlaintextCache,
    EncryptedAtRest {
        temporary_plaintext_ttl_secs: u64,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileAccessOptions {
    pub bucket: Option<String>,
    pub variant: Option<FileVariantSpec>,
    pub force_refresh: bool,
    pub negative_cache_ttl_secs: u64,
    pub chunk_size: Option<u64>,
    pub security_policy: Option<FileLocalCacheSecurityPolicy>,
}

impl Default for FileAccessOptions {
    fn default() -> Self {
        Self {
            bucket: None,
            variant: None,
            force_refresh: false,
            negative_cache_ttl_secs: DEFAULT_NEGATIVE_CACHE_TTL_SECS,
            chunk_size: None,
            security_policy: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UsableFileHandle {
    pub handle_id: String,
    pub file_id: String,
    pub source_file_id: String,
    pub variant_key: String,
    pub local_path: String,
    pub mime_type: Option<String>,
    pub size: u64,
    pub cache_hit: bool,
    pub cache_state: String,
    pub cache_content_state: String,
    pub is_temporary: bool,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, Default)]
pub enum MediaPrepareMode {
    MetadataOnly,
    #[default]
    PrimaryAndCover,
    CoverOnly,
    PrimaryOnly,
    CoverThenPrimary,
    Full,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MediaAccessOptions {
    pub file: FileAccessOptions,
    pub mode: MediaPrepareMode,
    pub cover_file_id: Option<String>,
}

impl Default for MediaAccessOptions {
    fn default() -> Self {
        Self {
            file: FileAccessOptions::default(),
            mode: MediaPrepareMode::PrimaryAndCover,
            cover_file_id: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UsableMediaResource {
    pub primary: Option<UsableFileHandle>,
    pub cover: Option<UsableFileHandle>,
    pub primary_file_id: String,
    pub cover_file_id: Option<String>,
    pub media_metadata_json: Option<String>,
    pub media_relation_json: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FileResourceTaskRequest {
    UploadCachedFile {
        local_file_id: String,
        options: Option<FileUploadOptions>,
        child_transfer_task_id: Option<String>,
    },
    GetOrPrepareFileToPath {
        file_id: String,
        local_path: String,
        child_transfer_task_id: Option<String>,
    },
    PrepareAndUploadCachedFile {
        local_file_id: String,
        upload_options: Option<FileUploadOptions>,
    },
    PrepareAndUploadVideoWithCover {
        video_local_file_id: String,
        cover_local_file_id: String,
        options: VideoUploadOptions,
    },
    PrepareAndUploadVideoExtractingCover {
        video_local_file_id: String,
        options: VideoUploadOptions,
    },
    GetOrPrepareMedia {
        file_id: String,
        options: MediaAccessOptions,
    },
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
struct TemporaryUsableFile {
    local_path: PathBuf,
    expires_at: i64,
}

#[cfg(not(target_arch = "wasm32"))]
fn media_mime_for_extension(extension: &str) -> &'static str {
    match extension {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileCacheCleanupPolicy {
    pub max_size_bytes: u64,
    pub target_size_bytes: u64,
    pub strategy: FileCacheCleanupStrategy,
    pub keep_recent_files: usize,
}

impl Default for FileCacheCleanupPolicy {
    fn default() -> Self {
        Self {
            max_size_bytes: 512 * 1024 * 1024,
            target_size_bytes: 384 * 1024 * 1024,
            strategy: FileCacheCleanupStrategy::LeastRecentlyUsed,
            keep_recent_files: 8,
        }
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum FileCacheCleanupStrategy {
    OldestFirst,
    LargestFirst,
    LeastRecentlyUsed,
    LeastActiveScene,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct FileCacheScopeStats {
    pub file_count: u64,
    pub total_size_bytes: u64,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct FileCacheStatsReport {
    pub total_files: u64,
    pub total_size_bytes: u64,
    pub by_bucket: HashMap<String, FileCacheScopeStats>,
    pub by_domain: HashMap<String, FileCacheScopeStats>,
    pub by_scene: HashMap<String, FileCacheScopeStats>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FileCacheReconcileReport {
    pub removed_missing_index_entries: u64,
    pub removed_orphan_files: u64,
    pub removed_orphan_bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileCacheSearchQuery {
    pub keyword: Option<String>,
    pub bucket: Option<String>,
    pub domain: Option<String>,
    pub scene_key: Option<String>,
    pub mime_prefix: Option<String>,
    pub limit: usize,
}

impl Default for FileCacheSearchQuery {
    fn default() -> Self {
        Self {
            keyword: None,
            bucket: None,
            domain: None,
            scene_key: None,
            mime_prefix: None,
            limit: 100,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileCacheSearchHit {
    pub file_id: String,
    pub bucket: String,
    pub domain: String,
    pub scene_key: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: i64,
    pub updated_at: i64,
    pub local_path: String,
}

pub trait FileSearchProvider: Send + Sync {
    fn search(
        &self,
        query: &FileCacheSearchQuery,
        records: &[FileCacheSearchHit],
    ) -> SdkResult<Vec<FileCacheSearchHit>>;
}

#[async_trait(?Send)]
impl FileTransferExecutor for CoreFileTransferExecutor {
    async fn execute_upload(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.check_control().await?;
        let data = request
            .file_data
            .map(Bytes::from)
            .ok_or_else(|| SdkError::invalid_input("upload task missing file data"))?;
        let total_bytes = data.len() as u64;
        let filename = request
            .filename
            .ok_or_else(|| SdkError::invalid_input("upload task missing filename"))?;
        ctx.update_progress(0, total_bytes).await;
        #[cfg(feature = "im")]
        if let Some(file_id) = self
            .try_execute_protocol_multipart_upload(data.clone(), &filename, total_bytes, &ctx)
            .await?
        {
            ctx.update_progress(total_bytes, total_bytes).await;
            return Ok(Some(file_id));
        }
        #[cfg(not(feature = "im"))]
        {
            self.file_client.ensure_http_file_transport().await?;
        }
        let upload_result = self
            .file_client
            .upload_with_control(data, &filename, None, None, Some(ctx.clone()))
            .await;
        let file_id = match upload_result {
            Ok(file_id) => file_id,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            }) => return Err(crate::SdkError::operation_cancelled()),
            Err(err) => {
                self.mark_queue_upload_session_failed(ctx.task_id(), err.to_string())
                    .await?;
                return Err(err);
            }
        };
        ctx.update_progress(total_bytes, total_bytes).await;
        self.mark_queue_upload_session_completed(ctx.task_id(), &file_id)
            .await?;
        Ok(Some(file_id))
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.check_control().await?;
        let file_id = request
            .file_id
            .ok_or_else(|| SdkError::invalid_input("download task missing file_id"))?;
        ctx.update_progress(0, request.total_bytes).await;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(local_path) = request.local_path {
            self.file_client
                .download_to_path_with_resume(&file_id, &local_path, 1024 * 1024, Some(ctx.clone()))
                .await?;
            return Ok(Some(local_path));
        }
        #[cfg(target_arch = "wasm32")]
        if request.local_path.is_some() {
            return Err(SdkError::invalid_input(
                "local path downloads are not supported on wasm; use in-memory download queue",
            ));
        }
        let bytes = self
            .file_client
            .download_with_control(&file_id, Some(ctx.clone()))
            .await?;
        ctx.update_progress(bytes.len() as u64, bytes.len() as u64)
            .await;
        #[cfg(target_arch = "wasm32")]
        if let Some(cache) = self.wasm_queue_cache.as_ref() {
            let output_path = cache.cache_download(&file_id, &bytes).await;
            if output_path.is_some() {
                return Ok(output_path);
            }
        }
        Ok(None)
    }
}

impl CoreFileTransferExecutor {
    #[cfg(feature = "im")]
    async fn try_execute_protocol_multipart_upload(
        &self,
        file_data: Bytes,
        filename: &str,
        total_bytes: u64,
        ctx: &TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        let Some(protocol_client) = self
            .file_client
            .resolve_protocol_client_for_file_ops()
            .await?
        else {
            return Ok(None);
        };
        let fs_config = protocol_client.get_fs_config().await.map_err(|e| {
            SdkError::file_operation(format!("protocol get_fs_config failed: {}", e))
        })?;
        let multipart_threshold = usize::try_from(fs_config.multipart_threshold)
            .unwrap_or(10 * 1024 * 1024)
            .max(1);
        if file_data.len() <= multipart_threshold {
            return Ok(None);
        }
        if fs_config.storage_mode == FileStorageModeValue::FileStorageModeDirectS3 as i32 {
            if let Some(file_id) = self
                .try_resume_queue_presigned_multipart_upload(
                    &protocol_client,
                    file_data.clone(),
                    total_bytes,
                    ctx,
                )
                .await?
            {
                return Ok(Some(file_id));
            }

            let content_md5 = upload_content_md5(&file_data).await;
            ctx.check_control().await?;
            let client_file_id = self
                .file_client
                .generate_client_file_id(None, None, "default")
                .await?;
            let init = protocol_client
                .presigned_multipart_init(FilePresignedMultipartInitRequest {
                    bucket: "default".to_string(),
                    filename: filename.to_string(),
                    size: total_bytes as i64,
                    md5: Some(content_md5),
                    encrypt_type: None,
                    encryption_key: None,
                    expires_in: None,
                    client_file_id,
                    media_metadata: None,
                    media_relation: None,
                    ..Default::default()
                })
                .await
                .map_err(|e| {
                    SdkError::file_operation(format!(
                        "protocol presigned multipart init failed: {}",
                        e
                    ))
                })?;
            let part_size = usize::try_from(init.part_size)
                .map_err(|_| SdkError::file_operation("presigned multipart part_size overflow"))?;
            if part_size == 0 {
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: init.file_id.clone(),
                        upload_id: init.upload_id.clone(),
                        bucket: "default".to_string(),
                    })
                    .await;
                return Err(SdkError::file_operation(
                    "protocol presigned multipart init returned invalid part_size=0",
                ));
            }
            let part_urls = init
                .part_urls
                .iter()
                .map(|part| (part.part_number, part.upload_url.clone()))
                .collect::<HashMap<_, _>>();
            let mut session = MultipartTransferSession::new_upload(
                ctx.task_id().to_string(),
                init.file_id.clone(),
                init.upload_id.clone(),
                filename.to_string(),
                "default".to_string(),
                total_bytes,
                init.part_size as u64,
            )?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;

            let mut uploaded = 0u64;
            let mut parts = Vec::with_capacity(init.total_parts as usize);
            for (chunk_index, chunk_start) in (0..file_data.len()).step_by(part_size).enumerate() {
                ctx.check_control().await?;
                let chunk_end = std::cmp::min(chunk_start + part_size, file_data.len());
                let chunk = file_data.slice(chunk_start..chunk_end);
                let part_number = (chunk_index + 1) as i32;
                let upload_url = part_urls.get(&part_number).ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "protocol presigned multipart init did not return URL for part {}",
                        part_number
                    ))
                })?;

                session.mark_part_uploading(part_number)?;
                self.multipart_transfer_state_store
                    .save_session(session.clone())
                    .await?;
                let request = self
                    .file_client
                    .client
                    .put(upload_url)
                    .header("Content-Type", "application/octet-stream")
                    .body(chunk.to_vec());
                let interruption_token = ctx.interruption_token();
                let upload_response = tokio::select! {
                    result = request.send() => result,
                    _ = interruption_token.cancelled() => {
                        self.mark_interrupted_queue_multipart_part(&mut session, part_number, ctx)
                            .await?;
                        return Err(crate::SdkError::operation_cancelled());
                    }
                };
                let upload_response = match upload_response {
                    Ok(response) => response,
                    Err(e) => {
                        session.mark_part_failed(part_number, e.to_string())?;
                        session.mark_aborted();
                        let _ = self
                            .multipart_transfer_state_store
                            .save_session(session.clone())
                            .await;
                        let _ = protocol_client
                            .multipart_abort(FileMultipartAbortRequest {
                                file_id: init.file_id.clone(),
                                upload_id: init.upload_id.clone(),
                                bucket: "default".to_string(),
                            })
                            .await;
                        return Err(SdkError::network(e.to_string()));
                    }
                };
                if !upload_response.status().is_success() {
                    let status = upload_response.status();
                    let error_text = upload_response
                        .text()
                        .await
                        .unwrap_or_else(|_| "Unknown error".to_string());
                    session.mark_part_failed(
                        part_number,
                        format!("status {}: {}", status, error_text),
                    )?;
                    session.mark_aborted();
                    let _ = self
                        .multipart_transfer_state_store
                        .save_session(session.clone())
                        .await;
                    let _ = protocol_client
                        .multipart_abort(FileMultipartAbortRequest {
                            file_id: init.file_id.clone(),
                            upload_id: init.upload_id.clone(),
                            bucket: "default".to_string(),
                        })
                        .await;
                    return Err(SdkError::file_operation(format!(
                        "presigned multipart part {} upload failed with status {}: {}",
                        part_number, status, error_text
                    )));
                }

                let etag = upload_response
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.trim_matches('"').to_string())
                    .unwrap_or_default();
                session.mark_part_completed(part_number, Some(etag.clone()))?;
                self.multipart_transfer_state_store
                    .save_session(session.clone())
                    .await?;
                uploaded = uploaded.saturating_add((chunk_end - chunk_start) as u64);
                ctx.update_progress(uploaded.min(total_bytes), total_bytes)
                    .await;
                parts.push(FilePartInfo {
                    part_number,
                    etag,
                    size: Some((chunk_end - chunk_start) as i64),
                });
            }

            let confirm_result = protocol_client
                .confirm_multipart(FileConfirmMultipartRequest {
                    bucket: "default".to_string(),
                    file_id: init.file_id.clone(),
                    upload_id: init.upload_id.clone(),
                    parts,
                    media_metadata: None,
                    media_relation: None,
                })
                .await;
            if let Err(e) = confirm_result {
                session.mark_aborted();
                let _ = self
                    .multipart_transfer_state_store
                    .save_session(session.clone())
                    .await;
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: init.file_id.clone(),
                        upload_id: init.upload_id.clone(),
                        bucket: "default".to_string(),
                    })
                    .await;
                return Err(SdkError::file_operation(format!(
                    "protocol presigned multipart confirm failed: {}",
                    e
                )));
            }
            session.mark_completed();
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            return Ok(Some(session.file_id));
        }

        let content_md5 = upload_content_md5(&file_data).await;
        ctx.check_control().await?;
        let client_file_id = self
            .file_client
            .generate_client_file_id(None, None, "default")
            .await?;
        if let Some(file_id) = self
            .try_resume_queue_protocol_multipart_upload(
                &protocol_client,
                file_data.clone(),
                total_bytes,
                ctx,
            )
            .await?
        {
            return Ok(Some(file_id));
        }

        let init = protocol_client
            .multipart_init(FileMultipartInitRequest {
                bucket: "default".to_string(),
                filename: filename.to_string(),
                size: total_bytes as i64,
                encrypt_type: None,
                md5: Some(content_md5),
                encryption_key: None,
                client_file_id,
                media_metadata: None,
                media_relation: None,
                ..Default::default()
            })
            .await
            .map_err(|e| {
                SdkError::file_operation(format!("protocol multipart init failed: {}", e))
            })?;
        let part_size = usize::try_from(init.part_size)
            .map_err(|_| SdkError::file_operation("protocol multipart part_size overflow"))?;
        if part_size == 0 {
            let _ = protocol_client
                .multipart_abort(FileMultipartAbortRequest {
                    file_id: init.file_id.clone(),
                    upload_id: init.upload_id.clone(),
                    bucket: "default".to_string(),
                })
                .await;
            return Err(SdkError::file_operation(
                "protocol multipart init returned invalid part_size=0",
            ));
        }

        let mut session = MultipartTransferSession::new_upload(
            ctx.task_id().to_string(),
            init.file_id.clone(),
            init.upload_id.clone(),
            filename.to_string(),
            "default".to_string(),
            total_bytes,
            init.part_size as u64,
        )?;
        self.multipart_transfer_state_store
            .save_session(session.clone())
            .await?;

        let mut uploaded = 0u64;
        let mut parts = Vec::with_capacity(init.total_parts as usize);
        for (chunk_index, chunk_start) in (0..file_data.len()).step_by(part_size).enumerate() {
            ctx.check_control().await?;
            let chunk_end = std::cmp::min(chunk_start + part_size, file_data.len());
            let chunk = file_data.slice(chunk_start..chunk_end);
            let part_number = (chunk_index + 1) as i32;

            session.mark_part_uploading(part_number)?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;

            let upload_future =
                protocol_client.multipart_upload_part(FileMultipartUploadPartRequest {
                    file_id: init.file_id.clone(),
                    upload_id: init.upload_id.clone(),
                    part_number,
                    part_data: chunk.to_vec(),
                });
            let interruption_token = ctx.interruption_token();
            let response = tokio::select! {
                result = upload_future => result,
                _ = interruption_token.cancelled() => {
                    self.mark_interrupted_queue_multipart_part(&mut session, part_number, ctx)
                        .await?;
                    return Err(crate::SdkError::operation_cancelled());
                }
            };
            let response = match response {
                Ok(response) => response,
                Err(e) => {
                    session.mark_part_failed(part_number, e.to_string())?;
                    session.mark_aborted();
                    let _ = self
                        .multipart_transfer_state_store
                        .save_session(session.clone())
                        .await;
                    let _ = protocol_client
                        .multipart_abort(FileMultipartAbortRequest {
                            file_id: init.file_id.clone(),
                            upload_id: init.upload_id.clone(),
                            bucket: "default".to_string(),
                        })
                        .await;
                    return Err(SdkError::file_operation(format!(
                        "protocol multipart upload part {} failed: {}",
                        part_number, e
                    )));
                }
            };
            let Some(part) = response.part else {
                session.mark_part_failed(part_number, "empty multipart part".to_string())?;
                session.mark_aborted();
                let _ = self
                    .multipart_transfer_state_store
                    .save_session(session.clone())
                    .await;
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: init.file_id.clone(),
                        upload_id: init.upload_id.clone(),
                        bucket: "default".to_string(),
                    })
                    .await;
                return Err(SdkError::file_operation(format!(
                    "protocol multipart upload part {} returned empty part",
                    part_number
                )));
            };

            session.mark_part_completed(part_number, Some(part.etag.clone()))?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            uploaded = uploaded.saturating_add((chunk_end - chunk_start) as u64);
            ctx.update_progress(uploaded.min(total_bytes), total_bytes)
                .await;
            parts.push(part);
        }

        let complete_result = protocol_client
            .multipart_complete(FileMultipartCompleteRequest {
                file_id: init.file_id.clone(),
                upload_id: init.upload_id.clone(),
                bucket: "default".to_string(),
                parts,
            })
            .await;
        if let Err(e) = complete_result {
            session.mark_aborted();
            let _ = self
                .multipart_transfer_state_store
                .save_session(session.clone())
                .await;
            let _ = protocol_client
                .multipart_abort(FileMultipartAbortRequest {
                    file_id: init.file_id.clone(),
                    upload_id: init.upload_id.clone(),
                    bucket: "default".to_string(),
                })
                .await;
            return Err(SdkError::file_operation(format!(
                "protocol multipart complete failed: {}",
                e
            )));
        }
        session.mark_completed();
        self.multipart_transfer_state_store
            .save_session(session.clone())
            .await?;
        Ok(Some(session.file_id))
    }

    #[cfg(feature = "im")]
    async fn try_resume_queue_presigned_multipart_upload(
        &self,
        protocol_client: &crate::file_protocol_client::FileProtocolClient,
        file_data: Bytes,
        total_bytes: u64,
        ctx: &TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        let Some(mut session) = self
            .multipart_transfer_state_store
            .load_session(ctx.task_id())
            .await?
        else {
            return Ok(None);
        };
        if session.kind != FileTransferKind::Upload
            || session.status != crate::file_transfer::MultipartTransferSessionStatus::Active
            || session.total_bytes != total_bytes
            || session.file_id.starts_with("queued:")
            || session.upload_id == ctx.task_id()
        {
            return Ok(None);
        }

        let missing_part_numbers = session
            .parts
            .iter()
            .filter(|part| part.status != crate::file_transfer::MultipartPartStatus::Completed)
            .map(|part| part.part_number)
            .collect::<Vec<_>>();
        let refreshed_part_urls = if missing_part_numbers.is_empty() {
            HashMap::new()
        } else {
            let response = protocol_client
                .presigned_multipart_refresh(FilePresignedMultipartRefreshRequest {
                    bucket: session.bucket.clone(),
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    part_numbers: missing_part_numbers,
                    expires_in: None,
                })
                .await
                .map_err(|e| {
                    SdkError::file_operation(format!(
                        "protocol presigned queue multipart refresh failed: {}",
                        e
                    ))
                })?;
            response
                .part_urls
                .into_iter()
                .map(|part| (part.part_number, part.upload_url))
                .collect::<HashMap<_, _>>()
        };

        let mut parts = Vec::with_capacity(session.parts.len());
        let mut uploaded = session
            .parts
            .iter()
            .filter(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed)
            .map(|part| part.size)
            .sum::<u64>();
        ctx.update_progress(uploaded.min(total_bytes), total_bytes)
            .await;

        let part_snapshots = session.parts.clone();
        for part_snapshot in part_snapshots {
            let part_number = part_snapshot.part_number;
            if part_snapshot.status == crate::file_transfer::MultipartPartStatus::Completed {
                parts.push(FilePartInfo {
                    part_number,
                    etag: part_snapshot.etag.unwrap_or_default(),
                    size: Some(part_snapshot.size as i64),
                });
                continue;
            }

            ctx.check_control().await?;
            let upload_url = refreshed_part_urls.get(&part_number).ok_or_else(|| {
                SdkError::file_operation(format!(
                    "protocol presigned queue multipart refresh did not return URL for part {}",
                    part_number
                ))
            })?;
            let chunk_start = usize::try_from(part_snapshot.offset).map_err(|_| {
                SdkError::file_operation("queue presigned multipart resume part offset overflow")
            })?;
            let chunk_size = usize::try_from(part_snapshot.size).map_err(|_| {
                SdkError::file_operation("queue presigned multipart resume part size overflow")
            })?;
            let chunk_end = chunk_start.checked_add(chunk_size).ok_or_else(|| {
                SdkError::file_operation("queue presigned multipart resume chunk overflow")
            })?;
            if chunk_end > file_data.len() {
                return Err(SdkError::file_operation(format!(
                    "queue presigned multipart resume part {} exceeds file data length",
                    part_number
                )));
            }
            let chunk = file_data.slice(chunk_start..chunk_end);

            session.mark_part_uploading(part_number)?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            let request = self
                .file_client
                .client
                .put(upload_url)
                .header("Content-Type", "application/octet-stream")
                .body(chunk.to_vec());
            let interruption_token = ctx.interruption_token();
            let upload_response = tokio::select! {
                result = request.send() => result,
                _ = interruption_token.cancelled() => {
                    self.mark_interrupted_queue_multipart_part(&mut session, part_number, ctx)
                        .await?;
                    return Err(crate::SdkError::operation_cancelled());
                }
            };
            let upload_response = match upload_response {
                Ok(response) => response,
                Err(e) => {
                    session.mark_part_failed(part_number, e.to_string())?;
                    session.mark_aborted();
                    let _ = self
                        .multipart_transfer_state_store
                        .save_session(session.clone())
                        .await;
                    let _ = protocol_client
                        .multipart_abort(FileMultipartAbortRequest {
                            file_id: session.file_id.clone(),
                            upload_id: session.upload_id.clone(),
                            bucket: session.bucket.clone(),
                        })
                        .await;
                    return Err(SdkError::network(e.to_string()));
                }
            };
            if !upload_response.status().is_success() {
                let status = upload_response.status();
                let error_text = upload_response
                    .text()
                    .await
                    .unwrap_or_else(|_| "Unknown error".to_string());
                session
                    .mark_part_failed(part_number, format!("status {}: {}", status, error_text))?;
                session.mark_aborted();
                let _ = self
                    .multipart_transfer_state_store
                    .save_session(session.clone())
                    .await;
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: session.file_id.clone(),
                        upload_id: session.upload_id.clone(),
                        bucket: session.bucket.clone(),
                    })
                    .await;
                return Err(SdkError::file_operation(format!(
                    "presigned queue multipart resume part {} upload failed with status {}: {}",
                    part_number, status, error_text
                )));
            }

            let etag = upload_response
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim_matches('"').to_string())
                .unwrap_or_default();
            session.mark_part_completed(part_number, Some(etag.clone()))?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            uploaded = uploaded.saturating_add(part_snapshot.size);
            ctx.update_progress(uploaded.min(total_bytes), total_bytes)
                .await;
            parts.push(FilePartInfo {
                part_number,
                etag,
                size: Some(part_snapshot.size as i64),
            });
        }

        parts.sort_by_key(|part| part.part_number);
        if let Err(e) = protocol_client
            .confirm_multipart(FileConfirmMultipartRequest {
                bucket: session.bucket.clone(),
                file_id: session.file_id.clone(),
                upload_id: session.upload_id.clone(),
                parts,
                media_metadata: None,
                media_relation: None,
            })
            .await
        {
            session.mark_aborted();
            let _ = self
                .multipart_transfer_state_store
                .save_session(session.clone())
                .await;
            let _ = protocol_client
                .multipart_abort(FileMultipartAbortRequest {
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    bucket: session.bucket.clone(),
                })
                .await;
            return Err(SdkError::file_operation(format!(
                "protocol presigned queue multipart resume confirm failed: {}",
                e
            )));
        }

        session.mark_completed();
        self.multipart_transfer_state_store
            .save_session(session.clone())
            .await?;
        Ok(Some(session.file_id))
    }

    #[cfg(feature = "im")]
    async fn try_resume_queue_protocol_multipart_upload(
        &self,
        protocol_client: &crate::file_protocol_client::FileProtocolClient,
        file_data: Bytes,
        total_bytes: u64,
        ctx: &TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        let Some(mut session) = self
            .multipart_transfer_state_store
            .load_session(ctx.task_id())
            .await?
        else {
            return Ok(None);
        };
        if session.kind != FileTransferKind::Upload
            || session.status != crate::file_transfer::MultipartTransferSessionStatus::Active
            || session.total_bytes != total_bytes
            || session.file_id.starts_with("queued:")
            || session.upload_id == ctx.task_id()
        {
            return Ok(None);
        }

        let mut parts = Vec::with_capacity(session.parts.len());
        let mut uploaded = session
            .parts
            .iter()
            .filter(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed)
            .map(|part| part.size)
            .sum::<u64>();
        ctx.update_progress(uploaded.min(total_bytes), total_bytes)
            .await;

        let part_snapshots = session.parts.clone();
        for part_snapshot in part_snapshots {
            let part_number = part_snapshot.part_number;
            if part_snapshot.status == crate::file_transfer::MultipartPartStatus::Completed {
                parts.push(FilePartInfo {
                    part_number,
                    etag: part_snapshot.etag.unwrap_or_default(),
                    size: Some(part_snapshot.size as i64),
                });
                continue;
            }

            ctx.check_control().await?;
            let chunk_start = usize::try_from(part_snapshot.offset).map_err(|_| {
                SdkError::file_operation("queue multipart resume part offset overflow")
            })?;
            let chunk_size = usize::try_from(part_snapshot.size).map_err(|_| {
                SdkError::file_operation("queue multipart resume part size overflow")
            })?;
            let chunk_end = chunk_start
                .checked_add(chunk_size)
                .ok_or_else(|| SdkError::file_operation("queue multipart resume chunk overflow"))?;
            if chunk_end > file_data.len() {
                return Err(SdkError::file_operation(format!(
                    "queue multipart resume part {} exceeds file data length",
                    part_number
                )));
            }
            let chunk = file_data.slice(chunk_start..chunk_end);
            session.mark_part_uploading(part_number)?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;

            let upload_future =
                protocol_client.multipart_upload_part(FileMultipartUploadPartRequest {
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    part_number,
                    part_data: chunk.to_vec(),
                });
            let interruption_token = ctx.interruption_token();
            let response = tokio::select! {
                result = upload_future => result,
                _ = interruption_token.cancelled() => {
                    self.mark_interrupted_queue_multipart_part(&mut session, part_number, ctx)
                        .await?;
                    return Err(crate::SdkError::operation_cancelled());
                }
            };
            let response = match response {
                Ok(response) => response,
                Err(e) => {
                    session.mark_part_failed(part_number, e.to_string())?;
                    session.mark_aborted();
                    let _ = self
                        .multipart_transfer_state_store
                        .save_session(session.clone())
                        .await;
                    let _ = protocol_client
                        .multipart_abort(FileMultipartAbortRequest {
                            file_id: session.file_id.clone(),
                            upload_id: session.upload_id.clone(),
                            bucket: session.bucket.clone(),
                        })
                        .await;
                    return Err(SdkError::file_operation(format!(
                        "protocol multipart resume part {} failed: {}",
                        part_number, e
                    )));
                }
            };
            let Some(part) = response.part else {
                session.mark_part_failed(part_number, "empty multipart part".to_string())?;
                session.mark_aborted();
                let _ = self
                    .multipart_transfer_state_store
                    .save_session(session.clone())
                    .await;
                let _ = protocol_client
                    .multipart_abort(FileMultipartAbortRequest {
                        file_id: session.file_id.clone(),
                        upload_id: session.upload_id.clone(),
                        bucket: session.bucket.clone(),
                    })
                    .await;
                return Err(SdkError::file_operation(format!(
                    "protocol multipart resume part {} returned empty part",
                    part_number
                )));
            };

            session.mark_part_completed(part_number, Some(part.etag.clone()))?;
            self.multipart_transfer_state_store
                .save_session(session.clone())
                .await?;
            uploaded = uploaded.saturating_add(part_snapshot.size);
            ctx.update_progress(uploaded.min(total_bytes), total_bytes)
                .await;
            parts.push(part);
        }

        parts.sort_by_key(|part| part.part_number);
        let complete_result = protocol_client
            .multipart_complete(FileMultipartCompleteRequest {
                file_id: session.file_id.clone(),
                upload_id: session.upload_id.clone(),
                bucket: session.bucket.clone(),
                parts,
            })
            .await;
        if let Err(e) = complete_result {
            session.mark_aborted();
            let _ = self
                .multipart_transfer_state_store
                .save_session(session.clone())
                .await;
            let _ = protocol_client
                .multipart_abort(FileMultipartAbortRequest {
                    file_id: session.file_id.clone(),
                    upload_id: session.upload_id.clone(),
                    bucket: session.bucket.clone(),
                })
                .await;
            return Err(SdkError::file_operation(format!(
                "protocol multipart resume complete failed: {}",
                e
            )));
        }
        session.mark_completed();
        self.multipart_transfer_state_store
            .save_session(session.clone())
            .await?;
        Ok(Some(session.file_id))
    }

    #[cfg(feature = "im")]
    async fn mark_interrupted_queue_multipart_part(
        &self,
        session: &mut MultipartTransferSession,
        part_number: i32,
        ctx: &TransferExecutionContext,
    ) -> SdkResult<()> {
        if ctx.is_cancelled() {
            session.mark_part_cancelled(part_number)?;
            session.mark_cancelled();
        } else {
            session.mark_part_pending(part_number)?;
        }
        self.multipart_transfer_state_store
            .save_session(session.clone())
            .await
    }

    async fn mark_queue_upload_session_completed(
        &self,
        task_id: &str,
        file_id: &str,
    ) -> SdkResult<()> {
        let Some(mut session) = self
            .multipart_transfer_state_store
            .load_session(task_id)
            .await?
        else {
            return Ok(());
        };
        if session.kind != FileTransferKind::Upload
            || session.status != crate::file_transfer::MultipartTransferSessionStatus::Active
        {
            return Ok(());
        }

        session.file_id = file_id.to_string();
        for part in session.parts.clone() {
            session.mark_part_completed(part.part_number, None)?;
        }
        session.mark_completed();
        self.multipart_transfer_state_store
            .save_session(session)
            .await
    }

    async fn mark_queue_upload_session_failed(
        &self,
        task_id: &str,
        error_message: String,
    ) -> SdkResult<()> {
        let Some(mut session) = self
            .multipart_transfer_state_store
            .load_session(task_id)
            .await?
        else {
            return Ok(());
        };
        if session.kind != FileTransferKind::Upload
            || session.status != crate::file_transfer::MultipartTransferSessionStatus::Active
        {
            return Ok(());
        }

        for part in session.parts.clone() {
            session.mark_part_failed(part.part_number, error_message.clone())?;
        }
        session.mark_failed();
        self.multipart_transfer_state_store
            .save_session(session)
            .await
    }
}

#[cfg(target_arch = "wasm32")]
impl WasmQueueDownloadCache {
    fn enabled(&self) -> bool {
        match self.backend {
            WasmCacheIndexBackend::Memory => false,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                {
                    self.indexeddb_blob_store.is_some()
                }
                #[cfg(not(feature = "client-storage-indexeddb"))]
                {
                    false
                }
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                {
                    self.sqlite_storage.is_some()
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    false
                }
            }
        }
    }

    fn registry_key(&self) -> String {
        format!("{}:{}", WASM_MEDIA_CACHE_REGISTRY_KEY, self.app_id.max(0))
    }

    fn meta_key(&self, file_id: &str) -> String {
        format!(
            "{}:{}:{}",
            WASM_MEDIA_CACHE_META_PREFIX,
            self.app_id.max(0),
            file_id
        )
    }

    fn payload_key(&self, file_id: &str) -> String {
        format!(
            "{}:{}:{}",
            WASM_MEDIA_CACHE_PAYLOAD_PREFIX,
            self.app_id.max(0),
            file_id
        )
    }

    async fn store_blob(&self, key: &str, data: &[u8]) -> bool {
        #[cfg(not(any(feature = "client-storage-indexeddb", feature = "sqlite")))]
        let _ = (key, data);
        match self.backend {
            WasmCacheIndexBackend::Memory => false,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                if let Some(store) = self.indexeddb_blob_store.as_ref() {
                    if let Err(err) = store.store_blob(key, data).await {
                        tracing::warn!(
                            "Failed to persist wasm queued download blob '{}': {}",
                            key,
                            err
                        );
                        return false;
                    }
                    return true;
                }
                false
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                if let Some(storage) = self.sqlite_storage.as_ref() {
                    if let Err(err) = storage.store_blob(key, data).await {
                        tracing::warn!(
                            "Failed to persist wasm queued download sqlite blob '{}': {}",
                            key,
                            err
                        );
                        return false;
                    }
                    return true;
                }
                false
            }
        }
    }

    async fn load_blob(&self, key: &str) -> Option<Vec<u8>> {
        #[cfg(not(any(feature = "client-storage-indexeddb", feature = "sqlite")))]
        let _ = key;
        match self.backend {
            WasmCacheIndexBackend::Memory => None,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                if let Some(store) = self.indexeddb_blob_store.as_ref() {
                    return store.load_blob(key).await.ok().flatten();
                }
                None
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                if let Some(storage) = self.sqlite_storage.as_ref() {
                    return storage.load_blob(key).await.ok().flatten();
                }
                None
            }
        }
    }

    async fn track_file_id(&self, file_id: &str) {
        let raw = self.load_blob(&self.registry_key()).await;
        let mut registry = raw
            .as_deref()
            .map(FileManager::decode_wasm_registry)
            .unwrap_or_default();
        if registry.iter().any(|item| item == file_id) {
            return;
        }
        registry.push(file_id.to_string());
        if let Ok(encoded) = serde_json::to_vec(&registry) {
            let _ = self.store_blob(&self.registry_key(), &encoded).await;
        }
    }

    async fn cache_download(&self, file_id: &str, data: &Bytes) -> Option<String> {
        if !self.enabled() {
            return None;
        }

        let now = chrono::Utc::now().timestamp();
        let output_path = format!("wasm://cache/{}", file_id);
        let record = MediaFileCacheRecord {
            file_id: file_id.to_string(),
            server_file_id: Some(file_id.to_string()),
            bucket: "default".to_string(),
            domain: default_file_domain(),
            scene_key: None,
            mime_type: None,
            md5: None,
            encrypt_type: 0,
            encryption_key: None,
            content_type: None,
            file_size: data.len() as i64,
            local_path: output_path.clone(),
            status: "completed".to_string(),
            source: "queued-download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        };
        if let Ok(encoded) = serde_json::to_vec(&record) {
            if !self.store_blob(&self.meta_key(file_id), &encoded).await {
                return None;
            }
            if !self
                .store_blob(&self.payload_key(file_id), data.as_ref())
                .await
            {
                return None;
            }
            self.entries
                .write()
                .await
                .insert(file_id.to_string(), record);
            self.track_file_id(file_id).await;
            Some(output_path)
        } else {
            None
        }
    }
}

/// Example external-style search provider.
///
/// This provider ranks hits where keyword is a prefix of file_id higher than
/// generic contains matching, and then orders by `updated_at` desc.
pub struct PrefixRankSearchProvider;

impl FileSearchProvider for PrefixRankSearchProvider {
    fn search(
        &self,
        query: &FileCacheSearchQuery,
        records: &[FileCacheSearchHit],
    ) -> SdkResult<Vec<FileCacheSearchHit>> {
        let keyword = query
            .keyword
            .as_ref()
            .map(|v| v.to_ascii_lowercase())
            .unwrap_or_default();

        let mut scored: Vec<(i32, FileCacheSearchHit)> = records
            .iter()
            .cloned()
            .filter_map(|hit| {
                if let Some(bucket) = query.bucket.as_ref() {
                    if &hit.bucket != bucket {
                        return None;
                    }
                }
                if let Some(domain) = query.domain.as_ref() {
                    if &hit.domain != domain {
                        return None;
                    }
                }
                if let Some(scene_key) = query.scene_key.as_ref() {
                    if hit.scene_key.as_deref() != Some(scene_key.as_str()) {
                        return None;
                    }
                }
                if let Some(prefix) = query.mime_prefix.as_ref() {
                    if !hit
                        .mime_type
                        .as_ref()
                        .map(|mime| mime.starts_with(prefix))
                        .unwrap_or(false)
                    {
                        return None;
                    }
                }

                if keyword.is_empty() {
                    return Some((0, hit));
                }

                let fid = hit.file_id.to_ascii_lowercase();
                if fid.starts_with(&keyword) {
                    Some((2, hit))
                } else if fid.contains(&keyword) {
                    Some((1, hit))
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|(sa, a), (sb, b)| sb.cmp(sa).then_with(|| b.updated_at.cmp(&a.updated_at)));
        let mut out: Vec<FileCacheSearchHit> = scored.into_iter().map(|(_, hit)| hit).collect();
        out.truncate(query.limit.max(1));
        Ok(out)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeCacheIndexBackend {
    Memory,
    Rusqlite,
    Redb,
}

#[cfg(target_arch = "wasm32")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WasmCacheIndexBackend {
    Memory,
    IndexedDb,
    SqliteWasm,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
struct WasmQueueDownloadCache {
    backend: WasmCacheIndexBackend,
    app_id: i64,
    #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
    indexeddb_blob_store: Option<std::rc::Rc<WasmIndexedDbBlobStore>>,
    #[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
    sqlite_storage: Option<std::rc::Rc<crate::storage_legacy::WasmFileCacheStorage>>,
    entries: Arc<RwLock<HashMap<String, MediaFileCacheRecord>>>,
}

/// Calculates the digest sent to the file service for upload deduplication and confirmation.
#[cfg(feature = "im")]
async fn upload_content_md5(data: &[u8]) -> String {
    #[cfg(not(target_arch = "wasm32"))]
    return format!("{:x}", md5::compute(data));
    #[cfg(target_arch = "wasm32")]
    {
        let mut hash = md5::Context::new();
        for_each_browser_file_chunk(data, |chunk| hash.consume(chunk)).await;
        format!("{:x}", hash.compute())
    }
}

/// Bounds each cooperative work slice and yields a browser task between slices.
#[cfg(all(target_arch = "wasm32", feature = "im"))]
async fn for_each_browser_file_chunk(data: &[u8], mut consume: impl FnMut(&[u8])) {
    const CHUNK_SIZE: usize = 1024 * 1024;
    let mut chunks = data.chunks(CHUNK_SIZE).peekable();
    while let Some(chunk) = chunks.next() {
        consume(chunk);
        if chunks.peek().is_some() {
            crate::time::sleep(std::time::Duration::ZERO).await;
        }
    }
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
struct WasmIndexedDbBlobStore {
    im_storage: IndexedDbClientStorage,
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
impl WasmIndexedDbBlobStore {
    const SESSION_CHUNK_SIZE: usize = 32;
    const BLOB_METADATA_VERSION: u8 = 1;
    // IndexedDbClientStorage serializes session key fields through JS/serde paths.
    // Keep expires_at within JS safe integer range to avoid precision loss.
    const SAFE_EXPIRES_AT: i64 = 9_007_199_254_740_991; // Number.MAX_SAFE_INTEGER

    async fn new(db_name: &str) -> SdkResult<Self> {
        let im_storage = IndexedDbClientStorage::new(db_name).await.map_err(|err| {
            SdkError::file_operation(format!(
                "failed to initialize IndexedDB file cache backend '{}': {}",
                db_name, err
            ))
        })?;
        Ok(Self { im_storage })
    }

    fn stable_session_id(namespace: &str, key: &str) -> i64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in namespace
            .as_bytes()
            .iter()
            .chain(std::iter::once(&b':'))
            .chain(key.as_bytes().iter())
        {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }

        let mut id = (hash & 0x3FFF_FFFF_FFFF_FFFF) as i64;
        if id == 0 {
            id = 1;
        }
        id
    }

    fn metadata_session_id(key: &str) -> i64 {
        Self::stable_session_id("blob_meta", key)
    }

    fn chunk_session_id(key: &str, chunk_index: usize) -> i64 {
        let chunk_key = format!("{key}:{chunk_index}");
        Self::stable_session_id("blob_chunk", &chunk_key)
    }

    /// Calculates the original FNV checksum without occupying one browser task for the entire blob.
    async fn checksum(data: &[u8]) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for_each_browser_file_chunk(data, |chunk| {
            for byte in chunk {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        })
        .await;
        hash
    }

    fn encode_blob_metadata(data_len: usize, chunk_count: usize, checksum: u64) -> ImSessionKey {
        let mut metadata = [0u8; Self::SESSION_CHUNK_SIZE];
        metadata[..8].copy_from_slice(&(data_len as u64).to_le_bytes());
        metadata[8..16].copy_from_slice(&(chunk_count as u64).to_le_bytes());
        metadata[16..24].copy_from_slice(&checksum.to_le_bytes());
        metadata[24] = Self::BLOB_METADATA_VERSION;
        ImSessionKey::new(metadata, Self::SAFE_EXPIRES_AT)
    }

    fn decode_blob_metadata(metadata: &ImSessionKey) -> SdkResult<(usize, usize, u64)> {
        let bytes = &metadata.symmetric_key;
        if bytes[24] != Self::BLOB_METADATA_VERSION {
            return Err(SdkError::file_operation(format!(
                "unsupported IndexedDB blob metadata version: {}",
                bytes[24]
            )));
        }

        let data_len_u64 = u64::from_le_bytes(bytes[..8].try_into().expect("slice is 8 bytes"));
        let chunk_count_u64 =
            u64::from_le_bytes(bytes[8..16].try_into().expect("slice is 8 bytes"));
        let checksum = u64::from_le_bytes(bytes[16..24].try_into().expect("slice is 8 bytes"));

        let data_len = usize::try_from(data_len_u64).map_err(|_| {
            SdkError::file_operation(format!(
                "IndexedDB blob metadata length overflow: {}",
                data_len_u64
            ))
        })?;
        let chunk_count = usize::try_from(chunk_count_u64).map_err(|_| {
            SdkError::file_operation(format!(
                "IndexedDB blob metadata chunk count overflow: {}",
                chunk_count_u64
            ))
        })?;
        Ok((data_len, chunk_count, checksum))
    }

    async fn load_blob_metadata(&self, key: &str) -> SdkResult<Option<(usize, usize, u64)>> {
        let metadata = self
            .im_storage
            .get_session_key(Self::metadata_session_id(key))
            .await
            .map_err(|err| {
                SdkError::file_operation(format!(
                    "failed to load IndexedDB file cache blob metadata '{}': {}",
                    key, err
                ))
            })?;

        match metadata {
            Some(metadata) => Ok(Some(Self::decode_blob_metadata(&metadata)?)),
            None => Ok(None),
        }
    }

    async fn store_blob(&self, key: &str, data: &[u8]) -> SdkResult<()> {
        let previous_chunk_count = self
            .load_blob_metadata(key)
            .await?
            .map(|(_, chunk_count, _)| chunk_count)
            .unwrap_or(0);

        let chunk_count = if data.is_empty() {
            0
        } else {
            (data.len() + Self::SESSION_CHUNK_SIZE - 1) / Self::SESSION_CHUNK_SIZE
        };

        for (chunk_index, chunk) in data.chunks(Self::SESSION_CHUNK_SIZE).enumerate() {
            let mut chunk_data = [0u8; Self::SESSION_CHUNK_SIZE];
            chunk_data[..chunk.len()].copy_from_slice(chunk);
            let chunk_key = ImSessionKey::new(chunk_data, Self::SAFE_EXPIRES_AT);
            self.im_storage
                .store_session_key(Self::chunk_session_id(key, chunk_index), chunk_key)
                .await
                .map_err(|err| {
                    SdkError::file_operation(format!(
                        "failed to store IndexedDB file cache chunk {} for key '{}': {}",
                        chunk_index, key, err
                    ))
                })?;
        }

        let metadata =
            Self::encode_blob_metadata(data.len(), chunk_count, Self::checksum(data).await);
        self.im_storage
            .store_session_key(Self::metadata_session_id(key), metadata)
            .await
            .map_err(|err| {
                SdkError::file_operation(format!(
                    "failed to store IndexedDB file cache metadata for key '{}': {}",
                    key, err
                ))
            })?;

        if previous_chunk_count > chunk_count {
            for chunk_index in chunk_count..previous_chunk_count {
                self.im_storage
                    .delete_session_key(Self::chunk_session_id(key, chunk_index))
                    .await
                    .map_err(|err| {
                        SdkError::file_operation(format!(
                            "failed to delete stale IndexedDB file cache chunk {} for key '{}': {}",
                            chunk_index, key, err
                        ))
                    })?;
            }
        }

        Ok(())
    }

    async fn load_blob(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        let Some((data_len, chunk_count, expected_checksum)) = self.load_blob_metadata(key).await?
        else {
            return Ok(None);
        };

        let mut data = Vec::with_capacity(chunk_count.saturating_mul(Self::SESSION_CHUNK_SIZE));
        for chunk_index in 0..chunk_count {
            let chunk = self
                .im_storage
                .get_session_key(Self::chunk_session_id(key, chunk_index))
                .await
                .map_err(|err| {
                    SdkError::file_operation(format!(
                        "failed to load IndexedDB file cache chunk {} for key '{}': {}",
                        chunk_index, key, err
                    ))
                })?
                .ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "IndexedDB file cache chunk {} missing for key '{}'",
                        chunk_index, key
                    ))
                })?;
            data.extend_from_slice(&chunk.symmetric_key);
        }

        data.truncate(data_len);
        let actual_checksum = Self::checksum(&data).await;
        if actual_checksum != expected_checksum {
            return Err(SdkError::file_operation(format!(
                "IndexedDB file cache checksum mismatch for key '{}': expected {}, actual {}",
                key, expected_checksum, actual_checksum
            )));
        }

        Ok(Some(data))
    }

    async fn delete_blob(&self, key: &str) -> SdkResult<()> {
        if let Some((_, chunk_count, _)) = self.load_blob_metadata(key).await? {
            for chunk_index in 0..chunk_count {
                self.im_storage
                    .delete_session_key(Self::chunk_session_id(key, chunk_index))
                    .await
                    .map_err(|err| {
                        SdkError::file_operation(format!(
                            "failed to delete IndexedDB file cache chunk {} for key '{}': {}",
                            chunk_index, key, err
                        ))
                    })?;
            }
            self.im_storage
                .delete_session_key(Self::metadata_session_id(key))
                .await
                .map_err(|err| {
                    SdkError::file_operation(format!(
                        "failed to delete IndexedDB file cache metadata for key '{}': {}",
                        key, err
                    ))
                })?;
        }

        Ok(())
    }
}

mod manager_cache_access;
mod manager_disk_cache;
mod manager_image_webm;
mod manager_init;
mod manager_media_helpers;
mod manager_media_tasks;
mod manager_multipart;
#[cfg(not(target_arch = "wasm32"))]
mod manager_path_download;
mod manager_prepare_upload;
mod manager_transfers;
mod manager_upload_video;
mod manager_wasm_cache;

#[derive(Debug, Clone)]
struct MediaThumbnailOutput {
    file_id: String,
    local_path: String,
    result_json: String,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(all(test, target_arch = "wasm32", feature = "client-storage-indexeddb"))]
mod wasm_tests;

#[cfg(all(test, target_arch = "wasm32", feature = "sqlite"))]
mod wasm_sqlite_tests;
