//! Minimal C ABI used by the hand-maintained Dart FFI bindings.
//!
//! The primary cross-language surface is UniFFI. The Flutter/Dart package also
//! has a small manual `dart:ffi` layer, so these exports keep that layer
//! loadable without compiling the older drifted `c_ffi.rs` module.

mod im_platform;

use crate::auth::AuthManager;
use crate::error::{
    clear_last_error_detail, last_error_detail, set_last_error_detail, FfiResult, SdkError,
};
use crate::file::{FileClient, FileManager};
use crate::helpers::{
    E2eePrivateStoreBackendType, FileSendRecord, FileTransferKind, FileTransferStatus,
    FileTransferTask, SdkClient, SdkConfig, SdkUpdateEvent, SdkUpdateListener,
};
use crate::helpers::{PeerId as FfiPeerId, PeerType as FfiPeerType};
use crate::im_client::{ImClient, ImPushTokenProvider};
use crate::messaging::{Message, MessagingClient};
use std::cell::RefCell;
use std::ffi::{c_void, CStr, CString};
use std::future::Future;
use std::os::raw::c_char;
use std::ptr;
use std::slice;
use std::sync::Arc;
use zeroize::Zeroizing;

type DartUpdateCallback =
    unsafe extern "C" fn(context: *mut c_void, kind: *mut c_char, payload_json: *mut c_char);

const SDK_ERROR_NONE: i32 = 0;
const SDK_ERROR_NETWORK: i32 = 1;
const SDK_ERROR_AUTHENTICATION: i32 = 2;
const SDK_ERROR_FILE_OPERATION: i32 = 3;
const SDK_ERROR_INVALID_INPUT: i32 = 4;
const SDK_ERROR_OPERATION_CANCELLED: i32 = 5;
const SDK_ERROR_STORAGE: i32 = 6;
const SDK_ERROR_UNKNOWN: i32 = 7;
const SDK_ERROR_FEATURE_NOT_SUPPORTED: i32 = 8;
const SDK_ERROR_API: i32 = 9;

thread_local! {
    static LAST_ERROR_MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
}

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

unsafe fn cstr_to_string(ptr: *const c_char) -> Result<String, i32> {
    if ptr.is_null() {
        return Err(SDK_ERROR_INVALID_INPUT);
    }

    CStr::from_ptr(ptr)
        .to_str()
        .map(|value| value.to_owned())
        .map_err(|_| SDK_ERROR_INVALID_INPUT)
}

unsafe fn cstr_to_optional_string(ptr: *const c_char) -> Result<Option<String>, i32> {
    if ptr.is_null() {
        return Ok(None);
    }

    cstr_to_string(ptr).map(Some)
}

/// Copies an input buffer before returning to the caller.
unsafe fn copy_input_bytes(data: *const u8, len: usize) -> Result<Vec<u8>, i32> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if data.is_null() || len > isize::MAX as usize {
        return Err(SDK_ERROR_INVALID_INPUT);
    }
    Ok(slice::from_raw_parts(data, len).to_vec())
}

fn write_c_string(value: String, out: *mut *mut c_char) -> i32 {
    if out.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }

    match CString::new(value) {
        Ok(value) => unsafe {
            *out = value.into_raw();
            SDK_ERROR_NONE
        },
        Err(_) => SDK_ERROR_INVALID_INPUT,
    }
}

fn clear_last_error() {
    clear_last_error_detail();
    LAST_ERROR_MESSAGE.with(|message| {
        *message.borrow_mut() = None;
    });
}

fn set_last_error(error: &SdkError) {
    let detail = last_error_detail().unwrap_or_else(|| error.to_string());
    LAST_ERROR_MESSAGE.with(|message| {
        *message.borrow_mut() = Some(detail);
    });
}
// Only the P2P C ABI uses this helper today (feature `p2p`, off by default).
#[cfg_attr(not(feature = "p2p"), allow(dead_code))]
fn set_last_error_message(message: impl Into<String>) {
    let message = message.into();
    set_last_error_detail(message.clone());
    LAST_ERROR_MESSAGE.with(|last_error| {
        *last_error.borrow_mut() = Some(message);
    });
}

fn map_error(error: SdkError) -> i32 {
    set_last_error(&error);
    match error {
        SdkError::NetworkError
        | SdkError::NetworkConnectivityError
        | SdkError::CertificateError
        | SdkError::Timeout
        | SdkError::ServiceUnavailable
        | SdkError::MaintenanceMode
        | SdkError::RateLimitExceeded => SDK_ERROR_NETWORK,
        SdkError::AuthenticationError | SdkError::PermissionDenied => SDK_ERROR_AUTHENTICATION,
        SdkError::FileOperationError | SdkError::QuotaExceeded => SDK_ERROR_FILE_OPERATION,
        SdkError::InvalidInput
        | SdkError::ConfigurationError
        | SdkError::SerializationError
        | SdkError::VersionMismatch => SDK_ERROR_INVALID_INPUT,
        SdkError::OperationCancelled | SdkError::NotInitialized => SDK_ERROR_OPERATION_CANCELLED,
        SdkError::StorageError | SdkError::DatabaseError | SdkError::Internal => SDK_ERROR_STORAGE,
        SdkError::FeatureNotSupported => SDK_ERROR_FEATURE_NOT_SUPPORTED,
        SdkError::ApiError | SdkError::ApiError501 => SDK_ERROR_API,
        _ => SDK_ERROR_UNKNOWN,
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_last_error_message() -> *mut c_char {
    LAST_ERROR_MESSAGE
        .with(|message| message.borrow().clone())
        .and_then(|message| CString::new(message).ok())
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

/// Captures diagnostics from the poll that completes an accepted native call.
async fn capture_async_result<T>(
    operation: impl Future<Output = FfiResult<T>>,
) -> (FfiResult<T>, Option<String>) {
    futures::pin_mut!(operation);
    futures::future::poll_fn(|context| {
        clear_last_error_detail();
        operation.as_mut().poll(context).map(|result| {
            let detail = result.as_ref().err().and_then(|_| last_error_detail());
            clear_last_error_detail();
            (result, detail)
        })
    })
    .await
}

/// Transfers an owned IM handle or an owned error string to the requesting isolate.
type ImOpenCallback = unsafe extern "C" fn(code: i32, client: *mut ImClient, error: *mut c_char);

/// Reports one accepted open using the callback's handle and string ownership rules.
unsafe fn complete_im_open(
    callback: ImOpenCallback,
    result: FfiResult<ImClient>,
    detail: Option<String>,
) {
    match result {
        Ok(client) => callback(
            SDK_ERROR_NONE,
            Arc::into_raw(Arc::new(client)).cast_mut(),
            ptr::null_mut(),
        ),
        Err(error) => {
            let detail = detail.unwrap_or_else(|| error.to_string());
            let message = CString::new(detail).map_or(ptr::null_mut(), CString::into_raw);
            let code = map_error(error);
            clear_last_error();
            callback(code, ptr::null_mut(), message);
        }
    }
}

/// Accepts copied credentials, then reports the connection to the requesting isolate.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_new_async(
    app_id: i64,
    server_url: *const c_char,
    credentials_json: *const c_char,
    callback: Option<ImOpenCallback>,
) -> i32 {
    clear_last_error();
    let Some(callback) = callback else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let server_url = match cstr_to_string(server_url) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let credentials_json = match cstr_to_string(credentials_json).map(Zeroizing::new) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let client = match ImClient::new_instance() {
        Ok(client) => client,
        Err(error) => return map_error(error),
    };
    let owner = client.runtime().clone();
    client.executor().clone().spawn(async move {
        let _owner = owner;
        let (result, detail) = capture_async_result(client.open_wire2_on_runtime(
            app_id,
            server_url,
            credentials_json,
        ))
        .await;
        complete_im_open(callback, result, detail);
    });
    SDK_ERROR_NONE
}

/// Release the single owned handle created by the native IM constructor.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_free(client: *mut ImClient) {
    if !client.is_null() {
        drop(Arc::from_raw(client));
    }
}

/// Completes an accepted async IM request exactly once and transfers ownership of its payload.
type ImOutboxCallback = unsafe extern "C" fn(code: i32, payload: *mut c_char);

/// Schedules the action off the Dart isolate and retains the opaque native handle until completion.
unsafe fn start_im_action<F>(
    client: *const ImClient,
    callback: Option<ImOutboxCallback>,
    action: impl FnOnce(Arc<ImClient>) -> F + Send + 'static,
) -> i32
where
    F: std::future::Future<Output = crate::error::FfiResult<Option<String>>> + Send + 'static,
{
    clear_last_error();
    let Some(callback) = callback.filter(|_| !client.is_null()) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    Arc::increment_strong_count(client);
    let client = Arc::from_raw(client);
    let executor = client.executor().clone();
    executor.spawn(async move {
        let (result, detail) = capture_async_result(action(client.clone())).await;
        let (code, payload) = match result {
            Ok(payload) => (SDK_ERROR_NONE, payload),
            Err(SdkError::AlreadyExists) => (
                SDK_ERROR_API,
                Some("API error: 409 - an IM value with this identity already exists".into()),
            ),
            Err(error) => {
                let detail = detail.unwrap_or_else(|| error.to_string());
                clear_last_error();
                let code = map_error(error);
                clear_last_error();
                (code, Some(detail))
            }
        };
        let payload = payload
            .and_then(|text| CString::new(text).ok())
            .map_or(ptr::null_mut(), CString::into_raw);
        callback(code, payload);
    });
    SDK_ERROR_NONE
}

/// Opens durable storage for the authenticated native IM account.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_configure_outbox(
    client: *const ImClient,
    storage_root: *const c_char,
    callback: Option<ImOutboxCallback>,
) -> i32 {
    clear_last_error();
    let storage_root = match cstr_to_string(storage_root) {
        Ok(value) => value,
        Err(code) => return code,
    };
    start_im_action(client, callback, |client| async move {
        client.configure_outbox(storage_root).await.map(|()| None)
    })
}

/// Copies a PLAIN submission and reports after its local SQLite commit.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_send(
    client: *const ImClient,
    conversation: *const c_char,
    client_message_id: *const c_char,
    text: *const c_char,
    callback: Option<ImOutboxCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(conversation), Ok(id), Ok(text)) = (
        cstr_to_string(conversation),
        cstr_to_string(client_message_id),
        cstr_to_string(text),
    ) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_im_action(client, callback, |client| async move {
        client.send(conversation, id, text).await.map(|()| None)
    })
}

/// Returns the matching JSON receipt, or a null payload for an unknown client ID.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_send_status(
    client: *const ImClient,
    client_message_id: *const c_char,
    callback: Option<ImOutboxCallback>,
) -> i32 {
    clear_last_error();
    let client_message_id = match cstr_to_string(client_message_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    start_im_action(client, callback, |client| async move {
        client
            .send_status(client_message_id)
            .await?
            .map(|status| serde_json::to_string(&status).map_err(|_| SdkError::SerializationError))
            .transpose()
    })
}

/// Closes the socket while retaining the authenticated offline queue in the handle.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_disconnect(
    client: *const ImClient,
    callback: Option<ImOutboxCallback>,
) -> i32 {
    start_im_action(client, callback, |client| async move {
        client.disconnect().await.map(|()| None)
    })
}

/// Register a token using a provider value declared in the C header.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_register_push_token_async(
    client: *const ImClient,
    provider: i32,
    token: *const c_char,
    callback: Option<ImOutboxCallback>,
) -> i32 {
    clear_last_error();
    let provider = match provider {
        1 => ImPushTokenProvider::Apns,
        2 => ImPushTokenProvider::ApnsSandbox,
        3 => ImPushTokenProvider::Fcm,
        4 => ImPushTokenProvider::Harmony,
        _ => return SDK_ERROR_INVALID_INPUT,
    };
    let token = match cstr_to_string(token) {
        Ok(value) => value,
        Err(code) => return code,
    };
    start_im_action(client, callback, move |client| async move {
        client
            .register_push_token(provider, token)
            .await
            .map(|()| None)
    })
}

/// Unbind the session's current token before invalidating its authorization.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_on_host_logout_async(
    client: *const ImClient,
    callback: Option<ImOutboxCallback>,
) -> i32 {
    start_im_action(client, callback, |client| async move {
        client.on_host_logout().await.map(|()| None)
    })
}

fn transfer_kind_to_json(kind: FileTransferKind) -> &'static str {
    match kind {
        FileTransferKind::Upload => "upload",
        FileTransferKind::Download => "download",
    }
}

fn transfer_status_to_json(status: FileTransferStatus) -> &'static str {
    match status {
        FileTransferStatus::Pending => "pending",
        FileTransferStatus::Running => "running",
        FileTransferStatus::Pausing => "pausing",
        FileTransferStatus::Paused => "paused",
        FileTransferStatus::Cancelling => "cancelling",
        FileTransferStatus::Cancelled => "cancelled",
        FileTransferStatus::Completed => "completed",
        FileTransferStatus::Failed => "failed",
    }
}

fn transfer_kind_from_i32(value: i32) -> Option<FileTransferKind> {
    match value {
        0 => Some(FileTransferKind::Upload),
        1 => Some(FileTransferKind::Download),
        _ => None,
    }
}

fn transfer_status_from_i32(value: i32) -> Option<FileTransferStatus> {
    match value {
        0 => Some(FileTransferStatus::Pending),
        1 => Some(FileTransferStatus::Running),
        2 => Some(FileTransferStatus::Pausing),
        3 => Some(FileTransferStatus::Paused),
        4 => Some(FileTransferStatus::Cancelling),
        5 => Some(FileTransferStatus::Cancelled),
        6 => Some(FileTransferStatus::Completed),
        7 => Some(FileTransferStatus::Failed),
        _ => None,
    }
}

fn e2ee_store_backend_from_i32(value: i32) -> Option<E2eePrivateStoreBackendType> {
    match value {
        0 => Some(E2eePrivateStoreBackendType::Memory),
        1 => Some(E2eePrivateStoreBackendType::Sqlite),
        2 => Some(E2eePrivateStoreBackendType::Redb),
        _ => None,
    }
}

fn storage_backend_from_i32(value: i32) -> Option<crate::helpers::StorageBackendType> {
    match value {
        -1 => None,
        0 => Some(crate::helpers::StorageBackendType::Memory),
        1 => Some(crate::helpers::StorageBackendType::Sqlite),
        2 => Some(crate::helpers::StorageBackendType::IndexedDb),
        _ => None,
    }
}

fn transfer_task_to_value(task: FileTransferTask) -> serde_json::Value {
    serde_json::json!({
        "task_id": task.task_id,
        "kind": transfer_kind_to_json(task.kind),
        "status": transfer_status_to_json(task.status),
        "file_id": task.file_id,
        "filename": task.filename,
        "local_path": task.local_path,
        "bucket": task.bucket,
        "total_bytes": task.total_bytes,
        "transferred_bytes": task.transferred_bytes,
        "error_message": task.error_message,
        "failure_code": task.failure_code,
        "dedupe_key": task.dedupe_key,
        "created_at": task.created_at,
        "updated_at": task.updated_at,
    })
}

fn transfer_task_to_json(task: FileTransferTask) -> String {
    transfer_task_to_value(task).to_string()
}

fn file_send_record_to_json(record: FileSendRecord) -> String {
    serde_json::json!({
        "record_id": record.record_id,
        "file_id": record.file_id,
        "recipient": record.recipient,
        "caption": record.caption,
        "message_id": record.message_id,
        "transfer_task_id": record.transfer_task_id,
        "status": record.status,
        "error_message": record.error_message,
        "created_at": record.created_at,
        "updated_at": record.updated_at,
    })
    .to_string()
}

#[cfg(feature = "p2p")]
fn p2p_mailbox_sync_summary_to_json(summary: crate::P2pMailboxSyncSummary) -> String {
    serde_json::json!({
        "pulled_count": summary.pulled_count,
        "acked_count": summary.acked_count,
        "deleted_item_ids": summary.deleted_item_ids,
        "missing_item_ids": summary.missing_item_ids,
    })
    .to_string()
}

fn file_runtime_diagnostics_to_json(
    diagnostics: Vec<crate::helpers::FileRuntimeDiagnostic>,
) -> Result<String, i32> {
    serde_json::to_string(
        &diagnostics
            .into_iter()
            .map(|diagnostic| {
                serde_json::json!({
                    "connection_id": diagnostic.connection_id,
                    "reason": diagnostic.reason,
                })
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|_| SDK_ERROR_UNKNOWN)
}

fn message_to_json_value(message: Message) -> serde_json::Value {
    serde_json::json!({
        "id": message.id,
        "content": message.content,
        "sender": message.sender,
        "recipient": message.recipient,
        "timestamp": message.timestamp,
        "message_type": message.message_type,
        "metadata": message.metadata,
        "is_encrypted": message.is_encrypted,
        "reply_to_id": message.reply_to_id,
        "attachments": message.attachments,
        "expires_at": message.expires_at,
        "is_read": message.is_read,
        "is_delivered": message.is_delivered,
    })
}

fn messages_to_json(messages: Vec<Message>) -> Result<String, i32> {
    serde_json::to_string(
        &messages
            .into_iter()
            .map(message_to_json_value)
            .collect::<Vec<_>>(),
    )
    .map_err(|_| SDK_ERROR_UNKNOWN)
}

unsafe fn auth_arc<'a>(ptr: *mut AuthManager) -> Result<&'a Arc<AuthManager>, i32> {
    (ptr as *const Arc<AuthManager>)
        .as_ref()
        .ok_or(SDK_ERROR_INVALID_INPUT)
}

unsafe fn file_client_arc<'a>(ptr: *mut FileClient) -> Result<&'a Arc<FileClient>, i32> {
    (ptr as *const Arc<FileClient>)
        .as_ref()
        .ok_or(SDK_ERROR_INVALID_INPUT)
}

unsafe fn file_manager_arc<'a>(ptr: *mut FileManager) -> Result<&'a Arc<FileManager>, i32> {
    (ptr as *const Arc<FileManager>)
        .as_ref()
        .ok_or(SDK_ERROR_INVALID_INPUT)
}

unsafe fn messaging_client_arc<'a>(
    ptr: *mut MessagingClient,
) -> Result<&'a Arc<MessagingClient>, i32> {
    (ptr as *const Arc<MessagingClient>)
        .as_ref()
        .ok_or(SDK_ERROR_INVALID_INPUT)
}

unsafe fn sdk_client_arc<'a>(ptr: *mut SdkClient) -> Result<&'a Arc<SdkClient>, i32> {
    (ptr as *const Arc<SdkClient>)
        .as_ref()
        .ok_or(SDK_ERROR_INVALID_INPUT)
}

struct DartUpdateListener {
    context: usize,
    callback: DartUpdateCallback,
}

unsafe impl Send for DartUpdateListener {}
unsafe impl Sync for DartUpdateListener {}

impl SdkUpdateListener for DartUpdateListener {
    fn on_update(&self, event: SdkUpdateEvent) {
        let kind = match CString::new(event.kind) {
            Ok(value) => value.into_raw(),
            Err(_) => return,
        };
        let payload_json = match CString::new(event.payload_json) {
            Ok(value) => value.into_raw(),
            Err(_) => unsafe {
                let _ = CString::from_raw(kind);
                return;
            },
        };

        unsafe {
            (self.callback)(self.context as *mut c_void, kind, payload_json);
        }
    }
}

#[repr(C)]
pub struct DartSdkConfig {
    pub app_id: i64,
    pub api_endpoint: *const c_char,
    /// Storage directory (D-SDK-FFI-01), not a database file; null keeps the defaults.
    pub storage_path: *const c_char,
    pub preferred_storage_backend: i32,
    pub cache_size_limit: u64,
    pub chunk_size: u32,
    pub enable_auto_retry: bool,
    pub file_transfer_max_connections_per_device: u32,
    pub file_transfer_idle_timeout_ms: u64,
    pub file_transfer_request_timeout_ms: u64,
}

unsafe fn sdk_config_from_dart(config: DartSdkConfig) -> Result<SdkConfig, i32> {
    let api_endpoint = cstr_to_string(config.api_endpoint)?;
    let storage_path = if config.storage_path.is_null() {
        None
    } else {
        Some(cstr_to_string(config.storage_path)?)
    };
    let preferred_storage_backend = match storage_backend_from_i32(config.preferred_storage_backend)
    {
        Some(value) => Some(value),
        None if config.preferred_storage_backend == -1 => None,
        None => return Err(SDK_ERROR_INVALID_INPUT),
    };
    let mut sdk_config = SdkConfig::default();
    sdk_config.app_id = config.app_id;
    sdk_config.api_endpoint = api_endpoint;
    sdk_config.storage_path = storage_path;
    sdk_config.preferred_storage_backend = preferred_storage_backend;
    sdk_config.cache_size_limit = config.cache_size_limit;
    sdk_config.chunk_size = config.chunk_size;
    sdk_config.enable_auto_retry = config.enable_auto_retry;
    sdk_config.file_transfer_connections = crate::helpers::FileTransferConnectionConfig {
        max_connections_per_device: config.file_transfer_max_connections_per_device.max(1),
        idle_timeout_ms: config.file_transfer_idle_timeout_ms.max(1),
        request_timeout_ms: config.file_transfer_request_timeout_ms.max(1),
    };
    sdk_config.allow_placeholder_rpc_transport = true;
    Ok(sdk_config)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_free_bytes(ptr: *mut u8) {
    if !ptr.is_null() {
        free(ptr.cast::<c_void>());
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_create_client(config: DartSdkConfig) -> *mut SdkClient {
    clear_last_error();
    let config = match sdk_config_from_dart(config) {
        Ok(value) => value,
        Err(_) => return ptr::null_mut(),
    };

    Box::into_raw(Box::new(Arc::new(SdkClient::new(config)))) as *mut SdkClient
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_free(client: *mut SdkClient) {
    if !client.is_null() {
        let _ = Box::from_raw(client as *mut Arc<SdkClient>);
    }
}

/// Retains the SDK and submits an operation to its executor.
unsafe fn start_sdk_action<F>(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
    action: impl FnOnce(Arc<SdkClient>) -> F,
) -> i32
where
    F: Future<Output = FfiResult<Option<String>>> + Send + 'static,
{
    clear_last_error();
    let (Ok(client), Some(callback)) = (sdk_client_arc(client), callback) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    spawn_string_action(client.executor(), callback, action(client.clone()));
    SDK_ERROR_NONE
}

/// Starts SDK initialization and posts the result when its components are ready.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_initialize_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        client.initialize().await.map(|_| None)
    })
}

/// Reads a nonblocking snapshot for callers displaying SDK readiness.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_is_ready(client: *mut SdkClient) -> bool {
    sdk_client_arc(client).is_ok_and(|client| client.is_ready_snapshot())
}

/// Detaches Dart updates and waits for SDK shutdown on the instance executor.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_shutdown_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        // A background escalation can already have dropped the active core.
        let _ = client.set_update_listener(None).await;
        client.shutdown().await.map(|_| None)
    })
}

/// Starts the background transition and reports its completion.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_on_app_background_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        client.on_app_background().await.map(|_| None)
    })
}

/// Starts the foreground transition and reports its completion.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_on_app_foreground_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        client.on_app_foreground().await.map(|_| None)
    })
}

/// Reports the native state, including transitions initiated by timers.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_get_lifecycle_state_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        Ok(Some(client.get_lifecycle_state().await))
    })
}

/// Copies a key and its binary value and submits a write to the SDK instance.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_kv_set_async(
    client: *mut SdkClient,
    key: *const c_char,
    value: *const u8,
    value_len: usize,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(key), Ok(value)) = (cstr_to_string(key), copy_input_bytes(value, value_len)) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_sdk_action(client, callback, |client| async move {
        client.kv_set(key, value).await.map(|_| None)
    })
}

/// Reads a key and transfers its binary value to the caller.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_kv_get_async(
    client: *mut SdkClient,
    key: *const c_char,
    callback: Option<BytesResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(client), Ok(key), Some(callback)) =
        (sdk_client_arc(client), cstr_to_string(key), callback)
    else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let client = client.clone();
    let executor = client.executor().clone();
    spawn_bytes_action(&executor, callback, async move { client.kv_get(key).await });
    SDK_ERROR_NONE
}

/// Submits deletion of an application-scoped key.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_kv_delete_async(
    client: *mut SdkClient,
    key: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let Ok(key) = cstr_to_string(key) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_sdk_action(client, callback, |client| async move {
        client.kv_delete(key).await.map(|_| None)
    })
}

/// Returns the pending update count, preserving the existing zero fallback.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_pending_request_count_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        let count = client.pending_request_count().await.unwrap_or_default();
        Ok(Some((count as i64).to_string()))
    })
}

/// Returns the native pending requests snapshot as JSON.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_get_pending_requests_json_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        client.get_pending_requests_json().await.map(Some)
    })
}

/// Pulls, persists and acknowledges one P2P mailbox batch on the SDK instance.
#[cfg(feature = "p2p")]
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_sync_p2p_mailbox_once_json_async(
    client: *mut SdkClient,
    account_id: i64,
    device_id: i64,
    limit: i32,
    now_ms: u64,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        let summary = client
            .sync_p2p_mailbox_once(account_id, device_id, limit, now_ms)
            .await?;
        Ok(Some(p2p_mailbox_sync_summary_to_json(summary)))
    })
}

#[cfg(feature = "p2p")]
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_record_p2p_call_media_commands_json(
    input_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    clear_last_error();
    let input_json = match cstr_to_string(input_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match mp_sdk_core::p2p::record_p2p_call_media_commands_json(&input_json) {
        Ok(json) => write_c_string(json, result),
        Err(error) => {
            set_last_error_message(error.to_string());
            SDK_ERROR_INVALID_INPUT
        }
    }
}

/// Starts one updates synchronization pass on the configured protocol runtime.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_trigger_updates_sync_once_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        client.trigger_updates_sync_once().await.map(|_| None)
    })
}

/// Returns the native core metrics snapshot through the completion callback.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_get_e2ee_metrics_snapshot_json_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        let metrics = client.get_e2ee_metrics_snapshot().await?;
        Ok(Some(
            serde_json::json!({
                "e2ee_sync_batch_total": metrics.e2ee_sync_batch_total,
                "e2ee_sync_rollback_total": metrics.e2ee_sync_rollback_total,
                "decrypt_failure_total": metrics.decrypt_failure_total,
            })
            .to_string(),
        ))
    })
}

/// Copies protocol configuration and rewires the native SDK transport on its executor.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_configure_protocol_runtime_with_storage_and_app_id_async(
    client: *mut SdkClient,
    user_id: *const c_char,
    access_token: *const c_char,
    server_url: *const c_char,
    preferred_storage_backend: i32,
    storage_path: *const c_char,
    app_id: i64,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(user_id), Ok(access_token), Ok(server_url), Ok(storage_path)) = (
        cstr_to_string(user_id),
        cstr_to_string(access_token),
        cstr_to_optional_string(server_url),
        cstr_to_optional_string(storage_path),
    ) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let backend = match storage_backend_from_i32(preferred_storage_backend) {
        Some(value) => Some(value),
        None if preferred_storage_backend == -1 => None,
        None => return SDK_ERROR_INVALID_INPUT,
    };
    let app_id = (app_id > 0).then_some(app_id);
    start_sdk_action(client, callback, |client| async move {
        client
            .configure_protocol_runtime_with_storage_and_app_id(
                user_id,
                access_token,
                server_url,
                backend,
                storage_path,
                app_id,
            )
            .await
            .map(|_| None)
    })
}

/// Starts retry processing and reports the number of requests submitted.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_retry_all_failed_requests_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        let count = client.retry_all_failed_requests().await.unwrap_or_default();
        Ok(Some(count.to_string()))
    })
}

/// Replaces or detaches the native event callback before reporting completion.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_set_update_listener_async(
    client: *mut SdkClient,
    context: *mut c_void,
    callback: Option<DartUpdateCallback>,
    completion: Option<StringResultCallback>,
) -> i32 {
    let listener = callback.map(|callback| {
        Arc::new(DartUpdateListener {
            context: context as usize,
            callback,
        }) as Arc<dyn SdkUpdateListener>
    });
    start_sdk_action(client, completion, |client| async move {
        client.set_update_listener(listener).await.map(|_| None)
    })
}

/// Drains the file runtime diagnostics through a JSON completion.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_drain_file_runtime_diagnostics_json_async(
    client: *mut SdkClient,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_sdk_action(client, callback, |client| async move {
        let diagnostics = client.drain_file_runtime_diagnostics().await?;
        file_runtime_diagnostics_to_json(diagnostics)
            .map(Some)
            .map_err(|_| SdkError::Unknown)
    })
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_runtime_capabilities_json(
    client: *mut SdkClient,
    result: *mut *mut c_char,
) -> i32 {
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match client.e2ee_runtime_capabilities() {
        Ok(capabilities) => match serde_json::to_string(&capabilities) {
            Ok(json) => write_c_string(json, result),
            Err(_) => SDK_ERROR_UNKNOWN,
        },
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_init_private_runtime(
    client: *mut SdkClient,
    user_id: i64,
    device_id: *const c_char,
    store_backend: i32,
    store_path: *const c_char,
    storage_key_hex: *const c_char,
) -> i32 {
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let device_id = match cstr_to_string(device_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let store_backend = match e2ee_store_backend_from_i32(store_backend) {
        Some(value) => value,
        None => return SDK_ERROR_INVALID_INPUT,
    };
    let store_path = match cstr_to_optional_string(store_path) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let storage_key_hex = match cstr_to_optional_string(storage_key_hex) {
        Ok(value) => value,
        Err(code) => return code,
    };

    client
        .e2ee_init_private_runtime(
            user_id,
            device_id,
            store_backend,
            store_path,
            storage_key_hex,
        )
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_attach_private_runtime_to_updates(
    client: *mut SdkClient,
) -> i32 {
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    client
        .e2ee_attach_private_runtime_to_updates()
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_set_chat_peer_mapping(
    client: *mut SdkClient,
    chat_id: i64,
    peer_user_id: i64,
) -> i32 {
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    client
        .e2ee_set_chat_peer_mapping(chat_id, peer_user_id)
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_set_chat_peer_candidates(
    client: *mut SdkClient,
    chat_id: i64,
    peer_user_ids: *const i64,
    peer_user_ids_len: usize,
) -> i32 {
    if peer_user_ids.is_null() && peer_user_ids_len > 0 {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let peer_user_ids = if peer_user_ids_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(peer_user_ids, peer_user_ids_len).to_vec()
    };

    client
        .e2ee_set_chat_peer_candidates(chat_id, peer_user_ids)
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_encrypt_private_with_auto_session(
    client: *mut SdkClient,
    local_device_id: *const c_char,
    peer_user_id: i64,
    peer_device_id: *const c_char,
    plaintext: *const u8,
    plaintext_len: usize,
    result: *mut *mut u8,
    result_len: *mut usize,
) -> i32 {
    if plaintext.is_null() && plaintext_len > 0 {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let local_device_id = match cstr_to_string(local_device_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let peer_device_id = match cstr_to_string(peer_device_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let plaintext = if plaintext_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(plaintext, plaintext_len).to_vec()
    };

    match client.e2ee_encrypt_private_with_auto_session(
        local_device_id,
        peer_user_id,
        peer_device_id,
        plaintext,
    ) {
        Ok(ciphertext) => write_bytes(ciphertext, result, result_len),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_client_e2ee_decrypt_private(
    client: *mut SdkClient,
    peer_user_id: i64,
    ciphertext: *const u8,
    ciphertext_len: usize,
    result: *mut *mut u8,
    result_len: *mut usize,
) -> i32 {
    if ciphertext.is_null() && ciphertext_len > 0 {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match sdk_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let ciphertext = if ciphertext_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(ciphertext, ciphertext_len).to_vec()
    };

    match client.e2ee_decrypt_private(peer_user_id, ciphertext) {
        Ok(plaintext) => write_bytes(plaintext, result, result_len),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_new(
    api_endpoint: *const c_char,
) -> *mut AuthManager {
    let endpoint = match cstr_to_string(api_endpoint) {
        Ok(value) => value,
        Err(_) => return ptr::null_mut(),
    };

    match AuthManager::new(endpoint) {
        Ok(auth) => Box::into_raw(Box::new(Arc::new(auth))) as *mut AuthManager,
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_free(auth: *mut AuthManager) {
    if !auth.is_null() {
        let _ = Box::from_raw(auth as *mut Arc<AuthManager>);
    }
}

/// Completes an accepted operation and transfers any result or error string to the caller.
type StringResultCallback = unsafe extern "C" fn(code: i32, payload: *mut c_char);

/// Transfers one binary value or an owned error string to the caller.
type BytesResultCallback =
    unsafe extern "C" fn(code: i32, bytes: *mut u8, len: usize, error: *mut c_char);

/// Transfers an opaque native handle or an owned error string to the caller.
type HandleResultCallback =
    unsafe extern "C" fn(code: i32, handle: *mut c_void, error: *mut c_char);

/// Allocates an owned C string for a callback payload.
fn into_c_string(text: Option<String>) -> *mut c_char {
    text.and_then(|text| CString::new(text).ok())
        .map_or(ptr::null_mut(), CString::into_raw)
}

/// Formats an error on the SDK thread and moves its detail into the callback.
fn async_error_payload(error: SdkError, detail: Option<String>) -> (i32, *mut c_char) {
    let detail = detail.unwrap_or_else(|| error.to_string());
    let code = map_error(error);
    clear_last_error();
    (code, into_c_string(Some(detail)))
}

/// Runs an owned operation on its SDK executor and posts its result to the caller.
fn spawn_string_action(
    executor: &tokio::runtime::Handle,
    callback: StringResultCallback,
    operation: impl Future<Output = FfiResult<Option<String>>> + Send + 'static,
) {
    executor.spawn(async move {
        let (result, detail) = capture_async_result(operation).await;
        let (code, payload) = match result {
            Ok(payload) => (SDK_ERROR_NONE, into_c_string(payload)),
            Err(error) => async_error_payload(error, detail),
        };
        // The callback originates from the caller and owns the heap-allocated payload.
        unsafe { callback(code, payload) };
    });
}

/// Runs a binary operation and transfers its owned allocation to the caller.
fn spawn_bytes_action(
    executor: &tokio::runtime::Handle,
    callback: BytesResultCallback,
    operation: impl Future<Output = FfiResult<Option<Vec<u8>>>> + Send + 'static,
) {
    executor.spawn(async move {
        let (result, detail) = capture_async_result(operation).await;
        let mut bytes = ptr::null_mut();
        let mut len = 0;
        let (code, error) = match result {
            Ok(value) => (
                write_bytes(value.unwrap_or_default(), &mut bytes, &mut len),
                ptr::null_mut(),
            ),
            Err(error) => async_error_payload(error, detail),
        };
        // The SDK caller frees the transferred bytes or error after reading it.
        unsafe { callback(code, bytes, len, error) };
    });
}

/// Runs native initialization and transfers the resulting boxed SDK handle.
fn spawn_handle_action<T>(
    executor: &tokio::runtime::Handle,
    callback: HandleResultCallback,
    operation: impl Future<Output = FfiResult<T>> + Send + 'static,
) where
    T: Send + Sync + 'static,
{
    executor.spawn(async move {
        let (result, detail) = capture_async_result(operation).await;
        let (code, handle, error) = match result {
            Ok(value) => (
                SDK_ERROR_NONE,
                Box::into_raw(Box::new(Arc::new(value))).cast(),
                ptr::null_mut(),
            ),
            Err(error) => {
                let (code, detail) = async_error_payload(error, detail);
                (code, ptr::null_mut(), detail)
            }
        };
        // A successful callback owns the handle and uses its corresponding free function.
        unsafe { callback(code, handle, error) };
    });
}

/// Retains the auth manager for the full duration of an accepted operation.
unsafe fn start_auth_action<F>(
    auth: *mut AuthManager,
    callback: Option<StringResultCallback>,
    action: impl FnOnce(Arc<AuthManager>) -> F,
) -> i32
where
    F: Future<Output = FfiResult<Option<String>>> + Send + 'static,
{
    clear_last_error();
    let (Ok(auth), Some(callback)) = (auth_arc(auth), callback) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    spawn_string_action(auth.executor(), callback, action(auth.clone()));
    SDK_ERROR_NONE
}

/// Submits username and password authentication on the owning SDK executor.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_login_async(
    auth: *mut AuthManager,
    username: *const c_char,
    password: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(username), Ok(password)) = (cstr_to_string(username), cstr_to_string(password)) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_auth_action(auth, callback, |auth| async move {
        auth.login(username, password).await.map(|_| None)
    })
}

/// Copies and restores an issued access token on the owning SDK executor.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_login_with_token_async(
    auth: *mut AuthManager,
    token: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let Ok(token) = cstr_to_string(token) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_auth_action(auth, callback, |auth| async move {
        auth.login_with_token(token).await.map(|_| None)
    })
}

/// Submits current-session revocation and token cleanup.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_logout_async(
    auth: *mut AuthManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_auth_action(auth, callback, |auth| async move {
        auth.logout().await.map(|_| None)
    })
}

/// Returns a snapshot of the manager's current access token through the callback.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_get_token_async(
    auth: *mut AuthManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_auth_action(auth, callback, |auth| async move {
        Ok(auth.get_access_token().await)
    })
}

/// Returns the current authentication status as a JSON boolean through the callback.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_is_authenticated_async(
    auth: *mut AuthManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_auth_action(auth, callback, |auth| async move {
        Ok(Some(auth.is_authenticated().await.to_string()))
    })
}

/// Submits a refresh using the manager's current refresh token.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_auth_manager_refresh_token_async(
    auth: *mut AuthManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_auth_action(auth, callback, |auth| async move {
        auth.refresh_token().await.map(|_| None)
    })
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_new(
    api_endpoint: *const c_char,
    auth_manager: *mut AuthManager,
) -> *mut MessagingClient {
    let endpoint = match cstr_to_string(api_endpoint) {
        Ok(value) => value,
        Err(_) => return ptr::null_mut(),
    };
    let auth = match auth_arc(auth_manager) {
        Ok(value) => Arc::clone(value),
        Err(_) => return ptr::null_mut(),
    };

    match futures::executor::block_on(MessagingClient::create(endpoint, auth)) {
        Ok(client) => Box::into_raw(Box::new(Arc::new(client))) as *mut MessagingClient,
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_new_with_storage_config(
    api_endpoint: *const c_char,
    auth_manager: *mut AuthManager,
    preferred_storage_backend: i32,
    storage_path: *const c_char,
) -> *mut MessagingClient {
    let endpoint = match cstr_to_string(api_endpoint) {
        Ok(value) => value,
        Err(_) => return ptr::null_mut(),
    };
    let auth = match auth_arc(auth_manager) {
        Ok(value) => Arc::clone(value),
        Err(_) => return ptr::null_mut(),
    };
    let backend = match storage_backend_from_i32(preferred_storage_backend) {
        Some(value) => Some(value),
        None if preferred_storage_backend == -1 => None,
        None => return ptr::null_mut(),
    };
    let storage_path = match cstr_to_optional_string(storage_path) {
        Ok(value) => value,
        Err(_) => return ptr::null_mut(),
    };

    match futures::executor::block_on(MessagingClient::create_with_storage_config(
        endpoint,
        auth,
        backend,
        storage_path,
    )) {
        Ok(client) => Box::into_raw(Box::new(Arc::new(client))) as *mut MessagingClient,
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_free(client: *mut MessagingClient) {
    if !client.is_null() {
        let _ = Box::from_raw(client as *mut Arc<MessagingClient>);
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_send_message(
    client: *mut MessagingClient,
    content: *const c_char,
    recipient: *const c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let content = match cstr_to_string(content) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let recipient = match cstr_to_string(recipient) {
        Ok(value) => value,
        Err(code) => return code,
    };

    futures::executor::block_on(client.send_message(content, recipient))
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

/// Invoke `account.setAuthorizationTTL` with protobuf request/response payloads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_account_set_authorization_ttl_raw(
    client: *mut MessagingClient,
    request: *const u8,
    request_len: usize,
    result: *mut *mut u8,
    result_len: *mut usize,
) -> i32 {
    if (request.is_null() && request_len > 0) || result.is_null() || result_len.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let request = if request_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(request, request_len).to_vec()
    };

    match futures::executor::block_on(client.account_set_authorization_ttl_raw(request)) {
        Ok(response) => write_bytes(response, result, result_len),
        Err(error) => map_error(error),
    }
}

/// Invoke `initConnection` with protobuf request/response payloads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_init_connection_raw(
    client: *mut MessagingClient,
    request: *const u8,
    request_len: usize,
    result: *mut *mut u8,
    result_len: *mut usize,
) -> i32 {
    if (request.is_null() && request_len > 0) || result.is_null() || result_len.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let request = if request_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(request, request_len).to_vec()
    };

    match futures::executor::block_on(client.init_connection_raw(request)) {
        Ok(response) => write_bytes(response, result, result_len),
        Err(error) => map_error(error),
    }
}

/// Invoke `messages.getDhConfig` with protobuf request/response payloads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_messages_get_dh_config_raw(
    client: *mut MessagingClient,
    request: *const u8,
    request_len: usize,
    result: *mut *mut u8,
    result_len: *mut usize,
) -> i32 {
    if (request.is_null() && request_len > 0) || result.is_null() || result_len.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let request = if request_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(request, request_len).to_vec()
    };

    match futures::executor::block_on(client.messages_get_dh_config_raw(request)) {
        Ok(response) => write_bytes(response, result, result_len),
        Err(error) => map_error(error),
    }
}

/// Report channel spam and preserve the backend API error for Dart callers.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_report_channel_spam(
    client: *mut MessagingClient,
    channel_id: i64,
    channel_access_hash: i64,
    target_user_id: i64,
    message_ids: *const i64,
    message_ids_len: usize,
) -> i32 {
    if message_ids.is_null() || message_ids_len == 0 {
        return SDK_ERROR_INVALID_INPUT;
    }
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let message_ids = slice::from_raw_parts(message_ids, message_ids_len).to_vec();
    let peer = FfiPeerId {
        peer_type: FfiPeerType::Channel,
        id: channel_id,
        access_hash: channel_access_hash,
    };

    futures::executor::block_on(client.report_channel_spam(peer, target_user_id, message_ids))
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

/// Report a channel anti-spam false positive and preserve backend API errors.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_report_channel_antispam_false_positive(
    client: *mut MessagingClient,
    channel_id: i64,
    channel_access_hash: i64,
    message_id: i64,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let peer = FfiPeerId {
        peer_type: FfiPeerType::Channel,
        id: channel_id,
        access_hash: channel_access_hash,
    };

    futures::executor::block_on(client.report_channel_antispam_false_positive(peer, message_id))
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_connect(client: *mut MessagingClient) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    futures::executor::block_on(client.connect())
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_configure_protocol_runtime(
    client: *mut MessagingClient,
    user_id: *const c_char,
    access_token: *const c_char,
    server_url: *const c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let user_id = match cstr_to_string(user_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let access_token = match cstr_to_string(access_token) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let server_url = match cstr_to_optional_string(server_url) {
        Ok(value) => value,
        Err(code) => return code,
    };

    futures::executor::block_on(client.configure_protocol_runtime(
        user_id,
        access_token,
        server_url,
    ))
    .map(|_| SDK_ERROR_NONE)
    .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage(
    client: *mut MessagingClient,
    user_id: *const c_char,
    access_token: *const c_char,
    server_url: *const c_char,
    preferred_storage_backend: i32,
    storage_path: *const c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let user_id = match cstr_to_string(user_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let access_token = match cstr_to_string(access_token) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let server_url = match cstr_to_optional_string(server_url) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let backend = match storage_backend_from_i32(preferred_storage_backend) {
        Some(value) => Some(value),
        None if preferred_storage_backend == -1 => None,
        None => return SDK_ERROR_INVALID_INPUT,
    };
    let storage_path = match cstr_to_optional_string(storage_path) {
        Ok(value) => value,
        Err(code) => return code,
    };

    futures::executor::block_on(client.configure_protocol_runtime_with_storage(
        user_id,
        access_token,
        server_url,
        backend,
        storage_path,
    ))
    .map(|_| SDK_ERROR_NONE)
    .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage_and_app_id(
    client: *mut MessagingClient,
    user_id: *const c_char,
    access_token: *const c_char,
    server_url: *const c_char,
    preferred_storage_backend: i32,
    storage_path: *const c_char,
    app_id: i64,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let user_id = match cstr_to_string(user_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let access_token = match cstr_to_string(access_token) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let server_url = match cstr_to_optional_string(server_url) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let backend = match storage_backend_from_i32(preferred_storage_backend) {
        Some(value) => Some(value),
        None if preferred_storage_backend == -1 => None,
        None => return SDK_ERROR_INVALID_INPUT,
    };
    let storage_path = match cstr_to_optional_string(storage_path) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let app_id = if app_id > 0 { Some(app_id) } else { None };

    futures::executor::block_on(client.configure_protocol_runtime_with_storage_and_app_id(
        user_id,
        access_token,
        server_url,
        backend,
        storage_path,
        app_id,
    ))
    .map(|_| SDK_ERROR_NONE)
    .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_updates_storage_backend_name(
    client: *mut MessagingClient,
) -> *mut c_char {
    messaging_client_arc(client)
        .ok()
        .and_then(|client| {
            CString::new(futures::executor::block_on(
                client.get_updates_storage_backend_name(),
            ))
            .ok()
        })
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_set_update_listener(
    client: *mut MessagingClient,
    context: *mut c_void,
    callback: Option<DartUpdateCallback>,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    let listener = callback.map(|callback| {
        Arc::new(DartUpdateListener {
            context: context as usize,
            callback,
        }) as Arc<dyn SdkUpdateListener>
    });

    futures::executor::block_on(client.set_update_listener(listener))
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_clear_update_listener(
    client: *mut MessagingClient,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    futures::executor::block_on(client.set_update_listener(None))
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json(
    client: *mut MessagingClient,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let metrics = futures::executor::block_on(client.get_hole_metrics_snapshot());
    let payload = serde_json::json!({
        "hole_open_total": metrics.hole_open_total,
        "hole_hit_total": metrics.hole_hit_total,
        "hole_close_total": metrics.hole_close_total,
        "history_fetch_total": metrics.history_fetch_total,
    });
    match serde_json::to_string(&payload) {
        Ok(json) => write_c_string(json, result),
        Err(_) => SDK_ERROR_UNKNOWN,
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_e2ee_metrics_snapshot_json(
    client: *mut MessagingClient,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let metrics = futures::executor::block_on(client.get_e2ee_metrics_snapshot());
    let payload = serde_json::json!({
        "e2ee_sync_batch_total": metrics.e2ee_sync_batch_total,
        "e2ee_sync_rollback_total": metrics.e2ee_sync_rollback_total,
        "decrypt_failure_total": metrics.decrypt_failure_total,
    });
    match serde_json::to_string(&payload) {
        Ok(json) => write_c_string(json, result),
        Err(_) => SDK_ERROR_UNKNOWN,
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_disconnect(client: *mut MessagingClient) {
    if let Ok(client) = messaging_client_arc(client) {
        client.schedule_disconnect();
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_message_history_json(
    client: *mut MessagingClient,
    limit: u32,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.get_message_history(limit))
        .and_then(|messages| messages_to_json(messages).map_err(|_| SdkError::Internal))
    {
        Ok(json) => write_c_string(json, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_message_history_with_cursor_json(
    client: *mut MessagingClient,
    limit: u32,
    cursor: *const c_char,
    conversation_id: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let cursor = match cstr_to_optional_string(cursor) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let conversation_id = match cstr_to_optional_string(conversation_id) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.get_message_history_with_cursor(
        limit,
        cursor,
        conversation_id,
    ))
    .and_then(|messages| messages_to_json(messages).map_err(|_| SdkError::Internal))
    {
        Ok(json) => write_c_string(json, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_dialogs_page_json(
    client: *mut MessagingClient,
    folder_id: i32,
    limit: u32,
    offset: u32,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.get_dialogs_page_json(folder_id, limit, offset)) {
        Ok(json) => write_c_string(json, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_dialog_json(
    client: *mut MessagingClient,
    peer_type: i32,
    peer_id: i64,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.get_dialog_json(peer_type, peer_id)) {
        Ok(json) => write_c_string(json, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_get_dialog_by_id_json(
    client: *mut MessagingClient,
    dialog_id: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let dialog_id = match cstr_to_string(dialog_id) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.get_dialog_by_id_json(dialog_id)) {
        Ok(json) => write_c_string(json, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_trigger_updates_sync_once(
    client: *mut MessagingClient,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.trigger_updates_sync_once()) {
        Ok(()) => 0,
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_mark_as_read(
    client: *mut MessagingClient,
    peer_type: i32,
    peer_id: i64,
    max_message_id: i64,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(client.mark_as_read(peer_type, peer_id, max_message_id)) {
        Ok(()) => SDK_ERROR_NONE,
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_delete_messages(
    client: *mut MessagingClient,
    peer_type: i32,
    peer_id: i64,
    message_ids: *const i64,
    message_ids_len: usize,
    revoke: bool,
    result: *mut *mut c_char,
) -> i32 {
    let client = match messaging_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };
    if message_ids.is_null() || message_ids_len == 0 {
        return SDK_ERROR_INVALID_INPUT;
    }
    let message_ids = slice::from_raw_parts(message_ids, message_ids_len).to_vec();

    match futures::executor::block_on(client.delete_messages(
        peer_type,
        peer_id,
        message_ids,
        revoke,
    )) {
        Ok(request_id) => write_c_string(request_id, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_messaging_client_send_feed_media_to_channel(
    client: *mut MessagingClient,
    channel_id: i64,
    channel_access_hash: i64,
    feed_id: *const c_char,
    content_kind: i32,
    title: *const c_char,
    summary: *const c_char,
    caption: *const c_char,
    payload: *const u8,
    payload_len: usize,
    source_channel_id: i64,
    source_message_id: i64,
    result: *mut *mut c_char,
) -> i32 {
    if let Err(code) = messaging_client_arc(client) {
        return code;
    }
    let feed_id = match cstr_to_string(feed_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let title = match cstr_to_optional_string(title) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let summary = match cstr_to_optional_string(summary) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let caption = match cstr_to_optional_string(caption) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let payload = if payload.is_null() {
        if payload_len != 0 {
            return SDK_ERROR_INVALID_INPUT;
        }
        None
    } else {
        Some(slice::from_raw_parts(payload, payload_len).to_vec())
    };
    let source_channel_id = (source_channel_id > 0).then_some(source_channel_id);
    let source_message_id = (source_message_id > 0).then_some(source_message_id);

    match futures::executor::block_on(crate::messaging::send_feed_media_for_dart_c_abi(
        channel_id,
        channel_access_hash,
        feed_id,
        content_kind,
        title,
        summary,
        caption,
        payload,
        source_channel_id,
        source_message_id,
    )) {
        Ok(request_id) => write_c_string(request_id, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_new(
    api_endpoint: *const c_char,
    auth_manager: *mut AuthManager,
) -> *mut FileClient {
    let endpoint = match cstr_to_string(api_endpoint) {
        Ok(value) => value,
        Err(_) => return ptr::null_mut(),
    };
    let auth = match auth_arc(auth_manager) {
        Ok(value) => Arc::clone(value),
        Err(_) => return ptr::null_mut(),
    };

    match FileClient::new(endpoint, auth) {
        Ok(client) => Box::into_raw(Box::new(Arc::new(client))) as *mut FileClient,
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_free(client: *mut FileClient) {
    if !client.is_null() {
        let _ = Box::from_raw(client as *mut Arc<FileClient>);
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_set_app_id(
    client: *mut FileClient,
    app_id: i64,
) -> i32 {
    let client = match file_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    client
        .set_app_id(app_id)
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_get_app_id(client: *mut FileClient) -> i64 {
    let client = match file_client_arc(client) {
        Ok(value) => value,
        Err(_) => return 0,
    };

    client.app_id()
}

/// Copies an upload and retains the file client through completion.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_upload_with_progress_async(
    client: *mut FileClient,
    file_data: *const u8,
    data_len: usize,
    filename: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(client), Ok(filename), Some(callback)) =
        (file_client_arc(client), cstr_to_string(filename), callback)
    else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let Ok(data) = copy_input_bytes(file_data, data_len) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let client = client.clone();
    let executor = client.executor().clone();
    spawn_string_action(&executor, callback, async move {
        client
            .upload_with_progress(data, filename, None)
            .await
            .map(Some)
    });
    SDK_ERROR_NONE
}

/// Downloads and transfers an owned byte buffer to the calling isolate.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_download_with_progress_async(
    client: *mut FileClient,
    file_id: *const c_char,
    callback: Option<BytesResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(client), Ok(file_id), Some(callback)) =
        (file_client_arc(client), cstr_to_string(file_id), callback)
    else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let client = client.clone();
    let executor = client.executor().clone();
    spawn_bytes_action(&executor, callback, async move {
        client.download_with_progress(file_id, None).await.map(Some)
    });
    SDK_ERROR_NONE
}

/// Requests cancellation without waiting for another transfer to complete.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_cancel_operation_async(
    client: *mut FileClient,
    operation_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(client), Ok(operation_id), Some(callback)) = (
        file_client_arc(client),
        cstr_to_string(operation_id),
        callback,
    ) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let client = client.clone();
    let executor = client.executor().clone();
    spawn_string_action(&executor, callback, async move {
        client.cancel_operation(operation_id).await.map(|_| None)
    });
    SDK_ERROR_NONE
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_client_drain_file_runtime_diagnostics_json(
    client: *mut FileClient,
    result: *mut *mut c_char,
) -> i32 {
    let client = match file_client_arc(client) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match client.drain_file_runtime_diagnostics() {
        Ok(diagnostics) => match file_runtime_diagnostics_to_json(diagnostics) {
            Ok(json) => write_c_string(json, result),
            Err(code) => code,
        },
        Err(error) => map_error(error),
    }
}

fn write_bytes(bytes: Vec<u8>, result: *mut *mut u8, result_len: *mut usize) -> i32 {
    unsafe {
        if result.is_null() || result_len.is_null() {
            return SDK_ERROR_INVALID_INPUT;
        }
        if bytes.is_empty() {
            *result = ptr::null_mut();
            *result_len = 0;
            return SDK_ERROR_NONE;
        }

        let out = malloc(bytes.len()).cast::<u8>();
        if out.is_null() {
            return SDK_ERROR_UNKNOWN;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
        *result = out;
        *result_len = bytes.len();
        SDK_ERROR_NONE
    }
}

/// Opens the cache with a retained file client and returns an independent manager handle.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_new_async(
    file_client: *mut FileClient,
    callback: Option<HandleResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(client), Some(callback)) = (file_client_arc(file_client), callback) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    spawn_handle_action(
        client.executor(),
        callback,
        FileManager::create_for_app(client.clone(), client.app_id()),
    );
    SDK_ERROR_NONE
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_free(manager: *mut FileManager) {
    if !manager.is_null() {
        let _ = Box::from_raw(manager as *mut Arc<FileManager>);
    }
}

/// Keeps a manager alive while its accepted operation returns a text result.
unsafe fn start_file_manager_action<F>(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
    action: impl FnOnce(Arc<FileManager>) -> F,
) -> i32
where
    F: Future<Output = FfiResult<Option<String>>> + Send + 'static,
{
    clear_last_error();
    let (Ok(manager), Some(callback)) = (file_manager_arc(manager), callback) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    spawn_string_action(manager.executor(), callback, action(manager.clone()));
    SDK_ERROR_NONE
}

/// Submits a direct managed upload and reports the resulting file ID.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_upload_large_file_async(
    manager: *mut FileManager,
    file_data: *const u8,
    data_len: usize,
    filename: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(filename), Ok(data)) = (
        cstr_to_string(filename),
        copy_input_bytes(file_data, data_len),
    ) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_file_manager_action(manager, callback, |manager| async move {
        manager
            .upload_large_file(data, filename, None)
            .await
            .map(Some)
    })
}

/// Downloads through the manager and transfers an owned result buffer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_download_file_async(
    manager: *mut FileManager,
    file_id: *const c_char,
    callback: Option<BytesResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(manager), Ok(file_id), Some(callback)) =
        (file_manager_arc(manager), cstr_to_string(file_id), callback)
    else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let manager = manager.clone();
    let executor = manager.executor().clone();
    spawn_bytes_action(&executor, callback, async move {
        manager.download_file(file_id, None).await.map(Some)
    });
    SDK_ERROR_NONE
}

/// Persists a queued upload before returning its task snapshot.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_upload_file_json_async(
    manager: *mut FileManager,
    file_data: *const u8,
    data_len: usize,
    filename: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(filename), Ok(data)) = (
        cstr_to_string(filename),
        copy_input_bytes(file_data, data_len),
    ) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_file_manager_action(manager, callback, |manager| async move {
        let task = manager.enqueue_upload_file(data, filename).await?;
        Ok(Some(transfer_task_to_json(task)))
    })
}

/// Persists a queued download into the manager's cache.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_download_file_json_async(
    manager: *mut FileManager,
    file_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let Ok(file_id) = cstr_to_string(file_id) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_file_manager_action(manager, callback, |manager| async move {
        let task = manager.enqueue_download_file(file_id).await?;
        Ok(Some(transfer_task_to_json(task)))
    })
}

/// Persists a queued download with an explicit local destination.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_download_file_to_path_json_async(
    manager: *mut FileManager,
    file_id: *const c_char,
    local_path: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let (Ok(file_id), Ok(local_path)) = (cstr_to_string(file_id), cstr_to_string(local_path))
    else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_file_manager_action(manager, callback, |manager| async move {
        let task = manager
            .enqueue_download_file_to_path(file_id, local_path)
            .await?;
        Ok(Some(transfer_task_to_json(task)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_prepare_local_file_from_bytes_json(
    manager: *mut FileManager,
    file_data: *const u8,
    data_len: usize,
    filename: *const c_char,
    mime_type: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    if file_data.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let filename = match cstr_to_string(filename) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let mime_type = match cstr_to_optional_string(mime_type) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let data = slice::from_raw_parts(file_data, data_len).to_vec();

    match futures::executor::block_on(
        manager.prepare_local_file_from_bytes_json(data, filename, mime_type),
    ) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_upload_cached_file_json(
    manager: *mut FileManager,
    local_file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let local_file_id = match cstr_to_string(local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.upload_cached_file_json(
        local_file_id,
        options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_prepare_and_upload_file_from_bytes_json(
    manager: *mut FileManager,
    file_data: *const u8,
    data_len: usize,
    filename: *const c_char,
    mime_type: *const c_char,
    upload_options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    if file_data.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let filename = match cstr_to_string(filename) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let mime_type = match cstr_to_optional_string(mime_type) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let upload_options_json = match cstr_to_optional_string(upload_options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let data = slice::from_raw_parts(file_data, data_len).to_vec();

    match futures::executor::block_on(manager.prepare_and_upload_file_from_bytes_json(
        data,
        filename,
        mime_type,
        upload_options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_file_from_bytes_json(
    manager: *mut FileManager,
    file_data: *const u8,
    data_len: usize,
    filename: *const c_char,
    mime_type: *const c_char,
    upload_options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    if file_data.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let filename = match cstr_to_string(filename) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let mime_type = match cstr_to_optional_string(mime_type) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let upload_options_json = match cstr_to_optional_string(upload_options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let data = slice::from_raw_parts(file_data, data_len).to_vec();

    match futures::executor::block_on(manager.enqueue_prepare_and_upload_file_from_bytes_json(
        data,
        filename,
        mime_type,
        upload_options_json,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_file_from_path_json(
    manager: *mut FileManager,
    local_path: *const c_char,
    mime_type: *const c_char,
    upload_options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let local_path = match cstr_to_string(local_path) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let mime_type = match cstr_to_optional_string(mime_type) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let upload_options_json = match cstr_to_optional_string(upload_options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.enqueue_prepare_and_upload_file_from_path_json(
        local_path,
        mime_type,
        upload_options_json,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

/// Copies a task ID and dispatches its operation on the manager executor.
unsafe fn start_transfer_task_action<F>(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
    action: impl FnOnce(Arc<FileManager>, String) -> F,
) -> i32
where
    F: Future<Output = FfiResult<Option<String>>> + Send + 'static,
{
    clear_last_error();
    let Ok(task_id) = cstr_to_string(task_id) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    start_file_manager_action(manager, callback, |manager| action(manager, task_id))
}

/// Submits the pause command for a single transfer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_pause_transfer_async(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_transfer_task_action(manager, task_id, callback, |manager, task_id| async move {
        manager.pause_transfer(task_id).await.map(|_| None)
    })
}

/// Submits the resume command for a single transfer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_resume_transfer_async(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_transfer_task_action(manager, task_id, callback, |manager, task_id| async move {
        manager.resume_transfer(task_id).await.map(|_| None)
    })
}

/// Submits the cancel command for a single transfer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_cancel_transfer_async(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_transfer_task_action(manager, task_id, callback, |manager, task_id| async move {
        manager.cancel_transfer(task_id).await.map(|_| None)
    })
}

/// Submits the retry command for a single transfer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_retry_transfer_async(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_transfer_task_action(manager, task_id, callback, |manager, task_id| async move {
        manager.retry_transfer(task_id).await.map(|_| None)
    })
}

/// Submits the remove command for a single transfer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_remove_transfer_async(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_transfer_task_action(manager, task_id, callback, |manager, task_id| async move {
        manager.remove_transfer(task_id).await.map(|_| None)
    })
}

/// Submits the command to pause all uploads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_pause_all_uploads_async(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.pause_all_uploads().await.map(|_| None)
    })
}

/// Submits the command to pause all downloads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_pause_all_downloads_async(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.pause_all_downloads().await.map(|_| None)
    })
}

/// Submits the command to resume all uploads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_resume_all_uploads_async(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.resume_all_uploads().await.map(|_| None)
    })
}

/// Submits the command to resume all downloads.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_resume_all_downloads_async(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.resume_all_downloads().await.map(|_| None)
    })
}

/// Reports the snapshot of a single transfer.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_transfer_task_json_async(
    manager: *mut FileManager,
    task_id: *const c_char,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_transfer_task_action(manager, task_id, callback, |manager, task_id| async move {
        let task = manager.get_transfer_task(task_id).await?;
        Ok(Some(transfer_task_to_json(task)))
    })
}

/// Reports all transfer snapshots matching the requested filters.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_list_transfer_tasks_json_async(
    manager: *mut FileManager,
    kind_filter: i32,
    status_filter: i32,
    callback: Option<StringResultCallback>,
) -> i32 {
    clear_last_error();
    let kind = transfer_kind_from_i32(kind_filter);
    let status = transfer_status_from_i32(status_filter);
    if (kind_filter >= 0 && kind.is_none()) || (status_filter >= 0 && status.is_none()) {
        return SDK_ERROR_INVALID_INPUT;
    }
    start_file_manager_action(manager, callback, |manager| async move {
        let tasks = manager
            .list_transfer_tasks(kind, status)
            .await
            .into_iter()
            .map(transfer_task_to_value)
            .collect();
        Ok(Some(serde_json::Value::Array(tasks).to_string()))
    })
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_record_file_send_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    recipient: *const c_char,
    caption: *const c_char,
    message_id: *const c_char,
    transfer_task_id: *const c_char,
    record_json_result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let recipient = match cstr_to_string(recipient) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let caption = match cstr_to_optional_string(caption) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let message_id = match cstr_to_optional_string(message_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let transfer_task_id = match cstr_to_optional_string(transfer_task_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.record_file_send(
        file_id,
        recipient,
        caption,
        message_id,
        transfer_task_id,
    )) {
        Ok(record) => write_c_string(file_send_record_to_json(record), record_json_result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_list_file_send_records_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    status: *const c_char,
    records_json_result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_optional_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let status = match cstr_to_optional_string(status) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let records = match futures::executor::block_on(manager.list_file_send_records(file_id, status))
    {
        Ok(records) => records,
        Err(error) => return map_error(error),
    };
    let json_records = records
        .into_iter()
        .map(|record| serde_json::from_str::<serde_json::Value>(&file_send_record_to_json(record)))
        .collect::<Result<Vec<_>, _>>();

    match json_records {
        Ok(records) => write_c_string(
            serde_json::Value::Array(records).to_string(),
            records_json_result,
        ),
        Err(_) => SDK_ERROR_UNKNOWN,
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_remove_file_send_record(
    manager: *mut FileManager,
    record_id: *const c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let record_id = match cstr_to_string(record_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.remove_file_send_record(record_id)) {
        Ok(()) => SDK_ERROR_NONE,
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_remove_file_send_records_for_file(
    manager: *mut FileManager,
    file_id: *const c_char,
    removed_count_result: *mut u64,
) -> i32 {
    if removed_count_result.is_null() {
        return SDK_ERROR_INVALID_INPUT;
    }
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.remove_file_send_records_for_file(file_id)) {
        Ok(count) => {
            *removed_count_result = count;
            SDK_ERROR_NONE
        }
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_ffmpeg_probe_json(
    manager: *mut FileManager,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    write_c_string(manager.ffmpeg_probe_json(), result)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_media_composition_capabilities_json(
    manager: *mut FileManager,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    write_c_string(manager.media_composition_capabilities_json(), result)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_probe_cached_media_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.probe_cached_media_json(file_id)) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_probe_cached_file_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    variant_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let variant_json = match cstr_to_optional_string(variant_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.probe_cached_file_json(file_id, variant_json)) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_or_download_cached_file_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.get_or_download_cached_file_json(
        file_id,
        options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_or_download_cached_variant_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    variant_json: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let variant_json = match cstr_to_string(variant_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.get_or_download_cached_variant_json(
        file_id,
        variant_json,
        options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_or_prepare_file_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.get_or_prepare_file_json(file_id, options_json, None))
    {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_or_prepare_media_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.get_or_prepare_media_json(
        file_id,
        options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_get_or_prepare_media_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(
        manager.enqueue_get_or_prepare_media_json(file_id, options_json),
    ) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_release_usable_file(
    manager: *mut FileManager,
    handle_id: *const c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let handle_id = match cstr_to_string(handle_id) {
        Ok(value) => value,
        Err(code) => return code,
    };

    futures::executor::block_on(manager.release_usable_file(handle_id))
        .map(|_| SDK_ERROR_NONE)
        .unwrap_or_else(map_error)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_prepare_and_upload_video_with_cover_json(
    manager: *mut FileManager,
    video_local_file_id: *const c_char,
    cover_local_file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let video_local_file_id = match cstr_to_string(video_local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let cover_local_file_id = match cstr_to_string(cover_local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.prepare_and_upload_video_with_cover_json(
        video_local_file_id,
        cover_local_file_id,
        options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_video_with_cover_json(
    manager: *mut FileManager,
    video_local_file_id: *const c_char,
    cover_local_file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let video_local_file_id = match cstr_to_string(video_local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let cover_local_file_id = match cstr_to_string(cover_local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.enqueue_prepare_and_upload_video_with_cover_json(
        video_local_file_id,
        cover_local_file_id,
        options_json,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_prepare_and_upload_video_extracting_cover_json(
    manager: *mut FileManager,
    video_local_file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let video_local_file_id = match cstr_to_string(video_local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(manager.prepare_and_upload_video_extracting_cover_json(
        video_local_file_id,
        options_json,
        None,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_prepare_and_upload_video_extracting_cover_json(
    manager: *mut FileManager,
    video_local_file_id: *const c_char,
    options_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let video_local_file_id = match cstr_to_string(video_local_file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options_json = match cstr_to_optional_string(options_json) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match futures::executor::block_on(
        manager.enqueue_prepare_and_upload_video_extracting_cover_json(
            video_local_file_id,
            options_json,
        ),
    ) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_remove_cached_variant_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    variant_json: *const c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let variant_json = match cstr_to_string(variant_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.remove_cached_variant_json(file_id, variant_json)) {
        Ok(()) => SDK_ERROR_NONE,
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_remove_cached_file_family(
    manager: *mut FileManager,
    file_id: *const c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.remove_cached_file_family(file_id)) {
        Ok(()) => SDK_ERROR_NONE,
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_reconcile_cache_index_json(
    manager: *mut FileManager,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.reconcile_cache_index_json()) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_decode_cached_webm_first_frame_png(
    manager: *mut FileManager,
    file_id: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.decode_cached_webm_first_frame_png(file_id)) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_decode_cached_webm_frame_sequence_json(
    manager: *mut FileManager,
    file_id: *const c_char,
    max_frames: u32,
    fallback_frame_interval_ms: u32,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let file_id = match cstr_to_string(file_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.decode_cached_webm_frame_sequence_json(
        file_id,
        max_frames,
        fallback_frame_interval_ms,
    )) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_media_task_json(
    manager: *mut FileManager,
    request_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let request_json = match cstr_to_string(request_json) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.enqueue_media_task_json(request_json)) {
        Ok(task) => match serde_json::to_string(&serde_json::json!({
            "task_id": task.task_id,
            "op": task.op,
            "status": format!("{:?}", task.status).to_ascii_lowercase(),
            "progress": task.progress,
            "input_file_id": task.input_file_id,
            "output_file_id": task.output_file_id,
            "output_local_path": task.output_local_path,
            "result_json": task.result_json,
            "error": task.error,
            "created_at_ms": task.created_at_ms,
            "updated_at_ms": task.updated_at_ms,
        })) {
            Ok(value) => write_c_string(value, result),
            Err(_) => SDK_ERROR_UNKNOWN,
        },
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_enqueue_media_composition_json(
    manager: *mut FileManager,
    request_json: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    mp_sdk_ffi_file_manager_enqueue_media_task_json(manager, request_json, result)
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_media_task_json(
    manager: *mut FileManager,
    task_id: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let task_id = match cstr_to_string(task_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.get_media_task_json(task_id)) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_list_media_tasks_json(
    manager: *mut FileManager,
    status: *const c_char,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let status = match cstr_to_optional_string(status) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.list_media_tasks_json(status)) {
        Ok(value) => write_c_string(value, result),
        Err(error) => map_error(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_cancel_media_task(
    manager: *mut FileManager,
    task_id: *const c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let task_id = match cstr_to_string(task_id) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match futures::executor::block_on(manager.cancel_media_task(task_id)) {
        Ok(()) => SDK_ERROR_NONE,
        Err(error) => map_error(error),
    }
}

/// Updates the limit for concurrent upload jobs.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_set_upload_concurrency_async(
    manager: *mut FileManager,
    concurrency: u32,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.set_upload_concurrency(concurrency).await;
        Ok(None)
    })
}

/// Updates the limit for concurrent download jobs.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_set_download_concurrency_async(
    manager: *mut FileManager,
    concurrency: u32,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.set_download_concurrency(concurrency).await;
        Ok(None)
    })
}

/// Clears the cache on the owning runtime and retains its handle until it finishes.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_clear_cache_async(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        manager.clear_cache().await;
        Ok(None)
    })
}

/// Reports the current cache size in bytes.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_get_cache_size_async(
    manager: *mut FileManager,
    callback: Option<StringResultCallback>,
) -> i32 {
    start_file_manager_action(manager, callback, |manager| async move {
        let size = manager.get_cache_size().await;
        Ok(Some((size as i64).to_string()))
    })
}

#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_file_manager_drain_file_runtime_diagnostics_json(
    manager: *mut FileManager,
    result: *mut *mut c_char,
) -> i32 {
    let manager = match file_manager_arc(manager) {
        Ok(value) => value,
        Err(code) => return code,
    };

    match manager.drain_file_runtime_diagnostics() {
        Ok(diagnostics) => match file_runtime_diagnostics_to_json(diagnostics) {
            Ok(json) => write_c_string(json, result),
            Err(code) => code,
        },
        Err(error) => map_error(error),
    }
}
