//! Data models shared by the native bindings.

use mp_sdk_core as core;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[cfg(feature = "legacy-client")]
mod integrated;
#[cfg(feature = "legacy-client")]
pub use integrated::{SdkClient, SdkConfig};
#[cfg(feature = "im")]
mod messaging;
#[cfg(feature = "im")]
pub(crate) use messaging::CoreUpdateListenerAdapter;
#[cfg(feature = "im")]
pub use messaging::{
    DialogId, DialogPeerType, E2eePrivateStoreBackendType, PeerId, PeerType, SdkUpdateEvent,
    SdkUpdateListener,
};

/// Logging level enumeration
#[derive(Debug, Clone)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Authentication status enumeration
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStatus {
    NotAuthenticated,
    Authenticating,
    Authenticated,
    TokenExpired,
    RefreshingToken,
    AuthenticationFailed,
}

/// File operation status enumeration
#[derive(Debug, Clone)]
pub enum FileOperationStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

/// File transfer task kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTransferKind {
    Upload,
    Download,
}

/// File transfer task status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTransferStatus {
    Pending,
    Running,
    Pausing,
    Paused,
    Cancelling,
    Cancelled,
    Completed,
    Failed,
}

/// File transfer task snapshot.
#[derive(Debug, Clone)]
pub struct FileTransferTask {
    pub task_id: String,
    pub kind: FileTransferKind,
    pub status: FileTransferStatus,
    pub file_id: Option<String>,
    pub filename: Option<String>,
    pub local_path: Option<String>,
    pub bucket: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub error_message: Option<String>,
    pub failure_code: Option<String>,
    pub dedupe_key: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

/// App-queryable file-message send record.
#[derive(Debug, Clone)]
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

/// Result summary for one P2P mailbox pull/persist/ack-delete transaction.
#[cfg(feature = "p2p")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct P2pMailboxSyncSummary {
    pub pulled_count: u64,
    pub acked_count: u64,
    pub deleted_item_ids: Vec<String>,
    pub missing_item_ids: Vec<String>,
}

#[cfg(feature = "p2p")]
impl From<core::p2p::P2pMailboxSyncSummary> for P2pMailboxSyncSummary {
    fn from(summary: core::p2p::P2pMailboxSyncSummary) -> Self {
        Self {
            pulled_count: summary.pulled_count,
            acked_count: summary.acked_count,
            deleted_item_ids: summary.deleted_item_ids,
            missing_item_ids: summary.missing_item_ids,
        }
    }
}

/// Media-processing task status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaTaskStatus {
    Pending,
    Running,
    Cancelled,
    Completed,
    Failed,
}

/// Local media-processing task snapshot.
#[derive(Debug, Clone)]
pub struct MediaTask {
    pub task_id: String,
    pub op: String,
    pub status: MediaTaskStatus,
    pub progress: f32,
    pub input_file_id: Option<String>,
    pub output_file_id: Option<String>,
    pub output_local_path: Option<String>,
    pub result_json: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Storage backend type enumeration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StorageBackendType {
    Memory,
    Sqlite,
    IndexedDb,
}

/// File transport mode enumeration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileTransportMode {
    Auto,
    Http,
    Rpc,
}

/// File-transfer-only connection pool settings exposed to FFI consumers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferConnectionConfig {
    pub max_connections_per_device: u32,
    pub idle_timeout_ms: u64,
    pub request_timeout_ms: u64,
}

impl Default for FileTransferConnectionConfig {
    fn default() -> Self {
        Self {
            max_connections_per_device:
                core::config::DEFAULT_FILE_TRANSFER_MAX_CONNECTIONS_PER_DEVICE as u32,
            idle_timeout_ms: core::config::DEFAULT_FILE_TRANSFER_IDLE_TIMEOUT_MS,
            request_timeout_ms: core::config::DEFAULT_FILE_TRANSFER_REQUEST_TIMEOUT_MS,
        }
    }
}

/// Diagnostic event emitted by a file-transfer-only runtime.
#[cfg(feature = "im")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRuntimeDiagnostic {
    pub connection_id: String,
    pub reason: String,
}

#[cfg(feature = "im")]
impl From<core::FileRuntimeDiagnostic> for FileRuntimeDiagnostic {
    fn from(value: core::FileRuntimeDiagnostic) -> Self {
        Self {
            connection_id: value.connection_id,
            reason: value.reason,
        }
    }
}

/// Authentication token information
#[derive(Debug, Clone)]
pub struct AuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: u64,
    pub token_type: String,
    pub scopes: Option<Vec<String>>,
    pub user_id: Option<String>,
    pub claims: Option<HashMap<String, String>>,
}

/// User session information
#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub user_id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub created_at: u64,
    pub last_accessed: u64,
    pub expires_at: Option<u64>,
    pub device_id: String,
    pub device_name: String,
    pub user_metadata: Option<HashMap<String, String>>,
}

/// File information structure
#[derive(Debug, Clone)]
pub struct FileInfo {
    pub id: String,
    pub filename: String,
    pub original_filename: Option<String>,
    pub size: u64,
    pub mime_type: Option<String>,
    pub checksum: Option<String>,
    pub created_at: u64,
    pub modified_at: Option<u64>,
    pub metadata: Option<HashMap<String, String>>,
    pub is_encrypted: bool,
    pub encryption_key_id: Option<String>,
}

/// File operation information
#[derive(Debug, Clone)]
pub struct FileOperation {
    pub id: String,
    pub file_id: String,
    pub filename: String,
    pub status: FileOperationStatus,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub progress_percentage: f64,
    pub started_at: u64,
    pub completed_at: Option<u64>,
    pub error_message: Option<String>,
    pub is_resumable: bool,
    pub resume_offset: Option<u64>,
}

/// Storage statistics
#[derive(Debug, Clone)]
pub struct StorageStats {
    pub total_size: u64,
    pub used_size: u64,
    pub available_size: u64,
    pub file_count: u32,
    pub message_count: u32,
    pub cache_size: u64,
    pub usage_percentage: f64,
}

/// Network statistics
#[derive(Debug, Clone)]
pub struct NetworkStats {
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub requests_sent: u32,
    pub requests_received: u32,
    pub failed_requests: u32,
    pub average_response_time_ms: f64,
    pub last_activity_at: u64,
}
