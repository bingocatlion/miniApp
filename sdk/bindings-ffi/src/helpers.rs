//! Helper types and utilities for FFI layer
//!
//! This module provides helper types that are exposed through the UniFFI interface.

use crate::error::{convert_result, FfiResult};
use crate::messaging::{
    ffi_storage_layout, ffi_updates_storage_backend, parse_auth_json_token, parse_user_id,
    prepare_ffi_storage_dir, resolve_protocol_ws_url, TextAuthWsRpcTransport,
};
use crate::runtime::InstanceRuntime;
use mp_sdk_core as core;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRuntimeDiagnostic {
    pub connection_id: String,
    pub reason: String,
}

impl From<core::FileRuntimeDiagnostic> for FileRuntimeDiagnostic {
    fn from(value: core::FileRuntimeDiagnostic) -> Self {
        Self {
            connection_id: value.connection_id,
            reason: value.reason,
        }
    }
}

/// Private E2EE runtime storage backend type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum E2eePrivateStoreBackendType {
    Memory,
    Sqlite,
    Redb,
}

/// Peer type for unified messaging peer references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerType {
    User,
    Chat,
    Channel,
}

/// Dialog peer type for composite dialog identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogPeerType {
    User,
    Chat,
    Channel,
    SecretChat,
}

/// Unified peer identifier.
#[derive(Debug, Clone)]
pub struct PeerId {
    pub peer_type: PeerType,
    pub id: i64,
    pub access_hash: i64,
}

impl PeerId {
    pub fn require_channel(&self) -> FfiResult<(i64, i64)> {
        if self.peer_type != PeerType::Channel {
            return Err(crate::error::SdkError::InvalidInput);
        }
        if self.id <= 0 || self.access_hash == 0 {
            return Err(crate::error::SdkError::InvalidInput);
        }
        Ok((self.id, self.access_hash))
    }
}

/// Composite dialog identifier (`app_id:peer_type:peer_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogId {
    pub app_id: i64,
    pub peer_type: DialogPeerType,
    pub peer_id: i64,
}

impl DialogId {
    pub fn to_key(&self) -> String {
        let peer_type = match self.peer_type {
            DialogPeerType::User => "user",
            DialogPeerType::Chat => "chat",
            DialogPeerType::Channel => "channel",
            DialogPeerType::SecretChat => "secret_chat",
        };
        format!("{}:{}:{}", self.app_id, peer_type, self.peer_id)
    }

    pub fn from_key(key: &str) -> FfiResult<Self> {
        let parsed: core::DialogId = key
            .parse()
            .map_err(|_| crate::error::SdkError::InvalidInput)?;
        let peer_type = match parsed.peer_type {
            core::DialogPeerType::User => DialogPeerType::User,
            core::DialogPeerType::Chat => DialogPeerType::Chat,
            core::DialogPeerType::Channel => DialogPeerType::Channel,
            core::DialogPeerType::SecretChat => DialogPeerType::SecretChat,
        };

        Ok(Self {
            app_id: parsed.app_id,
            peer_type,
            peer_id: parsed.peer_id,
        })
    }
}

/// Comprehensive SDK configuration structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkConfig {
    // Core settings
    #[serde(default)]
    pub app_id: i64,
    #[serde(default = "default_invoke_layer")]
    pub invoke_layer: i32,
    pub api_endpoint: String,
    /// Storage **directory** `D` (D-SDK-FFI-01): the SDK keeps `D/messaging_storage.db`,
    /// `D/updates_storage.db` and `D/file_cache/` inside it and creates `D` when missing. A
    /// database file path is rejected with `ConfigurationError` ("storage_path must be a
    /// directory"). Wasm: database name prefix. `None`: CWD-relative defaults.
    pub storage_path: Option<String>,
    pub cache_size_limit: u64,
    pub chunk_size: u32,
    pub enable_auto_retry: bool,

    // Concurrency settings
    pub max_concurrent_uploads: u32,
    pub max_concurrent_downloads: u32,

    // Messaging settings
    pub messaging_server_url: Option<String>,
    pub max_message_history_size: u32,
    pub reconnect_max_attempts: u32,
    pub reconnect_delay_ms: u64,

    // Device and session settings
    pub device_name: String,
    #[serde(default)]
    pub system_version: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    pub device_id: Option<String>,
    pub refresh_before_expiry_secs: i64,

    // Timeout settings
    pub connect_timeout_secs: u64,
    pub request_timeout_secs: u64,
    pub file_operation_timeout_secs: u64,
    pub auth_timeout_secs: u64,
    pub messaging_timeout_secs: u64,

    // Logging and debugging
    pub debug_logging: bool,
    pub enable_metrics: bool,
    pub enable_crash_reporting: bool,

    // Storage settings
    pub preferred_storage_backend: Option<StorageBackendType>,
    pub file_transport_mode: Option<FileTransportMode>,
    #[serde(default)]
    pub file_transfer_connections: FileTransferConnectionConfig,
    pub storage_encryption_key_size: u64,
    pub enable_storage_compression: bool,

    // Network settings
    pub max_retry_attempts: u32,
    pub retry_delay_ms: u64,
    pub enable_network_caching: bool,
    pub network_cache_size_limit: u64,

    // Security settings
    pub verify_ssl_certificates: bool,
    pub trusted_ca_certificates: Option<Vec<String>>,
    pub enable_certificate_pinning: bool,

    // Runtime wiring settings
    #[serde(default = "default_legacy_secret_chat_enabled")]
    pub legacy_secret_chat_enabled: bool,

    #[serde(default = "default_allow_placeholder_rpc_transport")]
    pub allow_placeholder_rpc_transport: bool,
}

fn default_legacy_secret_chat_enabled() -> bool {
    false
}

fn default_allow_placeholder_rpc_transport() -> bool {
    false
}

fn default_invoke_layer() -> i32 {
    core::config::DEFAULT_SDK_INVOKE_LAYER
}

fn map_core_runtime_error(error: core::errors::SdkError) -> crate::error::SdkError {
    crate::error::set_last_error_detail(error.to_string());
    match error.error_type() {
        "NetworkError" => crate::error::SdkError::NetworkError,
        "AuthenticationError" => crate::error::SdkError::AuthenticationError,
        "FileOperationError" => crate::error::SdkError::FileOperationError,
        "InvalidInput" => crate::error::SdkError::InvalidInput,
        "OperationCancelled" => crate::error::SdkError::OperationCancelled,
        "StorageError" => crate::error::SdkError::StorageError,
        "DatabaseError" => crate::error::SdkError::DatabaseError,
        _ => crate::error::SdkError::Internal,
    }
}

impl Default for SdkConfig {
    fn default() -> Self {
        Self {
            app_id: 0,
            invoke_layer: default_invoke_layer(),
            api_endpoint: "https://api.owl.example.com".to_string(),
            storage_path: None,
            cache_size_limit: 100 * 1024 * 1024, // 100MB
            chunk_size: 1024 * 1024,             // 1MB
            enable_auto_retry: true,
            max_concurrent_uploads: 3,
            max_concurrent_downloads: 5,
            messaging_server_url: None,
            max_message_history_size: 1000,
            reconnect_max_attempts: 5,
            reconnect_delay_ms: 5000,
            device_name: "Owl SDK Device".to_string(),
            system_version: None,
            app_version: None,
            device_id: None,
            refresh_before_expiry_secs: 300,
            connect_timeout_secs: 30,
            request_timeout_secs: 60,
            file_operation_timeout_secs: 300,
            auth_timeout_secs: 30,
            messaging_timeout_secs: 30,
            debug_logging: false,
            enable_metrics: false,
            enable_crash_reporting: false,
            preferred_storage_backend: None,
            file_transport_mode: Some(FileTransportMode::Auto),
            file_transfer_connections: FileTransferConnectionConfig::default(),
            storage_encryption_key_size: 256,
            enable_storage_compression: false,
            max_retry_attempts: 3,
            retry_delay_ms: 1000,
            enable_network_caching: true,
            network_cache_size_limit: 50 * 1024 * 1024, // 50MB
            verify_ssl_certificates: true,
            trusted_ca_certificates: None,
            enable_certificate_pinning: false,
            legacy_secret_chat_enabled: default_legacy_secret_chat_enabled(),
            allow_placeholder_rpc_transport: default_allow_placeholder_rpc_transport(),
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

/// SDK lifecycle state for mobile foreground/background coordination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkLifecycleState {
    Active,
    SoftPaused,
    HardPaused,
    Resuming,
    ShuttingDown,
}

impl SdkLifecycleState {
    fn as_str(&self) -> &'static str {
        match self {
            SdkLifecycleState::Active => "active",
            SdkLifecycleState::SoftPaused => "soft_paused",
            SdkLifecycleState::HardPaused => "hard_paused",
            SdkLifecycleState::Resuming => "resuming",
            SdkLifecycleState::ShuttingDown => "shutting_down",
        }
    }
}

#[derive(Debug, Clone)]
struct SdkLifecyclePolicy {
    soft_pause_window_secs: u64,
    auto_hard_pause: bool,
    auto_resume: bool,
}

impl Default for SdkLifecyclePolicy {
    fn default() -> Self {
        Self {
            soft_pause_window_secs: 15,
            auto_hard_pause: true,
            auto_resume: true,
        }
    }
}

/// SDK updates callback payload.
#[derive(Debug, Clone)]
pub struct SdkUpdateEvent {
    pub kind: String,
    pub payload_json: String,
}

/// SDK updates listener for FFI consumers.
pub trait SdkUpdateListener: Send + Sync {
    fn on_update(&self, event: SdkUpdateEvent);
}

fn sdk_update_kind(update: &core::updates::SdkUpdate) -> &'static str {
    match update {
        core::updates::SdkUpdate::NewMessage { .. } => "new_message",
        core::updates::SdkUpdate::MessageEdited { .. } => "message_edited",
        core::updates::SdkUpdate::MessagesDeleted { .. } => "messages_deleted",
        core::updates::SdkUpdate::DialogUpdated { .. } => "dialog_updated",
        core::updates::SdkUpdate::ContactUpdated { .. } => "contact_updated",
        core::updates::SdkUpdate::ChatUpdated { .. } => "chat_updated",
        core::updates::SdkUpdate::UserStatusChanged { .. } => "user_status_changed",
        core::updates::SdkUpdate::UserTyping { .. } => "user_typing",
        core::updates::SdkUpdate::ReadHistoryUpdated { .. } => "read_history_updated",
        core::updates::SdkUpdate::PersistentRequestSuccess { .. } => "persistent_request_success",
        core::updates::SdkUpdate::PersistentRequestFailed { .. } => "persistent_request_failed",
        core::updates::SdkUpdate::MessageSentSuccess { .. } => "message_sent_success",
        core::updates::SdkUpdate::MessageSentFailed { .. } => "message_sent_failed",
        core::updates::SdkUpdate::DatabaseRebuilt => "database_rebuilt",
        core::updates::SdkUpdate::HistoryInvalidated { .. } => "history_invalidated",
        core::updates::SdkUpdate::EncryptedSessionGap { .. } => "encrypted_session_gap",
        core::updates::SdkUpdate::SyncCompleted { .. } => "sync_completed",
        core::updates::SdkUpdate::SyncProgress { .. } => "sync_progress",
        core::updates::SdkUpdate::SyncError { .. } => "sync_error",
        core::updates::SdkUpdate::ConnectionStateChanged { .. } => "connection_state_changed",
        core::updates::SdkUpdate::SdkReady => "sdk_ready",
    }
}

fn sdk_update_payload_json(update: &core::updates::SdkUpdate) -> String {
    let payload = match update {
        core::updates::SdkUpdate::NewMessage { message } => serde_json::json!({
            "kind": "new_message",
            "message": message,
        }),
        core::updates::SdkUpdate::MessageEdited { message } => serde_json::json!({
            "kind": "message_edited",
            "message": message,
        }),
        core::updates::SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids,
        } => serde_json::json!({
            "kind": "messages_deleted",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "message_ids": message_ids,
        }),
        core::updates::SdkUpdate::DialogUpdated { dialog } => serde_json::json!({
            "kind": "dialog_updated",
            "dialog": dialog,
        }),
        core::updates::SdkUpdate::ContactUpdated { contact } => serde_json::json!({
            "kind": "contact_updated",
            "contact": contact,
        }),
        core::updates::SdkUpdate::ChatUpdated { chat } => serde_json::json!({
            "kind": "chat_updated",
            "chat": chat,
        }),
        core::updates::SdkUpdate::UserStatusChanged { user_id, status } => serde_json::json!({
            "kind": "user_status_changed",
            "user_id": user_id,
            "status": status,
        }),
        core::updates::SdkUpdate::UserTyping {
            peer_type,
            peer_id,
            user_id,
        } => serde_json::json!({
            "kind": "user_typing",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "user_id": user_id,
        }),
        core::updates::SdkUpdate::ReadHistoryUpdated {
            peer_type,
            peer_id,
            max_id,
            is_outbox,
        } => serde_json::json!({
            "kind": "read_history_updated",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "max_id": max_id,
            "is_outbox": is_outbox,
        }),
        core::updates::SdkUpdate::PersistentRequestSuccess {
            local_request_id,
            method_id,
            response_data,
        } => serde_json::json!({
            "kind": "persistent_request_success",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "response_data_len": response_data.len(),
        }),
        core::updates::SdkUpdate::PersistentRequestFailed {
            local_request_id,
            method_id,
            error,
            retry_count,
        } => serde_json::json!({
            "kind": "persistent_request_failed",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "error": error,
            "retry_count": retry_count,
        }),
        core::updates::SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id,
            server_message,
        } => serde_json::json!({
            "kind": "message_sent_success",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "server_message": server_message,
        }),
        core::updates::SdkUpdate::MessageSentFailed {
            local_request_id,
            local_message_id,
            error,
        } => serde_json::json!({
            "kind": "message_sent_failed",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "error": error,
        }),
        core::updates::SdkUpdate::DatabaseRebuilt => serde_json::json!({
            "kind": "database_rebuilt",
        }),
        core::updates::SdkUpdate::HistoryInvalidated {
            peer_type,
            peer_id,
            min_id,
            max_id,
            reason,
        } => serde_json::json!({
            "kind": "history_invalidated",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "min_id": min_id,
            "max_id": max_id,
            "reason": reason,
        }),
        core::updates::SdkUpdate::EncryptedSessionGap {
            chat_id,
            from_qts,
            to_qts,
            reason,
        } => serde_json::json!({
            "kind": "encrypted_session_gap",
            "chat_id": chat_id,
            "from_qts": from_qts,
            "to_qts": to_qts,
            "reason": reason,
        }),
        core::updates::SdkUpdate::SyncCompleted { updates_applied } => serde_json::json!({
            "kind": "sync_completed",
            "updates_applied": updates_applied,
        }),
        core::updates::SdkUpdate::SyncProgress { current, total } => serde_json::json!({
            "kind": "sync_progress",
            "current": current,
            "total": total,
        }),
        core::updates::SdkUpdate::SyncError { reason, fatal } => reason.event_payload(*fatal),
        core::updates::SdkUpdate::ConnectionStateChanged { state } => serde_json::json!({
            "kind": "connection_state_changed",
            "state": state,
        }),
        core::updates::SdkUpdate::SdkReady => serde_json::json!({
            "kind": "sdk_ready",
        }),
    };
    payload.to_string()
}

pub(crate) struct CoreUpdateListenerAdapter {
    listener: Arc<dyn SdkUpdateListener>,
    callback_dispatch_enabled: Arc<AtomicBool>,
}

impl std::fmt::Debug for CoreUpdateListenerAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreUpdateListenerAdapter").finish()
    }
}

impl CoreUpdateListenerAdapter {
    pub(crate) fn new(
        listener: Arc<dyn SdkUpdateListener>,
        callback_dispatch_enabled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            listener,
            callback_dispatch_enabled,
        }
    }
}

impl core::updates::UpdateListener for CoreUpdateListenerAdapter {
    fn on_update(&self, update: core::updates::SdkUpdate) {
        if !self.callback_dispatch_enabled.load(Ordering::Relaxed) {
            return;
        }
        self.listener.on_update(SdkUpdateEvent {
            kind: sdk_update_kind(&update).to_string(),
            payload_json: sdk_update_payload_json(&update),
        });
    }
}

#[derive(Debug, Clone, Default)]
struct SdkNetworkState {
    bytes_sent: u64,
    bytes_received: u64,
    requests_sent: u32,
    requests_received: u32,
    failed_requests: u32,
    total_response_time_ms: f64,
    response_samples: u32,
    last_activity_at: u64,
}

impl SdkNetworkState {
    fn record_request(
        &mut self,
        bytes_sent: u64,
        bytes_received: u64,
        response_time_ms: f64,
        success: bool,
    ) {
        self.bytes_sent = self.bytes_sent.saturating_add(bytes_sent);
        self.bytes_received = self.bytes_received.saturating_add(bytes_received);
        self.requests_sent = self.requests_sent.saturating_add(1);
        if success {
            self.requests_received = self.requests_received.saturating_add(1);
        } else {
            self.failed_requests = self.failed_requests.saturating_add(1);
        }
        self.total_response_time_ms += response_time_ms.max(0.0);
        self.response_samples = self.response_samples.saturating_add(1);
        self.last_activity_at = now_ms();
    }

    fn snapshot(&self) -> NetworkStats {
        let average_response_time_ms = if self.response_samples == 0 {
            0.0
        } else {
            self.total_response_time_ms / self.response_samples as f64
        };
        NetworkStats {
            bytes_sent: self.bytes_sent,
            bytes_received: self.bytes_received,
            requests_sent: self.requests_sent,
            requests_received: self.requests_received,
            failed_requests: self.failed_requests,
            average_response_time_ms,
            last_activity_at: self.last_activity_at,
        }
    }
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_u32(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok()
}

fn parse_u64(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

fn parse_i64(value: &str) -> Option<i64> {
    value.trim().parse::<i64>().ok()
}

fn path_usage_bytes(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    if path.is_file() {
        return fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    }

    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            total = total.saturating_add(path_usage_bytes(&entry.path()));
        }
    }
    total
}

fn path_file_count(path: &Path) -> u32 {
    if !path.exists() {
        return 0;
    }
    if path.is_file() {
        return 1;
    }

    let mut total = 0u32;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            total = total.saturating_add(path_file_count(&entry.path()));
        }
    }
    total
}

/// SDK-owned entries of the configured storage directory (`messaging_storage.db*`,
/// `updates_storage.db*`, `file_cache/`); empty when `storage_path` is unset, `":memory:"` or not
/// a valid directory. Host files that share the directory are never included (D-SDK-FFI-01).
fn sdk_owned_storage_entries(storage_path: Option<&str>) -> Vec<std::path::PathBuf> {
    ffi_storage_layout(storage_path)
        .map(|layout| layout.sdk_owned_entries())
        .unwrap_or_default()
}

fn remove_storage_path(path: &Path) -> FfiResult<()> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_file() {
        fs::remove_file(path).map_err(|_| crate::error::SdkError::FileOperationError)
    } else {
        fs::remove_dir_all(path).map_err(|_| crate::error::SdkError::FileOperationError)
    }
}

fn apply_config_updates(
    config: &mut SdkConfig,
    updates: &HashMap<String, String>,
) -> FfiResult<bool> {
    let mut changed = false;
    for (key, value) in updates {
        match key.as_str() {
            "app_id" => {
                let parsed = parse_i64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed < 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.app_id != parsed {
                    config.app_id = parsed;
                    changed = true;
                }
            }
            "api_endpoint" => {
                let normalized = value.trim().to_string();
                if normalized.is_empty() {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.api_endpoint != normalized {
                    config.api_endpoint = normalized;
                    changed = true;
                }
            }
            "storage_path" => {
                let normalized = value.trim().to_string();
                let next = if normalized.is_empty() {
                    None
                } else {
                    Some(normalized)
                };
                if config.storage_path != next {
                    config.storage_path = next;
                    changed = true;
                }
            }
            "cache_size_limit" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.cache_size_limit != parsed {
                    config.cache_size_limit = parsed;
                    changed = true;
                }
            }
            "chunk_size" => {
                let parsed = parse_u32(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.chunk_size != parsed {
                    config.chunk_size = parsed;
                    changed = true;
                }
            }
            "enable_auto_retry" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.enable_auto_retry != parsed {
                    config.enable_auto_retry = parsed;
                    changed = true;
                }
            }
            "max_retry_attempts" => {
                let parsed = parse_u32(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.max_retry_attempts != parsed {
                    config.max_retry_attempts = parsed;
                    changed = true;
                }
            }
            "retry_delay_ms" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.retry_delay_ms != parsed {
                    config.retry_delay_ms = parsed;
                    changed = true;
                }
            }
            "connect_timeout_secs" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.connect_timeout_secs != parsed {
                    config.connect_timeout_secs = parsed;
                    changed = true;
                }
            }
            "request_timeout_secs" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.request_timeout_secs != parsed {
                    config.request_timeout_secs = parsed;
                    changed = true;
                }
            }
            "file_operation_timeout_secs" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.file_operation_timeout_secs != parsed {
                    config.file_operation_timeout_secs = parsed;
                    changed = true;
                }
            }
            "auth_timeout_secs" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.auth_timeout_secs != parsed {
                    config.auth_timeout_secs = parsed;
                    changed = true;
                }
            }
            "messaging_timeout_secs" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed == 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.messaging_timeout_secs != parsed {
                    config.messaging_timeout_secs = parsed;
                    changed = true;
                }
            }
            "refresh_before_expiry_secs" => {
                let parsed = parse_i64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if parsed < 0 {
                    return Err(crate::error::SdkError::InvalidInput);
                }
                if config.refresh_before_expiry_secs != parsed {
                    config.refresh_before_expiry_secs = parsed;
                    changed = true;
                }
            }
            "debug_logging" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.debug_logging != parsed {
                    config.debug_logging = parsed;
                    changed = true;
                }
            }
            "enable_network_caching" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.enable_network_caching != parsed {
                    config.enable_network_caching = parsed;
                    changed = true;
                }
            }
            "network_cache_size_limit" => {
                let parsed = parse_u64(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.network_cache_size_limit != parsed {
                    config.network_cache_size_limit = parsed;
                    changed = true;
                }
            }
            "verify_ssl_certificates" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.verify_ssl_certificates != parsed {
                    config.verify_ssl_certificates = parsed;
                    changed = true;
                }
            }
            "enable_certificate_pinning" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.enable_certificate_pinning != parsed {
                    config.enable_certificate_pinning = parsed;
                    changed = true;
                }
            }
            "file_transport_mode" => {
                let parsed = match value.trim().to_ascii_lowercase().as_str() {
                    "auto" => FileTransportMode::Auto,
                    "http" => FileTransportMode::Http,
                    "rpc" => FileTransportMode::Rpc,
                    _ => return Err(crate::error::SdkError::InvalidInput),
                };
                if config
                    .file_transport_mode
                    .as_ref()
                    .map(|mode| std::mem::discriminant(mode))
                    != Some(std::mem::discriminant(&parsed))
                {
                    config.file_transport_mode = Some(parsed);
                    changed = true;
                }
            }
            "allow_placeholder_rpc_transport" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.allow_placeholder_rpc_transport != parsed {
                    config.allow_placeholder_rpc_transport = parsed;
                    changed = true;
                }
            }
            "legacy_secret_chat_enabled" => {
                let parsed = parse_bool(value).ok_or(crate::error::SdkError::InvalidInput)?;
                if config.legacy_secret_chat_enabled != parsed {
                    config.legacy_secret_chat_enabled = parsed;
                    changed = true;
                }
            }
            _ => {}
        }
    }
    Ok(changed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SdkBackupPayload {
    version: u32,
    exported_at: u64,
    config: SdkConfig,
    enabled_features: Vec<String>,
    event_subscriptions: HashMap<String, Vec<String>>,
}

fn device_metadata_from_ffi_config(config: &SdkConfig) -> core::SdkDeviceMetadata {
    let mut device = core::SdkDeviceMetadata::default();
    let mut parts = config
        .device_name
        .split('|')
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if let Some(device_model) = parts.next() {
        device.device_model = device_model.to_string();
    } else {
        device.device_model = config.device_name.clone();
    }

    for part in parts {
        let lower = part.to_ascii_lowercase();
        if lower.starts_with("android ") || lower.starts_with("ios ") {
            device.system_version = part.to_string();
        } else if let Some(app_version) = lower
            .strip_prefix("app ")
            .and_then(|_| part.get(4..))
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            device.app_version = app_version.to_string();
        }
    }

    if let Some(system_version) = config
        .system_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        device.system_version = system_version.to_string();
    }

    if let Some(app_version) = config
        .app_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        device.app_version = app_version.to_string();
    }

    device.platform = if cfg!(target_os = "android") {
        "android".to_string()
    } else if cfg!(target_os = "ios") {
        "ios".to_string()
    } else if cfg!(target_arch = "wasm32") {
        "wasm".to_string()
    } else {
        std::env::consts::OS.to_string()
    };
    device
}

impl From<SdkConfig> for core::SdkConfig {
    /// Converts the FFI config. `storage_path` is a directory `D` (D-SDK-FFI-01): the SQLite
    /// backend uses `D/messaging_storage.db` and `D/updates_storage.db` (wasm: name prefix `P`,
    /// `P` and `P_updates`). An invalid `storage_path` is passed through unchanged so core
    /// `initialize()` reports "storage_path must be a directory".
    fn from(config: SdkConfig) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let storage_layout = ffi_storage_layout(config.storage_path.as_deref());
        #[cfg(target_arch = "wasm32")]
        let wasm_prefix = config
            .storage_path
            .as_deref()
            .map(str::trim)
            .filter(|prefix| !prefix.is_empty())
            .map(str::to_string);
        let storage_backend = match config.preferred_storage_backend.as_ref() {
            Some(StorageBackendType::Memory) => Some(core::StorageBackend::Memory),
            Some(StorageBackendType::Sqlite) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let path = storage_layout
                        .as_ref()
                        .map(|layout| layout.messaging_db_path())
                        .unwrap_or_else(|| "./messaging_storage.db".to_string());
                    Some(core::StorageBackend::Rusqlite { path })
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let database_name = wasm_prefix
                        .clone()
                        .unwrap_or_else(|| "mp_messaging".to_string());
                    Some(core::StorageBackend::SqliteWasm { database_name })
                }
            }
            Some(StorageBackendType::IndexedDb) => {
                #[cfg(target_arch = "wasm32")]
                {
                    let database_name = wasm_prefix
                        .clone()
                        .unwrap_or_else(|| "mp_messaging".to_string());
                    Some(core::StorageBackend::IndexedDb { database_name })
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    None
                }
            }
            None => None,
        };
        let updates_storage_backend = match config.preferred_storage_backend.as_ref() {
            Some(StorageBackendType::Memory) => Some(core::updates::UpdatesStorageBackend::Memory),
            Some(StorageBackendType::Sqlite) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let path = storage_layout
                        .as_ref()
                        .map(|layout| layout.updates_db_path())
                        .unwrap_or_else(|| "./updates_storage.db".to_string());
                    Some(core::updates::UpdatesStorageBackend::Rusqlite { path })
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let database_name = wasm_prefix
                        .as_deref()
                        .map(|prefix| core::storage_layout::wasm_store_name(prefix, "updates"))
                        .unwrap_or_else(|| "mp_updates".to_string());
                    Some(core::updates::UpdatesStorageBackend::SqliteWasm { database_name })
                }
            }
            Some(StorageBackendType::IndexedDb) => {
                #[cfg(target_arch = "wasm32")]
                {
                    let database_name = wasm_prefix
                        .as_deref()
                        .map(|prefix| core::storage_layout::wasm_store_name(prefix, "updates"))
                        .unwrap_or_else(|| "mp_updates".to_string());
                    Some(core::updates::UpdatesStorageBackend::IndexedDb { database_name })
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    None
                }
            }
            None => None,
        };

        let device = device_metadata_from_ffi_config(&config);

        core::SdkConfig {
            app_id: config.app_id,
            invoke_layer: config.invoke_layer,
            device,
            api_endpoint: config.api_endpoint,
            storage_path: config.storage_path,
            cache_size_limit: config.cache_size_limit,
            chunk_size: config.chunk_size,
            enable_auto_retry: config.enable_auto_retry,
            logging: core::config::LoggingConfig {
                level: if config.debug_logging {
                    "debug".to_string()
                } else {
                    "info".to_string()
                },
                enable_file_logging: false,
                log_file_path: None,
                enable_json_format: false,
            },
            timeouts: core::config::TimeoutConfig {
                connect_timeout_secs: config.connect_timeout_secs,
                request_timeout_secs: config.request_timeout_secs,
                file_operation_timeout_secs: config.file_operation_timeout_secs,
            },
            updates: None,
            storage_backend,
            updates_storage_backend,
            #[cfg(feature = "p2p")]
            p2p: Some(core::p2p::P2pConfig::enabled()),
            file_transport_mode: match config.file_transport_mode {
                Some(FileTransportMode::Auto) | None => core::config::FileTransportMode::Auto,
                Some(FileTransportMode::Http) => core::config::FileTransportMode::Http,
                Some(FileTransportMode::Rpc) => core::config::FileTransportMode::Rpc,
            },
            file_transfer_connections: core::config::FileTransferConnectionConfig {
                max_connections_per_device: config
                    .file_transfer_connections
                    .max_connections_per_device
                    .max(1) as usize,
                idle_timeout_ms: config.file_transfer_connections.idle_timeout_ms.max(1),
                request_timeout_ms: config.file_transfer_connections.request_timeout_ms.max(1),
            },
            legacy_secret_chat_enabled: config.legacy_secret_chat_enabled,
            allow_placeholder_rpc_transport: config.allow_placeholder_rpc_transport,
        }
    }
}

/// Main SDK client wrapper
#[derive(Clone, Debug)]
pub struct SdkClient {
    runtime: InstanceRuntime,
    inner: Arc<RwLock<Option<core::SdkClient>>>,
    config: Arc<RwLock<SdkConfig>>,
    initialized: Arc<RwLock<bool>>,
    initialized_at: Arc<RwLock<Option<u64>>>,
    enabled_features: Arc<RwLock<HashSet<String>>>,
    event_subscriptions: Arc<RwLock<HashMap<String, HashSet<String>>>>,
    network_state: Arc<RwLock<SdkNetworkState>>,
    update_listener: Arc<RwLock<Option<Arc<CoreUpdateListenerAdapter>>>>,
    lifecycle_state: Arc<RwLock<SdkLifecycleState>>,
    lifecycle_policy: Arc<RwLock<SdkLifecyclePolicy>>,
    lifecycle_operation: Arc<Mutex<()>>,
    hard_pause_task: Arc<RwLock<Option<tokio::task::JoinHandle<()>>>>,
    callback_dispatch_enabled: Arc<AtomicBool>,
}

impl SdkClient {
    /// Returns the executor used by this instance.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Create a new SDK client
    pub fn new(config: SdkConfig) -> Self {
        let default_features = [
            "authentication".to_string(),
            "file_management".to_string(),
            "messaging".to_string(),
            "storage".to_string(),
        ]
        .into_iter()
        .collect();
        Self {
            runtime: InstanceRuntime::default(),
            inner: Arc::new(RwLock::new(None)),
            config: Arc::new(RwLock::new(config)),
            initialized: Arc::new(RwLock::new(false)),
            initialized_at: Arc::new(RwLock::new(None)),
            enabled_features: Arc::new(RwLock::new(default_features)),
            event_subscriptions: Arc::new(RwLock::new(HashMap::new())),
            network_state: Arc::new(RwLock::new(SdkNetworkState::default())),
            update_listener: Arc::new(RwLock::new(None)),
            lifecycle_state: Arc::new(RwLock::new(SdkLifecycleState::Active)),
            lifecycle_policy: Arc::new(RwLock::new(SdkLifecyclePolicy::default())),
            lifecycle_operation: Arc::new(Mutex::new(())),
            hard_pause_task: Arc::new(RwLock::new(None)),
            callback_dispatch_enabled: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Checks whether the current lifecycle allows application operations.
    async fn check_operation_allowed(&self) -> FfiResult<()> {
        match *self.lifecycle_state.read().await {
            SdkLifecycleState::Active => Ok(()),
            SdkLifecycleState::SoftPaused
            | SdkLifecycleState::HardPaused
            | SdkLifecycleState::Resuming
            | SdkLifecycleState::ShuttingDown => Err(crate::error::SdkError::OperationCancelled),
        }
    }

    async fn hard_pause_shutdown_core(
        inner: Arc<RwLock<Option<core::SdkClient>>>,
        initialized: Arc<RwLock<bool>>,
        initialized_at: Arc<RwLock<Option<u64>>>,
        network_state: Arc<RwLock<SdkNetworkState>>,
        update_listener: Arc<RwLock<Option<Arc<CoreUpdateListenerAdapter>>>>,
    ) -> Result<(), core::SdkError> {
        let request_start = std::time::Instant::now();
        let mut inner_guard = inner.write().await;
        let client = inner_guard.take();
        if let (Some(client), Some(listener)) =
            (client.as_ref(), update_listener.read().await.as_ref())
        {
            let listener: Arc<dyn core::updates::UpdateListener> = listener.clone();
            if let Err(error) = client.unregister_update_listener(&listener) {
                tracing::debug!(%error, "SDK update listener was unavailable during teardown");
            }
        }
        *initialized.write().await = false;
        *initialized_at.write().await = None;
        drop(inner_guard);
        let result = if let Some(mut client) = client {
            client.shutdown().await
        } else {
            Ok(())
        };

        let mut net = network_state.write().await;
        net.record_request(
            0,
            0,
            request_start.elapsed().as_secs_f64() * 1000.0,
            result.is_ok(),
        );
        result
    }

    /// Runs a lifecycle transition to completion without overlapping another transition.
    async fn run_lifecycle_change<F, Job>(&self, change: F) -> FfiResult<()>
    where
        F: FnOnce(SdkClient) -> Job + Send + 'static,
        Job: std::future::Future<Output = Result<(), core::SdkError>> + Send,
    {
        let client = self.clone();
        let result = self
            .runtime
            .run_to_completion(async move {
                let _operation = client.lifecycle_operation.clone().lock_owned().await;
                change(client).await
            })
            .await?;
        convert_result(result)
    }

    /// Initializes the SDK on the instance runtime.
    pub async fn initialize(&self) -> FfiResult<()> {
        self.run_lifecycle_change(|client| async move { client.initialize_core().await })
            .await
    }

    /// Starts the core while the lifecycle operation is held.
    async fn initialize_core(&self) -> Result<(), core::SdkError> {
        let config_snapshot = self.config.read().await.clone();
        let core_config = core::SdkConfig::from(config_snapshot);
        let request_start = std::time::Instant::now();
        let mut client = core::SdkClient::new(core_config).await?;
        client.initialize().await?;

        let mut inner = self.inner.write().await;
        if let Some(listener) = self.update_listener.read().await.as_ref() {
            client.register_update_listener(listener.clone())?;
        }
        *self.initialized.write().await = true;
        *self.initialized_at.write().await = Some(now_ms());
        self.network_state.write().await.record_request(
            0,
            0,
            request_start.elapsed().as_secs_f64() * 1000.0,
            true,
        );
        *inner = Some(client);
        drop(inner);

        self.cancel_hard_pause().await;
        self.callback_dispatch_enabled
            .store(true, Ordering::Relaxed);
        *self.lifecycle_state.write().await = SdkLifecycleState::Active;
        Ok(())
    }

    /// Applies additional options before starting the SDK.
    pub async fn initialize_with_options(
        &self,
        options: Option<HashMap<String, String>>,
    ) -> FfiResult<()> {
        self.run_lifecycle_change(move |client| async move {
            if let Some(options) = options {
                let mut config = client.config.write().await;
                let mut updated = config.clone();
                apply_config_updates(&mut updated, &options)?;
                *config = updated;
            }
            client.initialize_core().await
        })
        .await
    }

    /// Sets or clears the SDK updates listener.
    pub async fn set_update_listener(
        &self,
        listener: Option<Arc<dyn SdkUpdateListener>>,
    ) -> FfiResult<()> {
        let inner = self.inner.read().await;
        let mut current = self.update_listener.write().await;
        let Some(client) = inner.as_ref() else {
            if listener.is_none() {
                *current = None;
                return Ok(());
            }
            return Err(crate::error::SdkError::NotInitialized);
        };

        if let Some(existing) = current.as_ref() {
            let existing: Arc<dyn core::updates::UpdateListener> = existing.clone();
            client.unregister_update_listener(&existing)?;
            *current = None;
        }

        if let Some(listener) = listener {
            let adapter = Arc::new(CoreUpdateListenerAdapter::new(
                listener,
                self.callback_dispatch_enabled.clone(),
            ));
            client.register_update_listener(adapter.clone())?;
            *current = Some(adapter);
        }
        Ok(())
    }

    /// Return all pending requests as JSON array string.
    pub async fn get_pending_requests_json(&self) -> FfiResult<String> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.get_pending_requests().await
            })
            .await?;
        serde_json::to_string(&convert_result(result)?)
            .map_err(|_| crate::error::SdkError::SerializationError)
    }

    /// Pull P2P mailbox envelopes, persist them locally, then ack-delete server mailbox rows.
    #[cfg(feature = "p2p")]
    pub async fn sync_p2p_mailbox_once(
        &self,
        account_id: i64,
        device_id: i64,
        limit: i32,
        now_ms: u64,
    ) -> FfiResult<P2pMailboxSyncSummary> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_local(move || async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                Ok(client
                    .sdk_api()?
                    .sync_p2p_mailbox_once(account_id, device_id, limit, now_ms)
                    .await)
            })
            .await?;
        convert_result(result)?
            .map(P2pMailboxSyncSummary::from)
            .map_err(map_core_runtime_error)
    }

    /// Trigger one updates.getDifference synchronization cycle through the core SDK runtime.
    pub async fn trigger_updates_sync_once(&self) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_local(move || async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                Ok(client.sdk_api()?.trigger_updates_sync_once().await)
            })
            .await?;
        convert_result(result)?.map_err(map_core_runtime_error)
    }

    /// Return SDK E2EE/QTS sync metrics from the core updates runtime.
    pub async fn get_e2ee_metrics_snapshot(
        &self,
    ) -> FfiResult<core::sdk_api::SdkE2eeMetricsSnapshot> {
        self.check_operation_allowed().await?;
        let inner = self.inner.read().await;
        let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
        Ok(client.sdk_api()?.e2ee_metrics_snapshot())
    }

    /// Get pending request count.
    pub async fn pending_request_count(&self) -> FfiResult<u64> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.pending_request_count().await
            })
            .await?;
        convert_result(result)
    }

    /// Retry all failed requests.
    pub async fn retry_all_failed_requests(&self) -> FfiResult<u32> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_local_to_completion(move || async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.retry_all_failed_requests().await
            })
            .await?;
        convert_result(result)
    }

    /// Retry one failed request.
    pub async fn retry_failed_request(&self, local_request_id: i64) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_local_to_completion(move || async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.retry_failed_request(local_request_id).await
            })
            .await?;
        convert_result(result)
    }

    /// Cancel one failed request.
    pub async fn cancel_failed_request(&self, local_request_id: i64) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_to_completion(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.cancel_failed_request(local_request_id).await
            })
            .await?;
        convert_result(result)
    }

    /// Retrieves the active instance's authentication handle.
    pub async fn get_auth_manager(&self) -> FfiResult<Arc<crate::auth::AuthManager>> {
        let inner = self.inner.read().await;
        let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
        let auth_manager = client.auth_manager()?.clone();

        Ok(Arc::new(crate::auth::AuthManager::from_core_on_runtime(
            auth_manager,
            self.runtime.clone(),
        )))
    }

    /// Initializes a file manager using the active SDK instance.
    pub async fn get_file_manager(&self) -> FfiResult<Arc<crate::file::FileManager>> {
        let auth_manager = self.get_auth_manager().await?;
        let api_endpoint = self.config.read().await.api_endpoint.clone();
        let file_client = crate::file::FileClient::new(api_endpoint, auth_manager)?;
        crate::file::FileManager::create(Arc::new(file_client))
            .await
            .map(Arc::new)
    }

    /// Configure the core SDK API runtime with a real protocol websocket transport.
    ///
    /// The App-facing `SdkClient` starts with a placeholder RPC transport so file
    /// and local APIs can initialize without a websocket. This method rewires the
    /// updates runtime to the same authenticated websocket path used by
    /// `MessagingClient.configureProtocolRuntimeWithStorage`.
    pub async fn configure_protocol_runtime_with_storage_and_app_id(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
        app_id: Option<i64>,
    ) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let protocol_user_id =
            parse_user_id(&user_id).ok_or(crate::error::SdkError::InvalidInput)?;
        let app_id = app_id.unwrap_or(protocol_user_id);
        if app_id <= 0 {
            return Err(crate::error::SdkError::InvalidInput);
        }
        let access_token = access_token.trim().to_string();
        if access_token.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        let (auth_json, pts_total_limit_override) =
            parse_auth_json_token(&access_token)?.ok_or(crate::error::SdkError::InvalidInput)?;
        let endpoint = match server_url {
            Some(value) => value,
            None => self.config.read().await.api_endpoint.clone(),
        };
        let resolved_server_url = resolve_protocol_ws_url(&endpoint)?;
        let path_for_setup = storage_path.clone();
        self.runtime
            .run_blocking(move || prepare_ffi_storage_dir(path_for_setup.as_deref()))
            .await??;
        let updates_storage_backend =
            ffi_updates_storage_backend(preferred_storage_backend, storage_path);

        let inner = self.inner.clone();
        let update_listener = self.update_listener.clone();
        let auth_json = auth_json.to_string();
        let result = self
            .runtime
            .run_to_completion(async move {
                let mut inner_guard = inner.write().await;
                let client = inner_guard
                    .as_mut()
                    .ok_or(crate::error::SdkError::NotInitialized)?;
                let updates_storage = tokio::task::spawn_blocking(move || {
                    core::updates::UpdatesStorageFactory::create(&updates_storage_backend, app_id)
                })
                .await
                .map_err(|_| crate::error::SdkError::Internal)?
                .map_err(map_core_runtime_error)?;
                let rpc = Arc::new(TextAuthWsRpcTransport {
                    url: resolved_server_url,
                    auth_json,
                    app_id,
                    pts_total_limit_override,
                });
                let result =
                    client.rewire_sdk_api_with_updates_storage_and_transport(updates_storage, rpc);
                if result.is_ok() {
                    if let Some(listener) = update_listener.read().await.as_ref() {
                        return Ok(client.register_update_listener(listener.clone()));
                    }
                }
                Ok::<_, crate::error::SdkError>(result)
            })
            .await??;
        convert_result(result)
    }

    /// Initialize private E2EE runtime for local encryption/decryption.
    pub fn e2ee_init_private_runtime(
        &self,
        user_id: i64,
        device_id: String,
        store_backend: E2eePrivateStoreBackendType,
        store_path: Option<String>,
        storage_key_hex: Option<String>,
    ) -> FfiResult<()> {
        {
            let _ = (
                user_id,
                device_id,
                store_backend,
                store_path,
                storage_key_hex,
            );
            Err(crate::error::SdkError::FeatureNotSupported)
        }
    }

    /// Attach initialized private E2EE runtime to updates sync pipeline.
    pub fn e2ee_attach_private_runtime_to_updates(&self) -> FfiResult<()> {
        {
            Err(crate::error::SdkError::FeatureNotSupported)
        }
    }

    /// Set explicit encrypted chat mapping (`chat_id -> peer_user_id`) for updates decrypt.
    pub fn e2ee_set_chat_peer_mapping(&self, chat_id: i64, peer_user_id: i64) -> FfiResult<()> {
        {
            let _ = (chat_id, peer_user_id);
            Err(crate::error::SdkError::FeatureNotSupported)
        }
    }

    /// Set explicit encrypted chat candidate peers (`chat_id -> peer_user_ids[]`).
    pub fn e2ee_set_chat_peer_candidates(
        &self,
        chat_id: i64,
        peer_user_ids: Vec<i64>,
    ) -> FfiResult<()> {
        {
            let _ = (chat_id, peer_user_ids);
            Err(crate::error::SdkError::FeatureNotSupported)
        }
    }

    /// Encrypt plaintext with local private E2EE runtime and auto-session bootstrap.
    pub fn e2ee_encrypt_private_with_auto_session(
        &self,
        local_device_id: String,
        peer_user_id: i64,
        peer_device_id: String,
        plaintext: Vec<u8>,
    ) -> FfiResult<Vec<u8>> {
        {
            let _ = (local_device_id, peer_user_id, peer_device_id, plaintext);
            Err(crate::error::SdkError::FeatureNotSupported)
        }
    }

    /// Decrypt ciphertext with local private E2EE runtime.
    pub fn e2ee_decrypt_private(
        &self,
        peer_user_id: i64,
        ciphertext: Vec<u8>,
    ) -> FfiResult<Vec<u8>> {
        {
            let _ = (peer_user_id, ciphertext);
            Err(crate::error::SdkError::FeatureNotSupported)
        }
    }

    /// Get E2EE runtime capability snapshot.
    pub fn e2ee_runtime_capabilities(&self) -> FfiResult<HashMap<String, String>> {
        {
            let mut snapshot = HashMap::new();
            snapshot.insert("private_e2ee".to_string(), "false".to_string());
            snapshot.insert("group_megolm".to_string(), "false".to_string());
            snapshot.insert(
                "legacy_secret_chat_enabled".to_string(),
                "false".to_string(),
            );
            snapshot.insert("redb_store_enabled".to_string(), "false".to_string());
            snapshot.insert("wasm_enabled".to_string(), "false".to_string());
            snapshot.insert(
                "local_private_runtime_exported".to_string(),
                "false".to_string(),
            );
            snapshot.insert(
                "local_private_runtime_implemented".to_string(),
                "false".to_string(),
            );
            snapshot.insert(
                "local_private_runtime_initialized".to_string(),
                "false".to_string(),
            );
            snapshot.insert(
                "peer_mapping_explicit_api_exported".to_string(),
                "false".to_string(),
            );
            Ok(snapshot)
        }
    }

    /// Reports whether the active core client is ready.
    pub async fn is_ready(&self) -> bool {
        self.inner
            .read()
            .await
            .as_ref()
            .is_some_and(|client| client.is_ready())
    }

    /// Reads readiness without waiting while the core is being replaced.
    pub(crate) fn is_ready_snapshot(&self) -> bool {
        self.inner
            .try_read()
            .is_ok_and(|inner| inner.as_ref().is_some_and(core::SdkClient::is_ready))
    }

    /// Reports whether the SDK has finished initialization.
    pub async fn is_initialized(&self) -> bool {
        *self.initialized.read().await
    }

    /// Shuts down the instance and waits for its state to settle.
    pub async fn shutdown(&self) -> FfiResult<()> {
        self.run_lifecycle_change(|client| async move { client.shutdown_core().await })
            .await
    }

    /// Tears down the core while the lifecycle operation is held.
    async fn shutdown_core(&self) -> Result<(), core::SdkError> {
        self.callback_dispatch_enabled
            .store(false, Ordering::Relaxed);
        self.cancel_hard_pause().await;
        *self.lifecycle_state.write().await = SdkLifecycleState::ShuttingDown;
        let result = Self::hard_pause_shutdown_core(
            self.inner.clone(),
            self.initialized.clone(),
            self.initialized_at.clone(),
            self.network_state.clone(),
            self.update_listener.clone(),
        )
        .await;
        *self.lifecycle_state.write().await = SdkLifecycleState::Active;
        self.callback_dispatch_enabled
            .store(true, Ordering::Relaxed);
        result
    }

    /// Cancels an escalation timer while the lifecycle operation is held.
    async fn cancel_hard_pause(&self) {
        if let Some(handle) = self.hard_pause_task.write().await.take() {
            handle.abort();
        }
    }

    /// Restarts the SDK as one lifecycle operation.
    pub async fn restart(&self) -> FfiResult<()> {
        self.run_lifecycle_change(|client| async move { client.restart_core().await })
            .await
    }

    /// Stops and starts the core without interleaving another transition.
    async fn restart_core(&self) -> Result<(), core::SdkError> {
        if self.is_initialized().await {
            self.shutdown_core().await?;
        }
        self.initialize_core().await
    }

    /// Returns a snapshot of the current SDK configuration.
    pub async fn get_config(&self) -> SdkConfig {
        self.config.read().await.clone()
    }

    /// Updates configuration and restarts a running SDK as one operation.
    pub async fn update_config(&self, new_config: SdkConfig) -> FfiResult<()> {
        self.run_lifecycle_change(move |client| async move {
            client.set_config_and_restart(new_config).await
        })
        .await
    }

    /// Applies a configuration while the lifecycle operation is held.
    async fn set_config_and_restart(&self, config: SdkConfig) -> Result<(), core::SdkError> {
        *self.config.write().await = config;
        if self.is_initialized().await {
            self.restart_core().await?;
        }
        Ok(())
    }

    /// Validates and applies partial updates before restarting a running SDK.
    pub async fn update_config_partial(
        &self,
        config_updates: HashMap<String, String>,
    ) -> FfiResult<()> {
        self.run_lifecycle_change(move |client| async move {
            let changed = {
                let mut config = client.config.write().await;
                let mut updated = config.clone();
                let changed = apply_config_updates(&mut updated, &config_updates)?;
                *config = updated;
                changed
            };
            if changed && client.is_initialized().await {
                client.restart_core().await?;
            }
            Ok(())
        })
        .await
    }

    /// Get health status
    pub async fn get_health_status(&self) -> FfiResult<HashMap<String, String>> {
        let mut status = HashMap::new();
        status.insert(
            "initialized".to_string(),
            self.is_initialized().await.to_string(),
        );
        status.insert("ready".to_string(), self.is_ready().await.to_string());
        status.insert("version".to_string(), env!("CARGO_PKG_VERSION").to_string());
        Ok(status)
    }

    /// Get diagnostics
    pub fn get_diagnostics(&self) -> FfiResult<HashMap<String, String>> {
        let mut diagnostics = HashMap::new();
        diagnostics.insert(
            "platform".to_string(),
            crate::platform::platform_name().to_string(),
        );
        diagnostics.insert("version".to_string(), env!("CARGO_PKG_VERSION").to_string());
        diagnostics.insert("build_target".to_string(), env!("BUILD_TARGET").to_string());
        diagnostics.insert(
            "build_profile".to_string(),
            env!("BUILD_PROFILE").to_string(),
        );
        let (send_calls, forward_calls, total_calls) =
            crate::messaging::feed_compat_usage_stats_snapshot();
        diagnostics.insert("feed_compat_send_calls".to_string(), send_calls.to_string());
        diagnostics.insert(
            "feed_compat_forward_calls".to_string(),
            forward_calls.to_string(),
        );
        diagnostics.insert(
            "feed_compat_total_calls".to_string(),
            total_calls.to_string(),
        );
        Ok(diagnostics)
    }

    /// Drain diagnostic events captured by the dedicated file-transfer runtime.
    pub async fn drain_file_runtime_diagnostics(&self) -> FfiResult<Vec<FileRuntimeDiagnostic>> {
        self.check_operation_allowed().await?;
        let inner = self.inner.read().await;
        let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
        Ok(client
            .drain_file_runtime_diagnostics()?
            .into_iter()
            .map(FileRuntimeDiagnostic::from)
            .collect())
    }

    /// Run health check
    pub async fn run_health_check(&self) -> FfiResult<()> {
        if !self.is_initialized().await {
            return Err(crate::error::SdkError::NotInitialized);
        }

        if !self.is_ready().await {
            return Err(crate::error::SdkError::Internal);
        }

        Ok(())
    }

    /// Enters app background and schedules escalation according to the pause policy.
    pub async fn on_app_background(&self) -> FfiResult<()> {
        self.run_lifecycle_change(|client| async move {
            if matches!(
                *client.lifecycle_state.read().await,
                SdkLifecycleState::SoftPaused
                    | SdkLifecycleState::HardPaused
                    | SdkLifecycleState::ShuttingDown
            ) {
                return Ok(());
            }

            client.cancel_hard_pause().await;
            *client.lifecycle_state.write().await = SdkLifecycleState::SoftPaused;
            client
                .callback_dispatch_enabled
                .store(false, Ordering::Relaxed);
            let policy = client.lifecycle_policy.read().await.clone();
            if policy.auto_hard_pause {
                client
                    .schedule_hard_pause(policy.soft_pause_window_secs.max(1))
                    .await;
            }
            Ok(())
        })
        .await
    }

    /// Schedules escalation without holding the instance runtime alive.
    async fn schedule_hard_pause(&self, seconds: u64) {
        let lifecycle_state = self.lifecycle_state.clone();
        let operation = self.lifecycle_operation.clone();
        let inner = self.inner.clone();
        let initialized = self.initialized.clone();
        let initialized_at = self.initialized_at.clone();
        let network_state = self.network_state.clone();
        let update_listener = self.update_listener.clone();
        let handle = self.executor().spawn(async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            let _operation = operation.lock().await;
            if !matches!(*lifecycle_state.read().await, SdkLifecycleState::SoftPaused) {
                return;
            }
            if let Err(err) = Self::hard_pause_shutdown_core(
                inner,
                initialized,
                initialized_at,
                network_state,
                update_listener,
            )
            .await
            {
                tracing::warn!("hard pause shutdown failed: {err}");
            }
            *lifecycle_state.write().await = SdkLifecycleState::HardPaused;
        });
        *self.hard_pause_task.write().await = Some(handle);
    }

    /// Enters app foreground and resumes the SDK according to its policy.
    pub async fn on_app_foreground(&self) -> FfiResult<()> {
        self.run_lifecycle_change(|client| async move {
            client.cancel_hard_pause().await;
            let auto_resume = client.lifecycle_policy.read().await.auto_resume;
            let was_hard_paused = {
                let mut state = client.lifecycle_state.write().await;
                let was_hard_paused = matches!(*state, SdkLifecycleState::HardPaused);
                *state = SdkLifecycleState::Resuming;
                was_hard_paused
            };
            if was_hard_paused && auto_resume && !client.is_initialized().await {
                if let Err(error) = client.initialize_core().await {
                    *client.lifecycle_state.write().await = SdkLifecycleState::HardPaused;
                    return Err(error);
                }
            }

            client
                .callback_dispatch_enabled
                .store(true, Ordering::Relaxed);
            *client.lifecycle_state.write().await = SdkLifecycleState::Active;
            Ok(())
        })
        .await
    }

    /// Get lifecycle state string for platform integration.
    pub async fn get_lifecycle_state(&self) -> String {
        self.lifecycle_state.read().await.as_str().to_string()
    }

    /// Set lifecycle staging policy.
    pub async fn set_lifecycle_policy(
        &self,
        soft_pause_window_secs: u64,
        auto_hard_pause: bool,
        auto_resume: bool,
    ) -> FfiResult<()> {
        let mut policy = self.lifecycle_policy.write().await;
        policy.soft_pause_window_secs = soft_pause_window_secs.max(1);
        policy.auto_hard_pause = auto_hard_pause;
        policy.auto_resume = auto_resume;
        Ok(())
    }

    /// Set app KV entry.
    pub async fn kv_set(&self, key: String, value: Vec<u8>) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_to_completion(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.kv_set(&key, &value).await
            })
            .await?;
        convert_result(result)
    }

    /// Get app KV entry.
    pub async fn kv_get(&self, key: String) -> FfiResult<Option<Vec<u8>>> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.kv_get(&key).await
            })
            .await?;
        convert_result(result)
    }

    /// Set TTL for existing app KV entry.
    pub async fn kv_set_ttl(&self, key: String, ttl_secs: u64) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_to_completion(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.kv_set_ttl(&key, ttl_secs).await
            })
            .await?;
        convert_result(result)
    }

    /// Set app KV entry with TTL.
    pub async fn kv_set_with_ttl(
        &self,
        key: String,
        value: Vec<u8>,
        ttl_secs: u64,
    ) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_to_completion(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.kv_set_with_ttl(&key, &value, ttl_secs).await
            })
            .await?;
        convert_result(result)
    }

    /// Delete app KV entry.
    pub async fn kv_delete(&self, key: String) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        let inner = self.inner.clone();
        let result = self
            .runtime
            .run_to_completion(async move {
                let inner = inner.read().await;
                let client = inner.as_ref().ok_or(core::SdkError::NotInitialized)?;
                client.kv_delete(&key).await
            })
            .await?;
        convert_result(result)
    }

    /// Counts SDK-owned entries of the storage directory on a blocking worker.
    pub async fn get_storage_stats(&self) -> StorageStats {
        let config = self.get_config().await;
        let cache_size_limit = config.cache_size_limit;
        let (used_size, file_count) = self
            .runtime
            .run_blocking(move || {
                let owned = sdk_owned_storage_entries(config.storage_path.as_deref());
                let used_size = owned
                    .iter()
                    .fold(0u64, |acc, path| acc.saturating_add(path_usage_bytes(path)));
                let file_count = owned
                    .iter()
                    .fold(0u32, |acc, path| acc.saturating_add(path_file_count(path)));
                (used_size, file_count)
            })
            .await
            .unwrap_or_default();
        let total_size = cache_size_limit.max(used_size).max(1);
        let available_size = total_size.saturating_sub(used_size);
        let usage_percentage = (used_size as f64 / total_size as f64) * 100.0;
        StorageStats {
            total_size,
            used_size,
            available_size,
            file_count,
            message_count: 0,
            cache_size: used_size.min(cache_size_limit),
            usage_percentage,
        }
    }

    /// Reports network statistics for this SDK instance.
    pub async fn get_network_stats(&self) -> NetworkStats {
        let mut state = self.network_state.write().await;
        if state.last_activity_at == 0 {
            state.last_activity_at = now_ms();
        }
        state.snapshot()
    }

    /// Get performance metrics
    pub async fn get_performance_metrics(&self) -> FfiResult<HashMap<String, String>> {
        let uptime_ms = self
            .initialized_at
            .read()
            .await
            .map_or(0, |started| now_ms().saturating_sub(started));

        let storage_stats = self.get_storage_stats().await;
        let mut metrics = HashMap::new();
        metrics.insert("uptime_ms".to_string(), uptime_ms.to_string());
        metrics.insert(
            "estimated_memory_usage_mb".to_string(),
            format!("{:.2}", storage_stats.used_size as f64 / (1024.0 * 1024.0)),
        );
        metrics.insert("cpu_usage_percent".to_string(), "0.0".to_string());
        Ok(metrics)
    }

    /// Get enabled features
    pub async fn get_enabled_features(&self) -> Vec<String> {
        let mut features: Vec<String> =
            self.enabled_features.read().await.iter().cloned().collect();
        features.sort();
        features
    }

    /// Check if feature is enabled
    pub async fn is_feature_enabled(&self, feature_name: String) -> bool {
        let normalized = feature_name.trim();
        if normalized.is_empty() {
            return false;
        }
        self.enabled_features.read().await.contains(normalized)
    }

    /// Enable feature
    pub async fn enable_feature(&self, feature_name: String) -> FfiResult<()> {
        let normalized = feature_name.trim().to_string();
        if normalized.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        self.enabled_features.write().await.insert(normalized);
        Ok(())
    }

    /// Disable feature
    pub async fn disable_feature(&self, feature_name: String) -> FfiResult<()> {
        let normalized = feature_name.trim().to_string();
        if normalized.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        self.enabled_features.write().await.remove(&normalized);
        Ok(())
    }

    /// Shuts down the SDK before removing SDK-owned stores.
    pub async fn clear_all_data(&self) -> FfiResult<()> {
        self.run_lifecycle_change(|client| async move {
            if client.is_initialized().await {
                client.shutdown_core().await?;
            }

            let storage_path = client.config.read().await.storage_path.clone();
            tokio::task::spawn_blocking(move || {
                for path in sdk_owned_storage_entries(storage_path.as_deref()) {
                    remove_storage_path(&path)?;
                }
                Ok::<(), core::SdkError>(())
            })
            .await
            .map_err(|error| core::SdkError::Internal(error.to_string()))??;

            client.event_subscriptions.write().await.clear();
            *client.network_state.write().await = SdkNetworkState::default();
            Ok(())
        })
        .await
    }

    /// Clear cache
    ///
    /// Removes `<storage_path>/file_cache/` only; databases are kept (D-SDK-FFI-01).
    pub async fn clear_cache(&self) -> FfiResult<()> {
        let config = self.get_config().await;
        let cache_dir = ffi_storage_layout(config.storage_path.as_deref())
            .and_then(|layout| layout.file_cache_dir());
        if let Some(path) = cache_dir {
            self.runtime
                .run_blocking(move || remove_storage_path(&path))
                .await??;
        }
        Ok(())
    }

    /// Clear user data
    pub async fn clear_user_data(&self) -> FfiResult<()> {
        self.clear_all_data().await
    }

    /// Exports settings and subscriptions to a JSON file.
    pub async fn export_data(&self, file_path: String) -> FfiResult<()> {
        let normalized = file_path.trim().to_string();
        if normalized.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }

        let payload = self.backup_payload().await;
        self.runtime
            .run_blocking(move || {
                let encoded = serde_json::to_vec_pretty(&payload)
                    .map_err(|_| crate::error::SdkError::SerializationError)?;
                fs::write(normalized, encoded)
                    .map_err(|_| crate::error::SdkError::FileOperationError)
            })
            .await?
    }

    /// Import data
    pub async fn import_data(&self, file_path: String) -> FfiResult<()> {
        let normalized = file_path.trim().to_string();
        if normalized.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        let raw = self
            .runtime
            .run_blocking(move || fs::read(normalized))
            .await?
            .map_err(|_| crate::error::SdkError::FileOperationError)?;
        let payload: SdkBackupPayload =
            serde_json::from_slice(&raw).map_err(|_| crate::error::SdkError::SerializationError)?;
        self.apply_backup_payload(payload).await
    }

    /// Returns a JSON backup of the current settings and subscriptions.
    pub async fn create_backup(&self) -> FfiResult<String> {
        let payload = self.backup_payload().await;
        self.runtime
            .run_blocking(move || {
                serde_json::to_string(&payload)
                    .map_err(|_| crate::error::SdkError::SerializationError)
            })
            .await?
    }

    /// Captures the common backup shape without interleaving a restore.
    async fn backup_payload(&self) -> SdkBackupPayload {
        let _operation = self.lifecycle_operation.lock().await;
        let config = self.get_config().await;
        let features = self.enabled_features.read().await;
        let subscriptions = self.event_subscriptions.read().await;
        let mut enabled_features: Vec<_> = features.iter().cloned().collect();
        enabled_features.sort();
        let event_subscriptions = subscriptions
            .iter()
            .map(|(event_type, callbacks)| {
                let mut callbacks: Vec<_> = callbacks.iter().cloned().collect();
                callbacks.sort();
                (event_type.clone(), callbacks)
            })
            .collect();
        SdkBackupPayload {
            version: 1,
            exported_at: now_ms(),
            config,
            enabled_features,
            event_subscriptions,
        }
    }

    /// Restore from backup
    pub async fn restore_from_backup(&self, backup_data: String) -> FfiResult<()> {
        let payload: SdkBackupPayload = serde_json::from_str(backup_data.trim())
            .map_err(|_| crate::error::SdkError::SerializationError)?;
        self.apply_backup_payload(payload).await
    }

    /// Restores settings under the same lock as configuration changes.
    async fn apply_backup_payload(&self, payload: SdkBackupPayload) -> FfiResult<()> {
        self.run_lifecycle_change(move |client| async move {
            client.set_config_and_restart(payload.config).await?;
            let mut features = client.enabled_features.write().await;
            let mut subscriptions = client.event_subscriptions.write().await;
            *features = payload.enabled_features.into_iter().collect();
            *subscriptions = payload
                .event_subscriptions
                .into_iter()
                .map(|(event_type, callbacks)| (event_type, callbacks.into_iter().collect()))
                .collect();
            Ok(())
        })
        .await
    }

    /// Get SDK version
    pub fn get_sdk_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Get API version
    pub fn get_api_version(&self) -> String {
        "1.0".to_string() // This would come from the server or be configured
    }

    /// Check API compatibility
    pub fn is_api_compatible(&self, required_version: String) -> FfiResult<bool> {
        let required = required_version.trim();
        if required.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        let current = self.get_api_version();
        let required_major = required.split('.').next().unwrap_or(required);
        let current_major = current.split('.').next().unwrap_or(current.as_str());
        Ok(required_major == current_major)
    }

    /// Subscribe to events
    pub async fn subscribe_to_events(
        &self,
        event_type: String,
        callback_id: String,
    ) -> FfiResult<()> {
        let normalized_event = event_type.trim().to_string();
        let normalized_callback = callback_id.trim().to_string();
        if normalized_event.is_empty() || normalized_callback.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        self.event_subscriptions
            .write()
            .await
            .entry(normalized_event)
            .or_default()
            .insert(normalized_callback);
        Ok(())
    }

    /// Unsubscribe from events
    pub async fn unsubscribe_from_events(
        &self,
        event_type: String,
        callback_id: String,
    ) -> FfiResult<()> {
        let normalized_event = event_type.trim().to_string();
        let normalized_callback = callback_id.trim().to_string();
        if normalized_event.is_empty() || normalized_callback.is_empty() {
            return Err(crate::error::SdkError::InvalidInput);
        }
        let mut subscriptions = self.event_subscriptions.write().await;
        if let Some(callbacks) = subscriptions.get_mut(&normalized_event) {
            callbacks.remove(&normalized_callback);
            if callbacks.is_empty() {
                subscriptions.remove(&normalized_event);
            }
        }
        Ok(())
    }

    /// Validate configuration
    pub async fn validate_configuration(&self) -> FfiResult<()> {
        let config = self.config.read().await;

        if config.api_endpoint.trim().is_empty() {
            return Err(crate::error::SdkError::ConfigurationError);
        }

        if !(config.api_endpoint.starts_with("http://")
            || config.api_endpoint.starts_with("https://"))
        {
            return Err(crate::error::SdkError::ConfigurationError);
        }

        if config.chunk_size == 0 {
            return Err(crate::error::SdkError::ConfigurationError);
        }

        Ok(())
    }

    /// Test connectivity
    pub async fn test_connectivity(&self) -> FfiResult<()> {
        self.check_operation_allowed().await?;
        self.validate_configuration().await?;
        let config = self.get_config().await;
        let endpoint = config.api_endpoint.trim().to_string();
        let request_start = std::time::Instant::now();
        let success = endpoint.starts_with("http://") || endpoint.starts_with("https://");
        self.network_state.write().await.record_request(
            endpoint.len() as u64,
            0,
            request_start.elapsed().as_secs_f64() * 1000.0,
            success,
        );

        if success {
            Ok(())
        } else {
            Err(crate::error::SdkError::NetworkError)
        }
    }

    /// Reset to defaults
    pub async fn reset_to_defaults(&self) -> FfiResult<()> {
        self.update_config(SdkConfig::default()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_sdk_core::updates::{LocalMessage, SdkUpdate};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Hosted authentication and files share their SDK's executor across wrapper handles.
    #[tokio::test]
    async fn should_scope_legacy_sdk_authentication_and_files_to_one_instance() {
        let root = tempfile::tempdir().unwrap();
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.storage_path = Some(root.path().join("first").display().to_string());
        let first = SdkClient::new(config.clone());
        config.storage_path = Some(root.path().join("second").display().to_string());
        let second = SdkClient::new(config);
        assert_ne!(first.executor().id(), second.executor().id());
        first.initialize().await.unwrap();
        second.initialize().await.unwrap();
        let auth = first.get_auth_manager().await.unwrap();
        let files = first.get_file_manager().await.unwrap();
        assert_eq!(first.executor().id(), auth.executor().id());
        assert_eq!(first.executor().id(), files.executor().id());

        let task = first.executor().spawn(std::future::pending::<()>());
        first.shutdown().await.unwrap();
        drop(first);
        drop(auth);
        drop(files);
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(second.is_ready().await);
        second.shutdown().await.unwrap();
    }

    fn test_local_message(message_id: i64) -> LocalMessage {
        LocalMessage {
            app_id: 42,
            message_id,
            peer_type: 1,
            peer_id: 1001,
            from_id_type: 1,
            from_id: 1002,
            date: 1_700_000_000,
            message_text: Some("hello".to_string()),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing: false,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period: None,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: None,
            created_at: 1_700_000_001,
        }
    }

    #[test]
    fn test_sdk_update_payload_json_includes_new_message_body() {
        let update = SdkUpdate::NewMessage {
            message: test_local_message(9001),
        };

        let payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&update)).expect("valid payload json");

        assert_eq!(payload["kind"], "new_message");
        assert_eq!(payload["message"]["message_id"], 9001);
        assert_eq!(payload["message"]["message_text"], "hello");
    }

    #[test]
    fn test_sdk_update_payload_json_for_persistent_success_omits_raw_response_data() {
        let update = SdkUpdate::PersistentRequestSuccess {
            local_request_id: 7,
            method_id: 100,
            response_data: vec![1, 2, 3, 4],
        };

        let payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&update)).expect("valid payload json");

        assert_eq!(payload["kind"], "persistent_request_success");
        assert_eq!(payload["local_request_id"], 7);
        assert_eq!(payload["method_id"], 100);
        assert_eq!(payload["response_data_len"], 4);
        assert!(payload.get("response_data").is_none());
    }

    #[test]
    fn test_sdk_update_payload_json_for_recovery_events() {
        let history = SdkUpdate::HistoryInvalidated {
            peer_type: 1,
            peer_id: 9001,
            min_id: 10,
            max_id: 99,
            reason: "local_history_rebuilt".to_string(),
        };
        let history_payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&history)).expect("valid payload json");

        assert_eq!(sdk_update_kind(&history), "history_invalidated");
        assert_eq!(history_payload["kind"], "history_invalidated");
        assert_eq!(history_payload["peer_type"], 1);
        assert_eq!(history_payload["peer_id"], 9001);
        assert_eq!(history_payload["min_id"], 10);
        assert_eq!(history_payload["max_id"], 99);
        assert_eq!(history_payload["reason"], "local_history_rebuilt");

        let encrypted_gap = SdkUpdate::EncryptedSessionGap {
            chat_id: 7001,
            from_qts: 40,
            to_qts: 45,
            reason: "qts_gap_detected".to_string(),
        };
        let encrypted_payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&encrypted_gap))
                .expect("valid payload json");

        assert_eq!(sdk_update_kind(&encrypted_gap), "encrypted_session_gap");
        assert_eq!(encrypted_payload["kind"], "encrypted_session_gap");
        assert_eq!(encrypted_payload["chat_id"], 7001);
        assert_eq!(encrypted_payload["from_qts"], 40);
        assert_eq!(encrypted_payload["to_qts"], 45);
        assert_eq!(encrypted_payload["reason"], "qts_gap_detected");
    }

    /// Keeps the public mobile payload aligned with the core sync error contract.
    #[test]
    fn should_serialize_the_wire2_delivery_guard_as_a_nonfatal_sync_error() {
        let event = SdkUpdate::SyncError {
            reason: core::updates::SyncErrorReason::AckBeyondDelivered,
            fatal: false,
        };
        assert_eq!(sdk_update_kind(&event), "sync_error");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&sdk_update_payload_json(&event)).unwrap(),
            serde_json::json!({"kind": "sync_error", "reason": "ack_beyond_delivered", "fatal": false})
        );
    }

    /// Carries the affected queue without changing the existing error message contract.
    #[test]
    fn should_serialize_the_wire2_position_halt_as_a_fatal_sync_error() {
        let event = SdkUpdate::SyncError {
            reason: core::updates::SyncErrorReason::PositionAhead {
                queue: core::updates::SyncPositionQueue::Qts,
            },
            fatal: true,
        };
        assert_eq!(sdk_update_kind(&event), "sync_error");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&sdk_update_payload_json(&event)).unwrap(),
            serde_json::json!({"kind": "sync_error", "reason": "position_ahead", "queue": "qts", "fatal": true})
        );
    }

    #[test]
    fn test_sdk_config_default() {
        let config = SdkConfig::default();
        assert_eq!(config.app_id, 0);
        assert_eq!(config.invoke_layer, core::config::DEFAULT_SDK_INVOKE_LAYER);
        assert_eq!(config.api_endpoint, "https://api.owl.example.com");
        assert_eq!(config.chunk_size, 1024 * 1024);
        assert!(config.enable_auto_retry);
        assert!(!config.legacy_secret_chat_enabled);
        assert!(!config.allow_placeholder_rpc_transport);
    }

    #[test]
    fn test_sdk_config_conversion() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.device_name = "Pixel 8 Pro".to_string();
        ffi_config.system_version = Some("Android 15".to_string());
        ffi_config.app_version = Some("2.3.4+56".to_string());
        let core_config = core::SdkConfig::from(ffi_config.clone());
        assert_eq!(core_config.app_id, ffi_config.app_id);
        assert_eq!(core_config.invoke_layer, ffi_config.invoke_layer);
        assert_eq!(core_config.api_endpoint, ffi_config.api_endpoint);
        assert_eq!(core_config.cache_size_limit, ffi_config.cache_size_limit);
        assert_eq!(core_config.chunk_size, ffi_config.chunk_size);
        assert_eq!(core_config.enable_auto_retry, ffi_config.enable_auto_retry);
        assert_eq!(
            core_config.legacy_secret_chat_enabled,
            ffi_config.legacy_secret_chat_enabled
        );
        assert_eq!(
            core_config.allow_placeholder_rpc_transport,
            ffi_config.allow_placeholder_rpc_transport
        );
        assert_eq!(core_config.device.device_model, "Pixel 8 Pro");
        assert_eq!(core_config.device.system_version, "Android 15");
        assert_eq!(core_config.device.app_version, "2.3.4+56");
        assert!(!core_config.device.platform.is_empty());
    }

    #[test]
    fn test_sdk_config_conversion_keeps_device_name_label_compatibility() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.device_name = "Pixel 8 Pro | Android 15 | app 2.3.4+56".to_string();

        let core_config = core::SdkConfig::from(ffi_config);

        assert_eq!(core_config.device.device_model, "Pixel 8 Pro");
        assert_eq!(core_config.device.system_version, "Android 15");
        assert_eq!(core_config.device.app_version, "2.3.4+56");
    }

    #[test]
    fn test_sdk_config_conversion_explicit_device_versions_override_label() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.device_name = "Pixel 8 Pro | Android 14 | app 1.0.0".to_string();
        ffi_config.system_version = Some("Android 15".to_string());
        ffi_config.app_version = Some("2.3.4+56".to_string());

        let core_config = core::SdkConfig::from(ffi_config);

        assert_eq!(core_config.device.device_model, "Pixel 8 Pro");
        assert_eq!(core_config.device.system_version, "Android 15");
        assert_eq!(core_config.device.app_version, "2.3.4+56");
    }

    #[test]
    fn test_sdk_config_conversion_with_preferred_storage_backend() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.app_id = 2026;
        ffi_config.preferred_storage_backend = Some(StorageBackendType::Memory);

        let core_config = core::SdkConfig::from(ffi_config.clone());
        assert_eq!(core_config.app_id, 2026);
        assert!(matches!(
            core_config.storage_backend,
            Some(core::StorageBackend::Memory)
        ));
        assert!(matches!(
            core_config.updates_storage_backend,
            Some(core::updates::UpdatesStorageBackend::Memory)
        ));

        ffi_config.preferred_storage_backend = Some(StorageBackendType::Sqlite);
        ffi_config.storage_path = Some("/tmp/mp-sdk-ffi-test".to_string());
        let core_config = core::SdkConfig::from(ffi_config);

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(matches!(
                core_config.storage_backend,
                Some(core::StorageBackend::Rusqlite { .. })
            ));
            assert!(matches!(
                core_config.updates_storage_backend,
                Some(core::updates::UpdatesStorageBackend::Rusqlite { .. })
            ));
        }

        #[cfg(target_arch = "wasm32")]
        {
            assert!(matches!(
                core_config.storage_backend,
                Some(core::StorageBackend::SqliteWasm { .. })
            ));
            assert!(matches!(
                core_config.updates_storage_backend,
                Some(core::updates::UpdatesStorageBackend::SqliteWasm { .. })
            ));
        }
    }

    #[test]
    fn test_sdk_config_conversion_with_file_transport_mode() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.file_transport_mode = Some(FileTransportMode::Auto);
        let core_config = core::SdkConfig::from(ffi_config.clone());
        assert_eq!(
            core_config.file_transport_mode,
            core::config::FileTransportMode::Auto
        );

        ffi_config.file_transport_mode = Some(FileTransportMode::Http);
        let core_config = core::SdkConfig::from(ffi_config.clone());
        assert_eq!(
            core_config.file_transport_mode,
            core::config::FileTransportMode::Http
        );

        ffi_config.file_transport_mode = Some(FileTransportMode::Rpc);
        let core_config = core::SdkConfig::from(ffi_config.clone());
        assert_eq!(
            core_config.file_transport_mode,
            core::config::FileTransportMode::Rpc
        );

        ffi_config.file_transport_mode = None;
        let core_config = core::SdkConfig::from(ffi_config);
        assert_eq!(
            core_config.file_transport_mode,
            core::config::FileTransportMode::Auto
        );
    }

    #[test]
    fn test_sdk_config_conversion_with_file_transfer_connection_config() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.file_transfer_connections = FileTransferConnectionConfig {
            max_connections_per_device: 7,
            idle_timeout_ms: 12_345,
            request_timeout_ms: 67_890,
        };

        let core_config = core::SdkConfig::from(ffi_config);

        assert_eq!(
            core_config
                .file_transfer_connections
                .max_connections_per_device,
            7
        );
        assert_eq!(
            core_config.file_transfer_connections.idle_timeout_ms,
            12_345
        );
        assert_eq!(
            core_config.file_transfer_connections.request_timeout_ms,
            67_890
        );
    }

    #[tokio::test]
    async fn test_sdk_client_creation() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);
        assert!(!client.is_ready().await);
        assert!(!client.is_initialized().await);
    }

    #[tokio::test]
    async fn test_sdk_client_validation() {
        let mut config = SdkConfig::default();
        let client = SdkClient::new(config.clone());
        assert!(client.validate_configuration().await.is_ok());

        config.api_endpoint = "".to_string();
        let client = SdkClient::new(config);
        assert!(client.validate_configuration().await.is_err());
    }

    /// Reads configuration and exports feature state from an async host.
    #[tokio::test]
    async fn test_sdk_client_features() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);

        let features = client.get_enabled_features().await;
        assert!(features.contains(&"authentication".to_string()));
        assert!(features.contains(&"file_management".to_string()));
        assert!(features.contains(&"messaging".to_string()));

        assert!(
            client
                .is_feature_enabled("authentication".to_string())
                .await
        );
        assert!(
            !client
                .is_feature_enabled("nonexistent_feature".to_string())
                .await
        );

        let directory = tempfile::tempdir().unwrap();
        let backup_path = directory.path().join("sdk-backup.json");
        client
            .enable_feature("feature-for-backup".into())
            .await
            .unwrap();
        client
            .subscribe_to_events("files".into(), "test-callback".into())
            .await
            .unwrap();
        client
            .export_data(backup_path.to_string_lossy().into_owned())
            .await
            .unwrap();
        let payload = tokio::fs::read(&backup_path).await.unwrap();
        let payload: SdkBackupPayload = serde_json::from_slice(&payload).unwrap();
        assert_eq!(payload.version, 1);
        assert_eq!(
            payload.config.api_endpoint,
            client.get_config().await.api_endpoint
        );
        assert!(payload
            .enabled_features
            .contains(&"feature-for-backup".into()));
        assert_eq!(payload.event_subscriptions["files"], vec!["test-callback"]);
        let restored = SdkClient::new(SdkConfig::default());
        restored
            .import_data(backup_path.to_string_lossy().into_owned())
            .await
            .unwrap();
        assert!(
            restored
                .is_feature_enabled("feature-for-backup".into())
                .await
        );
        restored
            .unsubscribe_from_events("files".into(), "test-callback".into())
            .await
            .unwrap();
        restored
            .disable_feature("feature-for-backup".into())
            .await
            .unwrap();
        let json = restored.create_backup().await.unwrap();
        let after: SdkBackupPayload = serde_json::from_str(&json).unwrap();
        assert!(!after.event_subscriptions.contains_key("files"));
        assert!(!after
            .enabled_features
            .contains(&"feature-for-backup".into()));
    }

    #[tokio::test]
    async fn test_trigger_updates_sync_once_requires_initialized_runtime() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);

        let err = client
            .trigger_updates_sync_once()
            .await
            .expect_err("uninitialized client should not trigger updates sync");
        assert!(matches!(err, crate::error::SdkError::NotInitialized));
    }

    /// Runs the public lifecycle operations from a foreign async host.
    #[tokio::test]
    async fn test_lifecycle_state_transitions_soft_pause_foreground() {
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Memory);

        let client = SdkClient::new(config);
        client
            .initialize()
            .await
            .expect("initialize should succeed");
        assert_eq!(client.get_lifecycle_state().await, "active");

        client
            .on_app_background()
            .await
            .expect("background should succeed");
        assert_eq!(client.get_lifecycle_state().await, "soft_paused");

        client
            .on_app_foreground()
            .await
            .expect("foreground should succeed");
        assert_eq!(client.get_lifecycle_state().await, "active");

        client.shutdown().await.expect("shutdown should succeed");
    }

    /// Dropping a foreign future does not discard an accepted initialization.
    #[tokio::test]
    async fn should_finish_accepted_initialization_after_caller_stops_waiting() {
        let config = SdkConfig {
            allow_placeholder_rpc_transport: true,
            preferred_storage_backend: Some(StorageBackendType::Memory),
            ..SdkConfig::default()
        };
        let client = SdkClient::new(config);
        let operation_guard = client.lifecycle_operation.lock().await;
        let mut initialize = Box::pin(client.initialize());
        assert!(futures::poll!(&mut initialize).is_pending());
        drop(initialize);
        drop(operation_guard);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !client.is_ready().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("accepted startup must publish a ready client");
        assert!(client.is_initialized().await);

        let (restart, shutdown) = tokio::join!(client.restart(), client.shutdown());
        restart.unwrap();
        shutdown.unwrap();
        assert_eq!(client.is_initialized().await, client.is_ready().await);
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn test_lifecycle_hard_pause_escalation_and_auto_resume() {
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Memory);

        let client = SdkClient::new(config);
        client
            .initialize()
            .await
            .expect("initialize should succeed");
        client
            .set_lifecycle_policy(1, true, true)
            .await
            .expect("set policy should succeed");

        client
            .on_app_background()
            .await
            .expect("background should succeed");
        tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
        assert_eq!(client.get_lifecycle_state().await, "hard_paused");
        assert!(!client.is_initialized().await);

        client
            .on_app_foreground()
            .await
            .expect("foreground should auto-resume");
        assert_eq!(client.get_lifecycle_state().await, "active");
        assert!(client.is_initialized().await);

        client.shutdown().await.expect("shutdown should succeed");
    }

    /// Exercises the lifecycle gate on async KV and request APIs.
    #[tokio::test]
    async fn test_lifecycle_blocks_operations_while_soft_paused() {
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Memory);

        let client = SdkClient::new(config);
        client
            .initialize()
            .await
            .expect("initialize should succeed");
        client
            .on_app_background()
            .await
            .expect("background should succeed");

        let err = client
            .kv_set("lifecycle-key".to_string(), vec![1, 2, 3])
            .await
            .expect_err("kv_set should be blocked in paused state");
        assert!(matches!(err, crate::error::SdkError::OperationCancelled));

        client
            .on_app_foreground()
            .await
            .expect("foreground should succeed");
        client
            .kv_set("lifecycle-key".to_string(), vec![1, 2, 3])
            .await
            .expect("kv_set should succeed after resume");
        assert_eq!(client.pending_request_count().await.unwrap(), 0);
        assert_eq!(client.get_pending_requests_json().await.unwrap(), "[]");
        client.shutdown().await.expect("shutdown should succeed");
    }

    #[test]
    fn test_sdk_client_version_info() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);

        let version = client.get_sdk_version();
        assert!(!version.is_empty());

        let api_version = client.get_api_version();
        assert_eq!(api_version, "1.0");

        assert!(client.is_api_compatible("1.0".to_string()).unwrap());
    }

    #[tokio::test]
    async fn test_storage_stats() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);

        let stats = client.get_storage_stats().await;
        assert!(stats.total_size > 0);
        assert!(stats.usage_percentage >= 0.0);
        assert!(stats.usage_percentage <= 100.0);
    }

    #[tokio::test]
    async fn test_network_stats() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);

        let stats = client.get_network_stats().await;
        assert!(stats.last_activity_at > 0);
        assert!(stats.average_response_time_ms >= 0.0);
    }

    #[test]
    fn test_get_diagnostics_contains_feed_compat_metrics() {
        let config = SdkConfig::default();
        let client = SdkClient::new(config);
        let diagnostics = client
            .get_diagnostics()
            .expect("diagnostics should be available");
        assert!(diagnostics.contains_key("feed_compat_send_calls"));
        assert!(diagnostics.contains_key("feed_compat_forward_calls"));
        assert!(diagnostics.contains_key("feed_compat_total_calls"));
    }

    #[test]
    fn test_peer_id_require_channel_success() {
        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 1001,
            access_hash: 2002,
        };
        let resolved = peer.require_channel();
        assert_eq!(resolved.unwrap(), (1001, 2002));
    }

    #[test]
    fn test_peer_id_require_channel_rejects_non_channel() {
        let peer = PeerId {
            peer_type: PeerType::User,
            id: 1001,
            access_hash: 2002,
        };
        assert!(peer.require_channel().is_err());
    }

    #[test]
    fn test_peer_id_require_channel_rejects_invalid_ids() {
        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 0,
            access_hash: 2002,
        };
        assert!(peer.require_channel().is_err());

        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 1001,
            access_hash: 0,
        };
        assert!(peer.require_channel().is_err());
    }

    #[test]
    fn test_dialog_id_key_roundtrip() {
        let dialog = DialogId {
            app_id: 3001,
            peer_type: DialogPeerType::Chat,
            peer_id: 7788,
        };
        let key = dialog.to_key();
        assert_eq!(key, "3001:chat:7788");

        let parsed = DialogId::from_key(&key).expect("dialog key should parse");
        assert_eq!(parsed, dialog);
    }

    #[tokio::test]
    async fn test_sdk_client_kv_roundtrip_with_memory_backend() {
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Memory);

        let client = SdkClient::new(config);
        client.initialize().await.expect("initialize sdk client");

        client
            .kv_set("demo-key".to_string(), vec![1, 2, 3, 4])
            .await
            .expect("kv_set should succeed");
        let value = client
            .kv_get("demo-key".to_string())
            .await
            .expect("kv_get should succeed");
        assert_eq!(value, Some(vec![1, 2, 3, 4]));

        client
            .kv_set_ttl("demo-key".to_string(), 0)
            .await
            .expect("kv_set_ttl should succeed");
        let value_after_ttl = client
            .kv_get("demo-key".to_string())
            .await
            .expect("kv_get after ttl should succeed");
        assert_eq!(value_after_ttl, None);

        client
            .kv_set_with_ttl("demo-key-2".to_string(), vec![9, 8, 7], 3600)
            .await
            .expect("kv_set_with_ttl should succeed");
        let value2 = client
            .kv_get("demo-key-2".to_string())
            .await
            .expect("kv_get for key2 should succeed");
        assert_eq!(value2, Some(vec![9, 8, 7]));

        client
            .kv_delete("demo-key-2".to_string())
            .await
            .expect("kv_delete should succeed");
        let deleted = client
            .kv_get("demo-key-2".to_string())
            .await
            .expect("kv_get after delete should succeed");
        assert_eq!(deleted, None);

        client.shutdown().await.expect("shutdown sdk client");
    }

    #[tokio::test]
    async fn test_sdk_client_kv_set_ttl_missing_key_returns_not_found() {
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Memory);

        let client = SdkClient::new(config);
        client.initialize().await.expect("initialize sdk client");
        let err = client
            .kv_set_ttl("missing-key".to_string(), 10)
            .await
            .expect_err("missing key should return error");
        assert!(matches!(err, crate::error::SdkError::NotFound));
        client.shutdown().await.expect("shutdown sdk client");
    }

    /// SQLite-backed client config for the given app whose storage directory is `dir` (a private
    /// temp dir per test, so tests never share or write the CWD-relative defaults).
    #[cfg(not(target_arch = "wasm32"))]
    fn sqlite_config_in_dir(app_id: i64, dir: &Path) -> SdkConfig {
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Sqlite);
        config.app_id = app_id;
        config.storage_path = Some(dir.to_string_lossy().to_string());
        config
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_kv_roundtrip_with_sqlite_backend() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = sqlite_config_in_dir(SdkConfig::default().app_id, dir.path());
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let key = format!("persist-key-{suffix}");

        let client = SdkClient::new(config);
        client.initialize().await.expect("initialize client");
        client
            .kv_set(key.clone(), vec![5, 4, 3, 2, 1])
            .await
            .expect("kv_set should succeed");
        let loaded = client.kv_get(key).await.expect("kv_get should succeed");
        assert_eq!(loaded, Some(vec![5, 4, 3, 2, 1]));
        let _ = client.shutdown().await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_kv_sqlite_backend_app_id_isolation() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let shared_key = format!("shared-key-{suffix}");
        // All four clients share one storage directory, so one database: the test proves
        // app_id isolation inside the same database, not isolation by separate files.
        let shared_dir = tempfile::tempdir().expect("tempdir");

        let config_a = sqlite_config_in_dir(101, shared_dir.path());
        let client_a = SdkClient::new(config_a);
        client_a.initialize().await.expect("initialize client_a");
        client_a
            .kv_set(shared_key.clone(), vec![1, 0, 1])
            .await
            .expect("client_a kv_set");
        let _ = client_a.shutdown().await;

        let config_b = sqlite_config_in_dir(202, shared_dir.path());
        let client_b = SdkClient::new(config_b);
        client_b.initialize().await.expect("initialize client_b");
        client_b
            .kv_set(shared_key.clone(), vec![2, 0, 2])
            .await
            .expect("client_b kv_set");
        let _ = client_b.shutdown().await;

        let config_a_verify = sqlite_config_in_dir(101, shared_dir.path());
        let client_a_verify = SdkClient::new(config_a_verify);
        client_a_verify
            .initialize()
            .await
            .expect("initialize client_a_verify");
        assert_eq!(
            client_a_verify
                .kv_get(shared_key.clone())
                .await
                .expect("client_a_verify kv_get"),
            Some(vec![1, 0, 1])
        );
        let _ = client_a_verify.shutdown().await;

        let config_b_verify = sqlite_config_in_dir(202, shared_dir.path());
        let client_b_verify = SdkClient::new(config_b_verify);
        client_b_verify
            .initialize()
            .await
            .expect("initialize client_b_verify");
        assert_eq!(
            client_b_verify
                .kv_get(shared_key)
                .await
                .expect("client_b_verify kv_get"),
            Some(vec![2, 0, 2])
        );
        let _ = client_b_verify.shutdown().await;
    }

    /// Names of SDK-owned storage entries in the process CWD with their size and mtime, used to
    /// prove a test did not create or touch the CWD-relative product defaults.
    #[cfg(not(target_arch = "wasm32"))]
    fn cwd_sdk_storage_snapshot() -> Vec<(String, u64, Option<std::time::SystemTime>)> {
        let mut entries: Vec<_> = fs::read_dir(".")
            .expect("read cwd")
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                let owned = name.starts_with("messaging_storage.db")
                    || name.starts_with("updates_storage.db")
                    || name == "file_cache";
                if !owned {
                    return None;
                }
                let meta = entry.metadata().ok()?;
                Some((name, meta.len(), meta.modified().ok()))
            })
            .collect();
        entries.sort();
        entries
    }

    /// D-SDK-FFI-01: `storage_path` is a directory. A SQLite client whose `storage_path` is a
    /// private directory initializes, persists kv data, and keeps every store inside that
    /// directory (`messaging_storage.db`, `updates_storage.db`, `file_cache/`), touching nothing in
    /// the CWD.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_sqlite_storage_path_is_directory_and_keeps_files_inside_it() {
        let cwd_before = cwd_sdk_storage_snapshot();
        let root = tempfile::tempdir().expect("tempdir");
        let storage_dir = root.path().join("sdk-storage");
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Sqlite);
        config.storage_path = Some(storage_dir.to_string_lossy().to_string());

        let client = SdkClient::new(config.clone());
        client
            .initialize()
            .await
            .expect("initialize with a directory storage_path");
        client
            .kv_set("dir-key".to_string(), vec![7, 7, 7])
            .await
            .expect("kv_set");
        let _ = client.shutdown().await;

        let reopened = SdkClient::new(config);
        reopened
            .initialize()
            .await
            .expect("reinitialize from same dir");
        assert_eq!(
            reopened
                .kv_get("dir-key".to_string())
                .await
                .expect("kv_get"),
            Some(vec![7, 7, 7])
        );
        let _ = reopened.shutdown().await;

        assert!(storage_dir.is_dir(), "storage_path directory is created");
        assert!(storage_dir.join("messaging_storage.db").is_file());
        assert!(storage_dir.join("updates_storage.db").is_file());
        assert!(storage_dir.join("file_cache").is_dir());
        assert_eq!(
            cwd_sdk_storage_snapshot(),
            cwd_before,
            "no SDK storage file may be created or modified in the CWD"
        );
    }

    /// D-SDK-FFI-01: an app that still passes a database *file* as `storage_path` gets a clear
    /// `ConfigurationError` ("storage_path must be a directory") and its file is left untouched.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_rejects_existing_file_as_storage_path() {
        let root = tempfile::tempdir().expect("tempdir");
        let legacy_file = root.path().join("legacy-storage");
        fs::write(&legacy_file, b"SQLite format 3\0").expect("write legacy file");
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Sqlite);
        config.storage_path = Some(legacy_file.to_string_lossy().to_string());

        let client = SdkClient::new(config);
        let err = client
            .initialize()
            .await
            .expect_err("a file storage_path must be rejected");
        assert!(
            matches!(err, crate::error::SdkError::ConfigurationError),
            "got {err:?}"
        );
        let detail = crate::error::last_error_detail().unwrap_or_default();
        assert!(
            detail.contains("storage_path must be a directory"),
            "detail: {detail}"
        );
        assert_eq!(
            fs::read(&legacy_file).expect("legacy file still readable"),
            b"SQLite format 3\0"
        );
    }

    /// D-SDK-FFI-01: a database file *name* (pre-2026-10-28 style, e.g. `.../updates.db`) is
    /// rejected even when the file does not exist yet, so fresh installs and upgrades behave alike.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_sdk_client_rejects_database_file_name_as_storage_path() {
        let root = tempfile::tempdir().expect("tempdir");
        let file_like = root.path().join("updates.db");
        let mut config = SdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.preferred_storage_backend = Some(StorageBackendType::Sqlite);
        config.storage_path = Some(file_like.to_string_lossy().to_string());

        let err = SdkClient::new(config)
            .initialize()
            .await
            .expect_err("a database file name must be rejected");
        assert!(matches!(err, crate::error::SdkError::ConfigurationError));
        let detail = crate::error::last_error_detail().unwrap_or_default();
        assert!(
            detail.contains("storage_path must be a directory"),
            "detail: {detail}"
        );
        assert!(
            !file_like.exists(),
            "nothing is created for a rejected path"
        );
    }

    /// D-SDK-FFI-01: the SQLite conversion derives both databases inside the directory.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_sdk_config_conversion_derives_databases_inside_storage_dir() {
        let mut ffi_config = SdkConfig::default();
        ffi_config.preferred_storage_backend = Some(StorageBackendType::Sqlite);
        ffi_config.storage_path = Some("/data/app/sdk".to_string());
        let core_config = core::SdkConfig::from(ffi_config);
        assert_eq!(core_config.storage_path.as_deref(), Some("/data/app/sdk"));
        match core_config.storage_backend {
            Some(core::StorageBackend::Rusqlite { path }) => {
                assert_eq!(path, "/data/app/sdk/messaging_storage.db")
            }
            other => panic!("unexpected storage backend {other:?}"),
        }
        match core_config.updates_storage_backend {
            Some(core::updates::UpdatesStorageBackend::Rusqlite { path }) => {
                assert_eq!(path, "/data/app/sdk/updates_storage.db")
            }
            other => panic!("unexpected updates backend {other:?}"),
        }
    }

    /// D-SDK-FFI-01: the messaging-client updates store also lives inside the directory.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_ffi_updates_storage_backend_uses_updates_db_inside_storage_dir() {
        for preferred in [Some(StorageBackendType::Sqlite), None] {
            match ffi_updates_storage_backend(preferred, Some("/data/app/sdk".to_string())) {
                core::updates::UpdatesStorageBackend::Rusqlite { path } => {
                    assert_eq!(path, "/data/app/sdk/updates_storage.db")
                }
                other => panic!("unexpected updates backend {other:?}"),
            }
        }
        match ffi_updates_storage_backend(
            Some(StorageBackendType::Sqlite),
            Some(":memory:".to_string()),
        ) {
            core::updates::UpdatesStorageBackend::Rusqlite { path } => assert_eq!(path, ":memory:"),
            other => panic!("unexpected updates backend {other:?}"),
        }
    }

    /// D-SDK-FFI-01: with a directory `storage_path`, `clear_cache` removes only `file_cache/`
    /// and `clear_all_data` removes only SDK-owned entries, never host files in the directory.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_clear_cache_and_clear_all_data_only_touch_sdk_owned_entries() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path();
        fs::create_dir_all(dir.join("file_cache")).unwrap();
        fs::write(dir.join("file_cache").join("blob"), b"cached").unwrap();
        fs::write(dir.join("messaging_storage.db"), b"m").unwrap();
        fs::write(dir.join("updates_storage.db"), b"u").unwrap();
        fs::write(dir.join("host-owned.txt"), b"keep").unwrap();
        let mut config = SdkConfig::default();
        config.storage_path = Some(dir.to_string_lossy().to_string());
        let client = SdkClient::new(config);

        let stats = client.get_storage_stats().await;
        assert_eq!(stats.file_count, 3, "host file is not counted");

        client.clear_cache().await.expect("clear_cache");
        assert!(!dir.join("file_cache").exists());
        assert!(dir.join("messaging_storage.db").exists());
        assert!(dir.join("host-owned.txt").exists());

        client.clear_all_data().await.expect("clear_all_data");
        assert!(!dir.join("messaging_storage.db").exists());
        assert!(!dir.join("updates_storage.db").exists());
        assert!(dir.join("host-owned.txt").exists(), "host file survives");
    }
}
