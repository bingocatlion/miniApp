//! Durable sources for queued resource uploads, scoped to the parent task.

use super::*;

/// The two distinct upload roles a resource task can own.
#[derive(Clone, Copy)]
pub(super) enum Slot {
    Primary,
    Cover,
}

impl Slot {
    /// Stable suffix for a source or upload checkpoint.
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Cover => "cover",
        }
    }
}

/// Captures cached inputs as typed arrays in the enqueue transaction.
pub(super) fn capture_request(
    task_id: &str,
    request: &WasmFileResourceRequest,
) -> Result<Vec<RecordChange>, JsValue> {
    match request {
        WasmFileResourceRequest::UploadCachedFile { local_file_id, .. } => {
            Ok(vec![source_record(task_id, Slot::Primary, local_file_id)?])
        }
        WasmFileResourceRequest::PrepareAndUploadVideoWithCover {
            video_local_file_id,
            cover_local_file_id,
            ..
        } => Ok(vec![
            source_record(task_id, Slot::Primary, video_local_file_id)?,
            source_record(task_id, Slot::Cover, cover_local_file_id)?,
        ]),
        WasmFileResourceRequest::PrepareAndUploadVideoExtractingCover {
            video_local_file_id,
            ..
        } => Ok(vec![source_record(
            task_id,
            Slot::Primary,
            video_local_file_id,
        )?]),
        _ => Ok(Vec::new()),
    }
}

/// Restores task-owned inputs before dispatch and reuses any already extracted cover.
pub(super) async fn restore_request(
    app_id: i64,
    task_id: &str,
    request: WasmFileResourceRequest,
) -> Result<WasmFileResourceRequest, JsValue> {
    let Some(storage) = with_app_transfer_storage(app_id, StorageManager::duplicate) else {
        return Ok(request);
    };
    match &request {
        WasmFileResourceRequest::UploadCachedFile { local_file_id, .. } => {
            restore_source(&storage, task_id, Slot::Primary, Some(local_file_id)).await?;
        }
        WasmFileResourceRequest::PrepareAndUploadVideoWithCover {
            video_local_file_id,
            cover_local_file_id,
            ..
        } => {
            restore_source(&storage, task_id, Slot::Primary, Some(video_local_file_id)).await?;
            restore_source(&storage, task_id, Slot::Cover, Some(cover_local_file_id)).await?;
        }
        WasmFileResourceRequest::PrepareAndUploadVideoExtractingCover {
            video_local_file_id,
            options_json,
        } => {
            restore_source(&storage, task_id, Slot::Primary, Some(video_local_file_id)).await?;
            if let Some(cover_local_file_id) =
                restore_source(&storage, task_id, Slot::Cover, None).await?
            {
                return Ok(WasmFileResourceRequest::PrepareAndUploadVideoWithCover {
                    video_local_file_id: video_local_file_id.clone(),
                    cover_local_file_id,
                    options_json: options_json.clone(),
                });
            }
        }
        _ => {}
    }
    Ok(request)
}

/// Captures a generated cover before the first network upload can begin.
pub(super) async fn save_generated_cover(
    app_id: i64,
    task_id: &str,
    file_id: &str,
) -> Result<(), JsValue> {
    let Some(storage) = with_app_transfer_storage(app_id, StorageManager::duplicate) else {
        return Ok(());
    };
    let task = app_resource_task(app_id, task_id)
        .ok_or_else(|| to_js_error("Conflict", "upload reservation was removed"))?;
    write_active_upload_records(
        &storage,
        resource_task_storage_key(task_id),
        task.queue_generation,
        vec![source_record(task_id, Slot::Cover, file_id)?],
    )
    .await
}

/// Returns the source and progress rows to release after completing or removing the task.
pub(super) fn cleanup_keys(task_id: &str) -> Vec<String> {
    [Slot::Primary, Slot::Cover]
        .into_iter()
        .flat_map(|slot| {
            [
                source_key(task_id, slot),
                multipart::checkpoint_key_for_slot(task_id, slot),
            ]
        })
        .collect()
}

/// Encodes a task-owned source without serializing file bytes as JavaScript numbers.
fn source_record(task_id: &str, slot: Slot, file_id: &str) -> Result<RecordChange, JsValue> {
    let data = load_file(file_id)
        .ok_or_else(|| to_js_error("NotFound", format!("cached file '{file_id}' was not found")))?;
    let value = Object::new();
    set_object_property(&value, "file_id", &JsValue::from_str(file_id))?;
    set_object_property(&value, "bytes", Uint8Array::from(data.as_slice()).as_ref())?;
    Ok(RecordChange::Put(source_key(task_id, slot), value.into()))
}

/// Loads the exact saved bytes and checks the file identity when the request contains it.
async fn restore_source(
    storage: &StorageManager,
    task_id: &str,
    slot: Slot,
    expected_id: Option<&str>,
) -> Result<Option<String>, JsValue> {
    let value =
        JsFuture::from(storage.retrieve(TRANSFER_STORAGE_STORE.into(), source_key(task_id, slot)))
            .await?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let file_id = Reflect::get(&value, &JsValue::from_str("file_id"))?
        .as_string()
        .filter(|id| expected_id.is_none_or(|expected| id == expected))
        .ok_or_else(|| to_js_error("FileOperationError", "saved source identity changed"))?;
    let bytes = Reflect::get(&value, &JsValue::from_str("bytes"))?
        .dyn_into::<Uint8Array>()
        .map_err(|_| to_js_error("SerializationError", "saved source is not a byte array"))?;
    store_file(file_id.clone(), bytes.to_vec());
    Ok(Some(file_id))
}

/// Separates source bytes from task listings and quota scans.
fn source_key(task_id: &str, slot: Slot) -> String {
    format!("__uak_wasm_resource_source_v1:{task_id}:{}", slot.key())
}
