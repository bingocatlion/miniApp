/// Messaging WASM bindings
use async_trait::async_trait;
use futures::FutureExt;
use im_protocol::protocol::{
    contact, contact_status, contacts_blocked, contacts_contacts, contacts_found,
    contacts_imported_contacts, imported_contact, input_contact, input_dialog_peer, input_peer,
    input_user, peer, peer_blocked, user, user_full, user_status, users_user_full, ApiMethodId,
    AuthImportWebTokenAuthorizationRequest, ContactsBlockRequest, ContactsDeleteContactsRequest,
    ContactsGetBlockedRequest, ContactsGetContactsRequest, ContactsImportContactsRequest,
    ContactsSearchRequest, ContactsUnblockRequest, InputContact, InputDialogPeer,
    InputDialogPeerCtor, InputPeer, InputPeerChannelCtor, InputPeerChatCtor, InputPeerUserCtor,
    InputPhoneContactCtor, InputUser, InputUserCtor, UpdatesGetDifferenceRequest, User,
    UsersGetFullUserRequest,
};
use js_sys::{Promise, Reflect, Uint8Array};
use mp_sdk_core::group_channel_session::ProtocolClientRpcTransport;
use mp_sdk_core::group_channel_session::SessionRpcTransport;
use mp_sdk_core::im_protocol_adapter::{AccountWakeupHandler, ProtocolClientRuntime};
use mp_sdk_core::sdk_api::SdkApi;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::{
    LocalMessage, SdkUpdate, UpdateListener, UpdatesConfig, UpdatesStorageBackend,
    UpdatesStorageFactory,
};
use mp_sdk_core::wire2_config::EnvelopeSyncScope;
use mp_sdk_core::{
    AccountSession, ChannelForwardMessagesOptions, ChannelSession, ChatAdminRights,
    DialogId as CoreDialogId, DialogPeerType as CoreDialogPeerType, FeedContentKindValue,
    FeedMediaPublishOptions, GroupSession, PeerId as CorePeerId, PeerType as CorePeerType,
    SlowMode, UpdateApplyOutcome, UpdatesStateSnapshot,
};
use once_cell::sync::OnceCell;
use prost::Message as ProstMessage;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use tokio::sync::{Mutex, Notify};
// uk-sdk-crypto is denied (UX-60); an API-compatible placeholder keeps the private E2EE runtime disabled.
use self::crypto_unavailable::WasmCryptoMachine;
use uuid::Uuid;
use wasm_bindgen::prelude::*;

#[cfg(feature = "legacy-client")]
use crate::auth::AuthManager;
use crate::error::SdkError;
use crate::utils::init_panic_hook;

const E2EE_INDEXEDDB_BACKEND_UNAVAILABLE_REASON: &str =
    "indexeddb backend is unavailable on this build target";
const PERSISTENT_TIMESTAMP_INVALID_MARKER: &str = "PERSISTENT_TIMESTAMP_INVALID";
const CORE_PEER_TYPE_USER: i32 = 1;
const CORE_PEER_TYPE_CHAT: i32 = 2;
const CORE_PEER_TYPE_CHANNEL: i32 = 3;
static RAW_HISTORY_DIAGNOSTIC_ENABLED: AtomicBool = AtomicBool::new(false);
static WASM_E2EE_SYNC_ROLLBACK_TOTAL: AtomicU64 = AtomicU64::new(0);
static WASM_E2EE_DECRYPT_FAILURE_TOTAL: AtomicU64 = AtomicU64::new(0);

fn raw_history_diagnostic_enabled() -> bool {
    RAW_HISTORY_DIAGNOSTIC_ENABLED.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Serialize)]
struct HoleMetricsSnapshot {
    hole_open_total: f64,
    hole_hit_total: f64,
    hole_close_total: f64,
    history_fetch_total: f64,
}

impl HoleMetricsSnapshot {
    fn zero() -> Self {
        Self {
            hole_open_total: 0.0,
            hole_hit_total: 0.0,
            hole_close_total: 0.0,
            history_fetch_total: 0.0,
        }
    }
}

impl From<mp_sdk_core::sdk_api::SdkHoleMetricsSnapshot> for HoleMetricsSnapshot {
    fn from(value: mp_sdk_core::sdk_api::SdkHoleMetricsSnapshot) -> Self {
        Self {
            hole_open_total: value.hole_open_total as f64,
            hole_hit_total: value.hole_hit_total as f64,
            hole_close_total: value.hole_close_total as f64,
            history_fetch_total: value.history_fetch_total as f64,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct E2eeMetricsSnapshot {
    e2ee_sync_batch_total: f64,
    e2ee_sync_rollback_total: f64,
    decrypt_failure_total: f64,
}

impl E2eeMetricsSnapshot {
    fn zero() -> Self {
        Self {
            e2ee_sync_batch_total: 0.0,
            e2ee_sync_rollback_total: 0.0,
            decrypt_failure_total: 0.0,
        }
    }
}

impl From<mp_sdk_core::sdk_api::SdkE2eeMetricsSnapshot> for E2eeMetricsSnapshot {
    fn from(value: mp_sdk_core::sdk_api::SdkE2eeMetricsSnapshot) -> Self {
        Self {
            e2ee_sync_batch_total: value.e2ee_sync_batch_total as f64,
            e2ee_sync_rollback_total: value.e2ee_sync_rollback_total as f64,
            decrypt_failure_total: value.decrypt_failure_total as f64,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct WasmDialogId {
    app_id: i64,
    peer_type: String,
    peer_id: i64,
    key: String,
}

#[derive(Debug, Clone, Serialize)]
struct WasmDialogSummary {
    dialog_id: WasmDialogId,
    app_id: i64,
    peer_type: i32,
    peer_type_name: String,
    peer_id: i64,
    top_message: i64,
    read_inbox_max: i64,
    read_outbox_max: i64,
    unread_count: i32,
    unread_mentions: i32,
    unread_reactions: i32,
    pts: i32,
    folder_id: i32,
    ttl_period: Option<i32>,
    has_draft: bool,
    pinned_order: i32,
    is_pinned: bool,
    is_unread_mark: bool,
    notify_mute_until: Option<i64>,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
struct WasmDialogPage {
    dialogs: Vec<WasmDialogSummary>,
    folder_id: i32,
    limit: u32,
    offset: u32,
    next_offset: Option<u32>,
}

impl From<mp_sdk_core::sdk_api::SdkDialogSummary> for WasmDialogSummary {
    fn from(value: mp_sdk_core::sdk_api::SdkDialogSummary) -> Self {
        let peer_type_name = value.dialog_id.peer_type.as_str().to_string();
        let dialog_id = WasmDialogId {
            app_id: value.dialog_id.app_id,
            peer_type: peer_type_name.clone(),
            peer_id: value.dialog_id.peer_id,
            key: value.dialog_id.to_key(),
        };
        Self {
            dialog_id,
            app_id: value.dialog_id.app_id,
            peer_type: value.peer_type,
            peer_type_name,
            peer_id: value.peer_id,
            top_message: value.top_message,
            read_inbox_max: value.read_inbox_max,
            read_outbox_max: value.read_outbox_max,
            unread_count: value.unread_count,
            unread_mentions: value.unread_mentions,
            unread_reactions: value.unread_reactions,
            pts: value.pts,
            folder_id: value.folder_id,
            ttl_period: value.ttl_period,
            has_draft: value.has_draft,
            pinned_order: value.pinned_order,
            is_pinned: value.is_pinned,
            is_unread_mark: value.is_unread_mark,
            notify_mute_until: value.notify_mute_until,
            updated_at: value.updated_at,
        }
    }
}

impl From<mp_sdk_core::sdk_api::SdkDialogPage> for WasmDialogPage {
    /// Uses the Web paging argument width so the continuation is reusable as a JS number.
    fn from(value: mp_sdk_core::sdk_api::SdkDialogPage) -> Self {
        Self {
            dialogs: value
                .dialogs
                .into_iter()
                .map(WasmDialogSummary::from)
                .collect(),
            folder_id: value.folder_id,
            limit: value.limit as u32,
            offset: value.offset as u32,
            next_offset: value.next_offset.map(|offset| offset as u32),
        }
    }
}

fn to_js_value<T>(value: &T) -> Result<JsValue, serde_wasm_bindgen::Error>
where
    T: Serialize,
{
    let serializer =
        serde_wasm_bindgen::Serializer::new().serialize_large_number_types_as_bigints(true);
    value.serialize(&serializer)
}

/// Converts a serde_json value through its JSON-aware representation.
/// The generic BigInt serializer treats serde_json::Value as an opaque map and
/// can erase its fields, so dynamic protocol envelopes use this explicit path.
fn to_js_json_value(value: &serde_json::Value) -> Result<JsValue, String> {
    let text = serde_json::to_string(value).map_err(|error| error.to_string())?;
    js_sys::JSON::parse(&text).map_err(|_| "could not parse JSON value".to_string())
}

fn to_js_sdk_error(kind: &str, message: impl Into<String>) -> JsValue {
    let error = SdkError::new(kind.to_string(), message.into());
    to_js_value(&error).unwrap_or(JsValue::NULL)
}

fn map_core_error<E: std::fmt::Display>(error: E) -> JsValue {
    to_js_sdk_error("CoreError", error.to_string())
}

fn log_contacts_search_step(step: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = step;
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::console::log_1(&JsValue::from_str(&format!(
            "[CONTACTS_SEARCH_STEP] {}",
            step
        )));
    }
}

fn log_contacts_search_warn(step: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = step;
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::console::warn_1(&JsValue::from_str(&format!(
            "[CONTACTS_SEARCH_STEP] {}",
            step
        )));
    }
}

fn log_messaging_step(step: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = step;
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::console::log_1(&JsValue::from_str(&format!("[MESSAGING_STEP] {}", step)));
    }
}

fn log_messaging_warn(step: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = step;
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::console::warn_1(&JsValue::from_str(&format!("[MESSAGING_STEP] {}", step)));
    }
}

fn is_persistent_timestamp_invalid_error(error: &mp_sdk_core::errors::SdkError) -> bool {
    matches!(
        error,
        mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, message }, .. }
            if message.contains(PERSISTENT_TIMESTAMP_INVALID_MARKER)
    )
}

#[derive(Clone)]
struct ProtocolRuntimeState {
    runtime: ProtocolClientRuntime,
    app_id: i64,
    protocol_user_id: i64,
    server_url: String,
    envelope_v2_offered: bool,
}

static PROTOCOL_RUNTIME: OnceCell<Arc<Mutex<Option<ProtocolRuntimeState>>>> = OnceCell::new();
static PROTOCOL_RUNTIME_CONFIGURE_LOCK: OnceCell<Arc<Mutex<()>>> = OnceCell::new();
static POLL_UPDATES_SINGLE_FLIGHT_LOCK: OnceCell<Arc<Mutex<()>>> = OnceCell::new();
static WASM_HISTORY_LOADS: OnceCell<Arc<Mutex<HashMap<WasmHistoryLoadKey, Arc<Notify>>>>> =
    OnceCell::new();
static WASM_PENDING_REQUESTS: OnceCell<Arc<Mutex<HashMap<i64, WasmPendingRequest>>>> =
    OnceCell::new();
static WASM_PENDING_REQUEST_SEQ: AtomicI64 = AtomicI64::new(1);
const PROTOCOL_SYSTEM_USER_ID: i64 = 1;
thread_local! {
    static PRIVATE_E2EE_RUNTIME: RefCell<Option<WasmPrivateE2eeRuntimeState>> = const { RefCell::new(None) };
    static PROTOCOL_RUNTIME_SDK_API: RefCell<Option<Rc<mp_sdk_core::sdk_api::SdkApi>>> = const { RefCell::new(None) };
    #[cfg(test)]
    static TEST_PROTOCOL_RUNTIME_USER_ID: RefCell<Option<i64>> = const { RefCell::new(None) };
}

pub(crate) struct SharedWasmUpdateListener {
    callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WasmHistoryLoadKey {
    app_id: i64,
    protocol_user_id: i64,
    peer_user_id: i64,
    before_message_id: i64,
    limit: u32,
}

impl SharedWasmUpdateListener {
    pub(crate) fn new(callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>) -> Self {
        Self { callback }
    }
}

impl UpdateListener for SharedWasmUpdateListener {
    fn on_update(&self, update: SdkUpdate) {
        if let Some(callback) = clone_shared_callback(&self.callback) {
            let payload = sdk_update_to_payload(update);
            let kind = payload
                .get("kind")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let payload_json = payload.to_string();
            let event = js_sys::Object::new();
            let _ = Reflect::set(&event, &JsValue::from_str("kind"), &JsValue::from_str(kind));
            let _ = Reflect::set(
                &event,
                &JsValue::from_str("payloadJson"),
                &JsValue::from_str(&payload_json),
            );
            let _ = Reflect::set(
                &event,
                &JsValue::from_str("payload_json"),
                &JsValue::from_str(&payload_json),
            );
            let _ = callback.call1(&JsValue::NULL, &event);
        }
    }
}

unsafe impl Send for SharedWasmUpdateListener {}
unsafe impl Sync for SharedWasmUpdateListener {}

struct WasmHarnessRpcTransport {
    inner: Arc<dyn SessionRpcTransport>,
    pts_total_limit_override: Option<i32>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for WasmHarnessRpcTransport {
    /// Keeps the underlying connection's catch-up binding when the test limit is active.
    fn register_account_wakeup_handler(&self, handler: Weak<dyn AccountWakeupHandler>) {
        self.inner.register_account_wakeup_handler(handler);
    }

    /// Keeps background dialog continuation available with a difference test override.
    fn schedule_dialog_snapshot(&self) {
        self.inner.schedule_dialog_snapshot();
    }

    /// Reads the negotiated mode from the connection that handles the request.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        self.inner.has_negotiated_capability(name)
    }

    /// Retains the authenticated scope when the request is wrapped.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        self.inner.envelope_sync_scope()
    }

    /// Retains the runtime's local history authorization with a difference test override.
    fn envelope_history_scope(&self) -> Option<EnvelopeSyncScope> {
        self.inner.envelope_history_scope()
    }

    async fn call(&self, method_id: i32, payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        let payload = self.maybe_override_get_difference_pts_total_limit(method_id, payload)?;
        self.inner.call(method_id, payload).await
    }

    async fn call_with_response(
        &self,
        method_id: i32,
        payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        let payload = self.maybe_override_get_difference_pts_total_limit(method_id, payload)?;
        self.inner.call_with_response(method_id, payload).await
    }
}

impl WasmHarnessRpcTransport {
    fn maybe_override_get_difference_pts_total_limit(
        &self,
        method_id: i32,
        payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        if method_id != ApiMethodId::ApiUpdatesGetdifference as i32 {
            return Ok(payload);
        }
        let Some(limit) = self.pts_total_limit_override else {
            return Ok(payload);
        };
        if limit <= 0 {
            return Ok(payload);
        }
        let mut request =
            UpdatesGetDifferenceRequest::decode(payload.as_slice()).map_err(|err| {
                mp_sdk_core::errors::SdkError::Serialization(format!(
                    "decode UpdatesGetDifferenceRequest for WASM harness limit failed: {err}"
                ))
            })?;
        request.pts_total_limit = Some(limit);
        Ok(request.encode_to_vec())
    }
}

fn wasm_harness_pts_total_limit_override() -> Option<i32> {
    let value = option_env!("MP_FFI_GET_DIFFERENCE_PTS_TOTAL_LIMIT")?;
    value.parse::<i32>().ok().filter(|limit| *limit > 0)
}

fn protocol_runtime_state() -> Arc<Mutex<Option<ProtocolRuntimeState>>> {
    PROTOCOL_RUNTIME
        .get_or_init(|| Arc::new(Mutex::new(None)))
        .clone()
}

#[cfg(target_arch = "wasm32")]
fn protocol_runtime_updates_db_name(
    app_id: i64,
    protocol_user_id: i64,
    server_url: &str,
) -> String {
    let sanitized_url: String = server_url
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "mp_wasm_updates_{}_{}_{}",
        app_id,
        protocol_user_id,
        sanitized_url.trim_matches('_')
    )
}

fn create_protocol_runtime_sdk_api(
    runtime: &ProtocolClientRuntime,
    app_id: i64,
    protocol_user_id: i64,
    _server_url: &str,
    pts_total_limit_override: Option<i32>,
) -> std::result::Result<Rc<mp_sdk_core::sdk_api::SdkApi>, JsValue> {
    #[cfg(target_arch = "wasm32")]
    let updates_backend = UpdatesStorageBackend::default_wasm(&protocol_runtime_updates_db_name(
        app_id,
        protocol_user_id,
        _server_url,
    ));
    #[cfg(not(target_arch = "wasm32"))]
    let updates_backend = UpdatesStorageBackend::Memory;
    let updates_storage =
        UpdatesStorageFactory::create(&updates_backend, app_id).map_err(map_core_error)?;
    let base_rpc: Arc<dyn SessionRpcTransport> =
        Arc::new(ProtocolClientRpcTransport::from_runtime(runtime));
    let rpc: Arc<dyn SessionRpcTransport> = if let Some(pts_total_limit_override) =
        pts_total_limit_override.or_else(wasm_harness_pts_total_limit_override)
    {
        Arc::new(WasmHarnessRpcTransport {
            inner: base_rpc,
            pts_total_limit_override: Some(pts_total_limit_override),
        })
    } else {
        base_rpc
    };
    let mut updates_config = UpdatesConfig::default();
    updates_config.current_user_id = Some(protocol_user_id);
    Ok(Rc::new(
        mp_sdk_core::sdk_api::SdkApi::with_updates_runtime(updates_storage, rpc, &updates_config)
            .with_app_id(app_id),
    ))
}

fn set_protocol_runtime_sdk_api(api: Option<Rc<mp_sdk_core::sdk_api::SdkApi>>) {
    PROTOCOL_RUNTIME_SDK_API.with(|cell| {
        *cell.borrow_mut() = api;
    });
}

fn register_protocol_runtime_update_listener(
    listener: &Arc<SharedWasmUpdateListener>,
) -> std::result::Result<(), JsValue> {
    PROTOCOL_RUNTIME_SDK_API.with(|cell| {
        if let Some(api) = cell.borrow().as_ref() {
            let listener_trait: Arc<dyn UpdateListener> = listener.clone();
            api.register_update_listener(listener_trait)
                .map_err(map_core_error)?;
        }
        Ok(())
    })
}

#[cfg(test)]
fn set_test_protocol_runtime_sdk_api(
    api: Option<Rc<mp_sdk_core::sdk_api::SdkApi>>,
    protocol_user_id: Option<i64>,
) {
    set_protocol_runtime_sdk_api(api);
    TEST_PROTOCOL_RUNTIME_USER_ID.with(|cell| {
        *cell.borrow_mut() = protocol_user_id;
    });
}

#[cfg(test)]
fn test_protocol_runtime_user_id() -> Option<i64> {
    TEST_PROTOCOL_RUNTIME_USER_ID.with(|cell| *cell.borrow())
}

fn runtime_sdk_api() -> std::result::Result<Rc<mp_sdk_core::sdk_api::SdkApi>, JsValue> {
    PROTOCOL_RUNTIME_SDK_API.with(|cell| {
        cell.borrow().as_ref().cloned().ok_or_else(|| {
            to_js_sdk_error(
                "NotReady",
                "protocol runtime SDK API not configured; call configure_protocol_runtime first",
            )
        })
    })
}

/// Creates an [`AccountSession`] backed by the active protocol runtime transport.
///
/// Returns `Err(JsValue)` when the runtime has not been configured yet via
/// `configure_protocol_runtime`.
async fn runtime_account_session() -> std::result::Result<AccountSession, JsValue> {
    let state = protocol_runtime_state();
    let guard = state.lock().await;
    let rs = guard.as_ref().ok_or_else(|| {
        to_js_sdk_error(
            "NotReady",
            "protocol runtime not configured; call configure_protocol_runtime first",
        )
    })?;
    Ok(AccountSession::from_runtime(
        rs.protocol_user_id,
        &rs.runtime,
    ))
}

/// Creates a [`GroupSession`] backed by the active protocol runtime transport.
async fn runtime_group_session(chat_id: i64) -> std::result::Result<GroupSession, JsValue> {
    let state = protocol_runtime_state();
    let guard = state.lock().await;
    let rs = guard.as_ref().ok_or_else(|| {
        to_js_sdk_error(
            "NotReady",
            "protocol runtime not configured; call configure_protocol_runtime first",
        )
    })?;
    Ok(GroupSession::from_runtime(
        chat_id,
        rs.protocol_user_id,
        format!("chat-{}", chat_id),
        1,
        &rs.runtime,
    ))
}

/// Creates a [`ChannelSession`] backed by the active protocol runtime transport.
async fn runtime_channel_session(
    channel_id: i64,
    access_hash: i64,
    is_megagroup: bool,
) -> std::result::Result<ChannelSession, JsValue> {
    let state = protocol_runtime_state();
    let guard = state.lock().await;
    let rs = guard.as_ref().ok_or_else(|| {
        to_js_sdk_error(
            "NotReady",
            "protocol runtime not configured; call configure_protocol_runtime first",
        )
    })?;
    Ok(ChannelSession::from_runtime(
        channel_id,
        rs.protocol_user_id,
        access_hash,
        format!("channel-{}", channel_id),
        is_megagroup,
        &rs.runtime,
    ))
}

fn protocol_runtime_configure_lock() -> Arc<Mutex<()>> {
    PROTOCOL_RUNTIME_CONFIGURE_LOCK
        .get_or_init(|| Arc::new(Mutex::new(())))
        .clone()
}

fn poll_updates_single_flight_lock() -> Arc<Mutex<()>> {
    POLL_UPDATES_SINGLE_FLIGHT_LOCK
        .get_or_init(|| Arc::new(Mutex::new(())))
        .clone()
}

fn wasm_history_loads() -> Arc<Mutex<HashMap<WasmHistoryLoadKey, Arc<Notify>>>> {
    WASM_HISTORY_LOADS
        .get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
        .clone()
}

fn pending_requests_state() -> Arc<Mutex<HashMap<i64, WasmPendingRequest>>> {
    WASM_PENDING_REQUESTS
        .get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
        .clone()
}

fn now_unix_seconds() -> i64 {
    (js_sys::Date::now() / 1000.0).floor() as i64
}

async fn enqueue_failed_send_request(
    recipient_user_id: i64,
    content: String,
    error: String,
) -> i64 {
    let local_request_id = WASM_PENDING_REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let now = now_unix_seconds();
    let request = WasmPendingRequest {
        local_request_id,
        operation: "messages.sendMessage".to_string(),
        recipient_user_id,
        content,
        status: "failed".to_string(),
        created_at: now,
        updated_at: now,
        last_error: Some(error),
    };
    let store = pending_requests_state();
    store.lock().await.insert(local_request_id, request);
    local_request_id
}

async fn update_pending_request_error(local_request_id: i64, error: String) {
    let store = pending_requests_state();
    let mut guard = store.lock().await;
    if let Some(request) = guard.get_mut(&local_request_id) {
        request.status = "failed".to_string();
        request.updated_at = now_unix_seconds();
        request.last_error = Some(error);
    }
}

async fn try_send_direct(
    runtime: &ProtocolClientRuntime,
    protocol_user_id: i64,
    recipient_user_id: i64,
    content: String,
) -> Result<Option<i64>, JsValue> {
    let session = AccountSession::from_runtime(protocol_user_id, runtime);
    let response = session
        .messages_send_message_to_peer(to_protocol_user_input_peer(recipient_user_id, 0), content)
        .await
        .map_err(map_core_error)?;
    Ok(response
        .result
        .as_ref()
        .and_then(extract_message_id_from_updates)
        .filter(|value| *value > 0))
}

#[derive(Clone)]
struct WasmPrivateE2eeRuntimeState {
    machine: Arc<WasmCryptoMachine>,
    device_id: String,
    backend: String,
    attached_to_updates: bool,
    encrypted_chat_peers: HashMap<i32, i64>,
    explicit_chat_peer_candidates: HashMap<i32, Vec<i64>>,
    probe_attempt_total: u64,
    probe_success_total: u64,
    online_probe_attempt_total: u64,
    online_probe_success_total: u64,
    mapping_unresolved_total: u64,
    mapping_unresolved_no_candidate_total: u64,
    pending_unresolved_messages: HashMap<String, PendingEncryptedMessage>,
}

#[derive(Clone)]
struct WasmPrivateE2eeUpdatesContext {
    machine: Arc<WasmCryptoMachine>,
    attached_to_updates: bool,
    encrypted_chat_peers: HashMap<i32, i64>,
    explicit_chat_peer_candidates: HashMap<i32, Vec<i64>>,
}

#[derive(Clone)]
struct PendingEncryptedMessage {
    chat_id: i32,
    date: i32,
    random_id: i64,
    ciphertext: Vec<u8>,
    service: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct WasmPendingRequest {
    local_request_id: i64,
    operation: String,
    recipient_user_id: i64,
    content: String,
    status: String,
    created_at: i64,
    updated_at: i64,
    last_error: Option<String>,
}

fn private_e2ee_runtime_snapshot() -> Option<WasmPrivateE2eeRuntimeState> {
    PRIVATE_E2EE_RUNTIME.with(|state| state.borrow().clone())
}

fn private_e2ee_runtime_replace(next: WasmPrivateE2eeRuntimeState) {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        *state.borrow_mut() = Some(next);
    });
}

fn private_e2ee_runtime_mark_attached() -> Result<(), JsValue> {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        let mut guard = state.borrow_mut();
        let runtime = guard
            .as_mut()
            .ok_or_else(|| to_js_sdk_error("NotReady", "private e2ee runtime not initialized"))?;
        runtime.attached_to_updates = true;
        Ok(())
    })
}

fn private_e2ee_updates_context() -> Option<WasmPrivateE2eeUpdatesContext> {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|runtime| WasmPrivateE2eeUpdatesContext {
                machine: runtime.machine.clone(),
                attached_to_updates: runtime.attached_to_updates,
                encrypted_chat_peers: runtime.encrypted_chat_peers.clone(),
                explicit_chat_peer_candidates: runtime.explicit_chat_peer_candidates.clone(),
            })
    })
}

fn register_encrypted_chat_peer_mapping(mappings: &[(i32, i64)]) {
    if mappings.is_empty() {
        return;
    }
    PRIVATE_E2EE_RUNTIME.with(|state| {
        if let Some(runtime) = state.borrow_mut().as_mut() {
            for (chat_id, peer_user_id) in mappings {
                runtime.encrypted_chat_peers.insert(*chat_id, *peer_user_id);
            }
        }
    });
}

fn set_private_e2ee_chat_peer_mapping(chat_id: i32, peer_user_id: i64) -> Result<(), JsValue> {
    if chat_id <= 0 {
        return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
    }
    if peer_user_id <= 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "peer_user_id must be positive",
        ));
    }

    PRIVATE_E2EE_RUNTIME.with(|state| {
        let mut guard = state.borrow_mut();
        let runtime = guard
            .as_mut()
            .ok_or_else(|| to_js_sdk_error("NotReady", "private e2ee runtime not initialized"))?;
        runtime.encrypted_chat_peers.insert(chat_id, peer_user_id);
        runtime
            .explicit_chat_peer_candidates
            .insert(chat_id, vec![peer_user_id]);
        Ok(())
    })
}

fn set_private_e2ee_chat_peer_candidates(
    chat_id: i32,
    peer_user_ids: Vec<i64>,
) -> Result<(), JsValue> {
    if chat_id <= 0 {
        return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
    }
    let normalized = normalize_positive_unique_user_ids(peer_user_ids, "peer_user_ids")?;
    PRIVATE_E2EE_RUNTIME.with(|state| {
        let mut guard = state.borrow_mut();
        let runtime = guard
            .as_mut()
            .ok_or_else(|| to_js_sdk_error("NotReady", "private e2ee runtime not initialized"))?;
        runtime
            .explicit_chat_peer_candidates
            .insert(chat_id, normalized.clone());
        if normalized.len() == 1 {
            runtime.encrypted_chat_peers.insert(chat_id, normalized[0]);
        }
        Ok(())
    })
}

fn record_e2ee_probe_attempt(is_online_candidates: bool) {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        if let Some(runtime) = state.borrow_mut().as_mut() {
            runtime.probe_attempt_total = runtime.probe_attempt_total.saturating_add(1);
            if is_online_candidates {
                runtime.online_probe_attempt_total =
                    runtime.online_probe_attempt_total.saturating_add(1);
            }
        }
    });
}

fn record_e2ee_probe_success(is_online_candidates: bool) {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        if let Some(runtime) = state.borrow_mut().as_mut() {
            runtime.probe_success_total = runtime.probe_success_total.saturating_add(1);
            if is_online_candidates {
                runtime.online_probe_success_total =
                    runtime.online_probe_success_total.saturating_add(1);
            }
        }
    });
}

fn record_e2ee_mapping_unresolved(no_candidates: bool) {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        if let Some(runtime) = state.borrow_mut().as_mut() {
            runtime.mapping_unresolved_total = runtime.mapping_unresolved_total.saturating_add(1);
            if no_candidates {
                runtime.mapping_unresolved_no_candidate_total = runtime
                    .mapping_unresolved_no_candidate_total
                    .saturating_add(1);
            }
        }
    });
}

fn private_e2ee_peer_map_snapshot() -> Option<HashMap<i32, i64>> {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|runtime| runtime.encrypted_chat_peers.clone())
    })
}

fn queue_pending_unresolved_message(message: PendingEncryptedMessage) {
    const MAX_PENDING_UNRESOLVED_MESSAGES: usize = 256;
    let message_id = format!("enc:{}:{}", message.chat_id, message.random_id);
    PRIVATE_E2EE_RUNTIME.with(|state| {
        if let Some(runtime) = state.borrow_mut().as_mut() {
            runtime
                .pending_unresolved_messages
                .insert(message_id.clone(), message);
            if runtime.pending_unresolved_messages.len() > MAX_PENDING_UNRESOLVED_MESSAGES {
                if let Some(oldest_key) = runtime.pending_unresolved_messages.keys().next().cloned()
                {
                    runtime
                        .pending_unresolved_messages
                        .remove(oldest_key.as_str());
                }
            }
        }
    });
}

fn take_pending_unresolved_messages() -> Vec<PendingEncryptedMessage> {
    PRIVATE_E2EE_RUNTIME.with(|state| {
        if let Some(runtime) = state.borrow_mut().as_mut() {
            runtime
                .pending_unresolved_messages
                .drain()
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        }
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistedUpdatesState {
    pts: i64,
    qts: i64,
    date: i64,
    seq: i64,
}

#[cfg(target_arch = "wasm32")]
fn updates_state_storage_key(server_url: &str, app_id: i64, protocol_user_id: i64) -> String {
    format!(
        "mp:sdk:updates_state:{}:{}:{}",
        server_url.trim(),
        app_id,
        protocol_user_id
    )
}

#[cfg(target_arch = "wasm32")]
fn e2ee_peer_map_storage_key(server_url: &str, app_id: i64, protocol_user_id: i64) -> String {
    format!(
        "mp:sdk:e2ee_peer_map:{}:{}:{}",
        server_url.trim(),
        app_id,
        protocol_user_id
    )
}

#[cfg(target_arch = "wasm32")]
fn load_persisted_updates_state(
    server_url: &str,
    app_id: i64,
    protocol_user_id: i64,
) -> Option<PersistedUpdatesState> {
    let window = web_sys::window()?;
    let storage = window.local_storage().ok().flatten()?;
    let raw = storage
        .get_item(updates_state_storage_key(server_url, app_id, protocol_user_id).as_str())
        .ok()
        .flatten()?;
    serde_json::from_str::<PersistedUpdatesState>(&raw).ok()
}

#[cfg(target_arch = "wasm32")]
fn load_persisted_e2ee_peer_map(
    server_url: &str,
    app_id: i64,
    protocol_user_id: i64,
) -> HashMap<i32, i64> {
    let Some(window) = web_sys::window() else {
        return HashMap::new();
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return HashMap::new();
    };
    let Ok(Some(raw)) =
        storage.get_item(e2ee_peer_map_storage_key(server_url, app_id, protocol_user_id).as_str())
    else {
        return HashMap::new();
    };
    serde_json::from_str::<HashMap<i32, i64>>(raw.as_str()).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_updates_state(
    _server_url: &str,
    _app_id: i64,
    _protocol_user_id: i64,
) -> Option<PersistedUpdatesState> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_e2ee_peer_map(
    _server_url: &str,
    _app_id: i64,
    _protocol_user_id: i64,
) -> HashMap<i32, i64> {
    HashMap::new()
}

fn save_persisted_updates_state(
    _server_url: &str,
    _app_id: i64,
    _protocol_user_id: i64,
    _snapshot: &PersistedUpdatesState,
) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(window) = web_sys::window() {
            if let Ok(Some(storage)) = window.local_storage() {
                if let Ok(value) = serde_json::to_string(_snapshot) {
                    let _ = storage.set_item(
                        updates_state_storage_key(_server_url, _app_id, _protocol_user_id).as_str(),
                        value.as_str(),
                    );
                }
            }
        }
    }
}

fn save_persisted_e2ee_peer_map(
    _server_url: &str,
    _app_id: i64,
    _protocol_user_id: i64,
    _mapping: &HashMap<i32, i64>,
) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(window) = web_sys::window() {
            if let Ok(Some(storage)) = window.local_storage() {
                if let Ok(value) = serde_json::to_string(_mapping) {
                    let _ = storage.set_item(
                        e2ee_peer_map_storage_key(_server_url, _app_id, _protocol_user_id).as_str(),
                        value.as_str(),
                    );
                }
            }
        }
    }
}

fn restore_private_e2ee_peer_mapping(server_url: &str, app_id: i64, protocol_user_id: i64) {
    let persisted = load_persisted_e2ee_peer_map(server_url, app_id, protocol_user_id);
    if persisted.is_empty() {
        return;
    }
    let mappings: Vec<(i32, i64)> = persisted.into_iter().collect();
    register_encrypted_chat_peer_mapping(mappings.as_slice());
}

fn persist_private_e2ee_peer_mapping(server_url: &str, app_id: i64, protocol_user_id: i64) {
    let Some(mapping) = private_e2ee_peer_map_snapshot() else {
        return;
    };
    if mapping.is_empty() {
        return;
    }
    save_persisted_e2ee_peer_map(server_url, app_id, protocol_user_id, &mapping);
}

fn persisted_state_from_runtime(runtime: &ProtocolClientRuntime) -> PersistedUpdatesState {
    let snapshot = runtime.update_state().lock().state();
    PersistedUpdatesState {
        pts: snapshot.pts,
        qts: snapshot.qts,
        date: snapshot.date,
        seq: snapshot.seq,
    }
}

fn persist_runtime_updates_state(
    runtime: &ProtocolClientRuntime,
    server_url: &str,
    app_id: i64,
    protocol_user_id: i64,
) {
    let snapshot = persisted_state_from_runtime(runtime);
    save_persisted_updates_state(server_url, app_id, protocol_user_id, &snapshot);
}

/// Restores stored positions directly from the local cache.
fn apply_persisted_state_to_runtime(
    runtime: &ProtocolClientRuntime,
    persisted: &PersistedUpdatesState,
) {
    runtime
        .update_state()
        .lock()
        .restore_account_state(UpdatesStateSnapshot {
            pts: persisted.pts.max(0),
            qts: persisted.qts.max(0),
            date: persisted.date.max(0),
            seq: persisted.seq.max(0),
        });
}

/// Builds the browser runtime's bounded request for a legacy difference page.
fn legacy_difference_request(snapshot: UpdatesStateSnapshot) -> UpdatesGetDifferenceRequest {
    let request = snapshot.legacy_difference_request();
    UpdatesGetDifferenceRequest {
        pts: request.pts.max(0),
        date: request.date.max(0),
        qts: request.qts.max(0),
        seq: request.seq.max(0),
        pts_limit: Some(200),
        pts_total_limit: Some(5000),
        ..request
    }
}

fn parse_private_message_from_update(
    update: &im_protocol::protocol::UkUpdate,
    current_user_id: i64,
) -> Option<Message> {
    match update.kind.as_ref()? {
        im_protocol::protocol::uk_update::Kind::UpdateNewMessage(inner) => {
            parse_uk_message_for_private_chat(inner.message.as_ref()?, current_user_id)
        }
        im_protocol::protocol::uk_update::Kind::UpdateNewChannelMessage(inner) => {
            parse_uk_message_for_private_chat(inner.message.as_ref()?, current_user_id)
        }
        _ => None,
    }
}

fn is_typing_action(action: Option<&im_protocol::protocol::SendMessageAction>) -> bool {
    !matches!(
        action.and_then(|value| value.kind.as_ref()),
        Some(im_protocol::protocol::send_message_action::Kind::SendMessageCancelAction(_))
    )
}

fn reaction_label_from_reaction(reaction: &im_protocol::protocol::Reaction) -> Option<String> {
    match reaction.kind.as_ref()? {
        im_protocol::protocol::reaction::Kind::ReactionEmoji(value) => {
            let emoji = value.emoticon.trim();
            if emoji.is_empty() {
                None
            } else {
                Some(emoji.to_string())
            }
        }
        im_protocol::protocol::reaction::Kind::ReactionCustomEmoji(value) => {
            Some(format!("custom:{}", value.document_id))
        }
        im_protocol::protocol::reaction::Kind::ReactionPaid(_) => Some("paid".to_string()),
        im_protocol::protocol::reaction::Kind::ReactionEmpty(_) => None,
    }
}

fn reaction_count_payload_from_reaction_count(
    reaction_count: &im_protocol::protocol::ReactionCount,
) -> Option<serde_json::Value> {
    let Some(im_protocol::protocol::reaction_count::Kind::ReactionCount(value)) =
        reaction_count.kind.as_ref()
    else {
        return None;
    };
    let emoji = value
        .reaction
        .as_ref()
        .and_then(reaction_label_from_reaction)?;
    Some(serde_json::json!({
        "emoji": emoji,
        "count": value.count.max(0),
    }))
}

fn reaction_result_payloads(
    reactions: &im_protocol::protocol::MessageReactions,
) -> Vec<serde_json::Value> {
    let Some(im_protocol::protocol::message_reactions::Kind::MessageReactions(value)) =
        reactions.kind.as_ref()
    else {
        return Vec::new();
    };
    value
        .results
        .iter()
        .filter_map(reaction_count_payload_from_reaction_count)
        .collect()
}

fn reaction_payloads_from_counts(
    reaction_counts: &[im_protocol::protocol::ReactionCount],
) -> Vec<serde_json::Value> {
    reaction_counts
        .iter()
        .filter_map(reaction_count_payload_from_reaction_count)
        .collect()
}

fn reaction_labels(reactions: &[im_protocol::protocol::Reaction]) -> Vec<String> {
    reactions
        .iter()
        .filter_map(reaction_label_from_reaction)
        .collect()
}

fn collect_structured_update_payloads(
    difference: &im_protocol::protocol::UpdatesDifference,
) -> Vec<serde_json::Value> {
    let source_updates = match difference.kind.as_ref() {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            &inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            &inner.other_updates
        }
        _ => return Vec::new(),
    };

    let mut payloads = Vec::new();
    for update in source_updates {
        append_structured_update_payloads_from_update(update, &mut payloads);
    }
    payloads
}

fn collect_structured_update_payloads_from_uk_updates(
    updates: &im_protocol::protocol::UkUpdates,
    current_user_id: i64,
) -> Vec<serde_json::Value> {
    let mut payloads = Vec::new();
    match updates.kind.as_ref() {
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortMessage(inner)) => {
            let outgoing = inner.out.unwrap_or(false);
            let from_user = if outgoing {
                current_user_id
            } else {
                i64::from(inner.user_id)
            };
            let to_user = if outgoing {
                i64::from(inner.user_id)
            } else {
                current_user_id
            };
            payloads.push(serde_json::json!({
                "kind": "message_new",
                "peer_type": "user",
                "peer_id": inner.user_id.to_string(),
                "message_id": inner.id,
                "id": inner.id,
                "from_user": from_user.to_string(),
                "to_user": to_user.to_string(),
                "message": inner.message,
                "content": inner.message,
                "date": inner.date,
                "timestamp": message_timestamp_millis(inner.date).to_string(),
            }));
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortChatMessage(inner)) => {
            payloads.push(serde_json::json!({
                "kind": "message_new",
                "peer_type": "chat",
                "peer_id": inner.chat_id.to_string(),
                "message_id": inner.id,
                "id": inner.id,
                "from_user": inner.from_id.to_string(),
                "to_user": inner.chat_id.to_string(),
                "message": inner.message,
                "content": inner.message,
                "date": inner.date,
                "timestamp": message_timestamp_millis(inner.date).to_string(),
            }));
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShort(inner)) => {
            if let Some(update) = inner.update.as_ref() {
                append_structured_update_payloads_from_update(update, &mut payloads);
            }
        }
        Some(im_protocol::protocol::uk_updates::Kind::Updates(inner)) => {
            for update in &inner.updates {
                append_structured_update_payloads_from_update(update, &mut payloads);
            }
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdatesCombined(inner)) => {
            for update in &inner.updates {
                append_structured_update_payloads_from_update(update, &mut payloads);
            }
        }
        _ => {}
    }
    payloads
}

fn uk_updates_kind_label(updates: &im_protocol::protocol::UkUpdates) -> &'static str {
    match updates.kind.as_ref() {
        Some(im_protocol::protocol::uk_updates::Kind::UpdatesTooLong(_)) => "updates_too_long",
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortMessage(_)) => {
            "update_short_message"
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortChatMessage(_)) => {
            "update_short_chat_message"
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShort(_)) => "update_short",
        Some(im_protocol::protocol::uk_updates::Kind::UpdatesCombined(_)) => "updates_combined",
        Some(im_protocol::protocol::uk_updates::Kind::Updates(_)) => "updates",
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortSentMessage(_)) => {
            "update_short_sent_message"
        }
        None => "none",
    }
}

fn sdk_update_to_payload(update: SdkUpdate) -> serde_json::Value {
    match update {
        SdkUpdate::NewMessage { message } => serde_json::json!({
            "kind": "new_message",
            "message": message,
        }),
        SdkUpdate::MessageEdited { message } => serde_json::json!({
            "kind": "message_edited",
            "message": message,
        }),
        SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids,
        } => serde_json::json!({
            "kind": "messages_deleted",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "message_ids": message_ids,
        }),
        SdkUpdate::DialogUpdated { dialog } => crate::callbacks::dialog_updated_payload(&dialog),
        SdkUpdate::ContactUpdated { contact } => serde_json::json!({
            "kind": "contact_updated",
            "contact": contact,
        }),
        SdkUpdate::ChatUpdated { chat } => serde_json::json!({
            "kind": "chat_updated",
            "chat": chat,
        }),
        SdkUpdate::UserStatusChanged { user_id, status } => serde_json::json!({
            "kind": "user_status_changed",
            "user_id": user_id,
            "status": status,
        }),
        SdkUpdate::UserTyping {
            peer_type,
            peer_id,
            user_id,
            is_typing,
        } => serde_json::json!({
            "kind": "user_typing",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "user_id": user_id,
            "peer_id_string": peer_id.to_string(),
            "actor_user_id": user_id.to_string(),
            "is_typing": is_typing,
        }),
        SdkUpdate::ReadHistoryUpdated {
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
        SdkUpdate::PersistentRequestSuccess {
            local_request_id,
            method_id,
            response_data,
        } => serde_json::json!({
            "kind": "persistent_request_success",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "response_data_len": response_data.len(),
        }),
        SdkUpdate::PersistentRequestFailed {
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
        SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id,
            server_message,
        } => serde_json::json!({
            "kind": "message_sent_success",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "server_message": server_message,
        }),
        SdkUpdate::MessageSentFailed {
            local_request_id,
            local_message_id,
            error,
        } => serde_json::json!({
            "kind": "message_sent_failed",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "error": error,
        }),
        SdkUpdate::DatabaseRebuilt => serde_json::json!({
            "kind": "database_rebuilt",
        }),
        SdkUpdate::HistoryInvalidated {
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
            "group_id": (peer_type == CORE_PEER_TYPE_CHAT).then(|| peer_id.to_string()),
            "reason": reason,
        }),
        SdkUpdate::EncryptedSessionGap {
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
        SdkUpdate::SyncCompleted { updates_applied } => serde_json::json!({
            "kind": "sync_completed",
            "updates_applied": updates_applied,
        }),
        SdkUpdate::SyncProgress { current, total } => serde_json::json!({
            "kind": "sync_progress",
            "current": current,
            "total": total,
        }),
        SdkUpdate::SyncError { reason, fatal } => reason.event_payload(fatal),
        SdkUpdate::ConnectionStateChanged { state } => serde_json::json!({
            "kind": "connection_state_changed",
            "state": state,
        }),
        SdkUpdate::SdkReady => serde_json::json!({
            "kind": "sdk_ready",
        }),
    }
}

fn append_structured_update_payloads_from_update(
    update: &im_protocol::protocol::UkUpdate,
    payloads: &mut Vec<serde_json::Value>,
) {
    let Some(kind) = update.kind.as_ref() else {
        return;
    };
    match kind {
        im_protocol::protocol::uk_update::Kind::UpdateUserTyping(value) => {
            if value.user_id <= 0 {
                return;
            }
            payloads.push(serde_json::json!({
                "kind": "user_typing",
                "peer_type": "user",
                "peer_id": value.user_id.to_string(),
                "actor_user_id": value.user_id.to_string(),
                "is_typing": is_typing_action(value.action.as_ref()),
            }));
        }
        im_protocol::protocol::uk_update::Kind::UpdateChatUserTyping(value) => {
            if value.chat_id <= 0 {
                return;
            }
            let Some(actor_user_id) = value.from_id.as_ref().and_then(extract_user_id_from_peer)
            else {
                return;
            };
            payloads.push(serde_json::json!({
                "kind": "user_typing",
                "peer_type": "chat",
                "peer_id": value.chat_id.to_string(),
                "actor_user_id": actor_user_id.to_string(),
                "is_typing": is_typing_action(value.action.as_ref()),
            }));
        }
        im_protocol::protocol::uk_update::Kind::UpdateChannelUserTyping(value) => {
            if value.channel_id <= 0 {
                return;
            }
            let Some(actor_user_id) = value.from_id.as_ref().and_then(extract_user_id_from_peer)
            else {
                return;
            };
            payloads.push(serde_json::json!({
                "kind": "user_typing",
                "peer_type": "channel",
                "peer_id": value.channel_id.to_string(),
                "actor_user_id": actor_user_id.to_string(),
                "is_typing": is_typing_action(value.action.as_ref()),
            }));
        }
        im_protocol::protocol::uk_update::Kind::UpdateMessageReactions(value) => {
            let peer = value.saved_peer_id.as_ref().or(value.peer.as_ref());
            let Some((peer_type, peer_id)) = peer.and_then(extract_dialog_peer_type_and_id) else {
                return;
            };
            let reaction_results = value
                .reactions
                .as_ref()
                .map(reaction_result_payloads)
                .unwrap_or_default();
            payloads.push(serde_json::json!({
                "kind": "message_reactions",
                "peer_type": peer_type,
                "peer_id": peer_id,
                "message_id": value.msg_id,
                "reactions": {
                    "results": reaction_results,
                },
            }));
        }
        im_protocol::protocol::uk_update::Kind::UpdateBotMessageReactions(value) => {
            let Some((peer_type, peer_id)) = value
                .peer
                .as_ref()
                .and_then(extract_dialog_peer_type_and_id)
            else {
                return;
            };
            let reaction_results = reaction_payloads_from_counts(value.reactions.as_slice());
            payloads.push(serde_json::json!({
                "kind": "message_reactions",
                "peer_type": peer_type,
                "peer_id": peer_id,
                "message_id": value.msg_id,
                "reactions": {
                    "results": reaction_results,
                },
            }));
        }
        im_protocol::protocol::uk_update::Kind::UpdateBotMessageReaction(value) => {
            let Some((peer_type, peer_id)) = value
                .peer
                .as_ref()
                .and_then(extract_dialog_peer_type_and_id)
            else {
                return;
            };
            let actor_user_id = value
                .actor
                .as_ref()
                .and_then(extract_user_id_from_peer)
                .map(|id| id.to_string());
            let old_reactions = reaction_labels(value.old_reactions.as_slice());
            if !old_reactions.is_empty() {
                payloads.push(serde_json::json!({
                    "kind": "message_reaction",
                    "peer_type": peer_type,
                    "peer_id": peer_id,
                    "message_id": value.msg_id,
                    "actor_user_id": actor_user_id,
                    "old_reactions": old_reactions,
                    "is_add": false,
                }));
            }
            let new_reactions = reaction_labels(value.new_reactions.as_slice());
            if !new_reactions.is_empty() {
                payloads.push(serde_json::json!({
                    "kind": "message_reaction",
                    "peer_type": peer_type,
                    "peer_id": peer_id,
                    "message_id": value.msg_id,
                    "actor_user_id": actor_user_id,
                    "new_reactions": new_reactions,
                    "is_add": true,
                }));
            }
        }
        _ => {}
    }
}

fn notify_update_callback(callback: Option<&js_sys::Function>, payloads: &[serde_json::Value]) {
    let Some(callback) = callback else {
        return;
    };
    log_messaging_step(&format!(
        "notify_update_callback: dispatch payloads={}",
        payloads.len()
    ));
    for payload in payloads {
        let Ok(value) = to_js_json_value(payload) else {
            continue;
        };
        let _ = callback.call1(&JsValue::NULL, &value);
    }
}

fn collect_plain_private_messages_from_difference(
    difference: &im_protocol::protocol::UpdatesDifference,
    current_user_id: i64,
) -> Vec<Message> {
    let (new_messages, other_updates) = match difference.kind.as_ref() {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            (&inner.new_messages, &inner.other_updates)
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            (&inner.new_messages, &inner.other_updates)
        }
        _ => return Vec::new(),
    };
    let mut recovered = new_messages
        .iter()
        .filter_map(|message| parse_uk_message_for_private_chat(message, current_user_id))
        .collect::<Vec<_>>();
    recovered.extend(
        other_updates
            .iter()
            .filter_map(|update| parse_private_message_from_update(update, current_user_id)),
    );
    recovered
}

fn extract_peer_user_id_from_encrypted_chat(
    chat: &im_protocol::protocol::EncryptedChat,
    current_user_id: i64,
) -> Option<(i32, i64)> {
    let (chat_id, admin_id, participant_id) = match chat.kind.as_ref()? {
        im_protocol::protocol::encrypted_chat::Kind::EncryptedChatWaiting(value) => {
            (value.id, value.admin_id, value.participant_id)
        }
        im_protocol::protocol::encrypted_chat::Kind::EncryptedChatRequested(value) => {
            (value.id, value.admin_id, value.participant_id)
        }
        im_protocol::protocol::encrypted_chat::Kind::EncryptedChat(value) => {
            (value.id, value.admin_id, value.participant_id)
        }
        im_protocol::protocol::encrypted_chat::Kind::EncryptedChatMultiDevice(value) => {
            (value.id, value.admin_id, value.participant_id)
        }
        _ => return None,
    };

    let peer_user_id = if admin_id == current_user_id {
        participant_id
    } else if participant_id == current_user_id {
        admin_id
    } else if participant_id > 0 {
        participant_id
    } else {
        admin_id
    };

    if chat_id <= 0 || peer_user_id <= 0 {
        return None;
    }
    Some((chat_id, peer_user_id))
}

fn collect_encrypted_chat_mappings_from_difference(
    difference: &im_protocol::protocol::UpdatesDifference,
    current_user_id: i64,
) -> Vec<(i32, i64)> {
    let source_updates = match difference.kind.as_ref() {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            &inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            &inner.other_updates
        }
        _ => return Vec::new(),
    };

    source_updates
        .iter()
        .filter_map(|update| match update.kind.as_ref()? {
            im_protocol::protocol::uk_update::Kind::UpdateEncryption(inner) => inner
                .chat
                .as_ref()
                .and_then(|chat| extract_peer_user_id_from_encrypted_chat(chat, current_user_id)),
            _ => None,
        })
        .collect()
}

fn is_new_e2ee_ciphertext(ciphertext: &[u8]) -> bool {
    ciphertext.first().copied() == Some(0xE2)
}

fn validate_new_e2ee_ciphertext_shape(chat_id: i32, ciphertext: &[u8]) -> Result<(), JsValue> {
    if !is_new_e2ee_ciphertext(ciphertext) {
        return Ok(());
    }
    if ciphertext.len() < 7 {
        record_wasm_e2ee_decrypt_failure_rollback();
        return Err(to_js_sdk_error(
            "CryptographicError",
            format!(
                "private e2ee ciphertext too short for chat_id={chat_id}: {} bytes",
                ciphertext.len()
            ),
        ));
    }
    Ok(())
}

fn record_wasm_e2ee_decrypt_failure_rollback() {
    WASM_E2EE_SYNC_ROLLBACK_TOTAL.fetch_add(1, Ordering::Relaxed);
    WASM_E2EE_DECRYPT_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
}

fn wasm_e2ee_failure_metrics_snapshot() -> (u64, u64) {
    (
        WASM_E2EE_SYNC_ROLLBACK_TOTAL.load(Ordering::Relaxed),
        WASM_E2EE_DECRYPT_FAILURE_TOTAL.load(Ordering::Relaxed),
    )
}

fn encrypted_message_preview(ciphertext: &[u8], service: bool) -> String {
    let protocol = if is_new_e2ee_ciphertext(ciphertext) {
        "new_e2ee"
    } else {
        "legacy"
    };
    if service {
        return format!(
            "[encrypted_service:{}:{} bytes]",
            protocol,
            ciphertext.len()
        );
    }
    format!("[encrypted:{}:{} bytes]", protocol, ciphertext.len())
}

fn parse_encrypted_message_fields<'a>(
    encrypted: &'a im_protocol::protocol::EncryptedMessage,
) -> Option<(i32, i32, i64, &'a [u8], bool)> {
    match encrypted.kind.as_ref()? {
        im_protocol::protocol::encrypted_message::Kind::EncryptedMessage(inner) => Some((
            inner.chat_id,
            inner.date,
            inner.random_id,
            inner.bytes.as_slice(),
            false,
        )),
        im_protocol::protocol::encrypted_message::Kind::EncryptedMessageService(inner) => Some((
            inner.chat_id,
            inner.date,
            inner.random_id,
            inner.bytes.as_slice(),
            true,
        )),
    }
}

async fn fetch_online_peer_candidates(current_user_id: i64) -> Result<Vec<i64>, JsValue> {
    let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
    let session = AccountSession::from_runtime(protocol_user_id, &runtime);
    let response = session
        .contacts_get_contacts(ContactsGetContactsRequest { hash: 0 })
        .await
        .map_err(map_core_error)?;

    let mut candidates = Vec::new();
    if let Some(result) = response.result {
        if let Some(contacts_contacts::Kind::ContactsContacts(inner)) = result.kind {
            candidates = inner
                .users
                .iter()
                .filter_map(extract_user_id_from_user)
                .filter(|value| *value != current_user_id)
                .collect::<Vec<_>>();
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    Ok(candidates)
}

fn collect_peer_candidates_from_dialogs(
    users: &[im_protocol::protocol::User],
    dialogs: &[im_protocol::protocol::Dialog],
    current_user_id: i64,
) -> Vec<i64> {
    let mut candidates = users
        .iter()
        .filter_map(extract_user_id_from_user)
        .filter(|value| *value != current_user_id)
        .collect::<Vec<_>>();

    for dialog in dialogs {
        let Some(im_protocol::protocol::dialog::Kind::Dialog(inner)) = dialog.kind.as_ref() else {
            continue;
        };
        let Some(peer_user_id) = inner.peer.as_ref().and_then(extract_user_id_from_peer) else {
            continue;
        };
        if peer_user_id != current_user_id {
            candidates.push(peer_user_id);
        }
    }

    candidates.sort_unstable();
    candidates.dedup();
    candidates
}

async fn fetch_dialog_peer_candidates(current_user_id: i64) -> Result<Vec<i64>, JsValue> {
    let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
    let session = AccountSession::from_runtime(protocol_user_id, &runtime);
    let response = session
        .messages_get_dialogs_page(100, 0, 0, None)
        .await
        .map_err(map_core_error)?;

    let candidates = match response.result.and_then(|dialogs| dialogs.kind) {
        Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogs(inner)) => {
            collect_peer_candidates_from_dialogs(
                inner.users.as_slice(),
                inner.dialogs.as_slice(),
                current_user_id,
            )
        }
        Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogsSlice(inner)) => {
            collect_peer_candidates_from_dialogs(
                inner.users.as_slice(),
                inner.dialogs.as_slice(),
                current_user_id,
            )
        }
        _ => Vec::new(),
    };
    Ok(candidates)
}

fn collect_peer_candidates_from_difference_users(
    difference: &im_protocol::protocol::UpdatesDifference,
    current_user_id: i64,
) -> Vec<i64> {
    let source_users = match difference.kind.as_ref() {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            &inner.users
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            &inner.users
        }
        _ => return Vec::new(),
    };

    let mut candidates = source_users
        .iter()
        .filter_map(extract_user_id_from_user)
        .filter(|value| *value != current_user_id)
        .collect::<Vec<_>>();
    candidates.sort_unstable();
    candidates.dedup();
    candidates
}

async fn append_encrypted_message_to_recovered(
    recovered: &mut Vec<Message>,
    seen_ids: &mut HashSet<String>,
    current_user_id: i64,
    context: &WasmPrivateE2eeUpdatesContext,
    fields: (i32, i32, i64, &[u8], bool),
    difference_user_candidates: &[i64],
    cached_dialog_candidates: &mut Option<Vec<i64>>,
    cached_online_candidates: &mut Option<Vec<i64>>,
) {
    let (chat_id, date, random_id, ciphertext, service) = fields;
    let message_id = format!("enc:{}:{}", chat_id, random_id);
    if !seen_ids.insert(message_id.clone()) {
        return;
    }

    let mut content = encrypted_message_preview(ciphertext, service);
    let mut sender = "0".to_string();
    let mut recovered_peer_user_id = None;
    let mut explicit_candidate_count = 0usize;
    let mut known_candidate_count = 0usize;
    let mut difference_candidate_count = 0usize;
    let mut dialog_candidate_count = 0usize;
    let mut online_candidate_count = 0usize;
    let mut excluded_candidates = HashSet::new();
    let is_new_protocol_ciphertext = is_new_e2ee_ciphertext(ciphertext);

    if let Some(peer_user_id) = context.encrypted_chat_peers.get(&chat_id).copied() {
        excluded_candidates.insert(peer_user_id);
        if !is_new_protocol_ciphertext {
            recovered_peer_user_id = Some(peer_user_id);
        } else {
            match ensure_private_runtime_enabled(context.machine.as_ref()).await {
                Ok(()) => match context.machine.e2ee_decrypt(peer_user_id, ciphertext).await {
                    Ok(plaintext) => {
                        recovered_peer_user_id = Some(peer_user_id);
                        let plaintext_bytes = plaintext.plaintext().to_vec();
                        content = String::from_utf8_lossy(plaintext_bytes.as_slice()).to_string();
                    }
                    Err(error) => {
                        log_messaging_warn(&format!(
                            "poll_updates: e2ee decrypt failed chat_id={} peer_user_id={} err={}",
                            chat_id,
                            peer_user_id,
                            extract_js_error_message(&error)
                        ));
                    }
                },
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: e2ee enable check failed chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                }
            }
        }
    }

    if recovered_peer_user_id.is_none() && is_new_protocol_ciphertext {
        let mut seen_explicit = HashSet::new();
        let mut explicit_candidates = context
            .explicit_chat_peer_candidates
            .get(&chat_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|value| {
                *value > 0 && !excluded_candidates.contains(value) && seen_explicit.insert(*value)
            })
            .collect::<Vec<_>>();
        explicit_candidate_count = explicit_candidates.len();
        excluded_candidates.extend(explicit_candidates.iter().copied());
        if !explicit_candidates.is_empty() {
            match ensure_private_runtime_enabled(context.machine.as_ref()).await {
                Ok(()) => {
                    for candidate_user_id in explicit_candidates.drain(..) {
                        record_e2ee_probe_attempt(false);
                        match context
                            .machine
                            .e2ee_decrypt(candidate_user_id, ciphertext)
                            .await
                        {
                            Ok(plaintext) => {
                                recovered_peer_user_id = Some(candidate_user_id);
                                record_e2ee_probe_success(false);
                                let plaintext_bytes = plaintext.plaintext().to_vec();
                                content =
                                    String::from_utf8_lossy(plaintext_bytes.as_slice()).to_string();
                                break;
                            }
                            Err(_) => continue,
                        }
                    }
                }
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: e2ee enable check failed while probing explicit candidates chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                }
            }
        }
    }

    if recovered_peer_user_id.is_none()
        && is_new_protocol_ciphertext
        && !context.encrypted_chat_peers.is_empty()
    {
        match ensure_private_runtime_enabled(context.machine.as_ref()).await {
            Ok(()) => {
                let mut candidates = context
                    .encrypted_chat_peers
                    .values()
                    .copied()
                    .filter(|value| *value > 0 && !excluded_candidates.contains(value))
                    .collect::<Vec<_>>();
                candidates.sort_unstable();
                candidates.dedup();
                known_candidate_count = candidates.len();
                excluded_candidates.extend(candidates.iter().copied());
                for candidate_user_id in candidates {
                    record_e2ee_probe_attempt(false);
                    match context
                        .machine
                        .e2ee_decrypt(candidate_user_id, ciphertext)
                        .await
                    {
                        Ok(plaintext) => {
                            recovered_peer_user_id = Some(candidate_user_id);
                            record_e2ee_probe_success(false);
                            let plaintext_bytes = plaintext.plaintext().to_vec();
                            content =
                                String::from_utf8_lossy(plaintext_bytes.as_slice()).to_string();
                            break;
                        }
                        Err(_) => continue,
                    }
                }
            }
            Err(error) => {
                log_messaging_warn(&format!(
                    "poll_updates: e2ee enable check failed while probing chat_id={} err={}",
                    chat_id,
                    extract_js_error_message(&error)
                ));
            }
        }
    }

    if recovered_peer_user_id.is_none()
        && is_new_protocol_ciphertext
        && !difference_user_candidates.is_empty()
    {
        let mut candidates = difference_user_candidates
            .iter()
            .copied()
            .filter(|value| *value > 0 && !excluded_candidates.contains(value))
            .collect::<Vec<_>>();
        candidates.sort_unstable();
        candidates.dedup();
        difference_candidate_count = candidates.len();
        excluded_candidates.extend(candidates.iter().copied());

        if !candidates.is_empty() {
            match ensure_private_runtime_enabled(context.machine.as_ref()).await {
                Ok(()) => {
                    for candidate_user_id in candidates {
                        record_e2ee_probe_attempt(false);
                        match context
                            .machine
                            .e2ee_decrypt(candidate_user_id, ciphertext)
                            .await
                        {
                            Ok(plaintext) => {
                                recovered_peer_user_id = Some(candidate_user_id);
                                record_e2ee_probe_success(false);
                                let plaintext_bytes = plaintext.plaintext().to_vec();
                                content =
                                    String::from_utf8_lossy(plaintext_bytes.as_slice()).to_string();
                                break;
                            }
                            Err(_) => continue,
                        }
                    }
                }
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: e2ee enable check failed while probing difference users chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                }
            }
        }
    }

    if recovered_peer_user_id.is_none() && is_new_protocol_ciphertext {
        if cached_dialog_candidates.is_none() {
            match fetch_dialog_peer_candidates(current_user_id).await {
                Ok(values) => *cached_dialog_candidates = Some(values),
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: fetch dialog peer candidates failed chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                    *cached_dialog_candidates = Some(Vec::new());
                }
            }
        }

        let mut dialog_candidates = cached_dialog_candidates.clone().unwrap_or_default();
        dialog_candidates.retain(|value| *value > 0 && !excluded_candidates.contains(value));
        dialog_candidates.sort_unstable();
        dialog_candidates.dedup();
        dialog_candidate_count = dialog_candidates.len();
        excluded_candidates.extend(dialog_candidates.iter().copied());

        if !dialog_candidates.is_empty() {
            match ensure_private_runtime_enabled(context.machine.as_ref()).await {
                Ok(()) => {
                    for candidate_user_id in dialog_candidates {
                        record_e2ee_probe_attempt(false);
                        match context
                            .machine
                            .e2ee_decrypt(candidate_user_id, ciphertext)
                            .await
                        {
                            Ok(plaintext) => {
                                recovered_peer_user_id = Some(candidate_user_id);
                                record_e2ee_probe_success(false);
                                let plaintext_bytes = plaintext.plaintext().to_vec();
                                content =
                                    String::from_utf8_lossy(plaintext_bytes.as_slice()).to_string();
                                break;
                            }
                            Err(_) => continue,
                        }
                    }
                }
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: e2ee enable check failed while probing dialog candidates chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                }
            }
        }
    }

    if recovered_peer_user_id.is_none() && is_new_protocol_ciphertext {
        if cached_online_candidates.is_none() {
            match fetch_online_peer_candidates(current_user_id).await {
                Ok(values) => *cached_online_candidates = Some(values),
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: fetch online peer candidates failed chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                    *cached_online_candidates = Some(Vec::new());
                }
            }
        }

        let mut online_candidates = cached_online_candidates.clone().unwrap_or_default();
        online_candidates.retain(|value| *value > 0 && !excluded_candidates.contains(value));
        online_candidates.sort_unstable();
        online_candidates.dedup();
        online_candidate_count = online_candidates.len();
        if !online_candidates.is_empty() {
            match ensure_private_runtime_enabled(context.machine.as_ref()).await {
                Ok(()) => {
                    for candidate_user_id in online_candidates {
                        record_e2ee_probe_attempt(true);
                        match context
                            .machine
                            .e2ee_decrypt(candidate_user_id, ciphertext)
                            .await
                        {
                            Ok(plaintext) => {
                                recovered_peer_user_id = Some(candidate_user_id);
                                record_e2ee_probe_success(true);
                                let plaintext_bytes = plaintext.plaintext().to_vec();
                                content =
                                    String::from_utf8_lossy(plaintext_bytes.as_slice()).to_string();
                                break;
                            }
                            Err(_) => continue,
                        }
                    }
                }
                Err(error) => {
                    log_messaging_warn(&format!(
                        "poll_updates: e2ee enable check failed while probing online candidates chat_id={} err={}",
                        chat_id,
                        extract_js_error_message(&error)
                    ));
                }
            }
        }
    }

    if let Some(peer_user_id) = recovered_peer_user_id {
        sender = peer_user_id.to_string();
        register_encrypted_chat_peer_mapping(&[(chat_id, peer_user_id)]);
        log_messaging_step(&format!(
            "poll_updates: recovered encrypted peer mapping chat_id={} peer_user_id={}",
            chat_id, peer_user_id
        ));
    } else {
        let no_candidates = explicit_candidate_count == 0
            && known_candidate_count == 0
            && difference_candidate_count == 0
            && dialog_candidate_count == 0
            && online_candidate_count == 0;
        record_e2ee_mapping_unresolved(no_candidates);
        queue_pending_unresolved_message(PendingEncryptedMessage {
            chat_id,
            date,
            random_id,
            ciphertext: ciphertext.to_vec(),
            service,
        });
        log_messaging_warn(&format!(
            "poll_updates: encrypted chat peer mapping missing chat_id={} explicit_candidates={} known_candidates={} difference_user_candidates={} dialog_candidates={} online_candidates={}",
            chat_id,
            explicit_candidate_count,
            known_candidate_count,
            difference_candidate_count,
            dialog_candidate_count,
            online_candidate_count
        ));
    }

    recovered.push(Message::new(
        message_id,
        content,
        sender,
        current_user_id.to_string(),
        message_timestamp_millis(date),
    ));
}

async fn collect_private_encrypted_messages_from_difference(
    difference: &im_protocol::protocol::UpdatesDifference,
    current_user_id: i64,
    context: &WasmPrivateE2eeUpdatesContext,
) -> Vec<Message> {
    if !context.attached_to_updates {
        return Vec::new();
    }

    let mut recovered = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut cached_dialog_candidates: Option<Vec<i64>> = None;
    let mut cached_online_candidates: Option<Vec<i64>> = None;
    let difference_user_candidates =
        collect_peer_candidates_from_difference_users(difference, current_user_id);

    let pending_messages = take_pending_unresolved_messages();
    if !pending_messages.is_empty() {
        log_messaging_step(&format!(
            "poll_updates: retry pending unresolved encrypted messages count={}",
            pending_messages.len()
        ));
    }
    for pending_message in pending_messages {
        append_encrypted_message_to_recovered(
            &mut recovered,
            &mut seen_ids,
            current_user_id,
            context,
            (
                pending_message.chat_id,
                pending_message.date,
                pending_message.random_id,
                pending_message.ciphertext.as_slice(),
                pending_message.service,
            ),
            difference_user_candidates.as_slice(),
            &mut cached_dialog_candidates,
            &mut cached_online_candidates,
        )
        .await;
    }

    match difference.kind.as_ref() {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            for encrypted in &inner.new_encrypted_messages {
                if let Some(fields) = parse_encrypted_message_fields(encrypted) {
                    append_encrypted_message_to_recovered(
                        &mut recovered,
                        &mut seen_ids,
                        current_user_id,
                        context,
                        fields,
                        difference_user_candidates.as_slice(),
                        &mut cached_dialog_candidates,
                        &mut cached_online_candidates,
                    )
                    .await;
                }
            }
            for update in &inner.other_updates {
                let Some(im_protocol::protocol::uk_update::Kind::UpdateNewEncryptedMessage(value)) =
                    update.kind.as_ref()
                else {
                    continue;
                };
                let Some(encrypted) = value.message.as_ref() else {
                    continue;
                };
                if let Some(fields) = parse_encrypted_message_fields(encrypted) {
                    append_encrypted_message_to_recovered(
                        &mut recovered,
                        &mut seen_ids,
                        current_user_id,
                        context,
                        fields,
                        difference_user_candidates.as_slice(),
                        &mut cached_dialog_candidates,
                        &mut cached_online_candidates,
                    )
                    .await;
                }
            }
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            for encrypted in &inner.new_encrypted_messages {
                if let Some(fields) = parse_encrypted_message_fields(encrypted) {
                    append_encrypted_message_to_recovered(
                        &mut recovered,
                        &mut seen_ids,
                        current_user_id,
                        context,
                        fields,
                        difference_user_candidates.as_slice(),
                        &mut cached_dialog_candidates,
                        &mut cached_online_candidates,
                    )
                    .await;
                }
            }
            for update in &inner.other_updates {
                let Some(im_protocol::protocol::uk_update::Kind::UpdateNewEncryptedMessage(value)) =
                    update.kind.as_ref()
                else {
                    continue;
                };
                let Some(encrypted) = value.message.as_ref() else {
                    continue;
                };
                if let Some(fields) = parse_encrypted_message_fields(encrypted) {
                    append_encrypted_message_to_recovered(
                        &mut recovered,
                        &mut seen_ids,
                        current_user_id,
                        context,
                        fields,
                        difference_user_candidates.as_slice(),
                        &mut cached_dialog_candidates,
                        &mut cached_online_candidates,
                    )
                    .await;
                }
            }
        }
        _ => {}
    }

    recovered
}

fn encrypted_fields_from_difference<'a>(
    difference: &'a im_protocol::protocol::UpdatesDifference,
) -> Vec<(i32, &'a [u8])> {
    let mut fields = Vec::new();
    match difference.kind.as_ref() {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            for encrypted in &inner.new_encrypted_messages {
                if let Some((chat_id, _, _, ciphertext, _)) =
                    parse_encrypted_message_fields(encrypted)
                {
                    fields.push((chat_id, ciphertext));
                }
            }
            for update in &inner.other_updates {
                let Some(im_protocol::protocol::uk_update::Kind::UpdateNewEncryptedMessage(value)) =
                    update.kind.as_ref()
                else {
                    continue;
                };
                let Some(encrypted) = value.message.as_ref() else {
                    continue;
                };
                if let Some((chat_id, _, _, ciphertext, _)) =
                    parse_encrypted_message_fields(encrypted)
                {
                    fields.push((chat_id, ciphertext));
                }
            }
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            for encrypted in &inner.new_encrypted_messages {
                if let Some((chat_id, _, _, ciphertext, _)) =
                    parse_encrypted_message_fields(encrypted)
                {
                    fields.push((chat_id, ciphertext));
                }
            }
            for update in &inner.other_updates {
                let Some(im_protocol::protocol::uk_update::Kind::UpdateNewEncryptedMessage(value)) =
                    update.kind.as_ref()
                else {
                    continue;
                };
                let Some(encrypted) = value.message.as_ref() else {
                    continue;
                };
                if let Some((chat_id, _, _, ciphertext, _)) =
                    parse_encrypted_message_fields(encrypted)
                {
                    fields.push((chat_id, ciphertext));
                }
            }
        }
        _ => {}
    }
    fields
}

async fn preflight_wasm_private_e2ee_difference_failure(
    difference: &im_protocol::protocol::UpdatesDifference,
    current_user_id: i64,
) -> Result<(), JsValue> {
    let encrypted_fields = encrypted_fields_from_difference(difference)
        .into_iter()
        .filter(|(_, ciphertext)| is_new_e2ee_ciphertext(ciphertext))
        .collect::<Vec<_>>();
    if encrypted_fields.is_empty() {
        return Ok(());
    }

    let Some(context) = private_e2ee_updates_context() else {
        record_wasm_e2ee_decrypt_failure_rollback();
        return Err(to_js_sdk_error(
            "CryptographicError",
            "private e2ee runtime not initialized for new encrypted difference",
        ));
    };
    if !context.attached_to_updates {
        record_wasm_e2ee_decrypt_failure_rollback();
        return Err(to_js_sdk_error(
            "CryptographicError",
            "private e2ee runtime not attached for new encrypted difference",
        ));
    }

    let difference_candidates =
        collect_peer_candidates_from_difference_users(difference, current_user_id);
    for (chat_id, ciphertext) in encrypted_fields {
        validate_new_e2ee_ciphertext_shape(chat_id, ciphertext)?;
        let mut candidates = Vec::new();
        if let Some(peer_user_id) = context.encrypted_chat_peers.get(&chat_id).copied() {
            candidates.push(peer_user_id);
        }
        candidates.extend(
            context
                .explicit_chat_peer_candidates
                .get(&chat_id)
                .cloned()
                .unwrap_or_default(),
        );
        candidates.extend(difference_candidates.iter().copied());
        candidates.retain(|value| *value > 0);
        candidates.sort_unstable();
        candidates.dedup();

        if candidates.is_empty() {
            record_wasm_e2ee_decrypt_failure_rollback();
            return Err(to_js_sdk_error(
                "CryptographicError",
                format!("private e2ee peer candidates unavailable for chat_id={chat_id}"),
            ));
        }

        ensure_private_runtime_enabled(context.machine.as_ref())
            .await
            .map_err(|error| {
                record_wasm_e2ee_decrypt_failure_rollback();
                to_js_sdk_error(
                    "CryptographicError",
                    format!(
                        "private e2ee enable check failed for chat_id={}: {}",
                        chat_id,
                        extract_js_error_message(&error)
                    ),
                )
            })?;

        let mut decrypted = false;
        for candidate_user_id in candidates {
            record_e2ee_probe_attempt(false);
            match context
                .machine
                .e2ee_decrypt(candidate_user_id, ciphertext)
                .await
            {
                Ok(_) => {
                    record_e2ee_probe_success(false);
                    decrypted = true;
                    break;
                }
                Err(_) => continue,
            }
        }

        if !decrypted {
            record_wasm_e2ee_decrypt_failure_rollback();
            return Err(to_js_sdk_error(
                "CryptographicError",
                format!("private e2ee decrypt failed for all peer candidates chat_id={chat_id}"),
            ));
        }
    }

    Ok(())
}

async fn collect_private_messages_from_difference(
    difference: &im_protocol::protocol::UpdatesDifference,
    current_user_id: i64,
) -> Vec<Message> {
    let mut recovered = collect_plain_private_messages_from_difference(difference, current_user_id);
    let mappings = collect_encrypted_chat_mappings_from_difference(difference, current_user_id);
    register_encrypted_chat_peer_mapping(mappings.as_slice());

    if let Some(context) = private_e2ee_updates_context() {
        let encrypted = collect_private_encrypted_messages_from_difference(
            difference,
            current_user_id,
            &context,
        )
        .await;
        recovered.extend(encrypted);
    }

    recovered
}

fn notify_message_callback(callback: Option<&js_sys::Function>, messages: &[Message]) {
    let Some(callback) = callback else {
        return;
    };
    for message in messages {
        let Ok(value) = to_js_value(message) else {
            continue;
        };
        let _ = callback.call1(&JsValue::NULL, &value);
    }
}

async fn sync_runtime_updates_difference(
    runtime: &ProtocolClientRuntime,
    app_id: i64,
    protocol_user_id: i64,
    server_url: &str,
    message_callback: Option<&js_sys::Function>,
    update_callback: Option<&js_sys::Function>,
) -> Result<usize, JsValue> {
    let session = AccountSession::from_runtime(protocol_user_id, runtime);
    let mut recovered_count = 0usize;
    const MAX_SYNC_ROUNDS: usize = 8;
    let mut recovered_persistent_state = false;
    restore_private_e2ee_peer_mapping(server_url, app_id, protocol_user_id);

    for _ in 0..MAX_SYNC_ROUNDS {
        let snapshot = runtime.update_state().lock().state();
        let request = legacy_difference_request(snapshot);
        let response = match session.updates_get_difference(request).await {
            Ok(value) => value,
            Err(error)
                if !recovered_persistent_state && is_persistent_timestamp_invalid_error(&error) =>
            {
                recovered_persistent_state = true;
                log_messaging_warn(
                    "updates.getDifference: persistent timestamp invalid, recovering with getState",
                );
                let state_response = session.updates_get_state().await.map_err(map_core_error)?;
                if let Some(state) = state_response.result {
                    runtime.update_state().lock().apply_state(Some(&state));
                    persist_runtime_updates_state(runtime, server_url, app_id, protocol_user_id);
                    continue;
                }
                return Err(to_js_sdk_error(
                    "CoreError",
                    "updates.getState returned empty result after PERSISTENT_TIMESTAMP_INVALID",
                ));
            }
            Err(error) => return Err(map_core_error(error)),
        };
        let Some(difference) = response.result else {
            break;
        };

        preflight_wasm_private_e2ee_difference_failure(&difference, protocol_user_id).await?;

        let recovered_messages =
            collect_private_messages_from_difference(&difference, protocol_user_id).await;
        persist_private_e2ee_peer_mapping(server_url, app_id, protocol_user_id);
        notify_message_callback(message_callback, &recovered_messages);
        let update_payloads = collect_structured_update_payloads(&difference);
        notify_update_callback(update_callback, update_payloads.as_slice());
        recovered_count = recovered_count.saturating_add(recovered_messages.len());

        let outcome = runtime.update_state().lock().apply_difference(&difference);
        persist_runtime_updates_state(runtime, server_url, app_id, protocol_user_id);

        match outcome {
            UpdateApplyOutcome::Applied => break,
            UpdateApplyOutcome::NeedDifference | UpdateApplyOutcome::GapDetected => continue,
            UpdateApplyOutcome::NeedChannelDifference => break,
        }
    }

    Ok(recovered_count)
}

async fn preflight_wasm_private_e2ee_runtime_difference(
    runtime: &ProtocolClientRuntime,
    protocol_user_id: i64,
) -> Result<(), JsValue> {
    let session = AccountSession::from_runtime(protocol_user_id, runtime);
    let snapshot = runtime.update_state().lock().state();
    let request = legacy_difference_request(snapshot);
    let response = session
        .updates_get_difference(request)
        .await
        .map_err(map_core_error)?;
    if let Some(difference) = response.result.as_ref() {
        preflight_wasm_private_e2ee_difference_failure(difference, protocol_user_id).await?;
    }
    Ok(())
}

fn poll_updates_promise(
    message_callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>,
    update_callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>,
) -> Promise {
    let runtime_state = protocol_runtime_state();
    let poll_lock = poll_updates_single_flight_lock();
    wasm_bindgen_futures::future_to_promise(async move {
        let Ok(_poll_guard) = poll_lock.try_lock() else {
            log_messaging_step("poll_updates: skipped due to in-flight request");
            return Ok(JsValue::from_f64(0.0));
        };

        let (runtime, app_id, protocol_user_id, server_url) = {
            let guard = runtime_state.lock().await;
            let Some(runtime_state) = guard.as_ref() else {
                return Ok(JsValue::from_f64(0.0));
            };
            (
                runtime_state.runtime.clone(),
                runtime_state.app_id,
                runtime_state.protocol_user_id,
                runtime_state.server_url.clone(),
            )
        };

        let drained_updates = runtime.drain_received_updates();
        if !drained_updates.is_empty() {
            let mut updates_too_long_count = 0usize;
            let mut update_short_message_count = 0usize;
            let mut update_short_chat_message_count = 0usize;
            let mut update_short_count = 0usize;
            let mut updates_combined_count = 0usize;
            let mut updates_count = 0usize;
            let mut update_short_sent_message_count = 0usize;
            let mut none_count = 0usize;
            for updates in &drained_updates {
                match uk_updates_kind_label(updates) {
                    "updates_too_long" => updates_too_long_count += 1,
                    "update_short_message" => update_short_message_count += 1,
                    "update_short_chat_message" => update_short_chat_message_count += 1,
                    "update_short" => update_short_count += 1,
                    "updates_combined" => updates_combined_count += 1,
                    "updates" => updates_count += 1,
                    "update_short_sent_message" => update_short_sent_message_count += 1,
                    _ => none_count += 1,
                }
            }
            log_messaging_step(&format!(
                "poll_updates: drained_updates={} kinds={{updates_too_long:{}, update_short_message:{}, update_short_chat_message:{}, update_short:{}, updates_combined:{}, updates:{}, update_short_sent_message:{}, none:{}}}",
                drained_updates.len(),
                updates_too_long_count,
                update_short_message_count,
                update_short_chat_message_count,
                update_short_count,
                updates_combined_count,
                updates_count,
                update_short_sent_message_count,
                none_count,
            ));
        }
        let mut live_recovered_messages = Vec::new();
        let mut live_update_payloads = Vec::new();
        for updates in drained_updates {
            let update_kind = uk_updates_kind_label(&updates);
            let private_messages =
                collect_private_messages_from_uk_updates(&updates, protocol_user_id);
            let structured_payloads =
                collect_structured_update_payloads_from_uk_updates(&updates, protocol_user_id);
            log_messaging_step(&format!(
                "poll_updates: extracted kind={} private_messages={} structured_payloads={}",
                update_kind,
                private_messages.len(),
                structured_payloads.len(),
            ));
            live_recovered_messages.extend(private_messages);
            live_update_payloads.extend(structured_payloads);
        }
        let current_message_callback = clone_shared_callback(&message_callback);
        let current_update_callback = clone_shared_callback(&update_callback);
        if !live_recovered_messages.is_empty() {
            notify_message_callback(current_message_callback.as_ref(), &live_recovered_messages);
        }
        if !live_update_payloads.is_empty() {
            notify_update_callback(
                current_update_callback.as_ref(),
                live_update_payloads.as_slice(),
            );
        }
        if !live_recovered_messages.is_empty() || !live_update_payloads.is_empty() {
            log_messaging_step(&format!(
                "poll_updates: drained_live_updates messages={} payloads={}",
                live_recovered_messages.len(),
                live_update_payloads.len()
            ));
        }

        let recovered_from_difference = sync_runtime_updates_difference(
            &runtime,
            app_id,
            protocol_user_id,
            server_url.as_str(),
            current_message_callback.as_ref(),
            current_update_callback.as_ref(),
        )
        .await?;
        let recovered = recovered_from_difference.saturating_add(live_recovered_messages.len());
        if recovered > 0 {
            log_messaging_step(&format!(
                "poll_updates: recovered={} (live={} difference={})",
                recovered,
                live_recovered_messages.len(),
                recovered_from_difference
            ));
            if let Some(callback) = current_update_callback.as_ref() {
                let payload = serde_json::json!({
                    "kind": "sync_completed",
                    "updates_applied": recovered,
                });
                if let Ok(value) = to_js_json_value(&payload) {
                    let _ = callback.call1(&JsValue::NULL, &value);
                }
            }
        }
        Ok(JsValue::from_f64(recovered as f64))
    })
}

async fn bootstrap_runtime_updates_state(
    runtime: &ProtocolClientRuntime,
    app_id: i64,
    protocol_user_id: i64,
    server_url: &str,
) -> Result<(), JsValue> {
    if let Some(persisted) = load_persisted_updates_state(server_url, app_id, protocol_user_id) {
        apply_persisted_state_to_runtime(runtime, &persisted);
        let recovered = sync_runtime_updates_difference(
            runtime,
            app_id,
            protocol_user_id,
            server_url,
            None,
            None,
        )
        .await?;
        log_messaging_step(&format!(
            "updates.bootstrap: restored local state pts={} seq={} recovered={}",
            persisted.pts, persisted.seq, recovered
        ));
        return Ok(());
    }

    // A fresh browser profile has no local message cache. Treating the
    // server's current getState result as local progress would skip all
    // offline messages already waiting in getDifference. Keep the runtime at
    // zero so the first app-facing history read recovers and persists the
    // backlog through sync_runtime_updates_difference.
    log_messaging_step(
        "updates.bootstrap: no persisted local state; starting difference from zero",
    );
    Ok(())
}

fn derive_protocol_user_id_from_uuid(uuid: &Uuid) -> i64 {
    let bytes = uuid.as_bytes();
    if bytes.iter().all(|value| *value == 0) {
        return PROTOCOL_SYSTEM_USER_ID;
    }
    // Keep UUID-derived ids deterministic and JS-safe across backend + wasm.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let max = JS_MAX_SAFE_INTEGER_I64 as u64;
    let mapped = (hash % (max - 1)) + 2;
    mapped as i64
}

fn resolve_protocol_user_id(raw: &str) -> Result<i64, JsValue> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(to_js_sdk_error("InvalidInput", "user_id is required"));
    }
    if let Ok(uuid) = Uuid::parse_str(trimmed) {
        return Ok(derive_protocol_user_id_from_uuid(&uuid));
    }
    let parsed = trimmed
        .parse::<i64>()
        .map_err(|_| to_js_sdk_error("InvalidInput", "invalid user_id"))?;
    if !(1..=JS_MAX_SAFE_INTEGER_I64).contains(&parsed) {
        return Err(to_js_sdk_error("InvalidInput", "invalid user_id"));
    }
    Ok(parsed)
}

fn resolve_protocol_ws_url(raw: &str) -> Result<String, JsValue> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(to_js_sdk_error("InvalidInput", "server_url is required"));
    }
    if let Ok(mut url) = url::Url::parse(trimmed) {
        let scheme = url.scheme().to_string();
        if scheme == "http" || scheme == "https" {
            let target_scheme = if scheme == "http" { "ws" } else { "wss" };
            if url.set_scheme(target_scheme).is_err() {
                return Err(to_js_sdk_error("InvalidInput", "invalid server_url"));
            }
        }
        if url.path().is_empty() || url.path() == "/" {
            url.set_path("/ws/integrated");
        } else if !url.path().ends_with("/ws/integrated") {
            url.set_path("/ws/integrated");
        }
        return Ok(url.to_string());
    }
    Ok(format!("ws://{}/ws/integrated", trimmed))
}

#[derive(Debug, Clone, Deserialize)]
struct PreauthenticatedProtocolSession {
    device_id: i64,
    session_id: i64,
    protocol_user_id: Option<i64>,
    app_id: Option<i64>,
    #[serde(default)]
    wire2_message_envelope_v2: bool,
}

impl PreauthenticatedProtocolSession {
    /// Builds the pinned Wire2 client configuration from the authenticated Web document.
    fn wire2_config(
        &self,
        auth_json: &str,
        now_us: i64,
    ) -> Result<im_protocol::client::WireClientConfig, JsValue> {
        let value: serde_json::Value = serde_json::from_str(auth_json).map_err(|error| {
            to_js_sdk_error("InvalidInput", format!("invalid AUTH_JSON: {error}"))
        })?;
        let settings = mp_sdk_core::wire2_config::Wire2Settings::from_auth_json(&value)
            .map_err(map_core_error)?;
        let mut wire = settings
            .wire_client_config(now_us)
            .map_err(map_core_error)?;
        if self.wire2_message_envelope_v2 {
            use im_protocol::wire2::control::{BASIC_GROUP_DIALOGS_V1, MESSAGE_ENVELOPE_V2};
            wire.capabilities
                .extend([MESSAGE_ENVELOPE_V2.into(), BASIC_GROUP_DIALOGS_V1.into()]);
        }
        Ok(wire)
    }
}

fn parse_preauthenticated_protocol_session(
    access_token: &str,
) -> Result<Option<(String, PreauthenticatedProtocolSession)>, JsValue> {
    let Some(raw_json) = access_token.strip_prefix("AUTH_JSON:") else {
        return Ok(None);
    };
    let auth_json = raw_json.trim();
    if auth_json.is_empty() {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "AUTH_JSON access_token payload cannot be empty",
        ));
    }
    let session: PreauthenticatedProtocolSession =
        serde_json::from_str(auth_json).map_err(|error| {
            to_js_sdk_error(
                "InvalidInput",
                format!("invalid AUTH_JSON access_token payload: {}", error),
            )
        })?;
    if session.device_id <= 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "AUTH_JSON device_id must be positive",
        ));
    }
    if session.session_id <= 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "AUTH_JSON session_id must be positive",
        ));
    }
    if let Some(protocol_user_id) = session.protocol_user_id {
        if protocol_user_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "AUTH_JSON protocol_user_id must be positive",
            ));
        }
    }
    if let Some(app_id) = session.app_id {
        if app_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "AUTH_JSON app_id must be positive",
            ));
        }
    }
    Ok(Some((auth_json.to_string(), session)))
}

/// Message structure for WASM
#[wasm_bindgen]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    id: String,
    content: String,
    sender: String,
    recipient: String,
    timestamp: u64,
    peer_type: Option<String>,
    peer_id: Option<String>,
}

#[wasm_bindgen]
impl Message {
    /// Create a new message
    #[wasm_bindgen(constructor)]
    pub fn new(
        id: String,
        content: String,
        sender: String,
        recipient: String,
        timestamp: u64,
    ) -> Self {
        Self {
            id,
            content,
            sender,
            recipient,
            timestamp,
            peer_type: None,
            peer_id: None,
        }
    }

    /// Get message ID
    #[wasm_bindgen(getter)]
    pub fn id(&self) -> String {
        self.id.clone()
    }

    /// Get message content
    #[wasm_bindgen(getter)]
    pub fn content(&self) -> String {
        self.content.clone()
    }

    /// Get message sender
    #[wasm_bindgen(getter)]
    pub fn sender(&self) -> String {
        self.sender.clone()
    }

    /// Get message recipient
    #[wasm_bindgen(getter)]
    pub fn recipient(&self) -> String {
        self.recipient.clone()
    }

    /// Get message timestamp
    #[wasm_bindgen(getter)]
    pub fn timestamp(&self) -> u64 {
        self.timestamp
    }
}

impl Message {
    fn with_peer(mut self, peer_type: Option<String>, peer_id: Option<String>) -> Self {
        self.peer_type = peer_type;
        self.peer_id = peer_id;
        self
    }
}

fn local_message_peer_type_name(peer_type: i32) -> String {
    match peer_type {
        CORE_PEER_TYPE_USER => "user",
        CORE_PEER_TYPE_CHAT => "chat",
        CORE_PEER_TYPE_CHANNEL => "channel",
        _ => "unknown",
    }
    .to_string()
}

fn local_message_to_wasm_message(message: LocalMessage, current_user_id: i64) -> Message {
    let sender = if message.from_id > 0 {
        message.from_id
    } else if message.is_outgoing {
        current_user_id
    } else {
        message.peer_id
    };
    let recipient = if message.peer_type == CORE_PEER_TYPE_USER {
        if message.is_outgoing {
            message.peer_id
        } else {
            current_user_id
        }
    } else {
        message.peer_id
    };

    Message::new(
        message.message_id.to_string(),
        message.message_text.unwrap_or_default(),
        sender.to_string(),
        recipient.to_string(),
        message_timestamp_millis_i64(message.date),
    )
    .with_peer(
        Some(local_message_peer_type_name(message.peer_type)),
        Some(message.peer_id.to_string()),
    )
}

fn message_timestamp_millis_i64(date_seconds: i64) -> u64 {
    if date_seconds <= 0 {
        0
    } else {
        u64::try_from(date_seconds)
            .unwrap_or(u64::MAX / 1000)
            .saturating_mul(1000)
    }
}

/// Connection State for WASM
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum ConnectionState {
    Connected,
    Disconnected,
    Connecting,
    Reconnecting,
}

/// Storage backend type for local private E2EE runtime.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum E2eePrivateStoreBackendType {
    Memory,
    IndexedDb,
    SqliteWasm,
}

/// Peer type for unified messaging peer references.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PeerType {
    User,
    Chat,
    Channel,
}

/// Unified peer identifier for WASM APIs.
#[wasm_bindgen]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerId {
    peer_type: PeerType,
    id: i64,
    access_hash: i64,
}

#[wasm_bindgen]
impl PeerId {
    #[wasm_bindgen(constructor)]
    pub fn new(peer_type: PeerType, id: i64, access_hash: i64) -> Self {
        Self {
            peer_type,
            id,
            access_hash,
        }
    }

    #[wasm_bindgen(getter)]
    pub fn peer_type(&self) -> PeerType {
        self.peer_type
    }

    #[wasm_bindgen(getter)]
    pub fn id(&self) -> i64 {
        self.id
    }

    #[wasm_bindgen(getter)]
    pub fn access_hash(&self) -> i64 {
        self.access_hash
    }
}

/// Dialog peer type for composite dialog identifiers.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DialogPeerType {
    User,
    Chat,
    Channel,
    SecretChat,
}

/// Composite dialog identifier (`app_id:peer_type:peer_id`).
#[wasm_bindgen]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DialogId {
    app_id: i64,
    peer_type: DialogPeerType,
    peer_id: i64,
}

#[wasm_bindgen]
impl DialogId {
    #[wasm_bindgen(constructor)]
    pub fn new(app_id: i64, peer_type: DialogPeerType, peer_id: i64) -> Self {
        Self {
            app_id,
            peer_type,
            peer_id,
        }
    }

    /// Parse dialog key in format `app_id:peer_type:peer_id`.
    #[wasm_bindgen(js_name = fromKey)]
    pub fn from_key(key: String) -> Result<DialogId, JsValue> {
        let parsed: CoreDialogId = key
            .parse()
            .map_err(|err: String| to_js_sdk_error("InvalidInput", err))?;
        Ok(Self::from_core(parsed))
    }

    #[wasm_bindgen(getter)]
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    #[wasm_bindgen(getter)]
    pub fn peer_type(&self) -> DialogPeerType {
        self.peer_type
    }

    #[wasm_bindgen(getter)]
    pub fn peer_id(&self) -> i64 {
        self.peer_id
    }

    #[wasm_bindgen(js_name = toKey)]
    pub fn to_key(&self) -> String {
        self.to_core().to_key()
    }
}

impl DialogId {
    fn from_core(value: CoreDialogId) -> Self {
        Self {
            app_id: value.app_id,
            peer_type: dialog_peer_type_from_core(value.peer_type),
            peer_id: value.peer_id,
        }
    }

    fn to_core(&self) -> CoreDialogId {
        CoreDialogId::new(
            self.app_id,
            dialog_peer_type_to_core(self.peer_type),
            self.peer_id,
        )
    }
}

fn dialog_peer_type_to_core(value: DialogPeerType) -> CoreDialogPeerType {
    match value {
        DialogPeerType::User => CoreDialogPeerType::User,
        DialogPeerType::Chat => CoreDialogPeerType::Chat,
        DialogPeerType::Channel => CoreDialogPeerType::Channel,
        DialogPeerType::SecretChat => CoreDialogPeerType::SecretChat,
    }
}

fn dialog_peer_type_from_core(value: CoreDialogPeerType) -> DialogPeerType {
    match value {
        CoreDialogPeerType::User => DialogPeerType::User,
        CoreDialogPeerType::Chat => DialogPeerType::Chat,
        CoreDialogPeerType::Channel => DialogPeerType::Channel,
        CoreDialogPeerType::SecretChat => DialogPeerType::SecretChat,
    }
}

fn require_channel_peer(peer: &PeerId, param_name: &str) -> Result<(i64, i64), JsValue> {
    if peer.peer_type != PeerType::Channel {
        return Err(to_js_sdk_error(
            "InvalidInput",
            format!("{} must be a Channel peer", param_name),
        ));
    }
    if peer.id <= 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            format!("{}.id must be positive", param_name),
        ));
    }
    if peer.access_hash == 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            format!("{}.access_hash must be non-zero", param_name),
        ));
    }
    Ok((peer.id, peer.access_hash))
}

fn require_user_peer(peer: &PeerId, param_name: &str) -> Result<(i64, i64), JsValue> {
    if peer.peer_type != PeerType::User {
        return Err(to_js_sdk_error(
            "InvalidInput",
            format!("{} must be a User peer", param_name),
        ));
    }
    if peer.id <= 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            format!("{}.id must be positive", param_name),
        ));
    }
    Ok((peer.id, peer.access_hash))
}

fn normalize_positive_unique_user_ids(
    user_ids: Vec<i64>,
    field_name: &str,
) -> Result<Vec<i64>, JsValue> {
    if user_ids.is_empty() {
        return Err(to_js_sdk_error(
            "InvalidInput",
            format!("{field_name} must not be empty"),
        ));
    }
    let mut deduped = std::collections::BTreeSet::new();
    for user_id in user_ids {
        if user_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                format!("{field_name} must contain positive integers"),
            ));
        }
        deduped.insert(user_id);
    }
    Ok(deduped.into_iter().collect())
}

fn normalize_chatlist_filter_id(filter_id: i32) -> Result<i32, JsValue> {
    if filter_id <= 0 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "chatlist filter_id must be positive",
        ));
    }
    Ok(filter_id)
}

fn require_chat_or_channel_peer(peer: &PeerId, param_name: &str) -> Result<(), JsValue> {
    match peer.peer_type {
        PeerType::Chat => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.id must be positive", param_name),
                ));
            }
            Ok(())
        }
        PeerType::Channel => {
            require_channel_peer(peer, param_name)?;
            Ok(())
        }
        PeerType::User => Err(to_js_sdk_error(
            "FeatureNotSupported",
            "user peer is not supported in protocol-style peer messaging APIs",
        )),
    }
}

fn to_core_saved_dialog_peer(peer: &PeerId) -> Result<CorePeerId, JsValue> {
    match peer.peer_type {
        PeerType::User => Err(to_js_sdk_error(
            "FeatureNotSupported",
            "user peer is not supported for saved dialog pin operations",
        )),
        PeerType::Chat => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "chat peer.id must be positive",
                ));
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Chat,
                id: peer.id,
                access_hash: 0,
            })
        }
        PeerType::Channel => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "channel peer.id must be positive",
                ));
            }
            if peer.access_hash == 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "channel peer.access_hash must be non-zero",
                ));
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Channel,
                id: peer.id,
                access_hash: peer.access_hash,
            })
        }
    }
}

fn to_core_dialog_filter_peer(peer: &PeerId) -> Result<CorePeerId, JsValue> {
    match peer.peer_type {
        PeerType::User => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "user peer.id must be positive",
                ));
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::User,
                id: peer.id,
                access_hash: peer.access_hash,
            })
        }
        PeerType::Chat => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "chat peer.id must be positive",
                ));
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Chat,
                id: peer.id,
                access_hash: 0,
            })
        }
        PeerType::Channel => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "channel peer.id must be positive",
                ));
            }
            if peer.access_hash == 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "channel peer.access_hash must be non-zero",
                ));
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Channel,
                id: peer.id,
                access_hash: peer.access_hash,
            })
        }
    }
}

fn to_protocol_chat_or_channel_input_peer(
    peer: &PeerId,
    param_name: &str,
) -> Result<InputPeer, JsValue> {
    match peer.peer_type {
        PeerType::Chat => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.id must be positive", param_name),
                ));
            }
            Ok(InputPeer {
                kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                    chat_id: peer.id,
                    app_id: None,
                })),
            })
        }
        PeerType::Channel => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.id must be positive", param_name),
                ));
            }
            if peer.access_hash == 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.access_hash must be non-zero", param_name),
                ));
            }
            Ok(InputPeer {
                kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                    channel_id: peer.id,
                    access_hash: peer.access_hash,
                    app_id: None,
                })),
            })
        }
        PeerType::User => Err(to_js_sdk_error(
            "FeatureNotSupported",
            format!("{} must be a chat/channel peer", param_name),
        )),
    }
}

fn to_protocol_user_input_peer(user_id: i64, access_hash: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
            user_id,
            access_hash,
            app_id: None,
        })),
    }
}

fn to_protocol_account_input_peer(peer: &PeerId, param_name: &str) -> Result<InputPeer, JsValue> {
    match peer.peer_type {
        PeerType::User => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.id must be positive", param_name),
                ));
            }
            if peer.access_hash < 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.access_hash cannot be negative", param_name),
                ));
            }
            Ok(to_protocol_user_input_peer(peer.id, peer.access_hash))
        }
        PeerType::Chat => to_protocol_chat_or_channel_input_peer(peer, param_name),
        PeerType::Channel => {
            if peer.id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.id must be positive", param_name),
                ));
            }
            if peer.access_hash < 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("{}.access_hash cannot be negative", param_name),
                ));
            }
            Ok(InputPeer {
                kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                    channel_id: peer.id,
                    access_hash: peer.access_hash,
                    app_id: None,
                })),
            })
        }
    }
}

fn to_protocol_input_dialog_peer(
    peer: &PeerId,
    param_name: &str,
) -> Result<InputDialogPeer, JsValue> {
    let input_peer = to_protocol_chat_or_channel_input_peer(peer, param_name)?;
    Ok(InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(input_peer),
            },
        )),
    })
}

#[derive(Debug, Clone, Serialize)]
struct FeedCompatUsageStats {
    send_feed_media_compat_calls: u32,
    forward_messages_from_channel_compat_calls: u32,
    total_compat_calls: u32,
}

#[derive(Debug, Clone, Serialize)]
struct ContactsStatusesPayload {
    result: Vec<ContactStatusSummary>,
}

#[derive(Debug, Clone, Serialize)]
struct ContactStatusSummary {
    user_id: i64,
    status: String,
}

#[derive(Debug, Clone, Serialize)]
struct RawDialogsSummary {
    chat_count: usize,
    count: i32,
    dialog_count: usize,
    kind: String,
    message_count: usize,
    user_count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct RawDialogTopMessageEntry {
    date: i32,
    from_user_id: Option<String>,
    id: i32,
    payload: String,
}

#[derive(Debug, Clone, Serialize)]
struct RawDialogDetailsEntry {
    folder_id: Option<i32>,
    peer_id: String,
    peer_type: String,
    pinned: bool,
    top_message: Option<RawDialogTopMessageEntry>,
    top_message_id: i32,
    unread_count: i32,
    unread_mark: bool,
    unread_mentions_count: i32,
    unread_reactions_count: i32,
}

#[derive(Debug, Clone, Serialize)]
struct RawDialogUserEntry {
    first_name: Option<String>,
    last_name: Option<String>,
    user_id: String,
    username: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RawDialogChatEntry {
    peer_id: String,
    peer_type: String,
    title: Option<String>,
    username: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RawDialogsDetailsPayload {
    chats: Vec<RawDialogChatEntry>,
    count: i32,
    dialogs: Vec<RawDialogDetailsEntry>,
    kind: String,
    users: Vec<RawDialogUserEntry>,
}

#[derive(Debug, Clone, Serialize)]
struct RawMessagesSummary {
    chat_count: usize,
    count: i32,
    kind: String,
    message_count: usize,
    topic_count: usize,
    user_count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct RawChatsSummary {
    chat_count: usize,
    count: i32,
    kind: String,
}

#[derive(Debug, Clone, Serialize)]
struct RawFullChatSummary {
    chat_count: usize,
    has_full_chat: bool,
    kind: String,
    user_count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct RawWebPageSummary {
    author: Option<String>,
    canonical_url: Option<String>,
    content_type: Option<String>,
    description: Option<String>,
    domain: Option<String>,
    has_result: bool,
    image_url: Option<String>,
    published_at: Option<String>,
    site_name: Option<String>,
    title: Option<String>,
    url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RawOnlinesSummary {
    has_result: bool,
    onlines: i32,
}

#[derive(Debug, Clone, Serialize)]
struct RawEmojiUrlSummary {
    has_result: bool,
    url: String,
}

#[derive(Debug, Clone, Serialize)]
struct RawPeerSettingsSummary {
    add_contact: bool,
    autoarchived: bool,
    block_contact: bool,
    business_bot_can_reply: bool,
    business_bot_paused: bool,
    has_result: bool,
    invite_members: bool,
    need_contacts_exception: bool,
    related_chats_count: i32,
    related_users_count: i32,
    report_spam: bool,
    request_chat_broadcast: bool,
    share_contact: bool,
}

#[derive(Debug, Clone, Serialize)]
struct RawPeerDialogsSummary {
    chat_count: usize,
    dialog_count: usize,
    kind: String,
    message_count: usize,
    user_count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct RawAffectedHistorySummary {
    kind: String,
    offset: i32,
    pts: i32,
    pts_count: i32,
}

#[derive(Debug, Clone, Serialize)]
struct ContactsListPayload {
    contacts: Vec<ContactListEntry>,
    not_modified: bool,
    saved_count: i32,
    user_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
struct ContactListEntry {
    mutual: bool,
    user_id: i64,
}

#[derive(Debug, Clone, Serialize)]
struct ImportContactsPayload {
    imported_user_ids: Vec<i64>,
    retry_contacts: Vec<i64>,
    user_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
struct DeleteContactsPayload {
    success: bool,
}

#[derive(Debug, Clone, Serialize)]
struct BlockedContactsPayload {
    count: i32,
    user_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
struct ContactsSearchPayload {
    users: Vec<ContactsSearchUserEntry>,
    results: Vec<i64>,
    my_results: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
struct ContactsSearchUserEntry {
    user_id: i64,
    username: Option<String>,
    first_name: Option<String>,
    last_name: Option<String>,
    phone: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct FullUserPayload {
    about: Option<String>,
    blocked: bool,
    common_chats_count: i32,
    user_id: i64,
    user_ids: Vec<i64>,
}

const JS_MAX_SAFE_INTEGER_I64: i64 = 9_007_199_254_740_991;

fn to_js_safe_positive_user_id(value: i64) -> Option<i64> {
    if (1..=JS_MAX_SAFE_INTEGER_I64).contains(&value) {
        Some(value)
    } else {
        None
    }
}

fn to_positive_user_id(value: i64) -> Option<i64> {
    if value > 0 {
        Some(value)
    } else {
        None
    }
}

fn extract_raw_user_id_from_user(user_value: &User) -> Option<i64> {
    match user_value.kind.as_ref()? {
        user::Kind::UserEmpty(inner) => Some(inner.id),
        user::Kind::User(inner) => Some(inner.id),
    }
}

fn extract_raw_user_id_from_peer(peer_value: &im_protocol::protocol::Peer) -> Option<i64> {
    match peer_value.kind.as_ref()? {
        peer::Kind::PeerUser(inner) => Some(inner.user_id),
        peer::Kind::PeerExtendedUser(inner) => inner.user_id.parse::<i64>().ok(),
        _ => None,
    }
}

fn positive_i64_to_string(value: i64) -> Option<String> {
    if value > 0 {
        Some(value.to_string())
    } else {
        None
    }
}

fn extract_dialog_peer_type_and_id(
    peer_value: &im_protocol::protocol::Peer,
) -> Option<(String, String)> {
    match peer_value.kind.as_ref()? {
        peer::Kind::PeerUser(inner) => {
            Some(("user".to_string(), positive_i64_to_string(inner.user_id)?))
        }
        peer::Kind::PeerExtendedUser(inner) => {
            let parsed = inner.user_id.parse::<i64>().ok()?;
            Some(("user".to_string(), positive_i64_to_string(parsed)?))
        }
        peer::Kind::PeerChat(inner) => {
            Some(("chat".to_string(), positive_i64_to_string(inner.chat_id)?))
        }
        peer::Kind::PeerChannel(inner) => Some((
            "channel".to_string(),
            positive_i64_to_string(inner.channel_id)?,
        )),
        peer::Kind::PeerExtendedChannel(inner) => {
            let parsed = inner.channel_id.parse::<i64>().ok()?;
            Some(("channel".to_string(), positive_i64_to_string(parsed)?))
        }
        _ => None,
    }
}

fn extract_dialog_top_message_entry(
    message_value: &im_protocol::protocol::UkMessage,
) -> Option<(String, String, RawDialogTopMessageEntry)> {
    match message_value.kind.as_ref()? {
        im_protocol::protocol::uk_message::Kind::MessageZymix(inner) => {
            let (peer_type, peer_id) = extract_dialog_peer_type_and_id(inner.peer_id.as_ref()?)?;
            let from_user_id = inner
                .from_id
                .as_ref()
                .and_then(extract_raw_user_id_from_peer)
                .and_then(positive_i64_to_string);
            Some((
                peer_type,
                peer_id,
                RawDialogTopMessageEntry {
                    date: inner.date,
                    from_user_id,
                    id: inner.id,
                    payload: inner.payload.clone(),
                },
            ))
        }
        im_protocol::protocol::uk_message::Kind::Message(inner) => {
            let (peer_type, peer_id) = extract_dialog_peer_type_and_id(inner.peer_id.as_ref()?)?;
            let from_user_id = inner
                .from_id
                .as_ref()
                .and_then(extract_raw_user_id_from_peer)
                .and_then(positive_i64_to_string);
            Some((
                peer_type,
                peer_id,
                RawDialogTopMessageEntry {
                    date: inner.date,
                    from_user_id,
                    id: inner.id,
                    payload: inner.message.clone(),
                },
            ))
        }
        _ => None,
    }
}

fn sample_user_ids(values: &[i64], limit: usize) -> Vec<i64> {
    values.iter().take(limit).copied().collect()
}

fn count_js_unsafe_positive_user_ids(values: &[i64]) -> usize {
    values
        .iter()
        .filter(|value| to_js_safe_positive_user_id(**value).is_none())
        .count()
}

fn extract_user_id_from_user(user_value: &User) -> Option<i64> {
    extract_raw_user_id_from_user(user_value).and_then(to_js_safe_positive_user_id)
}

fn extract_user_id_from_peer(peer_value: &im_protocol::protocol::Peer) -> Option<i64> {
    extract_raw_user_id_from_peer(peer_value).and_then(to_js_safe_positive_user_id)
}

fn build_contacts_search_user_entry(user_value: &User) -> Option<ContactsSearchUserEntry> {
    match user_value.kind.as_ref()? {
        user::Kind::UserEmpty(inner) => Some(ContactsSearchUserEntry {
            user_id: to_positive_user_id(inner.id)?,
            username: None,
            first_name: None,
            last_name: None,
            phone: None,
        }),
        user::Kind::User(inner) => Some(ContactsSearchUserEntry {
            user_id: to_positive_user_id(inner.id)?,
            username: inner.username.clone(),
            first_name: inner.first_name.clone(),
            last_name: inner.last_name.clone(),
            phone: inner.phone.clone(),
        }),
    }
}

fn message_timestamp_millis(date_seconds: i32) -> u64 {
    let seconds = i64::from(date_seconds);
    if seconds <= 0 {
        return 0;
    }
    (seconds as u64).saturating_mul(1_000)
}

fn parse_uk_message_for_private_chat(
    message_value: &im_protocol::protocol::UkMessage,
    current_user_id: i64,
) -> Option<Message> {
    match message_value.kind.as_ref()? {
        im_protocol::protocol::uk_message::Kind::Message(inner) => {
            let (peer_type, peer_id) = inner
                .peer_id
                .as_ref()
                .and_then(extract_dialog_peer_type_and_id)?;
            let peer_numeric_id = peer_id.parse::<i64>().ok()?;
            let sender_user_id = inner
                .from_id
                .as_ref()
                .and_then(extract_raw_user_id_from_peer)
                .or_else(|| {
                    if inner.out.unwrap_or(false) {
                        Some(current_user_id)
                    } else {
                        None
                    }
                })?;
            let recipient_user_id = if peer_type == "user" {
                if sender_user_id == peer_numeric_id {
                    current_user_id
                } else {
                    peer_numeric_id
                }
            } else {
                peer_numeric_id
            };
            Some(
                Message::new(
                    inner.id.to_string(),
                    inner.message.clone(),
                    sender_user_id.to_string(),
                    recipient_user_id.to_string(),
                    message_timestamp_millis(inner.date),
                )
                .with_peer(Some(peer_type), Some(peer_id)),
            )
        }
        im_protocol::protocol::uk_message::Kind::MessageZymix(inner) => {
            let (peer_type, peer_id) = inner
                .peer_id
                .as_ref()
                .and_then(extract_dialog_peer_type_and_id)?;
            let peer_numeric_id = peer_id.parse::<i64>().ok()?;
            let sender_user_id = inner
                .from_id
                .as_ref()
                .and_then(extract_raw_user_id_from_peer)
                .unwrap_or(current_user_id);
            let recipient_user_id = if peer_type == "user" {
                if sender_user_id == peer_numeric_id {
                    current_user_id
                } else {
                    peer_numeric_id
                }
            } else {
                peer_numeric_id
            };
            Some(
                Message::new(
                    inner.id.to_string(),
                    inner.payload.clone(),
                    sender_user_id.to_string(),
                    recipient_user_id.to_string(),
                    message_timestamp_millis(inner.date),
                )
                .with_peer(Some(peer_type), Some(peer_id)),
            )
        }
        im_protocol::protocol::uk_message::Kind::MessageService(inner) => {
            let (peer_type, peer_id) = inner
                .peer_id
                .as_ref()
                .and_then(extract_dialog_peer_type_and_id)?;
            let peer_numeric_id = peer_id.parse::<i64>().ok()?;
            let sender_user_id = inner
                .from_id
                .as_ref()
                .and_then(extract_raw_user_id_from_peer)
                .unwrap_or(current_user_id);
            let recipient_user_id = if peer_type == "user" {
                if sender_user_id == peer_numeric_id {
                    current_user_id
                } else {
                    peer_numeric_id
                }
            } else {
                peer_numeric_id
            };
            Some(
                Message::new(
                    inner.id.to_string(),
                    "[service]".to_string(),
                    sender_user_id.to_string(),
                    recipient_user_id.to_string(),
                    message_timestamp_millis(inner.date),
                )
                .with_peer(Some(peer_type), Some(peer_id)),
            )
        }
        im_protocol::protocol::uk_message::Kind::MessageEmpty(_) => None,
    }
}

fn collect_private_history_messages(
    response: im_protocol::protocol::MessagesGetHistoryResponse,
    current_user_id: i64,
) -> Vec<Message> {
    let Some(messages_result) = response.result else {
        return Vec::new();
    };
    let Some(kind) = messages_result.kind else {
        return Vec::new();
    };
    let source_messages = match kind {
        im_protocol::protocol::messages_messages::Kind::MessagesMessages(inner) => inner.messages,
        im_protocol::protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => {
            inner.messages
        }
        im_protocol::protocol::messages_messages::Kind::MessagesChannelMessages(inner) => {
            inner.messages
        }
        im_protocol::protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => {
            Vec::new()
        }
    };
    source_messages
        .iter()
        .filter_map(|message| parse_uk_message_for_private_chat(message, current_user_id))
        .collect()
}

fn collect_private_messages_from_uk_updates(
    updates: &im_protocol::protocol::UkUpdates,
    current_user_id: i64,
) -> Vec<Message> {
    match updates.kind.as_ref() {
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortMessage(inner)) => {
            let outgoing = inner.out.unwrap_or(false);
            let sender = if outgoing {
                current_user_id
            } else {
                i64::from(inner.user_id)
            };
            let recipient = if outgoing {
                i64::from(inner.user_id)
            } else {
                current_user_id
            };
            vec![Message::new(
                inner.id.to_string(),
                inner.message.clone(),
                sender.to_string(),
                recipient.to_string(),
                message_timestamp_millis(inner.date),
            )
            .with_peer(Some("user".to_string()), Some(inner.user_id.to_string()))]
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShortChatMessage(inner)) => {
            vec![Message::new(
                inner.id.to_string(),
                inner.message.clone(),
                inner.from_id.to_string(),
                inner.chat_id.to_string(),
                message_timestamp_millis(inner.date),
            )
            .with_peer(Some("chat".to_string()), Some(inner.chat_id.to_string()))]
        }
        Some(im_protocol::protocol::uk_updates::Kind::UpdateShort(inner)) => inner
            .update
            .as_ref()
            .and_then(|update| parse_private_message_from_update(update, current_user_id))
            .into_iter()
            .collect(),
        Some(im_protocol::protocol::uk_updates::Kind::Updates(inner)) => inner
            .updates
            .iter()
            .filter_map(|update| parse_private_message_from_update(update, current_user_id))
            .collect(),
        Some(im_protocol::protocol::uk_updates::Kind::UpdatesCombined(inner)) => inner
            .updates
            .iter()
            .filter_map(|update| parse_private_message_from_update(update, current_user_id))
            .collect(),
        _ => Vec::new(),
    }
}

fn extract_message_id_from_update(update: &im_protocol::protocol::UkUpdate) -> Option<i64> {
    match update.kind.as_ref()? {
        im_protocol::protocol::uk_update::Kind::UpdateNewMessage(inner) => {
            match inner.message.as_ref()?.kind.as_ref()? {
                im_protocol::protocol::uk_message::Kind::Message(message) => {
                    Some(i64::from(message.id))
                }
                im_protocol::protocol::uk_message::Kind::MessageService(message) => {
                    Some(i64::from(message.id))
                }
                im_protocol::protocol::uk_message::Kind::MessageZymix(message) => {
                    Some(i64::from(message.id))
                }
                im_protocol::protocol::uk_message::Kind::MessageEmpty(message) => {
                    Some(i64::from(message.id))
                }
            }
        }
        im_protocol::protocol::uk_update::Kind::UpdateNewChannelMessage(inner) => {
            match inner.message.as_ref()?.kind.as_ref()? {
                im_protocol::protocol::uk_message::Kind::Message(message) => {
                    Some(i64::from(message.id))
                }
                im_protocol::protocol::uk_message::Kind::MessageService(message) => {
                    Some(i64::from(message.id))
                }
                im_protocol::protocol::uk_message::Kind::MessageZymix(message) => {
                    Some(i64::from(message.id))
                }
                im_protocol::protocol::uk_message::Kind::MessageEmpty(message) => {
                    Some(i64::from(message.id))
                }
            }
        }
        _ => None,
    }
}

fn extract_message_id_from_updates(updates: &im_protocol::protocol::UkUpdates) -> Option<i64> {
    match updates.kind.as_ref()? {
        im_protocol::protocol::uk_updates::Kind::UpdateShortSentMessage(inner) => {
            Some(i64::from(inner.id))
        }
        im_protocol::protocol::uk_updates::Kind::UpdateShortMessage(inner) => {
            Some(i64::from(inner.id))
        }
        im_protocol::protocol::uk_updates::Kind::UpdateShortChatMessage(inner) => {
            Some(i64::from(inner.id))
        }
        im_protocol::protocol::uk_updates::Kind::UpdateShort(inner) => {
            extract_message_id_from_update(inner.update.as_ref()?)
        }
        im_protocol::protocol::uk_updates::Kind::UpdatesCombined(inner) => inner
            .updates
            .iter()
            .find_map(extract_message_id_from_update),
        im_protocol::protocol::uk_updates::Kind::Updates(inner) => inner
            .updates
            .iter()
            .find_map(extract_message_id_from_update),
        im_protocol::protocol::uk_updates::Kind::UpdatesTooLong(_) => None,
    }
}

static FEED_COMPAT_SEND_MEDIA_CALLS: AtomicU32 = AtomicU32::new(0);
static FEED_COMPAT_FORWARD_CALLS: AtomicU32 = AtomicU32::new(0);
