//! Platform Adapter for Native and WASM
//!
//! This module provides platform-specific implementations that abstract the differences
//! between native and WASM environments while providing a unified interface.
//!
//! Requirements:
//! - 2.1: Native platforms use TCP transport with full im-protocol features and Redb storage
//! - 2.2: WASM platforms use WebSocket transport with browser-compatible subset and IndexedDB storage
//! - 7.1: Native platforms use TCP transport with im-protocol's native networking
//! - 7.2: Web platforms use WebSocket transport with im-protocol's web compatibility layer
//! - 7.3: Platform switching maintains message continuity and encryption key consistency
//! - 7.4: Transport failures gracefully fallback and retry using im-protocol's resilience mechanisms

use async_trait::async_trait;
#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
use im_protocol::client::storage::{
    ClientStorage as ImClientStorage, DeviceInfo as ImDeviceInfo, IndexedDbClientStorage,
    SessionKey as ImSessionKey,
};
use im_protocol::client::ResponseCallback;
use im_protocol::protocol::{
    api_response, dc_option, encrypted_message, group_call_message, input_group_call, peer,
    text_with_entities, uk_message, uk_update, uk_updates, ApiError, ApiMethodId, ApiResponse,
    Config, DcEndpointRoleValue, DcOptionsSnapshot, DcTransportTypeValue, EncryptedMessage,
    HelpGetConfigRequest, HelpGetConfigResponse, HelpGetDcOptionsRequest, HelpGetDcOptionsResponse,
    InputGroupCall, MessageServiceCtor, TextWithEntities, UkMessage, UkUpdate, UkUpdates,
};
use prost::Message as ProstMessage;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, RwLock};
use tracing::{debug, info, warn};

use crate::errors::{Result, SdkError};
use crate::im_protocol_adapter::ProtocolClientRuntime;
use crate::messaging_client::{
    ClientDeviceInfo, ClientStats, ConnectionState, Message, MessageHistoryPage,
    MessagingClientConfig,
};
use crate::time::timeout;
use crate::transport_manager::TransportConfig;

fn protocol_client_config_from_messaging(
    config: &MessagingClientConfig,
) -> im_protocol::client::ClientConfig {
    let mut client_config = im_protocol::client::ClientConfig::default();
    client_config.device_model = config.device_name.clone();
    client_config.system_version = match get_current_platform() {
        PlatformType::Native => std::env::consts::OS.to_string(),
        PlatformType::Wasm => "wasm32".to_string(),
    };
    client_config.app_version = env!("CARGO_PKG_VERSION").to_string();
    client_config.system_lang_code = std::env::var("LANG")
        .ok()
        .and_then(|value| value.split('.').next().map(str::to_string))
        .map(|value| value.replace('_', "-"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en-US".to_string());
    client_config.lang_pack = "default".to_string();
    client_config.lang_code = client_config
        .system_lang_code
        .split('-')
        .next()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("en")
        .to_string();
    client_config
}

/// Platform-specific configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformConfig {
    /// Server URL for connections
    pub server_url: String,

    /// Connection timeout in milliseconds
    pub connection_timeout_ms: u64,

    /// Maximum retry attempts
    pub max_retry_attempts: u32,

    /// Retry delay in milliseconds
    pub retry_delay_ms: u64,

    /// Platform-specific storage path (native only)
    pub storage_path: Option<String>,

    /// Platform-specific database name (WASM only)
    pub database_name: Option<String>,

    /// Enable debug logging
    pub debug_logging: bool,
}

impl Default for PlatformConfig {
    fn default() -> Self {
        Self {
            server_url: "ws://localhost:8081".to_string(),
            connection_timeout_ms: 30000,
            max_retry_attempts: 3,
            retry_delay_ms: 5000,
            storage_path: None,
            database_name: Some("mp_messaging".to_string()),
            debug_logging: false,
        }
    }
}

/// Platform type enumeration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlatformType {
    /// Native platform (supports TCP, full features, Redb storage)
    Native,
    /// WASM platform (WebSocket only, browser subset, IndexedDB storage)
    Wasm,
}

/// Platform capabilities
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    /// Platform type
    pub platform_type: PlatformType,

    /// Supports TCP connections
    pub supports_tcp: bool,

    /// Supports WebSocket connections
    pub supports_websocket: bool,

    /// Supports server functionality
    pub supports_server: bool,

    /// Default storage backend
    pub default_storage: String,

    /// Supported transport protocols
    pub supported_transports: Vec<String>,

    /// Maximum concurrent connections
    pub max_connections: Option<u32>,

    /// Supports file system access
    pub supports_filesystem: bool,
}

/// Transport type for platform-specific connections
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportType {
    /// TCP transport (native only)
    Tcp,
    /// WebSocket transport (both platforms)
    WebSocket,
}

/// Storage type for platform-specific persistence
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageType {
    /// Redb embedded database (native only)
    Redb,
    /// IndexedDB browser storage (WASM only)
    IndexedDb,
    /// In-memory storage (fallback)
    InMemory,
}

fn default_client_stats() -> ClientStats {
    ClientStats {
        messages_sent: 0,
        messages_received: 0,
        uptime_ms: 0,
        reconnect_attempts: 0,
        last_connected: None,
        connection_state: ConnectionState::Disconnected,
    }
}

const PLATFORM_STORAGE_CURSOR_VERSION_V1: &str = "v1";
const PLATFORM_STORAGE_CURSOR_VERSION_V2: &str = "v2";
const PLATFORM_STORAGE_CURSOR_VERSION: &str = PLATFORM_STORAGE_CURSOR_VERSION_V1;
const UK_METHOD_HELP_GETCONFIG: i32 = ApiMethodId::ApiHelpGetconfig as i32;
const UK_METHOD_HELP_GETDCOPTIONS: i32 = ApiMethodId::ApiHelpGetdcoptions as i32;
const DC_OPTIONS_CACHE_KEY_PREFIX: &str = "dc_options_snapshot:v1";
const DC_OPTIONS_CACHE_RECORD_VERSION: u8 = 1;
const DC_OPTIONS_CACHE_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
#[cfg(not(target_arch = "wasm32"))]
const DC_OPTIONS_CACHE_NATIVE_STORAGE_PATH: &str = "./messaging.db";
#[cfg(target_arch = "wasm32")]
const DC_OPTIONS_CACHE_WASM_DB_NAME: &str = "mp_messaging";

#[derive(Debug, Clone, PartialEq)]
struct PersistedDcOptionsSnapshot {
    snapshot: DcOptionsSnapshot,
    updated_at_ms: i64,
}

#[derive(Debug, Clone)]
struct DcDiscoveryResult {
    preferred_transport: Option<TransportType>,
    discovered_server_url: Option<String>,
    snapshot: Option<DcOptionsSnapshot>,
}

enum RpcCallbackOutcome {
    Success(Vec<u8>),
    Error { code: i32, message: String },
    Timeout,
}

struct OneshotResponseCallback {
    sender: Mutex<Option<oneshot::Sender<RpcCallbackOutcome>>>,
}

impl OneshotResponseCallback {
    fn new(sender: oneshot::Sender<RpcCallbackOutcome>) -> Self {
        Self {
            sender: Mutex::new(Some(sender)),
        }
    }

    fn complete(&self, outcome: RpcCallbackOutcome) {
        if let Ok(mut guard) = self.sender.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(outcome);
            }
        }
    }
}

fn format_api_error(error: &ApiError) -> String {
    if error.details.trim().is_empty() {
        error.message.clone()
    } else {
        format!("{}: {}", error.message, error.details)
    }
}

impl ResponseCallback for OneshotResponseCallback {
    fn on_success(&self, response: &ApiResponse) {
        let outcome = match response.result.as_ref() {
            Some(api_response::Result::Data(data)) => RpcCallbackOutcome::Success(data.clone()),
            Some(api_response::Result::Error(error)) => RpcCallbackOutcome::Error {
                code: error.code,
                message: format_api_error(error),
            },
            None => RpcCallbackOutcome::Error {
                code: 500,
                message: "missing rpc response payload".into(),
            },
        };
        self.complete(outcome);
    }

    fn on_error(&self, error: &ApiError) {
        self.complete(RpcCallbackOutcome::Error {
            code: error.code,
            message: format_api_error(error),
        });
    }

    fn on_timeout(&self) {
        self.complete(RpcCallbackOutcome::Timeout);
    }
}

fn dc_options_cache_key(server_url: &str, supports_tcp: bool) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    server_url.trim().to_ascii_lowercase().hash(&mut hasher);
    let server_key = hasher.finish();
    let platform = if supports_tcp { "native" } else { "wasm" };
    format!("{DC_OPTIONS_CACHE_KEY_PREFIX}:{platform}:{server_key:016x}")
}

fn encode_persisted_dc_options_snapshot(record: &PersistedDcOptionsSnapshot) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(1 + std::mem::size_of::<i64>() + 64);
    encoded.push(DC_OPTIONS_CACHE_RECORD_VERSION);
    encoded.extend_from_slice(&record.updated_at_ms.to_le_bytes());
    encoded.extend(record.snapshot.encode_to_vec());
    encoded
}

fn decode_persisted_dc_options_snapshot(raw: &[u8]) -> Option<PersistedDcOptionsSnapshot> {
    if raw.len() < 1 + std::mem::size_of::<i64>() {
        return None;
    }
    if raw[0] != DC_OPTIONS_CACHE_RECORD_VERSION {
        return None;
    }
    let mut updated_at_bytes = [0u8; 8];
    updated_at_bytes.copy_from_slice(&raw[1..9]);
    let updated_at_ms = i64::from_le_bytes(updated_at_bytes);
    let snapshot = DcOptionsSnapshot::decode(&raw[9..]).ok()?;
    Some(PersistedDcOptionsSnapshot {
        snapshot,
        updated_at_ms,
    })
}

fn persisted_dc_options_snapshot_is_expired(
    record: &PersistedDcOptionsSnapshot,
    now_ms: i64,
) -> bool {
    if now_ms.saturating_sub(record.updated_at_ms) > DC_OPTIONS_CACHE_MAX_AGE_MS {
        return true;
    }

    if record.snapshot.expires_at > 0 {
        let now_sec = now_ms / 1000;
        if now_sec >= record.snapshot.expires_at {
            return true;
        }
    }

    false
}

async fn save_cached_dc_snapshot<S: PlatformStorage + ?Sized>(
    storage: &S,
    cache_key: &str,
    snapshot: &DcOptionsSnapshot,
    now_ms: i64,
) -> Result<()> {
    let payload = encode_persisted_dc_options_snapshot(&PersistedDcOptionsSnapshot {
        snapshot: snapshot.clone(),
        updated_at_ms: now_ms,
    });
    storage.store_session_data(cache_key, &payload).await
}

async fn load_cached_dc_snapshot<S: PlatformStorage + ?Sized>(
    storage: &S,
    cache_key: &str,
    now_ms: i64,
) -> Option<DcOptionsSnapshot> {
    let payload = storage.load_session_data(cache_key).await.ok().flatten()?;
    let record = decode_persisted_dc_options_snapshot(&payload)?;
    if persisted_dc_options_snapshot_is_expired(&record, now_ms) {
        let _ = storage.delete_session_data(cache_key).await;
        return None;
    }
    Some(record.snapshot)
}

async fn call_runtime_with_response<TReq, TResp>(
    runtime: &ProtocolClientRuntime,
    method_id: i32,
    request: TReq,
) -> Result<TResp>
where
    TReq: ProstMessage,
    TResp: ProstMessage + Default,
{
    let (sender, receiver) = oneshot::channel();
    let callback: Box<dyn ResponseCallback> = Box::new(OneshotResponseCallback::new(sender));
    let client = runtime.client();
    let request_id = client
        .send_request(method_id, request.encode_to_vec(), Some(callback))
        .await
        .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))?;

    match timeout(std::time::Duration::from_secs(15), receiver).await {
        Ok(Ok(RpcCallbackOutcome::Success(data))) => {
            TResp::decode(data.as_slice()).map_err(|err| {
                SdkError::Serialization(format!(
                    "failed to decode rpc response (method_id={}): {}",
                    method_id, err
                ))
            })
        }
        Ok(Ok(RpcCallbackOutcome::Error { code, message })) => Err(SdkError::Api { code, message }),
        Ok(Ok(RpcCallbackOutcome::Timeout)) => {
            let _ = client.rpc_client().cancel_request(request_id);
            Err(SdkError::Network(format!(
                "rpc timeout: method_id={}, request_id={}",
                method_id, request_id
            )))
        }
        Ok(Err(_)) => Err(SdkError::InternalError(format!(
            "rpc callback dropped: method_id={}, request_id={}",
            method_id, request_id
        ))),
        Err(_) => {
            let _ = client.rpc_client().cancel_request(request_id);
            Err(SdkError::Network(format!(
                "rpc response wait timeout: method_id={}, request_id={}",
                method_id, request_id
            )))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlatformStorageSegmentCursorHint {
    segment_index: usize,
    entry_offset: usize,
    total_entries: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlatformStorageCursor {
    offset: usize,
    segment_hint: Option<PlatformStorageSegmentCursorHint>,
}

fn encode_platform_storage_cursor(offset: usize) -> String {
    format!("{}:{}", PLATFORM_STORAGE_CURSOR_VERSION, offset)
}

#[cfg(any(
    test,
    all(target_arch = "wasm32", feature = "client-storage-indexeddb")
))]
fn encode_platform_storage_segment_cursor(
    offset: usize,
    hint: PlatformStorageSegmentCursorHint,
) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        PLATFORM_STORAGE_CURSOR_VERSION_V2,
        offset,
        hint.segment_index,
        hint.entry_offset,
        hint.total_entries
    )
}

fn parse_platform_storage_cursor_usize(raw_value: &str, raw_cursor: &str) -> Result<usize> {
    raw_value.parse::<usize>().map_err(|_| {
        SdkError::validation(format!(
            "Invalid platform storage cursor value: '{}'",
            raw_cursor
        ))
    })
}

fn decode_platform_storage_cursor_state(cursor: Option<&str>) -> Result<PlatformStorageCursor> {
    let Some(raw_cursor) = cursor else {
        return Ok(PlatformStorageCursor {
            offset: 0,
            segment_hint: None,
        });
    };

    let trimmed = raw_cursor.trim();
    if trimmed.is_empty() {
        return Ok(PlatformStorageCursor {
            offset: 0,
            segment_hint: None,
        });
    }

    let parts: Vec<&str> = trimmed.split(':').collect();
    match parts.as_slice() {
        [version, offset_raw]
            if *version == PLATFORM_STORAGE_CURSOR_VERSION_V1 && !offset_raw.is_empty() =>
        {
            let offset = parse_platform_storage_cursor_usize(offset_raw, raw_cursor)?;
            Ok(PlatformStorageCursor {
                offset,
                segment_hint: None,
            })
        }
        [version, offset_raw, segment_raw, entry_raw, total_raw]
            if *version == PLATFORM_STORAGE_CURSOR_VERSION_V2
                && !offset_raw.is_empty()
                && !segment_raw.is_empty()
                && !entry_raw.is_empty()
                && !total_raw.is_empty() =>
        {
            let offset = parse_platform_storage_cursor_usize(offset_raw, raw_cursor)?;
            let segment_index = parse_platform_storage_cursor_usize(segment_raw, raw_cursor)?;
            let entry_offset = parse_platform_storage_cursor_usize(entry_raw, raw_cursor)?;
            let total_entries = parse_platform_storage_cursor_usize(total_raw, raw_cursor)?;
            Ok(PlatformStorageCursor {
                offset,
                segment_hint: Some(PlatformStorageSegmentCursorHint {
                    segment_index,
                    entry_offset,
                    total_entries,
                }),
            })
        }
        _ => Err(SdkError::validation(format!(
            "Invalid platform storage cursor format: '{}'",
            raw_cursor
        ))),
    }
}

fn decode_platform_storage_cursor(cursor: Option<&str>) -> Result<usize> {
    Ok(decode_platform_storage_cursor_state(cursor)?.offset)
}

fn build_platform_storage_page(
    history: Vec<Message>,
    offset: usize,
    limit: usize,
) -> MessageHistoryPage {
    if offset >= history.len() {
        return MessageHistoryPage {
            messages: Vec::new(),
            next_cursor: None,
        };
    }

    let end = offset.saturating_add(limit).min(history.len());
    let page_messages = history[offset..end].to_vec();
    let has_more = history.len() > end;
    let next_cursor = has_more.then(|| encode_platform_storage_cursor(end));

    MessageHistoryPage {
        messages: page_messages,
        next_cursor,
    }
}

#[cfg(any(
    test,
    all(target_arch = "wasm32", feature = "client-storage-indexeddb")
))]
fn next_cursor_after_index_scan(scan_index: usize, total_entries: usize) -> Option<String> {
    (scan_index < total_entries).then(|| encode_platform_storage_cursor(scan_index))
}

#[cfg(any(
    test,
    all(target_arch = "wasm32", feature = "client-storage-indexeddb")
))]
fn next_cursor_after_segment_scan(
    offset: usize,
    hint: PlatformStorageSegmentCursorHint,
) -> Option<String> {
    // Only advance the cursor if there are more entries beyond the hinted segment.
    if offset < hint.total_entries {
        Some(encode_platform_storage_segment_cursor(offset, hint))
    } else {
        None
    }
}

fn is_connected_state(state: &ConnectionState) -> bool {
    matches!(
        state,
        ConnectionState::Connected | ConnectionState::Authenticated
    )
}

fn validate_server_url(server_url: &str, supports_tcp: bool) -> Result<()> {
    let normalized = server_url.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(SdkError::invalid_input("server_url must not be empty"));
    }

    if normalized.starts_with("ws://") || normalized.starts_with("wss://") {
        return Ok(());
    }

    if normalized.starts_with("tcp://") {
        if supports_tcp {
            return Ok(());
        }
        return Err(SdkError::invalid_input(
            "TCP server_url is not supported on this platform",
        ));
    }

    Err(SdkError::invalid_input(
        "Unsupported server_url scheme, expected ws://, wss://, or tcp://",
    ))
}

fn transport_type_from_dc_transport(transport: Option<i32>) -> Option<TransportType> {
    match DcTransportTypeValue::try_from(transport?) {
        Ok(DcTransportTypeValue::DcTransportTypeTcp) => Some(TransportType::Tcp),
        Ok(DcTransportTypeValue::DcTransportTypeWebsocket) => Some(TransportType::WebSocket),
        _ => None,
    }
}

fn pick_im_dc_option(snapshot: &DcOptionsSnapshot) -> Option<im_protocol::protocol::DcOptionCtor> {
    snapshot
        .options
        .iter()
        .filter_map(|option| match option.kind.as_ref() {
            Some(dc_option::Kind::DcOption(value)) => Some(value.clone()),
            _ => None,
        })
        .filter(|value| value.enabled.unwrap_or(true))
        .filter(|value| {
            matches!(
                value
                    .endpoint_role
                    .and_then(|raw| DcEndpointRoleValue::try_from(raw).ok()),
                Some(DcEndpointRoleValue::DcEndpointRoleIm)
            )
        })
        .min_by_key(|value| value.priority.unwrap_or(i32::MAX))
}

fn normalize_dc_snapshot_from_config(config: Option<Config>) -> Option<DcOptionsSnapshot> {
    let ctor = config?.kind.and_then(|kind| match kind {
        im_protocol::protocol::config::Kind::Config(value) => Some(value),
    })?;
    let now = crate::time::utc_now().timestamp();
    Some(DcOptionsSnapshot {
        this_dc: ctor.this_dc,
        expires_at: i64::from(ctor.expires),
        version: now,
        options: ctor.dc_options,
        file_fs_capability: None,
    })
}

fn build_server_url_from_dc_option(option: &im_protocol::protocol::DcOptionCtor) -> Option<String> {
    let transport = transport_type_from_dc_transport(option.transport_type)?;
    let host = option
        .host
        .as_ref()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| option.ip_address.trim().to_string());
    if host.is_empty() {
        return None;
    }
    if option.port <= 0 {
        return None;
    }
    let scheme = match transport {
        TransportType::Tcp => "tcp",
        TransportType::WebSocket => {
            if option.use_tls.unwrap_or(false) {
                "wss"
            } else {
                "ws"
            }
        }
    };
    let path = option
        .path
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or("");
    if path.is_empty() {
        Some(format!("{scheme}://{host}:{}", option.port))
    } else if path.starts_with('/') {
        Some(format!("{scheme}://{host}:{}{}", option.port, path))
    } else {
        Some(format!("{scheme}://{host}:{}/{}", option.port, path))
    }
}

fn apply_dc_discovery(
    base_server_url: &str,
    supports_tcp: bool,
    snapshot: Option<DcOptionsSnapshot>,
) -> DcDiscoveryResult {
    if let Some(snapshot) = snapshot {
        if let Some(option) = pick_im_dc_option(&snapshot) {
            let preferred_transport = transport_type_from_dc_transport(option.transport_type)
                .filter(|transport| supports_tcp || *transport == TransportType::WebSocket);
            let discovered_server_url = build_server_url_from_dc_option(&option).filter(|url| {
                let normalized = url.trim().to_ascii_lowercase();
                if normalized.starts_with("tcp://") {
                    supports_tcp
                } else {
                    normalized.starts_with("ws://") || normalized.starts_with("wss://")
                }
            });
            return DcDiscoveryResult {
                preferred_transport,
                discovered_server_url,
                snapshot: Some(snapshot),
            };
        }
        return DcDiscoveryResult {
            preferred_transport: None,
            discovered_server_url: None,
            snapshot: Some(snapshot),
        };
    }
    DcDiscoveryResult {
        preferred_transport: None,
        discovered_server_url: Some(base_server_url.to_string()),
        snapshot: None,
    }
}

fn apply_discovery_to_transport_config(
    transport_config: &mut TransportConfig,
    discovery: &DcDiscoveryResult,
) {
    if let Some(url) = discovery.discovered_server_url.as_ref() {
        transport_config.server_url = url.clone();
    }
    if let Some(transport) = discovery.preferred_transport.clone() {
        transport_config.preferred_transport = Some(transport);
    }
}

async fn discover_dc_options_from_runtime(
    runtime: &ProtocolClientRuntime,
    server_url: &str,
    supports_tcp: bool,
) -> Result<DcDiscoveryResult> {
    let snapshot =
        match call_runtime_with_response::<HelpGetDcOptionsRequest, HelpGetDcOptionsResponse>(
            runtime,
            UK_METHOD_HELP_GETDCOPTIONS,
            HelpGetDcOptionsRequest {},
        )
        .await
        {
            Ok(response) => response.result,
            Err(help_dc_err) => {
                warn!(
                    "help.getDcOptions failed: {}; fallback to help.getConfig + file.getFsConfig",
                    help_dc_err
                );
                let config_response = call_runtime_with_response::<
                    HelpGetConfigRequest,
                    HelpGetConfigResponse,
                >(
                    runtime, UK_METHOD_HELP_GETCONFIG, HelpGetConfigRequest {}
                )
                .await?;
                normalize_dc_snapshot_from_config(config_response.result)
            }
        };

    let discovery = apply_dc_discovery(server_url, supports_tcp, snapshot);
    if let Some(snapshot) = &discovery.snapshot {
        let bucket_count = snapshot
            .file_fs_capability
            .as_ref()
            .map(|value| value.buckets.len())
            .unwrap_or(0);
        info!(
            "dc discovery snapshot loaded: this_dc={}, options={}, file_fs_buckets={}",
            snapshot.this_dc,
            snapshot.options.len(),
            bucket_count
        );
    }
    Ok(discovery)
}

#[cfg(not(target_arch = "wasm32"))]
async fn load_cached_dc_snapshot_for_platform(
    server_url: &str,
    supports_tcp: bool,
) -> Option<DcOptionsSnapshot> {
    let storage = NativeRedbStorage::new(DC_OPTIONS_CACHE_NATIVE_STORAGE_PATH)
        .await
        .ok()?;
    let cache_key = dc_options_cache_key(server_url, supports_tcp);
    let now_ms = crate::time::utc_now().timestamp_millis();
    load_cached_dc_snapshot(&storage, &cache_key, now_ms).await
}

#[cfg(target_arch = "wasm32")]
async fn load_cached_dc_snapshot_for_platform(
    server_url: &str,
    supports_tcp: bool,
) -> Option<DcOptionsSnapshot> {
    let storage = WasmIndexedDbStorage::new(DC_OPTIONS_CACHE_WASM_DB_NAME)
        .await
        .ok()?;
    let cache_key = dc_options_cache_key(server_url, supports_tcp);
    let now_ms = crate::time::utc_now().timestamp_millis();
    load_cached_dc_snapshot(&storage, &cache_key, now_ms).await
}

#[cfg(not(target_arch = "wasm32"))]
async fn persist_dc_snapshot_for_platform(
    server_url: &str,
    supports_tcp: bool,
    snapshot: &DcOptionsSnapshot,
) {
    let Ok(storage) = NativeRedbStorage::new(DC_OPTIONS_CACHE_NATIVE_STORAGE_PATH).await else {
        return;
    };
    let cache_key = dc_options_cache_key(server_url, supports_tcp);
    let now_ms = crate::time::utc_now().timestamp_millis();
    if let Err(err) = save_cached_dc_snapshot(&storage, &cache_key, snapshot, now_ms).await {
        warn!("persist dc options snapshot failed: {}", err);
    }
}

#[cfg(target_arch = "wasm32")]
async fn persist_dc_snapshot_for_platform(
    server_url: &str,
    supports_tcp: bool,
    snapshot: &DcOptionsSnapshot,
) {
    let Ok(storage) = WasmIndexedDbStorage::new(DC_OPTIONS_CACHE_WASM_DB_NAME).await else {
        return;
    };
    let cache_key = dc_options_cache_key(server_url, supports_tcp);
    let now_ms = crate::time::utc_now().timestamp_millis();
    if let Err(err) = save_cached_dc_snapshot(&storage, &cache_key, snapshot, now_ms).await {
        warn!("persist dc options snapshot failed: {}", err);
    }
}

fn timestamp_millis_from_seconds(seconds: i32) -> i64 {
    i64::from(seconds).saturating_mul(1000)
}

fn message_identity(message: &Message) -> (i64, i64, i64) {
    (message.id, message.from_user, message.to_user)
}

fn message_dedup_key(message: &Message) -> (i64, i64, i64, i64, i32, u64) {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    message.content.hash(&mut hasher);
    (
        message.id,
        message.from_user,
        message.to_user,
        message.timestamp,
        message.message_type,
        hasher.finish(),
    )
}

fn upsert_message_by_identity(messages: &mut Vec<Message>, message: Message) {
    if let Some(existing) = messages
        .iter_mut()
        .find(|existing| message_identity(existing) == message_identity(&message))
    {
        *existing = message;
    } else {
        messages.push(message);
    }
}

#[derive(Debug, Clone)]
struct MessageDeleteRule {
    message_ids: HashSet<i64>,
    peer_hint: Option<i64>,
    delete_before_id: Option<i64>,
}

#[derive(Debug, Clone)]
struct MessageReadRule {
    message_ids: HashSet<i64>,
    max_id: Option<i64>,
    max_timestamp_ms: Option<i64>,
    peer_hint: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MessageIdRemapRule {
    from_message_id: i64,
    to_message_id: i64,
}

fn message_ids_from_i32(ids: &[i32]) -> HashSet<i64> {
    ids.iter().map(|value| i64::from(*value)).collect()
}

fn input_group_call_id(call: Option<&InputGroupCall>) -> Option<i64> {
    match call?.kind.as_ref() {
        Some(input_group_call::Kind::InputGroupCall(value)) => Some(value.id),
        Some(input_group_call::Kind::InputGroupCallInviteMessage(value)) => {
            Some(i64::from(value.msg_id))
        }
        Some(input_group_call::Kind::InputGroupCallSlug(_)) | None => None,
    }
}

fn message_delete_rules_from_uk_update(update: &UkUpdate) -> Vec<MessageDeleteRule> {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateDeleteMessages(value)) => vec![MessageDeleteRule {
            message_ids: message_ids_from_i32(&value.messages),
            peer_hint: None,
            delete_before_id: None,
        }],
        Some(uk_update::Kind::UpdateDeleteScheduledMessages(value)) => vec![MessageDeleteRule {
            message_ids: value
                .messages
                .iter()
                .chain(value.sent_messages.iter())
                .map(|message_id| i64::from(*message_id))
                .collect(),
            peer_hint: peer_primary_id(value.peer.as_ref()),
            delete_before_id: None,
        }],
        Some(uk_update::Kind::UpdateDeleteQuickReplyMessages(value)) => vec![MessageDeleteRule {
            message_ids: message_ids_from_i32(&value.messages),
            peer_hint: None,
            delete_before_id: None,
        }],
        Some(uk_update::Kind::UpdateDeleteChannelMessages(value)) => vec![MessageDeleteRule {
            message_ids: message_ids_from_i32(&value.messages),
            peer_hint: Some(value.channel_id),
            delete_before_id: None,
        }],
        Some(uk_update::Kind::UpdateDeleteGroupCallMessages(value)) => vec![MessageDeleteRule {
            message_ids: message_ids_from_i32(&value.messages),
            peer_hint: input_group_call_id(value.call.as_ref()),
            delete_before_id: None,
        }],
        Some(uk_update::Kind::UpdateBotDeleteBusinessMessage(value)) => vec![MessageDeleteRule {
            message_ids: message_ids_from_i32(&value.messages),
            peer_hint: peer_primary_id(value.peer.as_ref()),
            delete_before_id: None,
        }],
        Some(uk_update::Kind::UpdateChannelAvailableMessages(value)) => vec![MessageDeleteRule {
            message_ids: HashSet::new(),
            peer_hint: Some(value.channel_id),
            delete_before_id: Some(i64::from(value.available_min_id)),
        }],
        _ => Vec::new(),
    }
}

fn message_delete_rules_from_uk_updates(updates: &UkUpdates) -> Vec<MessageDeleteRule> {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShort(value)) => value
            .update
            .as_ref()
            .map(message_delete_rules_from_uk_update)
            .unwrap_or_default(),
        Some(uk_updates::Kind::Updates(value)) => value
            .updates
            .iter()
            .flat_map(message_delete_rules_from_uk_update)
            .collect(),
        Some(uk_updates::Kind::UpdatesCombined(value)) => value
            .updates
            .iter()
            .flat_map(message_delete_rules_from_uk_update)
            .collect(),
        _ => Vec::new(),
    }
}

fn message_read_rules_from_uk_update(update: &UkUpdate) -> Vec<MessageReadRule> {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateReadHistoryInbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.max_id)),
            max_timestamp_ms: None,
            peer_hint: peer_primary_id(value.peer.as_ref()),
        }],
        Some(uk_update::Kind::UpdateReadHistoryOutbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.max_id)),
            max_timestamp_ms: None,
            peer_hint: peer_primary_id(value.peer.as_ref()),
        }],
        Some(uk_update::Kind::UpdateReadMessagesContents(value)) => {
            vec![MessageReadRule {
                message_ids: message_ids_from_i32(&value.messages),
                max_id: None,
                max_timestamp_ms: None,
                peer_hint: None,
            }]
        }
        Some(uk_update::Kind::UpdateBotCallbackQuery(value)) => {
            let message_id = i64::from(value.msg_id);
            if message_id <= 0 {
                Vec::new()
            } else {
                vec![MessageReadRule {
                    message_ids: HashSet::from([message_id]),
                    max_id: None,
                    max_timestamp_ms: None,
                    peer_hint: peer_primary_id(value.peer.as_ref()),
                }]
            }
        }
        Some(uk_update::Kind::UpdateBusinessBotCallbackQuery(value)) => value
            .message
            .as_ref()
            .and_then(message_read_rule_from_uk_message)
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateReadChannelInbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.max_id)),
            max_timestamp_ms: None,
            peer_hint: Some(value.channel_id),
        }],
        Some(uk_update::Kind::UpdateReadChannelOutbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.max_id)),
            max_timestamp_ms: None,
            peer_hint: Some(value.channel_id),
        }],
        Some(uk_update::Kind::UpdateReadChannelDiscussionInbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.read_max_id)),
            max_timestamp_ms: None,
            peer_hint: Some(value.channel_id),
        }],
        Some(uk_update::Kind::UpdateReadChannelDiscussionOutbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.read_max_id)),
            max_timestamp_ms: None,
            peer_hint: Some(value.channel_id),
        }],
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(value)) => {
            let message_ids = message_ids_from_i32(&value.messages);
            let max_id = value
                .top_msg_id
                .map(i64::from)
                .or_else(|| value.messages.iter().copied().max().map(i64::from));
            vec![MessageReadRule {
                message_ids,
                max_id,
                max_timestamp_ms: None,
                peer_hint: peer_primary_id(value.saved_peer_id.as_ref()).or(Some(value.channel_id)),
            }]
        }
        Some(uk_update::Kind::UpdateReadMonoForumInbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.read_max_id)),
            max_timestamp_ms: None,
            peer_hint: peer_primary_id(value.saved_peer_id.as_ref()).or(Some(value.channel_id)),
        }],
        Some(uk_update::Kind::UpdateReadMonoForumOutbox(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: Some(i64::from(value.read_max_id)),
            max_timestamp_ms: None,
            peer_hint: peer_primary_id(value.saved_peer_id.as_ref()).or(Some(value.channel_id)),
        }],
        Some(uk_update::Kind::UpdateEncryptedMessagesRead(value)) => vec![MessageReadRule {
            message_ids: HashSet::new(),
            max_id: None,
            max_timestamp_ms: Some(timestamp_millis_from_seconds(value.max_date)),
            peer_hint: Some(i64::from(value.chat_id)),
        }],
        _ => Vec::new(),
    }
}

fn message_read_rule_from_uk_message(message: &UkMessage) -> Option<MessageReadRule> {
    let (message_id, peer_hint) = match message.kind.as_ref() {
        Some(uk_message::Kind::Message(inner)) => {
            (i64::from(inner.id), peer_primary_id(inner.peer_id.as_ref()))
        }
        Some(uk_message::Kind::MessageService(inner)) => {
            (i64::from(inner.id), peer_primary_id(inner.peer_id.as_ref()))
        }
        Some(uk_message::Kind::MessageZymix(inner)) => {
            (i64::from(inner.id), peer_primary_id(inner.peer_id.as_ref()))
        }
        _ => return None,
    };

    if message_id <= 0 {
        return None;
    }

    peer_hint.map(|peer_id| MessageReadRule {
        message_ids: HashSet::from([message_id]),
        max_id: None,
        max_timestamp_ms: None,
        peer_hint: Some(peer_id),
    })
}

fn message_read_rules_from_uk_updates(updates: &UkUpdates) -> Vec<MessageReadRule> {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShort(value)) => value
            .update
            .as_ref()
            .map(message_read_rules_from_uk_update)
            .unwrap_or_default(),
        Some(uk_updates::Kind::Updates(value)) => value
            .updates
            .iter()
            .flat_map(message_read_rules_from_uk_update)
            .collect(),
        Some(uk_updates::Kind::UpdatesCombined(value)) => value
            .updates
            .iter()
            .flat_map(message_read_rules_from_uk_update)
            .collect(),
        _ => Vec::new(),
    }
}

fn message_id_remap_rules_from_uk_update(update: &UkUpdate) -> Vec<MessageIdRemapRule> {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateMessageId(value)) => {
            let from_message_id = value.random_id;
            let to_message_id = i64::from(value.id);
            if from_message_id != 0 && to_message_id != 0 && from_message_id != to_message_id {
                vec![MessageIdRemapRule {
                    from_message_id,
                    to_message_id,
                }]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn message_id_remap_rules_from_uk_updates(updates: &UkUpdates) -> Vec<MessageIdRemapRule> {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShort(value)) => value
            .update
            .as_ref()
            .map(message_id_remap_rules_from_uk_update)
            .unwrap_or_default(),
        Some(uk_updates::Kind::Updates(value)) => value
            .updates
            .iter()
            .flat_map(message_id_remap_rules_from_uk_update)
            .collect(),
        Some(uk_updates::Kind::UpdatesCombined(value)) => value
            .updates
            .iter()
            .flat_map(message_id_remap_rules_from_uk_update)
            .collect(),
        _ => Vec::new(),
    }
}

fn message_matches_delete_rule(message: &Message, rule: &MessageDeleteRule) -> bool {
    let matches_by_explicit_ids =
        !rule.message_ids.is_empty() && rule.message_ids.contains(&message.id);
    let matches_by_available_min = rule
        .delete_before_id
        .is_some_and(|available_min_id| message.id < available_min_id);
    if !matches_by_explicit_ids && !matches_by_available_min {
        return false;
    }
    match rule.peer_hint {
        Some(peer_id) => message.from_user == peer_id || message.to_user == peer_id,
        None => true,
    }
}

fn dedup_key_matches_delete_rule(
    dedup_key: &(i64, i64, i64, i64, i32, u64),
    rule: &MessageDeleteRule,
) -> bool {
    let (message_id, from_user, to_user, _, _, _) = dedup_key;
    let matches_by_explicit_ids =
        !rule.message_ids.is_empty() && rule.message_ids.contains(message_id);
    let matches_by_available_min = rule
        .delete_before_id
        .is_some_and(|available_min_id| *message_id < available_min_id);
    if !matches_by_explicit_ids && !matches_by_available_min {
        return false;
    }
    match rule.peer_hint {
        Some(peer_id) => *from_user == peer_id || *to_user == peer_id,
        None => true,
    }
}

fn apply_message_delete_rules(messages: &mut Vec<Message>, rules: &[MessageDeleteRule]) {
    if rules.is_empty() {
        return;
    }
    messages.retain(|message| {
        !rules
            .iter()
            .any(|rule| message_matches_delete_rule(message, rule))
    });
}

fn message_matches_read_rule(message: &Message, rule: &MessageReadRule) -> bool {
    if let Some(peer_id) = rule.peer_hint {
        if message.from_user != peer_id && message.to_user != peer_id {
            return false;
        }
    }

    if !rule.message_ids.is_empty() && rule.message_ids.contains(&message.id) {
        return true;
    }

    if rule.max_id.is_some_and(|max_id| message.id <= max_id) {
        return true;
    }

    rule.max_timestamp_ms
        .is_some_and(|max_timestamp_ms| message.timestamp <= max_timestamp_ms)
}

fn apply_message_read_rules(messages: &mut Vec<Message>, rules: &[MessageReadRule]) {
    if rules.is_empty() {
        return;
    }

    for message in messages.iter_mut() {
        if message.is_read {
            continue;
        }
        if rules
            .iter()
            .any(|rule| message_matches_read_rule(message, rule))
        {
            message.is_read = true;
        }
    }
}

fn apply_message_id_remap_rules(messages: &mut [Message], rules: &[MessageIdRemapRule]) {
    if rules.is_empty() {
        return;
    }

    let mut remap: HashMap<i64, i64> = HashMap::with_capacity(rules.len());
    for rule in rules {
        remap.insert(rule.from_message_id, rule.to_message_id);
    }

    for message in messages {
        if let Some(remapped_id) = remap.get(&message.id).copied() {
            message.id = remapped_id;
        }
    }
}

fn rebuild_known_ids(
    message_history: &[Message],
    pending_inbound: &[Message],
) -> HashSet<(i64, i64, i64, i64, i32, u64)> {
    let mut known_ids: HashSet<(i64, i64, i64, i64, i32, u64)> =
        message_history.iter().map(message_dedup_key).collect();
    known_ids.extend(pending_inbound.iter().map(message_dedup_key));
    known_ids
}

fn apply_message_delete_rules_to_known_ids(
    known_ids: &mut HashSet<(i64, i64, i64, i64, i32, u64)>,
    rules: &[MessageDeleteRule],
) {
    if rules.is_empty() {
        return;
    }
    known_ids.retain(|dedup_key| {
        !rules
            .iter()
            .any(|rule| dedup_key_matches_delete_rule(dedup_key, rule))
    });
}

fn apply_uk_updates_to_message_buffers(
    message_history: &mut Vec<Message>,
    pending_inbound: &mut Vec<Message>,
    known_ids: &mut HashSet<(i64, i64, i64, i64, i32, u64)>,
    updates: &UkUpdates,
    authenticated_user_id: i64,
) {
    let remap_rules = message_id_remap_rules_from_uk_updates(updates);
    if !remap_rules.is_empty() {
        apply_message_id_remap_rules(message_history, &remap_rules);
        apply_message_id_remap_rules(pending_inbound, &remap_rules);
        *known_ids = rebuild_known_ids(message_history, pending_inbound);
    }

    let delete_rules = message_delete_rules_from_uk_updates(updates);
    if !delete_rules.is_empty() {
        apply_message_delete_rules(message_history, &delete_rules);
        apply_message_delete_rules(pending_inbound, &delete_rules);
        apply_message_delete_rules_to_known_ids(known_ids, &delete_rules);
    }

    let read_rules = message_read_rules_from_uk_updates(updates);
    if !read_rules.is_empty() {
        apply_message_read_rules(message_history, &read_rules);
        apply_message_read_rules(pending_inbound, &read_rules);
    }

    for message in messages_from_uk_updates(updates, authenticated_user_id) {
        if known_ids.insert(message_dedup_key(&message)) {
            pending_inbound.push(message);
        }
    }
}

fn peer_primary_id(peer_value: Option<&im_protocol::protocol::Peer>) -> Option<i64> {
    match peer_value?.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some(value.user_id),
        Some(peer::Kind::PeerChat(value)) => Some(value.chat_id),
        Some(peer::Kind::PeerChannel(value)) => Some(value.channel_id),
        Some(peer::Kind::PeerExtendedUser(value)) => value.user_id.parse::<i64>().ok(),
        Some(peer::Kind::PeerExtendedChat(value)) => value.chat_id.parse::<i64>().ok(),
        Some(peer::Kind::PeerExtendedChannel(value)) => value.channel_id.parse::<i64>().ok(),
        None => None,
    }
}

fn peer_user_id(peer_value: Option<&im_protocol::protocol::Peer>) -> Option<i64> {
    match peer_value?.kind.as_ref() {
        Some(peer::Kind::PeerUser(value)) => Some(value.user_id),
        Some(peer::Kind::PeerExtendedUser(value)) => value.user_id.parse::<i64>().ok(),
        _ => None,
    }
}

fn message_from_service_ctor(
    service: &MessageServiceCtor,
    current_user_id: i64,
) -> Option<Message> {
    let peer_id = peer_primary_id(service.peer_id.as_ref())?;
    let from_user = peer_user_id(service.from_id.as_ref())
        .or_else(|| {
            if service.out.unwrap_or(false) {
                Some(current_user_id)
            } else {
                None
            }
        })
        .unwrap_or(0);
    let to_user = if service.out.unwrap_or(false) {
        peer_user_id(service.peer_id.as_ref()).unwrap_or(peer_id)
    } else if current_user_id > 0 {
        current_user_id
    } else {
        peer_id
    };

    Some(Message {
        id: i64::from(service.id),
        from_user,
        to_user,
        content: "[service]".to_string(),
        timestamp: timestamp_millis_from_seconds(service.date),
        message_type: 2,
        is_read: false,
    })
}

fn message_from_uk_message(message: &UkMessage, current_user_id: i64) -> Option<Message> {
    match message.kind.as_ref() {
        Some(uk_message::Kind::Message(inner)) => {
            let peer_id = peer_primary_id(inner.peer_id.as_ref())?;
            let from_user = peer_user_id(inner.from_id.as_ref())
                .or_else(|| {
                    if inner.out.unwrap_or(false) {
                        Some(current_user_id)
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let to_user = if inner.out.unwrap_or(false) {
                peer_user_id(inner.peer_id.as_ref()).unwrap_or(peer_id)
            } else if current_user_id > 0 {
                current_user_id
            } else {
                peer_id
            };

            Some(Message {
                id: i64::from(inner.id),
                from_user,
                to_user,
                content: inner.message.clone(),
                timestamp: timestamp_millis_from_seconds(inner.date),
                message_type: if inner.media.is_some() { 2 } else { 1 },
                is_read: false,
            })
        }
        Some(uk_message::Kind::MessageService(inner)) => {
            message_from_service_ctor(inner, current_user_id)
        }
        Some(uk_message::Kind::MessageZymix(inner)) => {
            let peer_id = peer_primary_id(inner.peer_id.as_ref())?;
            let from_user = peer_user_id(inner.from_id.as_ref()).unwrap_or(0);
            let to_user = if current_user_id > 0 {
                current_user_id
            } else {
                peer_id
            };

            Some(Message {
                id: i64::from(inner.id),
                from_user,
                to_user,
                content: inner.payload.clone(),
                timestamp: timestamp_millis_from_seconds(inner.date),
                message_type: 3,
                is_read: false,
            })
        }
        _ => None,
    }
}

fn text_with_entities_text(value: Option<&TextWithEntities>) -> Option<String> {
    match value?.kind.as_ref() {
        Some(text_with_entities::Kind::TextWithEntities(inner)) => Some(inner.text.clone()),
        None => None,
    }
}

fn message_from_encrypted_message(
    message: &EncryptedMessage,
    current_user_id: i64,
) -> Option<Message> {
    match message.kind.as_ref() {
        Some(encrypted_message::Kind::EncryptedMessage(value)) => Some(Message {
            id: value.random_id,
            from_user: if current_user_id > 0 {
                current_user_id
            } else {
                0
            },
            to_user: i64::from(value.chat_id),
            content: format!(
                "[encrypted:{}:{} bytes]",
                encrypted_payload_protocol_hint(&value.bytes),
                value.bytes.len()
            ),
            timestamp: timestamp_millis_from_seconds(value.date),
            message_type: 3,
            is_read: false,
        }),
        Some(encrypted_message::Kind::EncryptedMessageService(value)) => Some(Message {
            id: value.random_id,
            from_user: if current_user_id > 0 {
                current_user_id
            } else {
                0
            },
            to_user: i64::from(value.chat_id),
            content: format!(
                "[encrypted_service:{}:{} bytes]",
                encrypted_payload_protocol_hint(&value.bytes),
                value.bytes.len()
            ),
            timestamp: timestamp_millis_from_seconds(value.date),
            message_type: 3,
            is_read: false,
        }),
        None => None,
    }
}

fn encrypted_payload_protocol_hint(payload: &[u8]) -> &'static str {
    if payload.first().copied() == Some(0xE2) {
        "new_e2ee"
    } else {
        "legacy"
    }
}

fn synthetic_message_id(seed: i64, payload: &[u8]) -> i64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut hasher);
    payload.hash(&mut hasher);
    let hashed = hasher.finish() & (i64::MAX as u64);
    hashed as i64
}

fn message_from_group_call_update(
    update: &im_protocol::protocol::UpdateGroupCallMessageCtor,
    current_user_id: i64,
) -> Option<Message> {
    let call_id = input_group_call_id(update.call.as_ref())?;
    let message = update.message.as_ref()?;
    let group_call_message = match message.kind.as_ref() {
        Some(group_call_message::Kind::GroupCallMessage(value)) => value,
        None => return None,
    };

    let from_user = peer_user_id(group_call_message.from_id.as_ref())
        .or_else(|| (current_user_id > 0).then_some(current_user_id))
        .unwrap_or(0);

    Some(Message {
        id: i64::from(group_call_message.id),
        from_user,
        to_user: call_id,
        content: text_with_entities_text(group_call_message.message.as_ref())
            .unwrap_or_else(|| "[group_call]".to_string()),
        timestamp: timestamp_millis_from_seconds(group_call_message.date),
        message_type: 3,
        is_read: false,
    })
}

fn message_from_group_call_encrypted_update(
    update: &im_protocol::protocol::UpdateGroupCallEncryptedMessageCtor,
    current_user_id: i64,
) -> Option<Message> {
    let call_id = input_group_call_id(update.call.as_ref())?;
    let from_user = peer_user_id(update.from_id.as_ref())
        .or_else(|| (current_user_id > 0).then_some(current_user_id))
        .unwrap_or(0);

    Some(Message {
        id: synthetic_message_id(call_id, &update.encrypted_message),
        from_user,
        to_user: call_id,
        content: format!(
            "[group_call_encrypted:{} bytes]",
            update.encrypted_message.len()
        ),
        timestamp: 0,
        message_type: 3,
        is_read: false,
    })
}

fn messages_from_uk_update(update: &UkUpdate, current_user_id: i64) -> Vec<Message> {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateNewChannelMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateEditMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateEditChannelMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateNewScheduledMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateQuickReplyMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateBotNewBusinessMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateBotEditBusinessMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateNewEncryptedMessage(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_encrypted_message(message, current_user_id))
            .into_iter()
            .collect(),
        Some(uk_update::Kind::UpdateGroupCallMessage(value)) => {
            message_from_group_call_update(value, current_user_id)
                .into_iter()
                .collect()
        }
        Some(uk_update::Kind::UpdateGroupCallEncryptedMessage(value)) => {
            message_from_group_call_encrypted_update(value, current_user_id)
                .into_iter()
                .collect()
        }
        Some(uk_update::Kind::UpdateBusinessBotCallbackQuery(value)) => value
            .message
            .as_ref()
            .and_then(|message| message_from_uk_message(message, current_user_id))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

fn messages_from_uk_updates(updates: &UkUpdates, current_user_id: i64) -> Vec<Message> {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShortMessage(value)) => {
            let is_outgoing = value.out.unwrap_or(false);
            let from_user = if is_outgoing {
                current_user_id
            } else {
                value.user_id
            };
            let to_user = if is_outgoing {
                value.user_id
            } else if current_user_id > 0 {
                current_user_id
            } else {
                value.user_id
            };
            vec![Message {
                id: i64::from(value.id),
                from_user,
                to_user,
                content: value.message.clone(),
                timestamp: timestamp_millis_from_seconds(value.date),
                message_type: 1,
                is_read: false,
            }]
        }
        Some(uk_updates::Kind::UpdateShortChatMessage(value)) => {
            let is_outgoing = value.out.unwrap_or(false);
            let from_user = if is_outgoing {
                current_user_id
            } else {
                value.from_id
            };
            let to_user = if is_outgoing {
                value.chat_id
            } else if current_user_id > 0 {
                current_user_id
            } else {
                value.chat_id
            };
            vec![Message {
                id: i64::from(value.id),
                from_user,
                to_user,
                content: value.message.clone(),
                timestamp: timestamp_millis_from_seconds(value.date),
                message_type: 1,
                is_read: false,
            }]
        }
        Some(uk_updates::Kind::UpdateShortSentMessage(value)) => vec![Message {
            id: i64::from(value.id),
            from_user: current_user_id,
            to_user: current_user_id,
            content: String::new(),
            timestamp: timestamp_millis_from_seconds(value.date),
            message_type: if value.media.is_some() { 2 } else { 1 },
            is_read: false,
        }],
        Some(uk_updates::Kind::UpdateShort(value)) => value
            .update
            .as_ref()
            .map(|update| messages_from_uk_update(update, current_user_id))
            .unwrap_or_default(),
        Some(uk_updates::Kind::Updates(value)) => value
            .updates
            .iter()
            .flat_map(|update| messages_from_uk_update(update, current_user_id))
            .collect(),
        Some(uk_updates::Kind::UpdatesCombined(value)) => value
            .updates
            .iter()
            .flat_map(|update| messages_from_uk_update(update, current_user_id))
            .collect(),
        _ => Vec::new(),
    }
}

/// Platform adapter trait that provides unified interface across platforms
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait PlatformAdapter: Send + Sync {
    /// Gets platform capabilities
    fn get_capabilities(&self) -> PlatformCapabilities;

    /// Gets recommended transport type for this platform
    fn get_recommended_transport(&self) -> TransportType;

    /// Gets recommended storage type for this platform
    fn get_recommended_storage(&self) -> StorageType;

    /// Initializes platform-specific components
    async fn initialize(&mut self, config: PlatformConfig) -> Result<()>;

    /// Creates a platform-specific messaging client
    async fn create_messaging_client(
        &self,
        config: MessagingClientConfig,
    ) -> Result<Box<dyn PlatformMessagingClient>>;

    /// Creates a platform-specific storage backend
    async fn create_storage(
        &self,
        storage_type: StorageType,
        config: &PlatformConfig,
    ) -> Result<Box<dyn PlatformStorage>>;

    /// Creates a platform-specific transport
    async fn create_transport(
        &self,
        transport_type: TransportType,
        server_url: &str,
    ) -> Result<Box<dyn PlatformTransport>>;

    /// Performs platform-specific cleanup
    async fn cleanup(&mut self) -> Result<()>;
}

/// Platform-specific messaging client interface
#[cfg(not(target_arch = "wasm32"))]
pub trait PlatformStorageConcurrency: Send + Sync {}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> PlatformStorageConcurrency for T {}

#[cfg(target_arch = "wasm32")]
pub trait PlatformStorageConcurrency {}

#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> PlatformStorageConcurrency for T {}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait PlatformMessagingClient: Send + Sync {
    /// Initializes the client with platform-specific configuration
    async fn initialize(&mut self, config: MessagingClientConfig) -> Result<()>;

    /// Connects to the server using platform-appropriate transport
    async fn connect(&mut self, server_url: &str) -> Result<()>;

    /// Disconnects from the server
    async fn disconnect(&mut self) -> Result<()>;

    /// Sends a message
    async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64>;

    /// Receives pending messages
    async fn receive_messages(&mut self) -> Result<Vec<Message>>;

    /// Gets message history
    async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    /// Gets current connection state
    fn get_connection_state(&self) -> ConnectionState;

    /// Gets client statistics
    async fn get_stats(&self) -> ClientStats;

    /// Gets device information
    async fn get_device_info(&self) -> Result<ClientDeviceInfo>;

    /// Authenticates with user credentials
    async fn authenticate(&mut self, user_id: i64, credentials: &str) -> Result<()>;

    /// Returns a clone of the underlying protocol runtime when available.
    fn protocol_runtime(&self) -> Option<ProtocolClientRuntime>;
}

/// Platform-specific storage interface
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait PlatformStorage: PlatformStorageConcurrency {
    /// Stores a message
    async fn store_message(&self, message: &Message) -> Result<()>;

    /// Loads messages for a user
    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    /// Loads messages for a user with cursor-based pagination.
    ///
    /// Default behavior is offset-based pagination on top of `load_messages`.
    /// Persistent backends can override this to provide native incremental reads.
    async fn load_messages_with_cursor(
        &self,
        user_id: i64,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<MessageHistoryPage> {
        if limit == 0 {
            return Ok(MessageHistoryPage {
                messages: Vec::new(),
                next_cursor: None,
            });
        }

        let offset = decode_platform_storage_cursor(cursor)?;
        let fetch_limit = offset.saturating_add(limit).saturating_add(1);
        let history = self.load_messages(user_id, fetch_limit).await?;
        Ok(build_platform_storage_page(history, offset, limit))
    }

    /// Stores device information
    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()>;

    /// Loads device information
    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>>;

    /// Stores session data
    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()>;

    /// Loads session data
    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Deletes session data
    async fn delete_session_data(&self, key: &str) -> Result<()>;

    /// Clears all stored data
    async fn clear_all(&self) -> Result<()>;
}

/// Platform-specific transport interface
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait PlatformTransport: Send + Sync {
    /// Connects to the server
    async fn connect(&mut self, url: &str) -> Result<()>;

    /// Sends data
    async fn send(&mut self, data: &[u8]) -> Result<()>;

    /// Receives data
    async fn receive(&mut self) -> Result<Vec<u8>>;

    /// Checks if connected
    fn is_connected(&self) -> bool;

    /// Gets connection info
    fn get_connection_info(&self) -> String;

    /// Closes the connection
    async fn close(&mut self) -> Result<()>;
}

/// Native platform adapter implementation
#[cfg(not(target_arch = "wasm32"))]
pub struct NativePlatformAdapter {
    config: Option<PlatformConfig>,
    initialized: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativePlatformAdapter {
    /// Creates a new native platform adapter
    pub fn new() -> Self {
        Self {
            config: None,
            initialized: false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformAdapter for NativePlatformAdapter {
    fn get_capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            platform_type: PlatformType::Native,
            supports_tcp: true,
            supports_websocket: true,
            supports_server: true,
            default_storage: "Redb".to_string(),
            supported_transports: vec!["TCP".to_string(), "WebSocket".to_string()],
            max_connections: Some(1000),
            supports_filesystem: true,
        }
    }

    fn get_recommended_transport(&self) -> TransportType {
        TransportType::Tcp
    }

    fn get_recommended_storage(&self) -> StorageType {
        StorageType::Redb
    }

    async fn initialize(&mut self, config: PlatformConfig) -> Result<()> {
        info!("Initializing Native platform adapter");

        // Initialize platform-specific logging
        if config.debug_logging {
            debug!("Debug logging enabled for Native platform");
        }

        // Validate bootstrap configuration before exposing the adapter.
        validate_server_url(&config.server_url, true)?;

        self.config = Some(config);
        self.initialized = true;

        info!("Native platform adapter initialized successfully");
        Ok(())
    }

    async fn create_messaging_client(
        &self,
        config: MessagingClientConfig,
    ) -> Result<Box<dyn PlatformMessagingClient>> {
        if !self.initialized {
            return Err(SdkError::InternalError(
                "Platform adapter not initialized".to_string(),
            ));
        }

        let client = NativeMessagingClient::new(config).await?;
        Ok(Box::new(client))
    }

    async fn create_storage(
        &self,
        storage_type: StorageType,
        config: &PlatformConfig,
    ) -> Result<Box<dyn PlatformStorage>> {
        match storage_type {
            StorageType::Redb => {
                let storage_path = config.storage_path.as_deref().unwrap_or("./messaging.db");
                let storage = NativeRedbStorage::new(storage_path).await?;
                Ok(Box::new(storage))
            }
            StorageType::InMemory => {
                let storage = InMemoryStorage::new();
                Ok(Box::new(storage))
            }
            StorageType::IndexedDb => Err(SdkError::InternalError(
                "IndexedDB not supported on native platform".to_string(),
            )),
        }
    }

    async fn create_transport(
        &self,
        transport_type: TransportType,
        _server_url: &str,
    ) -> Result<Box<dyn PlatformTransport>> {
        match transport_type {
            TransportType::Tcp => {
                let transport = NativeTcpTransport::new();
                Ok(Box::new(transport))
            }
            TransportType::WebSocket => {
                let transport = NativeWebSocketTransport::new();
                Ok(Box::new(transport))
            }
        }
    }

    async fn cleanup(&mut self) -> Result<()> {
        info!("Cleaning up Native platform adapter");
        self.initialized = false;
        self.config = None;
        Ok(())
    }
}

/// WASM platform adapter implementation
#[cfg(target_arch = "wasm32")]
pub struct WasmPlatformAdapter {
    config: Option<PlatformConfig>,
    initialized: bool,
}

#[cfg(target_arch = "wasm32")]
impl WasmPlatformAdapter {
    /// Creates a new WASM platform adapter
    pub fn new() -> Self {
        Self {
            config: None,
            initialized: false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformAdapter for WasmPlatformAdapter {
    fn get_capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            platform_type: PlatformType::Wasm,
            supports_tcp: false,
            supports_websocket: true,
            supports_server: false,
            default_storage: "IndexedDB".to_string(),
            supported_transports: vec!["WebSocket".to_string()],
            max_connections: Some(10),
            supports_filesystem: false,
        }
    }

    fn get_recommended_transport(&self) -> TransportType {
        TransportType::WebSocket
    }

    fn get_recommended_storage(&self) -> StorageType {
        StorageType::IndexedDb
    }

    async fn initialize(&mut self, config: PlatformConfig) -> Result<()> {
        info!("Initializing WASM platform adapter");

        // Initialize platform-specific logging for WASM
        if config.debug_logging {
            debug!("Debug logging enabled for WASM platform");
        }

        // WASM transport is websocket-only at this layer.
        validate_server_url(&config.server_url, false)?;

        self.config = Some(config);
        self.initialized = true;

        info!("WASM platform adapter initialized successfully");
        Ok(())
    }

    async fn create_messaging_client(
        &self,
        config: MessagingClientConfig,
    ) -> Result<Box<dyn PlatformMessagingClient>> {
        if !self.initialized {
            return Err(SdkError::InternalError(
                "Platform adapter not initialized".to_string(),
            ));
        }

        let client = WasmMessagingClient::new(config).await?;
        Ok(Box::new(client))
    }

    async fn create_storage(
        &self,
        storage_type: StorageType,
        config: &PlatformConfig,
    ) -> Result<Box<dyn PlatformStorage>> {
        match storage_type {
            StorageType::IndexedDb => {
                let db_name = config.database_name.as_deref().unwrap_or("mp_messaging");
                let storage = WasmIndexedDbStorage::new(db_name).await?;
                Ok(Box::new(storage))
            }
            StorageType::InMemory => {
                let storage = InMemoryStorage::new();
                Ok(Box::new(storage))
            }
            StorageType::Redb => Err(SdkError::InternalError(
                "Redb not supported on WASM platform".to_string(),
            )),
        }
    }

    async fn create_transport(
        &self,
        transport_type: TransportType,
        _server_url: &str,
    ) -> Result<Box<dyn PlatformTransport>> {
        match transport_type {
            TransportType::WebSocket => {
                let transport = WasmWebSocketTransport::new();
                Ok(Box::new(transport))
            }
            TransportType::Tcp => Err(SdkError::InternalError(
                "TCP not supported on WASM platform".to_string(),
            )),
        }
    }

    async fn cleanup(&mut self) -> Result<()> {
        info!("Cleaning up WASM platform adapter");
        self.initialized = false;
        self.config = None;
        Ok(())
    }
}

// Platform-specific implementations are intentionally lightweight in this file.
// They provide deterministic fallback behavior for tests and offline runtimes.

/// Native messaging client implementation
#[cfg(not(target_arch = "wasm32"))]
pub struct NativeMessagingClient {
    config: MessagingClientConfig,
    protocol_runtime: Option<ProtocolClientRuntime>,
    connection_state: ConnectionState,
    stats: ClientStats,
    authenticated_user_id: i64,
    message_history: Vec<Message>,
    pending_inbound: Vec<Message>,
    dc_options_cache: Option<DcOptionsSnapshot>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeMessagingClient {
    pub async fn new(config: MessagingClientConfig) -> Result<Self> {
        Ok(Self {
            config,
            protocol_runtime: None,
            connection_state: ConnectionState::Disconnected,
            stats: default_client_stats(),
            authenticated_user_id: 0,
            message_history: Vec::new(),
            pending_inbound: Vec::new(),
            dc_options_cache: None,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformMessagingClient for NativeMessagingClient {
    async fn initialize(&mut self, config: MessagingClientConfig) -> Result<()> {
        self.config = config;
        self.connection_state = ConnectionState::Disconnected;
        self.stats = default_client_stats();
        self.authenticated_user_id = 0;
        self.message_history.clear();
        self.pending_inbound.clear();
        self.dc_options_cache = None;
        Ok(())
    }

    async fn connect(&mut self, server_url: &str) -> Result<()> {
        info!("Native client connecting to: {}", server_url);
        self.connection_state = ConnectionState::Connecting;
        self.stats.connection_state = self.connection_state.clone();
        let supports_tcp = true;

        let mut transport_config = TransportConfig {
            server_url: server_url.to_string(),
            connection_timeout_ms: self.config.connection_timeout_ms,
            max_retry_attempts: self.config.max_retry_attempts,
            initial_retry_delay_ms: self.config.retry_delay_ms,
            max_retry_delay_ms: self.config.max_reconnect_delay_ms,
            heartbeat_interval_ms: self.config.heartbeat_interval_ms,
            enable_fallback: true,
            preferred_transport: None,
            debug_logging: self.config.debug_logging,
        };

        if let Some(cached_snapshot) =
            load_cached_dc_snapshot_for_platform(server_url, supports_tcp).await
        {
            let cached_discovery =
                apply_dc_discovery(server_url, supports_tcp, Some(cached_snapshot.clone()));
            apply_discovery_to_transport_config(&mut transport_config, &cached_discovery);
            self.dc_options_cache = Some(cached_snapshot);
        }

        let protocol_client_config = protocol_client_config_from_messaging(&self.config);
        let bootstrap_runtime = match ProtocolClientRuntime::connect_with_client_config(
            transport_config.clone(),
            protocol_client_config.clone(),
        )
        .await
        {
            Ok(runtime) => runtime,
            Err(err) => {
                self.stats.reconnect_attempts = self.stats.reconnect_attempts.saturating_add(1);
                self.connection_state = ConnectionState::Failed(err.to_string());
                self.stats.connection_state = self.connection_state.clone();
                return Err(err);
            }
        };
        let discovery =
            discover_dc_options_from_runtime(&bootstrap_runtime, server_url, supports_tcp).await?;
        apply_discovery_to_transport_config(&mut transport_config, &discovery);
        if let Some(snapshot) = discovery.snapshot.as_ref() {
            persist_dc_snapshot_for_platform(server_url, supports_tcp, snapshot).await;
        }
        self.dc_options_cache = discovery.snapshot;

        if transport_config.server_url == server_url
            && transport_config.preferred_transport.is_none()
        {
            bootstrap_runtime.start_receive_loop();
            self.protocol_runtime = Some(bootstrap_runtime);
        } else {
            bootstrap_runtime.disconnect().await?;
            let runtime = ProtocolClientRuntime::connect_with_client_config(
                transport_config,
                protocol_client_config,
            )
            .await?;
            runtime.start_receive_loop();
            self.protocol_runtime = Some(runtime);
        }

        self.connection_state = ConnectionState::Connected;
        self.stats.connection_state = self.connection_state.clone();
        self.stats.last_connected = Some(crate::time::utc_now().timestamp_millis());

        Ok(())
    }

    async fn disconnect(&mut self) -> Result<()> {
        info!("Native client disconnecting");
        if let Some(runtime) = &self.protocol_runtime {
            runtime.disconnect().await?;
        }
        self.protocol_runtime = None;
        self.dc_options_cache = None;
        self.connection_state = ConnectionState::Disconnected;
        self.stats.connection_state = self.connection_state.clone();
        Ok(())
    }

    async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64> {
        if !is_connected_state(&self.connection_state) {
            return Err(SdkError::NotConnected(
                "Native messaging client is not connected".to_string(),
            ));
        }
        if content.trim().is_empty() {
            return Err(SdkError::validation("Message content cannot be empty"));
        }

        debug!(
            "Native client sending message to user {}: {}",
            to_user, content
        );
        let message_id = crate::time::utc_now().timestamp_millis();
        let message = Message {
            id: message_id,
            from_user: self.authenticated_user_id,
            to_user,
            content: content.to_string(),
            timestamp: message_id,
            message_type: 1,
            is_read: false,
        };
        self.message_history.push(message);
        self.stats.messages_sent = self.stats.messages_sent.saturating_add(1);
        Ok(message_id)
    }

    async fn receive_messages(&mut self) -> Result<Vec<Message>> {
        if !is_connected_state(&self.connection_state) {
            return Err(SdkError::NotConnected(
                "Native messaging client is not connected".to_string(),
            ));
        }

        if let Some(runtime) = &self.protocol_runtime {
            let mut known_ids = rebuild_known_ids(&self.message_history, &self.pending_inbound);
            for updates in runtime.drain_received_updates() {
                apply_uk_updates_to_message_buffers(
                    &mut self.message_history,
                    &mut self.pending_inbound,
                    &mut known_ids,
                    &updates,
                    self.authenticated_user_id,
                );
            }
        }

        debug!("Native client receiving messages");
        let messages = std::mem::take(&mut self.pending_inbound);
        if !messages.is_empty() {
            for message in messages.iter().cloned() {
                upsert_message_by_identity(&mut self.message_history, message);
            }
        }
        self.stats.messages_received = self
            .stats
            .messages_received
            .saturating_add(messages.len() as u64);
        Ok(messages)
    }

    async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        debug!(
            "Native client getting message history for user {} (limit: {})",
            user_id, limit
        );

        let mut history: Vec<Message> = self
            .message_history
            .iter()
            .filter(|message| message.to_user == user_id || message.from_user == user_id)
            .cloned()
            .collect();
        history.sort_by_key(|message| message.timestamp);
        history.reverse();
        history.truncate(limit);
        Ok(history)
    }

    fn get_connection_state(&self) -> ConnectionState {
        self.connection_state.clone()
    }

    async fn get_stats(&self) -> ClientStats {
        let mut stats = self.stats.clone();
        stats.connection_state = self.connection_state.clone();
        stats.uptime_ms = if let Some(last_connected) = stats.last_connected {
            if is_connected_state(&self.connection_state) {
                crate::time::utc_now()
                    .timestamp_millis()
                    .saturating_sub(last_connected)
                    .max(0) as u64
            } else {
                0
            }
        } else {
            0
        };
        stats
    }

    async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
        Ok(ClientDeviceInfo {
            device_id: 12345,
            user_id: self.authenticated_user_id,
            device_name: self.config.device_name.clone(),
            platform: "Native".to_string(),
            is_active: is_connected_state(&self.connection_state),
            last_seen: crate::time::utc_now().timestamp_millis(),
        })
    }

    async fn authenticate(&mut self, user_id: i64, _credentials: &str) -> Result<()> {
        if !is_connected_state(&self.connection_state) {
            return Err(SdkError::NotConnected(
                "Native messaging client is not connected".to_string(),
            ));
        }

        info!("Native client authenticating user {}", user_id);
        self.authenticated_user_id = user_id;
        self.connection_state = ConnectionState::Authenticated;
        self.stats.connection_state = self.connection_state.clone();
        Ok(())
    }

    fn protocol_runtime(&self) -> Option<ProtocolClientRuntime> {
        self.protocol_runtime.clone()
    }
}

/// WASM messaging client implementation
#[cfg(target_arch = "wasm32")]
pub struct WasmMessagingClient {
    config: MessagingClientConfig,
    protocol_runtime: Option<ProtocolClientRuntime>,
    connection_state: ConnectionState,
    stats: ClientStats,
    authenticated_user_id: i64,
    message_history: Vec<Message>,
    pending_inbound: Vec<Message>,
    dc_options_cache: Option<DcOptionsSnapshot>,
}

#[cfg(target_arch = "wasm32")]
impl WasmMessagingClient {
    pub async fn new(config: MessagingClientConfig) -> Result<Self> {
        Ok(Self {
            config,
            protocol_runtime: None,
            connection_state: ConnectionState::Disconnected,
            stats: default_client_stats(),
            authenticated_user_id: 0,
            message_history: Vec::new(),
            pending_inbound: Vec::new(),
            dc_options_cache: None,
        })
    }
}

#[cfg(target_arch = "wasm32")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformMessagingClient for WasmMessagingClient {
    async fn initialize(&mut self, config: MessagingClientConfig) -> Result<()> {
        self.config = config;
        self.connection_state = ConnectionState::Disconnected;
        self.stats = default_client_stats();
        self.authenticated_user_id = 0;
        self.message_history.clear();
        self.pending_inbound.clear();
        self.dc_options_cache = None;
        Ok(())
    }

    async fn connect(&mut self, server_url: &str) -> Result<()> {
        info!("WASM client connecting to: {}", server_url);
        self.connection_state = ConnectionState::Connecting;
        self.stats.connection_state = self.connection_state.clone();
        let supports_tcp = false;

        let mut transport_config = TransportConfig {
            server_url: server_url.to_string(),
            connection_timeout_ms: self.config.connection_timeout_ms,
            max_retry_attempts: self.config.max_retry_attempts,
            initial_retry_delay_ms: self.config.retry_delay_ms,
            max_retry_delay_ms: self.config.max_reconnect_delay_ms,
            heartbeat_interval_ms: self.config.heartbeat_interval_ms,
            enable_fallback: true,
            preferred_transport: None,
            debug_logging: self.config.debug_logging,
        };

        if let Some(cached_snapshot) =
            load_cached_dc_snapshot_for_platform(server_url, supports_tcp).await
        {
            let cached_discovery =
                apply_dc_discovery(server_url, supports_tcp, Some(cached_snapshot.clone()));
            apply_discovery_to_transport_config(&mut transport_config, &cached_discovery);
            self.dc_options_cache = Some(cached_snapshot);
        }

        let protocol_client_config = protocol_client_config_from_messaging(&self.config);
        let bootstrap_runtime = match ProtocolClientRuntime::connect_with_client_config(
            transport_config.clone(),
            protocol_client_config.clone(),
        )
        .await
        {
            Ok(runtime) => runtime,
            Err(err) => {
                self.stats.reconnect_attempts = self.stats.reconnect_attempts.saturating_add(1);
                self.connection_state = ConnectionState::Failed(err.to_string());
                self.stats.connection_state = self.connection_state.clone();
                return Err(err);
            }
        };
        let discovery =
            discover_dc_options_from_runtime(&bootstrap_runtime, server_url, supports_tcp).await?;
        apply_discovery_to_transport_config(&mut transport_config, &discovery);
        if let Some(snapshot) = discovery.snapshot.as_ref() {
            persist_dc_snapshot_for_platform(server_url, supports_tcp, snapshot).await;
        }
        self.dc_options_cache = discovery.snapshot;

        if transport_config.server_url == server_url
            && transport_config.preferred_transport.is_none()
        {
            bootstrap_runtime.start_receive_loop();
            self.protocol_runtime = Some(bootstrap_runtime);
        } else {
            bootstrap_runtime.disconnect().await?;
            let runtime = ProtocolClientRuntime::connect_with_client_config(
                transport_config,
                protocol_client_config,
            )
            .await?;
            runtime.start_receive_loop();
            self.protocol_runtime = Some(runtime);
        }
        self.connection_state = ConnectionState::Connected;
        self.stats.connection_state = self.connection_state.clone();
        self.stats.last_connected = Some(crate::time::utc_now().timestamp_millis());
        Ok(())
    }

    async fn disconnect(&mut self) -> Result<()> {
        info!("WASM client disconnecting");
        if let Some(runtime) = &self.protocol_runtime {
            runtime.disconnect().await?;
        }
        self.protocol_runtime = None;
        self.dc_options_cache = None;
        self.connection_state = ConnectionState::Disconnected;
        self.stats.connection_state = self.connection_state.clone();
        Ok(())
    }

    async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64> {
        if !is_connected_state(&self.connection_state) {
            return Err(SdkError::NotConnected(
                "WASM messaging client is not connected".to_string(),
            ));
        }
        if content.trim().is_empty() {
            return Err(SdkError::validation("Message content cannot be empty"));
        }

        debug!(
            "WASM client sending message to user {}: {}",
            to_user, content
        );
        let message_id = crate::time::utc_now().timestamp_millis();
        let message = Message {
            id: message_id,
            from_user: self.authenticated_user_id,
            to_user,
            content: content.to_string(),
            timestamp: message_id,
            message_type: 1,
            is_read: false,
        };
        self.message_history.push(message);
        self.stats.messages_sent = self.stats.messages_sent.saturating_add(1);
        Ok(message_id)
    }

    async fn receive_messages(&mut self) -> Result<Vec<Message>> {
        if !is_connected_state(&self.connection_state) {
            return Err(SdkError::NotConnected(
                "WASM messaging client is not connected".to_string(),
            ));
        }

        if let Some(runtime) = &self.protocol_runtime {
            let mut known_ids = rebuild_known_ids(&self.message_history, &self.pending_inbound);
            for updates in runtime.drain_received_updates() {
                apply_uk_updates_to_message_buffers(
                    &mut self.message_history,
                    &mut self.pending_inbound,
                    &mut known_ids,
                    &updates,
                    self.authenticated_user_id,
                );
            }
        }

        debug!("WASM client receiving messages");
        let messages = std::mem::take(&mut self.pending_inbound);
        if !messages.is_empty() {
            for message in messages.iter().cloned() {
                upsert_message_by_identity(&mut self.message_history, message);
            }
        }
        self.stats.messages_received = self
            .stats
            .messages_received
            .saturating_add(messages.len() as u64);
        Ok(messages)
    }

    async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        debug!(
            "WASM client getting message history for user {} (limit: {})",
            user_id, limit
        );

        let mut history: Vec<Message> = self
            .message_history
            .iter()
            .filter(|message| message.to_user == user_id || message.from_user == user_id)
            .cloned()
            .collect();
        history.sort_by_key(|message| message.timestamp);
        history.reverse();
        history.truncate(limit);
        Ok(history)
    }

    fn get_connection_state(&self) -> ConnectionState {
        self.connection_state.clone()
    }

    async fn get_stats(&self) -> ClientStats {
        let mut stats = self.stats.clone();
        stats.connection_state = self.connection_state.clone();
        stats.uptime_ms = if let Some(last_connected) = stats.last_connected {
            if is_connected_state(&self.connection_state) {
                crate::time::utc_now()
                    .timestamp_millis()
                    .saturating_sub(last_connected)
                    .max(0) as u64
            } else {
                0
            }
        } else {
            0
        };
        stats
    }

    async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
        Ok(ClientDeviceInfo {
            device_id: 12345,
            user_id: self.authenticated_user_id,
            device_name: self.config.device_name.clone(),
            platform: "WASM".to_string(),
            is_active: is_connected_state(&self.connection_state),
            last_seen: crate::time::utc_now().timestamp_millis(),
        })
    }

    async fn authenticate(&mut self, user_id: i64, _credentials: &str) -> Result<()> {
        if !is_connected_state(&self.connection_state) {
            return Err(SdkError::NotConnected(
                "WASM messaging client is not connected".to_string(),
            ));
        }
        info!("WASM client authenticating user {}", user_id);
        self.authenticated_user_id = user_id;
        self.connection_state = ConnectionState::Authenticated;
        self.stats.connection_state = self.connection_state.clone();
        Ok(())
    }

    fn protocol_runtime(&self) -> Option<ProtocolClientRuntime> {
        self.protocol_runtime.clone()
    }
}

// Storage implementations (persistent backend + in-memory fallback)

#[cfg(not(target_arch = "wasm32"))]
enum NativeStorageBackend {
    Rusqlite(crate::storage_legacy::RusqliteStorage),
    Memory(InMemoryStorage),
}

/// Native Redb storage implementation
#[cfg(not(target_arch = "wasm32"))]
pub struct NativeRedbStorage {
    path: String,
    backend: NativeStorageBackend,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeRedbStorage {
    pub async fn new(path: &str) -> Result<Self> {
        let backend = match crate::storage_legacy::RusqliteStorage::new(path) {
            Ok(storage) => NativeStorageBackend::Rusqlite(storage),
            Err(err) => {
                warn!(
                    "Failed to initialize rusqlite storage at '{}': {}. Falling back to in-memory storage.",
                    path, err
                );
                NativeStorageBackend::Memory(InMemoryStorage::new())
            }
        };
        Ok(Self {
            path: path.to_string(),
            backend,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformStorage for NativeRedbStorage {
    async fn store_message(&self, message: &Message) -> Result<()> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.store_message(message).await,
            NativeStorageBackend::Memory(memory) => memory.store_message(message).await,
        }
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.load_messages(user_id, limit).await,
            NativeStorageBackend::Memory(memory) => memory.load_messages(user_id, limit).await,
        }
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.store_device_info(device).await,
            NativeStorageBackend::Memory(memory) => memory.store_device_info(device).await,
        }
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.load_device_info().await,
            NativeStorageBackend::Memory(memory) => memory.load_device_info().await,
        }
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.store_session_data(key, data).await,
            NativeStorageBackend::Memory(memory) => memory.store_session_data(key, data).await,
        }
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.load_session_data(key).await,
            NativeStorageBackend::Memory(memory) => memory.load_session_data(key).await,
        }
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => storage.delete_session_data(key).await,
            NativeStorageBackend::Memory(memory) => memory.delete_session_data(key).await,
        }
    }

    async fn clear_all(&self) -> Result<()> {
        match &self.backend {
            NativeStorageBackend::Rusqlite(storage) => {
                let result = storage.clear_all().await;
                if result.is_ok() {
                    info!("Cleared rusqlite platform storage at '{}'", self.path);
                }
                result
            }
            NativeStorageBackend::Memory(memory) => memory.clear_all().await,
        }
    }
}

#[cfg(target_arch = "wasm32")]
enum WasmStorageBackend {
    #[cfg(feature = "sqlite")]
    Sqlite(crate::storage_legacy::WasmStorage),
    #[cfg(feature = "client-storage-indexeddb")]
    IndexedDb(WasmClientIndexedDbStorage),
    Memory(InMemoryStorage),
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
struct WasmClientIndexedDbStorage {
    im_storage: IndexedDbClientStorage,
    bucket_meta_cache: Arc<RwLock<HashMap<i64, PersistedMessageBucketMeta>>>,
    bucket_segment_cache: Arc<RwLock<HashMap<(i64, usize), Vec<PersistedMessageBucketEntry>>>>,
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedMessageIndexEntry {
    key: String,
    from_user: i64,
    to_user: i64,
    timestamp: i64,
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedMessageBucketEntry {
    key: String,
    timestamp: i64,
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedMessageBucketMeta {
    segment_size: usize,
    total_entries: usize,
    segment_count: usize,
}

#[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
impl WasmClientIndexedDbStorage {
    const SESSION_CHUNK_SIZE: usize = 32;
    const BLOB_METADATA_VERSION: u8 = 1;
    const SESSION_REGISTRY_KEY: &'static str = "__uak_platform_session_registry";
    const DEVICE_INFO_BLOB_KEY: &'static str = "__uak_platform_device_info";
    const MESSAGE_INDEX_BLOB_KEY: &'static str = "__uak_platform_message_index";
    const MESSAGE_BUCKET_PREFIX: &'static str = "__uak_platform_message_bucket";
    const MESSAGE_BUCKET_META_PREFIX: &'static str = "__uak_platform_message_bucket_meta";
    const MESSAGE_BUCKET_SEGMENT_PREFIX: &'static str = "__uak_platform_message_bucket_segment";
    const MESSAGE_BUCKET_SEGMENT_SIZE: usize = 256;
    const MESSAGE_PAYLOAD_PREFIX: &'static str = "__uak_platform_message_payload";
    const MAX_PERSISTED_MESSAGES: usize = 10_000;

    async fn new(db_name: &str) -> Result<Self> {
        let im_storage = IndexedDbClientStorage::new(db_name).await.map_err(|err| {
            SdkError::InternalError(format!(
                "Failed to initialize im-protocol IndexedDB backend '{}': {}",
                db_name, err
            ))
        })?;

        Ok(Self {
            im_storage,
            bucket_meta_cache: Arc::new(RwLock::new(HashMap::new())),
            bucket_segment_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    async fn cached_user_bucket_meta(&self, user_id: i64) -> Option<PersistedMessageBucketMeta> {
        self.bucket_meta_cache.read().await.get(&user_id).cloned()
    }

    async fn cache_user_bucket_meta(&self, user_id: i64, meta: PersistedMessageBucketMeta) {
        self.bucket_meta_cache.write().await.insert(user_id, meta);
    }

    async fn remove_cached_user_bucket_meta(&self, user_id: i64) {
        self.bucket_meta_cache.write().await.remove(&user_id);
    }

    async fn cached_user_bucket_segment(
        &self,
        user_id: i64,
        segment_index: usize,
    ) -> Option<Vec<PersistedMessageBucketEntry>> {
        self.bucket_segment_cache
            .read()
            .await
            .get(&(user_id, segment_index))
            .cloned()
    }

    async fn cache_user_bucket_segment(
        &self,
        user_id: i64,
        segment_index: usize,
        entries: Vec<PersistedMessageBucketEntry>,
    ) {
        self.bucket_segment_cache
            .write()
            .await
            .insert((user_id, segment_index), entries);
    }

    async fn invalidate_user_bucket_cache(&self, user_id: i64) {
        self.remove_cached_user_bucket_meta(user_id).await;
        self.bucket_segment_cache
            .write()
            .await
            .retain(|(cached_user_id, _), _| *cached_user_id != user_id);
    }

    async fn invalidate_all_bucket_cache(&self) {
        self.bucket_meta_cache.write().await.clear();
        self.bucket_segment_cache.write().await.clear();
    }

    fn message_identity_key(message: &Message) -> String {
        format!("{}:{}:{}", message.id, message.from_user, message.to_user)
    }

    fn message_payload_blob_key(message_key: &str) -> String {
        format!("{}:{}", Self::MESSAGE_PAYLOAD_PREFIX, message_key)
    }

    fn message_bucket_blob_key(user_id: i64) -> String {
        format!("{}:{}", Self::MESSAGE_BUCKET_PREFIX, user_id)
    }

    fn message_bucket_meta_blob_key(user_id: i64) -> String {
        format!("{}:{}", Self::MESSAGE_BUCKET_META_PREFIX, user_id)
    }

    fn message_bucket_segment_blob_key(user_id: i64, segment_index: usize) -> String {
        format!(
            "{}:{}:{}",
            Self::MESSAGE_BUCKET_SEGMENT_PREFIX,
            user_id,
            segment_index
        )
    }

    fn collect_bucket_user_ids(from_user: i64, to_user: i64) -> Vec<i64> {
        if from_user == to_user {
            vec![from_user]
        } else {
            vec![from_user, to_user]
        }
    }

    fn compare_message_index_entries_desc(
        left: &PersistedMessageIndexEntry,
        right: &PersistedMessageIndexEntry,
    ) -> std::cmp::Ordering {
        right
            .timestamp
            .cmp(&left.timestamp)
            .then_with(|| left.key.cmp(&right.key))
    }

    fn compare_message_bucket_entries_desc(
        left: &PersistedMessageBucketEntry,
        right: &PersistedMessageBucketEntry,
    ) -> std::cmp::Ordering {
        right
            .timestamp
            .cmp(&left.timestamp)
            .then_with(|| left.key.cmp(&right.key))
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

        // Keep IDs positive and non-zero for compatibility with storage implementations.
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

    fn checksum(data: &[u8]) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in data {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    fn encode_blob_metadata(data_len: usize, chunk_count: usize, checksum: u64) -> ImSessionKey {
        let mut metadata = [0u8; Self::SESSION_CHUNK_SIZE];
        metadata[..8].copy_from_slice(&(data_len as u64).to_le_bytes());
        metadata[8..16].copy_from_slice(&(chunk_count as u64).to_le_bytes());
        metadata[16..24].copy_from_slice(&checksum.to_le_bytes());
        metadata[24] = Self::BLOB_METADATA_VERSION;
        ImSessionKey::new(metadata, i64::MAX)
    }

    fn decode_blob_metadata(metadata: &ImSessionKey) -> Result<(usize, usize, u64)> {
        let bytes = &metadata.symmetric_key;
        if bytes[24] != Self::BLOB_METADATA_VERSION {
            return Err(SdkError::InternalError(format!(
                "Unsupported IndexedDB blob metadata version: {}",
                bytes[24]
            )));
        }

        let data_len_u64 = u64::from_le_bytes(bytes[..8].try_into().expect("slice is 8 bytes"));
        let chunk_count_u64 =
            u64::from_le_bytes(bytes[8..16].try_into().expect("slice is 8 bytes"));
        let checksum = u64::from_le_bytes(bytes[16..24].try_into().expect("slice is 8 bytes"));

        let data_len = usize::try_from(data_len_u64).map_err(|_| {
            SdkError::InternalError(format!(
                "IndexedDB blob metadata length overflow: {}",
                data_len_u64
            ))
        })?;
        let chunk_count = usize::try_from(chunk_count_u64).map_err(|_| {
            SdkError::InternalError(format!(
                "IndexedDB blob metadata chunk count overflow: {}",
                chunk_count_u64
            ))
        })?;
        Ok((data_len, chunk_count, checksum))
    }

    async fn load_blob_metadata(&self, key: &str) -> Result<Option<(usize, usize, u64)>> {
        let metadata = self
            .im_storage
            .get_session_key(Self::metadata_session_id(key))
            .await
            .map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to load IndexedDB blob metadata for key '{}': {}",
                    key, err
                ))
            })?;

        match metadata {
            Some(metadata) => Ok(Some(Self::decode_blob_metadata(&metadata)?)),
            None => Ok(None),
        }
    }

    async fn store_blob_raw(&self, key: &str, data: &[u8]) -> Result<()> {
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
            let chunk_key = ImSessionKey::new(chunk_data, i64::MAX);
            self.im_storage
                .store_session_key(Self::chunk_session_id(key, chunk_index), chunk_key)
                .await
                .map_err(|err| {
                    SdkError::InternalError(format!(
                        "Failed to store IndexedDB blob chunk {} for key '{}': {}",
                        chunk_index, key, err
                    ))
                })?;
        }

        let metadata = Self::encode_blob_metadata(data.len(), chunk_count, Self::checksum(data));
        self.im_storage
            .store_session_key(Self::metadata_session_id(key), metadata)
            .await
            .map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to store IndexedDB blob metadata for key '{}': {}",
                    key, err
                ))
            })?;

        if previous_chunk_count > chunk_count {
            for chunk_index in chunk_count..previous_chunk_count {
                self.im_storage
                    .delete_session_key(Self::chunk_session_id(key, chunk_index))
                    .await
                    .map_err(|err| {
                        SdkError::InternalError(format!(
                            "Failed to delete stale IndexedDB blob chunk {} for key '{}': {}",
                            chunk_index, key, err
                        ))
                    })?;
            }
        }

        Ok(())
    }

    async fn load_blob_raw(&self, key: &str) -> Result<Option<Vec<u8>>> {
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
                    SdkError::InternalError(format!(
                        "Failed to load IndexedDB blob chunk {} for key '{}': {}",
                        chunk_index, key, err
                    ))
                })?
                .ok_or_else(|| {
                    SdkError::InternalError(format!(
                        "IndexedDB blob chunk {} missing for key '{}'",
                        chunk_index, key
                    ))
                })?;
            data.extend_from_slice(&chunk.symmetric_key);
        }

        data.truncate(data_len);
        let actual_checksum = Self::checksum(&data);
        if actual_checksum != expected_checksum {
            return Err(SdkError::InternalError(format!(
                "IndexedDB blob checksum mismatch for key '{}': expected {}, actual {}",
                key, expected_checksum, actual_checksum
            )));
        }

        Ok(Some(data))
    }

    async fn delete_blob_raw(&self, key: &str) -> Result<()> {
        if let Some((_, chunk_count, _)) = self.load_blob_metadata(key).await? {
            for chunk_index in 0..chunk_count {
                self.im_storage
                    .delete_session_key(Self::chunk_session_id(key, chunk_index))
                    .await
                    .map_err(|err| {
                        SdkError::InternalError(format!(
                            "Failed to delete IndexedDB blob chunk {} for key '{}': {}",
                            chunk_index, key, err
                        ))
                    })?;
            }

            self.im_storage
                .delete_session_key(Self::metadata_session_id(key))
                .await
                .map_err(|err| {
                    SdkError::InternalError(format!(
                        "Failed to delete IndexedDB blob metadata for key '{}': {}",
                        key, err
                    ))
                })?;
        }

        Ok(())
    }

    async fn load_registry(&self) -> Result<Vec<String>> {
        let Some(registry_data) = self.load_blob_raw(Self::SESSION_REGISTRY_KEY).await? else {
            return Ok(Vec::new());
        };

        serde_json::from_slice::<Vec<String>>(&registry_data).map_err(|err| {
            SdkError::InternalError(format!("Failed to decode IndexedDB key registry: {}", err))
        })
    }

    async fn persist_registry(&self, registry: &[String]) -> Result<()> {
        let encoded = serde_json::to_vec(registry).map_err(|err| {
            SdkError::InternalError(format!("Failed to encode IndexedDB key registry: {}", err))
        })?;
        self.store_blob_raw(Self::SESSION_REGISTRY_KEY, &encoded)
            .await
    }

    async fn track_registry_key(&self, key: &str) -> Result<()> {
        if key == Self::SESSION_REGISTRY_KEY {
            return Ok(());
        }
        let mut registry = self.load_registry().await?;
        if !registry.iter().any(|entry| entry == key) {
            registry.push(key.to_string());
            self.persist_registry(&registry).await?;
        }
        Ok(())
    }

    async fn untrack_registry_key(&self, key: &str) -> Result<()> {
        if key == Self::SESSION_REGISTRY_KEY {
            return Ok(());
        }
        let mut registry = self.load_registry().await?;
        let previous_len = registry.len();
        registry.retain(|entry| entry != key);
        if registry.len() != previous_len {
            self.persist_registry(&registry).await?;
        }
        Ok(())
    }

    async fn store_blob(&self, key: &str, data: &[u8]) -> Result<()> {
        self.store_blob_raw(key, data).await?;
        self.track_registry_key(key).await
    }

    async fn delete_blob(&self, key: &str) -> Result<()> {
        self.delete_blob_raw(key).await?;
        self.untrack_registry_key(key).await
    }

    async fn load_message_index(&self) -> Result<Vec<PersistedMessageIndexEntry>> {
        let Some(data) = self.load_blob_raw(Self::MESSAGE_INDEX_BLOB_KEY).await? else {
            return Ok(Vec::new());
        };

        let mut index =
            serde_json::from_slice::<Vec<PersistedMessageIndexEntry>>(&data).map_err(|err| {
                SdkError::InternalError(format!("Failed to deserialize message index: {}", err))
            })?;

        // Normalize legacy data: keep newest unique key entries and stable desc order.
        index.sort_by(Self::compare_message_index_entries_desc);
        let mut seen = HashSet::new();
        index.retain(|entry| seen.insert(entry.key.clone()));
        Ok(index)
    }

    async fn persist_message_index(&self, index: &[PersistedMessageIndexEntry]) -> Result<()> {
        let encoded = serde_json::to_vec(index).map_err(|err| {
            SdkError::InternalError(format!("Failed to serialize message index: {}", err))
        })?;
        self.store_blob_raw(Self::MESSAGE_INDEX_BLOB_KEY, &encoded)
            .await
    }

    async fn rebuild_user_bucket_index_from_global(
        &self,
        user_id: i64,
    ) -> Result<Vec<PersistedMessageBucketEntry>> {
        let mut bucket_entries: Vec<PersistedMessageBucketEntry> = self
            .load_message_index()
            .await?
            .into_iter()
            .filter(|entry| entry.from_user == user_id || entry.to_user == user_id)
            .map(|entry| PersistedMessageBucketEntry {
                key: entry.key,
                timestamp: entry.timestamp,
            })
            .collect();

        bucket_entries.sort_by(Self::compare_message_bucket_entries_desc);
        let mut seen = HashSet::new();
        bucket_entries.retain(|entry| seen.insert(entry.key.clone()));

        if !bucket_entries.is_empty() {
            self.persist_user_bucket_index(user_id, &bucket_entries)
                .await?;
        }

        Ok(bucket_entries)
    }

    async fn load_user_bucket_index(
        &self,
        user_id: i64,
    ) -> Result<Vec<PersistedMessageBucketEntry>> {
        if let Some(meta) = self.load_user_bucket_meta(user_id).await? {
            if meta.segment_size == 0 {
                return Err(SdkError::InternalError(format!(
                    "Invalid bucket segment size for user {}: 0",
                    user_id
                )));
            }

            let mut entries = Vec::with_capacity(meta.total_entries);
            for segment_index in 0..meta.segment_count {
                let mut segment = self
                    .load_user_bucket_segment(user_id, segment_index)
                    .await?;
                entries.append(&mut segment);
            }

            entries.truncate(meta.total_entries);
            entries.sort_by(Self::compare_message_bucket_entries_desc);
            let mut seen = HashSet::new();
            entries.retain(|entry| seen.insert(entry.key.clone()));
            return Ok(entries);
        }

        let bucket_key = Self::message_bucket_blob_key(user_id);
        let Some(data) = self.load_blob_raw(&bucket_key).await? else {
            return self.rebuild_user_bucket_index_from_global(user_id).await;
        };

        let mut bucket_entries = serde_json::from_slice::<Vec<PersistedMessageBucketEntry>>(&data)
            .map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to deserialize message bucket index for user {}: {}",
                    user_id, err
                ))
            })?;

        bucket_entries.sort_by(Self::compare_message_bucket_entries_desc);
        let mut seen = HashSet::new();
        bucket_entries.retain(|entry| seen.insert(entry.key.clone()));

        if !bucket_entries.is_empty() {
            self.persist_user_bucket_index_segmented(user_id, &bucket_entries)
                .await?;
            self.delete_blob(&bucket_key).await?;
        }

        Ok(bucket_entries)
    }

    async fn load_user_bucket_meta(
        &self,
        user_id: i64,
    ) -> Result<Option<PersistedMessageBucketMeta>> {
        if let Some(meta) = self.cached_user_bucket_meta(user_id).await {
            return Ok(Some(meta));
        }

        let meta_key = Self::message_bucket_meta_blob_key(user_id);
        let Some(data) = self.load_blob_raw(&meta_key).await? else {
            self.remove_cached_user_bucket_meta(user_id).await;
            return Ok(None);
        };

        let meta = serde_json::from_slice::<PersistedMessageBucketMeta>(&data).map_err(|err| {
            SdkError::InternalError(format!(
                "Failed to deserialize message bucket meta for user {}: {}",
                user_id, err
            ))
        })?;
        self.cache_user_bucket_meta(user_id, meta.clone()).await;
        Ok(Some(meta))
    }

    async fn load_user_bucket_segment(
        &self,
        user_id: i64,
        segment_index: usize,
    ) -> Result<Vec<PersistedMessageBucketEntry>> {
        if let Some(cached) = self
            .cached_user_bucket_segment(user_id, segment_index)
            .await
        {
            return Ok(cached);
        }

        let segment_key = Self::message_bucket_segment_blob_key(user_id, segment_index);
        let data = self.load_blob_raw(&segment_key).await?.ok_or_else(|| {
            SdkError::InternalError(format!(
                "Message bucket segment {} missing for user {}",
                segment_index, user_id
            ))
        })?;

        let mut entries = serde_json::from_slice::<Vec<PersistedMessageBucketEntry>>(&data)
            .map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to deserialize message bucket segment {} for user {}: {}",
                    segment_index, user_id, err
                ))
            })?;

        entries.sort_by(Self::compare_message_bucket_entries_desc);
        let mut seen = HashSet::new();
        entries.retain(|entry| seen.insert(entry.key.clone()));
        self.cache_user_bucket_segment(user_id, segment_index, entries.clone())
            .await;
        Ok(entries)
    }

    async fn load_user_bucket_index_range(
        &self,
        user_id: i64,
        offset: usize,
        limit: usize,
        meta_hint: Option<&PersistedMessageBucketMeta>,
    ) -> Result<Vec<PersistedMessageBucketEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let meta = match meta_hint {
            Some(meta) => Some(meta.clone()),
            None => self.load_user_bucket_meta(user_id).await?,
        };

        if let Some(meta) = meta {
            if offset >= meta.total_entries {
                return Ok(Vec::new());
            }
            if meta.segment_size == 0 {
                return Err(SdkError::InternalError(format!(
                    "Invalid bucket segment size for user {}: 0",
                    user_id
                )));
            }

            let end = offset.saturating_add(limit).min(meta.total_entries);
            let start_segment = offset / meta.segment_size;
            let end_segment = (end - 1) / meta.segment_size;

            let mut collected = Vec::new();
            for segment_index in start_segment..=end_segment {
                let mut segment = self
                    .load_user_bucket_segment(user_id, segment_index)
                    .await?;
                collected.append(&mut segment);
            }

            let start_base = start_segment * meta.segment_size;
            let local_start = offset.saturating_sub(start_base);
            if local_start >= collected.len() {
                return Ok(Vec::new());
            }
            let expected_len = end.saturating_sub(offset);
            let local_end = local_start
                .saturating_add(expected_len)
                .min(collected.len());
            return Ok(collected[local_start..local_end].to_vec());
        }

        let all_entries = self.load_user_bucket_index(user_id).await?;
        if offset >= all_entries.len() {
            return Ok(Vec::new());
        }
        let end = offset.saturating_add(limit).min(all_entries.len());
        Ok(all_entries[offset..end].to_vec())
    }

    async fn load_user_bucket_index_range_with_cursor_hint(
        &self,
        user_id: i64,
        offset: usize,
        limit: usize,
        meta: &PersistedMessageBucketMeta,
        cursor_hint: Option<PlatformStorageSegmentCursorHint>,
    ) -> Result<Vec<PersistedMessageBucketEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        if offset >= meta.total_entries {
            return Ok(Vec::new());
        }
        if meta.segment_size == 0 {
            return Err(SdkError::InternalError(format!(
                "Invalid bucket segment size for user {}: 0",
                user_id
            )));
        }

        let default_start_segment = offset / meta.segment_size;
        let default_entry_offset = offset % meta.segment_size;
        let mut start_segment = default_start_segment;
        let mut entry_offset = default_entry_offset;

        if let Some(hint) = cursor_hint {
            let hinted_absolute_offset = hint
                .segment_index
                .saturating_mul(meta.segment_size)
                .saturating_add(hint.entry_offset);
            let hint_matches = hint.total_entries == meta.total_entries
                && hint.segment_index < meta.segment_count
                && hint.entry_offset < meta.segment_size
                && hinted_absolute_offset == offset;
            if hint_matches {
                start_segment = hint.segment_index;
                entry_offset = hint.entry_offset;
            }
        }

        let end = offset.saturating_add(limit).min(meta.total_entries);
        let end_segment = (end - 1) / meta.segment_size;

        let mut collected = Vec::new();
        for segment_index in start_segment..=end_segment {
            let mut segment = self
                .load_user_bucket_segment(user_id, segment_index)
                .await?;
            collected.append(&mut segment);
        }

        if entry_offset >= collected.len() {
            return Ok(Vec::new());
        }

        let expected_len = end.saturating_sub(offset);
        let local_end = entry_offset
            .saturating_add(expected_len)
            .min(collected.len());
        Ok(collected[entry_offset..local_end].to_vec())
    }

    async fn clear_user_bucket_segmented_index(&self, user_id: i64) -> Result<()> {
        if let Some(meta) = self.load_user_bucket_meta(user_id).await? {
            for segment_index in 0..meta.segment_count {
                let segment_key = Self::message_bucket_segment_blob_key(user_id, segment_index);
                self.delete_blob(&segment_key).await?;
            }
        }

        let meta_key = Self::message_bucket_meta_blob_key(user_id);
        self.delete_blob(&meta_key).await?;
        self.invalidate_user_bucket_cache(user_id).await;
        Ok(())
    }

    async fn persist_user_bucket_index_segmented(
        &self,
        user_id: i64,
        entries: &[PersistedMessageBucketEntry],
    ) -> Result<()> {
        let previous_segment_count = self
            .load_user_bucket_meta(user_id)
            .await?
            .map(|meta| meta.segment_count)
            .unwrap_or(0);

        self.invalidate_user_bucket_cache(user_id).await;

        let segment_size = Self::MESSAGE_BUCKET_SEGMENT_SIZE;
        let segment_count = (entries.len() + segment_size - 1) / segment_size;

        for (segment_index, chunk) in entries.chunks(segment_size).enumerate() {
            let segment_key = Self::message_bucket_segment_blob_key(user_id, segment_index);
            let encoded = serde_json::to_vec(chunk).map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to serialize message bucket segment {} for user {}: {}",
                    segment_index, user_id, err
                ))
            })?;
            self.store_blob(&segment_key, &encoded).await?;
            self.cache_user_bucket_segment(user_id, segment_index, chunk.to_vec())
                .await;
        }

        for stale_segment in segment_count..previous_segment_count {
            let stale_key = Self::message_bucket_segment_blob_key(user_id, stale_segment);
            self.delete_blob(&stale_key).await?;
        }

        let meta = PersistedMessageBucketMeta {
            segment_size,
            total_entries: entries.len(),
            segment_count,
        };
        let meta_key = Self::message_bucket_meta_blob_key(user_id);
        let encoded_meta = serde_json::to_vec(&meta).map_err(|err| {
            SdkError::InternalError(format!(
                "Failed to serialize message bucket meta for user {}: {}",
                user_id, err
            ))
        })?;
        self.store_blob(&meta_key, &encoded_meta).await?;
        self.cache_user_bucket_meta(user_id, meta).await;
        Ok(())
    }

    async fn persist_user_bucket_index(
        &self,
        user_id: i64,
        entries: &[PersistedMessageBucketEntry],
    ) -> Result<()> {
        let bucket_key = Self::message_bucket_blob_key(user_id);
        if entries.is_empty() {
            self.delete_blob(&bucket_key).await?;
            self.clear_user_bucket_segmented_index(user_id).await?;
            return Ok(());
        }

        self.persist_user_bucket_index_segmented(user_id, entries)
            .await?;
        self.delete_blob(&bucket_key).await
    }

    async fn upsert_user_bucket_entry(
        &self,
        user_id: i64,
        message_key: &str,
        timestamp: i64,
    ) -> Result<()> {
        let mut bucket_entries = self.load_user_bucket_index(user_id).await?;
        bucket_entries.retain(|entry| entry.key != message_key);

        let new_entry = PersistedMessageBucketEntry {
            key: message_key.to_string(),
            timestamp,
        };
        let insert_at = bucket_entries
            .binary_search_by(|entry| Self::compare_message_bucket_entries_desc(entry, &new_entry))
            .unwrap_or_else(|index| index);
        bucket_entries.insert(insert_at, new_entry);

        self.persist_user_bucket_index(user_id, &bucket_entries)
            .await
    }

    async fn remove_keys_from_user_bucket(
        &self,
        user_id: i64,
        keys: &HashSet<String>,
    ) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut bucket_entries = self.load_user_bucket_index(user_id).await?;
        let original_len = bucket_entries.len();
        bucket_entries.retain(|entry| !keys.contains(&entry.key));
        if bucket_entries.len() != original_len {
            self.persist_user_bucket_index(user_id, &bucket_entries)
                .await?;
        }
        Ok(())
    }

    async fn load_persisted_message(&self, message_key: &str) -> Result<Option<Message>> {
        let payload_key = Self::message_payload_blob_key(message_key);
        let Some(data) = self.load_blob_raw(&payload_key).await? else {
            return Ok(None);
        };

        serde_json::from_slice::<Message>(&data)
            .map(Some)
            .map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to deserialize persisted message '{}': {}",
                    message_key, err
                ))
            })
    }

    async fn store_message(&self, message: &Message) -> Result<()> {
        let message_key = Self::message_identity_key(message);
        let payload_key = Self::message_payload_blob_key(&message_key);
        let payload = serde_json::to_vec(message).map_err(|err| {
            SdkError::InternalError(format!(
                "Failed to serialize message '{}' for persistence: {}",
                message_key, err
            ))
        })?;
        self.store_blob_raw(&payload_key, &payload).await?;

        let mut message_index = self.load_message_index().await?;
        message_index.retain(|entry| entry.key != message_key);

        let new_entry = PersistedMessageIndexEntry {
            key: message_key.clone(),
            from_user: message.from_user,
            to_user: message.to_user,
            timestamp: message.timestamp,
        };

        let insert_at = message_index
            .binary_search_by(|entry| Self::compare_message_index_entries_desc(entry, &new_entry))
            .unwrap_or_else(|index| index);
        message_index.insert(insert_at, new_entry);

        let mut overflow_entries = Vec::new();
        if message_index.len() > Self::MAX_PERSISTED_MESSAGES {
            overflow_entries = message_index.split_off(Self::MAX_PERSISTED_MESSAGES);
        }

        self.persist_message_index(&message_index).await?;

        for user_id in Self::collect_bucket_user_ids(message.from_user, message.to_user) {
            self.upsert_user_bucket_entry(user_id, &message_key, message.timestamp)
                .await?;
        }

        if !overflow_entries.is_empty() {
            let mut user_bucket_cleanup: HashMap<i64, HashSet<String>> = HashMap::new();
            for overflow_entry in overflow_entries {
                let payload_key = Self::message_payload_blob_key(&overflow_entry.key);
                self.delete_blob_raw(&payload_key).await?;

                for user_id in
                    Self::collect_bucket_user_ids(overflow_entry.from_user, overflow_entry.to_user)
                {
                    user_bucket_cleanup
                        .entry(user_id)
                        .or_default()
                        .insert(overflow_entry.key.clone());
                }
            }

            for (user_id, keys) in user_bucket_cleanup {
                self.remove_keys_from_user_bucket(user_id, &keys).await?;
            }
        }
        Ok(())
    }

    async fn cleanup_missing_message_keys(
        &self,
        user_id: i64,
        missing_keys: &HashSet<String>,
    ) -> Result<()> {
        if missing_keys.is_empty() {
            return Ok(());
        }

        self.remove_keys_from_user_bucket(user_id, missing_keys)
            .await?;

        let mut compacted_index = self.load_message_index().await?;
        let original_len = compacted_index.len();
        let mut user_bucket_cleanup: HashMap<i64, HashSet<String>> = HashMap::new();

        compacted_index.retain(|entry| {
            if missing_keys.contains(&entry.key) {
                for affected_user in Self::collect_bucket_user_ids(entry.from_user, entry.to_user) {
                    user_bucket_cleanup
                        .entry(affected_user)
                        .or_default()
                        .insert(entry.key.clone());
                }
                false
            } else {
                true
            }
        });

        if compacted_index.len() != original_len {
            self.persist_message_index(&compacted_index).await?;
        }

        for (affected_user, keys) in user_bucket_cleanup {
            self.remove_keys_from_user_bucket(affected_user, &keys)
                .await?;
        }

        for missing_key in missing_keys {
            let payload_key = Self::message_payload_blob_key(missing_key);
            self.delete_blob_raw(&payload_key).await?;
        }

        Ok(())
    }

    async fn load_messages_page(
        &self,
        user_id: i64,
        limit: usize,
        offset: usize,
        cursor_hint: Option<PlatformStorageSegmentCursorHint>,
    ) -> Result<MessageHistoryPage> {
        if limit == 0 {
            return Ok(MessageHistoryPage {
                messages: Vec::new(),
                next_cursor: None,
            });
        }

        let bucket_meta = self.load_user_bucket_meta(user_id).await?;
        let legacy_bucket_entries = if bucket_meta.is_none() {
            Some(self.load_user_bucket_index(user_id).await?)
        } else {
            None
        };

        let total_entries = match (&bucket_meta, &legacy_bucket_entries) {
            (Some(meta), _) => meta.total_entries,
            (None, Some(entries)) => entries.len(),
            (None, None) => 0,
        };
        if offset >= total_entries {
            return Ok(MessageHistoryPage {
                messages: Vec::new(),
                next_cursor: None,
            });
        }

        let mut messages = Vec::with_capacity(limit.min(total_entries.saturating_sub(offset)));
        let mut missing_keys = HashSet::new();
        let mut scan_index = offset;

        while scan_index < total_entries && messages.len() < limit {
            let remaining_needed = limit.saturating_sub(messages.len());
            let remaining_entries = total_entries.saturating_sub(scan_index);
            let batch_limit = remaining_needed.max(32).min(remaining_entries);
            let batch_entries = if let Some(entries) = &legacy_bucket_entries {
                if scan_index >= entries.len() {
                    Vec::new()
                } else {
                    let batch_end = scan_index.saturating_add(batch_limit).min(entries.len());
                    entries[scan_index..batch_end].to_vec()
                }
            } else {
                if let Some(meta) = bucket_meta.as_ref() {
                    let hint_for_current_scan = if scan_index == offset {
                        cursor_hint
                    } else if meta.segment_size > 0 {
                        Some(PlatformStorageSegmentCursorHint {
                            segment_index: scan_index / meta.segment_size,
                            entry_offset: scan_index % meta.segment_size,
                            total_entries: meta.total_entries,
                        })
                    } else {
                        None
                    };
                    self.load_user_bucket_index_range_with_cursor_hint(
                        user_id,
                        scan_index,
                        batch_limit,
                        meta,
                        hint_for_current_scan,
                    )
                    .await?
                } else {
                    self.load_user_bucket_index_range(user_id, scan_index, batch_limit, None)
                        .await?
                }
            };

            if batch_entries.is_empty() {
                break;
            }

            for entry in batch_entries {
                if messages.len() >= limit {
                    break;
                }
                let message_key = entry.key;
                match self.load_persisted_message(&message_key).await? {
                    Some(message) => messages.push(message),
                    None => {
                        missing_keys.insert(message_key);
                    }
                }
                scan_index = scan_index.saturating_add(1);
            }
        }

        if !missing_keys.is_empty() {
            self.cleanup_missing_message_keys(user_id, &missing_keys)
                .await?;
        }

        // Use scan_index (not returned message count) to avoid duplicate pages when
        // some indexed keys are missing and cleaned up during pagination.
        let next_cursor = if let Some(meta) = bucket_meta.as_ref() {
            if meta.segment_size > 0 {
                next_cursor_after_segment_scan(
                    scan_index,
                    PlatformStorageSegmentCursorHint {
                        segment_index: scan_index / meta.segment_size,
                        entry_offset: scan_index % meta.segment_size,
                        total_entries: meta.total_entries,
                    },
                )
            } else {
                next_cursor_after_index_scan(scan_index, total_entries)
            }
        } else {
            next_cursor_after_index_scan(scan_index, total_entries)
        };

        Ok(MessageHistoryPage {
            messages,
            next_cursor,
        })
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        let page = self.load_messages_page(user_id, limit, 0, None).await?;
        Ok(page.messages)
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        let im_device = ImDeviceInfo {
            device_id: device.device_id,
            device_model: device.device_name.clone(),
            os_version: device.platform.clone(),
            app_version: "1.0.0".to_string(),
        };
        self.im_storage
            .store_device_info(device.device_id, im_device)
            .await
            .map_err(|err| {
                SdkError::InternalError(format!(
                    "Failed to store device info in IndexedDB: {}",
                    err
                ))
            })?;

        let encoded = serde_json::to_vec(device).map_err(|err| {
            SdkError::InternalError(format!("Failed to serialize device info: {}", err))
        })?;
        self.store_blob(Self::DEVICE_INFO_BLOB_KEY, &encoded).await
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        let Some(data) = self.load_blob_raw(Self::DEVICE_INFO_BLOB_KEY).await? else {
            return Ok(None);
        };

        let device = serde_json::from_slice::<ClientDeviceInfo>(&data).map_err(|err| {
            SdkError::InternalError(format!("Failed to deserialize device info: {}", err))
        })?;
        Ok(Some(device))
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        self.store_blob(key, data).await
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.load_blob_raw(key).await
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        self.delete_blob(key).await
    }

    async fn clear_all(&self) -> Result<()> {
        let mut registry = self.load_registry().await?;
        if !registry
            .iter()
            .any(|entry| entry == Self::DEVICE_INFO_BLOB_KEY)
        {
            registry.push(Self::DEVICE_INFO_BLOB_KEY.to_string());
        }
        if !registry
            .iter()
            .any(|entry| entry == Self::MESSAGE_INDEX_BLOB_KEY)
        {
            registry.push(Self::MESSAGE_INDEX_BLOB_KEY.to_string());
        }

        let message_index = self.load_message_index().await?;
        for entry in &message_index {
            let payload_key = Self::message_payload_blob_key(&entry.key);
            self.delete_blob_raw(&payload_key).await?;
        }

        for key in registry
            .iter()
            .filter(|entry| entry.as_str() != Self::SESSION_REGISTRY_KEY)
        {
            self.delete_blob_raw(key).await?;
        }

        self.delete_blob_raw(Self::SESSION_REGISTRY_KEY).await?;
        self.invalidate_all_bucket_cache().await;
        Ok(())
    }
}

/// WASM IndexedDB storage implementation
#[cfg(target_arch = "wasm32")]
pub struct WasmIndexedDbStorage {
    #[allow(dead_code)]
    db_name: String,
    backend: WasmStorageBackend,
}

#[cfg(target_arch = "wasm32")]
impl WasmIndexedDbStorage {
    pub async fn new(db_name: &str) -> Result<Self> {
        #[cfg(feature = "sqlite")]
        {
            match crate::storage_legacy::WasmStorage::new(db_name).await {
                Ok(storage) => {
                    return Ok(Self {
                        db_name: db_name.to_string(),
                        backend: WasmStorageBackend::Sqlite(storage),
                    });
                }
                Err(err) => {
                    warn!(
                        "Failed to initialize wasm sqlite storage '{}': {}. Falling back to next backend.",
                        db_name, err
                    );
                }
            }
        }

        #[cfg(feature = "client-storage-indexeddb")]
        {
            match WasmClientIndexedDbStorage::new(db_name).await {
                Ok(storage) => {
                    info!(
                        "Initialized wasm IndexedDB storage backend (client-storage-indexeddb) for '{}'",
                        db_name
                    );
                    return Ok(Self {
                        db_name: db_name.to_string(),
                        backend: WasmStorageBackend::IndexedDb(storage),
                    });
                }
                Err(err) => {
                    warn!(
                        "Failed to initialize wasm IndexedDB client-storage backend '{}': {}. Falling back to in-memory storage.",
                        db_name, err
                    );
                }
            }
        }

        debug!(
            "No persistent wasm storage backend available for '{}', using in-memory storage backend",
            db_name
        );

        Ok(Self {
            db_name: db_name.to_string(),
            backend: WasmStorageBackend::Memory(InMemoryStorage::new()),
        })
    }
}

#[cfg(target_arch = "wasm32")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformStorage for WasmIndexedDbStorage {
    async fn store_message(&self, message: &Message) -> Result<()> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.store_message(message).await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.store_message(message).await,
            WasmStorageBackend::Memory(memory) => memory.store_message(message).await,
        }
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.load_messages(user_id, limit).await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.load_messages(user_id, limit).await,
            WasmStorageBackend::Memory(memory) => memory.load_messages(user_id, limit).await,
        }
    }

    async fn load_messages_with_cursor(
        &self,
        user_id: i64,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<MessageHistoryPage> {
        if limit == 0 {
            return Ok(MessageHistoryPage {
                messages: Vec::new(),
                next_cursor: None,
            });
        }

        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => {
                let offset = decode_platform_storage_cursor(cursor)?;
                let fetch_limit = offset.saturating_add(limit).saturating_add(1);
                let history = storage.load_messages(user_id, fetch_limit).await?;
                Ok(build_platform_storage_page(history, offset, limit))
            }
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => {
                let cursor_state = decode_platform_storage_cursor_state(cursor)?;
                storage
                    .load_messages_page(
                        user_id,
                        limit,
                        cursor_state.offset,
                        cursor_state.segment_hint,
                    )
                    .await
            }
            WasmStorageBackend::Memory(memory) => {
                memory
                    .load_messages_with_cursor(user_id, limit, cursor)
                    .await
            }
        }
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.store_device_info(device).await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.store_device_info(device).await,
            WasmStorageBackend::Memory(memory) => memory.store_device_info(device).await,
        }
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.load_device_info().await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.load_device_info().await,
            WasmStorageBackend::Memory(memory) => memory.load_device_info().await,
        }
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.store_session_data(key, data).await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.store_session_data(key, data).await,
            WasmStorageBackend::Memory(memory) => memory.store_session_data(key, data).await,
        }
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.load_session_data(key).await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.load_session_data(key).await,
            WasmStorageBackend::Memory(memory) => memory.load_session_data(key).await,
        }
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => storage.delete_session_data(key).await,
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.delete_session_data(key).await,
            WasmStorageBackend::Memory(memory) => memory.delete_session_data(key).await,
        }
    }

    async fn clear_all(&self) -> Result<()> {
        match &self.backend {
            #[cfg(feature = "sqlite")]
            WasmStorageBackend::Sqlite(storage) => {
                let result: Result<()> = storage.clear_all().await;
                if result.is_ok() {
                    info!(
                        "Cleared wasm sqlite platform storage for database '{}'",
                        self.db_name
                    );
                }
                result
            }
            #[cfg(feature = "client-storage-indexeddb")]
            WasmStorageBackend::IndexedDb(storage) => storage.clear_all().await,
            WasmStorageBackend::Memory(memory) => memory.clear_all().await,
        }
    }
}

/// In-memory storage implementation (fallback for both platforms)
pub struct InMemoryStorage {
    messages: Arc<RwLock<Vec<Message>>>,
    device_info: Arc<RwLock<Option<ClientDeviceInfo>>>,
    session_data: Arc<RwLock<HashMap<String, Vec<u8>>>>,
}

impl InMemoryStorage {
    pub fn new() -> Self {
        Self {
            messages: Arc::new(RwLock::new(Vec::new())),
            device_info: Arc::new(RwLock::new(None)),
            session_data: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformStorage for InMemoryStorage {
    async fn store_message(&self, message: &Message) -> Result<()> {
        debug!("Storing message {} in memory", message.id);
        let mut messages = self.messages.write().await;
        messages.push(message.clone());
        Ok(())
    }

    async fn load_messages(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        debug!(
            "Loading {} messages for user {} from memory",
            limit, user_id
        );
        let messages = self.messages.read().await;
        let mut filtered: Vec<Message> = messages
            .iter()
            .filter(|message| message.to_user == user_id || message.from_user == user_id)
            .cloned()
            .collect();
        filtered.sort_by_key(|message| message.timestamp);
        filtered.reverse();
        filtered.truncate(limit);
        Ok(filtered)
    }

    async fn store_device_info(&self, device: &ClientDeviceInfo) -> Result<()> {
        debug!("Storing device info {} in memory", device.device_id);
        let mut device_info = self.device_info.write().await;
        *device_info = Some(device.clone());
        Ok(())
    }

    async fn load_device_info(&self) -> Result<Option<ClientDeviceInfo>> {
        debug!("Loading device info from memory");
        Ok(self.device_info.read().await.clone())
    }

    async fn store_session_data(&self, key: &str, data: &[u8]) -> Result<()> {
        debug!("Storing session data '{}' in memory", key);
        let mut session_data = self.session_data.write().await;
        session_data.insert(key.to_string(), data.to_vec());
        Ok(())
    }

    async fn load_session_data(&self, key: &str) -> Result<Option<Vec<u8>>> {
        debug!("Loading session data '{}' from memory", key);
        Ok(self.session_data.read().await.get(key).cloned())
    }

    async fn delete_session_data(&self, key: &str) -> Result<()> {
        debug!("Deleting session data '{}' from memory", key);
        self.session_data.write().await.remove(key);
        Ok(())
    }

    async fn clear_all(&self) -> Result<()> {
        debug!("Clearing all data from memory");
        self.messages.write().await.clear();
        self.session_data.write().await.clear();
        *self.device_info.write().await = None;
        Ok(())
    }
}

// Transport implementations (lightweight runtime shims)

/// Native TCP transport implementation
#[cfg(not(target_arch = "wasm32"))]
pub struct NativeTcpTransport {
    connected: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeTcpTransport {
    pub fn new() -> Self {
        Self { connected: false }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformTransport for NativeTcpTransport {
    async fn connect(&mut self, url: &str) -> Result<()> {
        info!("TCP transport connecting to: {}", url);
        self.connected = true;
        Ok(())
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        if !self.connected {
            return Err(SdkError::NotConnected(
                "TCP transport is not connected".to_string(),
            ));
        }
        debug!("TCP transport sending {} bytes", data.len());
        Ok(())
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        if !self.connected {
            return Err(SdkError::NotConnected(
                "TCP transport is not connected".to_string(),
            ));
        }
        debug!("TCP transport receiving data");
        Ok(Vec::new())
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn get_connection_info(&self) -> String {
        "TCP Connection".to_string()
    }

    async fn close(&mut self) -> Result<()> {
        info!("TCP transport closing connection");
        self.connected = false;
        Ok(())
    }
}

/// Native WebSocket transport implementation
#[cfg(not(target_arch = "wasm32"))]
pub struct NativeWebSocketTransport {
    connected: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeWebSocketTransport {
    pub fn new() -> Self {
        Self { connected: false }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformTransport for NativeWebSocketTransport {
    async fn connect(&mut self, url: &str) -> Result<()> {
        info!("Native WebSocket transport connecting to: {}", url);
        self.connected = true;
        Ok(())
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        if !self.connected {
            return Err(SdkError::NotConnected(
                "Native WebSocket transport is not connected".to_string(),
            ));
        }
        debug!("Native WebSocket transport sending {} bytes", data.len());
        Ok(())
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        if !self.connected {
            return Err(SdkError::NotConnected(
                "Native WebSocket transport is not connected".to_string(),
            ));
        }
        debug!("Native WebSocket transport receiving data");
        Ok(Vec::new())
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn get_connection_info(&self) -> String {
        "Native WebSocket Connection".to_string()
    }

    async fn close(&mut self) -> Result<()> {
        info!("Native WebSocket transport closing connection");
        self.connected = false;
        Ok(())
    }
}

/// WASM WebSocket transport implementation
#[cfg(target_arch = "wasm32")]
pub struct WasmWebSocketTransport {
    connected: bool,
}

#[cfg(target_arch = "wasm32")]
impl WasmWebSocketTransport {
    pub fn new() -> Self {
        Self { connected: false }
    }
}

#[cfg(target_arch = "wasm32")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl PlatformTransport for WasmWebSocketTransport {
    async fn connect(&mut self, url: &str) -> Result<()> {
        info!("WASM WebSocket transport connecting to: {}", url);
        self.connected = true;
        Ok(())
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        if !self.connected {
            return Err(SdkError::NotConnected(
                "WASM WebSocket transport is not connected".to_string(),
            ));
        }
        debug!("WASM WebSocket transport sending {} bytes", data.len());
        Ok(())
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        if !self.connected {
            return Err(SdkError::NotConnected(
                "WASM WebSocket transport is not connected".to_string(),
            ));
        }
        debug!("WASM WebSocket transport receiving data");
        Ok(Vec::new())
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn get_connection_info(&self) -> String {
        "WASM WebSocket Connection".to_string()
    }

    async fn close(&mut self) -> Result<()> {
        info!("WASM WebSocket transport closing connection");
        self.connected = false;
        Ok(())
    }
}

/// Factory function to create the appropriate platform adapter
pub fn create_platform_adapter() -> Box<dyn PlatformAdapter> {
    #[cfg(target_arch = "wasm32")]
    {
        Box::new(WasmPlatformAdapter::new())
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        Box::new(NativePlatformAdapter::new())
    }
}

/// Utility function to get current platform type
pub fn get_current_platform() -> PlatformType {
    #[cfg(target_arch = "wasm32")]
    return PlatformType::Wasm;

    #[cfg(not(target_arch = "wasm32"))]
    return PlatformType::Native;
}

/// Utility function to check if a transport is supported on current platform
pub fn is_transport_supported(transport: TransportType) -> bool {
    match get_current_platform() {
        PlatformType::Native => true, // Native supports both TCP and WebSocket
        PlatformType::Wasm => matches!(transport, TransportType::WebSocket), // WASM only supports WebSocket
    }
}

/// Utility function to check if a storage type is supported on current platform
pub fn is_storage_supported(storage: StorageType) -> bool {
    match get_current_platform() {
        PlatformType::Native => matches!(storage, StorageType::Redb | StorageType::InMemory),
        PlatformType::Wasm => matches!(storage, StorageType::IndexedDb | StorageType::InMemory),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        encrypted_message, group_call_message, input_group_call, peer, text_with_entities,
        uk_message, uk_update, uk_updates, EncryptedMessage, EncryptedMessageCtor,
        GroupCallMessage, GroupCallMessageCtor, InputGroupCall, InputGroupCallCtor, MessageCtor,
        Peer, PeerUserCtor, TextWithEntities, TextWithEntitiesCtor, UkMessage, UkUpdate, UkUpdates,
        UpdateBotCallbackQueryCtor, UpdateBotDeleteBusinessMessageCtor,
        UpdateBotEditBusinessMessageCtor, UpdateBotNewBusinessMessageCtor,
        UpdateBusinessBotCallbackQueryCtor, UpdateChannelAvailableMessagesCtor,
        UpdateChannelReadMessagesContentsCtor, UpdateDeleteChannelMessagesCtor,
        UpdateDeleteGroupCallMessagesCtor, UpdateDeleteMessagesCtor,
        UpdateDeleteQuickReplyMessagesCtor, UpdateDeleteScheduledMessagesCtor,
        UpdateEncryptedMessagesReadCtor, UpdateGroupCallEncryptedMessageCtor,
        UpdateGroupCallMessageCtor, UpdateMessageIdCtor, UpdateNewEncryptedMessageCtor,
        UpdateNewMessageCtor, UpdateNewScheduledMessageCtor, UpdateQuickReplyMessageCtor,
        UpdateReadChannelDiscussionInboxCtor, UpdateReadChannelDiscussionOutboxCtor,
        UpdateReadChannelInboxCtor, UpdateReadChannelOutboxCtor, UpdateReadHistoryInboxCtor,
        UpdateReadMessagesContentsCtor, UpdateReadMonoForumInboxCtor,
        UpdateReadMonoForumOutboxCtor, UpdateShortChatMessageCtor, UpdateShortMessageCtor,
        UpdatesCtor,
    };

    #[test]
    fn test_platform_config_default() {
        let config = PlatformConfig::default();

        assert_eq!(config.server_url, "ws://localhost:8081");
        assert_eq!(config.connection_timeout_ms, 30000);
        assert_eq!(config.max_retry_attempts, 3);
        assert_eq!(config.retry_delay_ms, 5000);
        assert!(config.storage_path.is_none());
        assert_eq!(config.database_name, Some("mp_messaging".to_string()));
        assert!(!config.debug_logging);
    }

    #[test]
    fn test_get_current_platform() {
        let platform = get_current_platform();

        #[cfg(target_arch = "wasm32")]
        assert_eq!(platform, PlatformType::Wasm);

        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(platform, PlatformType::Native);
    }

    #[test]
    fn test_transport_support() {
        #[cfg(target_arch = "wasm32")]
        {
            assert!(!is_transport_supported(TransportType::Tcp));
            assert!(is_transport_supported(TransportType::WebSocket));
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(is_transport_supported(TransportType::Tcp));
            assert!(is_transport_supported(TransportType::WebSocket));
        }
    }

    #[test]
    fn test_storage_support() {
        #[cfg(target_arch = "wasm32")]
        {
            assert!(!is_storage_supported(StorageType::Redb));
            assert!(is_storage_supported(StorageType::IndexedDb));
            assert!(is_storage_supported(StorageType::InMemory));
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(is_storage_supported(StorageType::Redb));
            assert!(!is_storage_supported(StorageType::IndexedDb));
            assert!(is_storage_supported(StorageType::InMemory));
        }
    }

    #[tokio::test]
    async fn test_create_platform_adapter() {
        let adapter = create_platform_adapter();
        let capabilities = adapter.get_capabilities();

        #[cfg(target_arch = "wasm32")]
        {
            assert_eq!(capabilities.platform_type, PlatformType::Wasm);
            assert!(!capabilities.supports_tcp);
            assert!(capabilities.supports_websocket);
            assert!(!capabilities.supports_server);
            assert_eq!(capabilities.default_storage, "IndexedDB");
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(capabilities.platform_type, PlatformType::Native);
            assert!(capabilities.supports_tcp);
            assert!(capabilities.supports_websocket);
            assert!(capabilities.supports_server);
            assert_eq!(capabilities.default_storage, "Redb");
        }
    }

    #[tokio::test]
    async fn test_platform_adapter_initialization() {
        let mut adapter = create_platform_adapter();
        let config = PlatformConfig::default();

        let result = adapter.initialize(config).await;
        assert!(result.is_ok());

        let cleanup_result = adapter.cleanup().await;
        assert!(cleanup_result.is_ok());
    }

    #[tokio::test]
    async fn test_recommended_transport_and_storage() {
        let adapter = create_platform_adapter();

        let transport = adapter.get_recommended_transport();
        let storage = adapter.get_recommended_storage();

        #[cfg(target_arch = "wasm32")]
        {
            assert_eq!(transport, TransportType::WebSocket);
            assert_eq!(storage, StorageType::IndexedDb);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(transport, TransportType::Tcp);
            assert_eq!(storage, StorageType::Redb);
        }
    }

    #[tokio::test]
    async fn test_in_memory_storage() {
        let storage = InMemoryStorage::new();

        let message = Message {
            id: 1,
            from_user: 100,
            to_user: 200,
            content: "Test message".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };

        let result = storage.store_message(&message).await;
        assert!(result.is_ok());

        let messages = storage.load_messages(200, 10).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "Test message");

        let device = ClientDeviceInfo {
            device_id: 1,
            user_id: 100,
            device_name: "test-device".to_string(),
            platform: "Native".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        };
        storage.store_device_info(&device).await.unwrap();
        let stored_device = storage.load_device_info().await.unwrap().unwrap();
        assert_eq!(stored_device.device_name, "test-device");

        let session_result = storage.store_session_data("test_key", b"test_data").await;
        assert!(session_result.is_ok());

        let load_result = storage.load_session_data("test_key").await.unwrap();
        assert_eq!(load_result, Some(b"test_data".to_vec()));

        let delete_result = storage.delete_session_data("test_key").await;
        assert!(delete_result.is_ok());
        assert!(storage
            .load_session_data("test_key")
            .await
            .unwrap()
            .is_none());

        let clear_result = storage.clear_all().await;
        assert!(clear_result.is_ok());
        assert!(storage.load_messages(200, 10).await.unwrap().is_empty());
        assert!(storage.load_device_info().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_in_memory_storage_cursor_pagination() {
        let storage = InMemoryStorage::new();
        let base_ts = crate::time::utc_now().timestamp_millis();

        for i in 0..5i64 {
            storage
                .store_message(&Message {
                    id: 100 + i,
                    from_user: 1,
                    to_user: 200,
                    content: format!("message-{i}"),
                    timestamp: base_ts + i,
                    message_type: 1,
                    is_read: false,
                })
                .await
                .unwrap();
        }

        let first = storage
            .load_messages_with_cursor(200, 2, None)
            .await
            .unwrap();
        assert_eq!(first.messages.len(), 2);
        assert!(first.next_cursor.is_some());
        assert_eq!(first.messages[0].id, 104);
        assert_eq!(first.messages[1].id, 103);

        let second = storage
            .load_messages_with_cursor(200, 2, first.next_cursor.as_deref())
            .await
            .unwrap();
        assert_eq!(second.messages.len(), 2);
        assert!(second.next_cursor.is_some());
        assert_eq!(second.messages[0].id, 102);
        assert_eq!(second.messages[1].id, 101);

        let third = storage
            .load_messages_with_cursor(200, 2, second.next_cursor.as_deref())
            .await
            .unwrap();
        assert_eq!(third.messages.len(), 1);
        assert!(third.next_cursor.is_none());
        assert_eq!(third.messages[0].id, 100);
    }

    #[tokio::test]
    async fn test_in_memory_storage_cursor_rejects_invalid_cursor() {
        let storage = InMemoryStorage::new();
        let err = storage
            .load_messages_with_cursor(200, 2, Some("invalid"))
            .await
            .unwrap_err();
        assert!(matches!(err, SdkError::Validation(_)));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_native_redb_storage_persists_to_disk() {
        let temp_dir = tempfile::tempdir().unwrap();
        let db_path = temp_dir.path().join("platform_adapter_storage.db");
        let db_path = db_path.to_str().unwrap();

        let storage = NativeRedbStorage::new(db_path).await.unwrap();
        let message = Message {
            id: 77,
            from_user: 100,
            to_user: 200,
            content: "persisted-message".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };
        storage.store_message(&message).await.unwrap();
        storage
            .store_session_data("persist-key", b"persist-value")
            .await
            .unwrap();
        let device = ClientDeviceInfo {
            device_id: 55,
            user_id: 100,
            device_name: "persist-device".to_string(),
            platform: "Native".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        };
        storage.store_device_info(&device).await.unwrap();

        // Reopen from the same path and verify data can be loaded.
        let reopened = NativeRedbStorage::new(db_path).await.unwrap();
        let loaded_messages = reopened.load_messages(200, 10).await.unwrap();
        assert_eq!(loaded_messages.len(), 1);
        assert_eq!(loaded_messages[0].content, "persisted-message");

        let session = reopened.load_session_data("persist-key").await.unwrap();
        assert_eq!(session, Some(b"persist-value".to_vec()));

        let loaded_device = reopened.load_device_info().await.unwrap().unwrap();
        assert_eq!(loaded_device.device_name, "persist-device");
        assert_eq!(loaded_device.user_id, 100);
    }

    #[test]
    fn test_validate_server_url() {
        assert!(validate_server_url("ws://localhost:8081", true).is_ok());
        assert!(validate_server_url("wss://example.com/ws", false).is_ok());
        assert!(validate_server_url("tcp://127.0.0.1:9000", true).is_ok());
        assert!(validate_server_url("tcp://127.0.0.1:9000", false).is_err());
        assert!(validate_server_url("http://localhost:8080", true).is_err());
        assert!(validate_server_url("   ", true).is_err());
    }

    #[test]
    fn test_transport_type_from_dc_transport_mapping() {
        assert_eq!(
            transport_type_from_dc_transport(Some(DcTransportTypeValue::DcTransportTypeTcp as i32)),
            Some(TransportType::Tcp)
        );
        assert_eq!(
            transport_type_from_dc_transport(Some(
                DcTransportTypeValue::DcTransportTypeWebsocket as i32
            )),
            Some(TransportType::WebSocket)
        );
        assert_eq!(transport_type_from_dc_transport(Some(-1)), None);
        assert_eq!(transport_type_from_dc_transport(None), None);
    }

    #[test]
    fn test_build_server_url_from_dc_option_prefers_host_and_path() {
        let option = im_protocol::protocol::DcOptionCtor {
            id: 1,
            ip_address: "10.0.0.5".to_string(),
            port: 8080,
            host: Some("im.example.com".to_string()),
            transport_type: Some(DcTransportTypeValue::DcTransportTypeWebsocket as i32),
            use_tls: Some(true),
            path: Some("/ws".to_string()),
            ..Default::default()
        };

        let url = build_server_url_from_dc_option(&option).expect("url should exist");
        assert_eq!(url, "wss://im.example.com:8080/ws");
    }

    #[test]
    fn test_build_server_url_from_dc_option_tcp_without_path() {
        let option = im_protocol::protocol::DcOptionCtor {
            id: 1,
            ip_address: "127.0.0.1".to_string(),
            port: 9000,
            transport_type: Some(DcTransportTypeValue::DcTransportTypeTcp as i32),
            ..Default::default()
        };

        let url = build_server_url_from_dc_option(&option).expect("url should exist");
        assert_eq!(url, "tcp://127.0.0.1:9000");
    }

    #[test]
    fn test_pick_im_dc_option_ignores_disabled_and_non_im_and_uses_priority() {
        let snapshot = DcOptionsSnapshot {
            this_dc: 1,
            expires_at: 0,
            version: 0,
            options: vec![
                im_protocol::protocol::DcOption {
                    kind: Some(dc_option::Kind::DcOption(
                        im_protocol::protocol::DcOptionCtor {
                            id: 10,
                            ip_address: "127.0.0.10".to_string(),
                            port: 8010,
                            endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleIm as i32),
                            priority: Some(10),
                            enabled: Some(false),
                            ..Default::default()
                        },
                    )),
                },
                im_protocol::protocol::DcOption {
                    kind: Some(dc_option::Kind::DcOption(
                        im_protocol::protocol::DcOptionCtor {
                            id: 11,
                            ip_address: "127.0.0.11".to_string(),
                            port: 8011,
                            endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleFileApi as i32),
                            priority: Some(1),
                            enabled: Some(true),
                            ..Default::default()
                        },
                    )),
                },
                im_protocol::protocol::DcOption {
                    kind: Some(dc_option::Kind::DcOption(
                        im_protocol::protocol::DcOptionCtor {
                            id: 12,
                            ip_address: "127.0.0.12".to_string(),
                            port: 8012,
                            endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleIm as i32),
                            priority: Some(2),
                            enabled: Some(true),
                            ..Default::default()
                        },
                    )),
                },
                im_protocol::protocol::DcOption {
                    kind: Some(dc_option::Kind::DcOption(
                        im_protocol::protocol::DcOptionCtor {
                            id: 13,
                            ip_address: "127.0.0.13".to_string(),
                            port: 8013,
                            endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleIm as i32),
                            priority: Some(1),
                            enabled: Some(true),
                            ..Default::default()
                        },
                    )),
                },
            ],
            file_fs_capability: None,
        };

        let picked = pick_im_dc_option(&snapshot).expect("should pick one IM option");
        assert_eq!(picked.id, 13);
        assert_eq!(picked.priority, Some(1));
    }

    #[test]
    fn test_apply_dc_discovery_filters_tcp_on_wasm_capability() {
        let snapshot = DcOptionsSnapshot {
            this_dc: 1,
            expires_at: 0,
            version: 0,
            options: vec![im_protocol::protocol::DcOption {
                kind: Some(dc_option::Kind::DcOption(
                    im_protocol::protocol::DcOptionCtor {
                        id: 1,
                        ip_address: "127.0.0.1".to_string(),
                        port: 9001,
                        transport_type: Some(DcTransportTypeValue::DcTransportTypeTcp as i32),
                        endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleIm as i32),
                        priority: Some(1),
                        enabled: Some(true),
                        ..Default::default()
                    },
                )),
            }],
            file_fs_capability: None,
        };

        let native = apply_dc_discovery("ws://fallback:8081", true, Some(snapshot.clone()));
        assert_eq!(native.preferred_transport, Some(TransportType::Tcp));
        assert_eq!(
            native.discovered_server_url.as_deref(),
            Some("tcp://127.0.0.1:9001")
        );

        let wasm_like = apply_dc_discovery("ws://fallback:8081", false, Some(snapshot));
        assert_eq!(wasm_like.preferred_transport, None);
        assert_eq!(wasm_like.discovered_server_url, None);
    }

    #[test]
    fn test_dc_options_cache_key_differs_by_platform_and_server() {
        let native_key_a = dc_options_cache_key("ws://127.0.0.1:8080/ws", true);
        let native_key_b = dc_options_cache_key("ws://127.0.0.1:8080/ws", false);
        let native_key_c = dc_options_cache_key("ws://127.0.0.1:8081/ws", true);

        assert_ne!(native_key_a, native_key_b);
        assert_ne!(native_key_a, native_key_c);
        assert!(native_key_a.starts_with(DC_OPTIONS_CACHE_KEY_PREFIX));
    }

    #[test]
    fn test_persisted_dc_options_snapshot_roundtrip() {
        let snapshot = DcOptionsSnapshot {
            this_dc: 1,
            expires_at: 1_900_000_000,
            version: 1234,
            options: vec![im_protocol::protocol::DcOption {
                kind: Some(dc_option::Kind::DcOption(
                    im_protocol::protocol::DcOptionCtor {
                        id: 1,
                        ip_address: "127.0.0.1".to_string(),
                        port: 8080,
                        transport_type: Some(DcTransportTypeValue::DcTransportTypeWebsocket as i32),
                        endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleIm as i32),
                        enabled: Some(true),
                        ..Default::default()
                    },
                )),
            }],
            file_fs_capability: None,
        };
        let persisted = PersistedDcOptionsSnapshot {
            snapshot: snapshot.clone(),
            updated_at_ms: 1_700_000_000_000,
        };

        let encoded = encode_persisted_dc_options_snapshot(&persisted);
        let decoded = decode_persisted_dc_options_snapshot(&encoded).expect("decode persisted dc");
        assert_eq!(decoded, persisted);
    }

    #[test]
    fn test_persisted_dc_options_snapshot_expiration_by_updated_at() {
        let record = PersistedDcOptionsSnapshot {
            snapshot: DcOptionsSnapshot {
                this_dc: 1,
                expires_at: 0,
                version: 1,
                options: Vec::new(),
                file_fs_capability: None,
            },
            updated_at_ms: 1_000,
        };

        assert!(persisted_dc_options_snapshot_is_expired(
            &record,
            1_000 + DC_OPTIONS_CACHE_MAX_AGE_MS + 1
        ));
        assert!(!persisted_dc_options_snapshot_is_expired(
            &record,
            1_000 + DC_OPTIONS_CACHE_MAX_AGE_MS
        ));
    }

    #[test]
    fn test_persisted_dc_options_snapshot_expiration_by_snapshot_expires_at() {
        let record = PersistedDcOptionsSnapshot {
            snapshot: DcOptionsSnapshot {
                this_dc: 1,
                expires_at: 1_700_000_001,
                version: 1,
                options: Vec::new(),
                file_fs_capability: None,
            },
            updated_at_ms: 1_700_000_000_000,
        };

        assert!(!persisted_dc_options_snapshot_is_expired(
            &record,
            1_700_000_000_999
        ));
        assert!(persisted_dc_options_snapshot_is_expired(
            &record,
            1_700_000_001_000
        ));
    }

    #[test]
    fn test_apply_discovery_to_transport_config_uses_cached_result() {
        let snapshot = DcOptionsSnapshot {
            this_dc: 1,
            expires_at: 1_900_000_000,
            version: 2,
            options: vec![im_protocol::protocol::DcOption {
                kind: Some(dc_option::Kind::DcOption(
                    im_protocol::protocol::DcOptionCtor {
                        id: 1,
                        ip_address: "127.0.0.1".to_string(),
                        port: 8089,
                        host: Some("im.cache.example".to_string()),
                        path: Some("/ws".to_string()),
                        transport_type: Some(DcTransportTypeValue::DcTransportTypeWebsocket as i32),
                        endpoint_role: Some(DcEndpointRoleValue::DcEndpointRoleIm as i32),
                        enabled: Some(true),
                        priority: Some(1),
                        ..Default::default()
                    },
                )),
            }],
            file_fs_capability: None,
        };
        let discovery = apply_dc_discovery("ws://fallback:8081", true, Some(snapshot));
        let mut transport_config = TransportConfig {
            server_url: "ws://fallback:8081".to_string(),
            connection_timeout_ms: 30000,
            max_retry_attempts: 3,
            initial_retry_delay_ms: 1000,
            max_retry_delay_ms: 10000,
            heartbeat_interval_ms: 30000,
            enable_fallback: true,
            preferred_transport: None,
            debug_logging: false,
        };

        apply_discovery_to_transport_config(&mut transport_config, &discovery);
        assert_eq!(
            transport_config.server_url,
            "ws://im.cache.example:8089/ws".to_string()
        );
        assert_eq!(
            transport_config.preferred_transport,
            Some(TransportType::WebSocket)
        );
    }

    #[test]
    fn test_next_cursor_after_index_scan_uses_scan_offset() {
        let next = next_cursor_after_index_scan(3, 4).expect("cursor should exist");
        let decoded = decode_platform_storage_cursor(Some(next.as_str())).expect("decode cursor");
        assert_eq!(decoded, 3);

        assert!(next_cursor_after_index_scan(4, 4).is_none());
    }

    #[test]
    fn test_platform_storage_cursor_v2_roundtrip_with_segment_hint() {
        let encoded = encode_platform_storage_segment_cursor(
            517,
            PlatformStorageSegmentCursorHint {
                segment_index: 2,
                entry_offset: 5,
                total_entries: 1024,
            },
        );

        let decoded =
            decode_platform_storage_cursor_state(Some(encoded.as_str())).expect("decode v2 cursor");
        assert_eq!(decoded.offset, 517);
        assert_eq!(
            decoded.segment_hint,
            Some(PlatformStorageSegmentCursorHint {
                segment_index: 2,
                entry_offset: 5,
                total_entries: 1024,
            })
        );
        assert_eq!(
            decode_platform_storage_cursor(Some(encoded.as_str())).expect("decode offset"),
            517
        );
    }

    #[test]
    fn test_next_cursor_after_segment_scan_emits_v2_cursor() {
        let next = next_cursor_after_segment_scan(
            400,
            PlatformStorageSegmentCursorHint {
                segment_index: 1,
                entry_offset: 144,
                total_entries: 1000,
            },
        )
        .expect("cursor should exist");
        let decoded =
            decode_platform_storage_cursor_state(Some(next.as_str())).expect("decode v2 cursor");
        assert_eq!(decoded.offset, 400);
        assert_eq!(
            decoded.segment_hint,
            Some(PlatformStorageSegmentCursorHint {
                segment_index: 1,
                entry_offset: 144,
                total_entries: 1000,
            })
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_native_transport_requires_connection_before_send_receive() {
        let mut transport = NativeTcpTransport::new();
        assert!(transport.send(b"ping").await.is_err());
        assert!(transport.receive().await.is_err());

        transport.connect("tcp://localhost:9000").await.unwrap();
        assert!(transport.send(b"ping").await.is_ok());
        assert!(transport.receive().await.is_ok());
        transport.close().await.unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_native_messaging_client_tracks_state_and_history() {
        let config = MessagingClientConfig::default();
        let mut client = NativeMessagingClient::new(config).await.unwrap();

        assert!(client.send_message(10, "hello").await.is_err());

        client.connection_state = ConnectionState::Connected;
        client.stats.connection_state = ConnectionState::Connected;
        client.authenticate(123, "token").await.unwrap();
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );

        let message_id = client.send_message(10, "hello").await.unwrap();
        assert!(message_id > 0);
        assert!(client.send_message(10, "   ").await.is_err());

        let history = client.get_message_history(10, 10).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].from_user, 123);
        assert_eq!(history[0].content, "hello");

        let stats = client.get_stats().await;
        assert_eq!(stats.messages_sent, 1);
        assert_eq!(stats.connection_state, ConnectionState::Authenticated);

        client.disconnect().await.unwrap();
        assert_eq!(client.get_connection_state(), ConnectionState::Disconnected);
    }

    #[test]
    fn test_messages_from_update_short_message_conversion() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortMessage(
                UpdateShortMessageCtor {
                    out: None,
                    mentioned: None,
                    media_unread: None,
                    silent: None,
                    id: 301,
                    user_id: 9001,
                    message: "hello from short update".to_string(),
                    pts: 11,
                    pts_count: 1,
                    date: 1_700_000_000,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: Vec::new(),
                    ttl_period: None,
                },
            )),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 301);
        assert_eq!(messages[0].from_user, 9001);
        assert_eq!(messages[0].to_user, 7001);
        assert_eq!(messages[0].content, "hello from short update");
        assert_eq!(messages[0].timestamp, 1_700_000_000_000);
    }

    #[test]
    fn test_messages_from_update_short_message_outgoing_conversion() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortMessage(
                UpdateShortMessageCtor {
                    out: Some(true),
                    mentioned: None,
                    media_unread: None,
                    silent: None,
                    id: 302,
                    user_id: 9002,
                    message: "hello outgoing".to_string(),
                    pts: 12,
                    pts_count: 1,
                    date: 1_700_000_001,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: Vec::new(),
                    ttl_period: None,
                },
            )),
        };

        let messages = messages_from_uk_updates(&updates, 7002);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 302);
        assert_eq!(messages[0].from_user, 7002);
        assert_eq!(messages[0].to_user, 9002);
        assert_eq!(messages[0].content, "hello outgoing");
    }

    #[test]
    fn test_messages_from_update_short_chat_message_outgoing_conversion() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortChatMessage(
                UpdateShortChatMessageCtor {
                    out: Some(true),
                    mentioned: None,
                    media_unread: None,
                    silent: None,
                    id: 401,
                    from_id: 8001,
                    chat_id: 6001,
                    message: "chat outgoing".to_string(),
                    pts: 22,
                    pts_count: 1,
                    date: 1_700_000_002,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: Vec::new(),
                    ttl_period: None,
                },
            )),
        };

        let messages = messages_from_uk_updates(&updates, 7003);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 401);
        assert_eq!(messages[0].from_user, 7003);
        assert_eq!(messages[0].to_user, 6001);
        assert_eq!(messages[0].content, "chat outgoing");
    }

    #[test]
    fn test_messages_from_updates_container_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(UkMessage {
                    kind: Some(uk_message::Kind::Message(MessageCtor {
                        id: 502,
                        peer_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 8201,
                                app_id: None,
                            })),
                        }),
                        from_id: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 9101,
                                app_id: None,
                            })),
                        }),
                        date: 1_700_000_123,
                        message: "from updates container".to_string(),
                        ..Default::default()
                    })),
                }),
                pts: 21,
                pts_count: 1,
            })),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_123,
                seq: 1,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 502);
        assert_eq!(messages[0].from_user, 9101);
        assert_eq!(messages[0].to_user, 7001);
        assert_eq!(messages[0].content, "from updates container");
    }

    #[test]
    fn test_messages_from_update_new_scheduled_message_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewScheduledMessage(
                UpdateNewScheduledMessageCtor {
                    message: Some(UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 601,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9301,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9302,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_321,
                            message: "scheduled hello".to_string(),
                            ..Default::default()
                        })),
                    }),
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_321,
                seq: 2,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 601);
        assert_eq!(messages[0].from_user, 9302);
        assert_eq!(messages[0].to_user, 7001);
        assert_eq!(messages[0].content, "scheduled hello");
    }

    #[test]
    fn test_messages_from_update_quick_reply_message_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateQuickReplyMessage(
                UpdateQuickReplyMessageCtor {
                    message: Some(UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 602,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9401,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9402,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_322,
                            message: "quick reply hello".to_string(),
                            ..Default::default()
                        })),
                    }),
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_322,
                seq: 3,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 602);
        assert_eq!(messages[0].from_user, 9402);
        assert_eq!(messages[0].to_user, 7001);
        assert_eq!(messages[0].content, "quick reply hello");
    }

    #[test]
    fn test_messages_from_update_new_encrypted_message_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: Some(EncryptedMessage {
                        kind: Some(encrypted_message::Kind::EncryptedMessage(
                            EncryptedMessageCtor {
                                random_id: 910_001,
                                chat_id: 4601,
                                date: 1_700_000_333,
                                bytes: vec![1, 2, 3, 4],
                                file: None,
                            },
                        )),
                    }),
                    qts: 7,
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_333,
                seq: 4,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 910_001);
        assert_eq!(messages[0].to_user, 4601);
        assert_eq!(messages[0].content, "[encrypted:legacy:4 bytes]");
        assert_eq!(messages[0].timestamp, 1_700_000_333_000);
    }

    #[test]
    fn test_messages_from_update_group_call_message_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateGroupCallMessage(
                UpdateGroupCallMessageCtor {
                    call: Some(InputGroupCall {
                        kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                            id: 8801,
                            access_hash: 1,
                        })),
                    }),
                    message: Some(GroupCallMessage {
                        kind: Some(group_call_message::Kind::GroupCallMessage(
                            GroupCallMessageCtor {
                                from_admin: None,
                                id: 331,
                                from_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9801,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_000_444,
                                message: Some(TextWithEntities {
                                    kind: Some(text_with_entities::Kind::TextWithEntities(
                                        TextWithEntitiesCtor {
                                            text: "group call hello".to_string(),
                                            entities: Vec::new(),
                                        },
                                    )),
                                }),
                                paid_message_stars: None,
                            },
                        )),
                    }),
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_444,
                seq: 5,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 331);
        assert_eq!(messages[0].from_user, 9801);
        assert_eq!(messages[0].to_user, 8801);
        assert_eq!(messages[0].content, "group call hello");
        assert_eq!(messages[0].timestamp, 1_700_000_444_000);
    }

    #[test]
    fn test_messages_from_update_group_call_encrypted_message_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateGroupCallEncryptedMessage(
                UpdateGroupCallEncryptedMessageCtor {
                    call: Some(InputGroupCall {
                        kind: Some(input_group_call::Kind::InputGroupCall(InputGroupCallCtor {
                            id: 8802,
                            access_hash: 2,
                        })),
                    }),
                    from_id: Some(Peer {
                        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                            user_id: 9802,
                            app_id: None,
                        })),
                    }),
                    encrypted_message: vec![9, 8, 7, 6],
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_445,
                seq: 6,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].from_user, 9802);
        assert_eq!(messages[0].to_user, 8802);
        assert_eq!(messages[0].content, "[group_call_encrypted:4 bytes]");
        assert_eq!(messages[0].timestamp, 0);
        assert!(messages[0].id > 0);
    }

    #[test]
    fn test_messages_from_business_message_updates_conversion() {
        let new_business_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateBotNewBusinessMessage(
                UpdateBotNewBusinessMessageCtor {
                    connection_id: "conn-1".to_string(),
                    message: Some(UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 701,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9501,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9502,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_400,
                            message: "new business message".to_string(),
                            ..Default::default()
                        })),
                    }),
                    reply_to_message: None,
                    qts: 1,
                },
            )),
        };
        let edit_business_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateBotEditBusinessMessage(
                UpdateBotEditBusinessMessageCtor {
                    connection_id: "conn-1".to_string(),
                    message: Some(UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 701,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9501,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9502,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_401,
                            message: "edited business message".to_string(),
                            ..Default::default()
                        })),
                    }),
                    reply_to_message: None,
                    qts: 2,
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![new_business_update, edit_business_update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_401,
                seq: 4,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].id, 701);
        assert_eq!(messages[0].content, "new business message");
        assert_eq!(messages[1].id, 701);
        assert_eq!(messages[1].content, "edited business message");
    }

    #[test]
    fn test_message_dedup_key_changes_for_edited_content() {
        let original = Message {
            id: 801,
            from_user: 1,
            to_user: 2,
            content: "before".to_string(),
            timestamp: 1_700_000_500_000,
            message_type: 1,
            is_read: false,
        };
        let edited = Message {
            content: "after".to_string(),
            ..original.clone()
        };

        assert_ne!(message_dedup_key(&original), message_dedup_key(&edited));
    }

    #[test]
    fn test_message_delete_rules_from_updates_extracts_supported_variants() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteMessages(
                            UpdateDeleteMessagesCtor {
                                messages: vec![10, 11],
                                pts: 1,
                                pts_count: 1,
                                app_id: None,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                            UpdateDeleteChannelMessagesCtor {
                                channel_id: 200,
                                messages: vec![33],
                                pts: 2,
                                pts_count: 1,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteScheduledMessages(
                            UpdateDeleteScheduledMessagesCtor {
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 5001,
                                        app_id: None,
                                    })),
                                }),
                                messages: vec![44],
                                sent_messages: vec![45],
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteQuickReplyMessages(
                            UpdateDeleteQuickReplyMessagesCtor {
                                shortcut_id: 7,
                                messages: vec![77],
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateBotDeleteBusinessMessage(
                            UpdateBotDeleteBusinessMessageCtor {
                                connection_id: "biz-conn-1".to_string(),
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 6001,
                                        app_id: None,
                                    })),
                                }),
                                messages: vec![55],
                                qts: 3,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteGroupCallMessages(
                            UpdateDeleteGroupCallMessagesCtor {
                                call: Some(InputGroupCall {
                                    kind: Some(input_group_call::Kind::InputGroupCall(
                                        InputGroupCallCtor {
                                            id: 7777,
                                            access_hash: 9,
                                        },
                                    )),
                                }),
                                messages: vec![88],
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateChannelAvailableMessages(
                            UpdateChannelAvailableMessagesCtor {
                                channel_id: 8800,
                                available_min_id: 120,
                            },
                        )),
                    },
                ],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_001_200,
                seq: 6,
            })),
        };

        let rules = message_delete_rules_from_uk_updates(&updates);
        assert_eq!(rules.len(), 7);
        assert!(rules
            .iter()
            .any(|rule| rule.peer_hint.is_none() && rule.message_ids == HashSet::from([10, 11])));
        assert!(rules
            .iter()
            .any(|rule| rule.peer_hint == Some(200) && rule.message_ids == HashSet::from([33])));
        assert!(rules.iter().any(
            |rule| rule.peer_hint == Some(5001) && rule.message_ids == HashSet::from([44, 45])
        ));
        assert!(rules
            .iter()
            .any(|rule| rule.peer_hint.is_none() && rule.message_ids == HashSet::from([77])));
        assert!(rules
            .iter()
            .any(|rule| rule.peer_hint == Some(6001) && rule.message_ids == HashSet::from([55])));
        assert!(rules
            .iter()
            .any(|rule| rule.peer_hint == Some(7777) && rule.message_ids == HashSet::from([88])));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(8800)
                && rule.message_ids.is_empty()
                && rule.delete_before_id == Some(120)
        }));
    }

    #[test]
    fn test_message_id_remap_rules_from_updates_extracts_supported_variants() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
                            id: 7001,
                            random_id: 9_223_372_036,
                        })),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
                            id: 0,
                            random_id: 123,
                        })),
                    },
                ],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_002_100,
                seq: 8,
            })),
        };

        let rules = message_id_remap_rules_from_uk_updates(&updates);
        assert_eq!(rules.len(), 1);
        assert_eq!(
            rules[0],
            MessageIdRemapRule {
                from_message_id: 9_223_372_036,
                to_message_id: 7001,
            }
        );
    }

    #[test]
    fn test_apply_message_id_remap_rules_updates_matching_messages() {
        let mut messages = vec![
            Message {
                id: 9_223_372_036,
                from_user: 42,
                to_user: 1001,
                content: "pending outbound".to_string(),
                timestamp: 1_700_003_000_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 2002,
                from_user: 11,
                to_user: 42,
                content: "already-confirmed".to_string(),
                timestamp: 1_700_003_000_100,
                message_type: 1,
                is_read: false,
            },
        ];
        let rules = vec![MessageIdRemapRule {
            from_message_id: 9_223_372_036,
            to_message_id: 7001,
        }];

        apply_message_id_remap_rules(&mut messages, &rules);
        assert_eq!(messages[0].id, 7001);
        assert_eq!(messages[1].id, 2002);
    }

    #[test]
    fn test_apply_message_delete_rules_removes_only_matching_messages() {
        let mut messages = vec![
            Message {
                id: 10,
                from_user: 500,
                to_user: 42,
                content: "delete-any-peer-1".to_string(),
                timestamp: 1_700_000_000_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 10,
                from_user: 501,
                to_user: 42,
                content: "delete-any-peer-2".to_string(),
                timestamp: 1_700_000_000_100,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 33,
                from_user: 1,
                to_user: 200,
                content: "delete-channel-scoped".to_string(),
                timestamp: 1_700_000_000_200,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 33,
                from_user: 1,
                to_user: 42,
                content: "keep-non-channel-peer".to_string(),
                timestamp: 1_700_000_000_300,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 99,
                from_user: 9,
                to_user: 42,
                content: "keep-unrelated".to_string(),
                timestamp: 1_700_000_000_400,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 12,
                from_user: 1,
                to_user: 8800,
                content: "delete-by-available-min-id".to_string(),
                timestamp: 1_700_000_000_500,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 130,
                from_user: 1,
                to_user: 8800,
                content: "keep-above-available-min-id".to_string(),
                timestamp: 1_700_000_000_600,
                message_type: 1,
                is_read: false,
            },
        ];

        let rules = vec![
            MessageDeleteRule {
                message_ids: HashSet::from([10]),
                peer_hint: None,
                delete_before_id: None,
            },
            MessageDeleteRule {
                message_ids: HashSet::from([33]),
                peer_hint: Some(200),
                delete_before_id: None,
            },
            MessageDeleteRule {
                message_ids: HashSet::new(),
                peer_hint: Some(8800),
                delete_before_id: Some(120),
            },
        ];

        apply_message_delete_rules(&mut messages, &rules);
        assert_eq!(messages.len(), 3);
        assert!(messages
            .iter()
            .any(|message| message.id == 33 && message.to_user == 42));
        assert!(messages.iter().any(|message| message.id == 99));
        assert!(messages
            .iter()
            .any(|message| message.id == 130 && message.to_user == 8800));
    }

    #[test]
    fn test_apply_message_delete_rules_to_known_ids_removes_matching_dedup_keys() {
        let mut known_ids = HashSet::from([
            (10, 500, 42, 1_700_000_000_000, 1, 101),
            (33, 1, 200, 1_700_000_000_100, 1, 102),
            (33, 1, 42, 1_700_000_000_200, 1, 103),
        ]);
        let rules = vec![
            MessageDeleteRule {
                message_ids: HashSet::from([10]),
                peer_hint: None,
                delete_before_id: None,
            },
            MessageDeleteRule {
                message_ids: HashSet::from([33]),
                peer_hint: Some(200),
                delete_before_id: None,
            },
        ];

        apply_message_delete_rules_to_known_ids(&mut known_ids, &rules);
        assert_eq!(known_ids.len(), 1);
        assert!(known_ids.contains(&(33, 1, 42, 1_700_000_000_200, 1, 103)));
    }

    #[test]
    fn test_message_read_rules_from_updates_extracts_supported_variants() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                            UpdateReadHistoryInboxCtor {
                                folder_id: None,
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 5001,
                                        app_id: None,
                                    })),
                                }),
                                top_msg_id: None,
                                max_id: 44,
                                still_unread_count: 0,
                                pts: 1,
                                pts_count: 1,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadMessagesContents(
                            UpdateReadMessagesContentsCtor {
                                messages: vec![8, 9],
                                pts: 2,
                                pts_count: 1,
                                date: None,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateBotCallbackQuery(
                            UpdateBotCallbackQueryCtor {
                                query_id: 901,
                                user_id: 43,
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9202,
                                        app_id: None,
                                    })),
                                }),
                                msg_id: 91,
                                chat_instance: 1,
                                data: None,
                                game_short_name: None,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateBusinessBotCallbackQuery(
                            UpdateBusinessBotCallbackQueryCtor {
                                query_id: 902,
                                user_id: 44,
                                connection_id: "biz-conn-read".to_string(),
                                message: Some(UkMessage {
                                    kind: Some(uk_message::Kind::Message(MessageCtor {
                                        id: 92,
                                        peer_id: Some(Peer {
                                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                                user_id: 9303,
                                                app_id: None,
                                            })),
                                        }),
                                        from_id: Some(Peer {
                                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                                user_id: 9304,
                                                app_id: None,
                                            })),
                                        }),
                                        date: 1_700_002_003,
                                        message: "business callback read".to_string(),
                                        ..Default::default()
                                    })),
                                }),
                                reply_to_message: None,
                                chat_instance: 2,
                                data: None,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadChannelInbox(
                            UpdateReadChannelInboxCtor {
                                folder_id: None,
                                channel_id: 7001,
                                max_id: 77,
                                still_unread_count: 0,
                                pts: 3,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadChannelOutbox(
                            UpdateReadChannelOutboxCtor {
                                channel_id: 7003,
                                max_id: 90,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadChannelDiscussionInbox(
                            UpdateReadChannelDiscussionInboxCtor {
                                channel_id: 7004,
                                top_msg_id: 12,
                                read_max_id: 66,
                                broadcast_id: None,
                                broadcast_post: None,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadChannelDiscussionOutbox(
                            UpdateReadChannelDiscussionOutboxCtor {
                                channel_id: 7005,
                                top_msg_id: 13,
                                read_max_id: 67,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                            UpdateChannelReadMessagesContentsCtor {
                                channel_id: 7002,
                                top_msg_id: Some(88),
                                saved_peer_id: None,
                                messages: vec![88],
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                            UpdateChannelReadMessagesContentsCtor {
                                channel_id: 7006,
                                top_msg_id: None,
                                saved_peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9106,
                                        app_id: None,
                                    })),
                                }),
                                messages: vec![96],
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadMonoForumInbox(
                            UpdateReadMonoForumInboxCtor {
                                channel_id: 8101,
                                saved_peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9101,
                                        app_id: None,
                                    })),
                                }),
                                read_max_id: 33,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadMonoForumOutbox(
                            UpdateReadMonoForumOutboxCtor {
                                channel_id: 8102,
                                saved_peer_id: None,
                                read_max_id: 34,
                            },
                        )),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateEncryptedMessagesRead(
                            UpdateEncryptedMessagesReadCtor {
                                chat_id: 4601,
                                max_date: 1_700_002_001,
                                date: 1_700_002_002,
                            },
                        )),
                    },
                ],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_002_000,
                seq: 7,
            })),
        };

        let rules = message_read_rules_from_uk_updates(&updates);
        assert_eq!(rules.len(), 13);
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(5001) && rule.max_id == Some(44) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint.is_none()
                && rule.max_id.is_none()
                && rule.message_ids == HashSet::from([8, 9])
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(9202)
                && rule.max_id.is_none()
                && rule.message_ids == HashSet::from([91])
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(9303)
                && rule.max_id.is_none()
                && rule.message_ids == HashSet::from([92])
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(7001) && rule.max_id == Some(77) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(7003) && rule.max_id == Some(90) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(7004) && rule.max_id == Some(66) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(7005) && rule.max_id == Some(67) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(7002)
                && rule.max_id == Some(88)
                && rule.message_ids == HashSet::from([88])
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(9106)
                && rule.max_id == Some(96)
                && rule.message_ids == HashSet::from([96])
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(9101) && rule.max_id == Some(33) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(8102) && rule.max_id == Some(34) && rule.message_ids.is_empty()
        }));
        assert!(rules.iter().any(|rule| {
            rule.peer_hint == Some(4601)
                && rule.max_id.is_none()
                && rule.max_timestamp_ms == Some(1_700_002_001_000)
                && rule.message_ids.is_empty()
        }));
    }

    #[test]
    fn test_apply_message_read_rules_marks_only_matching_messages() {
        let mut messages = vec![
            Message {
                id: 10,
                from_user: 500,
                to_user: 42,
                content: "peer 500 <= max".to_string(),
                timestamp: 1_700_000_010_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 45,
                from_user: 500,
                to_user: 42,
                content: "peer 500 > max".to_string(),
                timestamp: 1_700_000_020_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 9,
                from_user: 123,
                to_user: 42,
                content: "explicit read id".to_string(),
                timestamp: 1_700_000_030_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 80,
                from_user: 1,
                to_user: 7001,
                content: "channel > max".to_string(),
                timestamp: 1_700_000_040_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 88,
                from_user: 1,
                to_user: 7002,
                content: "channel explicit read".to_string(),
                timestamp: 1_700_000_050_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 120,
                from_user: 1,
                to_user: 7002,
                content: "channel untouched".to_string(),
                timestamp: 1_700_000_060_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 91,
                from_user: 9202,
                to_user: 42,
                content: "callback target".to_string(),
                timestamp: 1_700_000_070_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 91,
                from_user: 1234,
                to_user: 42,
                content: "same id different peer".to_string(),
                timestamp: 1_700_000_075_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 92,
                from_user: 9303,
                to_user: 42,
                content: "business callback target".to_string(),
                timestamp: 1_700_000_076_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 92,
                from_user: 9305,
                to_user: 42,
                content: "business callback same id diff peer".to_string(),
                timestamp: 1_700_000_077_000,
                message_type: 1,
                is_read: false,
            },
            Message {
                id: 601,
                from_user: 0,
                to_user: 4601,
                content: "encrypted older message".to_string(),
                timestamp: 1_700_000_080_000,
                message_type: 3,
                is_read: false,
            },
            Message {
                id: 602,
                from_user: 0,
                to_user: 4601,
                content: "encrypted newer message".to_string(),
                timestamp: 1_700_000_120_000,
                message_type: 3,
                is_read: false,
            },
        ];

        let rules = vec![
            MessageReadRule {
                message_ids: HashSet::new(),
                max_id: Some(44),
                max_timestamp_ms: None,
                peer_hint: Some(500),
            },
            MessageReadRule {
                message_ids: HashSet::from([9]),
                max_id: Some(9),
                max_timestamp_ms: None,
                peer_hint: None,
            },
            MessageReadRule {
                message_ids: HashSet::new(),
                max_id: Some(80),
                max_timestamp_ms: None,
                peer_hint: Some(7001),
            },
            MessageReadRule {
                message_ids: HashSet::from([88]),
                max_id: Some(88),
                max_timestamp_ms: None,
                peer_hint: Some(7002),
            },
            MessageReadRule {
                message_ids: HashSet::from([91]),
                max_id: None,
                max_timestamp_ms: None,
                peer_hint: Some(9202),
            },
            MessageReadRule {
                message_ids: HashSet::from([92]),
                max_id: None,
                max_timestamp_ms: None,
                peer_hint: Some(9303),
            },
            MessageReadRule {
                message_ids: HashSet::new(),
                max_id: None,
                max_timestamp_ms: Some(1_700_000_100_000),
                peer_hint: Some(4601),
            },
        ];

        apply_message_read_rules(&mut messages, &rules);

        assert!(messages[0].is_read);
        assert!(!messages[1].is_read);
        assert!(messages[2].is_read);
        assert!(messages[3].is_read);
        assert!(messages[4].is_read);
        assert!(!messages[5].is_read);
        assert!(messages[6].is_read);
        assert!(!messages[7].is_read);
        assert!(messages[8].is_read);
        assert!(!messages[9].is_read);
        assert!(messages[10].is_read);
        assert!(!messages[11].is_read);
    }

    #[test]
    fn test_apply_updates_pipeline_remaps_before_delete_rules() {
        let mut message_history = vec![Message {
            id: 9_223_372_036,
            from_user: 42,
            to_user: 1001,
            content: "pending outbound".to_string(),
            timestamp: 1_700_010_000_000,
            message_type: 1,
            is_read: false,
        }];
        let mut pending_inbound = Vec::new();
        let mut known_ids = rebuild_known_ids(&message_history, &pending_inbound);

        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
                            id: 7001,
                            random_id: 9_223_372_036,
                        })),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteMessages(
                            UpdateDeleteMessagesCtor {
                                messages: vec![7001],
                                pts: 10,
                                pts_count: 1,
                                app_id: None,
                            },
                        )),
                    },
                ],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_010_001,
                seq: 10,
            })),
        };

        apply_uk_updates_to_message_buffers(
            &mut message_history,
            &mut pending_inbound,
            &mut known_ids,
            &updates,
            42,
        );

        assert!(message_history.is_empty());
        assert!(pending_inbound.is_empty());
        assert!(known_ids.is_empty());
    }

    #[test]
    fn test_apply_updates_pipeline_remaps_before_read_rules() {
        let mut message_history = vec![Message {
            id: 9_223_372_037,
            from_user: 7001,
            to_user: 42,
            content: "pending inbound remap".to_string(),
            timestamp: 1_700_011_000_000,
            message_type: 1,
            is_read: false,
        }];
        let mut pending_inbound = Vec::new();
        let mut known_ids = rebuild_known_ids(&message_history, &pending_inbound);

        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
                            id: 8002,
                            random_id: 9_223_372_037,
                        })),
                    },
                    UkUpdate {
                        kind: Some(uk_update::Kind::UpdateReadMessagesContents(
                            UpdateReadMessagesContentsCtor {
                                messages: vec![8002],
                                pts: 20,
                                pts_count: 1,
                                date: None,
                            },
                        )),
                    },
                ],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_011_001,
                seq: 11,
            })),
        };

        apply_uk_updates_to_message_buffers(
            &mut message_history,
            &mut pending_inbound,
            &mut known_ids,
            &updates,
            42,
        );

        assert_eq!(message_history.len(), 1);
        assert_eq!(message_history[0].id, 8002);
        assert!(message_history[0].is_read);
        assert!(known_ids
            .iter()
            .any(|(message_id, _, _, _, _, _)| *message_id == 8002));
        assert!(!known_ids
            .iter()
            .any(|(message_id, _, _, _, _, _)| *message_id == 9_223_372_037));
    }

    #[test]
    fn test_upsert_message_by_identity_replaces_existing_message() {
        let mut history = vec![Message {
            id: 901,
            from_user: 11,
            to_user: 22,
            content: "before edit".to_string(),
            timestamp: 1_700_000_000_000,
            message_type: 1,
            is_read: false,
        }];

        upsert_message_by_identity(
            &mut history,
            Message {
                id: 901,
                from_user: 11,
                to_user: 22,
                content: "after edit".to_string(),
                timestamp: 1_700_000_100_000,
                message_type: 1,
                is_read: true,
            },
        );

        assert_eq!(history.len(), 1);
        assert_eq!(history[0].content, "after edit");
        assert_eq!(history[0].timestamp, 1_700_000_100_000);
        assert!(history[0].is_read);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_native_receive_messages_keeps_single_history_entry_for_edits() {
        let config = MessagingClientConfig::default();
        let mut client = NativeMessagingClient::new(config).await.unwrap();

        client.connection_state = ConnectionState::Authenticated;
        client.authenticated_user_id = 42;

        let original = Message {
            id: 1001,
            from_user: 201,
            to_user: 42,
            content: "original content".to_string(),
            timestamp: 1_700_001_000_000,
            message_type: 1,
            is_read: false,
        };
        let edited = Message {
            content: "edited content".to_string(),
            timestamp: 1_700_001_100_000,
            ..original.clone()
        };

        client.pending_inbound.push(original);
        client.pending_inbound.push(edited.clone());

        let received = client.receive_messages().await.unwrap();
        assert_eq!(received.len(), 2);
        assert_eq!(client.message_history.len(), 1);
        assert_eq!(client.message_history[0].id, 1001);
        assert_eq!(client.message_history[0].content, "edited content");
        assert_eq!(client.message_history[0].timestamp, 1_700_001_100_000);

        let history = client.get_message_history(42, 10).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].content, "edited content");
    }

    #[test]
    fn test_messages_from_business_callback_query_conversion() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateBusinessBotCallbackQuery(
                UpdateBusinessBotCallbackQueryCtor {
                    query_id: 1,
                    user_id: 9602,
                    connection_id: "biz-conn-1".to_string(),
                    message: Some(UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 901,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9601,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9602,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_900,
                            message: "business callback message".to_string(),
                            ..Default::default()
                        })),
                    }),
                    reply_to_message: None,
                    chat_instance: 9,
                    data: None,
                },
            )),
        };
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1_700_000_900,
                seq: 5,
            })),
        };

        let messages = messages_from_uk_updates(&updates, 7001);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, 901);
        assert_eq!(messages[0].from_user, 9602);
        assert_eq!(messages[0].to_user, 7001);
        assert_eq!(messages[0].content, "business callback message");
    }
}
