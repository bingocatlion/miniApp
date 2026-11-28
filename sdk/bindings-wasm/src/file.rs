//! File management WASM bindings

mod multipart;
mod resource_inputs;

use base64::Engine as _;
use futures::future::{AbortHandle, Abortable};
use js_sys::{Function, Object, Promise, Reflect, Uint8Array};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, Blob, BlobPropertyBag, FormData, Request, RequestInit, Response, Url,
};

use crate::auth::AuthManager;
use crate::error::SdkError;
use crate::storage::{RecordChange, StorageManager};
use mp_sdk_core::file_models::{
    generate_file_id as core_generate_file_id, ContentType, EncryptType,
};

const TRANSFER_STORAGE_STORE: &str = "files";
const TRANSFER_TASK_KEY_PREFIX: &str = "__uak_wasm_transfer_task_v1:";
const TRANSFER_REQUEST_KEY_PREFIX: &str = "__uak_wasm_transfer_request_v1:";
const RESOURCE_TASK_KEY_PREFIX: &str = "__uak_wasm_file_resource_task_v1:";
const RESOURCE_REQUEST_KEY_PREFIX: &str = "__uak_wasm_file_resource_request_v1:";
const MEDIA_OUTPUT_KEY_PREFIX: &str = "__uak_wasm_media_output_v1:";
const MAX_UNFINISHED_UPLOADS: usize = 50;

thread_local! {
    static FILE_STORE: RefCell<HashMap<String, Vec<u8>>> = RefCell::new(HashMap::new());
    static CANCELLED_OPERATIONS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static PAUSED_OPERATIONS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static TRANSFER_TASKS: RefCell<HashMap<String, WasmTransferTaskSnapshot>> = RefCell::new(HashMap::new());
    static TRANSFER_REQUESTS: RefCell<HashMap<String, WasmTransferRequest>> = RefCell::new(HashMap::new());
    static RESOURCE_TASKS: RefCell<HashMap<String, WasmFileResourceTaskSnapshot>> = RefCell::new(HashMap::new());
    static RESOURCE_REQUESTS: RefCell<HashMap<String, WasmFileResourceRequest>> = RefCell::new(HashMap::new());
    static TRANSFER_QUEUES: RefCell<HashMap<(i64, String), TransferQueue>> = RefCell::new(HashMap::new());
    static APP_TRANSFER_STORAGE: RefCell<HashMap<i64, StorageManager>> = RefCell::new(HashMap::new());
    static TRANSFER_STORAGE: RefCell<Option<StorageManager>> = const { RefCell::new(None) };
    static RUNNING_OPERATIONS: RefCell<HashMap<String, (String, AbortHandle)>> = RefCell::new(HashMap::new());
    static RUNNING_BROWSER_ABORTS: RefCell<HashMap<String, (String, AbortController)>> = RefCell::new(HashMap::new());
    static ACTIVE_TRANSFER_ATTEMPTS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static MEDIA_ENGINE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static MEDIA_TASKS: RefCell<HashMap<String, serde_json::Value>> = RefCell::new(HashMap::new());
    static FILE_SEND_RECORDS: RefCell<HashMap<String, WasmFileSendRecord>> = RefCell::new(HashMap::new());
}

struct TransferQueue {
    pending: VecDeque<String>,
    paused: bool,
    concurrency: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmTransferTaskSnapshot {
    task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queue_generation: Option<String>,
    kind: String,
    status: String,
    file_id: Option<String>,
    filename: Option<String>,
    local_path: Option<String>,
    #[serde(default)]
    failure_code: Option<String>,
    #[serde(default)]
    dedupe_key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmTransferRequest {
    kind: String,
    data: Option<Vec<u8>>,
    file_id: Option<String>,
    filename: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WasmFileRuntimeDiagnostic {
    connection_id: String,
    reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmFileResourceTaskSnapshot {
    task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queue_generation: Option<String>,
    kind: String,
    status: String,
    stage: Option<String>,
    local_file_id: Option<String>,
    server_file_id: Option<String>,
    child_transfer_task_id: Option<String>,
    output_json: Option<String>,
    transferred_bytes: u64,
    total_bytes: u64,
    error_code: Option<String>,
    error_message: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl WasmFileResourceTaskSnapshot {
    /// Includes pre-scope resource snapshots in the default application queue.
    fn app_id(&self) -> Option<i64> {
        self.app_id.as_deref().unwrap_or("0").parse().ok()
    }

    /// Media reads can run even when all upload slots are in use.
    fn uploads(&self) -> bool {
        is_resource_upload(&self.kind)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WasmFileResourceRequest {
    UploadCachedFile {
        local_file_id: String,
        options_json: Option<String>,
        child_transfer_task_id: Option<String>,
    },
    PrepareAndUploadFileFromBytes {
        file_data: Vec<u8>,
        filename: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
    },
    GetOrPrepareMedia {
        file_id: String,
        options_json: Option<String>,
    },
    PrepareAndUploadVideoWithCover {
        video_local_file_id: String,
        cover_local_file_id: String,
        options_json: Option<String>,
    },
    PrepareAndUploadVideoExtractingCover {
        video_local_file_id: String,
        options_json: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmCachedFileHandle {
    file_id: String,
    source_file_id: String,
    variant_key: String,
    local_path: String,
    mime_type: Option<String>,
    size: u64,
    cache_hit: bool,
    cache_state: String,
    from_negative_cache: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmFileUploadResult {
    local_file_id: String,
    server_file_id: String,
    cached_handle: WasmCachedFileHandle,
    upload_task_id: Option<String>,
    encryption_info: Option<serde_json::Value>,
    md5: Option<String>,
    size: u64,
    cache_state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmUsableFileHandle {
    handle_id: String,
    file_id: String,
    source_file_id: String,
    variant_key: String,
    local_path: String,
    mime_type: Option<String>,
    size: u64,
    cache_hit: bool,
    cache_state: String,
    cache_content_state: String,
    is_temporary: bool,
    expires_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmUsableMediaResource {
    primary: Option<WasmUsableFileHandle>,
    cover: Option<WasmUsableFileHandle>,
    primary_file_id: String,
    cover_file_id: Option<String>,
    media_metadata_json: Option<String>,
    media_relation_json: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmFileSendRecord {
    record_id: String,
    file_id: String,
    recipient: String,
    caption: Option<String>,
    message_id: Option<String>,
    transfer_task_id: Option<String>,
    status: String,
    error_message: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct WasmFileVariantSpec {
    kind: String,
    width: Option<u32>,
    height: Option<u32>,
    format: Option<String>,
    quality: Option<u8>,
}

#[derive(Clone, Debug)]
struct WasmCacheLookupOptions {
    force_refresh: bool,
}

#[derive(Clone, Debug)]
struct WasmFileAccessOptions {
    lookup: WasmCacheLookupOptions,
    variant: Option<WasmFileVariantSpec>,
}

#[derive(Clone, Debug)]
struct WasmMediaAccessOptions {
    file: WasmFileAccessOptions,
    mode: String,
    cover_file_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WasmVideoCoverUploadOptions {
    cover_time_ms: u64,
    cover_quality: u8,
    cover_format: String,
    cover_source: String,
    max_cover_output_bytes: Option<u64>,
    cover_time_tolerance_ms: Option<u64>,
}

impl Default for WasmCacheLookupOptions {
    fn default() -> Self {
        Self {
            force_refresh: false,
        }
    }
}

impl Default for WasmMediaAccessOptions {
    fn default() -> Self {
        Self {
            file: WasmFileAccessOptions::default(),
            mode: "PrimaryAndCover".to_string(),
            cover_file_id: None,
        }
    }
}

impl Default for WasmFileAccessOptions {
    fn default() -> Self {
        Self {
            lookup: WasmCacheLookupOptions::default(),
            variant: None,
        }
    }
}

impl Default for WasmVideoCoverUploadOptions {
    fn default() -> Self {
        Self {
            cover_time_ms: 0,
            cover_quality: 80,
            cover_format: "jpg".to_string(),
            cover_source: "sdk".to_string(),
            max_cover_output_bytes: Some(2 * 1024 * 1024),
            cover_time_tolerance_ms: Some(1000),
        }
    }
}

impl WasmTransferRequest {
    fn upload(data: Vec<u8>, filename: String) -> Self {
        Self {
            kind: "upload".to_string(),
            data: Some(data),
            file_id: None,
            filename: Some(filename),
        }
    }

    fn download(file_id: String) -> Self {
        Self {
            kind: "download".to_string(),
            data: None,
            file_id: Some(file_id),
            filename: None,
        }
    }
}

impl WasmTransferTaskSnapshot {
    /// Includes pre-scope snapshots in the default application queue.
    fn app_id(&self) -> Option<i64> {
        self.app_id.as_deref().unwrap_or("0").parse().ok()
    }

    fn upload(task_id: &str, filename: String, status: &str) -> Self {
        Self {
            task_id: task_id.to_string(),
            app_id: None,
            queue_generation: None,
            kind: "upload".to_string(),
            status: status.to_string(),
            file_id: None,
            filename: Some(filename),
            local_path: None,
            failure_code: None,
            dedupe_key: None,
        }
    }

    fn download(task_id: &str, file_id: String, status: &str) -> Self {
        let dedupe_key = download_dedupe_key(&file_id).ok();
        Self {
            task_id: task_id.to_string(),
            app_id: None,
            queue_generation: None,
            kind: "download".to_string(),
            status: status.to_string(),
            file_id: Some(file_id),
            filename: None,
            local_path: None,
            failure_code: None,
            dedupe_key,
        }
    }
}

/// Checks the same admission rule for new uploads and terminal tasks reentering the queue.
fn check_upload_capacity(app_id: i64) -> Result<(), JsValue> {
    let direct = TRANSFER_TASKS.with(|tasks| {
        tasks
            .borrow()
            .values()
            .filter(|task| {
                task.app_id() == Some(app_id)
                    && task.kind == "upload"
                    && unfinished_transfer(&task.status)
            })
            .take(MAX_UNFINISHED_UPLOADS)
            .count()
    });
    let remaining = MAX_UNFINISHED_UPLOADS - direct;
    let resources = RESOURCE_TASKS.with(|tasks| {
        tasks
            .borrow()
            .values()
            .filter(|task| {
                task.app_id() == Some(app_id) && task.uploads() && unfinished_transfer(&task.status)
            })
            .take(remaining)
            .count()
    });
    if resources == remaining {
        return Err(upload_capacity_error());
    }
    Ok(())
}

/// Uses the queue's public error for in-memory and durable admission.
fn upload_capacity_error() -> JsValue {
    crate::error::sdk_error_to_js_value(mp_sdk_core::errors::SdkError::Api {
        code: 9017,
        message: "application upload queue is full".into(),
    })
}

/// Identifies resource tasks that reserve an upload slot.
fn is_resource_upload(kind: &str) -> bool {
    matches!(
        kind,
        "upload_cached_file" | "prepare_and_upload_file" | "prepare_and_upload_video"
    )
}

/// Matches every queue state that still reserves one upload slot.
fn unfinished_transfer(status: &str) -> bool {
    matches!(
        status,
        "pending" | "running" | "pausing" | "paused" | "cancelling"
    )
}

/// Projects only the fields needed to enforce quota and reject stale updates.
#[derive(Deserialize)]
struct StoredUploadTask {
    task_id: String,
    #[serde(default)]
    app_id: Option<String>,
    #[serde(default)]
    queue_generation: Option<String>,
    kind: String,
    status: String,
}

impl StoredUploadTask {
    /// Decodes the common fields of direct and resource snapshots.
    fn read(value: JsValue) -> Result<Self, JsValue> {
        serde_wasm_bindgen::from_value(value)
            .map_err(|error| to_js_error("SerializationError", error.to_string()))
    }
}

/// Restricts IndexedDB reads to snapshot rows and skips cached file and request payloads.
fn task_key_range(prefix: &str) -> Result<JsValue, JsValue> {
    web_sys::IdbKeyRange::bound(
        &JsValue::from_str(prefix),
        &JsValue::from_str(&format!("{prefix}\u{ffff}")),
    )
    .map(Into::into)
}

/// Reserves one upload slot and persists its recoverable request before dispatch.
/// A retry must match the current durable terminal generation.
async fn reserve_upload<S: Serialize, Q: Serialize>(
    app_id: i64,
    task_id: String,
    task_key: String,
    snapshot: &S,
    request: Option<(String, &Q)>,
    retry_generation: Option<Option<String>>,
    mut source_records: Vec<RecordChange>,
) -> Result<(), JsValue> {
    let Some(storage) = with_app_transfer_storage(app_id, StorageManager::duplicate) else {
        return check_upload_capacity(app_id);
    };
    let queries = vec![
        task_key_range(TRANSFER_TASK_KEY_PREFIX)?,
        task_key_range(RESOURCE_TASK_KEY_PREFIX)?,
    ];
    let snapshot = to_js_serialized(snapshot, "upload snapshot")?;
    let request = request
        .map(|(key, request)| Ok::<_, JsValue>((key, to_js_serialized(request, "upload request")?)))
        .transpose()?;
    storage
        .update_records(TRANSFER_STORAGE_STORE, queries, move |groups| {
            let mut count = 0;
            let mut retry_matches = false;
            for value in groups.iter().flat_map(|group| group.iter()) {
                let record = StoredUploadTask::read(value)?;
                if record.app_id.as_deref().unwrap_or("0").parse::<i64>() != Ok(app_id) {
                    continue;
                }
                if record.kind != "upload" && !is_resource_upload(&record.kind) {
                    continue;
                }
                if unfinished_transfer(&record.status) {
                    count += 1;
                }
                if record.task_id == task_id {
                    retry_matches = retry_generation.as_ref().is_some_and(|generation| {
                        generation == &record.queue_generation
                            && matches!(record.status.as_str(), "failed" | "cancelled")
                    });
                }
            }
            if retry_generation.is_some() && !retry_matches {
                return Err(to_js_error("Conflict", "upload changed in another page"));
            }
            if count >= MAX_UNFINISHED_UPLOADS {
                return Err(upload_capacity_error());
            }
            let mut writes = vec![RecordChange::Put(task_key, snapshot)];
            if let Some((key, value)) = request {
                writes.push(RecordChange::Put(key, value));
            }
            writes.append(&mut source_records);
            Ok(writes)
        })
        .await
}

/// Updates a durable upload only while the reservation still belongs to this generation.
async fn write_upload_snapshot(
    storage: StorageManager,
    key: String,
    value: JsValue,
    generation: Option<String>,
    completed_keys: Vec<String>,
) -> Result<(), JsValue> {
    storage
        .update_records(
            TRANSFER_STORAGE_STORE,
            vec![JsValue::from_str(&key)],
            move |groups| {
                let Some(value_on_disk) = groups.iter().flat_map(|group| group.iter()).next()
                else {
                    return Ok(Vec::new());
                };
                let record = StoredUploadTask::read(value_on_disk)?;
                if record.queue_generation != generation || !unfinished_transfer(&record.status) {
                    return Ok(Vec::new());
                }
                let mut writes = vec![RecordChange::Put(key, value)];
                writes.extend(completed_keys.into_iter().map(RecordChange::Delete));
                Ok(writes)
            },
        )
        .await
}

/// Removes one upload and its request only if the durable generation still matches.
async fn remove_upload_record(
    app_id: i64,
    key: String,
    request_key: String,
    generation: Option<String>,
    extra_keys: Vec<String>,
) -> Result<(), JsValue> {
    let Some(storage) = with_app_transfer_storage(app_id, StorageManager::duplicate) else {
        return Ok(());
    };
    storage
        .update_records(
            TRANSFER_STORAGE_STORE,
            vec![JsValue::from_str(&key)],
            move |groups| {
                let Some(value) = groups.iter().flat_map(|group| group.iter()).next() else {
                    return Ok(Vec::new());
                };
                if StoredUploadTask::read(value)?.queue_generation != generation {
                    return Err(to_js_error("Conflict", "upload changed in another page"));
                }
                let mut deletes =
                    vec![RecordChange::Delete(key), RecordChange::Delete(request_key)];
                deletes.extend(extra_keys.into_iter().map(RecordChange::Delete));
                Ok(deletes)
            },
        )
        .await
}

/// Commits an upload's auxiliary records only while its durable reservation is active.
async fn write_active_upload_records(
    storage: &StorageManager,
    task_key: String,
    generation: Option<String>,
    changes: Vec<RecordChange>,
) -> Result<(), JsValue> {
    storage
        .update_records(
            TRANSFER_STORAGE_STORE,
            vec![JsValue::from_str(&task_key)],
            move |groups| {
                let row = groups
                    .iter()
                    .flat_map(|group| group.iter())
                    .next()
                    .ok_or_else(|| to_js_error("Conflict", "upload reservation was removed"))?;
                let record = StoredUploadTask::read(row)?;
                if record.queue_generation != generation || !unfinished_transfer(&record.status) {
                    return Err(to_js_error("Conflict", "upload reservation changed"));
                }
                Ok(changes)
            },
        )
        .await
}

fn to_js_error(kind: &str, message: impl Into<String>) -> JsValue {
    serde_wasm_bindgen::to_value(&SdkError::new(kind.to_string(), message.into()))
        .unwrap_or(JsValue::NULL)
}

fn call_media_engine(engine: &JsValue, request_json: &str) -> Result<JsValue, JsValue> {
    let request_value = JsValue::from_str(request_json);
    if engine.is_function() {
        return engine
            .unchecked_ref::<Function>()
            .call1(&JsValue::NULL, &request_value);
    }

    let request_op = serde_json::from_str::<serde_json::Value>(request_json)
        .ok()
        .and_then(|value| {
            value
                .get("op")
                .and_then(|op| op.as_str())
                .map(str::to_string)
        });
    let method_names: &[&str] = match request_op.as_deref() {
        Some("compose") | Some("export_composition") => &["composeMedia", "processMedia"],
        _ => &["processMedia"],
    };

    for method_name in method_names {
        let method = Reflect::get(engine, &JsValue::from_str(method_name))?;
        if method.is_function() {
            return method
                .unchecked_ref::<Function>()
                .call1(engine, &request_value);
        }
    }

    Err(to_js_error(
        "FileOperationError",
        "media engine must be a function or expose composeMedia/processMedia",
    ))
}

fn normalize_media_engine_result_json(result: JsValue) -> Result<String, JsValue> {
    let result_json = result.as_string().unwrap_or_else(|| {
        js_sys::JSON::stringify(&result)
            .ok()
            .and_then(|value| value.as_string())
            .unwrap_or_default()
    });
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&result_json) else {
        return Ok(result_json);
    };

    let output_file_id = value
        .get("output_file_id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let output_bytes_base64 = value
        .get("output_bytes_base64")
        .and_then(|value| value.as_str())
        .map(str::to_string);

    if let (Some(output_file_id), Some(output_bytes_base64)) = (output_file_id, output_bytes_base64)
    {
        if output_bytes_base64.trim().is_empty() {
            return Err(to_js_error(
                "FileOperationError",
                "media engine output_bytes_base64 cannot be empty",
            ));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(output_bytes_base64.as_bytes())
            .map_err(|err| {
                to_js_error(
                    "FileOperationError",
                    format!("decode media engine output_bytes_base64 failed: {err}"),
                )
            })?;
        if bytes.is_empty() {
            return Err(to_js_error(
                "FileOperationError",
                "media engine output bytes cannot be empty",
            ));
        }
        store_file(output_file_id.clone(), bytes.clone());
        persist_media_output_bytes(&output_file_id, &bytes);

        if let Some(object) = value.as_object_mut() {
            object.remove("output_bytes_base64");
            object.insert(
                "output_local_path".to_string(),
                serde_json::Value::String(format!("wasm://cache/{output_file_id}")),
            );
        }
    }

    Ok(value.to_string())
}

fn transfer_task_not_found_error(task_id: &str) -> JsValue {
    to_js_error(
        "NotFound",
        format!("transfer task '{}' was not found", task_id),
    )
}

fn download_dedupe_key(file_id: &str) -> Result<String, JsValue> {
    let file_id = file_id.trim();
    if file_id.is_empty() {
        return Err(to_js_error(
            "InvalidInput",
            "download file_id cannot be empty",
        ));
    }
    Ok(format!("download:{file_id}"))
}

fn task_storage_key(task_id: &str) -> String {
    format!("{TRANSFER_TASK_KEY_PREFIX}{task_id}")
}

fn request_storage_key(task_id: &str) -> String {
    format!("{TRANSFER_REQUEST_KEY_PREFIX}{task_id}")
}

fn resource_task_storage_key(task_id: &str) -> String {
    format!("{RESOURCE_TASK_KEY_PREFIX}{task_id}")
}

fn resource_request_storage_key(task_id: &str) -> String {
    format!("{RESOURCE_REQUEST_KEY_PREFIX}{task_id}")
}

fn media_output_storage_key(file_id: &str) -> String {
    format!("{MEDIA_OUTPUT_KEY_PREFIX}{file_id}")
}

fn with_transfer_storage<R>(f: impl FnOnce(&StorageManager) -> R) -> Option<R> {
    TRANSFER_STORAGE.with(|storage| storage.borrow().as_ref().map(f))
}

/// Routes a transfer snapshot or request to its application's attached database.
fn with_app_transfer_storage<R>(app_id: i64, f: impl FnOnce(&StorageManager) -> R) -> Option<R> {
    APP_TRANSFER_STORAGE.with(|storage| storage.borrow().get(&app_id).map(f))
}

fn persist_transfer_task(snapshot: &WasmTransferTaskSnapshot) {
    let snapshot = snapshot.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if save_transfer_task(snapshot).await.is_err() {
            tracing::warn!("could not persist the transfer status");
        }
    });
}

/// Persists state while the upload reservation still belongs to this generation.
async fn save_transfer_task(snapshot: WasmTransferTaskSnapshot) -> Result<(), JsValue> {
    let Some(storage) = snapshot
        .app_id()
        .and_then(|app_id| with_app_transfer_storage(app_id, StorageManager::duplicate))
    else {
        return Ok(());
    };
    let key = task_storage_key(&snapshot.task_id);
    let value = to_js_serialized(&snapshot, "transfer task")?;
    if snapshot.kind == "upload" {
        let completed_keys = if snapshot.status == "completed" {
            vec![
                request_storage_key(&snapshot.task_id),
                multipart::checkpoint_key(&snapshot.task_id),
            ]
        } else {
            Vec::new()
        };
        return write_upload_snapshot(
            storage,
            key,
            value,
            snapshot.queue_generation,
            completed_keys,
        )
        .await;
    }
    JsFuture::from(storage.store(TRANSFER_STORAGE_STORE.to_string(), key, value)).await?;
    Ok(())
}

fn delete_persisted_transfer_task(app_id: i64, task_id: &str) {
    let key = task_storage_key(task_id);
    with_app_transfer_storage(app_id, |storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.delete(TRANSFER_STORAGE_STORE.to_string(), key)).await;
            }
        });
    });
}

fn persist_resource_task(snapshot: &WasmFileResourceTaskSnapshot) {
    let snapshot = snapshot.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if save_resource_task(snapshot).await.is_err() {
            tracing::warn!("could not persist the resource task status");
        }
    });
}

/// Persists a resource update only for the active upload generation.
async fn save_resource_task(snapshot: WasmFileResourceTaskSnapshot) -> Result<(), JsValue> {
    let Some(storage) = snapshot
        .app_id()
        .and_then(|app_id| with_app_transfer_storage(app_id, StorageManager::duplicate))
    else {
        return Ok(());
    };
    let key = resource_task_storage_key(&snapshot.task_id);
    let value = to_js_serialized(&snapshot, "file resource task")?;
    if snapshot.uploads() {
        let completed_keys = if snapshot.status == "completed" {
            resource_inputs::cleanup_keys(&snapshot.task_id)
        } else {
            Vec::new()
        };
        return write_upload_snapshot(
            storage,
            key,
            value,
            snapshot.queue_generation,
            completed_keys,
        )
        .await;
    }
    JsFuture::from(storage.store(TRANSFER_STORAGE_STORE.to_string(), key, value)).await?;
    Ok(())
}

fn delete_persisted_resource_task(app_id: i64, task_id: &str) {
    let key = resource_task_storage_key(task_id);
    with_app_transfer_storage(app_id, |storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.delete(TRANSFER_STORAGE_STORE.to_string(), key)).await;
            }
        });
    });
}

fn persist_transfer_request(task_id: &str, request: &WasmTransferRequest) {
    let Some(app_id) = transfer_task_snapshot(task_id).and_then(|task| task.app_id()) else {
        return;
    };
    let Ok(value) = serde_wasm_bindgen::to_value(request) else {
        return;
    };
    let key = request_storage_key(task_id);
    with_app_transfer_storage(app_id, |storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.store(TRANSFER_STORAGE_STORE.to_string(), key, value))
                        .await;
            }
        });
    });
}

fn persist_resource_request(task_id: &str, request: &WasmFileResourceRequest) {
    let app_id = resource_task_snapshot(task_id).and_then(|task| task.app_id());
    let (Some(app_id), Ok(value)) = (app_id, serde_wasm_bindgen::to_value(request)) else {
        return;
    };
    let key = resource_request_storage_key(task_id);
    with_app_transfer_storage(app_id, |storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.store(TRANSFER_STORAGE_STORE.to_string(), key, value))
                        .await;
            }
        });
    });
}

fn persist_media_output_bytes(file_id: &str, bytes: &[u8]) {
    let key = media_output_storage_key(file_id);
    let value = Uint8Array::from(bytes).into();
    with_transfer_storage(|storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.store(TRANSFER_STORAGE_STORE.to_string(), key, value))
                        .await;
            }
        });
    });
}

fn delete_persisted_transfer_request(task_id: &str) {
    let Some(app_id) = transfer_task_snapshot(task_id).and_then(|task| task.app_id()) else {
        return;
    };
    let key = request_storage_key(task_id);
    with_app_transfer_storage(app_id, |storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.delete(TRANSFER_STORAGE_STORE.to_string(), key)).await;
            }
        });
    });
}

fn delete_persisted_resource_request(app_id: i64, task_id: &str) {
    let key = resource_request_storage_key(task_id);
    with_app_transfer_storage(app_id, |storage| {
        wasm_bindgen_futures::spawn_local({
            let storage = storage.duplicate();
            async move {
                let _ =
                    JsFuture::from(storage.delete(TRANSFER_STORAGE_STORE.to_string(), key)).await;
            }
        });
    });
}

fn release_transfer_request(task_id: &str) {
    forget_transfer_request(task_id);
    delete_persisted_transfer_request(task_id);
}

/// Drops the page-local body after the matching upload commits its terminal state.
fn forget_transfer_request(task_id: &str) {
    TRANSFER_REQUESTS.with(|requests| {
        requests.borrow_mut().remove(task_id);
    });
}

fn report_progress(callback: &Option<js_sys::Function>, current: u64, total: u64) {
    if let Some(listener) = callback {
        let _ = listener.call2(
            &JsValue::NULL,
            &JsValue::from(current),
            &JsValue::from(total),
        );
    }
}

fn store_file(file_id: String, data: Vec<u8>) {
    FILE_STORE.with(|store| {
        store.borrow_mut().insert(file_id, data);
    });
}

fn load_file(file_id: &str) -> Option<Vec<u8>> {
    FILE_STORE.with(|store| store.borrow().get(file_id).cloned())
}

fn remove_file(file_id: &str) {
    FILE_STORE.with(|store| {
        store.borrow_mut().remove(file_id);
    });
}

fn list_file_ids() -> Vec<String> {
    FILE_STORE.with(|store| store.borrow().keys().cloned().collect())
}

fn sanitize_variant_component(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn parse_optional_json(value: Option<String>) -> Result<Option<serde_json::Value>, JsValue> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return Ok(None);
    }
    serde_json::from_str(trimmed)
        .map(Some)
        .map_err(|err| to_js_error("InvalidInput", format!("invalid json: {err}")))
}

fn parse_wasm_file_variant_spec(
    value: Option<String>,
) -> Result<Option<WasmFileVariantSpec>, JsValue> {
    let Some(json) = parse_optional_json(value)? else {
        return Ok(None);
    };
    if json.is_null() {
        return Ok(None);
    }
    let object = json
        .as_object()
        .ok_or_else(|| to_js_error("InvalidInput", "variant_json must be an object"))?;
    let kind = object
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or("original")
        .trim()
        .to_ascii_lowercase();
    let normalized_kind = match kind.as_str() {
        "" | "original" => "original".to_string(),
        "center_crop" | "centercrop" | "crop" => "center_crop".to_string(),
        "compress" => "compress".to_string(),
        custom => custom.to_string(),
    };
    let width = object
        .get("width")
        .and_then(|value| value.as_u64())
        .map(u32::try_from)
        .transpose()
        .map_err(|_| to_js_error("InvalidInput", "width is out of range"))?;
    let height = object
        .get("height")
        .and_then(|value| value.as_u64())
        .map(u32::try_from)
        .transpose()
        .map_err(|_| to_js_error("InvalidInput", "height is out of range"))?;
    let quality = object
        .get("quality")
        .and_then(|value| value.as_u64())
        .map(u8::try_from)
        .transpose()
        .map_err(|_| to_js_error("InvalidInput", "quality is out of range"))?;
    let format = object
        .get("format")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    if normalized_kind == "center_crop" && (width.is_none() || height.is_none()) {
        return Err(to_js_error(
            "InvalidInput",
            "center_crop variant requires width and height",
        ));
    }
    Ok(Some(WasmFileVariantSpec {
        kind: normalized_kind,
        width,
        height,
        format,
        quality,
    }))
}

fn parse_wasm_cache_lookup_options(
    value: Option<String>,
) -> Result<WasmCacheLookupOptions, JsValue> {
    let Some(json) = parse_optional_json(value)? else {
        return Ok(WasmCacheLookupOptions::default());
    };
    if json.is_null() {
        return Ok(WasmCacheLookupOptions::default());
    }
    let object = json
        .as_object()
        .ok_or_else(|| to_js_error("InvalidInput", "options_json must be an object"))?;
    Ok(WasmCacheLookupOptions {
        force_refresh: object
            .get("force_refresh")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
    })
}

fn parse_wasm_file_access_options(value: Option<String>) -> Result<WasmFileAccessOptions, JsValue> {
    let Some(json) = parse_optional_json(value)? else {
        return Ok(WasmFileAccessOptions::default());
    };
    if json.is_null() {
        return Ok(WasmFileAccessOptions::default());
    }
    let object = json
        .as_object()
        .ok_or_else(|| to_js_error("InvalidInput", "file options_json must be an object"))?;
    let lookup = WasmCacheLookupOptions {
        force_refresh: object
            .get("force_refresh")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
    };
    let variant = object
        .get("variant")
        .cloned()
        .map(|value| parse_wasm_file_variant_spec(Some(value.to_string())))
        .transpose()?
        .flatten();
    Ok(WasmFileAccessOptions { lookup, variant })
}

fn parse_wasm_media_access_options(
    value: Option<String>,
) -> Result<WasmMediaAccessOptions, JsValue> {
    let Some(json) = parse_optional_json(value)? else {
        return Ok(WasmMediaAccessOptions::default());
    };
    if json.is_null() {
        return Ok(WasmMediaAccessOptions::default());
    }
    let object = json
        .as_object()
        .ok_or_else(|| to_js_error("InvalidInput", "media options_json must be an object"))?;
    let file_options = object
        .get("file")
        .cloned()
        .map(|value| parse_wasm_file_access_options(Some(value.to_string())))
        .transpose()?
        .unwrap_or_default();
    let mode = object
        .get("mode")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("PrimaryAndCover")
        .to_string();
    let cover_file_id = object
        .get("cover_file_id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);

    Ok(WasmMediaAccessOptions {
        file: file_options,
        mode,
        cover_file_id,
    })
}

fn parse_wasm_video_cover_upload_options(
    value: Option<&str>,
) -> Result<WasmVideoCoverUploadOptions, JsValue> {
    let Some(raw) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(WasmVideoCoverUploadOptions::default());
    };
    let json: serde_json::Value = serde_json::from_str(raw)
        .map_err(|err| to_js_error("InvalidInput", format!("options_json parse failed: {err}")))?;
    if json.is_null() {
        return Ok(WasmVideoCoverUploadOptions::default());
    }
    let object = json
        .as_object()
        .ok_or_else(|| to_js_error("InvalidInput", "options_json must be an object"))?;
    let cover = object.get("cover").unwrap_or(&json);
    let mut options = WasmVideoCoverUploadOptions::default();
    if let Some(value) = cover.get("cover_time_ms").and_then(|value| value.as_u64()) {
        options.cover_time_ms = value;
    }
    if let Some(value) = cover.get("cover_quality").and_then(|value| value.as_u64()) {
        options.cover_quality = u8::try_from(value).unwrap_or(u8::MAX);
    }
    if let Some(value) = cover
        .get("cover_format")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        options.cover_format = value.to_string();
    }
    if let Some(value) = cover
        .get("cover_source")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        options.cover_source = value.to_string();
    }
    if let Some(value) = cover
        .get("max_cover_output_bytes")
        .and_then(|value| value.as_u64())
    {
        options.max_cover_output_bytes = Some(value);
    }
    if let Some(value) = cover
        .get("cover_time_tolerance_ms")
        .and_then(|value| value.as_u64())
    {
        options.cover_time_tolerance_ms = Some(value);
    }
    Ok(options)
}

fn wasm_video_cover_params_json(options: &WasmVideoCoverUploadOptions) -> String {
    serde_json::json!({
        "cover_time_ms": options.cover_time_ms,
        "cover_quality": options.cover_quality.clamp(1, 100),
        "cover_format": options.cover_format,
        "cover_source": options.cover_source,
        "max_cover_output_bytes": options.max_cover_output_bytes,
        "cover_time_tolerance_ms": options.cover_time_tolerance_ms,
    })
    .to_string()
}

fn expected_cover_mime_type(format: &str) -> Option<&'static str> {
    match format.trim().to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn stable_u64_hash(value: &str) -> u64 {
    let digest = Sha256::digest(value.as_bytes());
    u64::from_be_bytes(digest[0..8].try_into().expect("sha256 digest has 32 bytes"))
}

fn source_uuid_from_local_ids(video_local_file_id: &str, cover_local_file_id: &str) -> String {
    let seed = format!("{}:{}", video_local_file_id, cover_local_file_id);
    let digest = Sha256::digest(seed.as_bytes());
    bytes_to_lower_hex(&digest[..16])
}

fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0F) as usize] as char);
    }
    output
}

fn wasm_variant_key(variant: &WasmFileVariantSpec) -> String {
    if variant.kind == "original" {
        return "original".to_string();
    }
    let mut parts = vec![sanitize_variant_component(&variant.kind)];
    if let (Some(width), Some(height)) = (variant.width, variant.height) {
        parts.push(format!("{}x{}", width, height));
    }
    if let Some(format) = variant
        .format
        .as_ref()
        .filter(|format| !format.trim().is_empty())
    {
        parts.push(sanitize_variant_component(format));
    }
    if let Some(quality) = variant.quality {
        parts.push(format!("q{}", quality.clamp(1, 100)));
    }
    parts.join(":")
}

fn wasm_derived_file_id(source_file_id: &str, variant: &WasmFileVariantSpec) -> String {
    if variant.kind == "original" {
        return source_file_id.to_string();
    }
    format!(
        "{}__variant_{}",
        source_file_id,
        sanitize_variant_component(&wasm_variant_key(variant))
    )
}

fn cached_handle_to_js(handle: WasmCachedFileHandle) -> Result<JsValue, JsValue> {
    serde_wasm_bindgen::to_value(&handle).map_err(|err| {
        to_js_error(
            "SerializationError",
            format!("cached handle serialization failed: {err}"),
        )
    })
}

fn wasm_usable_file_handle(handle: WasmCachedFileHandle) -> WasmUsableFileHandle {
    WasmUsableFileHandle {
        handle_id: format!("wasm:{}", handle.file_id),
        file_id: handle.file_id,
        source_file_id: handle.source_file_id,
        variant_key: handle.variant_key,
        local_path: handle.local_path,
        mime_type: handle.mime_type,
        size: handle.size,
        cache_hit: handle.cache_hit,
        cache_state: handle.cache_state,
        cache_content_state: "plaintext".to_string(),
        is_temporary: false,
        expires_at: None,
    }
}

fn wasm_file_upload_result(
    local_file_id: &str,
    server_file_id: &str,
    data_len: usize,
    cache_hit: bool,
) -> WasmFileUploadResult {
    WasmFileUploadResult {
        local_file_id: local_file_id.to_string(),
        server_file_id: server_file_id.to_string(),
        cached_handle: wasm_cached_file_handle(
            local_file_id,
            local_file_id,
            "original",
            data_len,
            cache_hit,
        ),
        upload_task_id: None,
        encryption_info: None,
        md5: None,
        size: data_len as u64,
        cache_state: "completed".to_string(),
    }
}

/// Identifies the queue slot and optional original filename of a cached upload.
struct ResourceUpload<'a> {
    task_id: &'a str,
    slot: resource_inputs::Slot,
    filename: Option<&'a str>,
}

async fn upload_cached_file_result(
    manager: &FileManager,
    local_file_id: &str,
    progress_callback: Option<js_sys::Function>,
    resource: Option<ResourceUpload<'_>>,
) -> Result<WasmFileUploadResult, JsValue> {
    let data = load_file(local_file_id).ok_or_else(|| {
        to_js_error(
            "NotFound",
            format!("cached file '{}' was not found", local_file_id),
        )
    })?;
    let (operation_id, attempt_id) =
        if let Some(task_id) = resource.as_ref().map(|resource| resource.task_id) {
            let attempt = ACTIVE_TRANSFER_ATTEMPTS
                .with(|attempts| attempts.borrow().get(task_id).cloned())
                .ok_or_else(|| js_abort_error(task_id))?;
            (task_id.to_owned(), attempt)
        } else {
            (
                format!("upload_cached:{local_file_id}"),
                uuid::Uuid::new_v4().to_string(),
            )
        };
    let server_file_id = upload_file_impl(
        manager.file_client.api_endpoint.clone(),
        Rc::clone(&manager.file_client.auth_state),
        manager.file_client.http_client.clone(),
        data.clone(),
        resource
            .as_ref()
            .and_then(|resource| resource.filename)
            .unwrap_or(local_file_id)
            .to_string(),
        manager.file_client.app_id(),
        operation_id,
        attempt_id,
        progress_callback,
        resource.map(|resource| resource.slot),
    )
    .await?;
    manager
        .cache_size
        .store(file_store_size_bytes(), Ordering::Relaxed);
    Ok(wasm_file_upload_result(
        local_file_id,
        &server_file_id,
        data.len(),
        true,
    ))
}

fn to_js_serialized<T: Serialize>(value: &T, label: &str) -> Result<JsValue, JsValue> {
    serde_wasm_bindgen::to_value(value).map_err(|err| {
        to_js_error(
            "SerializationError",
            format!("{label} serialization failed: {err}"),
        )
    })
}

fn wasm_cached_file_handle(
    file_id: &str,
    source_file_id: &str,
    variant_key: &str,
    data_len: usize,
    cache_hit: bool,
) -> WasmCachedFileHandle {
    WasmCachedFileHandle {
        file_id: file_id.to_string(),
        source_file_id: source_file_id.to_string(),
        variant_key: variant_key.to_string(),
        local_path: format!("wasm://cache/{file_id}"),
        mime_type: None,
        size: data_len as u64,
        cache_hit,
        cache_state: "completed".to_string(),
        from_negative_cache: false,
    }
}

fn mark_operation_cancelled(operation_id: String) {
    CANCELLED_OPERATIONS.with(|ops| {
        ops.borrow_mut().insert(operation_id);
    });
}

fn mark_operation_paused(operation_id: String) {
    PAUSED_OPERATIONS.with(|ops| {
        ops.borrow_mut().insert(operation_id);
    });
}

pub(crate) fn cancel_file_operation(operation_id: String) {
    mark_operation_cancelled(operation_id);
}

fn register_running_operation(operation_id: &str, attempt_id: String, abort_handle: AbortHandle) {
    ACTIVE_TRANSFER_ATTEMPTS.with(|attempts| {
        attempts
            .borrow_mut()
            .insert(operation_id.to_string(), attempt_id.clone());
    });
    RUNNING_OPERATIONS.with(|ops| {
        ops.borrow_mut()
            .insert(operation_id.to_string(), (attempt_id, abort_handle));
    });
}

fn unregister_running_operation_if_current(operation_id: &str, attempt_id: &str) {
    RUNNING_OPERATIONS.with(|ops| {
        let should_remove = ops
            .borrow()
            .get(operation_id)
            .map(|(running_attempt, _)| running_attempt == attempt_id)
            .unwrap_or(false);
        if should_remove {
            ops.borrow_mut().remove(operation_id);
        }
    });
    ACTIVE_TRANSFER_ATTEMPTS.with(|attempts| {
        let should_remove = attempts
            .borrow()
            .get(operation_id)
            .map(|active_attempt| active_attempt == attempt_id)
            .unwrap_or(false);
        if should_remove {
            attempts.borrow_mut().remove(operation_id);
        }
    });
    RUNNING_BROWSER_ABORTS.with(|ops| {
        let should_remove = ops
            .borrow()
            .get(operation_id)
            .map(|(running_attempt, _)| running_attempt == attempt_id)
            .unwrap_or(false);
        if should_remove {
            ops.borrow_mut().remove(operation_id);
        }
    });
}

fn abort_running_operation(operation_id: &str) {
    RUNNING_BROWSER_ABORTS.with(|ops| {
        if let Some((_, controller)) = ops.borrow_mut().remove(operation_id) {
            controller.abort();
        }
    });
    RUNNING_OPERATIONS.with(|ops| {
        if let Some((_, handle)) = ops.borrow_mut().remove(operation_id) {
            handle.abort();
        }
    });
}

fn register_browser_abort_controller(
    operation_id: &str,
    attempt_id: &str,
    controller: AbortController,
) {
    RUNNING_BROWSER_ABORTS.with(|ops| {
        ops.borrow_mut().insert(
            operation_id.to_string(),
            (attempt_id.to_string(), controller),
        );
    });
}

fn is_current_transfer_attempt(operation_id: &str, attempt_id: &str) -> bool {
    ACTIVE_TRANSFER_ATTEMPTS.with(|attempts| {
        attempts
            .borrow()
            .get(operation_id)
            .map(|active_attempt| active_attempt == attempt_id)
            .unwrap_or(false)
    })
}

fn is_operation_cancelled(operation_id: &str) -> bool {
    CANCELLED_OPERATIONS.with(|ops| ops.borrow().contains(operation_id))
}

fn is_operation_paused(operation_id: &str) -> bool {
    PAUSED_OPERATIONS.with(|ops| ops.borrow().contains(operation_id))
}

fn clear_operation_cancelled(operation_id: &str) {
    CANCELLED_OPERATIONS.with(|ops| {
        ops.borrow_mut().remove(operation_id);
    });
}

fn clear_operation_paused(operation_id: &str) {
    PAUSED_OPERATIONS.with(|ops| {
        ops.borrow_mut().remove(operation_id);
    });
}

/// Exposes an admitted or restored transfer to the current page.
fn insert_transfer_task(snapshot: WasmTransferTaskSnapshot) {
    TRANSFER_TASKS.with(|tasks| {
        tasks
            .borrow_mut()
            .insert(snapshot.task_id.clone(), snapshot);
    });
}

fn new_resource_task(kind: &str) -> WasmFileResourceTaskSnapshot {
    let now = js_sys::Date::now() as i64;
    WasmFileResourceTaskSnapshot {
        task_id: format!("resource:{}", uuid::Uuid::new_v4()),
        app_id: None,
        queue_generation: None,
        kind: kind.to_string(),
        status: "pending".to_string(),
        stage: Some("prepare".to_string()),
        local_file_id: None,
        server_file_id: None,
        child_transfer_task_id: None,
        output_json: None,
        transferred_bytes: 0,
        total_bytes: 0,
        error_code: None,
        error_message: None,
        created_at: now,
        updated_at: now,
    }
}

/// Exposes an admitted or restored resource task to the current page.
fn insert_resource_task(snapshot: WasmFileResourceTaskSnapshot) {
    RESOURCE_TASKS.with(|tasks| {
        tasks
            .borrow_mut()
            .insert(snapshot.task_id.clone(), snapshot);
    });
}

fn store_resource_request(task_id: &str, request: WasmFileResourceRequest) {
    if resource_task_snapshot(task_id).is_some_and(|task| !task.uploads()) {
        persist_resource_request(task_id, &request);
    }
    RESOURCE_REQUESTS.with(|requests| {
        requests.borrow_mut().insert(task_id.to_string(), request);
    });
}

fn load_resource_request(task_id: &str) -> Option<WasmFileResourceRequest> {
    RESOURCE_REQUESTS.with(|requests| requests.borrow().get(task_id).cloned())
}

fn resource_task_snapshot(task_id: &str) -> Option<WasmFileResourceTaskSnapshot> {
    RESOURCE_TASKS.with(|tasks| tasks.borrow().get(task_id).cloned())
}

/// Looks up a high-level task only through its own application's manager.
fn app_resource_task(app_id: i64, task_id: &str) -> Option<WasmFileResourceTaskSnapshot> {
    resource_task_snapshot(task_id).filter(|task| task.app_id() == Some(app_id))
}

fn list_resource_task_snapshots(app_id: i64) -> Vec<WasmFileResourceTaskSnapshot> {
    RESOURCE_TASKS.with(|tasks| {
        let mut snapshots = tasks
            .borrow()
            .values()
            .filter(|task| task.app_id() == Some(app_id))
            .cloned()
            .collect::<Vec<_>>();
        snapshots.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        snapshots
    })
}

fn update_resource_task(
    task_id: &str,
    update: impl FnOnce(&mut WasmFileResourceTaskSnapshot),
) -> Option<WasmFileResourceTaskSnapshot> {
    let snapshot = change_resource_task(task_id, update)?;
    persist_resource_task(&snapshot);
    Some(snapshot)
}

/// Changes resource state in memory and returns the exact snapshot for persistence.
fn change_resource_task(
    task_id: &str,
    update: impl FnOnce(&mut WasmFileResourceTaskSnapshot),
) -> Option<WasmFileResourceTaskSnapshot> {
    RESOURCE_TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let task = tasks.get_mut(task_id)?;
        update(task);
        task.updated_at = js_sys::Date::now() as i64;
        Some(task.clone())
    })
}

fn update_transfer_task_status(task_id: &str, status: &str) {
    if let Some(task) = change_transfer_task_status(task_id, status) {
        persist_transfer_task(&task);
    }
}

/// Changes a direct transfer state in memory and returns the snapshot to save.
fn change_transfer_task_status(task_id: &str, status: &str) -> Option<WasmTransferTaskSnapshot> {
    TRANSFER_TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let task = tasks.get_mut(task_id)?;
        let current = task.status.as_str();
        let worker_terminal_update = matches!(status, "completed" | "failed");
        if worker_terminal_update && matches!(current, "cancelled" | "paused") {
            return None;
        }
        task.status = status.to_string();
        Some(task.clone())
    })
}

fn clear_transfer_task_failure(task_id: &str) {
    let mut persisted = None;
    TRANSFER_TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let Some(task) = tasks.get_mut(task_id) else {
            return;
        };
        task.failure_code = None;
        persisted = Some(task.clone());
    });
    if let Some(task) = persisted {
        persist_transfer_task(&task);
    }
}

/// Marks a transfer task as failed after its worker finished with an error.
///
/// A worker result must never override a user decision. When the task is
/// already `cancelled` or `paused`, the late failure is ignored. This
/// matches `complete_transfer_task` and `update_transfer_task_status`.
/// SDK-FIX 2: before this guard, cancelling a running upload aborted the
/// worker, whose `Aborted` result then overwrote `cancelled` with `failed`.
fn fail_transfer_task_with_code(task_id: &str, failure_code: Option<&str>) {
    let mut persisted = None;
    TRANSFER_TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let Some(task) = tasks.get_mut(task_id) else {
            return;
        };
        if matches!(task.status.as_str(), "cancelled" | "paused") {
            tracing::debug!(
                task_id,
                status = task.status.as_str(),
                "fail_transfer_task: ignoring late worker failure"
            );
            return;
        }
        task.status = "failed".to_string();
        task.failure_code = failure_code.map(str::to_string);
        persisted = Some(task.clone());
    });
    if let Some(task) = persisted {
        persist_transfer_task(&task);
    }
}

fn complete_transfer_task(task_id: &str, file_id: Option<String>, local_path: Option<String>) {
    let mut persisted = None;
    TRANSFER_TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let Some(task) = tasks.get_mut(task_id) else {
            return;
        };
        if matches!(task.status.as_str(), "cancelled" | "paused") {
            return;
        }
        if file_id.is_some() {
            task.file_id = file_id;
        }
        if local_path.is_some() {
            task.local_path = local_path;
        }
        task.status = "completed".to_string();
        task.failure_code = None;
        persisted = Some(task.clone());
    });
    if let Some(task) = persisted {
        persist_transfer_task(&task);
        if task.kind == "upload" {
            forget_transfer_request(task_id);
        } else {
            release_transfer_request(task_id);
        }
    }
}

fn fail_transfer_task(task_id: &str) {
    fail_transfer_task_with_code(task_id, None);
}

fn failure_code_from_js_error(err: &JsValue) -> Option<&'static str> {
    let kind = Reflect::get(err, &JsValue::from_str("kind"))
        .ok()
        .and_then(|value| value.as_string())
        .or_else(|| {
            Reflect::get(err, &JsValue::from_str("type"))
                .ok()
                .and_then(|value| value.as_string())
        })
        .or_else(|| {
            Reflect::get(err, &JsValue::from_str("name"))
                .ok()
                .and_then(|value| value.as_string())
        });
    match kind.as_deref() {
        Some("NotFound") | Some("not_found") => Some("not_found"),
        Some("Unsupported") | Some("unsupported") => Some("unsupported"),
        _ => None,
    }
}

fn transfer_task_snapshot(task_id: &str) -> Option<WasmTransferTaskSnapshot> {
    TRANSFER_TASKS.with(|tasks| tasks.borrow().get(task_id).cloned())
}

/// Looks up a public transfer only within the caller's application queue.
fn app_transfer_task(app_id: i64, task_id: &str) -> Option<WasmTransferTaskSnapshot> {
    transfer_task_snapshot(task_id).filter(|task| task.app_id() == Some(app_id))
}

fn list_transfer_task_snapshots(
    app_id: i64,
    kind: Option<&str>,
    status: Option<&str>,
) -> Vec<WasmTransferTaskSnapshot> {
    TRANSFER_TASKS.with(|tasks| {
        let mut snapshots: Vec<WasmTransferTaskSnapshot> = tasks
            .borrow()
            .values()
            .filter(|task| task.app_id() == Some(app_id))
            .filter(|task| kind.map_or(true, |expected| task.kind == expected))
            .filter(|task| status.map_or(true, |expected| task.status == expected))
            .cloned()
            .collect();
        snapshots.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        snapshots
    })
}

fn find_existing_download_task_id(app_id: i64, dedupe_key: &str) -> Option<String> {
    TRANSFER_TASKS.with(|tasks| {
        tasks
            .borrow()
            .values()
            .find(|task| {
                task.app_id() == Some(app_id)
                    && task.kind == "download"
                    && task.dedupe_key.as_deref() == Some(dedupe_key)
                    && (matches!(
                        task.status.as_str(),
                        "pending" | "running" | "paused" | "pausing"
                    ) || (task.status == "failed"
                        && task.failure_code.as_deref() == Some("not_found")))
            })
            .map(|task| task.task_id.clone())
    })
}

fn restored_transfer_snapshot(mut snapshot: WasmTransferTaskSnapshot) -> WasmTransferTaskSnapshot {
    if matches!(snapshot.status.as_str(), "pending" | "running") {
        snapshot.status = "paused".to_string();
    }
    snapshot
}

fn store_transfer_request(task_id: &str, request: WasmTransferRequest) {
    if request.kind != "upload" {
        persist_transfer_request(task_id, &request);
    }
    TRANSFER_REQUESTS.with(|requests| {
        requests.borrow_mut().insert(task_id.to_string(), request);
    });
}

fn load_transfer_request(task_id: &str) -> Option<WasmTransferRequest> {
    TRANSFER_REQUESTS.with(|requests| requests.borrow().get(task_id).cloned())
}

fn has_transfer_request(task_id: &str) -> bool {
    TRANSFER_REQUESTS.with(|requests| requests.borrow().contains_key(task_id))
}

/// Applies a scheduler operation to one application's upload or download queue.
fn with_transfer_queue<R>(app_id: i64, kind: &str, f: impl FnOnce(&mut TransferQueue) -> R) -> R {
    TRANSFER_QUEUES.with(|queues| {
        let mut queues = queues.borrow_mut();
        let queue = queues
            .entry((app_id, kind.to_string()))
            .or_insert_with(|| TransferQueue {
                pending: VecDeque::new(),
                paused: false,
                concurrency: 2,
            });
        f(queue)
    })
}

fn enqueue_pending_task(app_id: i64, kind: &str, task_id: String) {
    with_transfer_queue(app_id, kind, |queue| {
        if !queue.pending.iter().any(|id| id == &task_id) {
            queue.pending.push_back(task_id);
        }
    });
}

fn remove_pending_task(app_id: i64, kind: &str, task_id: &str) {
    with_transfer_queue(app_id, kind, |queue| {
        queue.pending.retain(|id| id != task_id);
    });
}

fn running_count_for_kind(app_id: i64, kind: &str) -> usize {
    TRANSFER_TASKS.with(|tasks| {
        tasks
            .borrow()
            .values()
            .filter(|task| {
                task.app_id() == Some(app_id) && task.kind == kind && task.status == "running"
            })
            .count()
    })
}

fn pop_next_dispatchable_task(app_id: i64, kind: &str) -> Option<String> {
    with_transfer_queue(app_id, kind, |queue| {
        if queue.paused || running_count_for_kind(app_id, kind) >= queue.concurrency {
            return None;
        }
        while let Some(task_id) = queue.pending.pop_front() {
            let should_dispatch = TRANSFER_TASKS.with(|tasks| {
                tasks
                    .borrow()
                    .get(&task_id)
                    .map(|task| task.app_id() == Some(app_id) && task.status == "pending")
                    .unwrap_or(false)
            });
            if should_dispatch {
                return Some(task_id);
            }
        }
        None
    })
}

#[cfg(test)]
fn reset_file_transfer_test_state() {
    FILE_STORE.with(|store| store.borrow_mut().clear());
    CANCELLED_OPERATIONS.with(|ops| ops.borrow_mut().clear());
    PAUSED_OPERATIONS.with(|ops| ops.borrow_mut().clear());
    TRANSFER_TASKS.with(|tasks| tasks.borrow_mut().clear());
    TRANSFER_REQUESTS.with(|requests| requests.borrow_mut().clear());
    RESOURCE_TASKS.with(|tasks| tasks.borrow_mut().clear());
    RESOURCE_REQUESTS.with(|requests| requests.borrow_mut().clear());
    TRANSFER_QUEUES.with(|queues| queues.borrow_mut().clear());
    APP_TRANSFER_STORAGE.with(|storage| storage.borrow_mut().clear());
    RUNNING_OPERATIONS.with(|ops| ops.borrow_mut().clear());
    RUNNING_BROWSER_ABORTS.with(|ops| ops.borrow_mut().clear());
    ACTIVE_TRANSFER_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());
    MEDIA_ENGINE.with(|engine| *engine.borrow_mut() = None);
    MEDIA_TASKS.with(|tasks| tasks.borrow_mut().clear());
    FILE_SEND_RECORDS.with(|records| records.borrow_mut().clear());
}

async fn run_progress_loop(
    operation_id: &str,
    total_size: u64,
    callback: &Option<js_sys::Function>,
) -> Result<(), JsValue> {
    report_progress(callback, 0, total_size);
    if total_size == 0 {
        clear_operation_cancelled(operation_id);
        return Ok(());
    }

    let step = (total_size / 8).max(1);
    let mut current = 0u64;
    while current < total_size {
        if is_operation_cancelled(operation_id) {
            clear_operation_cancelled(operation_id);
            return Err(to_js_error(
                "OperationCancelled",
                format!("Operation '{}' was cancelled", operation_id),
            ));
        }
        if is_operation_paused(operation_id) {
            clear_operation_paused(operation_id);
            return Err(to_js_error(
                "OperationPaused",
                format!("Operation '{}' was paused", operation_id),
            ));
        }

        current = current.saturating_add(step).min(total_size);
        report_progress(callback, current, total_size);
        tokio::task::yield_now().await;
    }

    clear_operation_cancelled(operation_id);
    Ok(())
}

fn bytes_to_uint8_array(data: &[u8]) -> Uint8Array {
    let output = Uint8Array::new_with_length(data.len() as u32);
    output.copy_from(data);
    output
}

fn file_store_size_bytes() -> u64 {
    FILE_STORE.with(|store| store.borrow().values().map(|v| v.len() as u64).sum::<u64>())
}

fn remove_file_send_records_for_file_id(file_id: &str) -> usize {
    FILE_SEND_RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        let before = records.len();
        records.retain(|_, record| record.file_id != file_id);
        before.saturating_sub(records.len())
    })
}

fn file_id_from_wasm_cache_path(path: &str) -> Option<&str> {
    let file_id = path.strip_prefix("wasm://cache/")?;
    if file_id.trim().is_empty() {
        None
    } else {
        Some(file_id)
    }
}

fn set_object_property(target: &Object, key: &str, value: &JsValue) -> Result<(), JsValue> {
    Reflect::set(target, &JsValue::from_str(key), value).map(|_| ())
}

async fn save_bytes_with_file_picker(
    data: Vec<u8>,
    suggested_name: Option<String>,
    mime_type: Option<String>,
) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or_else(|| {
        to_js_error(
            "Unsupported",
            "File System Access API requires a browser window",
        )
    })?;
    let picker =
        Reflect::get(window.as_ref(), &JsValue::from_str("showSaveFilePicker")).map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("failed to read showSaveFilePicker: {:?}", err),
            )
        })?;
    if picker.is_undefined() || picker.is_null() {
        return Err(to_js_error(
            "Unsupported",
            "showSaveFilePicker is not available in this browser",
        ));
    }
    let picker = picker.dyn_into::<Function>().map_err(|_| {
        to_js_error(
            "Unsupported",
            "showSaveFilePicker is not callable in this browser",
        )
    })?;

    let options = Object::new();
    if let Some(name) = suggested_name
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        set_object_property(&options, "suggestedName", &JsValue::from_str(name))?;
    }
    if let Some(mime_type) = mime_type
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        let type_entry = Object::new();
        set_object_property(
            &type_entry,
            "description",
            &JsValue::from_str("Cached file"),
        )?;
        let accept = Object::new();
        let extensions = js_sys::Array::new();
        extensions.push(&JsValue::from_str(".bin"));
        set_object_property(&accept, mime_type, extensions.as_ref())?;
        set_object_property(&type_entry, "accept", accept.as_ref())?;
        let types = js_sys::Array::new();
        types.push(type_entry.as_ref());
        set_object_property(&options, "types", types.as_ref())?;
    }

    let handle_value = picker
        .call1(window.as_ref(), options.as_ref())
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("showSaveFilePicker failed: {:?}", err),
            )
        })?;
    let handle_promise = Promise::from(handle_value);
    let handle = wasm_bindgen_futures::JsFuture::from(handle_promise)
        .await
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("save file picker rejected: {:?}", err),
            )
        })?;

    let create_writable = Reflect::get(&handle, &JsValue::from_str("createWritable"))
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("failed to read createWritable: {:?}", err),
            )
        })?
        .dyn_into::<Function>()
        .map_err(|_| to_js_error("FileOperationError", "createWritable is not callable"))?;
    let writable_value = create_writable.call0(&handle).map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("createWritable failed: {:?}", err),
        )
    })?;
    let writable = wasm_bindgen_futures::JsFuture::from(Promise::from(writable_value))
        .await
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("createWritable rejected: {:?}", err),
            )
        })?;

    let bytes = bytes_to_uint8_array(&data);
    let write = Reflect::get(&writable, &JsValue::from_str("write"))
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("failed to read writable.write: {:?}", err),
            )
        })?
        .dyn_into::<Function>()
        .map_err(|_| to_js_error("FileOperationError", "writable.write is not callable"))?;
    let write_value = write.call1(&writable, bytes.as_ref()).map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("writable.write failed: {:?}", err),
        )
    })?;
    wasm_bindgen_futures::JsFuture::from(Promise::from(write_value))
        .await
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("writable.write rejected: {:?}", err),
            )
        })?;

    let close = Reflect::get(&writable, &JsValue::from_str("close"))
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("failed to read writable.close: {:?}", err),
            )
        })?
        .dyn_into::<Function>()
        .map_err(|_| to_js_error("FileOperationError", "writable.close is not callable"))?;
    let close_value = close.call0(&writable).map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("writable.close failed: {:?}", err),
        )
    })?;
    wasm_bindgen_futures::JsFuture::from(Promise::from(close_value))
        .await
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("writable.close rejected: {:?}", err),
            )
        })?;

    Ok(())
}

fn auth_snapshot(auth_state: &Rc<RefCell<crate::auth::AuthState>>) -> (Option<String>, bool) {
    let auth = auth_state.borrow();
    (auth.token.clone(), auth.authenticated)
}

fn normalized_endpoint(api_endpoint: &str) -> String {
    api_endpoint.trim_end_matches('/').to_string()
}

fn browser_window() -> Result<web_sys::Window, JsValue> {
    web_sys::window().ok_or_else(|| to_js_error("Unsupported", "browser window is not available"))
}

fn new_abort_controller(operation_id: &str, attempt_id: &str) -> Result<AbortController, JsValue> {
    let controller = AbortController::new().map_err(|err| {
        to_js_error(
            "Unsupported",
            format!("failed to create AbortController: {:?}", err),
        )
    })?;
    register_browser_abort_controller(operation_id, attempt_id, controller.clone());
    Ok(controller)
}

fn is_abort_error(error: &JsValue) -> bool {
    if let Some(name) = Reflect::get(error, &JsValue::from_str("name"))
        .ok()
        .and_then(|value| value.as_string())
    {
        return name == "AbortError";
    }
    error
        .as_string()
        .map(|value| value.contains("AbortError"))
        .unwrap_or(false)
}

fn js_abort_error(operation_id: &str) -> JsValue {
    to_js_error(
        "OperationCancelled",
        format!("Operation '{}' was cancelled", operation_id),
    )
}

async fn fetch_with_abort(
    operation_id: &str,
    attempt_id: &str,
    url: &str,
    init: &RequestInit,
) -> Result<Response, JsValue> {
    let controller = new_abort_controller(operation_id, attempt_id)?;
    init.set_signal(Some(&controller.signal()));
    let request = Request::new_with_str_and_init(url, init).map_err(|err| {
        to_js_error(
            "NetworkError",
            format!("failed to create request: {:?}", err),
        )
    })?;
    let window = browser_window()?;
    let response_value = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|err| {
            if is_abort_error(&err) || is_operation_cancelled(operation_id) {
                clear_operation_cancelled(operation_id);
                js_abort_error(operation_id)
            } else {
                to_js_error("NetworkError", format!("fetch request failed: {:?}", err))
            }
        })?;
    response_value
        .dyn_into::<Response>()
        .map_err(|_| to_js_error("NetworkError", "fetch response object was invalid"))
}

async fn response_text(response: &Response) -> Result<String, JsValue> {
    let value = JsFuture::from(response.text().map_err(|err| {
        to_js_error(
            "NetworkError",
            format!("failed to read response text: {:?}", err),
        )
    })?)
    .await
    .map_err(|err| {
        to_js_error(
            "NetworkError",
            format!("failed to resolve response text: {:?}", err),
        )
    })?;
    Ok(value.as_string().unwrap_or_default())
}

async fn response_json(response: &Response) -> Result<serde_json::Value, JsValue> {
    let text = response_text(response).await?;
    serde_json::from_str(&text).map_err(|err| {
        to_js_error(
            "SerializationError",
            format!("invalid json response: {} body={}", err, text),
        )
    })
}

async fn response_bytes(response: &Response) -> Result<Vec<u8>, JsValue> {
    let buffer = JsFuture::from(response.array_buffer().map_err(|err| {
        to_js_error(
            "NetworkError",
            format!("failed to read response body: {:?}", err),
        )
    })?)
    .await
    .map_err(|err| {
        to_js_error(
            "NetworkError",
            format!("failed to resolve response body: {:?}", err),
        )
    })?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

async fn upload_file_impl(
    api_endpoint: String,
    auth_state: Rc<RefCell<crate::auth::AuthState>>,
    _http_client: reqwest::Client,
    data: Vec<u8>,
    filename: String,
    app_id: i64,
    operation_id: String,
    attempt_id: String,
    progress_callback: Option<js_sys::Function>,
    resource_slot: Option<resource_inputs::Slot>,
) -> Result<String, JsValue> {
    if filename.trim().is_empty() {
        return Err(to_js_error("InvalidInput", "filename cannot be empty"));
    }
    if data.is_empty() {
        return Err(to_js_error("InvalidInput", "file_data cannot be empty"));
    }

    let (token, authenticated) = auth_snapshot(&auth_state);
    let endpoint = normalized_endpoint(&api_endpoint);
    let can_use_network = authenticated && token.is_some() && !endpoint.is_empty();

    if !can_use_network {
        run_progress_loop(&operation_id, data.len() as u64, &progress_callback).await?;
        let file_id = if app_id > 0 {
            core_generate_file_id(
                app_id,
                1,
                EncryptType::None,
                ContentType::Unknown,
                "wasm-local",
            )
        } else {
            crate::utils::generate_uuid()
        };
        store_file(file_id.clone(), data);
        return Ok(file_id);
    }

    if is_operation_cancelled(&operation_id) {
        clear_operation_cancelled(&operation_id);
        return Err(to_js_error(
            "OperationCancelled",
            format!("Operation '{}' was cancelled", operation_id),
        ));
    }

    let total_size = data.len() as u64;
    let token = token.unwrap_or_default();
    if let Some(file_id) = multipart::upload_queued_if_needed(
        &endpoint,
        &token,
        &operation_id,
        &attempt_id,
        app_id,
        &filename,
        &data,
        resource_slot,
    )
    .await?
    {
        report_progress(&progress_callback, total_size, total_size);
        store_file(file_id.clone(), data);
        return Ok(file_id);
    }
    report_progress(&progress_callback, 0, total_size);
    let form = FormData::new().map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("failed to create multipart form: {:?}", err),
        )
    })?;
    form.append_with_str("filename", &filename).map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("failed to attach filename field: {:?}", err),
        )
    })?;
    if app_id > 0 {
        form.append_with_str("app_id", &app_id.to_string())
            .map_err(|err| {
                to_js_error(
                    "FileOperationError",
                    format!("failed to attach app_id field: {:?}", err),
                )
            })?;
    }
    let file_bytes = bytes_to_uint8_array(&data);
    let blob_parts = js_sys::Array::new();
    blob_parts.push(file_bytes.as_ref());
    let file_blob = Blob::new_with_u8_array_sequence(blob_parts.as_ref()).map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("failed to create upload blob: {:?}", err),
        )
    })?;
    form.append_with_blob_and_filename("file", &file_blob, &filename)
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("failed to attach file field: {:?}", err),
            )
        })?;

    let upload_url = format!("{}/api/v1/files/upload", endpoint);
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_body(form.as_ref());
    let headers = js_sys::Object::new();
    set_object_property(
        &headers,
        "Authorization",
        &JsValue::from_str(&format!("Bearer {token}")),
    )?;
    init.set_headers(headers.as_ref());

    let response = fetch_with_abort(&operation_id, &attempt_id, &upload_url, &init).await?;
    if !response.ok() {
        let status = response.status();
        let message = response_text(&response)
            .await
            .unwrap_or_else(|_| "Unknown upload error".to_string());
        return Err(to_js_error(
            "FileOperationError",
            format!("upload failed with status {}: {}", status, message),
        ));
    }

    let response_json = response_json(&response).await?;
    let file_id = response_json
        .get("file_id")
        .and_then(|v| v.as_str())
        .or_else(|| {
            response_json
                .get("data")
                .and_then(|v| v.get("file_id"))
                .and_then(|v| v.as_str())
        })
        .ok_or_else(|| to_js_error("SerializationError", "upload response missing file_id"))?
        .to_string();

    if is_operation_cancelled(&operation_id) {
        clear_operation_cancelled(&operation_id);
        return Err(to_js_error(
            "OperationCancelled",
            format!("Operation '{}' was cancelled", operation_id),
        ));
    }

    if let Some(slot) = resource_slot {
        multipart::remember_whole_resource(
            app_id,
            &operation_id,
            slot,
            &endpoint,
            &filename,
            &data,
            &file_id,
        )
        .await?;
    }
    store_file(file_id.clone(), data);
    report_progress(&progress_callback, total_size, total_size);
    clear_operation_cancelled(&operation_id);
    Ok(file_id)
}

async fn download_file_impl(
    api_endpoint: String,
    auth_state: Rc<RefCell<crate::auth::AuthState>>,
    _http_client: reqwest::Client,
    file_id: String,
    operation_id: String,
    attempt_id: String,
    progress_callback: Option<js_sys::Function>,
) -> Result<Vec<u8>, JsValue> {
    if let Some(data) = load_file(&file_id) {
        run_progress_loop(&operation_id, data.len() as u64, &progress_callback).await?;
        return Ok(data);
    }

    let (token, authenticated) = auth_snapshot(&auth_state);
    let endpoint = normalized_endpoint(&api_endpoint);
    let can_use_network = authenticated && token.is_some() && !endpoint.is_empty();
    if !can_use_network {
        return Err(to_js_error(
            "NotFound",
            format!("file '{}' was not found in wasm store", file_id),
        ));
    }

    if is_operation_cancelled(&operation_id) {
        clear_operation_cancelled(&operation_id);
        return Err(to_js_error(
            "OperationCancelled",
            format!("Operation '{}' was cancelled", operation_id),
        ));
    }

    let download_url = format!("{}/api/v1/files/{}/download", endpoint, file_id);
    let init = RequestInit::new();
    init.set_method("GET");
    let headers = js_sys::Object::new();
    set_object_property(
        &headers,
        "Authorization",
        &JsValue::from_str(&format!("Bearer {}", token.unwrap_or_default())),
    )?;
    init.set_headers(headers.as_ref());

    let response = fetch_with_abort(&operation_id, &attempt_id, &download_url, &init).await?;
    if !response.ok() {
        let status = response.status();
        let message = response_text(&response)
            .await
            .unwrap_or_else(|_| "Unknown download error".to_string());
        if status == 404 {
            return Err(to_js_error(
                "NotFound",
                format!("download file '{}' was not found: {}", file_id, message),
            ));
        }
        return Err(to_js_error(
            "FileOperationError",
            format!("download failed with status {}: {}", status, message),
        ));
    }

    report_progress(&progress_callback, 0, 0);
    let data = response_bytes(&response).await?;
    if is_operation_cancelled(&operation_id) {
        clear_operation_cancelled(&operation_id);
        return Err(js_abort_error(&operation_id));
    }
    report_progress(&progress_callback, data.len() as u64, data.len() as u64);

    store_file(file_id, data.clone());
    clear_operation_cancelled(&operation_id);
    Ok(data)
}

fn dispatch_transfer_tasks(file_client: FileClient, kind: &str) {
    let app_id = file_client.app_id();
    while let Some(task_id) = pop_next_dispatchable_task(app_id, kind) {
        let Some(request) = load_transfer_request(&task_id) else {
            fail_transfer_task(&task_id);
            continue;
        };
        update_transfer_task_status(&task_id, "running");
        let mut scheduler_client = file_client.duplicate();
        // The initiating client can be switched to another app while this task runs.
        scheduler_client.app_id = Rc::new(RefCell::new(app_id));
        let request_kind = request.kind.clone();
        let api_endpoint = file_client.api_endpoint.clone();
        let auth_state = Rc::clone(&file_client.auth_state);
        let http_client = file_client.http_client.clone();
        let operation_id = task_id.clone();
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        clear_transfer_task_failure(&operation_id);
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);
        wasm_bindgen_futures::spawn_local(async move {
            let operation_id_for_call = operation_id.clone();
            let result = match request_kind.as_str() {
                "upload" => {
                    let data = request.data.unwrap_or_default();
                    let filename = request.filename.unwrap_or_else(|| "file.bin".to_string());
                    let uploaded = Abortable::new(
                        upload_file_impl(
                            api_endpoint,
                            auth_state,
                            http_client,
                            data,
                            filename,
                            app_id,
                            operation_id_for_call,
                            attempt_id.clone(),
                            None,
                            None,
                        ),
                        abort_registration,
                    )
                    .await;
                    uploaded.map(|inner| inner.map(|file_id| (Some(file_id), None)))
                }
                "download" => {
                    let file_id = request.file_id.unwrap_or_default();
                    let output_file_id = file_id.clone();
                    let downloaded = Abortable::new(
                        download_file_impl(
                            api_endpoint,
                            auth_state,
                            http_client,
                            file_id,
                            operation_id_for_call,
                            attempt_id.clone(),
                            None,
                        ),
                        abort_registration,
                    )
                    .await;
                    downloaded.map(|inner| {
                        inner.map(|_| (None, Some(format!("wasm://cache/{}", output_file_id))))
                    })
                }
                _ => Ok(Err(to_js_error(
                    "InvalidInput",
                    format!("unknown transfer kind '{}'", request_kind),
                ))),
            };
            let is_current = is_current_transfer_attempt(&operation_id, &attempt_id);
            unregister_running_operation_if_current(&operation_id, &attempt_id);
            if !is_current {
                return;
            }
            match result {
                Ok(Ok((file_id, local_path))) => {
                    complete_transfer_task(&operation_id, file_id, local_path)
                }
                Ok(Err(err)) => {
                    fail_transfer_task_with_code(&operation_id, failure_code_from_js_error(&err))
                }
                Err(_) => fail_transfer_task(&operation_id),
            }
            dispatch_transfer_tasks(scheduler_client, &request_kind);
        });
    }
}

async fn enqueue_resource_request(
    manager: FileManager,
    mut task: WasmFileResourceTaskSnapshot,
    request: WasmFileResourceRequest,
) -> Result<WasmFileResourceTaskSnapshot, JsValue> {
    let app_id = manager.file_client.app_id();
    task.app_id = Some(app_id.to_string());
    let task_id = task.task_id.clone();
    task.stage = Some("prepare".to_string());
    if task.uploads() {
        task.queue_generation = Some(uuid::Uuid::new_v4().to_string());
        let sources = if with_app_transfer_storage(app_id, |_| ()).is_some() {
            resource_inputs::capture_request(&task_id, &request)?
        } else {
            Vec::new()
        };
        reserve_upload(
            app_id,
            task_id.clone(),
            resource_task_storage_key(&task_id),
            &task,
            Some((resource_request_storage_key(&task_id), &request)),
            None,
            sources,
        )
        .await?;
    } else {
        persist_resource_task(&task);
    }
    insert_resource_task(task.clone());
    store_resource_request(&task_id, request.clone());
    if let Some(running) = dispatch_resource_task(manager, task_id, request) {
        persist_resource_task(&running);
    }
    Ok(task)
}

fn dispatch_resource_task(
    mut manager: FileManager,
    task_id: String,
    request: WasmFileResourceRequest,
) -> Option<WasmFileResourceTaskSnapshot> {
    let app_id = manager.file_client.app_id();
    manager.file_client.app_id = Rc::new(RefCell::new(app_id));
    let attempt_id = uuid::Uuid::new_v4().to_string();
    let (abort_handle, abort_registration) = AbortHandle::new_pair();
    register_running_operation(&task_id, attempt_id.clone(), abort_handle);
    let running = change_resource_task(&task_id, |task| {
        task.status = "running".to_string();
        task.stage = Some("prepare".to_string());
        task.error_code = None;
        task.error_message = None;
    });
    wasm_bindgen_futures::spawn_local(async move {
        let result = Abortable::new(
            run_resource_request(manager, &task_id, request),
            abort_registration,
        )
        .await;
        let is_current = is_current_transfer_attempt(&task_id, &attempt_id);
        unregister_running_operation_if_current(&task_id, &attempt_id);
        let Ok(result) = result else { return };
        if !is_current {
            return;
        }
        match result {
            Ok((output_json, local_file_id, server_file_id, child_transfer_task_id)) => {
                update_resource_task(&task_id, |task| {
                    task.status = "completed".to_string();
                    task.stage = Some("completed".to_string());
                    task.output_json = Some(output_json);
                    task.local_file_id = local_file_id.or_else(|| task.local_file_id.clone());
                    task.server_file_id = server_file_id.or_else(|| task.server_file_id.clone());
                    task.child_transfer_task_id =
                        child_transfer_task_id.or_else(|| task.child_transfer_task_id.clone());
                    task.error_code = None;
                    task.error_message = None;
                });
            }
            Err(err) => {
                update_resource_task(&task_id, |task| {
                    if task.status == "cancelled" {
                        return;
                    }
                    task.status = "failed".to_string();
                    task.error_code = failure_code_from_js_error(&err).map(str::to_string);
                    task.error_message = Some(js_error_message(&err));
                });
            }
        }
    });
    running
}

async fn run_resource_request(
    manager: FileManager,
    task_id: &str,
    request: WasmFileResourceRequest,
) -> Result<(String, Option<String>, Option<String>, Option<String>), JsValue> {
    match request {
        WasmFileResourceRequest::UploadCachedFile {
            local_file_id,
            options_json: _,
            ..
        } => {
            update_resource_task(task_id, |task| {
                task.stage = Some("upload".to_string());
                task.local_file_id = Some(local_file_id.clone());
            });
            let mut result = upload_cached_file_result(
                &manager,
                &local_file_id,
                None,
                Some(ResourceUpload {
                    task_id,
                    slot: resource_inputs::Slot::Primary,
                    filename: None,
                }),
            )
            .await?;
            result.upload_task_id = Some(task_id.to_string());
            let server_file_id = result.server_file_id.clone();
            Ok((
                serde_json::to_string(&result).map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("upload result json failed: {err}"),
                    )
                })?,
                Some(local_file_id),
                Some(server_file_id),
                None,
            ))
        }
        WasmFileResourceRequest::PrepareAndUploadFileFromBytes {
            file_data,
            filename,
            mime_type,
            upload_options_json,
        } => {
            update_resource_task(task_id, |task| {
                task.stage = Some("prepare".to_string());
                task.total_bytes = file_data.len() as u64;
            });
            let local_file_id = if let Some(id) =
                resource_task_snapshot(task_id).and_then(|task| task.local_file_id)
            {
                store_file(id.clone(), file_data);
                id
            } else {
                let value = JsFuture::from(manager.prepare_local_file_from_bytes_json(
                    &Uint8Array::from(file_data.as_slice()),
                    filename.clone(),
                    mime_type,
                ))
                .await?;
                let prepared: WasmCachedFileHandle = serde_wasm_bindgen::from_value(value)
                    .map_err(|err| {
                        to_js_error(
                            "SerializationError",
                            format!("prepared handle deserialization failed: {err}"),
                        )
                    })?;
                prepared.file_id
            };
            update_resource_task(task_id, |task| {
                task.stage = Some("upload".to_string());
                task.local_file_id = Some(local_file_id.clone());
            });
            let _ = upload_options_json;
            let mut result = upload_cached_file_result(
                &manager,
                &local_file_id,
                None,
                Some(ResourceUpload {
                    task_id,
                    slot: resource_inputs::Slot::Primary,
                    filename: Some(&filename),
                }),
            )
            .await?;
            result.upload_task_id = Some(task_id.to_string());
            let server_file_id = result.server_file_id.clone();
            Ok((
                serde_json::to_string(&result).map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("upload result json failed: {err}"),
                    )
                })?,
                Some(local_file_id),
                Some(server_file_id),
                None,
            ))
        }
        WasmFileResourceRequest::GetOrPrepareMedia {
            file_id,
            options_json,
        } => {
            update_resource_task(task_id, |task| {
                task.stage = Some("prepare_media".to_string());
                task.server_file_id = Some(file_id.clone());
            });
            let value = JsFuture::from(manager.get_or_prepare_media_json(
                file_id.clone(),
                options_json,
                None,
            ))
            .await?;
            let resource: WasmUsableMediaResource =
                serde_wasm_bindgen::from_value(value).map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("media resource deserialization failed: {err}"),
                    )
                })?;
            Ok((
                serde_json::to_string(&resource).map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("media resource json failed: {err}"),
                    )
                })?,
                None,
                Some(file_id),
                None,
            ))
        }
        WasmFileResourceRequest::PrepareAndUploadVideoWithCover {
            video_local_file_id,
            cover_local_file_id,
            options_json,
        } => {
            run_prepare_and_upload_video_with_cover_request(
                manager,
                task_id,
                video_local_file_id,
                cover_local_file_id,
                options_json,
            )
            .await
        }
        WasmFileResourceRequest::PrepareAndUploadVideoExtractingCover {
            video_local_file_id,
            options_json,
        } => {
            let cover_local_file_id =
                extract_video_cover_with_media_engine(task_id, &video_local_file_id, &options_json)
                    .await?;
            let (token, authenticated) = auth_snapshot(&manager.file_client.auth_state);
            // A generated cover only needs a transport checkpoint if it will be sent to the server.
            if authenticated
                && token.is_some()
                && !normalized_endpoint(&manager.file_client.api_endpoint).is_empty()
            {
                resource_inputs::save_generated_cover(
                    manager.file_client.app_id(),
                    task_id,
                    &cover_local_file_id,
                )
                .await?;
            }
            run_prepare_and_upload_video_with_cover_request(
                manager,
                task_id,
                video_local_file_id,
                cover_local_file_id,
                options_json,
            )
            .await
        }
    }
}

async fn run_prepare_and_upload_video_with_cover_request(
    manager: FileManager,
    task_id: &str,
    video_local_file_id: String,
    cover_local_file_id: String,
    options_json: Option<String>,
) -> Result<(String, Option<String>, Option<String>, Option<String>), JsValue> {
    run_prepare_and_upload_video_with_cover_impl(
        manager,
        Some(task_id),
        video_local_file_id,
        cover_local_file_id,
        options_json,
        None,
    )
    .await
}

async fn run_prepare_and_upload_video_with_cover_impl(
    manager: FileManager,
    task_id: Option<&str>,
    video_local_file_id: String,
    cover_local_file_id: String,
    options_json: Option<String>,
    progress_callback: Option<js_sys::Function>,
) -> Result<(String, Option<String>, Option<String>, Option<String>), JsValue> {
    let cover_options = parse_wasm_video_cover_upload_options(options_json.as_deref())?;
    let cover_params_json = wasm_video_cover_params_json(&cover_options);
    let variant_param_hash = stable_u64_hash(&cover_params_json);
    let source_uuid = source_uuid_from_local_ids(&video_local_file_id, &cover_local_file_id);
    if let Some(task_id) = task_id {
        update_resource_task(task_id, |task| {
            task.stage = Some("upload_cover".to_string());
            task.local_file_id = Some(video_local_file_id.clone());
        });
    }
    let mut cover = upload_cached_file_result(
        &manager,
        &cover_local_file_id,
        progress_callback.clone(),
        task_id.map(|task_id| ResourceUpload {
            task_id,
            slot: resource_inputs::Slot::Cover,
            filename: None,
        }),
    )
    .await?;
    if let Some(task_id) = task_id {
        update_resource_task(task_id, |task| {
            task.stage = Some("upload_video".to_string());
        });
    }
    let _ = options_json;
    let mut video = upload_cached_file_result(
        &manager,
        &video_local_file_id,
        progress_callback,
        task_id.map(|task_id| ResourceUpload {
            task_id,
            slot: resource_inputs::Slot::Primary,
            filename: None,
        }),
    )
    .await?;
    if let Some(task_id) = task_id {
        video.upload_task_id = Some(task_id.to_string());
        cover
            .upload_task_id
            .get_or_insert_with(|| task_id.to_string());
    }
    let output = serde_json::json!({
        "video": video,
        "cover": cover,
        "cover_params_json": cover_params_json,
        "variant_param_hash": variant_param_hash,
        "source_uuid": source_uuid,
        "transcode": null,
        "progress": [],
    });
    let server_file_id = output
        .get("video")
        .and_then(|value| value.get("server_file_id"))
        .and_then(|value| value.as_str())
        .map(ToOwned::to_owned);
    Ok((
        output.to_string(),
        Some(video_local_file_id),
        server_file_id,
        None,
    ))
}

async fn extract_video_cover_with_media_engine(
    task_id: &str,
    video_local_file_id: &str,
    options_json: &Option<String>,
) -> Result<String, JsValue> {
    let engine = MEDIA_ENGINE.with(|slot| slot.borrow().clone()).ok_or_else(|| {
        to_js_error(
            "Unsupported",
            "prepare_and_upload_video_extracting_cover requires FileManager.register_media_engine on Web/WASM",
        )
    })?;
    let cover_options = parse_wasm_video_cover_upload_options(options_json.as_deref())?;
    let request_json = serde_json::json!({
        "op": "extract_video_cover",
        "task_id": task_id,
        "input": {
            "kind": "cached_file",
            "file_id": video_local_file_id,
            "local_path": format!("wasm://cache/{video_local_file_id}"),
        },
        "cover": {
            "cover_time_ms": cover_options.cover_time_ms,
            "cover_quality": cover_options.cover_quality.clamp(1, 100),
            "cover_format": cover_options.cover_format,
            "cover_source": cover_options.cover_source,
        },
    })
    .to_string();
    update_resource_task(task_id, |task| {
        task.stage = Some("extract_cover".to_string());
        task.local_file_id = Some(video_local_file_id.to_string());
    });
    let result = call_media_engine(&engine, &request_json).map_err(|err| {
        to_js_error(
            "FileOperationError",
            format!("media engine cover extraction call failed: {:?}", err),
        )
    })?;
    let result = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&result))
        .await
        .map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("media engine cover extraction promise failed: {:?}", err),
            )
        })?;
    let result_json = normalize_media_engine_result_json(result)?;
    let result_value: serde_json::Value = serde_json::from_str(&result_json).map_err(|err| {
        to_js_error(
            "SerializationError",
            format!("media engine cover extraction result json parse failed: {err}"),
        )
    })?;
    let cover_local_file_id = result_value
        .get("output_file_id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            to_js_error(
                "FileOperationError",
                "media engine cover extraction result must include output_file_id",
            )
        })?
        .to_string();
    if let Some(expected_mime_type) = expected_cover_mime_type(&cover_options.cover_format) {
        if let Some(actual_mime_type) = result_value
            .get("mime_type")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if !actual_mime_type.eq_ignore_ascii_case(expected_mime_type) {
                remove_file(&cover_local_file_id);
                return Err(to_js_error(
                    "FileOperationError",
                    format!(
                        "media engine mime_type does not match requested cover_format: expected {expected_mime_type}, got {actual_mime_type}"
                    ),
                ));
            }
        }
    }
    if let Some(max_cover_output_bytes) = cover_options.max_cover_output_bytes {
        if let Some(data_len) = load_file(&cover_local_file_id).map(|data| data.len() as u64) {
            if data_len > max_cover_output_bytes {
                remove_file(&cover_local_file_id);
                return Err(to_js_error(
                    "FileOperationError",
                    format!(
                        "media engine cover output size {data_len} exceeds max_cover_output_bytes {max_cover_output_bytes}"
                    ),
                ));
            }
        }
    }
    if let Some(actual_time_ms) = result_value
        .get("actual_time_ms")
        .and_then(|value| value.as_u64())
    {
        if let Some(tolerance_ms) = cover_options.cover_time_tolerance_ms {
            let drift_ms = actual_time_ms.abs_diff(cover_options.cover_time_ms);
            if drift_ms > tolerance_ms {
                remove_file(&cover_local_file_id);
                return Err(to_js_error(
                    "FileOperationError",
                    format!(
                        "media engine actual_time_ms drift {drift_ms}ms exceeds cover_time_tolerance_ms {tolerance_ms}ms"
                    ),
                ));
            }
        }
    }
    if load_file(&cover_local_file_id).is_none() {
        return Err(to_js_error(
            "FileOperationError",
            format!(
                "media engine cover extraction did not store output bytes for '{}'",
                cover_local_file_id
            ),
        ));
    }
    Ok(cover_local_file_id)
}

fn js_error_message(err: &JsValue) -> String {
    Reflect::get(err, &JsValue::from_str("message"))
        .ok()
        .and_then(|value| value.as_string())
        .or_else(|| err.as_string())
        .unwrap_or_else(|| format!("{:?}", err))
}

/// File Client for WASM
#[wasm_bindgen]
pub struct FileClient {
    api_endpoint: String,
    auth_state: Rc<RefCell<crate::auth::AuthState>>,
    http_client: reqwest::Client,
    app_id: Rc<RefCell<i64>>,
}

impl FileClient {
    fn duplicate(&self) -> Self {
        Self {
            api_endpoint: self.api_endpoint.clone(),
            auth_state: Rc::clone(&self.auth_state),
            http_client: self.http_client.clone(),
            app_id: Rc::clone(&self.app_id),
        }
    }
}

#[wasm_bindgen]
impl FileClient {
    /// Create a new file client
    #[wasm_bindgen(constructor)]
    pub fn new(api_endpoint: String, auth_manager: &AuthManager) -> Self {
        Self {
            api_endpoint,
            auth_state: auth_manager.shared_state(),
            http_client: reqwest::Client::new(),
            app_id: Rc::new(RefCell::new(0)),
        }
    }

    /// Set the tenant/app scope propagated through file requests.
    #[wasm_bindgen]
    pub fn set_app_id(&self, app_id: i64) -> Result<(), JsValue> {
        if app_id < 0 {
            return Err(to_js_error("InvalidInput", "app_id cannot be negative"));
        }
        *self.app_id.borrow_mut() = app_id;
        Ok(())
    }

    /// Return the current tenant/app scope used by file requests.
    #[wasm_bindgen]
    pub fn app_id(&self) -> i64 {
        *self.app_id.borrow()
    }

    /// Drain diagnostic events captured by a dedicated file-transfer runtime.
    ///
    /// The current Web binding uses HTTP file transfer and does not own a file
    /// protocol runtime, so this returns an empty diagnostic array.
    #[wasm_bindgen(js_name = drainFileRuntimeDiagnostics)]
    pub fn drain_file_runtime_diagnostics(&self) -> Result<JsValue, JsValue> {
        serde_wasm_bindgen::to_value(&Vec::<WasmFileRuntimeDiagnostic>::new()).map_err(|err| {
            to_js_error(
                "SerializationError",
                format!("serialize file runtime diagnostics failed: {err}"),
            )
        })
    }

    /// Generate a Native-compatible 48-byte Base64URL file ID.
    #[wasm_bindgen]
    pub fn generate_file_id(
        &self,
        app_id: i64,
        user_id: i64,
        encrypt_type: i32,
        content_type: i32,
        bucket: String,
    ) -> Result<String, JsValue> {
        if app_id <= 0 {
            return Err(to_js_error("InvalidInput", "app_id must be positive"));
        }
        if user_id <= 0 {
            return Err(to_js_error("InvalidInput", "user_id must be positive"));
        }
        let enc = EncryptType::from_u8(encrypt_type.clamp(0, 255) as u8);
        let content = ContentType::from_u8(content_type.clamp(0, 255) as u8);
        Ok(core_generate_file_id(
            app_id, user_id, enc, content, &bucket,
        ))
    }

    /// Upload a file with progress tracking
    #[wasm_bindgen]
    pub fn upload_with_progress(
        &self,
        file_data: &Uint8Array,
        filename: String,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let api_endpoint = self.api_endpoint.clone();
        let auth_state = Rc::clone(&self.auth_state);
        let http_client = self.http_client.clone();
        let app_id = self.app_id();
        let data = file_data.to_vec();
        let operation_id = format!("upload:{}", filename);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);

        wasm_bindgen_futures::future_to_promise(async move {
            let operation_id_for_call = operation_id.clone();
            let result = Abortable::new(
                upload_file_impl(
                    api_endpoint,
                    auth_state,
                    http_client,
                    data,
                    filename,
                    app_id,
                    operation_id_for_call,
                    attempt_id.clone(),
                    progress_callback,
                    None,
                ),
                abort_registration,
            )
            .await;
            unregister_running_operation_if_current(&operation_id, &attempt_id);
            let file_id = result.map_err(|_| {
                to_js_error(
                    "OperationCancelled",
                    format!("Operation '{}' was cancelled", operation_id),
                )
            })??;
            Ok(JsValue::from_str(&file_id))
        })
    }

    /// Download a file with progress tracking
    #[wasm_bindgen]
    pub fn download_with_progress(
        &self,
        _file_id: String,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let api_endpoint = self.api_endpoint.clone();
        let auth_state = Rc::clone(&self.auth_state);
        let http_client = self.http_client.clone();
        let operation_id = format!("download:{}", _file_id);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);
        wasm_bindgen_futures::future_to_promise(async move {
            let operation_id_for_call = operation_id.clone();
            let result = Abortable::new(
                download_file_impl(
                    api_endpoint,
                    auth_state,
                    http_client,
                    _file_id,
                    operation_id_for_call,
                    attempt_id.clone(),
                    progress_callback,
                ),
                abort_registration,
            )
            .await;
            unregister_running_operation_if_current(&operation_id, &attempt_id);
            let data = result.map_err(|_| {
                to_js_error(
                    "OperationCancelled",
                    format!("Operation '{}' was cancelled", operation_id),
                )
            })??;
            Ok(bytes_to_uint8_array(&data).into())
        })
    }

    /// Cancel an ongoing operation
    ///
    /// Supported operation id patterns:
    /// - `upload:<filename>`
    /// - `upload_large:<filename>`
    /// - `download:<file_id>`
    /// - `resume:<upload_id>`
    #[wasm_bindgen]
    pub fn cancel_operation(&self, operation_id: String) -> Promise {
        mark_operation_cancelled(operation_id.clone());
        abort_running_operation(&operation_id);
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }
}

/// File Manager for WASM
#[wasm_bindgen]
pub struct FileManager {
    file_client: FileClient,
    cache_size: Arc<AtomicU64>,
}

#[wasm_bindgen]
impl FileManager {
    /// Create a new file manager
    #[wasm_bindgen(constructor)]
    pub fn new(_file_client: &FileClient) -> Self {
        Self {
            file_client: _file_client.duplicate(),
            cache_size: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Drain diagnostic events captured by a dedicated file-transfer runtime.
    #[wasm_bindgen(js_name = drainFileRuntimeDiagnostics)]
    pub fn drain_file_runtime_diagnostics(&self) -> Result<JsValue, JsValue> {
        self.file_client.drain_file_runtime_diagnostics()
    }

    /// Upload a large file with chunking
    #[wasm_bindgen]
    pub fn upload_large_file(
        &self,
        file_data: &Uint8Array,
        _filename: String,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let api_endpoint = self.file_client.api_endpoint.clone();
        let auth_state = Rc::clone(&self.file_client.auth_state);
        let http_client = self.file_client.http_client.clone();
        let app_id = self.file_client.app_id();
        let data = file_data.to_vec();
        let operation_id = format!("upload_large:{}", _filename);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);

        wasm_bindgen_futures::future_to_promise(async move {
            let operation_id_for_call = operation_id.clone();
            let result = Abortable::new(
                upload_file_impl(
                    api_endpoint,
                    auth_state,
                    http_client,
                    data,
                    _filename,
                    app_id,
                    operation_id_for_call,
                    attempt_id.clone(),
                    progress_callback,
                    None,
                ),
                abort_registration,
            )
            .await;
            unregister_running_operation_if_current(&operation_id, &attempt_id);
            let file_id = result.map_err(|_| {
                to_js_error(
                    "OperationCancelled",
                    format!("Operation '{}' was cancelled", operation_id),
                )
            })??;
            Ok(JsValue::from_str(&file_id))
        })
    }

    /// Download a file
    #[wasm_bindgen]
    pub fn download_file(
        &self,
        file_id: String,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let api_endpoint = self.file_client.api_endpoint.clone();
        let auth_state = Rc::clone(&self.file_client.auth_state);
        let http_client = self.file_client.http_client.clone();
        let operation_id = format!("download:{}", file_id);
        let cache_size = Arc::clone(&self.cache_size);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);
        wasm_bindgen_futures::future_to_promise(async move {
            let operation_id_for_call = operation_id.clone();
            let result = Abortable::new(
                download_file_impl(
                    api_endpoint,
                    auth_state,
                    http_client,
                    file_id,
                    operation_id_for_call,
                    attempt_id.clone(),
                    progress_callback,
                ),
                abort_registration,
            )
            .await;
            unregister_running_operation_if_current(&operation_id, &attempt_id);
            let data = result.map_err(|_| {
                to_js_error(
                    "OperationCancelled",
                    format!("Operation '{}' was cancelled", operation_id),
                )
            })??;
            cache_size.store(file_store_size_bytes(), Ordering::Relaxed);
            Ok(bytes_to_uint8_array(&data).into())
        })
    }

    /// Import bytes into the Web/WASM cache and return a cached handle JSON payload.
    #[wasm_bindgen]
    pub fn prepare_local_file_from_bytes_json(
        &self,
        file_data: &Uint8Array,
        filename: String,
        mime_type: Option<String>,
    ) -> Promise {
        let data = file_data.to_vec();
        let cache_size = Arc::clone(&self.cache_size);
        wasm_bindgen_futures::future_to_promise(async move {
            if data.is_empty() {
                return Err(to_js_error("InvalidInput", "file_data cannot be empty"));
            }
            let extension = filename
                .rsplit_once('.')
                .map(|(_, extension)| extension.trim())
                .filter(|extension| !extension.is_empty())
                .unwrap_or("bin");
            let seed = format!(
                "wasm-bytes:{}:{}:{}",
                filename,
                data.len(),
                js_sys::Date::now()
            );
            let file_id = format!(
                "local_file_{}_{}",
                sanitize_variant_component(extension),
                uuid::Uuid::new_v4()
            );
            let _ = seed;
            store_file(file_id.clone(), data.clone());
            cache_size.store(file_store_size_bytes(), Ordering::Relaxed);
            let mut handle =
                wasm_cached_file_handle(&file_id, &file_id, "original", data.len(), false);
            handle.mime_type = mime_type;
            cached_handle_to_js(handle)
        })
    }

    /// Upload an SDK-cached Web/WASM file and return a FileUploadResult JSON payload.
    #[wasm_bindgen]
    pub fn upload_cached_file_json(
        &self,
        local_file_id: String,
        _options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            let result =
                upload_cached_file_result(&manager, &local_file_id, progress_callback, None)
                    .await?;
            to_js_serialized(&result, "file upload result")
        })
    }

    /// Upload an SDK-cached Web/WASM file as a recoverable FileResourceTask.
    #[wasm_bindgen]
    pub fn enqueue_upload_cached_file_json(
        &self,
        local_file_id: String,
        options_json: Option<String>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            if load_file(&local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("cached file '{}' was not found", local_file_id),
                ));
            }
            let task = new_resource_task("upload_cached_file");
            let snapshot = enqueue_resource_request(
                manager,
                task,
                WasmFileResourceRequest::UploadCachedFile {
                    local_file_id,
                    options_json,
                    child_transfer_task_id: None,
                },
            )
            .await?;
            to_js_serialized(&snapshot, "file resource task")
        })
    }

    /// Import bytes into the Web/WASM cache, upload the cached copy, and return JSON.
    #[wasm_bindgen]
    pub fn prepare_and_upload_file_from_bytes_json(
        &self,
        file_data: &Uint8Array,
        filename: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let manager = self.duplicate();
        let data = file_data.to_vec();
        wasm_bindgen_futures::future_to_promise(async move {
            let prepared_value = JsFuture::from(manager.prepare_local_file_from_bytes_json(
                &Uint8Array::from(data.as_slice()),
                filename,
                mime_type,
            ))
            .await?;
            let prepared: WasmCachedFileHandle = serde_wasm_bindgen::from_value(prepared_value)
                .map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("prepared handle deserialization failed: {err}"),
                    )
                })?;
            JsFuture::from(manager.upload_cached_file_json(
                prepared.file_id,
                upload_options_json,
                progress_callback,
            ))
            .await
        })
    }

    /// Import bytes into cache and upload as a recoverable FileResourceTask.
    #[wasm_bindgen]
    pub fn enqueue_prepare_and_upload_file_from_bytes_json(
        &self,
        file_data: &Uint8Array,
        filename: String,
        mime_type: Option<String>,
        upload_options_json: Option<String>,
    ) -> Promise {
        let manager = self.duplicate();
        let data = file_data.to_vec();
        wasm_bindgen_futures::future_to_promise(async move {
            if data.is_empty() {
                return Err(to_js_error("InvalidInput", "file_data cannot be empty"));
            }
            if filename.trim().is_empty() {
                return Err(to_js_error("InvalidInput", "filename cannot be empty"));
            }
            let task = new_resource_task("prepare_and_upload_file");
            let snapshot = enqueue_resource_request(
                manager,
                task,
                WasmFileResourceRequest::PrepareAndUploadFileFromBytes {
                    file_data: data,
                    filename,
                    mime_type,
                    upload_options_json,
                },
            )
            .await?;
            to_js_serialized(&snapshot, "file resource task")
        })
    }

    /// Return a usable Web/WASM file handle by file_id.
    #[wasm_bindgen]
    pub fn get_or_prepare_file_json(
        &self,
        file_id: String,
        options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let options = match parse_wasm_file_access_options(options_json) {
            Ok(options) => options,
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            let lookup_json = Some(
                serde_json::json!({"force_refresh": options.lookup.force_refresh}).to_string(),
            );
            let cached_value = if let Some(variant) = options.variant {
                let variant_json = serde_json::to_string(&variant).map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("variant serialization failed: {err}"),
                    )
                })?;
                JsFuture::from(manager.get_or_download_cached_variant_json(
                    file_id,
                    variant_json,
                    lookup_json,
                    progress_callback,
                ))
                .await?
            } else {
                JsFuture::from(manager.get_or_download_cached_file_json(
                    file_id,
                    lookup_json,
                    progress_callback,
                ))
                .await?
            };
            let cached: WasmCachedFileHandle = serde_wasm_bindgen::from_value(cached_value)
                .map_err(|err| {
                    to_js_error(
                        "SerializationError",
                        format!("cached handle deserialization failed: {err}"),
                    )
                })?;
            let handle = wasm_usable_file_handle(cached);
            to_js_serialized(&handle, "usable file handle")
        })
    }

    /// Release a usable Web/WASM handle. Stable wasm://cache handles require no cleanup.
    #[wasm_bindgen]
    pub fn release_usable_file(&self, _handle_id: String) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Return a usable media resource JSON payload by primary file_id.
    #[wasm_bindgen]
    pub fn get_or_prepare_media_json(
        &self,
        file_id: String,
        options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let options = match parse_wasm_media_access_options(options_json) {
            Ok(options) => options,
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            let mode = options.mode.to_ascii_lowercase();
            let needs_primary = matches!(
                mode.as_str(),
                "primaryandcover" | "primary_and_cover" | "primaryonly" | "primary_only"
            );
            let needs_cover = matches!(
                mode.as_str(),
                "primaryandcover" | "primary_and_cover" | "coveronly" | "cover_only"
            );
            let primary = if needs_primary {
                let value = JsFuture::from(
                    manager.get_or_prepare_file_json(
                        file_id.clone(),
                        Some(
                            serde_json::json!({"force_refresh": options.file.lookup.force_refresh})
                                .to_string(),
                        ),
                        progress_callback.clone(),
                    ),
                )
                .await?;
                Some(
                    serde_wasm_bindgen::from_value::<WasmUsableFileHandle>(value).map_err(
                        |err| {
                            to_js_error(
                                "SerializationError",
                                format!("primary media handle deserialization failed: {err}"),
                            )
                        },
                    )?,
                )
            } else {
                None
            };
            let cover_file_id = options.cover_file_id.clone();
            let cover = if needs_cover {
                match cover_file_id.as_ref() {
                    Some(cover_id) => {
                        let value = JsFuture::from(manager.get_or_prepare_file_json(
                            cover_id.clone(),
                            Some(serde_json::json!({"force_refresh": options.file.lookup.force_refresh}).to_string()),
                            None,
                        ))
                        .await?;
                        Some(
                            serde_wasm_bindgen::from_value::<WasmUsableFileHandle>(value).map_err(
                                |err| {
                                    to_js_error(
                                        "SerializationError",
                                        format!("cover media handle deserialization failed: {err}"),
                                    )
                                },
                            )?,
                        )
                    }
                    None if matches!(mode.as_str(), "coveronly" | "cover_only") => {
                        return Err(to_js_error(
                            "NotFound",
                            format!("cover file id is not available for media: {file_id}"),
                        ));
                    }
                    None => None,
                }
            } else {
                None
            };
            let resource = WasmUsableMediaResource {
                primary,
                cover,
                primary_file_id: file_id,
                cover_file_id,
                media_metadata_json: None,
                media_relation_json: None,
            };
            to_js_serialized(&resource, "usable media resource")
        })
    }

    /// Prepare a media resource as a recoverable FileResourceTask.
    #[wasm_bindgen]
    pub fn enqueue_get_or_prepare_media_json(
        &self,
        file_id: String,
        options_json: Option<String>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            if file_id.trim().is_empty() {
                return Err(to_js_error("InvalidInput", "file_id cannot be empty"));
            }
            let task = new_resource_task("get_or_prepare_media");
            let snapshot = enqueue_resource_request(
                manager,
                task,
                WasmFileResourceRequest::GetOrPrepareMedia {
                    file_id,
                    options_json,
                },
            )
            .await?;
            to_js_serialized(&snapshot, "file resource task")
        })
    }

    /// Upload cached video and cover files directly and return a VideoUploadResult-like JSON payload.
    #[wasm_bindgen]
    pub fn prepare_and_upload_video_with_cover_json(
        &self,
        video_local_file_id: String,
        cover_local_file_id: String,
        options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            if load_file(&video_local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("video cached file '{}' was not found", video_local_file_id),
                ));
            }
            if load_file(&cover_local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("cover cached file '{}' was not found", cover_local_file_id),
                ));
            }
            let (output_json, _, _, _) = run_prepare_and_upload_video_with_cover_impl(
                manager,
                None,
                video_local_file_id,
                cover_local_file_id,
                options_json,
                progress_callback,
            )
            .await?;
            js_sys::JSON::parse(&output_json).map_err(|err| {
                to_js_error(
                    "SerializationError",
                    format!("video upload output json parse failed: {:?}", err),
                )
            })
        })
    }

    /// Upload cached video and cover files as a recoverable FileResourceTask.
    #[wasm_bindgen]
    pub fn enqueue_prepare_and_upload_video_with_cover_json(
        &self,
        video_local_file_id: String,
        cover_local_file_id: String,
        options_json: Option<String>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            if load_file(&video_local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("video cached file '{}' was not found", video_local_file_id),
                ));
            }
            if load_file(&cover_local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("cover cached file '{}' was not found", cover_local_file_id),
                ));
            }
            let task = new_resource_task("prepare_and_upload_video");
            let snapshot = enqueue_resource_request(
                manager,
                task,
                WasmFileResourceRequest::PrepareAndUploadVideoWithCover {
                    video_local_file_id,
                    cover_local_file_id,
                    options_json,
                },
            )
            .await?;
            to_js_serialized(&snapshot, "file resource task")
        })
    }

    /// Extract a cover with the registered Web media engine, upload cover then video, and return JSON.
    #[wasm_bindgen]
    pub fn prepare_and_upload_video_extracting_cover_json(
        &self,
        video_local_file_id: String,
        options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            if load_file(&video_local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("video cached file '{}' was not found", video_local_file_id),
                ));
            }
            let direct_task_id = format!("direct:{}", uuid::Uuid::new_v4());
            let cover_local_file_id = extract_video_cover_with_media_engine(
                &direct_task_id,
                &video_local_file_id,
                &options_json,
            )
            .await?;
            let (output_json, _, _, _) = run_prepare_and_upload_video_with_cover_impl(
                manager,
                None,
                video_local_file_id,
                cover_local_file_id,
                options_json,
                progress_callback,
            )
            .await?;
            js_sys::JSON::parse(&output_json).map_err(|err| {
                to_js_error(
                    "SerializationError",
                    format!("video upload output json parse failed: {:?}", err),
                )
            })
        })
    }

    /// Record cover-extraction upload as a recoverable FileResourceTask.
    #[wasm_bindgen]
    pub fn enqueue_prepare_and_upload_video_extracting_cover_json(
        &self,
        video_local_file_id: String,
        options_json: Option<String>,
    ) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            if load_file(&video_local_file_id).is_none() {
                return Err(to_js_error(
                    "NotFound",
                    format!("video cached file '{}' was not found", video_local_file_id),
                ));
            }
            let task = new_resource_task("prepare_and_upload_video");
            let snapshot = enqueue_resource_request(
                manager,
                task,
                WasmFileResourceRequest::PrepareAndUploadVideoExtractingCover {
                    video_local_file_id,
                    options_json,
                },
            )
            .await?;
            to_js_serialized(&snapshot, "file resource task")
        })
    }

    /// Probe the Web/WASM cache by file id and optional variant JSON.
    #[wasm_bindgen]
    pub fn probe_cached_file_json(&self, file_id: String, variant_json: Option<String>) -> Promise {
        let parsed = parse_wasm_file_variant_spec(variant_json);
        wasm_bindgen_futures::future_to_promise(async move {
            let variant = parsed?;
            let variant = variant.unwrap_or_default();
            let target_id = wasm_derived_file_id(&file_id, &variant);
            if let Some(data) = load_file(&target_id) {
                let handle = wasm_cached_file_handle(
                    &target_id,
                    &file_id,
                    &wasm_variant_key(&variant),
                    data.len(),
                    true,
                );
                return cached_handle_to_js(handle);
            }
            Ok(JsValue::NULL)
        })
    }

    /// Return a cached file handle, downloading and storing the original file on cache miss.
    #[wasm_bindgen]
    pub fn get_or_download_cached_file_json(
        &self,
        file_id: String,
        options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let options = match parse_wasm_cache_lookup_options(options_json) {
            Ok(options) => options,
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        let api_endpoint = self.file_client.api_endpoint.clone();
        let auth_state = Rc::clone(&self.file_client.auth_state);
        let http_client = self.file_client.http_client.clone();
        let cache_size = Arc::clone(&self.cache_size);
        let operation_id = format!("download:{}", file_id);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);

        wasm_bindgen_futures::future_to_promise(async move {
            if !options.force_refresh {
                if let Some(data) = load_file(&file_id) {
                    unregister_running_operation_if_current(&operation_id, &attempt_id);
                    let handle =
                        wasm_cached_file_handle(&file_id, &file_id, "original", data.len(), true);
                    return cached_handle_to_js(handle);
                }
            }

            let operation_id_for_call = operation_id.clone();
            let result = Abortable::new(
                download_file_impl(
                    api_endpoint,
                    auth_state,
                    http_client,
                    file_id.clone(),
                    operation_id_for_call,
                    attempt_id.clone(),
                    progress_callback,
                ),
                abort_registration,
            )
            .await;
            unregister_running_operation_if_current(&operation_id, &attempt_id);
            let data = result.map_err(|_| {
                to_js_error(
                    "OperationCancelled",
                    format!("Operation '{}' was cancelled", operation_id),
                )
            })??;
            cache_size.store(file_store_size_bytes(), Ordering::Relaxed);
            let handle = wasm_cached_file_handle(&file_id, &file_id, "original", data.len(), false);
            cached_handle_to_js(handle)
        })
    }

    /// Return a cached derived variant; Web/WASM currently supports center_crop.
    #[wasm_bindgen]
    pub fn get_or_download_cached_variant_json(
        &self,
        file_id: String,
        variant_json: String,
        options_json: Option<String>,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let variant = match parse_wasm_file_variant_spec(Some(variant_json)) {
            Ok(Some(variant)) => variant,
            Ok(None) => {
                return wasm_bindgen_futures::future_to_promise(async move {
                    Err(to_js_error(
                        "InvalidInput",
                        "variant_json must describe a variant",
                    ))
                })
            }
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        let options = match parse_wasm_cache_lookup_options(options_json) {
            Ok(options) => options,
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        let api_endpoint = self.file_client.api_endpoint.clone();
        let auth_state = Rc::clone(&self.file_client.auth_state);
        let http_client = self.file_client.http_client.clone();
        let cache_size = Arc::clone(&self.cache_size);
        let operation_id = format!("download:{}", file_id);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let (abort_handle, abort_registration) = AbortHandle::new_pair();
        register_running_operation(&operation_id, attempt_id.clone(), abort_handle);

        wasm_bindgen_futures::future_to_promise(async move {
            if variant.kind == "original" {
                if !options.force_refresh {
                    if let Some(data) = load_file(&file_id) {
                        unregister_running_operation_if_current(&operation_id, &attempt_id);
                        return cached_handle_to_js(wasm_cached_file_handle(
                            &file_id,
                            &file_id,
                            "original",
                            data.len(),
                            true,
                        ));
                    }
                }
            }

            let derived_id = wasm_derived_file_id(&file_id, &variant);
            let variant_key = wasm_variant_key(&variant);
            if !options.force_refresh {
                if let Some(data) = load_file(&derived_id) {
                    unregister_running_operation_if_current(&operation_id, &attempt_id);
                    return cached_handle_to_js(wasm_cached_file_handle(
                        &derived_id,
                        &file_id,
                        &variant_key,
                        data.len(),
                        true,
                    ));
                }
            }

            let source_data = if !options.force_refresh {
                load_file(&file_id)
            } else {
                None
            };
            let source_data = match source_data {
                Some(data) => data,
                None => {
                    let operation_id_for_call = operation_id.clone();
                    let result = Abortable::new(
                        download_file_impl(
                            api_endpoint,
                            auth_state,
                            http_client,
                            file_id.clone(),
                            operation_id_for_call,
                            attempt_id.clone(),
                            progress_callback,
                        ),
                        abort_registration,
                    )
                    .await;
                    result.map_err(|_| {
                        to_js_error(
                            "OperationCancelled",
                            format!("Operation '{}' was cancelled", operation_id),
                        )
                    })??
                }
            };
            unregister_running_operation_if_current(&operation_id, &attempt_id);

            let data = match variant.kind.as_str() {
                "center_crop" => {
                    let width = variant
                        .width
                        .ok_or_else(|| to_js_error("InvalidInput", "center_crop requires width"))?;
                    let height = variant.height.ok_or_else(|| {
                        to_js_error("InvalidInput", "center_crop requires height")
                    })?;
                    let image = image::load_from_memory(&source_data).map_err(|err| {
                        to_js_error(
                            "FileOperationError",
                            format!("failed to decode source image: {err}"),
                        )
                    })?;
                    let resized =
                        image.resize_to_fill(width, height, image::imageops::FilterType::Lanczos3);
                    let mut encoded = Vec::new();
                    {
                        use image::ImageEncoder as _;
                        let rgba = resized.to_rgba8();
                        let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
                        encoder
                            .write_image(
                                rgba.as_raw(),
                                width,
                                height,
                                image::ColorType::Rgba8.into(),
                            )
                            .map_err(|err| {
                                to_js_error(
                                    "FileOperationError",
                                    format!("failed to encode derived image: {err}"),
                                )
                            })?;
                    }
                    encoded
                }
                other => {
                    return Err(to_js_error(
                        "InvalidInput",
                        format!("unsupported wasm cached variant: {other}"),
                    ))
                }
            };

            store_file(derived_id.clone(), data.clone());
            cache_size.store(file_store_size_bytes(), Ordering::Relaxed);
            cached_handle_to_js(wasm_cached_file_handle(
                &derived_id,
                &file_id,
                &variant_key,
                data.len(),
                false,
            ))
        })
    }

    /// Remove a cached variant from the Web/WASM cache.
    #[wasm_bindgen]
    pub fn remove_cached_variant_json(&self, file_id: String, variant_json: String) -> Promise {
        let variant = match parse_wasm_file_variant_spec(Some(variant_json)) {
            Ok(Some(variant)) => variant,
            Ok(None) => {
                return wasm_bindgen_futures::future_to_promise(async move {
                    Err(to_js_error(
                        "InvalidInput",
                        "variant_json must describe a variant",
                    ))
                })
            }
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        let cache_size = Arc::clone(&self.cache_size);
        wasm_bindgen_futures::future_to_promise(async move {
            let target_id = wasm_derived_file_id(&file_id, &variant);
            remove_file(&target_id);
            remove_file_send_records_for_file_id(&target_id);
            cache_size.store(file_store_size_bytes(), Ordering::Relaxed);
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Remove the original and all derived variants for a source file from Web/WASM cache.
    #[wasm_bindgen]
    pub fn remove_cached_file_family(&self, file_id: String) -> Promise {
        let cache_size = Arc::clone(&self.cache_size);
        wasm_bindgen_futures::future_to_promise(async move {
            for cached_id in list_file_ids() {
                if cached_id == file_id || cached_id.starts_with(&format!("{file_id}__variant_")) {
                    remove_file(&cached_id);
                    remove_file_send_records_for_file_id(&cached_id);
                }
            }
            remove_file_send_records_for_file_id(&file_id);
            cache_size.store(file_store_size_bytes(), Ordering::Relaxed);
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Record that an app-level file message was sent or staged for sending.
    #[wasm_bindgen]
    pub fn record_file_send_json(
        &self,
        file_id: String,
        recipient: String,
        caption: Option<String>,
        message_id: Option<String>,
        transfer_task_id: Option<String>,
    ) -> Result<JsValue, JsValue> {
        if file_id.trim().is_empty() {
            return Err(to_js_error("InvalidInput", "file_id cannot be empty"));
        }
        if recipient.trim().is_empty() {
            return Err(to_js_error("InvalidInput", "recipient cannot be empty"));
        }
        let now = js_sys::Date::now() as i64;
        let record = WasmFileSendRecord {
            record_id: format!("file-send:{}", uuid::Uuid::new_v4()),
            file_id,
            recipient,
            caption,
            message_id: message_id.clone(),
            transfer_task_id,
            status: if message_id.is_some() {
                "sent"
            } else {
                "pending"
            }
            .to_string(),
            error_message: None,
            created_at: now,
            updated_at: now,
        };
        FILE_SEND_RECORDS.with(|records| {
            records
                .borrow_mut()
                .insert(record.record_id.clone(), record.clone());
        });
        serde_wasm_bindgen::to_value(&record)
            .map_err(|err| to_js_error("SerializationError", err.to_string()))
    }

    /// Update a Web/WASM file send record lifecycle state.
    #[wasm_bindgen]
    pub fn update_file_send_record_status_json(
        &self,
        record_id: String,
        status: String,
        message_id: Option<String>,
        error_message: Option<String>,
    ) -> Result<JsValue, JsValue> {
        if record_id.trim().is_empty() {
            return Err(to_js_error("InvalidInput", "record_id cannot be empty"));
        }
        if status.trim().is_empty() {
            return Err(to_js_error("InvalidInput", "status cannot be empty"));
        }
        let record = FILE_SEND_RECORDS.with(|records| {
            let mut records = records.borrow_mut();
            let Some(record) = records.get_mut(&record_id) else {
                return None;
            };
            record.status = status;
            if let Some(message_id) = message_id {
                record.message_id = Some(message_id);
            }
            record.error_message = error_message;
            record.updated_at = js_sys::Date::now() as i64;
            Some(record.clone())
        });
        let Some(record) = record else {
            return Err(to_js_error(
                "NotFound",
                format!("file send record not found: {record_id}"),
            ));
        };
        serde_wasm_bindgen::to_value(&record)
            .map_err(|err| to_js_error("SerializationError", err.to_string()))
    }

    /// Return one Web/WASM file send record by id.
    #[wasm_bindgen]
    pub fn get_file_send_record_json(&self, record_id: String) -> Result<JsValue, JsValue> {
        let record = FILE_SEND_RECORDS.with(|records| records.borrow().get(&record_id).cloned());
        let Some(record) = record else {
            return Err(to_js_error(
                "NotFound",
                format!("file send record not found: {record_id}"),
            ));
        };
        serde_wasm_bindgen::to_value(&record)
            .map_err(|err| to_js_error("SerializationError", err.to_string()))
    }

    /// List Web/WASM file send records by optional file_id and status filters.
    #[wasm_bindgen]
    pub fn list_file_send_records_json(
        &self,
        file_id: Option<String>,
        status: Option<String>,
    ) -> Result<JsValue, JsValue> {
        let mut records = FILE_SEND_RECORDS.with(|store| {
            store
                .borrow()
                .values()
                .filter(|record| {
                    file_id
                        .as_deref()
                        .is_none_or(|value| record.file_id == value)
                        && status.as_deref().is_none_or(|value| record.status == value)
                })
                .cloned()
                .collect::<Vec<_>>()
        });
        records.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        serde_wasm_bindgen::to_value(&records)
            .map_err(|err| to_js_error("SerializationError", err.to_string()))
    }

    /// Remove one Web/WASM file send record.
    #[wasm_bindgen]
    pub fn remove_file_send_record(&self, record_id: String) -> bool {
        FILE_SEND_RECORDS.with(|records| records.borrow_mut().remove(&record_id).is_some())
    }

    /// Remove all Web/WASM send records linked to a file_id.
    #[wasm_bindgen]
    pub fn remove_file_send_records_for_file(&self, file_id: String) -> usize {
        remove_file_send_records_for_file_id(&file_id)
    }

    /// Enqueue an upload task and return its ID once its reservation is committed.
    #[wasm_bindgen]
    pub fn enqueue_upload_file(&self, file_data: &Uint8Array, filename: String) -> Promise {
        let app_id = self.file_client.app_id();
        let mut client = self.file_client.duplicate();
        client.app_id = Rc::new(RefCell::new(app_id));
        let data = file_data.to_vec();
        wasm_bindgen_futures::future_to_promise(async move {
            let task_id = format!("upload:{}", uuid::Uuid::new_v4());
            let mut snapshot =
                WasmTransferTaskSnapshot::upload(&task_id, filename.clone(), "pending");
            snapshot.app_id = Some(app_id.to_string());
            snapshot.queue_generation = Some(uuid::Uuid::new_v4().to_string());
            let request = WasmTransferRequest::upload(data, filename);
            reserve_upload(
                app_id,
                task_id.clone(),
                task_storage_key(&task_id),
                &snapshot,
                Some((request_storage_key(&task_id), &request)),
                None,
                Vec::new(),
            )
            .await?;
            insert_transfer_task(snapshot);
            store_transfer_request(&task_id, request);
            enqueue_pending_task(app_id, "upload", task_id.clone());
            dispatch_transfer_tasks(client, "upload");
            Ok(JsValue::from_str(&task_id))
        })
    }

    /// Enqueue a download task. Returns the task id immediately.
    #[wasm_bindgen]
    pub fn enqueue_download_file(&self, file_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let dedupe_key = match download_dedupe_key(&file_id) {
            Ok(key) => key,
            Err(err) => return wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        };
        if let Some(task_id) = find_existing_download_task_id(app_id, &dedupe_key) {
            return wasm_bindgen_futures::future_to_promise(async move {
                Ok(JsValue::from_str(&task_id))
            });
        }
        let task_id = format!("download:{}", uuid::Uuid::new_v4());
        let mut snapshot = WasmTransferTaskSnapshot::download(&task_id, file_id.clone(), "pending");
        snapshot.app_id = Some(app_id.to_string());
        persist_transfer_task(&snapshot);
        insert_transfer_task(snapshot);
        store_transfer_request(&task_id, WasmTransferRequest::download(file_id));
        enqueue_pending_task(app_id, "download", task_id.clone());
        dispatch_transfer_tasks(self.file_client.duplicate(), "download");
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::from_str(&task_id)) })
    }

    /// Pause a high-level file resource task.
    #[wasm_bindgen]
    pub fn pause_file_resource_task(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_resource_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(to_js_error(
                    "NotFound",
                    format!("file resource task '{}' was not found", task_id),
                ))
            });
        };
        if !matches!(snapshot.status.as_str(), "pending" | "running") {
            return wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) });
        }
        abort_running_operation(&task_id);
        if let Some(child_task_id) = snapshot.child_transfer_task_id {
            if app_transfer_task(app_id, &child_task_id).is_some() {
                abort_running_operation(&child_task_id);
                update_transfer_task_status(&child_task_id, "paused");
            }
        }
        update_resource_task(&task_id, |task| {
            task.status = "paused".to_string();
        });
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Resume a high-level file resource task from its persisted request snapshot.
    #[wasm_bindgen]
    pub fn resume_file_resource_task(&self, task_id: String) -> Promise {
        let manager = self.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            let app_id = manager.file_client.app_id();
            let Some(mut snapshot) = app_resource_task(app_id, &task_id) else {
                return Err(to_js_error(
                    "NotFound",
                    format!("file resource task '{}' was not found", task_id),
                ));
            };
            if matches!(
                snapshot.status.as_str(),
                "pending" | "running" | "completed"
            ) {
                return Ok(JsValue::UNDEFINED);
            }
            let request = load_resource_request(&task_id).ok_or_else(|| {
                to_js_error(
                    "NotFound",
                    format!(
                        "file resource request snapshot for task '{}' was not found",
                        task_id
                    ),
                )
            })?;
            let request = resource_inputs::restore_request(app_id, &task_id, request).await?;
            if snapshot.uploads() && !unfinished_transfer(&snapshot.status) {
                let generation = snapshot
                    .queue_generation
                    .replace(uuid::Uuid::new_v4().to_string());
                snapshot.status = "pending".to_string();
                snapshot.error_code = None;
                snapshot.error_message = None;
                reserve_upload(
                    app_id,
                    task_id.clone(),
                    resource_task_storage_key(&task_id),
                    &snapshot,
                    None::<(String, &WasmFileResourceRequest)>,
                    Some(generation),
                    Vec::new(),
                )
                .await?;
                insert_resource_task(snapshot);
            }
            if let Some(running) = dispatch_resource_task(manager, task_id, request) {
                save_resource_task(running).await?;
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Cancel a high-level file resource task.
    #[wasm_bindgen]
    pub fn cancel_file_resource_task(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_resource_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(to_js_error(
                    "NotFound",
                    format!("file resource task '{}' was not found", task_id),
                ))
            });
        };
        abort_running_operation(&task_id);
        if let Some(child_task_id) = snapshot.child_transfer_task_id {
            if app_transfer_task(app_id, &child_task_id).is_some() {
                abort_running_operation(&child_task_id);
                update_transfer_task_status(&child_task_id, "cancelled");
            }
        }
        let persisted = change_resource_task(&task_id, |task| {
            task.status = "cancelled".to_string();
            task.stage = Some("cancelled".to_string());
        });
        wasm_bindgen_futures::future_to_promise(async move {
            if let Some(snapshot) = persisted {
                save_resource_task(snapshot).await?;
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Return one high-level file resource task snapshot.
    #[wasm_bindgen]
    pub fn get_file_resource_task(&self, task_id: String) -> Option<JsValue> {
        app_resource_task(self.file_client.app_id(), &task_id)
            .and_then(|task| serde_wasm_bindgen::to_value(&task).ok())
    }

    /// List high-level file resource task snapshots.
    #[wasm_bindgen]
    pub fn list_file_resource_tasks(&self) -> Option<JsValue> {
        serde_wasm_bindgen::to_value(&list_resource_task_snapshots(self.file_client.app_id())).ok()
    }

    /// Return the persisted high-level file resource request snapshot.
    #[wasm_bindgen]
    pub fn get_file_resource_task_request(&self, task_id: String) -> Option<JsValue> {
        app_resource_task(self.file_client.app_id(), &task_id)?;
        load_resource_request(&task_id)
            .and_then(|request| serde_wasm_bindgen::to_value(&request).ok())
    }

    /// Remove a high-level file resource task and request snapshot.
    #[wasm_bindgen]
    pub fn remove_file_resource_task(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_resource_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) });
        };
        abort_running_operation(&task_id);
        wasm_bindgen_futures::future_to_promise(async move {
            if snapshot.uploads() {
                remove_upload_record(
                    app_id,
                    resource_task_storage_key(&task_id),
                    resource_request_storage_key(&task_id),
                    snapshot.queue_generation,
                    resource_inputs::cleanup_keys(&task_id),
                )
                .await?;
            } else {
                delete_persisted_resource_task(app_id, &task_id);
                delete_persisted_resource_request(app_id, &task_id);
            }
            RESOURCE_TASKS.with(|tasks| {
                tasks.borrow_mut().remove(&task_id);
            });
            RESOURCE_REQUESTS.with(|requests| {
                requests.borrow_mut().remove(&task_id);
            });
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Pause a transfer task and interrupt the active request.
    #[wasm_bindgen]
    pub fn pause_transfer(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_transfer_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(transfer_task_not_found_error(&task_id))
            });
        };
        if !matches!(snapshot.status.as_str(), "pending" | "running") {
            return wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) });
        }
        mark_operation_paused(task_id.clone());
        abort_running_operation(&task_id);
        update_transfer_task_status(&task_id, "paused");
        remove_pending_task(app_id, &snapshot.kind, &task_id);
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Resume a paused transfer task. The current WASM wrapper records the task as pending;
    /// callers should enqueue again with the original file data when browser file handles are unavailable.
    #[wasm_bindgen]
    pub fn resume_transfer(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_transfer_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(transfer_task_not_found_error(&task_id))
            });
        };
        if matches!(snapshot.status.as_str(), "failed" | "cancelled") {
            return self.retry_transfer(task_id);
        }
        if !has_transfer_request(&task_id) {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(to_js_error(
                    "NotFound",
                    format!(
                        "transfer request snapshot for task '{}' was not found; enqueue a new transfer",
                        task_id
                    ),
                ))
            });
        }
        if snapshot.status != "paused" {
            return wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) });
        }
        clear_operation_paused(&task_id);
        update_transfer_task_status(&task_id, "pending");
        enqueue_pending_task(app_id, &snapshot.kind, task_id);
        dispatch_transfer_tasks(self.file_client.duplicate(), &snapshot.kind);
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Cancel a transfer task and interrupt the active request.
    #[wasm_bindgen]
    pub fn cancel_transfer(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_transfer_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(transfer_task_not_found_error(&task_id))
            });
        };
        mark_operation_cancelled(task_id.clone());
        abort_running_operation(&task_id);
        let persisted = change_transfer_task_status(&task_id, "cancelled");
        remove_pending_task(app_id, &snapshot.kind, &task_id);
        dispatch_transfer_tasks(self.file_client.duplicate(), &snapshot.kind);
        wasm_bindgen_futures::future_to_promise(async move {
            if let Some(snapshot) = persisted {
                save_transfer_task(snapshot).await?;
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Retry a failed or cancelled transfer task.
    #[wasm_bindgen]
    pub fn retry_transfer(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(mut snapshot) = app_transfer_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(transfer_task_not_found_error(&task_id))
            });
        };
        if !matches!(snapshot.status.as_str(), "failed" | "cancelled") {
            return wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) });
        }
        if snapshot.kind == "download" && snapshot.failure_code.as_deref() == Some("not_found") {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(to_js_error(
                    "NotFound",
                    format!("download file is known missing and cannot be retried: {task_id}"),
                ))
            });
        }
        if !has_transfer_request(&task_id) {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(to_js_error(
                    "NotFound",
                    format!(
                        "transfer request snapshot for task '{}' was not found; enqueue a new transfer",
                        task_id
                    ),
                ))
            });
        }
        let mut client = self.file_client.duplicate();
        client.app_id = Rc::new(RefCell::new(app_id));
        wasm_bindgen_futures::future_to_promise(async move {
            let kind = snapshot.kind.clone();
            if kind == "upload" {
                let generation = snapshot
                    .queue_generation
                    .replace(uuid::Uuid::new_v4().to_string());
                snapshot.status = "pending".to_string();
                snapshot.failure_code = None;
                reserve_upload(
                    app_id,
                    task_id.clone(),
                    task_storage_key(&task_id),
                    &snapshot,
                    None::<(String, &WasmTransferRequest)>,
                    Some(generation),
                    Vec::new(),
                )
                .await?;
                insert_transfer_task(snapshot);
            } else {
                update_transfer_task_status(&task_id, "pending");
            }
            clear_operation_cancelled(&task_id);
            clear_operation_paused(&task_id);
            enqueue_pending_task(app_id, &kind, task_id);
            dispatch_transfer_tasks(client, &kind);
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Remove a non-running transfer task and release retained request snapshots.
    #[wasm_bindgen]
    pub fn remove_transfer(&self, task_id: String) -> Promise {
        let app_id = self.file_client.app_id();
        let Some(snapshot) = app_transfer_task(app_id, &task_id) else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(transfer_task_not_found_error(&task_id))
            });
        };
        if matches!(
            snapshot.status.as_str(),
            "running" | "pausing" | "cancelling"
        ) {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(to_js_error(
                    "FileOperation",
                    format!("transfer task is still active and cannot be removed: {task_id}"),
                ))
            });
        }
        remove_pending_task(app_id, &snapshot.kind, &task_id);
        wasm_bindgen_futures::future_to_promise(async move {
            if snapshot.kind == "upload" {
                remove_upload_record(
                    app_id,
                    task_storage_key(&task_id),
                    request_storage_key(&task_id),
                    snapshot.queue_generation,
                    vec![multipart::checkpoint_key(&task_id)],
                )
                .await?;
                forget_transfer_request(&task_id);
            } else {
                release_transfer_request(&task_id);
                delete_persisted_transfer_task(app_id, &task_id);
            }
            clear_operation_cancelled(&task_id);
            clear_operation_paused(&task_id);
            TRANSFER_TASKS.with(|tasks| {
                tasks.borrow_mut().remove(&task_id);
            });
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Pause all direct upload tasks for the current application.
    #[wasm_bindgen]
    pub fn pause_all_uploads(&self) -> Promise {
        let app_id = self.file_client.app_id();
        with_transfer_queue(app_id, "upload", |queue| queue.paused = true);
        for task_id in list_transfer_task_snapshots(app_id, Some("upload"), None)
            .into_iter()
            .filter(|task| matches!(task.status.as_str(), "pending" | "running"))
            .map(|task| task.task_id)
        {
            mark_operation_paused(task_id.clone());
            abort_running_operation(&task_id);
            update_transfer_task_status(&task_id, "paused");
            remove_pending_task(app_id, "upload", &task_id);
        }
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Resume all direct upload tasks for the current application.
    #[wasm_bindgen]
    pub fn resume_all_uploads(&self) -> Promise {
        let app_id = self.file_client.app_id();
        with_transfer_queue(app_id, "upload", |queue| queue.paused = false);
        for task_id in list_transfer_task_snapshots(app_id, Some("upload"), Some("paused"))
            .into_iter()
            .map(|task| task.task_id)
        {
            clear_operation_paused(&task_id);
            update_transfer_task_status(&task_id, "pending");
            enqueue_pending_task(app_id, "upload", task_id);
        }
        dispatch_transfer_tasks(self.file_client.duplicate(), "upload");
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Pause all download tasks.
    #[wasm_bindgen]
    pub fn pause_all_downloads(&self) -> Promise {
        let app_id = self.file_client.app_id();
        with_transfer_queue(app_id, "download", |queue| queue.paused = true);
        for task_id in list_transfer_task_snapshots(app_id, Some("download"), None)
            .into_iter()
            .filter(|task| matches!(task.status.as_str(), "pending" | "running"))
            .map(|task| task.task_id)
        {
            mark_operation_paused(task_id.clone());
            abort_running_operation(&task_id);
            update_transfer_task_status(&task_id, "paused");
            remove_pending_task(app_id, "download", &task_id);
        }
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Resume all download tasks.
    #[wasm_bindgen]
    pub fn resume_all_downloads(&self) -> Promise {
        let app_id = self.file_client.app_id();
        with_transfer_queue(app_id, "download", |queue| queue.paused = false);
        for task_id in list_transfer_task_snapshots(app_id, Some("download"), Some("paused"))
            .into_iter()
            .map(|task| task.task_id)
        {
            clear_operation_paused(&task_id);
            update_transfer_task_status(&task_id, "pending");
            enqueue_pending_task(app_id, "download", task_id);
        }
        dispatch_transfer_tasks(self.file_client.duplicate(), "download");
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Return task status string.
    #[wasm_bindgen]
    pub fn get_transfer_task_status(&self, task_id: String) -> String {
        app_transfer_task(self.file_client.app_id(), &task_id)
            .map_or_else(|| "unknown".to_string(), |task| task.status)
    }

    /// Return a queued transfer task snapshot as a JavaScript object.
    #[wasm_bindgen]
    pub fn get_transfer_task(&self, task_id: String) -> Option<JsValue> {
        app_transfer_task(self.file_client.app_id(), &task_id)
            .and_then(|task| serde_wasm_bindgen::to_value(&task).ok())
    }

    /// Return true when a paused transfer still has a request snapshot that can be requeued.
    #[wasm_bindgen]
    pub fn is_transfer_resumable(&self, task_id: String) -> bool {
        app_transfer_task(self.file_client.app_id(), &task_id).is_some()
            && has_transfer_request(&task_id)
    }

    /// List queued transfer task snapshots with optional kind/status filters.
    #[wasm_bindgen]
    pub fn list_transfer_tasks(
        &self,
        kind: Option<String>,
        status: Option<String>,
    ) -> Option<JsValue> {
        let kind = kind.as_deref().filter(|value| !value.trim().is_empty());
        let status = status.as_deref().filter(|value| !value.trim().is_empty());
        serde_wasm_bindgen::to_value(&list_transfer_task_snapshots(
            self.file_client.app_id(),
            kind,
            status,
        ))
        .ok()
    }

    /// Attach an initialized StorageManager and restore persisted transfer snapshots.
    #[wasm_bindgen]
    pub fn attach_transfer_storage(&self, storage: &StorageManager) -> Promise {
        let app_id = self.file_client.app_id();
        TRANSFER_STORAGE.with(|current| {
            *current.borrow_mut() = Some(storage.duplicate());
        });
        APP_TRANSFER_STORAGE.with(|current| {
            current.borrow_mut().insert(app_id, storage.duplicate());
        });
        let storage = storage.duplicate();
        wasm_bindgen_futures::future_to_promise(async move {
            let keys_value =
                JsFuture::from(storage.get_all_keys(TRANSFER_STORAGE_STORE.to_string())).await?;
            let keys = keys_value.dyn_into::<js_sys::Array>().map_err(|_| {
                to_js_error("SerializationError", "transfer storage keys must be array")
            })?;
            let mut restored = 0u32;

            for index in 0..keys.length() {
                let Some(key) = keys.get(index).as_string() else {
                    continue;
                };
                if !key.starts_with(TRANSFER_TASK_KEY_PREFIX) {
                    continue;
                }
                let task_value = JsFuture::from(
                    storage.retrieve(TRANSFER_STORAGE_STORE.to_string(), key.clone()),
                )
                .await?;
                if task_value.is_null() || task_value.is_undefined() {
                    continue;
                }
                let Ok(snapshot) =
                    serde_wasm_bindgen::from_value::<WasmTransferTaskSnapshot>(task_value)
                else {
                    continue;
                };
                if snapshot.app_id() != Some(app_id) {
                    continue;
                }
                let task_id = snapshot.task_id.clone();
                let request_value = JsFuture::from(storage.retrieve(
                    TRANSFER_STORAGE_STORE.to_string(),
                    request_storage_key(&task_id),
                ))
                .await?;
                if transfer_task_snapshot(&task_id).is_some() {
                    continue;
                }
                let restored_snapshot = restored_transfer_snapshot(snapshot);
                insert_transfer_task(restored_snapshot);
                if !request_value.is_null() && !request_value.is_undefined() {
                    if let Ok(request) =
                        serde_wasm_bindgen::from_value::<WasmTransferRequest>(request_value)
                    {
                        TRANSFER_REQUESTS.with(|requests| {
                            requests.borrow_mut().insert(task_id.clone(), request);
                        });
                    }
                }
                restored = restored.saturating_add(1);
            }

            for index in 0..keys.length() {
                let Some(key) = keys.get(index).as_string() else {
                    continue;
                };
                if !key.starts_with(RESOURCE_TASK_KEY_PREFIX) {
                    continue;
                }
                let task_value =
                    JsFuture::from(storage.retrieve(TRANSFER_STORAGE_STORE.to_string(), key))
                        .await?;
                if task_value.is_null() || task_value.is_undefined() {
                    continue;
                }
                let Ok(mut snapshot) =
                    serde_wasm_bindgen::from_value::<WasmFileResourceTaskSnapshot>(task_value)
                else {
                    continue;
                };
                if snapshot.app_id() != Some(app_id) {
                    continue;
                }
                if matches!(snapshot.status.as_str(), "pending" | "running") {
                    snapshot.status = "paused".to_string();
                    snapshot.updated_at = js_sys::Date::now() as i64;
                }
                let task_id = snapshot.task_id.clone();
                let request_value = JsFuture::from(storage.retrieve(
                    TRANSFER_STORAGE_STORE.to_string(),
                    resource_request_storage_key(&task_id),
                ))
                .await?;
                if resource_task_snapshot(&task_id).is_some() {
                    continue;
                }
                insert_resource_task(snapshot);
                if !request_value.is_null() && !request_value.is_undefined() {
                    if let Ok(request) =
                        serde_wasm_bindgen::from_value::<WasmFileResourceRequest>(request_value)
                    {
                        RESOURCE_REQUESTS.with(|requests| {
                            requests.borrow_mut().insert(task_id.clone(), request);
                        });
                    }
                }
                restored = restored.saturating_add(1);
            }

            Ok(JsValue::from_f64(restored as f64))
        })
    }

    /// Set max concurrently running upload files.
    #[wasm_bindgen]
    pub fn set_upload_concurrency(&self, limit: usize) -> Promise {
        with_transfer_queue(self.file_client.app_id(), "upload", |queue| {
            queue.concurrency = limit.max(1);
        });
        dispatch_transfer_tasks(self.file_client.duplicate(), "upload");
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Set max concurrently running download files.
    #[wasm_bindgen]
    pub fn set_download_concurrency(&self, limit: usize) -> Promise {
        with_transfer_queue(self.file_client.app_id(), "download", |queue| {
            queue.concurrency = limit.max(1);
        });
        dispatch_transfer_tasks(self.file_client.duplicate(), "download");
        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Create a browser object URL for a cached file payload.
    #[wasm_bindgen]
    pub fn create_cached_file_object_url(
        &self,
        file_id: String,
        mime_type: Option<String>,
    ) -> Result<String, JsValue> {
        let data = load_file(&file_id).ok_or_else(|| {
            to_js_error(
                "NotFound",
                format!("file '{}' was not found in wasm store", file_id),
            )
        })?;
        let bytes = bytes_to_uint8_array(&data);
        let parts = js_sys::Array::new();
        parts.push(&bytes.buffer());

        let options = BlobPropertyBag::new();
        if let Some(mime_type) = mime_type
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            options.set_type(mime_type);
        }
        let blob =
            Blob::new_with_u8_array_sequence_and_options(&parts, &options).map_err(|err| {
                to_js_error(
                    "FileOperationError",
                    format!("create blob failed: {:?}", err),
                )
            })?;
        Url::create_object_url_with_blob(&blob).map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("create object url failed: {:?}", err),
            )
        })
    }

    /// Create a browser object URL from a `wasm://cache/{file_id}` path.
    #[wasm_bindgen]
    pub fn create_cached_file_object_url_from_path(
        &self,
        cache_path: String,
        mime_type: Option<String>,
    ) -> Result<String, JsValue> {
        let file_id = file_id_from_wasm_cache_path(&cache_path).ok_or_else(|| {
            to_js_error(
                "InvalidInput",
                format!(
                    "cache path '{}' must use wasm://cache/{{file_id}} format",
                    cache_path
                ),
            )
        })?;
        self.create_cached_file_object_url(file_id.to_string(), mime_type)
    }

    /// Save a cached file using the browser File System Access picker.
    #[wasm_bindgen]
    pub fn save_cached_file_with_picker(
        &self,
        file_id: String,
        suggested_name: Option<String>,
        mime_type: Option<String>,
    ) -> Result<Promise, JsValue> {
        let data = load_file(&file_id).ok_or_else(|| {
            to_js_error(
                "NotFound",
                format!("file '{}' was not found in wasm store", file_id),
            )
        })?;

        Ok(wasm_bindgen_futures::future_to_promise(async move {
            save_bytes_with_file_picker(data, suggested_name, mime_type).await?;
            Ok(JsValue::UNDEFINED)
        }))
    }

    /// Revoke a browser object URL created by `create_cached_file_object_url`.
    #[wasm_bindgen]
    pub fn revoke_object_url(&self, object_url: String) -> Result<(), JsValue> {
        Url::revoke_object_url(&object_url).map_err(|err| {
            to_js_error(
                "FileOperationError",
                format!("revoke object url failed: {:?}", err),
            )
        })
    }

    /// Resume an upload
    #[wasm_bindgen]
    pub fn resume_upload(
        &self,
        _upload_id: String,
        progress_callback: Option<js_sys::Function>,
    ) -> Promise {
        let operation_id = format!("resume:{}", _upload_id);
        wasm_bindgen_futures::future_to_promise(async move {
            if is_operation_cancelled(&operation_id) {
                clear_operation_cancelled(&operation_id);
                return Err(to_js_error(
                    "OperationCancelled",
                    format!("Operation '{}' was cancelled", operation_id),
                ));
            }
            let data = load_file(&_upload_id).ok_or_else(|| {
                to_js_error(
                    "NotFound",
                    format!("upload session '{}' was not found", _upload_id),
                )
            })?;
            report_progress(&progress_callback, data.len() as u64, data.len() as u64);

            Ok(JsValue::UNDEFINED)
        })
    }

    /// Clear the file cache
    #[wasm_bindgen]
    pub fn clear_cache(&mut self) -> Promise {
        FILE_STORE.with(|store| {
            store.borrow_mut().clear();
        });
        CANCELLED_OPERATIONS.with(|ops| {
            ops.borrow_mut().clear();
        });
        FILE_SEND_RECORDS.with(|records| {
            records.borrow_mut().clear();
        });
        self.cache_size.store(0, Ordering::Relaxed);

        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::UNDEFINED) })
    }

    /// Get the current cache size
    #[wasm_bindgen]
    pub fn get_cache_size(&self) -> Promise {
        let size =
            FILE_STORE.with(|store| store.borrow().values().map(|v| v.len() as u64).sum::<u64>());

        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::from(size)) })
    }

    /// Register a JS media engine function for Web/WASM.
    ///
    /// The function receives request JSON and should return JSON or a Promise
    /// resolving to JSON. Without a registered engine, media APIs return
    /// FeatureNotSupported while keeping the same API shape as native builds.
    #[wasm_bindgen]
    pub fn register_media_engine(engine: JsValue) {
        MEDIA_ENGINE.with(|slot| {
            *slot.borrow_mut() = Some(engine);
        });
    }

    #[wasm_bindgen]
    pub fn ffmpeg_probe_json(&self) -> String {
        let registered = MEDIA_ENGINE.with(|slot| slot.borrow().is_some());
        serde_json::json!({
            "linked": registered,
            "engine": if registered { "wasm-js-media-engine" } else { "none" },
            "has_vp9_decoder": false,
            "has_h264_encoder": false,
            "has_aac_encoder": false,
            "platform": "wasm",
            "reason": if registered { serde_json::Value::Null } else { serde_json::json!("registerMediaEngine is required on Web/WASM") },
        })
        .to_string()
    }

    #[wasm_bindgen]
    pub fn media_composition_capabilities_json(&self) -> String {
        let registered = MEDIA_ENGINE.with(|slot| slot.borrow().is_some());
        serde_json::json!({
            "schema_version": mp_sdk_core::media::composition::COMPOSITION_SCHEMA_VERSION,
            "status": if registered { "available" } else { "requires_media_engine" },
            "engines": {
                "wasm": {
                    "available": registered,
                    "name": if registered { "wasm-js-media-engine" } else { "none" },
                    "registration_required": true
                },
                "sdk_ffmpeg": {
                    "available": false,
                    "name": "none"
                },
                "platform_native": {
                    "available": false,
                    "name": "PlatformMediaCompositionProcessor",
                    "registration_required": true
                }
            },
            "engine_policies": ["Auto", "PreferSdkFfmpeg", "ForceSdkFfmpeg"],
            "output": {
                "default_container": "mp4",
                "containers": ["mp4"],
                "video_codecs": ["h264"],
                "audio_codecs": ["aac", "copy", "none"],
                "orientation_policy": "bake"
            },
            "tracks": ["video", "image", "tgs", "webm", "audio"],
            "transform": {
                "coordinate_space": "normalized",
                "keyframe_interpolation": ["linear", "hold"]
            }
        })
        .to_string()
    }

    #[wasm_bindgen]
    pub fn enqueue_media_task_json(&self, request_json: String) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let task_id = format!("media:{}", uuid::Uuid::new_v4());
            let now = js_sys::Date::now() as i64;
            let mut task = serde_json::json!({
                "task_id": task_id,
                "op": serde_json::from_str::<serde_json::Value>(&request_json)
                    .ok()
                    .and_then(|value| value.get("op").and_then(|op| op.as_str()).map(str::to_string))
                    .unwrap_or_else(|| "unknown".to_string()),
                "status": "failed",
                "progress": 1.0,
                "input_file_id": null,
                "output_file_id": null,
                "output_local_path": null,
                "result_json": null,
                "error": "Web/WASM media processing requires registerMediaEngine",
                "created_at_ms": now,
                "updated_at_ms": now,
            });

            let engine = MEDIA_ENGINE.with(|slot| slot.borrow().clone());
            if let Some(engine) = engine {
                task["status"] = serde_json::json!("completed");
                task["error"] = serde_json::Value::Null;
                let result = call_media_engine(&engine, &request_json).map_err(|err| {
                    to_js_error(
                        "FileOperationError",
                        format!("media engine call failed: {:?}", err),
                    )
                })?;
                let result =
                    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&result))
                        .await
                        .map_err(|err| {
                            to_js_error(
                                "FileOperationError",
                                format!("media engine promise failed: {:?}", err),
                            )
                        })?;
                let result_json = normalize_media_engine_result_json(result)?;
                if let Ok(result_value) = serde_json::from_str::<serde_json::Value>(&result_json) {
                    if let Some(output_file_id) = result_value
                        .get("output_file_id")
                        .and_then(|value| value.as_str())
                    {
                        task["output_file_id"] = serde_json::json!(output_file_id);
                    }
                    if let Some(output_local_path) = result_value
                        .get("output_local_path")
                        .and_then(|value| value.as_str())
                    {
                        task["output_local_path"] = serde_json::json!(output_local_path);
                    }
                }
                task["result_json"] = serde_json::json!(result_json);
            }

            MEDIA_TASKS.with(|tasks| {
                tasks.borrow_mut().insert(task_id.clone(), task.clone());
            });
            serde_wasm_bindgen::to_value(&task).map_err(|err| {
                to_js_error(
                    "SerializationError",
                    format!("media task serialization failed: {err}"),
                )
            })
        })
    }
    #[wasm_bindgen]
    pub fn enqueue_media_composition_json(&self, request_json: String) -> Promise {
        self.enqueue_media_task_json(request_json)
    }

    #[wasm_bindgen]
    pub fn get_media_task_json(&self, task_id: String) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let task = MEDIA_TASKS.with(|tasks| tasks.borrow().get(&task_id).cloned());
            match task {
                Some(task) => Ok(JsValue::from_str(&task.to_string())),
                None => Err(to_js_error(
                    "NotFound",
                    format!("media task '{}' was not found", task_id),
                )),
            }
        })
    }

    #[wasm_bindgen]
    pub fn list_media_tasks_json(&self, status: Option<String>) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let tasks = MEDIA_TASKS.with(|tasks| {
                tasks
                    .borrow()
                    .values()
                    .filter(|task| {
                        status
                            .as_deref()
                            .map(|status| {
                                task.get("status").and_then(|v| v.as_str()) == Some(status)
                            })
                            .unwrap_or(true)
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            });
            Ok(JsValue::from_str(
                &serde_json::Value::Array(tasks).to_string(),
            ))
        })
    }

    #[wasm_bindgen]
    pub fn cancel_media_task(&self, task_id: String) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let found = MEDIA_TASKS.with(|tasks| {
                let mut tasks = tasks.borrow_mut();
                let Some(task) = tasks.get_mut(&task_id) else {
                    return false;
                };
                task["status"] = serde_json::json!("cancelled");
                task["error"] = serde_json::json!("media task cancelled");
                task["updated_at_ms"] = serde_json::json!(js_sys::Date::now() as i64);
                true
            });
            if found {
                Ok(JsValue::UNDEFINED)
            } else {
                Err(to_js_error(
                    "NotFound",
                    format!("media task '{}' was not found", task_id),
                ))
            }
        })
    }

    #[wasm_bindgen]
    pub fn decode_cached_webm_first_frame_png(&self, file_id: String) -> Promise {
        self.enqueue_media_task_json(
            serde_json::json!({
                "op": "decode_webm_first_frame_png",
                "input": { "kind": "cached_file", "file_id": file_id },
            })
            .to_string(),
        )
    }

    #[wasm_bindgen]
    pub fn decode_cached_webm_frame_sequence_json(
        &self,
        file_id: String,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> Promise {
        self.enqueue_media_task_json(
            serde_json::json!({
                "op": "decode_webm_frame_sequence",
                "input": { "kind": "cached_file", "file_id": file_id },
                "options": {
                    "max_frames": max_frames,
                    "fallback_frame_interval_ms": fallback_frame_interval_ms,
                },
            })
            .to_string(),
        )
    }

    /// Compress a cached image and return derived file id.
    ///
    /// For JPEG, `quality` controls encoder quality in range 1..=100.
    /// For PNG, quality is ignored and image is re-encoded losslessly.
    #[wasm_bindgen]
    pub fn compress_cached_image(&self, file_id: String, quality: u8) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let source = load_file(&file_id).ok_or_else(|| {
                to_js_error(
                    "NotFound",
                    format!("file '{}' was not found in wasm store", file_id),
                )
            })?;

            let quality = quality.clamp(1, 100);
            let format = image::guess_format(&source).map_err(|err| {
                to_js_error(
                    "FileOperationError",
                    format!("failed to detect image format: {}", err),
                )
            })?;
            let target_fmt = match format {
                image::ImageFormat::Png => image::ImageFormat::Png,
                image::ImageFormat::Jpeg => image::ImageFormat::Jpeg,
                _ => {
                    return Err(to_js_error(
                        "InvalidInput",
                        "compress_cached_image only supports png/jpeg",
                    ))
                }
            };

            let img = image::load_from_memory(&source).map_err(|err| {
                to_js_error(
                    "FileOperationError",
                    format!("failed to decode image: {}", err),
                )
            })?;
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            if w == 0 || h == 0 {
                return Err(to_js_error(
                    "FileOperationError",
                    "source image dimensions are invalid",
                ));
            }

            let mut encoded = Vec::new();
            match target_fmt {
                image::ImageFormat::Png => {
                    use image::ImageEncoder as _;
                    let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
                    encoder
                        .write_image(rgba.as_raw(), w, h, image::ColorType::Rgba8.into())
                        .map_err(|err| {
                            to_js_error(
                                "FileOperationError",
                                format!("failed to encode png: {}", err),
                            )
                        })?;
                }
                image::ImageFormat::Jpeg => {
                    let mut encoder =
                        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality);
                    let rgb = image::DynamicImage::ImageRgba8(rgba.clone()).to_rgb8();
                    encoder
                        .encode(rgb.as_raw(), w, h, image::ColorType::Rgb8.into())
                        .map_err(|err| {
                            to_js_error(
                                "FileOperationError",
                                format!("failed to encode jpeg: {}", err),
                            )
                        })?;
                }
                _ => {
                    return Err(to_js_error(
                        "InvalidInput",
                        "compress_cached_image only supports png/jpeg",
                    ))
                }
            }

            let derived_id = format!("{}__compress_q{}", file_id, quality);
            store_file(derived_id.clone(), encoded);
            Ok(JsValue::from_str(&derived_id))
        })
    }
}

impl FileManager {
    pub(crate) fn duplicate(&self) -> Self {
        Self {
            file_client: self.file_client.duplicate(),
            cache_size: Arc::clone(&self.cache_size),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_futures::JsFuture;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn test_file_client_creation() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        assert_eq!(file_client.api_endpoint, "https://api.example.com");
    }

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen_test]
    fn test_file_runtime_diagnostics_empty_without_runtime() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let value = file_client
            .drain_file_runtime_diagnostics()
            .expect("diagnostics json");
        let diagnostics: Vec<WasmFileRuntimeDiagnostic> =
            serde_wasm_bindgen::from_value(value).expect("diagnostics array");
        assert!(diagnostics.is_empty());
    }

    #[wasm_bindgen_test]
    fn test_video_cover_resource_metadata_uses_stable_non_empty_values() {
        let options = parse_wasm_video_cover_upload_options(Some(
            r#"{"cover":{"cover_time_ms":1500,"cover_quality":72,"cover_format":"jpg","cover_source":"uploaded"}}"#,
        ))
        .expect("parse cover options");
        let cover_params_json = wasm_video_cover_params_json(&options);
        let cover_params: serde_json::Value =
            serde_json::from_str(&cover_params_json).expect("cover params json");

        assert_eq!(cover_params["cover_time_ms"], 1500);
        assert_eq!(cover_params["cover_quality"], 72);
        assert_eq!(cover_params["cover_format"], "jpg");
        assert_eq!(cover_params["cover_source"], "uploaded");
        assert_ne!(stable_u64_hash(&cover_params_json), 0);

        let source_uuid = source_uuid_from_local_ids("video-local", "cover-local");
        assert_eq!(source_uuid.len(), 32);
        assert!(source_uuid.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(source_uuid, "00000000000000000000000000000000");
    }

    #[wasm_bindgen_test(async)]
    async fn test_prepare_and_upload_video_with_cover_json_uploads_cached_files() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        store_file(
            "direct-video-resource".to_string(),
            b"direct-video".to_vec(),
        );
        store_file(
            "direct-cover-resource".to_string(),
            b"direct-cover".to_vec(),
        );
        let value = JsFuture::from(
            manager.prepare_and_upload_video_with_cover_json(
                "direct-video-resource".to_string(),
                "direct-cover-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 1100,
                            "cover_quality": 63,
                            "cover_format": "jpg",
                            "cover_source": "uploaded"
                        }
                    })
                    .to_string(),
                ),
                None,
            ),
        )
        .await
        .expect("direct video+cover upload should succeed");
        let output: serde_json::Value =
            serde_wasm_bindgen::from_value(value).expect("output should be json");

        assert_eq!(output["video"]["local_file_id"], "direct-video-resource");
        assert_eq!(output["cover"]["local_file_id"], "direct-cover-resource");
        assert_eq!(output["cover_params_json"].as_str().is_some(), true);
        assert_ne!(output["variant_param_hash"], 0);
        assert!(output["video"]["server_file_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        assert!(output["cover"]["server_file_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));

        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_prepare_and_upload_video_extracting_cover_json_uses_media_engine() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |request_json: JsValue| -> JsValue {
            let request = request_json
                .as_string()
                .expect("media request should be json string");
            let request: serde_json::Value =
                serde_json::from_str(&request).expect("media request parses");
            assert_eq!(request["op"], "extract_video_cover");
            assert!(request["task_id"]
                .as_str()
                .is_some_and(|value| value.starts_with("direct:")));
            assert_eq!(request["input"]["file_id"], "direct-extract-video-resource");
            assert_eq!(request["cover"]["cover_time_ms"], 1300);

            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "direct-extract-video-resource__wasm_cover_1300_q67_jpg",
                    "mime_type": "image/jpeg",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"direct-extracted-cover")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());

        store_file(
            "direct-extract-video-resource".to_string(),
            b"direct-extract-video".to_vec(),
        );
        let value = JsFuture::from(
            manager.prepare_and_upload_video_extracting_cover_json(
                "direct-extract-video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 1300,
                            "cover_quality": 67,
                            "cover_format": "jpg",
                            "cover_source": "wasm_media_engine"
                        }
                    })
                    .to_string(),
                ),
                None,
            ),
        )
        .await
        .expect("direct extracting-cover upload should succeed");
        let output: serde_json::Value =
            serde_wasm_bindgen::from_value(value).expect("output should be json");

        assert_eq!(
            output["video"]["local_file_id"],
            "direct-extract-video-resource"
        );
        assert_eq!(
            output["cover"]["local_file_id"],
            "direct-extract-video-resource__wasm_cover_1300_q67_jpg"
        );
        assert!(load_file("direct-extract-video-resource__wasm_cover_1300_q67_jpg").is_some());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_prepare_and_upload_video_extracting_cover_json_rejects_empty_cover_bytes() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |_request_json: JsValue| -> JsValue {
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "empty-cover-output",
                    "mime_type": "image/jpeg",
                    "output_bytes_base64": ""
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());
        store_file(
            "empty-cover-video-resource".to_string(),
            b"empty-cover-video".to_vec(),
        );

        let result = JsFuture::from(manager.prepare_and_upload_video_extracting_cover_json(
            "empty-cover-video-resource".to_string(),
            None,
            None,
        ))
        .await;

        assert!(result.is_err());
        let message = result
            .err()
            .map(|err| js_error_message(&err))
            .expect("error message");
        assert!(
            message.contains("output_bytes_base64 cannot be empty"),
            "unexpected error message: {message}"
        );
        assert!(load_file("empty-cover-output").is_none());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_prepare_and_upload_video_extracting_cover_json_rejects_mismatched_mime() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |_request_json: JsValue| -> JsValue {
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "mismatched-mime-cover",
                    "mime_type": "image/jpeg",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"not-really-png")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());
        store_file(
            "mismatched-mime-video-resource".to_string(),
            b"mismatched-mime-video".to_vec(),
        );

        let result = JsFuture::from(
            manager.prepare_and_upload_video_extracting_cover_json(
                "mismatched-mime-video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 0,
                            "cover_quality": 80,
                            "cover_format": "png"
                        }
                    })
                    .to_string(),
                ),
                None,
            ),
        )
        .await;

        assert!(result.is_err());
        let message = result
            .err()
            .map(|err| js_error_message(&err))
            .expect("error message");
        assert!(
            message.contains("mime_type does not match requested cover_format"),
            "unexpected error message: {message}"
        );
        assert!(load_file("mismatched-mime-cover").is_none());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_prepare_and_upload_video_extracting_cover_json_rejects_oversized_cover_output() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |_request_json: JsValue| -> JsValue {
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "oversized-cover-output",
                    "mime_type": "image/jpeg",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode([7_u8; 9])
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());
        store_file(
            "oversized-cover-video-resource".to_string(),
            b"oversized-cover-video".to_vec(),
        );

        let result = JsFuture::from(
            manager.prepare_and_upload_video_extracting_cover_json(
                "oversized-cover-video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_format": "jpg",
                            "max_cover_output_bytes": 8
                        }
                    })
                    .to_string(),
                ),
                None,
            ),
        )
        .await;

        assert!(result.is_err());
        let message = result
            .err()
            .map(|err| js_error_message(&err))
            .expect("error message");
        assert!(
            message.contains("exceeds max_cover_output_bytes"),
            "unexpected error message: {message}"
        );
        assert!(load_file("oversized-cover-output").is_none());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_prepare_and_upload_video_extracting_cover_json_rejects_time_drift() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |_request_json: JsValue| -> JsValue {
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "time-drift-cover-output",
                    "mime_type": "image/jpeg",
                    "actual_time_ms": 5000,
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"time-drift-cover")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());
        store_file(
            "time-drift-video-resource".to_string(),
            b"time-drift-video".to_vec(),
        );

        let result = JsFuture::from(
            manager.prepare_and_upload_video_extracting_cover_json(
                "time-drift-video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 1000,
                            "cover_format": "jpg",
                            "cover_time_tolerance_ms": 250
                        }
                    })
                    .to_string(),
                ),
                None,
            ),
        )
        .await;

        assert!(result.is_err());
        let message = result
            .err()
            .map(|err| js_error_message(&err))
            .expect("error message");
        assert!(
            message.contains("actual_time_ms drift"),
            "unexpected error message: {message}"
        );
        assert!(load_file("time-drift-cover-output").is_none());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_registered_media_engine_extracts_cover_for_video_resource_task() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |request_json: JsValue| -> JsValue {
            let request = request_json
                .as_string()
                .expect("media request should be json string");
            let request: serde_json::Value =
                serde_json::from_str(&request).expect("media request parses");
            assert_eq!(request["op"], "extract_video_cover");
            assert_eq!(request["input"]["file_id"], "video-resource");
            assert_eq!(request["cover"]["cover_time_ms"], 900);
            assert_eq!(request["cover"]["cover_quality"], 61);

            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "video-resource__wasm_cover_900_q61_jpg",
                    "mime_type": "image/jpeg",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"wasm-cover-bytes")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());

        store_file("video-resource".to_string(), b"wasm-video-bytes".to_vec());
        let task_value = JsFuture::from(
            manager.enqueue_prepare_and_upload_video_extracting_cover_json(
                "video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 900,
                            "cover_quality": 61,
                            "cover_format": "jpg",
                            "cover_source": "wasm_media_engine"
                        }
                    })
                    .to_string(),
                ),
            ),
        )
        .await
        .expect("enqueue extracting-cover resource task");
        let task: serde_json::Value =
            serde_wasm_bindgen::from_value(task_value).expect("task should be json");
        let task_id = task["task_id"].as_str().expect("task id").to_string();

        for _ in 0..12 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let snapshot_value = manager
            .get_file_resource_task(task_id)
            .expect("resource task should exist");
        let snapshot: serde_json::Value =
            serde_wasm_bindgen::from_value(snapshot_value).expect("snapshot should be json");
        assert_eq!(
            snapshot["status"], "completed",
            "resource task snapshot: {}",
            snapshot
        );
        let output_json = snapshot["output_json"]
            .as_str()
            .expect("completed task should include output_json");
        let output: serde_json::Value =
            serde_json::from_str(output_json).expect("video upload output");
        assert_eq!(
            output["cover"]["local_file_id"],
            "video-resource__wasm_cover_900_q61_jpg"
        );
        assert!(output["cover"]["server_file_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        assert_eq!(output["video"]["local_file_id"], "video-resource");
        assert!(output["video"]["server_file_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        assert!(load_file("video-resource__wasm_cover_900_q61_jpg").is_some());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_restored_extracting_cover_resource_task_resumes_with_media_engine() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let mut storage = StorageManager::new(format!(
            "mp_resource_extract_cover_{}",
            uuid::Uuid::new_v4()
        ));

        JsFuture::from(storage.initialize())
            .await
            .expect("storage should initialize");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach should succeed");
        store_file(
            "restore-video-resource".to_string(),
            b"restore-video".to_vec(),
        );
        let task_value = JsFuture::from(
            manager.enqueue_prepare_and_upload_video_extracting_cover_json(
                "restore-video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 1200,
                            "cover_quality": 66,
                            "cover_format": "jpg",
                            "cover_source": "wasm_media_engine"
                        }
                    })
                    .to_string(),
                ),
            ),
        )
        .await
        .expect("enqueue extracting-cover resource task");
        let task: serde_json::Value =
            serde_wasm_bindgen::from_value(task_value).expect("task should be json");
        let task_id = task["task_id"].as_str().expect("task id").to_string();

        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }
        let failed = manager
            .get_file_resource_task(task_id.clone())
            .expect("resource task should exist before reload");
        let failed: serde_json::Value =
            serde_wasm_bindgen::from_value(failed).expect("failed task json");
        assert_eq!(failed["status"], "failed");
        assert!(failed["error_message"]
            .as_str()
            .is_some_and(|message| message.contains("register_media_engine")));

        reset_file_transfer_test_state();
        store_file(
            "restore-video-resource".to_string(),
            b"restore-video".to_vec(),
        );
        let restored_manager = FileManager::new(&file_client);
        JsFuture::from(restored_manager.attach_transfer_storage(&storage))
            .await
            .expect("restore should succeed");
        let restored = restored_manager
            .get_file_resource_task(task_id.clone())
            .expect("restored resource task");
        let restored: serde_json::Value =
            serde_wasm_bindgen::from_value(restored).expect("restored task json");
        assert_eq!(restored["status"], "failed");
        assert!(restored_manager
            .get_file_resource_task_request(task_id.clone())
            .is_some());

        let engine = Object::new();
        let process_media = Closure::wrap(Box::new(move |request_json: JsValue| -> JsValue {
            let request = request_json
                .as_string()
                .expect("media request should be json string");
            let request: serde_json::Value =
                serde_json::from_str(&request).expect("media request parses");
            assert_eq!(request["op"], "extract_video_cover");
            assert_eq!(request["input"]["file_id"], "restore-video-resource");
            assert_eq!(request["cover"]["cover_time_ms"], 1200);
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "restore-video-resource__wasm_cover_1200_q66_jpg",
                    "mime_type": "image/jpeg",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"restored-cover-bytes")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("processMedia"),
            process_media.as_ref(),
        )
        .expect("set processMedia");
        FileManager::register_media_engine(engine.into());

        JsFuture::from(restored_manager.resume_file_resource_task(task_id.clone()))
            .await
            .expect("resume restored extracting-cover resource task");
        for _ in 0..12 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let completed = restored_manager
            .get_file_resource_task(task_id)
            .expect("completed resource task");
        let completed: serde_json::Value =
            serde_wasm_bindgen::from_value(completed).expect("completed task json");
        assert_eq!(
            completed["status"], "completed",
            "completed resource task: {}",
            completed
        );
        let output_json = completed["output_json"]
            .as_str()
            .expect("completed task output_json");
        let output: serde_json::Value =
            serde_json::from_str(output_json).expect("video upload output");
        assert_eq!(
            output["cover"]["local_file_id"],
            "restore-video-resource__wasm_cover_1200_q66_jpg"
        );
        assert!(load_file("restore-video-resource__wasm_cover_1200_q66_jpg").is_some());

        process_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_restored_extracting_cover_resource_task_without_media_engine_keeps_request() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let mut storage = StorageManager::new(format!(
            "mp_resource_extract_cover_missing_engine_{}",
            uuid::Uuid::new_v4()
        ));

        JsFuture::from(storage.initialize())
            .await
            .expect("storage should initialize");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach should succeed");
        store_file(
            "missing-engine-video-resource".to_string(),
            b"missing-engine-video".to_vec(),
        );
        let task_value = JsFuture::from(
            manager.enqueue_prepare_and_upload_video_extracting_cover_json(
                "missing-engine-video-resource".to_string(),
                Some(
                    serde_json::json!({
                        "cover": {
                            "cover_time_ms": 700,
                            "cover_quality": 59,
                            "cover_format": "jpg",
                            "cover_source": "wasm_media_engine"
                        }
                    })
                    .to_string(),
                ),
            ),
        )
        .await
        .expect("enqueue extracting-cover resource task");
        let task: serde_json::Value =
            serde_wasm_bindgen::from_value(task_value).expect("task should be json");
        let task_id = task["task_id"].as_str().expect("task id").to_string();

        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        reset_file_transfer_test_state();
        store_file(
            "missing-engine-video-resource".to_string(),
            b"missing-engine-video".to_vec(),
        );
        let restored_manager = FileManager::new(&file_client);
        JsFuture::from(restored_manager.attach_transfer_storage(&storage))
            .await
            .expect("restore should succeed");
        assert!(restored_manager
            .get_file_resource_task_request(task_id.clone())
            .is_some());

        JsFuture::from(restored_manager.resume_file_resource_task(task_id.clone()))
            .await
            .expect("resume dispatch should succeed");
        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let failed = restored_manager
            .get_file_resource_task(task_id.clone())
            .expect("failed resource task");
        let failed: serde_json::Value =
            serde_wasm_bindgen::from_value(failed).expect("failed task json");
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["error_code"], "unsupported");
        assert!(failed["error_message"]
            .as_str()
            .is_some_and(|message| message.contains("register_media_engine")));
        assert!(restored_manager
            .get_file_resource_task_request(task_id)
            .is_some());

        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_upload_then_download_roundtrip() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let payload = b"hello-from-wasm-file-client";
        let input = Uint8Array::from(payload.as_slice());

        let upload_result =
            JsFuture::from(file_client.upload_with_progress(&input, "hello.txt".to_string(), None))
                .await
                .expect("upload should succeed");
        let file_id = upload_result
            .as_string()
            .expect("upload should return file id");

        let download_result = JsFuture::from(file_client.download_with_progress(file_id, None))
            .await
            .expect("download should succeed");
        let bytes = Uint8Array::new(&download_result).to_vec();

        assert_eq!(bytes, payload);
    }

    #[wasm_bindgen_test(async)]
    async fn test_download_missing_file_returns_error() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let result =
            JsFuture::from(file_client.download_with_progress("missing-id".to_string(), None))
                .await;
        assert!(result.is_err());
    }

    #[wasm_bindgen_test(async)]
    async fn test_file_manager_compress_cached_image_roundtrip() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let width = 4u32;
        let height = 4u32;
        let mut rgba = vec![0_u8; (width * height * 4) as usize];
        for px in rgba.chunks_mut(4) {
            px[0] = 0x12;
            px[1] = 0x34;
            px[2] = 0x56;
            px[3] = 0xFF;
        }
        let mut encoded_png = Vec::new();
        {
            use image::ImageEncoder as _;
            let encoder = image::codecs::png::PngEncoder::new(&mut encoded_png);
            encoder
                .write_image(&rgba, width, height, image::ColorType::Rgba8.into())
                .expect("encode png");
        }

        let upload_input = Uint8Array::from(encoded_png.as_slice());
        let upload_result = JsFuture::from(file_client.upload_with_progress(
            &upload_input,
            "compress-source.png".to_string(),
            None,
        ))
        .await
        .expect("upload should succeed");
        let src_file_id = upload_result
            .as_string()
            .expect("upload should return file id");

        let compress_result =
            JsFuture::from(manager.compress_cached_image(src_file_id.clone(), 55))
                .await
                .expect("compress should succeed");
        let derived_file_id = compress_result
            .as_string()
            .expect("compress should return derived file id");
        assert!(derived_file_id.contains("__compress_q55"));

        let download_result =
            JsFuture::from(file_client.download_with_progress(derived_file_id, None))
                .await
                .expect("download derived image should succeed");
        let bytes = Uint8Array::new(&download_result).to_vec();
        assert!(!bytes.is_empty());
    }

    #[wasm_bindgen_test(async)]
    async fn test_registered_media_engine_completes_custom_emoji_frame_sequence_task() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Closure::wrap(Box::new(move |request_json: JsValue| -> JsValue {
            let request = request_json
                .as_string()
                .expect("media request should be json string");
            let request: serde_json::Value =
                serde_json::from_str(&request).expect("media request parses");
            assert_eq!(request["op"], "decode_webm_frame_sequence");
            assert_eq!(request["input"]["kind"], "cached_file");
            assert_eq!(request["input"]["file_id"], "emoji-webm-fixture");

            JsValue::from_str(
                &serde_json::json!({
                    "file_id": "emoji-webm-fixture__webm_frame_sequence",
                    "source_file_id": "emoji-webm-fixture",
                    "frame_duration_ms": 33,
                    "frames": [
                        "wasm://media/emoji-webm-fixture/frame_000001.png",
                        "wasm://media/emoji-webm-fixture/frame_000002.png"
                    ]
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        FileManager::register_media_engine(
            engine.as_ref().unchecked_ref::<Function>().clone().into(),
        );

        let probe: serde_json::Value =
            serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe json");
        assert_eq!(probe["linked"], true);
        assert_eq!(probe["engine"], "wasm-js-media-engine");

        let task_value = JsFuture::from(manager.decode_cached_webm_frame_sequence_json(
            "emoji-webm-fixture".to_string(),
            8,
            33,
        ))
        .await
        .expect("media task should complete through registered engine");
        let task: serde_json::Value =
            serde_wasm_bindgen::from_value(task_value).expect("task should be json");
        assert_eq!(task["status"], "completed");
        assert_eq!(task["error"], serde_json::Value::Null);

        let result_json = task["result_json"]
            .as_str()
            .expect("task should include result_json");
        let manifest: serde_json::Value =
            serde_json::from_str(result_json).expect("manifest json parses");
        assert_eq!(manifest["source_file_id"], "emoji-webm-fixture");
        assert_eq!(manifest["frame_duration_ms"], 33);
        assert_eq!(manifest["frames"].as_array().expect("frames").len(), 2);

        let listed_value =
            JsFuture::from(manager.list_media_tasks_json(Some("completed".to_string())))
                .await
                .expect("list completed media tasks");
        let listed_json = listed_value
            .as_string()
            .expect("list should return json string");
        let listed: serde_json::Value =
            serde_json::from_str(&listed_json).expect("media task list parses");
        assert_eq!(listed.as_array().expect("task list").len(), 1);

        engine.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_registered_media_engine_object_composes_media_task() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let compose_media = Closure::wrap(Box::new(move |request_json: JsValue| -> JsValue {
            let request = request_json
                .as_string()
                .expect("composition request should be json string");
            let request: serde_json::Value =
                serde_json::from_str(&request).expect("composition request parses");
            assert_eq!(request["op"], "compose");
            assert_eq!(
                request["timeline"]["tracks"][0]["source"]["file_id"],
                "video-fixture"
            );

            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "video-fixture__composition_export",
                    "output_local_path": "memory://media-output/123456_42.mp4",
                    "media_kind": "composition_export",
                    "engine": "wasm-composeMedia-test"
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("composeMedia"),
            compose_media.as_ref(),
        )
        .expect("set composeMedia");

        FileManager::register_media_engine(engine.into());

        let capabilities: serde_json::Value =
            serde_json::from_str(&manager.media_composition_capabilities_json())
                .expect("capabilities json parses");
        assert_eq!(capabilities["status"], "available");
        assert_eq!(capabilities["engines"]["wasm"]["available"], true);

        let request_json = serde_json::json!({
            "op": "compose",
            "timeline": {
                "tracks": [
                    {
                        "id": "video",
                        "kind": "video",
                        "source": {
                            "kind": "cached_file",
                            "file_id": "video-fixture"
                        }
                    }
                ]
            },
            "output": {
                "container": "mp4",
                "output_local_path": "memory://media-output/123456_42.mp4"
            }
        })
        .to_string();
        let task_value = JsFuture::from(manager.enqueue_media_composition_json(request_json))
            .await
            .expect("composition task should complete through composeMedia");
        let task: serde_json::Value =
            serde_wasm_bindgen::from_value(task_value).expect("task should be json");
        assert_eq!(task["op"], "compose");
        assert_eq!(task["status"], "completed");
        assert_eq!(task["error"], serde_json::Value::Null);

        let result_json = task["result_json"]
            .as_str()
            .expect("task should include result_json");
        let result: serde_json::Value =
            serde_json::from_str(result_json).expect("result json parses");
        assert_eq!(
            result["output_file_id"],
            "video-fixture__composition_export"
        );
        assert_eq!(
            result["output_local_path"],
            "memory://media-output/123456_42.mp4"
        );
        assert_eq!(result["engine"], "wasm-composeMedia-test");

        compose_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_registered_media_engine_object_imports_composition_output_bytes_to_cache() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let engine = Object::new();
        let compose_media = Closure::wrap(Box::new(move |_request_json: JsValue| -> JsValue {
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "video-fixture__composition_export",
                    "output_local_path": "memory://media-output/123456_42.mp4",
                    "mime_type": "video/mp4",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"fake-mp4-bytes")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("composeMedia"),
            compose_media.as_ref(),
        )
        .expect("set composeMedia");
        FileManager::register_media_engine(engine.into());

        let request_json = serde_json::json!({
            "op": "compose",
            "timeline": { "tracks": [] },
            "output": { "container": "mp4" }
        })
        .to_string();
        let task_value = JsFuture::from(manager.enqueue_media_composition_json(request_json))
            .await
            .expect("composition task should complete");
        let task: serde_json::Value =
            serde_wasm_bindgen::from_value(task_value).expect("task should be json");
        assert_eq!(task["output_file_id"], "video-fixture__composition_export");
        assert_eq!(
            task["output_local_path"],
            "wasm://cache/video-fixture__composition_export"
        );

        let cached = load_file("video-fixture__composition_export")
            .expect("composition output bytes should be stored in wasm cache");
        assert_eq!(cached, b"fake-mp4-bytes");

        let result_json = task["result_json"]
            .as_str()
            .expect("task should include result_json");
        let result: serde_json::Value =
            serde_json::from_str(result_json).expect("result json parses");
        assert_eq!(
            result["output_file_id"],
            "video-fixture__composition_export"
        );
        assert_eq!(
            result["output_local_path"],
            "wasm://cache/video-fixture__composition_export"
        );
        assert!(result.get("output_bytes_base64").is_none());

        compose_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_registered_media_engine_persists_composition_output_bytes_to_storage() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        // SDK-FIX 2: every other attach_transfer_storage test opens the IndexedDB
        // first. This one did not, so attach failed with "Database not initialized".
        let mut storage = StorageManager::new(format!("mp_media_output_{}", uuid::Uuid::new_v4()));
        JsFuture::from(storage.initialize())
            .await
            .expect("storage init should succeed");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach storage should succeed");

        let engine = Object::new();
        let compose_media = Closure::wrap(Box::new(move |_request_json: JsValue| -> JsValue {
            JsValue::from_str(
                &serde_json::json!({
                    "output_file_id": "video-fixture__persistent_export",
                    "mime_type": "video/mp4",
                    "output_bytes_base64": base64::engine::general_purpose::STANDARD.encode(b"persistent-mp4-bytes")
                })
                .to_string(),
            )
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        Reflect::set(
            &engine,
            &JsValue::from_str("composeMedia"),
            compose_media.as_ref(),
        )
        .expect("set composeMedia");
        FileManager::register_media_engine(engine.into());

        let request_json = serde_json::json!({
            "op": "compose",
            "timeline": { "tracks": [] },
            "output": { "container": "mp4" }
        })
        .to_string();
        JsFuture::from(manager.enqueue_media_composition_json(request_json))
            .await
            .expect("composition task should complete");

        for _ in 0..4 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let stored_value = JsFuture::from(storage.retrieve(
            TRANSFER_STORAGE_STORE.to_string(),
            media_output_storage_key("video-fixture__persistent_export"),
        ))
        .await
        .expect("retrieve persisted media output");
        let stored = Uint8Array::new(&stored_value).to_vec();
        assert_eq!(stored, b"persistent-mp4-bytes");

        compose_media.forget();
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_cancel_running_upload_task_keeps_cancelled_status() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let payload = vec![42_u8; 1024 * 1024];
        let input = Uint8Array::from(payload.as_slice());

        let task_id_value =
            JsFuture::from(manager.enqueue_upload_file(&input, "cancel-me.bin".to_string()))
                .await
                .expect("enqueue should succeed");
        let task_id = task_id_value
            .as_string()
            .expect("enqueue should return task id");

        JsFuture::from(manager.cancel_transfer(task_id.clone()))
            .await
            .expect("cancel should succeed");

        for _ in 0..4 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        assert_eq!(manager.get_transfer_task_status(task_id), "cancelled");
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_retry_cancelled_upload_task_requeues_and_completes() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let input = Uint8Array::from(b"retry-cancelled-upload".as_slice());

        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");
        let task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "retry-cancelled-upload.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");

        JsFuture::from(manager.cancel_transfer(task_id.clone()))
            .await
            .expect("cancel should succeed");
        assert_eq!(
            manager.get_transfer_task_status(task_id.clone()),
            "cancelled"
        );

        JsFuture::from(manager.resume_all_uploads())
            .await
            .expect("resume uploads should succeed");
        JsFuture::from(manager.retry_transfer(task_id.clone()))
            .await
            .expect("retry should succeed");
        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let snapshot_value = manager
            .get_transfer_task(task_id)
            .expect("task snapshot should exist");
        let snapshot: serde_json::Value =
            serde_wasm_bindgen::from_value(snapshot_value).expect("snapshot should be json");
        assert_eq!(snapshot["status"], "completed");
        assert!(snapshot["file_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_completed_upload_task_releases_in_memory_request_snapshot() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let input = Uint8Array::from(b"release-completed-upload-request".as_slice());

        let task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "release-completed-upload.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");

        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        assert_eq!(
            manager.get_transfer_task_status(task_id.clone()),
            "completed"
        );
        assert!(
            !manager.is_transfer_resumable(task_id),
            "completed upload should release its in-memory request snapshot"
        );
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_remove_cancelled_upload_task_releases_request_snapshot() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let input = Uint8Array::from(b"remove-cancelled-upload-request".as_slice());

        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");
        let task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "remove-cancelled-upload.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");

        JsFuture::from(manager.cancel_transfer(task_id.clone()))
            .await
            .expect("cancel should succeed");
        assert!(manager.is_transfer_resumable(task_id.clone()));

        JsFuture::from(manager.remove_transfer(task_id.clone()))
            .await
            .expect("remove should succeed");

        assert_eq!(manager.get_transfer_task_status(task_id.clone()), "unknown");
        assert!(manager.get_transfer_task(task_id.clone()).is_none());
        assert!(!manager.is_transfer_resumable(task_id));
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_unknown_transfer_controls_return_not_found() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let pause_result = JsFuture::from(manager.pause_transfer("missing-task".to_string())).await;
        assert!(pause_result.is_err());

        let resume_result =
            JsFuture::from(manager.resume_transfer("missing-task".to_string())).await;
        assert!(resume_result.is_err());

        let cancel_result =
            JsFuture::from(manager.cancel_transfer("missing-task".to_string())).await;
        assert!(cancel_result.is_err());
        assert_eq!(
            manager.get_transfer_task_status("missing-task".to_string()),
            "unknown"
        );
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_download_queue_task_snapshot_includes_output_cache_path() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let payload = b"wasm-download-task-snapshot";
        let input = Uint8Array::from(payload.as_slice());

        let upload_result = JsFuture::from(file_client.upload_with_progress(
            &input,
            "snapshot.txt".to_string(),
            None,
        ))
        .await
        .expect("upload should succeed");
        let file_id = upload_result
            .as_string()
            .expect("upload should return file id");

        let task_id_value = JsFuture::from(manager.enqueue_download_file(file_id.clone()))
            .await
            .expect("enqueue download should succeed");
        let task_id = task_id_value
            .as_string()
            .expect("enqueue should return task id");

        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let snapshot_value = manager
            .get_transfer_task(task_id)
            .expect("task snapshot should exist");
        let snapshot: serde_json::Value =
            serde_wasm_bindgen::from_value(snapshot_value).expect("snapshot should be json");

        assert_eq!(snapshot["kind"], "download");
        assert_eq!(snapshot["status"], "completed");
        assert_eq!(snapshot["file_id"], file_id);
        assert_eq!(
            snapshot["local_path"],
            format!("wasm://cache/{}", snapshot["file_id"].as_str().unwrap())
        );
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_download_queue_dedupes_same_file_id() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        JsFuture::from(manager.pause_all_downloads())
            .await
            .expect("pause downloads should succeed");
        let first = JsFuture::from(manager.enqueue_download_file("dedupe-file".to_string()))
            .await
            .expect("enqueue first download should succeed")
            .as_string()
            .expect("first download task id");
        let second = JsFuture::from(manager.enqueue_download_file("dedupe-file".to_string()))
            .await
            .expect("enqueue duplicate download should succeed")
            .as_string()
            .expect("second download task id");

        assert_eq!(first, second);

        let downloads_value = manager
            .list_transfer_tasks(Some("download".to_string()), None)
            .expect("download list should serialize");
        let downloads: Vec<serde_json::Value> =
            serde_wasm_bindgen::from_value(downloads_value).expect("download list should be json");
        assert_eq!(downloads.len(), 1);
        assert_eq!(downloads[0]["dedupe_key"], "download:dedupe-file");
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_remove_cached_file_family_removes_send_records() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        store_file("wasm-send-source".to_string(), b"source".to_vec());
        store_file(
            "wasm-send-source__variant_center_crop_4x4_png".to_string(),
            b"variant".to_vec(),
        );
        manager
            .record_file_send_json(
                "wasm-send-source".to_string(),
                "user:42".to_string(),
                None,
                Some("msg-1".to_string()),
                None,
            )
            .expect("record source send");
        manager
            .record_file_send_json(
                "wasm-send-source__variant_center_crop_4x4_png".to_string(),
                "user:42".to_string(),
                None,
                None,
                None,
            )
            .expect("record variant send");

        let before = manager
            .list_file_send_records_json(Some("wasm-send-source".to_string()), None)
            .expect("list before removal");
        let before_records: Vec<serde_json::Value> =
            serde_wasm_bindgen::from_value(before).expect("records before json");
        assert_eq!(before_records.len(), 1);

        JsFuture::from(manager.remove_cached_file_family("wasm-send-source".to_string()))
            .await
            .expect("remove cached family");

        let after = manager
            .list_file_send_records_json(None, None)
            .expect("list after removal");
        let after_records: Vec<serde_json::Value> =
            serde_wasm_bindgen::from_value(after).expect("records after json");
        assert!(after_records.is_empty());
        assert!(load_file("wasm-send-source").is_none());
        assert!(load_file("wasm-send-source__variant_center_crop_4x4_png").is_none());
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_not_found_download_blocks_wasm_requeue_and_retry() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("".to_string());
        let file_client = FileClient::new("".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let first = JsFuture::from(manager.enqueue_download_file("missing-wasm-file".to_string()))
            .await
            .expect("enqueue missing download should succeed")
            .as_string()
            .expect("missing download task id");

        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let snapshot_value = manager
            .get_transfer_task(first.clone())
            .expect("task snapshot should exist");
        let snapshot: serde_json::Value =
            serde_wasm_bindgen::from_value(snapshot_value).expect("snapshot should be json");
        assert_eq!(snapshot["status"], "failed");
        assert_eq!(snapshot["failure_code"], "not_found");

        let second = JsFuture::from(manager.enqueue_download_file("missing-wasm-file".to_string()))
            .await
            .expect("repeat missing download should return cached task")
            .as_string()
            .expect("missing download task id");
        assert_eq!(first, second);

        let retry = JsFuture::from(manager.retry_transfer(first.clone())).await;
        assert!(retry.is_err());
        assert_eq!(manager.get_transfer_task_status(first.clone()), "failed");

        let downloads_value = manager
            .list_transfer_tasks(Some("download".to_string()), None)
            .expect("download list should serialize");
        let downloads: Vec<serde_json::Value> =
            serde_wasm_bindgen::from_value(downloads_value).expect("download list should be json");
        assert_eq!(downloads.len(), 1);
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_list_transfer_tasks_filters_by_kind_and_status() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");
        JsFuture::from(manager.pause_all_downloads())
            .await
            .expect("pause downloads should succeed");

        let input = Uint8Array::from(b"queued-list-upload".as_slice());
        let upload_task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "queued-list-upload.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");
        let download_task_id =
            JsFuture::from(manager.enqueue_download_file("file-list-a".to_string()))
                .await
                .expect("enqueue download should succeed")
                .as_string()
                .expect("download task id");

        let uploads_value = manager
            .list_transfer_tasks(Some("upload".to_string()), Some("pending".to_string()))
            .expect("upload list should serialize");
        let uploads: Vec<serde_json::Value> =
            serde_wasm_bindgen::from_value(uploads_value).expect("upload list should be json");
        assert!(uploads
            .iter()
            .any(|task| task["task_id"].as_str() == Some(upload_task_id.as_str())));
        assert!(uploads.iter().all(|task| task["kind"] == "upload"));
        assert!(uploads.iter().all(|task| task["status"] == "pending"));

        let downloads_value = manager
            .list_transfer_tasks(Some("download".to_string()), Some("pending".to_string()))
            .expect("download list should serialize");
        let downloads: Vec<serde_json::Value> =
            serde_wasm_bindgen::from_value(downloads_value).expect("download list should be json");
        assert!(downloads
            .iter()
            .any(|task| task["task_id"].as_str() == Some(download_task_id.as_str())));
        assert!(downloads.iter().all(|task| task["kind"] == "download"));
        assert!(downloads.iter().all(|task| task["status"] == "pending"));
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_resume_all_uploads_dispatches_paused_queue() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        JsFuture::from(manager.set_upload_concurrency(1))
            .await
            .expect("set upload concurrency should succeed");
        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");

        let input = Uint8Array::from(b"resume-paused-upload".as_slice());
        let task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "resume-paused-upload.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");

        assert_eq!(manager.get_transfer_task_status(task_id.clone()), "pending");

        JsFuture::from(manager.resume_all_uploads())
            .await
            .expect("resume uploads should succeed");
        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        assert_eq!(manager.get_transfer_task_status(task_id), "completed");
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_upload_queue_respects_file_level_concurrency_limit() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        JsFuture::from(manager.set_upload_concurrency(1))
            .await
            .expect("set upload concurrency should succeed");
        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");

        let first_input = Uint8Array::from(b"first-file-level-upload".as_slice());
        let second_input = Uint8Array::from(b"second-file-level-upload".as_slice());
        let first_task_id = JsFuture::from(
            manager.enqueue_upload_file(&first_input, "first-file-level-upload.txt".to_string()),
        )
        .await
        .expect("enqueue first upload should succeed")
        .as_string()
        .expect("first upload task id");
        let second_task_id = JsFuture::from(
            manager.enqueue_upload_file(&second_input, "second-file-level-upload.txt".to_string()),
        )
        .await
        .expect("enqueue second upload should succeed")
        .as_string()
        .expect("second upload task id");

        assert_eq!(
            manager.get_transfer_task_status(first_task_id.clone()),
            "pending"
        );
        assert_eq!(
            manager.get_transfer_task_status(second_task_id.clone()),
            "pending"
        );

        JsFuture::from(manager.resume_all_uploads())
            .await
            .expect("resume uploads should succeed");
        for _ in 0..12 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        assert_eq!(manager.get_transfer_task_status(first_task_id), "completed");
        assert_eq!(
            manager.get_transfer_task_status(second_task_id),
            "completed"
        );
        assert_eq!(
            running_count_for_kind(0, "upload"),
            0,
            "no upload should remain running after file-level queue drains"
        );
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test]
    fn test_abort_running_operation_aborts_browser_fetch_controller() {
        reset_file_transfer_test_state();
        let operation_id = "upload:browser-abort.bin";
        let attempt_id = "attempt-browser-abort";
        let controller = AbortController::new().expect("AbortController should be available");

        assert!(!controller.signal().aborted());
        register_browser_abort_controller(operation_id, attempt_id, controller.clone());
        abort_running_operation(operation_id);

        assert!(controller.signal().aborted());
        RUNNING_BROWSER_ABORTS.with(|ops| {
            assert!(!ops.borrow().contains_key(operation_id));
        });
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_resume_all_downloads_dispatches_paused_queue() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let payload = b"resume-paused-download";
        let input = Uint8Array::from(payload.as_slice());

        let upload_result = JsFuture::from(file_client.upload_with_progress(
            &input,
            "resume-paused-download.txt".to_string(),
            None,
        ))
        .await
        .expect("upload should succeed");
        let file_id = upload_result
            .as_string()
            .expect("upload should return file id");

        JsFuture::from(manager.set_download_concurrency(1))
            .await
            .expect("set download concurrency should succeed");
        JsFuture::from(manager.pause_all_downloads())
            .await
            .expect("pause downloads should succeed");

        let task_id = JsFuture::from(manager.enqueue_download_file(file_id))
            .await
            .expect("enqueue download should succeed")
            .as_string()
            .expect("download task id");

        assert_eq!(manager.get_transfer_task_status(task_id.clone()), "pending");

        JsFuture::from(manager.resume_all_downloads())
            .await
            .expect("resume downloads should succeed");
        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let snapshot_value = manager
            .get_transfer_task(task_id)
            .expect("task snapshot should exist");
        let snapshot: serde_json::Value =
            serde_wasm_bindgen::from_value(snapshot_value).expect("snapshot should be json");
        assert_eq!(snapshot["kind"], "download");
        assert_eq!(snapshot["status"], "completed");
        assert!(snapshot["local_path"]
            .as_str()
            .is_some_and(|value| value.starts_with("wasm://cache/")));
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_create_cached_file_object_url_returns_blob_url() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let payload = b"blob-url-export";
        let input = Uint8Array::from(payload.as_slice());

        let upload_result = JsFuture::from(file_client.upload_with_progress(
            &input,
            "blob-url.txt".to_string(),
            None,
        ))
        .await
        .expect("upload should succeed");
        let file_id = upload_result
            .as_string()
            .expect("upload should return file id");

        let object_url = manager
            .create_cached_file_object_url(file_id, Some("text/plain".to_string()))
            .expect("object url should be created");
        assert!(object_url.starts_with("blob:"));
        manager
            .revoke_object_url(object_url)
            .expect("object url should revoke");
    }

    #[wasm_bindgen_test(async)]
    async fn test_create_cached_file_object_url_from_wasm_cache_path() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let payload = b"blob-url-from-path";
        let input = Uint8Array::from(payload.as_slice());

        let upload_result = JsFuture::from(file_client.upload_with_progress(
            &input,
            "blob-url-path.txt".to_string(),
            None,
        ))
        .await
        .expect("upload should succeed");
        let file_id = upload_result
            .as_string()
            .expect("upload should return file id");
        let cache_path = format!("wasm://cache/{}", file_id);

        let object_url = manager
            .create_cached_file_object_url_from_path(cache_path, Some("text/plain".to_string()))
            .expect("object url should be created");
        assert!(object_url.starts_with("blob:"));
        manager
            .revoke_object_url(object_url)
            .expect("object url should revoke");
    }

    #[wasm_bindgen_test]
    fn test_save_cached_file_with_picker_missing_cache_returns_error_before_picker() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);

        let result = manager.save_cached_file_with_picker(
            "missing-file-id".to_string(),
            Some("missing.txt".to_string()),
            Some("text/plain".to_string()),
        );

        assert!(result.is_err());
    }

    /// A restored direct upload consumes capacity only in its own application.
    #[wasm_bindgen_test(async)]
    async fn test_web_upload_capacity_survives_indexeddb_reopen_per_app() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        file_client.set_app_id(42).unwrap();
        let manager = FileManager::new(&file_client);
        let mut storage =
            StorageManager::new(format!("mp_upload_capacity_{}", uuid::Uuid::new_v4()));
        JsFuture::from(storage.initialize()).await.unwrap();
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .unwrap();
        JsFuture::from(manager.pause_all_uploads()).await.unwrap();
        let input = Uint8Array::from(b"queued".as_slice());
        let mut task_ids = Vec::new();
        for index in 0..50 {
            let task_id =
                JsFuture::from(manager.enqueue_upload_file(&input, format!("{index}.bin")))
                    .await
                    .unwrap()
                    .as_string()
                    .unwrap();
            task_ids.push(task_id);
        }
        let last_id = task_ids.last().unwrap();
        let persisted = JsFuture::from(storage.retrieve(
            TRANSFER_STORAGE_STORE.to_string(),
            task_storage_key(last_id),
        ))
        .await
        .unwrap();
        assert!(!persisted.is_null() && !persisted.is_undefined());

        reset_file_transfer_test_state();
        let reopened = FileManager::new(&file_client);
        JsFuture::from(reopened.attach_transfer_storage(&storage))
            .await
            .unwrap();
        let error = JsFuture::from(reopened.enqueue_upload_file(&input, "extra.bin".to_string()))
            .await
            .expect_err("restored app queue must reject its 51st unfinished upload");
        assert_eq!(
            Reflect::get(&error, &JsValue::from_str("code"))
                .unwrap()
                .as_f64(),
            Some(9017.0)
        );

        JsFuture::from(reopened.pause_all_uploads()).await.unwrap();
        let other_client = FileClient::new("https://api.example.com".to_string(), &auth);
        other_client.set_app_id(43).unwrap();
        let other = FileManager::new(&other_client);
        JsFuture::from(other.attach_transfer_storage(&storage))
            .await
            .unwrap();
        assert!(other.get_transfer_task(last_id.clone()).is_none());
        let other_id =
            JsFuture::from(other.enqueue_upload_file(&input, "other-app.bin".to_string()))
                .await
                .expect("another app has its own available capacity")
                .as_string()
                .unwrap();
        for _ in 0..8 {
            JsFuture::from(Promise::resolve(&JsValue::UNDEFINED))
                .await
                .unwrap();
        }
        assert_eq!(other.get_transfer_task_status(other_id), "completed");
        assert_eq!(reopened.get_transfer_task_status(last_id.clone()), "paused");

        JsFuture::from(reopened.cancel_transfer(last_id.clone()))
            .await
            .unwrap();
        JsFuture::from(reopened.enqueue_upload_file(&input, "replacement.bin".to_string()))
            .await
            .expect("cancelling releases one slot");
        let error = JsFuture::from(reopened.retry_transfer(last_id.clone()))
            .await
            .expect_err("retry needs capacity as well");
        assert_eq!(
            Reflect::get(&error, &JsValue::from_str("code"))
                .unwrap()
                .as_f64(),
            Some(9017.0)
        );
        reset_file_transfer_test_state();
    }

    /// A held media upload consumes the same capacity as a direct upload.
    #[wasm_bindgen_test(async)]
    async fn test_web_resource_upload_shares_direct_queue_capacity() {
        reset_file_transfer_test_state();
        let auth = AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        file_client.set_app_id(42).unwrap();
        let manager = FileManager::new(&file_client);
        JsFuture::from(manager.pause_all_uploads()).await.unwrap();
        let input = Uint8Array::from(b"test file".as_slice());
        let mut last_direct = String::new();
        for index in 0..50 {
            last_direct =
                JsFuture::from(manager.enqueue_upload_file(&input, format!("{index}.bin")))
                    .await
                    .unwrap()
                    .as_string()
                    .unwrap();
        }
        let media_engine = Closure::wrap(Box::new(move |_: JsValue| -> JsValue {
            Promise::new(&mut |_, _| {}).into()
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        FileManager::register_media_engine(media_engine.as_ref().clone());
        store_file("queued-video".to_string(), b"video".to_vec());
        let error = JsFuture::from(
            manager.enqueue_prepare_and_upload_video_extracting_cover_json(
                "queued-video".to_string(),
                None,
            ),
        )
        .await
        .expect_err("an upload resource also needs capacity");
        assert_eq!(
            Reflect::get(&error, &JsValue::from_str("code"))
                .unwrap()
                .as_f64(),
            Some(9017.0)
        );

        JsFuture::from(manager.cancel_transfer(last_direct))
            .await
            .unwrap();
        let accepted = JsFuture::from(
            manager.enqueue_prepare_and_upload_video_extracting_cover_json(
                "queued-video".to_string(),
                None,
            ),
        )
        .await
        .unwrap();
        let task: WasmFileResourceTaskSnapshot = serde_wasm_bindgen::from_value(accepted).unwrap();
        let error = JsFuture::from(manager.enqueue_upload_file(&input, "blocked.bin".to_string()))
            .await
            .expect_err("the in-flight resource occupies the released slot");
        assert_eq!(
            Reflect::get(&error, &JsValue::from_str("code"))
                .unwrap()
                .as_f64(),
            Some(9017.0)
        );
        JsFuture::from(manager.cancel_file_resource_task(task.task_id.clone()))
            .await
            .unwrap();
        JsFuture::from(manager.enqueue_upload_file(&input, "available.bin".to_string()))
            .await
            .expect("cancelling the resource releases its slot");
        let error = JsFuture::from(manager.resume_file_resource_task(task.task_id.clone()))
            .await
            .expect_err("a cancelled resource must reclaim a slot before resuming");
        assert_eq!(
            Reflect::get(&error, &JsValue::from_str("code"))
                .unwrap()
                .as_f64(),
            Some(9017.0)
        );
        let cancelled: WasmFileResourceTaskSnapshot =
            serde_wasm_bindgen::from_value(manager.get_file_resource_task(task.task_id).unwrap())
                .unwrap();
        assert_eq!(cancelled.status, "cancelled");
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_attach_transfer_storage_restores_paused_task_snapshot() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let mut storage =
            StorageManager::new(format!("mp_transfer_restore_{}", uuid::Uuid::new_v4()));

        JsFuture::from(storage.initialize())
            .await
            .expect("storage should initialize");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach should succeed");
        JsFuture::from(manager.pause_all_downloads())
            .await
            .expect("pause downloads should succeed");
        let task_id = JsFuture::from(manager.enqueue_download_file("restore-file-a".to_string()))
            .await
            .expect("enqueue download should succeed")
            .as_string()
            .expect("download task id");

        reset_file_transfer_test_state();
        let restored_manager = FileManager::new(&file_client);
        let restored_count = JsFuture::from(restored_manager.attach_transfer_storage(&storage))
            .await
            .expect("restore should succeed")
            .as_f64()
            .expect("restore count");

        assert!(restored_count >= 1.0);
        assert_eq!(restored_manager.get_transfer_task_status(task_id), "paused");
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_restored_upload_reports_resumable_when_request_snapshot_exists() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let mut storage =
            StorageManager::new(format!("mp_transfer_resumable_{}", uuid::Uuid::new_v4()));

        JsFuture::from(storage.initialize())
            .await
            .expect("storage should initialize");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach should succeed");
        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");
        let input = Uint8Array::from(b"restored-upload-resumable".as_slice());
        let task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "restored-upload-resumable.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");

        reset_file_transfer_test_state();
        let restored_manager = FileManager::new(&file_client);
        JsFuture::from(restored_manager.attach_transfer_storage(&storage))
            .await
            .expect("restore should succeed");

        assert!(restored_manager.is_transfer_resumable(task_id));
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_resume_restored_upload_with_request_snapshot_completes() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let mut storage = StorageManager::new(format!(
            "mp_transfer_resume_complete_{}",
            uuid::Uuid::new_v4()
        ));

        JsFuture::from(storage.initialize())
            .await
            .expect("storage should initialize");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach should succeed");
        JsFuture::from(manager.pause_all_uploads())
            .await
            .expect("pause uploads should succeed");
        let input = Uint8Array::from(b"restored-upload-complete".as_slice());
        let task_id = JsFuture::from(
            manager.enqueue_upload_file(&input, "restored-upload-complete.txt".to_string()),
        )
        .await
        .expect("enqueue upload should succeed")
        .as_string()
        .expect("upload task id");

        reset_file_transfer_test_state();
        let restored_manager = FileManager::new(&file_client);
        JsFuture::from(restored_manager.attach_transfer_storage(&storage))
            .await
            .expect("restore should succeed");
        JsFuture::from(restored_manager.resume_transfer(task_id.clone()))
            .await
            .expect("resume should succeed");
        for _ in 0..8 {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                .await
                .expect("yield should resolve");
        }

        let snapshot_value = restored_manager
            .get_transfer_task(task_id)
            .expect("task snapshot should exist");
        let snapshot: serde_json::Value =
            serde_wasm_bindgen::from_value(snapshot_value).expect("snapshot should be json");
        assert_eq!(snapshot["status"], "completed");
        assert!(snapshot["file_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        reset_file_transfer_test_state();
    }

    #[wasm_bindgen_test(async)]
    async fn test_resume_restored_task_without_request_snapshot_returns_error() {
        reset_file_transfer_test_state();
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let file_client = FileClient::new("https://api.example.com".to_string(), &auth);
        let manager = FileManager::new(&file_client);
        let mut storage =
            StorageManager::new(format!("mp_transfer_missing_req_{}", uuid::Uuid::new_v4()));
        let task_id = "upload:missing-request".to_string();
        let snapshot = WasmTransferTaskSnapshot::upload(
            &task_id,
            "missing-request.bin".to_string(),
            "pending",
        );

        JsFuture::from(storage.initialize())
            .await
            .expect("storage should initialize");
        JsFuture::from(storage.store(
            TRANSFER_STORAGE_STORE.to_string(),
            task_storage_key(&task_id),
            serde_wasm_bindgen::to_value(&snapshot).expect("snapshot value"),
        ))
        .await
        .expect("store task snapshot should succeed");
        JsFuture::from(manager.attach_transfer_storage(&storage))
            .await
            .expect("attach should succeed");

        assert_eq!(manager.get_transfer_task_status(task_id.clone()), "paused");
        assert!(!manager.is_transfer_resumable(task_id.clone()));
        let result = JsFuture::from(manager.resume_transfer(task_id.clone())).await;
        assert!(result.is_err());
        assert_eq!(manager.get_transfer_task_status(task_id), "paused");
        reset_file_transfer_test_state();
    }
}
