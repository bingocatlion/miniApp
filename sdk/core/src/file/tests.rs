//! Unit tests for `file` (moved out of the inline `mod tests` in `file.rs`; Phase 2 refactor, no behavior change).
//!
//! Tests of the IM file RPC path are `#[cfg(feature = "im")]` (f6 task 2.2); their shared
//! helpers are then unused in builds without `im`.
#![cfg_attr(not(feature = "im"), allow(dead_code, unused_imports))]

use super::*;
use crate::auth::{AuthManager, AuthToken};
#[cfg(feature = "im")]
use crate::file_protocol_client::FileProtocolClient;
#[cfg(feature = "im")]
use crate::group_channel_session::SessionRpcTransport;
use async_trait::async_trait;
use base64::Engine;
#[cfg(feature = "im")]
use im_protocol::protocol::{
    ApiMethodId, FileConfirmMultipartResponse, FileConfirmUploadResponse, FileDownloadResponse,
    FileGetFsConfigResponse, FileIdFormatValue, FileMediaMetadata, FileMediaRelation,
    FileMediaRoleValue, FileMultipartAbortResponse, FileMultipartCompleteResponse,
    FileMultipartInitResponse, FileMultipartUploadPartResponse, FilePartInfo,
    FilePresignedDownloadResponse, FilePresignedMultipartInitResponse,
    FilePresignedMultipartRefreshRequest, FilePresignedMultipartRefreshResponse,
    FilePresignedPartUrl, FilePresignedUploadResponse, FileStorageModeValue, FileUploadResponse,
    FileVariantTypeValue,
};
use prost::Message;
#[cfg(not(target_arch = "wasm32"))]
use redb::ReadableTable;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
#[cfg(not(target_arch = "wasm32"))]
use tempfile::tempdir;

/// Updating a shared direct client does not change the manager's cache and request scope.
#[tokio::test]
async fn should_pin_file_manager_request_app_id() {
    let endpoint = "http://127.0.0.1:1".to_string();
    let auth = AuthManager::from_endpoint(endpoint.clone()).unwrap();
    let file_client = FileClient::from_endpoint(endpoint, auth).unwrap();
    file_client.set_app_id(19);
    let manager = FileManager::new_with_storage_options_and_app_id(
        file_client.clone(),
        None,
        Some(crate::storage::StorageBackend::Memory),
        19,
    )
    .await
    .unwrap();

    file_client.set_app_id(23);

    assert_eq!(file_client.app_id(), 23);
    assert_eq!(manager.file_client.app_id(), 19);
}

/// Concurrent resource snapshot writes keep both IDs reachable after reopening SQLite.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_restore_both_resource_tasks_after_concurrent_sqlite_writes() {
    use crate::storage::rusqlite_impl::RusqliteSdkStorage;

    // given
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("resource.sqlite");
    let path = db_path.to_str().unwrap();
    let storage = Arc::new(RusqliteSdkStorage::new(path).await.unwrap());
    let store = SdkStorageFileResourceTaskStore::new(storage);
    let task = |id: &str| FileResourceTask {
        task_id: id.into(),
        ..FileResourceTask::new(FileResourceTaskKind::UploadCachedFile)
    };

    // when
    let (left, right) = tokio::join!(store.save_task(task("a")), store.save_task(task("b")));
    left.unwrap();
    right.unwrap();
    drop(store);

    // then
    let store = SdkStorageFileResourceTaskStore::new(Arc::new(
        RusqliteSdkStorage::new(path).await.unwrap(),
    ));
    let tasks = store.load_tasks().await.unwrap();
    let ids: BTreeSet<_> = tasks.iter().map(|task| task.task_id.as_str()).collect();
    assert_eq!(ids, BTreeSet::from(["a", "b"]));
}

/// Concurrent file send record writes preserve both IDs after reopening SQLite.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_restore_both_file_send_records_after_concurrent_sqlite_writes() {
    use crate::storage::rusqlite_impl::RusqliteSdkStorage;

    // given
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("send.sqlite");
    let path = db_path.to_str().unwrap();
    let storage = Arc::new(RusqliteSdkStorage::new(path).await.unwrap());
    let store = SdkStorageFileSendRecordStore::new(storage);
    let record = |id: &str| FileSendRecord {
        record_id: id.into(),
        ..FileSendRecord::new("fixture", "recipient", None, None, None, 1)
    };

    // when
    let (left, right) = tokio::join!(
        store.save_record(record("a")),
        store.save_record(record("b"))
    );
    left.unwrap();
    right.unwrap();
    drop(store);

    // then
    let store =
        SdkStorageFileSendRecordStore::new(Arc::new(RusqliteSdkStorage::new(path).await.unwrap()));
    let records = store.load_records().await.unwrap();
    let ids: BTreeSet<_> = records
        .iter()
        .map(|record| record.record_id.as_str())
        .collect();
    assert_eq!(ids, BTreeSet::from(["a", "b"]));
}

/// Only completed staged exports replace the destination.
#[tokio::test]
async fn media_composition_discards_failed_stages_and_publishes_completed_exports() {
    use super::manager_media_helpers::PendingMediaFile;

    let dir = tempdir().unwrap();
    let destination = dir.path().join("output.mp4");
    std::fs::write(&destination, b"original").unwrap();
    tokio::task::spawn_blocking(move || {
        let mut failed = PendingMediaFile::new(&destination);
        let failed_path = failed.path().to_path_buf();
        std::fs::write(&failed_path, b"partial").unwrap();
        failed.discard_on_worker();
        assert!(!failed_path.exists());
        assert_eq!(std::fs::read(&destination).unwrap(), b"original");

        let mut completed = PendingMediaFile::new(&destination);
        let completed_path = completed.path().to_path_buf();
        std::fs::write(&completed_path, b"complete").unwrap();
        completed.publish(&destination).unwrap();
        assert!(!completed_path.exists());
        assert_eq!(std::fs::read(&destination).unwrap(), b"complete");
    })
    .await
    .unwrap();
}
use tokio::sync::Notify;

#[derive(Clone)]
struct TestProgressCallback {
    progress: Arc<RwLock<(u64, u64)>>,
    events: Arc<Mutex<Vec<(u64, u64)>>>,
}

impl TestProgressCallback {
    fn new() -> Self {
        Self {
            progress: Arc::new(RwLock::new((0, 0))),
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn events(&self) -> Vec<(u64, u64)> {
        self.events.lock().expect("poison").clone()
    }
}

impl ProgressCallback for TestProgressCallback {
    fn on_progress(&self, current: u64, total: u64) {
        self.events.lock().expect("poison").push((current, total));
        let progress = self.progress.clone();
        tokio::spawn(async move {
            let mut p = progress.write().await;
            *p = (current, total);
        });
    }
}

struct MockPlatformVideoTranscoder {
    engine: String,
    calls: Arc<Mutex<Vec<PlatformVideoTranscodeRequest>>>,
}

impl MockPlatformVideoTranscoder {
    fn new(engine: &str) -> Self {
        Self {
            engine: engine.to_string(),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn calls(&self) -> Vec<PlatformVideoTranscodeRequest> {
        self.calls.lock().expect("poison").clone()
    }
}

#[async_trait]
impl PlatformVideoTranscoder for MockPlatformVideoTranscoder {
    async fn transcode(
        &self,
        request: PlatformVideoTranscodeRequest,
    ) -> SdkResult<PlatformVideoTranscodeResult> {
        self.calls.lock().expect("poison").push(request.clone());
        std::fs::copy(&request.input_local_path, &request.output_local_path).map_err(|e| {
            SdkError::file_operation(format!("mock platform transcode copy failed: {e}"))
        })?;
        Ok(PlatformVideoTranscodeResult {
            engine: self.engine.clone(),
            output_local_path: request.output_local_path,
            result_json: Some(
                serde_json::json!({
                    "engine": self.engine,
                    "mock": true,
                })
                .to_string(),
            ),
        })
    }
}

struct MockPlatformMediaProcessor {
    engine: String,
    calls: Arc<Mutex<Vec<PlatformVideoUploadProcessRequest>>>,
}

impl MockPlatformMediaProcessor {
    fn new(engine: &str) -> Self {
        Self {
            engine: engine.to_string(),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn calls(&self) -> Vec<PlatformVideoUploadProcessRequest> {
        self.calls.lock().expect("poison").clone()
    }
}

#[async_trait]
impl PlatformMediaProcessor for MockPlatformMediaProcessor {
    async fn process_video_upload(
        &self,
        request: PlatformVideoUploadProcessRequest,
    ) -> SdkResult<PlatformVideoUploadProcessResult> {
        self.calls.lock().expect("poison").push(request.clone());
        std::fs::write(&request.output_video_path, b"native-processed-video").map_err(|e| {
            SdkError::file_operation(format!("mock native video write failed: {e}"))
        })?;

        let mut encoded = Vec::new();
        let rgb = vec![0xAA; 2 * 2 * 3];
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut encoded,
            request.cover_options.cover_quality.clamp(1, 100),
        );
        encoder
            .encode(&rgb, 2, 2, image::ColorType::Rgb8.into())
            .map_err(|e| {
                SdkError::file_operation(format!("mock native cover encode failed: {e}"))
            })?;
        std::fs::write(&request.output_cover_path, encoded).map_err(|e| {
            SdkError::file_operation(format!("mock native cover write failed: {e}"))
        })?;

        Ok(PlatformVideoUploadProcessResult {
            engine: self.engine.clone(),
            output_video_path: request.output_video_path,
            output_cover_path: request.output_cover_path,
            video_mime_type: Some("video/mp4".to_string()),
            cover_mime_type: Some("image/jpeg".to_string()),
            video_result_json: Some(
                serde_json::json!({
                    "engine": self.engine,
                    "width": 640,
                    "height": 360,
                    "video_codec": "h264",
                    "container": "mp4",
                })
                .to_string(),
            ),
            cover_result_json: Some(
                serde_json::json!({
                    "format": "jpg",
                    "width": 2,
                    "height": 2,
                })
                .to_string(),
            ),
            result_json: Some(
                serde_json::json!({
                    "engine": self.engine,
                    "mock": true,
                })
                .to_string(),
            ),
        })
    }
}

struct MockFileTransport {
    storage_mode: i32,
    calls: Arc<Mutex<Vec<i32>>>,
    payloads: Arc<Mutex<Vec<(i32, Vec<u8>)>>>,
    presigned_upload_url: String,
    presigned_download_url: String,
    presigned_part_url: String,
    multipart_upload_part_delay: Option<std::time::Duration>,
    multipart_upload_part_started: Option<Arc<Notify>>,
    multipart_upload_part_in_flight: Option<Arc<AtomicUsize>>,
    multipart_upload_part_max_in_flight: Option<Arc<AtomicUsize>>,
    fail_file_upload_call: Option<usize>,
    multipart_threshold: u64,
}

#[cfg(feature = "im")]
impl MockFileTransport {
    fn new(storage_mode: i32) -> Self {
        Self {
            storage_mode,
            calls: Arc::new(Mutex::new(Vec::new())),
            payloads: Arc::new(Mutex::new(Vec::new())),
            presigned_upload_url: "http://127.0.0.1:1/upload".to_string(),
            presigned_download_url: "http://127.0.0.1:1/download".to_string(),
            presigned_part_url: "http://127.0.0.1:1/part-1".to_string(),
            multipart_upload_part_delay: None,
            multipart_upload_part_started: None,
            multipart_upload_part_in_flight: None,
            multipart_upload_part_max_in_flight: None,
            fail_file_upload_call: None,
            multipart_threshold: 1,
        }
    }

    fn new_with_urls(
        storage_mode: i32,
        presigned_upload_url: String,
        presigned_download_url: String,
        presigned_part_url: String,
    ) -> Self {
        Self {
            storage_mode,
            calls: Arc::new(Mutex::new(Vec::new())),
            payloads: Arc::new(Mutex::new(Vec::new())),
            presigned_upload_url,
            presigned_download_url,
            presigned_part_url,
            multipart_upload_part_delay: None,
            multipart_upload_part_started: None,
            multipart_upload_part_in_flight: None,
            multipart_upload_part_max_in_flight: None,
            fail_file_upload_call: None,
            multipart_threshold: 1,
        }
    }

    fn with_multipart_upload_part_delay(
        mut self,
        delay: std::time::Duration,
        started: Arc<Notify>,
    ) -> Self {
        self.multipart_upload_part_delay = Some(delay);
        self.multipart_upload_part_started = Some(started);
        self
    }

    fn with_multipart_upload_part_concurrency_tracking(
        mut self,
        delay: std::time::Duration,
        started: Arc<Notify>,
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
    ) -> Self {
        self.multipart_upload_part_delay = Some(delay);
        self.multipart_upload_part_started = Some(started);
        self.multipart_upload_part_in_flight = Some(in_flight);
        self.multipart_upload_part_max_in_flight = Some(max_in_flight);
        self
    }

    fn with_file_upload_failure(mut self, upload_call_number: usize) -> Self {
        self.fail_file_upload_call = Some(upload_call_number);
        self
    }

    fn with_multipart_threshold(mut self, threshold: u64) -> Self {
        self.multipart_threshold = threshold;
        self
    }

    fn method_calls(&self) -> Vec<i32> {
        self.calls.lock().expect("poison").clone()
    }

    fn last_payload(&self, method_id: i32) -> Option<Vec<u8>> {
        self.payloads
            .lock()
            .expect("poison")
            .iter()
            .rev()
            .find_map(|(mid, payload)| {
                if *mid == method_id {
                    Some(payload.clone())
                } else {
                    None
                }
            })
    }

    fn payloads_for(&self, method_id: i32) -> Vec<Vec<u8>> {
        self.payloads
            .lock()
            .expect("poison")
            .iter()
            .filter_map(|(mid, payload)| {
                if *mid == method_id {
                    Some(payload.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    fn file_upload_call_count(&self) -> usize {
        self.method_calls()
            .into_iter()
            .filter(|method_id| *method_id == ApiMethodId::ApiFileUpload as i32)
            .count()
    }
}

#[cfg(feature = "im")]
#[async_trait(?Send)]
impl SessionRpcTransport for MockFileTransport {
    async fn call(&self, method_id: i32, payload: Vec<u8>) -> crate::errors::Result<i64> {
        self.calls.lock().expect("poison").push(method_id);
        self.payloads
            .lock()
            .expect("poison")
            .push((method_id, payload));
        Ok(1)
    }

    async fn call_with_response(
        &self,
        method_id: i32,
        payload: Vec<u8>,
    ) -> crate::errors::Result<Vec<u8>> {
        self.calls.lock().expect("poison").push(method_id);
        self.payloads
            .lock()
            .expect("poison")
            .push((method_id, payload.clone()));

        match method_id {
            value if value == ApiMethodId::ApiFileGetFsConfig as i32 => {
                Ok(FileGetFsConfigResponse {
                    storage_mode: self.storage_mode,
                    max_file_size: 1024 * 1024,
                    allowed_mime_types: vec![],
                    multipart_threshold: self.multipart_threshold,
                    buckets: vec![],
                    file_id_format: FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket
                        as i32,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileUpload as i32 => {
                let upload_call_count = self.file_upload_call_count();
                if self.fail_file_upload_call == Some(upload_call_count) {
                    return Err(crate::errors::SdkError::api(
                        500,
                        format!("injected file upload failure #{upload_call_count}"),
                    ));
                }
                Ok(FileUploadResponse {
                    file_id: "fid-local".to_string(),
                    storage_path: "/tmp/fid-local".to_string(),
                    file_size: 3,
                    md5: "md5".to_string(),
                    download_url: None,
                    storage_mode: self.storage_mode,
                    file_id_meta: None,
                    media_metadata: None,
                    media_relation: None,
                    verified_mime_type: None,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileDownload as i32 => Ok(FileDownloadResponse {
                data: b"abc".to_vec(),
                content_type: Some("application/octet-stream".to_string()),
                is_partial: false,
                range_start: None,
                range_end: None,
                total_size: Some(3),
                media_metadata: Some(FileMediaMetadata {
                    duration_ms: Some(12_000),
                    width: Some(1920),
                    height: Some(1080),
                    bitrate: Some(2_400_000),
                    frame_rate: Some(30.0),
                    video_codec: Some("h264".to_string()),
                    audio_codec: Some("aac".to_string()),
                    container: Some("mp4".to_string()),
                    rotation_degrees: Some(0),
                }),
                media_relation: Some(FileMediaRelation {
                    media_role: FileMediaRoleValue::FileMediaRoleOriginal as i32,
                    relation_flags: 1,
                    variant_type: FileVariantTypeValue::FileVariantTypeOriginal as i32,
                    variant_param_hash: 42,
                    source_uuid: "00112233445566778899aabbccddeeff".to_string(),
                    source_file_id: None,
                    cover_file_id: Some("cover-fid".to_string()),
                    cover_params_json: None,
                }),
            }
            .encode_to_vec()),
            value if value == ApiMethodId::ApiFilePresignedUpload as i32 => {
                Ok(FilePresignedUploadResponse {
                    file_id: "fid-direct".to_string(),
                    upload_url: self.presigned_upload_url.clone(),
                    expires_at: 0,
                    method: "PUT".to_string(),
                    ..Default::default()
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFilePresignedDownload as i32 => {
                Ok(FilePresignedDownloadResponse {
                    file_id: "fid-direct".to_string(),
                    download_url: self.presigned_download_url.clone(),
                    expires_at: 0,
                    method: "GET".to_string(),
                    direct_url: None,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileMultipartInit as i32 => {
                Ok(FileMultipartInitResponse {
                    file_id: "fid-multipart".to_string(),
                    upload_id: "uid-multipart".to_string(),
                    part_size: 2,
                    total_parts: 3,
                    storage_mode: self.storage_mode,
                    media_relation: None,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileMultipartUploadPart as i32 => {
                if let Some(started) = self.multipart_upload_part_started.as_ref() {
                    started.notify_waiters();
                }
                let in_flight_guard =
                    self.multipart_upload_part_in_flight
                        .as_ref()
                        .map(|in_flight| {
                            let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                            if let Some(max_in_flight) =
                                self.multipart_upload_part_max_in_flight.as_ref()
                            {
                                max_in_flight.fetch_max(current, Ordering::SeqCst);
                            }
                            Arc::clone(in_flight)
                        });
                if let Some(delay) = self.multipart_upload_part_delay {
                    crate::time::sleep(delay).await;
                }
                if let Some(in_flight) = in_flight_guard {
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                }
                let request = FileMultipartUploadPartRequest::decode(payload.as_slice())
                    .expect("decode multipart upload part");
                Ok(FileMultipartUploadPartResponse {
                    part: Some(FilePartInfo {
                        part_number: request.part_number,
                        etag: format!("etag-{}", request.part_number),
                        size: Some(request.part_data.len() as i64),
                    }),
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileMultipartComplete as i32 => {
                Ok(FileMultipartCompleteResponse {
                    file_id: "fid-multipart".to_string(),
                    storage_path: "/tmp/fid-multipart".to_string(),
                    storage_mode: self.storage_mode,
                    verified_mime_type: None,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileMultipartAbort as i32 => {
                Ok(FileMultipartAbortResponse { success: true }.encode_to_vec())
            }
            value if value == ApiMethodId::ApiFilePresignedMultipartInit as i32 => {
                Ok(FilePresignedMultipartInitResponse {
                    file_id: "fid-direct-multipart".to_string(),
                    upload_id: "uid-direct-multipart".to_string(),
                    part_size: 2,
                    total_parts: 3,
                    part_urls: (1..=3)
                        .map(|part_number| FilePresignedPartUrl {
                            part_number,
                            upload_url: format!(
                                "{}/part-{}",
                                self.presigned_part_url.trim_end_matches('/'),
                                part_number
                            ),
                            expires_at: 0,
                        })
                        .collect(),
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFilePresignedMultipartRefresh as i32 => {
                let request = FilePresignedMultipartRefreshRequest::decode(payload.as_slice())
                    .expect("decode refresh request");
                let part_urls = request
                    .part_numbers
                    .into_iter()
                    .map(|part_number| FilePresignedPartUrl {
                        part_number,
                        upload_url: format!(
                            "{}/part-{}",
                            self.presigned_part_url.trim_end_matches('/'),
                            part_number
                        ),
                        expires_at: 0,
                    })
                    .collect();
                Ok(FilePresignedMultipartRefreshResponse {
                    file_id: request.file_id,
                    upload_id: request.upload_id,
                    part_urls,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileConfirmUpload as i32 => {
                Ok(FileConfirmUploadResponse {
                    file_id: "fid-direct".to_string(),
                    status: "completed".to_string(),
                    message: None,
                    verified_mime_type: None,
                }
                .encode_to_vec())
            }
            value if value == ApiMethodId::ApiFileConfirmMultipart as i32 => {
                Ok(FileConfirmMultipartResponse {
                    file_id: "fid-direct-multipart".to_string(),
                    status: "completed".to_string(),
                    message: None,
                    verified_mime_type: None,
                }
                .encode_to_vec())
            }
            _ => Err(crate::errors::SdkError::api(
                500,
                format!("unsupported method_id={}", method_id),
            )),
        }
    }
}

#[cfg(feature = "im")]
async fn make_protocol_file_client_with_transport(transport: Arc<MockFileTransport>) -> FileClient {
    make_authenticated_file_client_with_transport("https://api.example.com", transport).await
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn test_init_disk_cache_index_sets_schema_version_and_user_version() {
    let dir = tempdir().expect("create tempdir");
    let cache_dir = dir.path().join("cache");
    let db_path = cache_dir.join("file_cache_index.sqlite");
    FileManager::init_disk_cache_index(&cache_dir, &db_path).expect("init cache index");

    let conn = rusqlite::Connection::open(&db_path).expect("open sqlite");
    let version: i64 = conn
        .query_row(
            "SELECT MAX(version) FROM media_file_cache_schema_meta",
            [],
            |row| row.get(0),
        )
        .expect("query schema version");
    assert_eq!(version, MEDIA_FILE_CACHE_SCHEMA_VERSION);

    let pragma_user_version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("pragma user_version");
    assert_eq!(pragma_user_version, MEDIA_FILE_CACHE_SCHEMA_VERSION);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn test_init_redb_cache_index_sets_schema_version() {
    let dir = tempdir().expect("create tempdir");
    let cache_dir = dir.path().join("cache_redb");
    let db_path = cache_dir.join("file_cache_index.redb");
    FileManager::init_redb_cache_index(&cache_dir, &db_path).expect("init redb cache index");

    let db = redb::Database::create(&db_path).expect("open redb");
    let read_txn = db.begin_read().expect("begin read");
    let table = read_txn
        .open_table(MEDIA_FILE_CACHE_META_TABLE)
        .expect("open meta table");
    let version = table
        .get(MEDIA_FILE_CACHE_SCHEMA_VERSION_KEY)
        .expect("read version")
        .map(|v| v.value())
        .unwrap_or(0);
    assert_eq!(version, MEDIA_FILE_CACHE_SCHEMA_VERSION as u64);
}

async fn make_authenticated_file_client(api_endpoint: &str) -> FileClient {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let token = AuthToken::new(
        "token".to_string(),
        None,
        Some(3600),
        Some("Bearer".to_string()),
        None,
    )
    .expect("token");
    auth.set_token_for_testing(token).await;
    auth.set_session_for_testing(crate::auth::SessionInfo::new(
        "1001".to_string(),
        "tester".to_string(),
        Some(3600),
    ))
    .await;

    let client = FileClient::new(api_endpoint.to_string(), auth)
        .await
        .expect("file client");
    client.set_app_id(1);
    client
}

#[test]
fn test_file_cache_variant_key_is_stable() {
    let original = FileVariantSpec::original();
    assert_eq!(original.variant_key(), "original");
    assert_eq!(original.derived_file_id("file-a"), "file-a");

    let crop = FileVariantSpec::center_crop(120, 120, Some("png".to_string()));
    assert_eq!(crop.variant_key(), "center_crop:120x120:png");
    assert_eq!(
        crop.derived_file_id("file-a"),
        "file-a__variant_center_crop_120x120_png"
    );

    let key = FileCacheKey::new(None, "file-a".to_string(), &crop);
    assert_eq!(key.bucket, DEFAULT_HTTP_FILE_BUCKET);
    assert_eq!(key.file_id, "file-a");
    assert_eq!(key.variant_key, "center_crop:120x120:png");
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_sqlite_cache_index_persists_variant_metadata() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let conn = rusqlite::Connection::open(&manager.disk_cache_db_path).expect("open sqlite");
    for column in [
        "source_file_id",
        "variant_key",
        "variant_kind",
        "variant_width",
        "variant_height",
        "format",
        "quality",
        "cache_state",
        "negative_cached_at",
        "cache_content_state",
        "media_metadata_json",
        "media_relation_json",
    ] {
        let count: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(1) FROM pragma_table_info('{}') WHERE name=?1",
                    MEDIA_FILE_CACHE_TABLE
                ),
                rusqlite::params![column],
                |row| row.get(0),
            )
            .expect("query column");
        assert_eq!(count, 1, "missing cache column {column}");
    }

    let now = chrono::Utc::now().timestamp();
    let record = MediaFileCacheRecord {
        file_id: "file-a__variant_center_crop_120x120_png".to_string(),
        server_file_id: None,
        bucket: DEFAULT_HTTP_FILE_BUCKET.to_string(),
        domain: "derived_image".to_string(),
        scene_key: Some("cache-test".to_string()),
        mime_type: Some("image/png".to_string()),
        md5: Some("md5".to_string()),
        encrypt_type: 0,
        encryption_key: None,
        content_type: None,
        file_size: 12,
        local_path: "/tmp/file-a.png".to_string(),
        status: "completed".to_string(),
        source: "derived_crop".to_string(),
        created_at: now,
        updated_at: now,
        last_accessed_at: now,
        source_file_id: Some("file-a".to_string()),
        variant_key: "center_crop:120x120:png".to_string(),
        variant_kind: "center_crop".to_string(),
        variant_width: Some(120),
        variant_height: Some(120),
        format: Some("png".to_string()),
        quality: None,
        cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
        negative_cached_at: None,
        cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
        media_metadata_json: None,
        media_relation_json: None,
    };
    manager
        .upsert_disk_cache_index(&record)
        .await
        .expect("upsert variant record");

    let loaded = manager
        .get_disk_cache_entry(&record.file_id)
        .await
        .expect("query variant record")
        .expect("variant record exists");
    assert_eq!(loaded.source_file_id.as_deref(), Some("file-a"));
    assert_eq!(loaded.variant_key, "center_crop:120x120:png");
    assert_eq!(loaded.variant_kind, "center_crop");
    assert_eq!(loaded.variant_width, Some(120));
    assert_eq!(loaded.variant_height, Some(120));
    assert_eq!(loaded.format.as_deref(), Some("png"));
    assert_eq!(loaded.cache_state, FILE_CACHE_STATE_COMPLETED);
    assert_eq!(
        loaded.cache_content_state,
        FILE_CACHE_CONTENT_STATE_PLAINTEXT
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_probe_cached_file_returns_disk_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let file_id = "probe-cache-file";
    let cache_path = manager.disk_cache_file_path(file_id);
    std::fs::write(&cache_path, b"cached").expect("write cache file");
    let record = FileManager::completed_cache_record(
        file_id.to_string(),
        Some(file_id.to_string()),
        DEFAULT_HTTP_FILE_BUCKET.to_string(),
        "im".to_string(),
        Some("dialog:probe".to_string()),
        Some("text/plain".to_string()),
        Some(format!("{:x}", md5::compute(b"cached"))),
        0,
        None,
        None,
        6,
        cache_path.to_string_lossy().to_string(),
        "download".to_string(),
    );
    manager
        .upsert_disk_cache_index(&record)
        .await
        .expect("upsert cache record");

    let handle = manager
        .probe_cached_file(file_id, None)
        .await
        .expect("probe cache")
        .expect("cache hit");
    assert!(handle.cache_hit);
    assert_eq!(handle.file_id, file_id);
    assert_eq!(handle.source_file_id, file_id);
    assert_eq!(handle.variant_key, FILE_CACHE_ORIGINAL_VARIANT_KEY);
    assert_eq!(handle.local_path, cache_path.to_string_lossy());
    assert_eq!(handle.size, 6);
    assert!(!handle.from_negative_cache);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_prepare_local_file_from_bytes_creates_cache_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let handle = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"prepared-bytes"),
            "note.txt",
            Some("text/plain"),
        )
        .await
        .expect("prepare bytes");

    assert_eq!(handle.size, 14);
    assert_eq!(handle.mime_type.as_deref(), Some("text/plain"));
    assert_eq!(handle.variant_key, FILE_CACHE_ORIGINAL_VARIANT_KEY);
    assert!(!handle.cache_hit);
    assert!(std::path::Path::new(&handle.local_path).exists());
    assert_eq!(
        std::fs::read(&handle.local_path).expect("read cached file"),
        b"prepared-bytes"
    );

    let indexed = manager
        .get_disk_cache_entry(&handle.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    let expected_md5 = format!("{:x}", md5::compute(b"prepared-bytes"));
    assert_eq!(indexed.source, "local_prepare_bytes");
    assert_eq!(indexed.md5.as_deref(), Some(expected_md5.as_str()));
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_prepare_local_file_from_path_copies_without_mutating_source() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source_path = dir.path().join("source.bin");
    std::fs::write(&source_path, b"path-source-data").expect("write source");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let handle = manager
        .prepare_local_file_from_path(&source_path.to_string_lossy(), None)
        .await
        .expect("prepare path");

    assert_ne!(
        std::path::Path::new(&handle.local_path),
        source_path.as_path()
    );
    std::fs::remove_file(&source_path).expect("remove source");
    assert_eq!(
        std::fs::read(&handle.local_path).expect("read cached copy"),
        b"path-source-data"
    );
    let indexed = manager
        .get_disk_cache_entry(&handle.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    assert_eq!(indexed.source, "local_prepare_path");
    assert_eq!(indexed.file_size, 16);
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_upload_cached_file_does_not_depend_on_source_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source_path = dir.path().join("source.txt");
    std::fs::write(&source_path, b"c").expect("write source");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_path(&source_path.to_string_lossy(), Some("text/plain"))
        .await
        .expect("prepare path");
    std::fs::remove_file(&source_path).expect("remove source");

    let result = manager
        .upload_cached_file::<TestProgressCallback>(&prepared.file_id, None, None)
        .await
        .expect("upload cached file");

    assert_eq!(result.local_file_id, prepared.file_id);
    assert_eq!(result.server_file_id, "fid-local");
    assert_eq!(result.cached_handle.file_id, prepared.file_id);
    assert_eq!(result.cached_handle.source_file_id, "fid-local");
    assert_eq!(result.size, b"c".len() as u64);
    let expected_md5 = format!("{:x}", md5::compute(b"c"));
    assert_eq!(result.md5.as_deref(), Some(expected_md5.as_str()));

    let payload = transport
        .last_payload(ApiMethodId::ApiFileUpload as i32)
        .expect("upload payload");
    let req = FileUploadRequest::decode(payload.as_slice()).expect("decode upload req");
    assert_eq!(req.data, b"c");
    let decoded_client_file_id = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&req.client_file_id)
        .expect("decode V5 client file id");
    assert_eq!(decoded_client_file_id.len(), 78);
    let media = crate::file_models::ParsedFileId::parse_v5_media(&req.client_file_id)
        .expect("parse V5 client file id media fields");
    assert_eq!(media.media_role, 1);
    assert_eq!(media.variant_type, 1);

    let indexed = manager
        .get_disk_cache_entry(&prepared.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    assert_eq!(indexed.server_file_id.as_deref(), Some("fid-local"));
}

/// Liveness bound for background resource tasks in tests. It is a wall-clock deadline,
/// not a poll count: under a fully parallel `cargo test` the worker can be starved for
/// seconds, so a 2–3 s poll budget failed intermittently while the task still completed.
#[cfg(not(target_arch = "wasm32"))]
const RESOURCE_TASK_COMPLETION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Polls until the resource task reaches `Completed`, panicking with the last observed
/// state (and elapsed time) if it does not complete before the deadline.
#[cfg(not(target_arch = "wasm32"))]
async fn wait_for_file_resource_task_completed(
    manager: &FileManager,
    task_id: &str,
) -> FileResourceTask {
    let started = std::time::Instant::now();
    let mut last = None;
    while started.elapsed() < RESOURCE_TASK_COMPLETION_DEADLINE {
        let current = manager
            .get_file_resource_task(task_id)
            .await
            .expect("resource task");
        if current.status == FileResourceTaskStatus::Completed {
            return current;
        }
        last = Some(current);
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!(
        "resource task should complete within {:?}; last={:?}",
        RESOURCE_TASK_COMPLETION_DEADLINE, last
    );
}

#[cfg(feature = "im")]
/// Builds a `FileManager` on a private tempdir with the `Rusqlite { path: ":memory:" }` SDK
/// storage backend, the configuration most resource-task tests use.
#[cfg(not(target_arch = "wasm32"))]
async fn make_in_memory_rusqlite_file_manager(storage_root: &std::path::Path) -> FileManager {
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager")
}

#[cfg(feature = "im")]
/// Regression (BugFix-20261028-sdk-file-task-store-isolation): an in-memory SQLite backend must
/// give each `FileManager` its own file-task store. Before the fix, `":memory:"` was turned into
/// the relative on-disk file `":memory:.file_tasks.sqlite"`, which every manager in the process
/// shared. A second manager's startup restore then re-ran the first manager's unfinished tasks
/// against its own cache index and overwrote them as `Failed` ("cache file not found").
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_in_memory_rusqlite_backend_keeps_file_resource_tasks_private_per_manager() {
    let dir_a = tempfile::tempdir().expect("tempdir a");
    let dir_b = tempfile::tempdir().expect("tempdir b");
    let manager_a = make_in_memory_rusqlite_file_manager(&dir_a.path().join("sdk-data")).await;

    let mut task = FileResourceTask::new(FileResourceTaskKind::PrepareAndUploadFile);
    task.stage = Some("prepare".to_string());
    manager_a
        .file_resource_task_store
        .save_task(task.clone())
        .await
        .expect("save pending task in manager a");
    let request = FileResourceTaskRequest::PrepareAndUploadCachedFile {
        local_file_id: "local_file_isolation_probe".to_string(),
        upload_options: None,
    };
    manager_a
        .file_resource_task_store
        .save_request(
            &task.task_id,
            serde_json::to_vec(&request).expect("encode request"),
        )
        .await
        .expect("save request snapshot in manager a");

    let manager_b = make_in_memory_rusqlite_file_manager(&dir_b.path().join("sdk-data")).await;

    assert!(
        manager_b
            .get_file_resource_task(&task.task_id)
            .await
            .is_err(),
        "manager b must not see (or restore) manager a's pending resource task"
    );
    let b_tasks = manager_b
        .file_resource_task_store
        .load_tasks()
        .await
        .expect("load manager b tasks");
    assert!(
        b_tasks.iter().all(|t| t.task_id != task.task_id),
        "manager b's task store must not contain manager a's task"
    );
    let a_view = manager_a
        .get_file_resource_task(&task.task_id)
        .await
        .expect("manager a still owns its task");
    assert_eq!(a_view.status, FileResourceTaskStatus::Pending);
}

/// `FileResourceTaskStore` decorator that counts `save_task` calls, so tests can observe how
/// often a resource-task watcher writes the shared task record.
#[cfg(not(target_arch = "wasm32"))]
struct SaveCountingResourceTaskStore {
    inner: Arc<dyn FileResourceTaskStore>,
    saves: std::sync::atomic::AtomicUsize,
}

#[cfg(not(target_arch = "wasm32"))]
impl SaveCountingResourceTaskStore {
    /// Wraps `inner`, starting the save counter at zero.
    fn new(inner: Arc<dyn FileResourceTaskStore>) -> Self {
        Self {
            inner,
            saves: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Number of `save_task` calls observed so far.
    fn saves(&self) -> usize {
        self.saves.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl FileResourceTaskStore for SaveCountingResourceTaskStore {
    async fn save_task(&self, task: FileResourceTask) -> SdkResult<()> {
        self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.save_task(task).await
    }
    async fn load_task(&self, task_id: &str) -> SdkResult<Option<FileResourceTask>> {
        self.inner.load_task(task_id).await
    }
    async fn load_tasks(&self) -> SdkResult<Vec<FileResourceTask>> {
        self.inner.load_tasks().await
    }
    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        self.inner.delete_task(task_id).await
    }
    async fn save_request(&self, task_id: &str, request_json: Vec<u8>) -> SdkResult<()> {
        self.inner.save_request(task_id, request_json).await
    }
    async fn load_request(&self, task_id: &str) -> SdkResult<Option<Vec<u8>>> {
        self.inner.load_request(task_id).await
    }
    async fn delete_request(&self, task_id: &str) -> SdkResult<()> {
        self.inner.delete_request(task_id).await
    }
}

/// Polls until the stored resource task reaches `status` or the wall-clock deadline expires.
#[cfg(not(target_arch = "wasm32"))]
async fn wait_for_file_resource_task_status(
    manager: &FileManager,
    task_id: &str,
    status: FileResourceTaskStatus,
) -> FileResourceTask {
    let started = std::time::Instant::now();
    let mut last = None;
    while started.elapsed() < RESOURCE_TASK_COMPLETION_DEADLINE {
        let current = manager
            .get_file_resource_task(task_id)
            .await
            .expect("resource task");
        if current.status == status {
            return current;
        }
        last = Some(current);
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("resource task should reach {:?}; last={:?}", status, last);
}

#[cfg(feature = "im")]
/// Regression (BugFix-20261028-sdk-file-task-store-isolation, part 2): a watcher whose child
/// transfer is parked (`Paused`) must not keep rewriting an unchanged task record. Before the
/// fix it saved every 25 ms, so a still-alive older `FileManager` on the same storage kept
/// overwriting the record a reopened manager had just resumed (stuck at `Paused`).
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_upload_resource_watcher_does_not_rewrite_unchanged_paused_task() {
    let dir = tempfile::tempdir().expect("tempdir");
    let manager = make_in_memory_rusqlite_file_manager(&dir.path().join("sdk-data")).await;
    // Establish the paused-child fixture before the worker can complete the upload.
    manager
        .pause_all_uploads()
        .await
        .expect("hold upload dispatch");
    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"queued"), "queued.bin", None)
        .await
        .expect("prepare cache");
    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue upload resource task");
    manager
        .pause_file_resource_task(&task.task_id)
        .await
        .expect("pause upload resource task");
    wait_for_file_resource_task_status(&manager, &task.task_id, FileResourceTaskStatus::Paused)
        .await;

    let counting = Arc::new(SaveCountingResourceTaskStore::new(Arc::clone(
        &manager.file_resource_task_store,
    )));
    let watch = FileManager::watch_upload_cached_file_resource_task(
        counting.clone(),
        manager.transfer_queue.clone(),
        task.task_id.clone(),
    );
    // A paused child never ends the watcher; observe it for a bounded window.
    let _ = tokio::time::timeout(std::time::Duration::from_millis(400), watch).await;
    assert!(
        counting.saves() <= 1,
        "watcher must not rewrite an unchanged paused task; saves={}",
        counting.saves()
    );
}

#[cfg(feature = "im")]
/// Download counterpart of the watcher no-op-write regression: a parked download child must not
/// make the download watcher rewrite the unchanged task record on every poll.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_download_resource_watcher_does_not_rewrite_unchanged_paused_task() {
    let dir = tempfile::tempdir().expect("tempdir");
    let manager = make_in_memory_rusqlite_file_manager(&dir.path().join("sdk-data")).await;
    // Establish the paused-child fixture before the worker can complete the download.
    manager
        .pause_all_downloads()
        .await
        .expect("hold download dispatch");
    let output_path = dir.path().join("download.bin");
    let task = manager
        .enqueue_get_or_prepare_file_to_path(
            "fid-download",
            output_path.to_string_lossy().as_ref(),
            Default::default(),
        )
        .await
        .expect("enqueue download resource task");
    manager
        .pause_file_resource_task(&task.task_id)
        .await
        .expect("pause download resource task");
    wait_for_file_resource_task_status(&manager, &task.task_id, FileResourceTaskStatus::Paused)
        .await;

    let counting = Arc::new(SaveCountingResourceTaskStore::new(Arc::clone(
        &manager.file_resource_task_store,
    )));
    let watch = FileManager::watch_download_file_resource_task(
        counting.clone(),
        manager.transfer_queue.clone(),
        task.task_id.clone(),
    );
    // A paused child never ends the watcher; observe it for a bounded window.
    let _ = tokio::time::timeout(std::time::Duration::from_millis(400), watch).await;
    assert!(
        counting.saves() <= 1,
        "watcher must not rewrite an unchanged paused task; saves={}",
        counting.saves()
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_file_resource_task_store_restores_from_sdk_storage() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let storage_path = storage_root.to_string_lossy().to_string();
    let storage_backend = crate::storage::StorageBackend::Rusqlite {
        path: dir.path().join("sdk.sqlite").to_string_lossy().to_string(),
    };
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options_and_app_id(
        file_client,
        Some(storage_path.clone()),
        Some(storage_backend.clone()),
        42,
    )
    .await
    .expect("file manager");
    manager
        .pause_all_uploads()
        .await
        .expect("hold uploads for reopen");

    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"queued"), "queued.bin", None)
        .await
        .expect("prepare cache");
    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue upload resource task");
    manager
        .pause_file_resource_task(&task.task_id)
        .await
        .expect("pause upload resource task");
    let task = manager
        .get_file_resource_task(&task.task_id)
        .await
        .expect("paused upload resource task");
    for index in 0..49 {
        manager
            .enqueue_upload_file(
                Bytes::from_static(b"pending"),
                &format!("pending-{index}.bin"),
            )
            .await
            .expect("fill remaining upload slots");
    }
    let child_id = task.child_transfer_task_id.as_deref().unwrap();
    let mut multipart = MultipartTransferSession::new_upload(
        child_id.to_owned(),
        "fid-local".into(),
        "restored-upload".into(),
        "queued.bin".into(),
        "default".into(),
        6,
        2,
    )
    .unwrap();
    multipart
        .mark_part_completed(1, Some("saved-etag".into()))
        .unwrap();
    manager
        .multipart_transfer_state_store
        .save_session(multipart)
        .await
        .unwrap();
    let (file_client_reopened, transport_reopened) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1),
    )
    .await;
    let reopened = FileManager::new_with_storage_options_and_app_id(
        file_client_reopened,
        Some(storage_path),
        Some(storage_backend),
        42,
    )
    .await
    .expect("reopen file manager");
    let restored = reopened
        .get_file_resource_task(&task.task_id)
        .await
        .expect("restore resource task");
    assert_eq!(restored.task_id, task.task_id);
    assert_eq!(
        restored.local_file_id.as_deref(),
        Some(prepared.file_id.as_str())
    );
    let restored_child_task_id = restored
        .child_transfer_task_id
        .as_deref()
        .expect("restored child transfer task");
    assert!(!restored_child_task_id.is_empty());
    assert_eq!(
        reopened
            .list_transfer_tasks(
                Some(FileTransferKind::Upload),
                Some(FileTransferStatus::Paused)
            )
            .await
            .len(),
        50
    );
    assert_eq!(
        reopened
            .get_transfer_task(restored_child_task_id)
            .await
            .expect("restored child transfer")
            .status,
        FileTransferStatus::Paused
    );
    let request_json = reopened
        .get_file_resource_task_request_json(&task.task_id)
        .await
        .expect("load request snapshot")
        .expect("request snapshot");
    assert!(request_json.contains("upload_cached_file"));
    assert!(reopened
        .list_file_resource_tasks()
        .await
        .expect("list tasks")
        .iter()
        .any(|candidate| candidate.task_id == task.task_id));
    let cached = reopened
        .get_disk_cache_entry(&prepared.file_id)
        .await
        .unwrap()
        .unwrap();
    std::fs::write(&cached.local_path, b"tamper").unwrap();
    let error = reopened
        .resume_file_resource_task(&task.task_id)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("cached upload content changed"));
    assert_eq!(
        reopened
            .get_transfer_task(restored_child_task_id)
            .await
            .unwrap()
            .status,
        FileTransferStatus::Paused
    );
    std::fs::write(&cached.local_path, b"queued").unwrap();
    reopened
        .resume_file_resource_task(&task.task_id)
        .await
        .expect("resume upload resource task");
    let mut completed = None;
    let mut last = None;
    for _ in 0..120 {
        let current = reopened
            .get_file_resource_task(&task.task_id)
            .await
            .expect("resource task");
        if current.status == FileResourceTaskStatus::Completed {
            completed = Some(current);
            break;
        }
        last = Some(current);
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(
        completed
            .as_ref()
            .unwrap_or_else(|| panic!("restored resource task should complete; last={:?}", last))
            .server_file_id
            .as_deref(),
        Some("fid-local")
    );
    assert_eq!(
        completed.unwrap().child_transfer_task_id.as_deref(),
        Some(restored_child_task_id)
    );
    let calls = transport_reopened.method_calls();
    assert!(!calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));
    assert_eq!(
        calls
            .iter()
            .filter(|&&call| call == ApiMethodId::ApiFileMultipartUploadPart as i32)
            .count(),
        2
    );
    let multipart = reopened
        .multipart_transfer_state_store
        .load_session(child_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(multipart.completed_part_count(), 3);
    assert_eq!(
        multipart.part(1).unwrap().etag.as_deref(),
        Some("saved-etag")
    );
    crate::time::sleep(std::time::Duration::from_millis(75)).await;
    assert_eq!(
        reopened
            .get_file_resource_task(&task.task_id)
            .await
            .unwrap()
            .status,
        FileResourceTaskStatus::Completed
    );
    reopened
        .remove_file_resource_task(&task.task_id)
        .await
        .expect("remove task");
    assert!(reopened
        .get_file_resource_task_request_json(&task.task_id)
        .await
        .expect("load removed request")
        .is_none());
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_file_resource_download_task_restores_and_completes_from_sdk_storage() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let storage_path = storage_root.to_string_lossy().to_string();
    let storage_backend = crate::storage::StorageBackend::Rusqlite {
        path: dir.path().join("sdk.sqlite").to_string_lossy().to_string(),
    };
    let output_path = dir.path().join("download.bin");
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options_and_app_id(
        file_client,
        Some(storage_path.clone()),
        Some(storage_backend.clone()),
        42,
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_get_or_prepare_file_to_path(
            "fid-download",
            output_path.to_string_lossy().as_ref(),
            Default::default(),
        )
        .await
        .expect("enqueue download resource task");
    manager
        .pause_file_resource_task(&task.task_id)
        .await
        .expect("pause download resource task");
    let task = manager
        .get_file_resource_task(&task.task_id)
        .await
        .expect("paused resource task");
    let original_child_task_id = task
        .child_transfer_task_id
        .clone()
        .expect("original child transfer task");

    let (file_client_reopened, _transport_reopened) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let reopened = FileManager::new_with_storage_options_and_app_id(
        file_client_reopened,
        Some(storage_path),
        Some(storage_backend),
        42,
    )
    .await
    .expect("reopen file manager");
    let restored = reopened
        .get_file_resource_task(&task.task_id)
        .await
        .expect("restore resource task");
    if restored.child_transfer_task_id.as_deref() == Some(original_child_task_id.as_str()) {
        reopened
            .resume_file_resource_task(&task.task_id)
            .await
            .expect("resume restored download resource task");
    }
    let resumed = reopened
        .get_file_resource_task(&task.task_id)
        .await
        .expect("resumed resource task");
    let restored_child_task_id = resumed
        .child_transfer_task_id
        .as_deref()
        .expect("restored child transfer task");
    assert!(!restored_child_task_id.is_empty());
    let mut completed = None;
    let mut last = None;
    for _ in 0..120 {
        let current = reopened
            .get_file_resource_task(&task.task_id)
            .await
            .expect("resource task");
        if current.status == FileResourceTaskStatus::Completed {
            completed = Some(current);
            break;
        }
        last = Some(current);
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let completed = completed.unwrap_or_else(|| {
        panic!(
            "restored download resource task should complete; last={:?}",
            last
        )
    });
    assert_eq!(completed.server_file_id.as_deref(), Some("fid-download"));
    assert_eq!(
        std::fs::read(&output_path).expect("download output"),
        b"abc"
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_memory_cache_index_supports_prepared_file_resource_upload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Memory),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"queued"), "queued.bin", None)
        .await
        .expect("prepare cache");
    let indexed = manager
        .get_disk_cache_entry(&prepared.file_id)
        .await
        .expect("query memory cache index")
        .expect("memory cache entry");
    assert_eq!(indexed.file_id, prepared.file_id);
    assert_eq!(indexed.local_path, prepared.local_path);

    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue high-level upload from memory cache index");
    assert!(task.child_transfer_task_id.is_some());
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_enqueue_upload_cached_file_returns_controllable_resource_task() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"queued"), "queued.bin", None)
        .await
        .expect("prepare cache");

    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue high-level upload");
    assert!(!task.task_id.is_empty());
    assert_eq!(
        task.kind,
        crate::file_resource_task::FileResourceTaskKind::UploadCachedFile
    );
    assert!(task.child_transfer_task_id.is_some());

    let mut completed = None;
    for _ in 0..40 {
        let current = manager
            .get_file_resource_task(&task.task_id)
            .await
            .expect("resource task");
        if current.status == crate::file_resource_task::FileResourceTaskStatus::Completed {
            completed = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let completed = completed.expect("completed resource task");
    let output_json = completed.output_json.as_deref().expect("output json");
    let result: FileUploadResult = serde_json::from_str(output_json).expect("decode upload output");
    assert_eq!(result.local_file_id, prepared.file_id);
    assert_eq!(result.server_file_id, "fid-local");
    assert_eq!(
        result.upload_task_id.as_deref(),
        Some(task.task_id.as_str())
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_enqueue_prepare_and_upload_file_from_bytes_returns_recoverable_resource_task() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_prepare_and_upload_file_from_bytes(
            Bytes::from_static(b"queued prepared"),
            "prepared.bin",
            Some("application/octet-stream"),
            None,
        )
        .await
        .expect("enqueue prepare and upload resource task");
    assert_eq!(task.kind, FileResourceTaskKind::PrepareAndUploadFile);
    assert_eq!(task.stage.as_deref(), Some("prepare"));

    let request_json = manager
        .get_file_resource_task_request_json(&task.task_id)
        .await
        .expect("request snapshot")
        .expect("request snapshot exists");
    assert!(request_json.contains("prepare_and_upload_cached_file"));
    assert!(!request_json.contains("queued prepared"));

    let completed = wait_for_file_resource_task_completed(&manager, &task.task_id).await;
    let output_json = completed.output_json.as_deref().expect("output json");
    let result: FileUploadResult = serde_json::from_str(output_json).expect("decode upload output");
    assert_eq!(result.server_file_id, "fid-local");
    assert_eq!(
        result.upload_task_id.as_deref(),
        Some(task.task_id.as_str())
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_enqueue_prepare_and_upload_video_with_cover_completes_with_video_output() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mp4", Some("video/mp4"))
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");

    let task = manager
        .enqueue_prepare_and_upload_video_with_cover(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions {
                cover: VideoCoverUploadOptions {
                    cover_time_ms: 1500,
                    cover_quality: 72,
                    cover_format: "jpg".to_string(),
                    cover_source: "uploaded".to_string(),
                },
                ..Default::default()
            },
        )
        .await
        .expect("enqueue video resource task");
    assert_eq!(task.kind, FileResourceTaskKind::PrepareAndUploadVideo);
    let request_json = manager
        .get_file_resource_task_request_json(&task.task_id)
        .await
        .expect("request snapshot")
        .expect("request snapshot exists");
    assert!(request_json.contains("prepare_and_upload_video_with_cover"));
    assert!(request_json.contains(&video.file_id));
    assert!(request_json.contains(&cover.file_id));

    let completed = wait_for_file_resource_task_completed(&manager, &task.task_id).await;
    assert_eq!(
        completed.local_file_id.as_deref(),
        Some(video.file_id.as_str())
    );
    assert_eq!(completed.server_file_id.as_deref(), Some("fid-local"));
    let output_json = completed.output_json.as_deref().expect("output json");
    let result: VideoUploadResult = serde_json::from_str(output_json).expect("decode video output");
    assert_eq!(result.video.local_file_id, video.file_id);
    assert_eq!(result.cover.local_file_id, cover.file_id);
    assert_eq!(result.video.server_file_id, "fid-local");
    assert_eq!(result.cover.server_file_id, "fid-local");
    assert!(!result.cover_params_json.is_empty());
    assert_ne!(result.variant_param_hash, 0);
    assert!(!result.source_uuid.is_empty());
    assert_eq!(
        transport
            .payloads_for(ApiMethodId::ApiFileUpload as i32)
            .len(),
        2,
        "resource task should upload cover then video"
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_enqueue_get_or_prepare_media_completes_with_usable_media_output() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_get_or_prepare_media(
            "video-fid",
            MediaAccessOptions {
                cover_file_id: Some("cover-fid".to_string()),
                ..Default::default()
            },
        )
        .await
        .expect("enqueue media resource task");
    assert_eq!(task.kind, FileResourceTaskKind::GetOrPrepareMedia);
    let request_json = manager
        .get_file_resource_task_request_json(&task.task_id)
        .await
        .expect("request snapshot")
        .expect("request snapshot exists");
    assert!(request_json.contains("get_or_prepare_media"));
    assert!(request_json.contains("video-fid"));

    let completed = wait_for_file_resource_task_completed(&manager, &task.task_id).await;
    assert_eq!(completed.server_file_id.as_deref(), Some("video-fid"));
    let output_json = completed.output_json.as_deref().expect("output json");
    let media: UsableMediaResource =
        serde_json::from_str(output_json).expect("decode media output");
    let primary = media.primary.expect("primary handle");
    let cover = media.cover.expect("cover handle");
    assert_eq!(primary.file_id, "video-fid");
    assert_eq!(cover.file_id, "cover-fid");
    assert!(std::path::Path::new(&primary.local_path).exists());
    assert!(std::path::Path::new(&cover.local_path).exists());
    assert_eq!(media.cover_file_id.as_deref(), Some("cover-fid"));
    assert!(media.media_metadata_json.is_some());
    assert!(media.media_relation_json.is_some());
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_enqueue_prepare_and_upload_video_extracting_cover_completes_with_final_video_output()
{
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mov", Some("video/mp4"))
        .await
        .expect("prepare video");
    let sdk_output = manager
        .disk_cache_dir
        .join("task-sdk-ffmpeg-final-video.mp4");
    std::fs::write(&sdk_output, b"transcoded-video").expect("write sdk output");
    manager
        .set_test_sdk_ffmpeg_transcode_result(PlatformVideoTranscodeResult {
            engine: "sdk-ffmpeg-linked".to_string(),
            output_local_path: sdk_output.to_string_lossy().to_string(),
            result_json: Some(
                serde_json::json!({
                    "engine": "sdk-ffmpeg-linked",
                    "width": 320,
                    "height": 180,
                    "video_codec": "h264",
                    "container": "mp4"
                })
                .to_string(),
            ),
        })
        .await;
    let test_cover_png = manager.disk_cache_dir.join("task-fixture-cover.png");
    {
        use image::ImageEncoder as _;
        let rgba = vec![0xCC; 4 * 4 * 4];
        let mut encoded = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
        encoder
            .write_image(&rgba, 4, 4, image::ColorType::Rgba8.into())
            .expect("encode cover png");
        std::fs::write(&test_cover_png, encoded).expect("write cover png");
    }
    manager
        .set_test_video_cover_extract_result(test_cover_png.to_string_lossy().to_string())
        .await;

    let task = manager
        .enqueue_prepare_and_upload_video_extracting_cover(
            &video.file_id,
            VideoUploadOptions {
                cover: VideoCoverUploadOptions {
                    cover_time_ms: 500,
                    cover_quality: 64,
                    cover_format: "jpg".to_string(),
                    cover_source: "sdk_final_video".to_string(),
                },
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::ForceSdkFfmpeg,
                    max_width: Some(320),
                    max_height: Some(180),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .expect("enqueue video extracting cover resource task");
    assert_eq!(task.kind, FileResourceTaskKind::PrepareAndUploadVideo);

    let completed = wait_for_file_resource_task_completed(&manager, &task.task_id).await;
    assert_eq!(completed.server_file_id.as_deref(), Some("fid-local"));
    let output_json = completed.output_json.as_deref().expect("output json");
    let result: VideoUploadResult = serde_json::from_str(output_json).expect("decode video output");
    let transcode = result.transcode.expect("transcode output");
    assert_eq!(transcode.engine, "sdk-ffmpeg-linked");
    assert_eq!(result.video.local_file_id, transcode.output_file_id);
    assert!(
        result
            .cover
            .local_file_id
            .contains("__video_cover_500_q64_jpg"),
        "cover should be derived from final upload video id: {}",
        result.cover.local_file_id
    );
    assert_eq!(
        transport
            .payloads_for(ApiMethodId::ApiFileUpload as i32)
            .len(),
        2,
        "resource task should upload cover then video"
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_file_resource_upload_pause_and_resume_controls_child_transfer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let upload_part_started = Arc::new(Notify::new());
    let transport = Arc::new(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_upload_part_delay(
                std::time::Duration::from_millis(300),
                upload_part_started.clone(),
            ),
    );
    let file_client = make_protocol_file_client_with_transport(transport).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"abcdef"), "queued.bin", None)
        .await
        .expect("prepare cache");
    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue high-level upload");
    upload_part_started.notified().await;

    manager
        .pause_file_resource_task(&task.task_id)
        .await
        .expect("pause high-level task");
    let mut paused = None;
    for _ in 0..40 {
        let current = manager
            .get_file_resource_task(&task.task_id)
            .await
            .expect("resource task");
        if current.status == crate::file_resource_task::FileResourceTaskStatus::Paused {
            paused = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let paused = paused.expect("paused resource task");
    let child_task_id = paused
        .child_transfer_task_id
        .as_deref()
        .expect("child task");
    let child = manager
        .get_transfer_task(child_task_id)
        .await
        .expect("child transfer");
    assert_eq!(child.status, FileTransferStatus::Paused);

    manager
        .resume_file_resource_task(&task.task_id)
        .await
        .expect("resume high-level task");
    let mut completed = None;
    for _ in 0..40 {
        let current = manager
            .get_file_resource_task(&task.task_id)
            .await
            .expect("resource task");
        if current.status == crate::file_resource_task::FileResourceTaskStatus::Completed {
            completed = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        completed.is_some(),
        "resource task should complete after resume"
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_file_resource_upload_cancel_controls_child_transfer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let upload_part_started = Arc::new(Notify::new());
    let transport = Arc::new(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_upload_part_delay(
                std::time::Duration::from_millis(500),
                upload_part_started.clone(),
            ),
    );
    let file_client = make_protocol_file_client_with_transport(transport).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"abcdef"), "queued.bin", None)
        .await
        .expect("prepare cache");
    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue high-level upload");
    upload_part_started.notified().await;

    manager
        .cancel_file_resource_task(&task.task_id)
        .await
        .expect("cancel high-level task");
    let mut cancelled = None;
    for _ in 0..40 {
        let current = manager
            .get_file_resource_task(&task.task_id)
            .await
            .expect("resource task");
        if current.status == crate::file_resource_task::FileResourceTaskStatus::Cancelled {
            cancelled = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let cancelled = cancelled.expect("cancelled resource task");
    let child_task_id = cancelled
        .child_transfer_task_id
        .as_deref()
        .expect("child task");
    let child = manager
        .get_transfer_task(child_task_id)
        .await
        .expect("child transfer");
    assert_eq!(child.status, FileTransferStatus::Cancelled);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_file_resource_download_cancel_removes_sidecar_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let output_path = dir.path().join("downloads").join("remote.bin");
    std::fs::create_dir_all(output_path.parent().expect("download parent"))
        .expect("create download dir");
    std::fs::write(output_path.with_extension("part"), b"partial").expect("write part");
    std::fs::write(output_path.with_extension("resume.json"), b"{}").expect("write resume");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");
    manager
        .pause_all_downloads()
        .await
        .expect("pause downloads");

    let task = manager
        .enqueue_get_or_prepare_file_to_path(
            "remote-file",
            &output_path.to_string_lossy(),
            FileAccessOptions::default(),
        )
        .await
        .expect("enqueue download resource task");
    manager
        .cancel_file_resource_task(&task.task_id)
        .await
        .expect("cancel download resource task");

    let cancelled = manager
        .get_file_resource_task(&task.task_id)
        .await
        .expect("resource task");
    assert_eq!(
        cancelled.status,
        crate::file_resource_task::FileResourceTaskStatus::Cancelled
    );
    assert!(!output_path.with_extension("part").exists());
    assert!(!output_path.with_extension("resume.json").exists());
    let child_task_id = cancelled
        .child_transfer_task_id
        .as_deref()
        .expect("child task");
    let child = manager
        .get_transfer_task(child_task_id)
        .await
        .expect("child transfer");
    assert_eq!(child.status, FileTransferStatus::Cancelled);
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
#[ignore = "TODO(recorded pre-existing defect): fails identically on an unmodified Mp copy (upstream docs/verification/migration/s2-red.log baseline section)"]
async fn test_upload_cached_file_auto_encrypts_payload_and_returns_encryption_info() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"plaintext upload payload"),
            "secret.txt",
            Some("text/plain"),
        )
        .await
        .expect("prepare file");

    let result = manager
        .upload_cached_file::<TestProgressCallback>(
            &prepared.file_id,
            Some(FileUploadOptions {
                encrypt_policy: Some(FileEncryptPolicy::Auto),
                ..Default::default()
            }),
            None,
        )
        .await
        .expect("upload encrypted cached file");

    let info = result
        .encryption_info
        .as_ref()
        .expect("encryption info should be returned");
    assert_eq!(info.encrypt_type, 1);
    assert_eq!(info.algorithm, "aes-256-gcm");
    assert!(info.key_ref.is_some());
    assert_eq!(
        info.plaintext_md5.as_deref(),
        Some(format!("{:x}", md5::compute(b"plaintext upload payload")).as_str())
    );
    assert_ne!(info.plaintext_md5, info.ciphertext_md5);

    let init_payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let init_req =
        FileMultipartInitRequest::decode(init_payload.as_slice()).expect("decode init req");
    assert_eq!(init_req.encrypt_type, Some(1));
    assert_eq!(init_req.encryption_key.as_deref(), info.key_ref.as_deref());
    assert_eq!(
        init_req.md5.as_deref(),
        info.ciphertext_md5.as_deref(),
        "upload md5 should describe ciphertext payload"
    );
    let uploaded_parts = transport.payloads_for(ApiMethodId::ApiFileMultipartUploadPart as i32);
    let uploaded_bytes = uploaded_parts
        .iter()
        .flat_map(|payload| {
            FileMultipartUploadPartRequest::decode(payload.as_slice())
                .expect("decode multipart part")
                .part_data
        })
        .collect::<Vec<_>>();
    assert_ne!(uploaded_bytes, b"plaintext upload payload");

    let indexed = manager
        .get_disk_cache_entry(&prepared.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    assert_eq!(indexed.encrypt_type, 1);
    assert_eq!(indexed.encryption_key.as_deref(), info.key_ref.as_deref());
    assert_eq!(
        indexed.md5.as_deref(),
        Some(format!("{:x}", md5::compute(b"plaintext upload payload")).as_str())
    );
    assert_eq!(
        std::fs::read(&prepared.local_path).expect("read cache"),
        b"plaintext upload payload"
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
#[ignore = "TODO(recorded pre-existing defect): fails identically on an unmodified Mp copy (upstream docs/verification/migration/s2-red.log baseline section)"]
async fn test_upload_cached_file_uses_provided_encryption_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"provided payload"), "secret.txt", None)
        .await
        .expect("prepare file");
    let key = [9u8; FILE_ENCRYPTION_KEY_LEN];
    let key_b64 = FileManager::key_ref_from_raw_key(&key);

    let result = manager
        .upload_cached_file::<TestProgressCallback>(
            &prepared.file_id,
            Some(FileUploadOptions {
                encrypt_policy: Some(FileEncryptPolicy::Provided {
                    encrypt_type: FILE_ENCRYPT_TYPE_AES_256_GCM,
                    key_ref: Some("kms:file-key-1".to_string()),
                    key_b64,
                }),
                ..Default::default()
            }),
            None,
        )
        .await
        .expect("upload encrypted cached file");

    let info = result
        .encryption_info
        .as_ref()
        .expect("encryption info should be returned");
    assert_eq!(info.encrypt_type, FILE_ENCRYPT_TYPE_AES_256_GCM);
    assert_eq!(info.key_ref.as_deref(), Some("kms:file-key-1"));

    let init_payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let init_req =
        FileMultipartInitRequest::decode(init_payload.as_slice()).expect("decode init req");
    assert_eq!(init_req.encrypt_type, Some(FILE_ENCRYPT_TYPE_AES_256_GCM));
    assert_eq!(init_req.encryption_key.as_deref(), Some("kms:file-key-1"));
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_prepare_and_upload_file_returns_local_and_server_ids() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let result = manager
        .prepare_and_upload_file_from_bytes::<TestProgressCallback>(
            Bytes::from_static(b"p"),
            "prepare.txt",
            Some("text/plain"),
            None,
            None,
        )
        .await
        .expect("prepare and upload");

    assert!(result.local_file_id.starts_with("local_file_"));
    assert_eq!(result.server_file_id, "fid-local");
    assert_eq!(result.cached_handle.file_id, result.local_file_id);
    assert_eq!(result.cached_handle.source_file_id, "fid-local");
    assert_eq!(result.size, b"p".len() as u64);
    assert!(std::path::Path::new(&result.cached_handle.local_path).exists());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_get_or_prepare_file_plaintext_cache_returns_stable_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cached = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"plain"), "plain.txt", None)
        .await
        .expect("prepare file");

    let usable = manager
        .get_or_prepare_file::<TestProgressCallback>(
            &cached.file_id,
            FileAccessOptions::default(),
            None,
        )
        .await
        .expect("get usable file");

    assert_eq!(usable.file_id, cached.file_id);
    assert_eq!(usable.local_path, cached.local_path);
    assert_eq!(
        usable.cache_content_state,
        FILE_CACHE_CONTENT_STATE_PLAINTEXT
    );
    assert!(!usable.is_temporary);
    assert!(usable.expires_at.is_none());
    assert!(!usable.handle_id.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_get_or_prepare_file_encrypted_at_rest_returns_temporary_plaintext_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cached = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"encrypted"), "secure.txt", None)
        .await
        .expect("prepare file");
    let key = [6u8; FILE_ENCRYPTION_KEY_LEN];
    let encrypted = FileManager::encrypt_file_payload_with_key(b"encrypted", &key)
        .expect("encrypt cache fixture");
    std::fs::write(&cached.local_path, encrypted.ciphertext).expect("write encrypted cache");
    let mut indexed = manager
        .get_disk_cache_entry(&cached.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    indexed.cache_content_state = FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST.to_string();
    indexed.encrypt_type = FILE_ENCRYPT_TYPE_AES_256_GCM;
    indexed.encryption_key = Some(encrypted.key_ref);
    manager
        .upsert_disk_cache_index(&indexed)
        .await
        .expect("mark encrypted cache");

    let usable = manager
        .get_or_prepare_file::<TestProgressCallback>(
            &cached.file_id,
            FileAccessOptions {
                security_policy: Some(FileLocalCacheSecurityPolicy::EncryptedAtRest {
                    temporary_plaintext_ttl_secs: 60,
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("get encrypted usable file");

    assert_eq!(usable.file_id, cached.file_id);
    assert_ne!(usable.local_path, cached.local_path);
    assert_eq!(
        usable.cache_content_state,
        FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST
    );
    assert!(usable.is_temporary);
    assert!(
        usable.expires_at.expect("temporary expiry") > chrono::Utc::now().timestamp(),
        "temporary handle should expire in the future"
    );
    assert_eq!(
        std::fs::read(&usable.local_path).expect("read temporary plaintext"),
        b"encrypted"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_get_or_prepare_file_encrypted_at_rest_decrypts_formal_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cached = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"formal plaintext"), "secure.txt", None)
        .await
        .expect("prepare file");
    let key = [7u8; FILE_ENCRYPTION_KEY_LEN];
    let encrypted = FileManager::encrypt_file_payload_with_key(b"formal plaintext", &key)
        .expect("encrypt formal cache fixture");
    std::fs::write(&cached.local_path, encrypted.ciphertext.clone())
        .expect("write encrypted cache");
    let mut indexed = manager
        .get_disk_cache_entry(&cached.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    indexed.cache_content_state = FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST.to_string();
    indexed.encrypt_type = FILE_ENCRYPT_TYPE_AES_256_GCM;
    indexed.encryption_key = Some(encrypted.key_ref.clone());
    manager
        .upsert_disk_cache_index(&indexed)
        .await
        .expect("mark encrypted cache");

    assert_ne!(
        std::fs::read(&cached.local_path).expect("read formal cache"),
        b"formal plaintext",
        "formal cache should no longer store plaintext bytes"
    );

    let usable = manager
        .get_or_prepare_file::<TestProgressCallback>(
            &cached.file_id,
            FileAccessOptions {
                security_policy: Some(FileLocalCacheSecurityPolicy::EncryptedAtRest {
                    temporary_plaintext_ttl_secs: 60,
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("get encrypted usable file");

    assert_ne!(usable.local_path, cached.local_path);
    assert_eq!(
        std::fs::read(&usable.local_path).expect("read temporary plaintext"),
        b"formal plaintext"
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_upload_cached_file_decrypts_encrypted_at_rest_cache_without_marking_remote_encrypted()
{
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cached = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"local secret"), "secure.txt", None)
        .await
        .expect("prepare file");
    let key = [8u8; FILE_ENCRYPTION_KEY_LEN];
    let encrypted = FileManager::encrypt_file_payload_with_key(b"local secret", &key)
        .expect("encrypt cache fixture");
    std::fs::write(&cached.local_path, encrypted.ciphertext).expect("write encrypted cache");
    let mut indexed = manager
        .get_disk_cache_entry(&cached.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    indexed.cache_content_state = FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST.to_string();
    indexed.encrypt_type = FILE_ENCRYPT_TYPE_AES_256_GCM;
    indexed.encryption_key = Some(encrypted.key_ref);
    manager
        .upsert_disk_cache_index(&indexed)
        .await
        .expect("mark encrypted cache");

    manager
        .upload_cached_file::<TestProgressCallback>(&cached.file_id, None, None)
        .await
        .expect("upload decrypted local cache");

    let init_payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let init_req =
        FileMultipartInitRequest::decode(init_payload.as_slice()).expect("decode init req");
    assert_eq!(init_req.encrypt_type, None);
    assert_eq!(init_req.encryption_key, None);

    let uploaded_parts = transport.payloads_for(ApiMethodId::ApiFileMultipartUploadPart as i32);
    let uploaded_bytes = uploaded_parts
        .iter()
        .flat_map(|payload| {
            FileMultipartUploadPartRequest::decode(payload.as_slice())
                .expect("decode multipart part")
                .part_data
        })
        .collect::<Vec<_>>();
    assert_eq!(uploaded_bytes, b"local secret");
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_release_usable_file_deletes_temporary_plaintext_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("https://api.example.com").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cached = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"release"), "release.txt", None)
        .await
        .expect("prepare file");
    let key = [5u8; FILE_ENCRYPTION_KEY_LEN];
    let encrypted = FileManager::encrypt_file_payload_with_key(b"release", &key)
        .expect("encrypt cache fixture");
    std::fs::write(&cached.local_path, encrypted.ciphertext).expect("write encrypted cache");
    let mut indexed = manager
        .get_disk_cache_entry(&cached.file_id)
        .await
        .expect("query cache index")
        .expect("cache entry");
    indexed.cache_content_state = FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST.to_string();
    indexed.encrypt_type = FILE_ENCRYPT_TYPE_AES_256_GCM;
    indexed.encryption_key = Some(encrypted.key_ref);
    manager
        .upsert_disk_cache_index(&indexed)
        .await
        .expect("mark encrypted cache");

    let usable = manager
        .get_or_prepare_file::<TestProgressCallback>(
            &cached.file_id,
            FileAccessOptions {
                security_policy: Some(FileLocalCacheSecurityPolicy::EncryptedAtRest {
                    temporary_plaintext_ttl_secs: 60,
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("get encrypted usable file");

    assert!(std::path::Path::new(&usable.local_path).exists());
    manager
        .release_usable_file(&usable.handle_id)
        .await
        .expect("release temporary handle");
    assert!(!std::path::Path::new(&usable.local_path).exists());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_get_or_download_cached_file_hits_disk_without_network() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("http://127.0.0.1:1").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let file_id = "cached-without-network";
    let cache_path = manager.disk_cache_file_path(file_id);
    std::fs::write(&cache_path, b"cached").expect("write cache file");
    let record = FileManager::completed_cache_record(
        file_id.to_string(),
        Some(file_id.to_string()),
        DEFAULT_HTTP_FILE_BUCKET.to_string(),
        "im".to_string(),
        None,
        Some("text/plain".to_string()),
        None,
        0,
        None,
        None,
        6,
        cache_path.to_string_lossy().to_string(),
        "download".to_string(),
    );
    manager
        .upsert_disk_cache_index(&record)
        .await
        .expect("upsert cache record");

    let handle = manager
        .get_or_download_cached_file::<TestProgressCallback>(
            file_id,
            FileCacheLookupOptions::default(),
            None,
        )
        .await
        .expect("cache hit without network");
    assert!(handle.cache_hit);
    assert_eq!(handle.local_path, cache_path.to_string_lossy());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_get_or_download_cached_variant_reuses_derived_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("http://127.0.0.1:1").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let src_file_id = "variant-src";
    let src_path = manager.disk_cache_dir.join("variant-src.png");
    std::fs::create_dir_all(&manager.disk_cache_dir).expect("create cache dir");
    let mut encoded = Vec::new();
    {
        use image::ImageEncoder as _;
        let rgba = vec![0xAA; 8 * 8 * 4];
        let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
        encoder
            .write_image(&rgba, 8, 8, image::ColorType::Rgba8.into())
            .expect("encode png");
    }
    std::fs::write(&src_path, &encoded).expect("write source png");
    let source_record = FileManager::completed_cache_record(
        src_file_id.to_string(),
        Some(src_file_id.to_string()),
        DEFAULT_HTTP_FILE_BUCKET.to_string(),
        "im".to_string(),
        None,
        Some("image/png".to_string()),
        Some(format!("{:x}", md5::compute(&encoded))),
        0,
        None,
        None,
        encoded.len() as i64,
        src_path.to_string_lossy().to_string(),
        "download".to_string(),
    );
    manager
        .upsert_disk_cache_index(&source_record)
        .await
        .expect("upsert source");

    let variant = FileVariantSpec::center_crop(4, 4, Some("png".to_string()));
    let first = manager
        .get_or_download_cached_variant::<TestProgressCallback>(
            src_file_id,
            variant.clone(),
            FileCacheLookupOptions::default(),
            None,
        )
        .await
        .expect("derive variant");
    assert!(!first.cache_hit);
    assert_eq!(first.source_file_id, src_file_id);
    assert_eq!(first.variant_key, "center_crop:4x4:png");
    assert!(std::path::Path::new(&first.local_path).exists());

    let second = manager
        .get_or_download_cached_variant::<TestProgressCallback>(
            src_file_id,
            variant.clone(),
            FileCacheLookupOptions::default(),
            None,
        )
        .await
        .expect("reuse variant");
    assert!(second.cache_hit);
    assert_eq!(second.local_path, first.local_path);

    manager
        .remove_cached_variant(src_file_id, variant)
        .await
        .expect("remove variant");
    assert!(manager
        .get_disk_cache_entry(src_file_id)
        .await
        .expect("source query")
        .is_some());
    assert!(manager
        .probe_cached_file(
            src_file_id,
            Some(FileVariantSpec::center_crop(4, 4, Some("png".to_string())))
        )
        .await
        .expect("probe removed variant")
        .is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn test_get_or_download_cached_file_uses_negative_cache_for_not_found() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let file_client = make_authenticated_file_client("http://127.0.0.1:1").await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let file_id = "missing-negative-cache";
    let record = FileManager::not_found_cache_record(
        file_id.to_string(),
        DEFAULT_HTTP_FILE_BUCKET.to_string(),
        "download_not_found".to_string(),
    );
    manager
        .upsert_disk_cache_index(&record)
        .await
        .expect("upsert negative cache");

    let probe = manager
        .probe_cached_file(file_id, None)
        .await
        .expect("probe negative cache")
        .expect("negative cache handle");
    assert!(probe.cache_hit);
    assert!(probe.from_negative_cache);
    assert_eq!(probe.cache_state, FILE_CACHE_STATE_NOT_FOUND);

    let err = manager
        .get_or_download_cached_file::<TestProgressCallback>(
            file_id,
            FileCacheLookupOptions::default(),
            None,
        )
        .await
        .expect_err("fresh negative cache should block download");
    assert!(err.to_string().contains("known missing"));
}

#[cfg(feature = "im")]
async fn make_authenticated_file_client_with_transport(
    api_endpoint: &str,
    transport: Arc<MockFileTransport>,
) -> FileClient {
    let file_client = make_authenticated_file_client(api_endpoint).await;
    let protocol_client = FileProtocolClient::with_transport(transport.clone());
    file_client.set_protocol_client(protocol_client).await;
    file_client
}

#[cfg(feature = "im")]
async fn make_protocol_file_client(storage_mode: i32) -> (FileClient, Arc<MockFileTransport>) {
    let transport = Arc::new(MockFileTransport::new(storage_mode));
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    (file_client, transport)
}

#[cfg(feature = "im")]
async fn make_protocol_file_client_with_mock(
    transport: MockFileTransport,
) -> (FileClient, Arc<MockFileTransport>) {
    let transport = Arc::new(transport);
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    (file_client, transport)
}

#[derive(Clone)]
struct CollectingProgressCallback {
    updates: Arc<Mutex<Vec<(u64, u64)>>>,
}

impl CollectingProgressCallback {
    fn new() -> Self {
        Self {
            updates: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn snapshots(&self) -> Vec<(u64, u64)> {
        self.updates.lock().expect("poison").clone()
    }
}

impl ProgressCallback for CollectingProgressCallback {
    fn on_progress(&self, current: u64, total: u64) {
        self.updates.lock().expect("poison").push((current, total));
    }
}

async fn spawn_download_http_server(chunks: Vec<Vec<u8>>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request_buf = vec![0u8; 2048];
        let _ = stream.read(&mut request_buf).await;

        let total: usize = chunks.iter().map(|chunk| chunk.len()).sum();
        let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                total
            );
        stream
            .write_all(header.as_bytes())
            .await
            .expect("write header");

        for chunk in chunks {
            stream.write_all(&chunk).await.expect("write chunk");
            stream.flush().await.expect("flush chunk");
            crate::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    });

    format!("http://{}/download", addr)
}

async fn spawn_file_http_api_server(expected_requests: usize) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    tokio::spawn(async move {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut request_buf = vec![0u8; 64 * 1024];
            let read = stream.read(&mut request_buf).await.expect("read request");
            let request_text = String::from_utf8_lossy(&request_buf[..read]);
            let request_line = request_text.lines().next().unwrap_or_default();
            let path = request_line.split_whitespace().nth(1).unwrap_or("/");

            if path == "/api/v1/files/upload" {
                let body = r#"{"file_id":"http-fid"}"#;
                let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write upload response");
                continue;
            }

            if let Some(stripped) = path
                .strip_prefix("/api/v1/files/")
                .and_then(|value| value.strip_suffix("/download"))
            {
                let payload = format!("http-download-{}", stripped).into_bytes();
                let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                stream
                    .write_all(header.as_bytes())
                    .await
                    .expect("write header");
                stream.write_all(&payload).await.expect("write payload");
                continue;
            }

            if let Some(stripped) = path
                .strip_prefix("/api/v1/files/")
                .and_then(|value| value.strip_suffix("/info"))
            {
                let body = format!(
                    r#"{{"data":{{"bucket":"default","mime_type":"application/octet-stream","md5":"md5-{}","encrypt_type":2,"encryption_key":"meta-key-{0}"}}}}"#,
                    stripped
                );
                let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write info response");
                continue;
            }

            let body = b"not-found";
            let response = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("write 404 header");
            stream.write_all(body).await.expect("write 404 body");
        }
    });

    format!("http://{}", addr)
}

async fn spawn_slow_file_upload_server(request_seen: Arc<Notify>) -> String {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request_buf = vec![0u8; 64 * 1024];
        let _ = stream.read(&mut request_buf).await.expect("read request");
        request_seen.notify_waiters();
        crate::time::sleep(std::time::Duration::from_millis(500)).await;
    });

    format!("http://{}", addr)
}

async fn spawn_slow_file_download_server(request_seen: Arc<Notify>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request_buf = vec![0u8; 64 * 1024];
        let _ = stream.read(&mut request_buf).await.expect("read request");
        request_seen.notify_waiters();
        let header = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n";
        stream
            .write_all(header.as_bytes())
            .await
            .expect("write header");
        stream.write_all(b"abc").await.expect("write partial body");
        stream.flush().await.expect("flush partial body");
        crate::time::sleep(std::time::Duration::from_millis(500)).await;
    });

    format!("http://{}", addr)
}

async fn spawn_chunked_resume_http_server(
    uploaded_chunks: Vec<bool>,
    expected_chunk_indices: Arc<Mutex<Vec<usize>>>,
) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let expected_requests = uploaded_chunks
        .iter()
        .filter(|uploaded| !**uploaded)
        .count()
        + 2;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    tokio::spawn(async move {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut request_buf = vec![0u8; 64 * 1024];
            let read = stream.read(&mut request_buf).await.expect("read request");
            let request_text = String::from_utf8_lossy(&request_buf[..read]);
            let request_line = request_text.lines().next().unwrap_or_default();
            let method = request_line.split_whitespace().next().unwrap_or("");
            let path = request_line.split_whitespace().nth(1).unwrap_or("/");

            if method == "GET" && path == "/api/v1/files/upload/chunked/session-a/status" {
                let body = serde_json::json!({
                    "uploaded_chunks": uploaded_chunks,
                })
                .to_string();
                let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write status response");
                continue;
            }

            if method == "PUT" && path.starts_with("/api/v1/files/upload/chunked/session-a/chunk/")
            {
                let chunk_index = path
                    .rsplit('/')
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .expect("chunk index");
                expected_chunk_indices
                    .lock()
                    .expect("poison")
                    .push(chunk_index);
                let response =
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write chunk response");
                continue;
            }

            if method == "POST" && path == "/api/v1/files/upload/chunked/session-a/finalize" {
                let response = "HTTP/1.1 200 OK\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"ok\":true}";
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write finalize response");
                continue;
            }

            let body = b"not-found";
            let response = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("write 404 header");
            stream.write_all(body).await.expect("write 404 body");
        }
    });

    format!("http://{}", addr)
}

async fn spawn_presigned_multipart_resume_http_server(
    expected_part_numbers: Arc<Mutex<Vec<i32>>>,
    expected_requests: usize,
) -> String {
    spawn_presigned_multipart_http_server_with_delay(
        expected_part_numbers,
        expected_requests,
        None,
        None,
        None,
    )
    .await
}

async fn spawn_presigned_multipart_http_server_with_delay(
    expected_part_numbers: Arc<Mutex<Vec<i32>>>,
    expected_requests: usize,
    request_seen: Option<Arc<Notify>>,
    response_delay: Option<std::time::Duration>,
    blocked_part: Option<i32>,
) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    tokio::spawn(async move {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut request_buf = vec![0u8; 64 * 1024];
            let read = stream.read(&mut request_buf).await.expect("read request");
            let request_text = String::from_utf8_lossy(&request_buf[..read]);
            let request_line = request_text.lines().next().unwrap_or_default();
            let method = request_line.split_whitespace().next().unwrap_or("");
            let path = request_line.split_whitespace().nth(1).unwrap_or("/");

            if method == "PUT" && path.starts_with("/part-") {
                let part_number = path
                    .trim_start_matches("/part-")
                    .parse::<i32>()
                    .expect("part number");
                expected_part_numbers
                    .lock()
                    .expect("poison")
                    .push(part_number);
                if let Some(seen) = request_seen.as_ref() {
                    seen.notify_waiters();
                }
                if blocked_part == Some(part_number) {
                    std::future::pending::<()>().await;
                }
                if let Some(delay) = response_delay {
                    crate::time::sleep(delay).await;
                }
                let response = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"etag-refresh-{}\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        part_number
                    );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write part response");
                continue;
            }

            let body = b"not-found";
            let response = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("write 404 header");
            stream.write_all(body).await.expect("write 404 body");
        }
    });

    format!("http://{}", addr)
}

#[tokio::test]
async fn test_file_client_creation() {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .unwrap();
    let file_client = FileClient::new("https://api.example.com".to_string(), auth).await;
    assert!(file_client.is_ok());
}

#[tokio::test]
async fn test_file_upload_without_auth() {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .unwrap();
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .unwrap();

    let data = Bytes::from("test file content");
    let result = file_client
        .upload_with_progress::<TestProgressCallback>(data, "test.txt", None)
        .await;

    assert!(result.is_err());
    assert!(matches!(
        result.unwrap_err(),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::AuthenticationError(_),
            ..
        }
    ));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_transport_mode_http_forces_http_without_protocol_calls() {
    let transport = Arc::new(MockFileTransport::new(
        FileStorageModeValue::FileStorageModeLocal as i32,
    ));
    let file_client =
        make_authenticated_file_client_with_transport("http://127.0.0.1:1", transport.clone())
            .await;
    file_client
        .set_file_transport_mode(FileTransportMode::Http)
        .await;

    let result = file_client
        .download_with_progress::<TestProgressCallback>("fid-local", None)
        .await;
    assert!(matches!(
        result,
        Err(crate::SdkError {
            diagnostic: crate::SdkErrorKind::NetworkError(_),
            ..
        })
    ));
    assert!(transport.method_calls().is_empty());
}

#[tokio::test]
async fn test_file_transport_mode_rpc_requires_protocol_runtime() {
    let file_client = make_authenticated_file_client("http://127.0.0.1:1").await;
    file_client
        .set_file_transport_mode(FileTransportMode::Rpc)
        .await;

    let result = file_client
        .download_with_progress::<TestProgressCallback>("fid-local", None)
        .await;
    match result {
        Err(crate::SdkError {
            diagnostic: crate::SdkErrorKind::FileOperationError(message),
            ..
        }) => {
            assert!(
                message.contains("file transport mode is rpc"),
                "unexpected error message: {}",
                message
            );
        }
        other => panic!("expected FileOperationError, got {:?}", other),
    }
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_transport_mode_auto_prefers_protocol_when_available() {
    let transport = Arc::new(MockFileTransport::new(
        FileStorageModeValue::FileStorageModeLocal as i32,
    ));
    let file_client =
        make_authenticated_file_client_with_transport("http://127.0.0.1:1", transport.clone())
            .await;
    file_client
        .set_file_transport_mode(FileTransportMode::Auto)
        .await;

    let bytes = file_client
        .download_with_progress::<TestProgressCallback>("fid-local", None)
        .await
        .expect("download");
    assert_eq!(bytes, Bytes::from_static(b"abc"));

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileDownload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedDownload as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_protocol_upload_uses_api_file_upload_in_local_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;

    let file_id = file_client
        .upload_with_progress::<TestProgressCallback>(Bytes::from_static(b"abc"), "a.txt", None)
        .await
        .expect("upload");
    assert_eq!(file_id, "fid-local");

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileGetFsConfig as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileUpload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedUpload as i32)));

    let payload = transport
        .last_payload(ApiMethodId::ApiFileUpload as i32)
        .expect("upload payload");
    let req = FileUploadRequest::decode(payload.as_slice()).expect("decode upload req");
    assert_eq!(req.bucket, DEFAULT_HTTP_FILE_BUCKET);
    let parsed = crate::file_models::ParsedFileId::parse(&req.client_file_id)
        .expect("parse V5 client file id");
    assert_eq!(parsed.content_type, ContentType::Text);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_protocol_upload_forwards_encryption_metadata() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;

    let file_id = file_client
        .upload_with_progress_with_options::<TestProgressCallback>(
            Bytes::from_static(b"abc"),
            "enc.bin",
            Some(2),
            Some("base64-key".to_string()),
            None,
        )
        .await
        .expect("upload");
    assert_eq!(file_id, "fid-local");

    let payload = transport
        .last_payload(ApiMethodId::ApiFileUpload as i32)
        .expect("upload payload");
    let req = FileUploadRequest::decode(payload.as_slice()).expect("decode upload req");
    assert_eq!(req.encrypt_type, Some(2));
    assert_eq!(req.encryption_key.as_deref(), Some("base64-key"));

    let calls = transport.method_calls();
    assert!(!calls.contains(&(ApiMethodId::ApiFileCheckMd5 as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_protocol_upload_uses_api_file_upload_in_proxy_s3_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeProxyS3 as i32).await;

    let file_id = file_client
        .upload_with_progress::<TestProgressCallback>(Bytes::from_static(b"abc"), "a.txt", None)
        .await
        .expect("upload");
    assert_eq!(file_id, "fid-local");

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileGetFsConfig as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileUpload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedUpload as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_protocol_upload_uses_presigned_in_direct_s3_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeDirectS3 as i32).await;

    let result = file_client
        .upload_with_progress::<TestProgressCallback>(Bytes::from_static(b"abc"), "a.txt", None)
        .await;
    assert!(result.is_err());

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileGetFsConfig as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFilePresignedUpload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileUpload as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_protocol_download_uses_api_file_download_in_local_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;

    let bytes = file_client
        .download_with_progress::<TestProgressCallback>("fid-local", None)
        .await
        .expect("download");
    assert_eq!(bytes, Bytes::from_static(b"abc"));

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileDownload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedDownload as i32)));
}

#[tokio::test]
// Un-ignored in migration (M-PROTO): hermetic (in-process HTTP server on 127.0.0.1), passes consistently.
#[cfg(feature = "im")]
async fn test_protocol_download_direct_s3_reports_stream_progress() {
    let download_url = spawn_download_http_server(vec![b"ab".to_vec(), b"cd".to_vec()]).await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".to_string(),
        download_url,
        "http://127.0.0.1:1/part-1".to_string(),
    ));
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;

    let callback = CollectingProgressCallback::new();
    let callback_snapshot = callback.clone();
    let bytes = file_client
        .download_with_progress("fid-direct", Some(callback))
        .await
        .expect("download via direct_s3");
    assert_eq!(bytes, Bytes::from_static(b"abcd"));

    let updates = callback_snapshot.snapshots();
    assert!(updates.len() >= 2);
    assert_eq!(updates.first().copied(), Some((0, 4)));
    assert_eq!(updates.last().copied(), Some((4, 4)));

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFilePresignedDownload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileDownload as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_uses_protocol_multipart_in_local_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let result = file_manager
        .upload_large_file::<TestProgressCallback>(Bytes::from_static(b"abcdef"), "big.bin", None)
        .await
        .expect("multipart upload");
    assert_eq!(result, "fid-multipart");

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartUploadPart as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartComplete as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));

    let init_payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let init_req =
        FileMultipartInitRequest::decode(init_payload.as_slice()).expect("decode init req");
    assert_eq!(init_req.bucket, DEFAULT_HTTP_FILE_BUCKET);
    let parsed = crate::file_models::ParsedFileId::parse(&init_req.client_file_id)
        .expect("parse V5 client file id");
    assert_eq!(parsed.content_type, ContentType::Unknown);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_persists_protocol_multipart_part_state() {
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let result = file_manager
        .upload_large_file::<TestProgressCallback>(Bytes::from_static(b"abcdef"), "big.bin", None)
        .await
        .expect("multipart upload");
    assert_eq!(result, "fid-multipart");

    let sessions = file_manager
        .list_multipart_transfer_sessions()
        .await
        .expect("multipart sessions");
    let session = sessions
        .iter()
        .find(|session| session.file_id == "fid-multipart")
        .expect("persisted multipart session");
    assert_eq!(session.upload_id, "uid-multipart");
    assert_eq!(session.part_size, 2);
    assert_eq!(session.parts.len(), 3);
    assert_eq!(session.completed_part_count(), 3);
    assert!(session
        .parts
        .iter()
        .all(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_resume_multipart_upload_skips_completed_parts() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    let mut session = MultipartTransferSession::new_upload(
        "multipart:uid-multipart".to_string(),
        "fid-multipart".to_string(),
        "uid-multipart".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("session");
    session
        .mark_part_completed(1, Some("etag-existing-1".to_string()))
        .expect("mark completed");
    file_manager
        .multipart_transfer_state_store
        .save_session(session)
        .await
        .expect("save session");

    let result = file_manager
        .resume_multipart_upload::<TestProgressCallback>(
            "multipart:uid-multipart",
            Bytes::from_static(b"abcdef"),
            None,
        )
        .await
        .expect("resume multipart");
    assert_eq!(result, "fid-multipart");

    let upload_part_calls = transport
        .method_calls()
        .into_iter()
        .filter(|method_id| *method_id == ApiMethodId::ApiFileMultipartUploadPart as i32)
        .count();
    assert_eq!(upload_part_calls, 2);

    let sessions = file_manager
        .list_multipart_transfer_sessions()
        .await
        .expect("sessions");
    let resumed = sessions
        .iter()
        .find(|session| session.task_id == "multipart:uid-multipart")
        .expect("resumed session");
    assert_eq!(
        resumed.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(resumed.completed_part_count(), 3);
    assert_eq!(
        resumed.part(1).expect("part 1").etag.as_deref(),
        Some("etag-existing-1")
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_resume_multipart_upload_rejects_aborted_session() {
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    let mut session = MultipartTransferSession::new_upload(
        "multipart:uid-multipart".to_string(),
        "fid-multipart".to_string(),
        "uid-multipart".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("session");
    session.mark_aborted();
    file_manager
        .multipart_transfer_state_store
        .save_session(session)
        .await
        .expect("save session");

    let result = file_manager
        .resume_multipart_upload::<TestProgressCallback>(
            "multipart:uid-multipart",
            Bytes::from_static(b"abcdef"),
            None,
        )
        .await;
    assert!(result.is_err());
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_cancel_transfer_marks_matching_multipart_session_cancelled() {
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");
    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");
    let multipart_session = MultipartTransferSession::new_upload(
        task.task_id.clone(),
        "fid-queued".to_string(),
        "uid-queued".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("multipart session");
    file_manager
        .multipart_transfer_state_store
        .save_session(multipart_session)
        .await
        .expect("save multipart session");

    file_manager
        .cancel_transfer(&task.task_id)
        .await
        .expect("cancel transfer");

    let cancelled_task = file_manager
        .get_transfer_task(&task.task_id)
        .await
        .expect("task");
    assert_eq!(cancelled_task.status, FileTransferStatus::Cancelled);
    let cancelled_session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load session")
        .expect("session");
    assert_eq!(
        cancelled_session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Cancelled
    );
    assert!(cancelled_session
        .parts
        .iter()
        .all(|part| part.status == crate::file_transfer::MultipartPartStatus::Cancelled));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_enqueue_large_upload_creates_queue_scoped_multipart_session() {
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(session.task_id, task.task_id);
    assert_eq!(session.filename, "big.bin");
    assert_eq!(session.total_bytes, 6);
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Active
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_upload_completion_marks_queue_scoped_multipart_session_completed()
{
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut completed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Completed {
            completed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let completed_task = completed_task.expect("completed upload task");
    assert_eq!(completed_task.file_id.as_deref(), Some("fid-multipart"));

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(session.file_id, "fid-multipart");
    assert_eq!(session.upload_id, "uid-multipart");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(session.completed_part_count(), 3);
    assert!(session
        .parts
        .iter()
        .all(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_large_upload_uses_protocol_multipart() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut completed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Completed {
            completed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let completed_task = completed_task.expect("completed upload task");
    assert_eq!(completed_task.file_id.as_deref(), Some("fid-multipart"));

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartUploadPart as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartComplete as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileUpload as i32)));

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(session.file_id, "fid-multipart");
    assert_eq!(session.upload_id, "uid-multipart");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(session.completed_part_count(), 3);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_parallel_uploads_use_multiple_file_rpc_slots() {
    let upload_part_started = Arc::new(Notify::new());
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_upload_part_concurrency_tracking(
                std::time::Duration::from_millis(150),
                upload_part_started.clone(),
                in_flight,
                max_in_flight.clone(),
            ),
    );
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager.set_upload_concurrency(2).await;
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let first = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "first.bin")
        .await
        .expect("enqueue first upload");
    let second = file_manager
        .enqueue_upload_file(Bytes::from_static(b"uvwxyz"), "second.bin")
        .await
        .expect("enqueue second upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    for _ in 0..2 {
        upload_part_started.notified().await;
    }

    for _ in 0..40 {
        let first_done = file_manager
            .get_transfer_task(&first.task_id)
            .await
            .expect("first task")
            .status
            == FileTransferStatus::Completed;
        let second_done = file_manager
            .get_transfer_task(&second.task_id)
            .await
            .expect("second task")
            .status
            == FileTransferStatus::Completed;
        if first_done && second_done {
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    assert_eq!(
        file_manager
            .get_transfer_task(&first.task_id)
            .await
            .expect("first task")
            .status,
        FileTransferStatus::Completed
    );
    assert_eq!(
        file_manager
            .get_transfer_task(&second.task_id)
            .await
            .expect("second task")
            .status,
        FileTransferStatus::Completed
    );
    assert!(
        max_in_flight.load(Ordering::SeqCst) >= 2,
        "expected overlapping file RPC multipart uploads, calls={:?}",
        transport.method_calls()
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_multipart_pause_returns_uploading_part_to_pending() {
    let upload_part_started = Arc::new(Notify::new());
    let transport = Arc::new(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_upload_part_delay(
                std::time::Duration::from_millis(500),
                upload_part_started.clone(),
            ),
    );
    let file_client = make_protocol_file_client_with_transport(transport).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    upload_part_started.notified().await;
    file_manager
        .pause_transfer(&task.task_id)
        .await
        .expect("pause transfer");

    let mut paused_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Paused {
            paused_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    paused_task.expect("paused upload task");

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Active
    );
    assert!(session
        .parts
        .iter()
        .all(|part| part.status != crate::file_transfer::MultipartPartStatus::Uploading));
    assert_eq!(
        session.part(1).expect("part 1").status,
        crate::file_transfer::MultipartPartStatus::Pending
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_multipart_resume_reuses_existing_session_and_skips_completed_parts(
) {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");
    let mut session = MultipartTransferSession::new_upload(
        task.task_id.clone(),
        "fid-multipart".to_string(),
        "uid-multipart".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("queue-scoped protocol multipart session");
    session
        .mark_part_completed(1, Some("etag-existing-1".to_string()))
        .expect("mark part completed");
    file_manager
        .multipart_transfer_state_store
        .save_session(session)
        .await
        .expect("save session");

    let calls_before_resume = transport.method_calls().len();
    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut completed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Completed {
            completed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    completed_task.expect("completed upload task");

    let calls_after_resume = transport.method_calls();
    let resumed_calls = &calls_after_resume[calls_before_resume..];
    assert!(!resumed_calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));
    let upload_part_calls = resumed_calls
        .iter()
        .filter(|method_id| **method_id == ApiMethodId::ApiFileMultipartUploadPart as i32)
        .count();
    assert_eq!(upload_part_calls, 2);

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load session")
        .expect("queue-scoped session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(session.completed_part_count(), 3);
    assert_eq!(
        session.part(1).expect("part 1").etag.as_deref(),
        Some("etag-existing-1")
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_large_direct_s3_upload_uses_presigned_multipart() {
    let uploaded_part_numbers = Arc::new(Mutex::new(Vec::new()));
    let part_url_base =
        spawn_presigned_multipart_resume_http_server(uploaded_part_numbers.clone(), 3).await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".to_string(),
        "http://127.0.0.1:1/download".to_string(),
        part_url_base,
    ));
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut completed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Completed {
            completed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let completed_task = completed_task.expect("completed upload task");
    assert_eq!(
        completed_task.file_id.as_deref(),
        Some("fid-direct-multipart")
    );

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileConfirmMultipart as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedUpload as i32)));
    assert_eq!(
        uploaded_part_numbers.lock().expect("poison").as_slice(),
        &[1, 2, 3]
    );

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(session.file_id, "fid-direct-multipart");
    assert_eq!(session.upload_id, "uid-direct-multipart");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(session.completed_part_count(), 3);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_direct_s3_multipart_resume_reuses_existing_session_and_skips_completed_parts(
) {
    let uploaded_part_numbers = Arc::new(Mutex::new(Vec::new()));
    let part_url_base =
        spawn_presigned_multipart_resume_http_server(uploaded_part_numbers.clone(), 2).await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".to_string(),
        "http://127.0.0.1:1/download".to_string(),
        part_url_base,
    ));
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");
    let mut session = MultipartTransferSession::new_upload(
        task.task_id.clone(),
        "fid-direct-multipart".to_string(),
        "uid-direct-multipart".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("queue-scoped presigned multipart session");
    session
        .mark_part_completed(1, Some("etag-existing-1".to_string()))
        .expect("mark part completed");
    file_manager
        .multipart_transfer_state_store
        .save_session(session)
        .await
        .expect("save session");

    let calls_before_resume = transport.method_calls().len();
    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut completed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Completed {
            completed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    completed_task.expect("completed upload task");

    let calls_after_resume = transport.method_calls();
    let resumed_calls = &calls_after_resume[calls_before_resume..];
    assert!(!resumed_calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));
    assert!(resumed_calls.contains(&(ApiMethodId::ApiFilePresignedMultipartRefresh as i32)));
    assert!(resumed_calls.contains(&(ApiMethodId::ApiFileConfirmMultipart as i32)));
    assert_eq!(
        uploaded_part_numbers.lock().expect("poison").as_slice(),
        &[2, 3]
    );

    let refresh_payload = transport
        .last_payload(ApiMethodId::ApiFilePresignedMultipartRefresh as i32)
        .expect("refresh payload");
    let refresh_req = FilePresignedMultipartRefreshRequest::decode(refresh_payload.as_slice())
        .expect("decode refresh req");
    assert_eq!(refresh_req.part_numbers, vec![2, 3]);
    assert_eq!(refresh_req.file_id, "fid-direct-multipart");
    assert_eq!(refresh_req.upload_id, "uid-direct-multipart");

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load session")
        .expect("queue-scoped session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(session.completed_part_count(), 3);
    assert_eq!(
        session.part(1).expect("part 1").etag.as_deref(),
        Some("etag-existing-1")
    );
    assert_eq!(
        session.part(2).expect("part 2").etag.as_deref(),
        Some("etag-refresh-2")
    );
    assert_eq!(
        session.part(3).expect("part 3").etag.as_deref(),
        Some("etag-refresh-3")
    );
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
/// Opens the same app-scoped disk cache and SQLite queue in either process.
async fn open_cached_upload_process_fixture(
    root: &std::path::Path,
    part_url_base: String,
) -> (FileManager, Arc<MockFileTransport>) {
    let (client, transport) =
        make_protocol_file_client_with_mock(MockFileTransport::new_with_urls(
            FileStorageModeValue::FileStorageModeDirectS3 as i32,
            "http://127.0.0.1:1/upload".to_string(),
            "http://127.0.0.1:1/download".to_string(),
            part_url_base,
        ))
        .await;
    let manager = FileManager::new_with_storage_options_and_app_id(
        client,
        Some(root.join("sdk-data").to_string_lossy().into_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: root.join("tasks.sqlite").to_string_lossy().into_owned(),
        }),
        42,
    )
    .await
    .expect("open persistent file manager");
    (manager, transport)
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
/// Starts an upload and publishes its IDs after SQLite records the first PUT and an in-flight PUT.
async fn checkpoint_cached_upload_before_process_kill(root: &std::path::Path) {
    use crate::file_transfer::MultipartPartStatus;
    use std::time::Duration;

    let seen = Arc::new(Mutex::new(Vec::new()));
    let part_url_base =
        spawn_presigned_multipart_http_server_with_delay(seen.clone(), 2, None, None, Some(2))
            .await;
    let (manager, _transport) = open_cached_upload_process_fixture(root, part_url_base).await;
    let prepared = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"abcdef"), "resume.bin", None)
        .await
        .expect("prepare persistent upload source");
    let task = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await
        .expect("enqueue cached upload");

    let child_id = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let parent = manager.get_file_resource_task(&task.task_id).await.unwrap();
            assert_ne!(parent.status, FileResourceTaskStatus::Failed, "{parent:?}");
            let upload_in_flight = parent.status == FileResourceTaskStatus::Running
                && seen.lock().unwrap().as_slice() == [1, 2];
            if let Some(child_id) = parent.child_transfer_task_id.filter(|_| upload_in_flight) {
                let session = manager
                    .multipart_transfer_state_store
                    .load_session(&child_id)
                    .await
                    .expect("read multipart checkpoint")
                    .expect("checkpoint exists when the second PUT starts");
                assert_eq!(session.completed_part_count(), 1);
                assert_eq!(
                    session.part(1).unwrap().etag.as_deref(),
                    Some("etag-refresh-1")
                );
                assert_eq!(
                    session.part(2).unwrap().status,
                    MultipartPartStatus::Uploading
                );
                break child_id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first part committed and second PUT in flight");

    let ready = serde_json::to_vec(&(task.task_id, child_id)).unwrap();
    std::fs::write(root.join("checkpoint.tmp"), ready).unwrap();
    std::fs::rename(root.join("checkpoint.tmp"), root.join("checkpoint.json")).unwrap();
    std::future::pending::<()>().await;
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
/// Closes the SDK mid-upload and resumes only unconfirmed parts through a new instance.
#[tokio::test]
async fn should_persist_pending_uploads_when_shutdown() {
    use crate::file_transfer::{MultipartPartStatus, MultipartTransferSessionStatus};
    use std::time::Duration;

    /// Installs test credentials and a dedicated file transport on a real SDK instance.
    async fn bind_file_transport(sdk: &crate::SdkClient, transport: Arc<MockFileTransport>) {
        let auth = sdk.auth_manager().unwrap();
        auth.set_token_for_testing(
            AuthToken::new(
                "token".into(),
                None,
                Some(3600),
                Some("Bearer".into()),
                None,
            )
            .unwrap(),
        )
        .await;
        auth.set_session_for_testing(crate::auth::SessionInfo::new(
            "1001".into(),
            "tester".into(),
            Some(3600),
        ))
        .await;
        sdk.file_manager()
            .unwrap()
            .file_client
            .set_protocol_client(FileProtocolClient::with_transport(transport))
            .await;
    }

    let root = tempdir().unwrap();
    let config = crate::SdkConfig::new("https://api.example.com")
        .with_app_id(42)
        .with_storage_path(root.path().to_string_lossy().to_string())
        .with_storage_backend(crate::storage::StorageBackend::Rusqlite {
            path: root
                .path()
                .join("tasks.sqlite")
                .to_string_lossy()
                .to_string(),
        })
        .with_allow_placeholder_rpc_transport(true);
    let before = Arc::new(Mutex::new(Vec::new()));
    let initial_url =
        spawn_presigned_multipart_http_server_with_delay(before.clone(), 2, None, None, Some(2))
            .await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".into(),
        "http://127.0.0.1:1/download".into(),
        initial_url,
    ));
    let mut sdk = crate::SdkClient::new(config.clone()).await.unwrap();
    sdk.initialize().await.unwrap();
    bind_file_transport(&sdk, transport.clone()).await;
    let manager = sdk.file_manager().unwrap().clone();
    let source = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"abcdef"), "queued.bin", None)
        .await
        .unwrap();
    let active = manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "queued.bin")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while before.lock().unwrap().as_slice() != [1, 2] {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("second PUT started");
    let known = manager
        .multipart_transfer_state_store
        .load_session(&active.task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(known.completed_part_count(), 1);
    assert_eq!(
        known.part(2).unwrap().status,
        MultipartPartStatus::Uploading
    );

    manager.set_upload_concurrency(1).await;
    let pending = manager
        .enqueue_upload_file(Bytes::from_static(b"second"), "pending.bin")
        .await
        .unwrap();
    assert_eq!(
        manager
            .get_transfer_task(&pending.task_id)
            .await
            .unwrap()
            .status,
        FileTransferStatus::Pending
    );

    tokio::time::timeout(Duration::from_secs(5), sdk.shutdown())
        .await
        .expect("SDK shutdown stays within five seconds")
        .unwrap();
    assert!(!sdk.is_ready());
    assert_eq!(
        manager
            .get_transfer_task(&active.task_id)
            .await
            .unwrap()
            .status,
        FileTransferStatus::Paused
    );
    assert_eq!(
        manager
            .get_transfer_task(&pending.task_id)
            .await
            .unwrap()
            .status,
        FileTransferStatus::Paused
    );
    assert!(manager.resume_transfer(&pending.task_id).await.is_err());
    let paused = manager
        .multipart_transfer_state_store
        .load_session(&active.task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(paused.part(2).unwrap().status, MultipartPartStatus::Pending);
    assert!(!transport
        .method_calls()
        .contains(&(ApiMethodId::ApiFileMultipartAbort as i32)));
    drop(manager);

    let after = Arc::new(Mutex::new(Vec::new()));
    let new_url = spawn_presigned_multipart_resume_http_server(after.clone(), 2).await;
    let new_transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".into(),
        "http://127.0.0.1:1/download".into(),
        new_url,
    ));
    let mut reopened = crate::SdkClient::new(config).await.unwrap();
    reopened.initialize().await.unwrap();
    bind_file_transport(&reopened, new_transport.clone()).await;
    let manager = reopened.file_manager().unwrap();
    assert!(manager
        .probe_cached_file(&source.file_id, None)
        .await
        .unwrap()
        .is_some());
    assert_eq!(
        manager
            .get_transfer_task(&pending.task_id)
            .await
            .unwrap()
            .status,
        FileTransferStatus::Paused
    );
    manager.resume_transfer(&active.task_id).await.unwrap();
    let completed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let task = manager.get_transfer_task(&active.task_id).await.unwrap();
            assert_ne!(task.status, FileTransferStatus::Failed, "{task:?}");
            if task.status == FileTransferStatus::Completed {
                break task;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("resume finishes original upload");
    assert_eq!(completed.file_id.as_deref(), Some(known.file_id.as_str()));
    assert_eq!(after.lock().unwrap().as_slice(), &[2, 3]);
    let calls = new_transport.method_calls();
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));
    let confirm = new_transport
        .last_payload(ApiMethodId::ApiFileConfirmMultipart as i32)
        .unwrap();
    let confirm = FileConfirmMultipartRequest::decode(confirm.as_slice()).unwrap();
    assert_eq!(confirm.upload_id, known.upload_id);
    assert_eq!(confirm.parts[0].etag, "etag-refresh-1");
    assert_eq!(confirm.parts.len(), 3);
    let session = manager
        .multipart_transfer_state_store
        .load_session(&active.task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.status, MultipartTransferSessionStatus::Completed);
    reopened.shutdown().await.unwrap();
}

#[cfg(feature = "im")]
#[cfg(not(target_arch = "wasm32"))]
/// Kills an SDK process mid-upload and verifies that automatic restart uploads only missing parts.
#[tokio::test]
async fn test_cached_multipart_upload_resumes_after_sdk_process_is_killed() {
    use std::time::Duration;

    const PROCESS_ROOT: &str = "MP_SDK_TEST_CRASH_UPLOAD_ROOT";
    const TEST_NAME: &str =
        "file::tests::test_cached_multipart_upload_resumes_after_sdk_process_is_killed";
    if let Some(root) = std::env::var_os(PROCESS_ROOT) {
        checkpoint_cached_upload_before_process_kill(std::path::Path::new(&root)).await;
        return;
    }

    let dir = tempdir().unwrap();
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env(PROCESS_ROOT, dir.path())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn SDK process");
    let (parent_id, child_id): (String, String) =
        tokio::time::timeout(Duration::from_secs(15), async {
            let path = dir.path().join("checkpoint.json");
            loop {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "SDK process exited before checkpoint"
                );
                match std::fs::read(&path) {
                    Ok(bytes) => break serde_json::from_slice(&bytes).unwrap(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("read process checkpoint: {error}"),
                }
            }
        })
        .await
        .expect("subprocess checkpoint");
    child.start_kill().expect("interrupt SDK process");
    let exit = child.wait().await.expect("reap SDK process");
    assert!(!exit.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(exit.signal(), Some(9));
    }

    let parts = Arc::new(Mutex::new(Vec::new()));
    let part_url_base = spawn_presigned_multipart_resume_http_server(parts.clone(), 2).await;
    let (manager, transport) = open_cached_upload_process_fixture(dir.path(), part_url_base).await;
    let parent = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let current = manager.get_file_resource_task(&parent_id).await.unwrap();
            assert_ne!(
                current.status,
                FileResourceTaskStatus::Failed,
                "{current:?}"
            );
            if current.status == FileResourceTaskStatus::Completed {
                break current;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cached upload completes automatically after restart");
    assert_eq!(
        parent.child_transfer_task_id.as_deref(),
        Some(child_id.as_str())
    );
    assert_eq!(
        parent.server_file_id.as_deref(),
        Some("fid-direct-multipart")
    );
    assert_eq!(parts.lock().unwrap().as_slice(), &[2, 3]);

    let calls = transport.method_calls();
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileConfirmMultipart as i32)));
    let refresh = transport
        .last_payload(ApiMethodId::ApiFilePresignedMultipartRefresh as i32)
        .expect("refresh missing parts");
    let refresh = FilePresignedMultipartRefreshRequest::decode(refresh.as_slice()).unwrap();
    assert_eq!(refresh.upload_id, "uid-direct-multipart");
    assert_eq!(refresh.part_numbers, vec![2, 3]);

    let session = manager
        .multipart_transfer_state_store
        .load_session(&child_id)
        .await
        .unwrap()
        .expect("persisted multipart session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(session.completed_part_count(), 3);
    assert_eq!(
        session.part(1).unwrap().etag.as_deref(),
        Some("etag-refresh-1")
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_direct_s3_multipart_pause_returns_uploading_part_to_pending() {
    let uploaded_part_numbers = Arc::new(Mutex::new(Vec::new()));
    let put_seen = Arc::new(Notify::new());
    let part_url_base = spawn_presigned_multipart_http_server_with_delay(
        uploaded_part_numbers,
        1,
        Some(put_seen.clone()),
        Some(std::time::Duration::from_millis(500)),
        None,
    )
    .await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".to_string(),
        "http://127.0.0.1:1/download".to_string(),
        part_url_base,
    ));
    let file_client = make_protocol_file_client_with_transport(transport).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    put_seen.notified().await;
    file_manager
        .pause_transfer(&task.task_id)
        .await
        .expect("pause transfer");

    let mut paused_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Paused {
            paused_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    paused_task.expect("paused upload task");

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Active
    );
    assert!(session
        .parts
        .iter()
        .all(|part| part.status != crate::file_transfer::MultipartPartStatus::Uploading));
    assert_eq!(
        session.part(1).expect("part 1").status,
        crate::file_transfer::MultipartPartStatus::Pending
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_queue_small_upload_keeps_protocol_single_upload() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"a"), "small.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut completed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Completed {
            completed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let completed_task = completed_task.expect("completed upload task");
    assert_eq!(completed_task.file_id.as_deref(), Some("fid-local"));

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileUpload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));
}

#[tokio::test]
async fn test_file_manager_queue_upload_failure_marks_queue_scoped_multipart_session_failed() {
    let file_client = make_authenticated_file_client("http://127.0.0.1:1").await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    file_manager
        .pause_all_uploads()
        .await
        .expect("pause uploads");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"abcdef"), "big.bin")
        .await
        .expect("enqueue upload");

    file_manager
        .resume_all_uploads()
        .await
        .expect("resume uploads");
    let mut failed_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Failed {
            failed_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let failed_task = failed_task.expect("failed upload task");
    assert!(failed_task.error_message.is_some());

    let session = file_manager
        .multipart_transfer_state_store
        .load_session(&task.task_id)
        .await
        .expect("load multipart session")
        .expect("queue-scoped multipart session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Failed
    );
    assert!(session
        .parts
        .iter()
        .all(|part| part.status == crate::file_transfer::MultipartPartStatus::Failed));
}

#[tokio::test]
async fn test_file_manager_queue_http_upload_pause_cleans_active_operation() {
    let request_seen = Arc::new(Notify::new());
    let api_endpoint = spawn_slow_file_upload_server(request_seen.clone()).await;
    let file_client = make_authenticated_file_client(&api_endpoint).await;
    let operations = file_client.active_operations.clone();
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let task = file_manager
        .enqueue_upload_file(Bytes::from_static(b"a"), "small.bin")
        .await
        .expect("enqueue upload");
    request_seen.notified().await;
    assert_eq!(
        operations
            .lock()
            .expect("active operations mutex poisoned")
            .len(),
        1
    );

    file_manager
        .pause_transfer(&task.task_id)
        .await
        .expect("pause transfer");
    let mut paused_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Paused {
            paused_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    paused_task.expect("paused upload task");
    for _ in 0..20 {
        if operations
            .lock()
            .expect("active operations mutex poisoned")
            .is_empty()
        {
            return;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        operations
            .lock()
            .expect("active operations mutex poisoned")
            .is_empty(),
        "active HTTP upload operation should be cleaned after queue pause"
    );
}

#[tokio::test]
async fn test_file_manager_queue_http_download_pause_cleans_active_operation() {
    let request_seen = Arc::new(Notify::new());
    let api_endpoint = spawn_slow_file_download_server(request_seen.clone()).await;
    let file_client = make_authenticated_file_client(&api_endpoint).await;
    let operations = file_client.active_operations.clone();
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let task = file_manager
        .enqueue_download_file("slow-file")
        .await
        .expect("enqueue download");
    request_seen.notified().await;
    assert_eq!(
        operations
            .lock()
            .expect("active operations mutex poisoned")
            .len(),
        1
    );

    file_manager
        .pause_transfer(&task.task_id)
        .await
        .expect("pause transfer");
    let mut paused_task = None;
    for _ in 0..20 {
        let current = file_manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("task");
        if current.status == FileTransferStatus::Paused {
            paused_task = Some(current);
            break;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    paused_task.expect("paused download task");
    for _ in 0..20 {
        if operations
            .lock()
            .expect("active operations mutex poisoned")
            .is_empty()
        {
            return;
        }
        crate::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        operations
            .lock()
            .expect("active operations mutex poisoned")
            .is_empty(),
        "active HTTP download operation should be cleaned after queue pause"
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_resume_multipart_upload_refreshes_presigned_part_urls() {
    let uploaded_part_numbers = Arc::new(Mutex::new(Vec::new()));
    let part_url_base =
        spawn_presigned_multipart_resume_http_server(uploaded_part_numbers.clone(), 2).await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".to_string(),
        "http://127.0.0.1:1/download".to_string(),
        part_url_base,
    ));
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    let mut session = MultipartTransferSession::new_upload(
        "presigned-multipart:uid-direct".to_string(),
        "fid-direct".to_string(),
        "uid-direct".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("session");
    session
        .mark_part_completed(1, Some("etag-existing-1".to_string()))
        .expect("mark completed");
    file_manager
        .multipart_transfer_state_store
        .save_session(session)
        .await
        .expect("save session");

    let result = file_manager
        .resume_multipart_upload::<TestProgressCallback>(
            "presigned-multipart:uid-direct",
            Bytes::from_static(b"abcdef"),
            None,
        )
        .await
        .expect("resume presigned multipart");
    assert_eq!(result, "fid-direct");
    assert_eq!(
        uploaded_part_numbers.lock().expect("poison").as_slice(),
        &[2, 3]
    );

    let refresh_payload = transport
        .last_payload(ApiMethodId::ApiFilePresignedMultipartRefresh as i32)
        .expect("refresh payload");
    let refresh_req = FilePresignedMultipartRefreshRequest::decode(refresh_payload.as_slice())
        .expect("decode refresh req");
    assert_eq!(refresh_req.part_numbers, vec![2, 3]);
    assert_eq!(refresh_req.file_id, "fid-direct");
    assert_eq!(refresh_req.upload_id, "uid-direct");

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFilePresignedMultipartRefresh as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileConfirmMultipart as i32)));
    assert!(!transport
        .method_calls()
        .contains(&(ApiMethodId::ApiFileMultipartUploadPart as i32)));
    let sessions = file_manager
        .list_multipart_transfer_sessions()
        .await
        .expect("sessions");
    let resumed = sessions
        .iter()
        .find(|session| session.task_id == "presigned-multipart:uid-direct")
        .expect("resumed session");
    assert_eq!(
        resumed.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert_eq!(resumed.completed_part_count(), 3);
    assert_eq!(
        resumed.part(1).expect("part 1").etag.as_deref(),
        Some("etag-existing-1")
    );
    assert_eq!(
        resumed.part(2).expect("part 2").etag.as_deref(),
        Some("etag-refresh-2")
    );
    assert_eq!(
        resumed.part(3).expect("part 3").etag.as_deref(),
        Some("etag-refresh-3")
    );
}

#[tokio::test]
async fn test_file_manager_resume_upload_with_data_puts_only_missing_chunks() {
    let uploaded_chunk_indices = Arc::new(Mutex::new(Vec::new()));
    let api_endpoint =
        spawn_chunked_resume_http_server(vec![true, false, true], uploaded_chunk_indices.clone())
            .await;
    let file_client = make_authenticated_file_client(&api_endpoint).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    {
        let mut sessions = file_manager.upload_sessions.write().await;
        sessions.insert(
            "session-a".to_string(),
            UploadSession {
                file_id: "file-a".to_string(),
                filename: "big.bin".to_string(),
                total_size: 6,
                uploaded_chunks: vec![false, false, false],
                chunk_size: 2,
                created_at: crate::time::utc_now(),
            },
        );
    }
    let multipart_session = MultipartTransferSession::new_upload(
        "http-chunked:session-a".to_string(),
        "file-a".to_string(),
        "session-a".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("multipart session");
    file_manager
        .multipart_transfer_state_store
        .save_session(multipart_session)
        .await
        .expect("save multipart state");

    file_manager
        .resume_upload_with_data::<TestProgressCallback>(
            "session-a",
            Bytes::from_static(b"abcdef"),
            None,
        )
        .await
        .expect("resume upload with data");

    assert_eq!(
        uploaded_chunk_indices.lock().expect("poison").as_slice(),
        &[1]
    );
    let sessions = file_manager.upload_sessions.read().await;
    let session = sessions.get("session-a").expect("session");
    assert_eq!(session.uploaded_chunks, vec![true, true, true]);
    drop(sessions);

    let multipart_sessions = file_manager
        .list_multipart_transfer_sessions()
        .await
        .expect("multipart sessions");
    let multipart_session = multipart_sessions
        .iter()
        .find(|session| session.task_id == "http-chunked:session-a")
        .expect("multipart session should remain observable");
    assert_eq!(
        multipart_session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Completed
    );
    assert!(multipart_session
        .parts
        .iter()
        .all(|part| part.status == crate::file_transfer::MultipartPartStatus::Completed));
}

#[tokio::test]
async fn test_file_manager_resume_upload_with_data_reports_chunk_count_mismatch() {
    let uploaded_chunk_indices = Arc::new(Mutex::new(Vec::new()));
    let api_endpoint = spawn_chunked_resume_http_server(
        vec![true, true, true, true],
        uploaded_chunk_indices.clone(),
    )
    .await;
    let file_client = make_authenticated_file_client(&api_endpoint).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    {
        let mut sessions = file_manager.upload_sessions.write().await;
        sessions.insert(
            "session-a".to_string(),
            UploadSession {
                file_id: "file-a".to_string(),
                filename: "big.bin".to_string(),
                total_size: 6,
                uploaded_chunks: vec![false, false, false],
                chunk_size: 2,
                created_at: crate::time::utc_now(),
            },
        );
    }
    let multipart_session = MultipartTransferSession::new_upload(
        "http-chunked:session-a".to_string(),
        "file-a".to_string(),
        "session-a".to_string(),
        "big.bin".to_string(),
        "default".to_string(),
        6,
        2,
    )
    .expect("multipart session");
    file_manager
        .multipart_transfer_state_store
        .save_session(multipart_session)
        .await
        .expect("save multipart state");

    let err = file_manager
        .resume_upload_with_data::<TestProgressCallback>(
            "session-a",
            Bytes::from_static(b"abcdef"),
            None,
        )
        .await
        .expect_err("chunk count mismatch should fail");
    assert!(
        err.to_string()
            .contains("upload resume chunk count mismatch"),
        "unexpected error: {err}"
    );
    assert!(uploaded_chunk_indices.lock().expect("poison").is_empty());
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_uses_protocol_multipart_in_proxy_s3_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeProxyS3 as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let result = file_manager
        .upload_large_file::<TestProgressCallback>(Bytes::from_static(b"abcdef"), "big.bin", None)
        .await
        .expect("multipart upload");
    assert_eq!(result, "fid-multipart");

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartUploadPart as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartComplete as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_uses_presigned_multipart_in_direct_s3_mode() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeDirectS3 as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let result = file_manager
        .upload_large_file::<TestProgressCallback>(Bytes::from_static(b"abcdef"), "big.bin", None)
        .await;
    assert!(result.is_err());

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFilePresignedMultipartInit as i32)));
    assert!(calls.contains(&(ApiMethodId::ApiFileMultipartAbort as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileConfirmMultipart as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileMultipartInit as i32)));

    let sessions = file_manager
        .list_multipart_transfer_sessions()
        .await
        .expect("multipart sessions");
    let session = sessions
        .iter()
        .find(|session| session.file_id == "fid-direct-multipart")
        .expect("persisted multipart session");
    assert_eq!(
        session.status,
        crate::file_transfer::MultipartTransferSessionStatus::Aborted
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_large_upload_forwards_encryption_metadata_in_multipart_init() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let result = file_manager
        .upload_large_file_with_options::<TestProgressCallback>(
            Bytes::from_static(b"abcdef"),
            "big.bin",
            Some(3),
            Some("enc-k".to_string()),
            None,
        )
        .await
        .expect("multipart upload");
    assert_eq!(result, "fid-multipart");

    let payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let req = FileMultipartInitRequest::decode(payload.as_slice()).expect("decode init req");
    assert_eq!(req.encrypt_type, Some(3));
    assert_eq!(req.encryption_key.as_deref(), Some("enc-k"));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_large_upload_forwards_media_metadata_in_multipart_init() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeProxyS3 as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    let media = FileProtocolUploadMetadata {
        media_metadata: Some(FileMediaMetadata {
            duration_ms: Some(9_000),
            width: Some(1280),
            height: Some(720),
            bitrate: Some(1_500_000),
            frame_rate: Some(24.0),
            video_codec: Some("h264".to_string()),
            audio_codec: Some("aac".to_string()),
            container: Some("mp4".to_string()),
            rotation_degrees: Some(90),
        }),
        media_relation: Some(FileMediaRelation {
            media_role: FileMediaRoleValue::FileMediaRoleOriginal as i32,
            relation_flags: 1,
            variant_type: FileVariantTypeValue::FileVariantTypeOriginal as i32,
            variant_param_hash: 77,
            source_uuid: "00112233445566778899aabbccddeeff".to_string(),
            source_file_id: None,
            cover_file_id: Some("cover-large".to_string()),
            cover_params_json: Some("{\"cover_quality\":80}".to_string()),
        }),
        media_role: FileMediaRoleValue::FileMediaRoleOriginal as u8,
        relation_flags: 1,
        variant_type: FileVariantTypeValue::FileVariantTypeOriginal as u8,
        variant_param_hash: 77,
        source_uuid: Some([0x11; 16]),
    };

    let result = file_manager
        .upload_large_file_with_media(
            Bytes::from_static(b"abcdef"),
            "video.mp4",
            None,
            None,
            Some(media),
            None,
        )
        .await
        .expect("multipart upload with media metadata");
    assert_eq!(result, "fid-multipart");

    let payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let req = FileMultipartInitRequest::decode(payload.as_slice()).expect("decode init req");
    let metadata = req.media_metadata.expect("media metadata");
    assert_eq!(metadata.duration_ms, Some(9_000));
    assert_eq!(metadata.width, Some(1280));
    assert_eq!(metadata.rotation_degrees, Some(90));
    let relation = req.media_relation.expect("media relation");
    assert_eq!(
        relation.media_role,
        FileMediaRoleValue::FileMediaRoleOriginal as i32
    );
    assert_eq!(relation.relation_flags, 1);
    assert_eq!(relation.cover_file_id.as_deref(), Some("cover-large"));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_upload_cached_large_file_forwards_media_metadata_to_multipart_init() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeProxyS3 as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");
    let prepared = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"abcdef"),
            "video.mp4",
            Some("video/mp4"),
        )
        .await
        .expect("prepare video cache");

    let result = manager
        .upload_cached_file::<TestProgressCallback>(
            &prepared.file_id,
            Some(FileUploadOptions {
                media_metadata_json: Some(
                    serde_json::json!({
                        "duration_ms": 6100,
                        "width": 640,
                        "height": 360,
                        "video_codec": "h264",
                        "rotation_degrees": 0
                    })
                    .to_string(),
                ),
                media_relation_json: Some(
                    serde_json::json!({
                        "media_role": FileMediaRoleValue::FileMediaRoleOriginal as i32,
                        "relation_flags": 1,
                        "variant_type": FileVariantTypeValue::FileVariantTypeOriginal as i32,
                        "variant_param_hash": 123,
                        "source_uuid": "1234567890abcdef1234567890abcdef",
                        "cover_file_id": "cover-from-cache"
                    })
                    .to_string(),
                ),
                ..Default::default()
            }),
            None,
        )
        .await
        .expect("upload cached video via multipart");
    assert_eq!(result.server_file_id, "fid-multipart");

    let payload = transport
        .last_payload(ApiMethodId::ApiFileMultipartInit as i32)
        .expect("multipart init payload");
    let req = FileMultipartInitRequest::decode(payload.as_slice()).expect("decode init req");
    assert_eq!(
        req.media_metadata.as_ref().and_then(|m| m.duration_ms),
        Some(6100)
    );
    assert_eq!(
        req.media_relation
            .as_ref()
            .and_then(|relation| relation.cover_file_id.as_deref()),
        Some("cover-from-cache")
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_large_upload_forwards_encryption_metadata_in_presigned_init() {
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeDirectS3 as i32).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");

    let _ = file_manager
        .upload_large_file_with_options::<TestProgressCallback>(
            Bytes::from_static(b"abcdef"),
            "big.bin",
            Some(4),
            Some("enc-k2".to_string()),
            None,
        )
        .await;

    let payload = transport
        .last_payload(ApiMethodId::ApiFilePresignedMultipartInit as i32)
        .expect("presigned multipart init payload");
    let req = FilePresignedMultipartInitRequest::decode(payload.as_slice())
        .expect("decode presigned init req");
    assert_eq!(req.encrypt_type, Some(4));
    assert_eq!(req.encryption_key.as_deref(), Some("enc-k2"));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_file_manager_large_upload_forwards_media_metadata_in_presigned_init_and_confirm() {
    let uploaded_part_numbers = Arc::new(Mutex::new(Vec::new()));
    let part_url_base =
        spawn_presigned_multipart_resume_http_server(uploaded_part_numbers.clone(), 3).await;
    let transport = Arc::new(MockFileTransport::new_with_urls(
        FileStorageModeValue::FileStorageModeDirectS3 as i32,
        "http://127.0.0.1:1/upload".to_string(),
        "http://127.0.0.1:1/download".to_string(),
        part_url_base,
    ));
    let file_client = make_protocol_file_client_with_transport(transport.clone()).await;
    let file_manager = FileManager::new(file_client).await.expect("manager");
    let media = FileProtocolUploadMetadata {
        media_metadata: Some(FileMediaMetadata {
            duration_ms: Some(12_345),
            width: Some(1920),
            height: Some(1080),
            bitrate: Some(2_000_000),
            frame_rate: Some(30.0),
            video_codec: Some("h265".to_string()),
            audio_codec: Some("opus".to_string()),
            container: Some("mp4".to_string()),
            rotation_degrees: Some(0),
        }),
        media_relation: Some(FileMediaRelation {
            media_role: FileMediaRoleValue::FileMediaRoleOriginal as i32,
            relation_flags: 1,
            variant_type: FileVariantTypeValue::FileVariantTypeOriginal as i32,
            variant_param_hash: 88,
            source_uuid: "ffeeddccbbaa99887766554433221100".to_string(),
            source_file_id: None,
            cover_file_id: Some("cover-direct-large".to_string()),
            cover_params_json: Some("{\"cover_quality\":72}".to_string()),
        }),
        media_role: FileMediaRoleValue::FileMediaRoleOriginal as u8,
        relation_flags: 1,
        variant_type: FileVariantTypeValue::FileVariantTypeOriginal as u8,
        variant_param_hash: 88,
        source_uuid: Some([0x22; 16]),
    };

    let result = file_manager
        .upload_large_file_with_media(
            Bytes::from_static(b"abcdef"),
            "video.mp4",
            None,
            None,
            Some(media),
            None,
        )
        .await
        .expect("presigned multipart upload with media metadata");
    assert_eq!(result, "fid-direct-multipart");
    assert_eq!(
        uploaded_part_numbers.lock().expect("poison").as_slice(),
        &[1, 2, 3]
    );

    let init_payload = transport
        .last_payload(ApiMethodId::ApiFilePresignedMultipartInit as i32)
        .expect("presigned multipart init payload");
    let init_req = FilePresignedMultipartInitRequest::decode(init_payload.as_slice())
        .expect("decode presigned init req");
    assert_eq!(
        init_req.media_metadata.as_ref().and_then(|m| m.duration_ms),
        Some(12_345)
    );
    assert_eq!(
        init_req
            .media_relation
            .as_ref()
            .and_then(|relation| relation.cover_file_id.as_deref()),
        Some("cover-direct-large")
    );

    let confirm_payload = transport
        .last_payload(ApiMethodId::ApiFileConfirmMultipart as i32)
        .expect("confirm multipart payload");
    let confirm_req = FileConfirmMultipartRequest::decode(confirm_payload.as_slice())
        .expect("decode confirm multipart req");
    assert_eq!(
        confirm_req
            .media_metadata
            .as_ref()
            .and_then(|m| m.video_codec.as_deref()),
        Some("h265")
    );
    assert_eq!(
        confirm_req
            .media_relation
            .as_ref()
            .and_then(|relation| relation.cover_file_id.as_deref()),
        Some("cover-direct-large")
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_cross_transport_rpc_upload_http_download() {
    let api_endpoint = spawn_file_http_api_server(1).await;
    let transport = Arc::new(MockFileTransport::new(
        FileStorageModeValue::FileStorageModeLocal as i32,
    ));
    let file_client =
        make_authenticated_file_client_with_transport(&api_endpoint, transport.clone()).await;

    file_client
        .set_file_transport_mode(FileTransportMode::Rpc)
        .await;
    let file_id = file_client
        .upload_with_progress::<TestProgressCallback>(Bytes::from_static(b"abc"), "a.txt", None)
        .await
        .expect("rpc upload");
    assert_eq!(file_id, "fid-local");

    file_client
        .set_file_transport_mode(FileTransportMode::Http)
        .await;
    let downloaded = file_client
        .download_with_progress::<TestProgressCallback>(&file_id, None)
        .await
        .expect("http download");
    assert_eq!(downloaded, Bytes::from_static(b"http-download-fid-local"));

    let calls = transport.method_calls();
    assert!(calls.contains(&(ApiMethodId::ApiFileUpload as i32)));
    assert!(!calls.contains(&(ApiMethodId::ApiFileDownload as i32)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_cross_transport_http_upload_rpc_download() {
    let api_endpoint = spawn_file_http_api_server(1).await;
    let transport = Arc::new(MockFileTransport::new(
        FileStorageModeValue::FileStorageModeLocal as i32,
    ));
    let file_client =
        make_authenticated_file_client_with_transport(&api_endpoint, transport.clone()).await;

    file_client
        .set_file_transport_mode(FileTransportMode::Http)
        .await;
    let file_id = file_client
        .upload_with_progress::<TestProgressCallback>(Bytes::from_static(b"http"), "b.txt", None)
        .await
        .expect("http upload");
    assert_eq!(file_id, "http-fid");

    file_client
        .set_file_transport_mode(FileTransportMode::Rpc)
        .await;
    let downloaded = file_client
        .download_with_progress::<TestProgressCallback>(&file_id, None)
        .await
        .expect("rpc download");
    assert_eq!(downloaded, Bytes::from_static(b"abc"));

    let payload = transport
        .last_payload(ApiMethodId::ApiFileDownload as i32)
        .expect("file download payload");
    let req = FileDownloadRequest::decode(payload.as_slice()).expect("decode download req");
    assert_eq!(req.file_id, file_id);
}

#[tokio::test]
async fn test_download_file_http_populates_cache_entry_with_encryption_metadata() {
    let api_endpoint = spawn_file_http_api_server(2).await;
    let file_client = make_authenticated_file_client(&api_endpoint).await;
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(temp_dir.path().to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let file_id = "enc-http-file-001";
    let downloaded = manager
        .download_file::<TestProgressCallback>(file_id, None)
        .await
        .expect("download file");
    assert_eq!(
        downloaded,
        Bytes::from_static(b"http-download-enc-http-file-001")
    );

    let entry = manager
        .get_disk_cache_entry(file_id)
        .await
        .expect("get cache entry")
        .expect("cache entry should exist");
    assert_eq!(entry.encrypt_type, 2);
    assert_eq!(
        entry.encryption_key.as_deref(),
        Some("meta-key-enc-http-file-001")
    );
    assert_eq!(entry.source, "download");
}

#[tokio::test]
async fn test_download_file_http_hits_disk_cache_on_second_read() {
    let api_endpoint = spawn_file_http_api_server(2).await;
    let file_client = make_authenticated_file_client(&api_endpoint).await;
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(temp_dir.path().to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let file_id = "enc-http-cache-002";
    let first = manager
        .download_file::<TestProgressCallback>(file_id, None)
        .await
        .expect("first download");
    assert_eq!(
        first,
        Bytes::from_static(b"http-download-enc-http-cache-002")
    );

    // 服务端只处理 2 个请求（download + info）；第二次读取应命中本地缓存。
    let second = manager
        .download_file::<TestProgressCallback>(file_id, None)
        .await
        .expect("second download from cache");
    assert_eq!(second, first);

    let entry = manager
        .get_disk_cache_entry(file_id)
        .await
        .expect("cache query")
        .expect("cache entry exists");
    assert!(std::path::Path::new(&entry.local_path).exists());
    assert_eq!(entry.encrypt_type, 2);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_download_response_media_metadata_updates_cache_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let handle = manager
        .get_or_download_cached_file::<TestProgressCallback>(
            "video-fid",
            FileCacheLookupOptions::default(),
            None,
        )
        .await
        .expect("download and cache");

    assert_eq!(handle.file_id, "video-fid");
    let entry = manager
        .get_disk_cache_entry("video-fid")
        .await
        .expect("query cache index")
        .expect("cache entry");
    let media_metadata: serde_json::Value = serde_json::from_str(
        entry
            .media_metadata_json
            .as_deref()
            .expect("media metadata json"),
    )
    .expect("parse media metadata json");
    assert_eq!(media_metadata["duration_ms"], 12_000);
    assert_eq!(media_metadata["width"], 1920);
    assert_eq!(media_metadata["video_codec"], "h264");

    let media_relation: serde_json::Value = serde_json::from_str(
        entry
            .media_relation_json
            .as_deref()
            .expect("media relation json"),
    )
    .expect("parse media relation json");
    assert_eq!(media_relation["media_role"], 1);
    assert_eq!(media_relation["relation_flags"], 1);
    assert_eq!(media_relation["cover_file_id"], "cover-fid");
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_get_or_prepare_media_returns_video_and_cover_handles() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cover_path = manager.disk_cache_file_path("cover-fid");
    std::fs::write(&cover_path, b"cover").expect("write cover cache");
    let cover_record = FileManager::completed_cache_record(
        "cover-fid".to_string(),
        Some("cover-fid".to_string()),
        DEFAULT_HTTP_FILE_BUCKET.to_string(),
        "im".to_string(),
        None,
        Some("image/jpeg".to_string()),
        Some(format!("{:x}", md5::compute(b"cover"))),
        0,
        None,
        None,
        b"cover".len() as i64,
        cover_path.to_string_lossy().to_string(),
        "test_cover_cache".to_string(),
    );
    manager
        .upsert_disk_cache_index(&cover_record)
        .await
        .expect("upsert cover cache");

    let media = manager
        .get_or_prepare_media::<TestProgressCallback>(
            "video-fid",
            MediaAccessOptions {
                cover_file_id: Some("cover-fid".to_string()),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("prepare media");

    let primary = media.primary.expect("primary handle");
    let cover = media.cover.expect("cover handle");
    assert_eq!(primary.file_id, "video-fid");
    assert_eq!(cover.file_id, "cover-fid");
    assert_eq!(media.cover_file_id.as_deref(), Some("cover-fid"));
    assert!(std::path::Path::new(&primary.local_path).exists());
    assert!(std::path::Path::new(&cover.local_path).exists());
    assert!(media.media_metadata_json.is_some());
    assert!(media.media_relation_json.is_some());
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_get_or_prepare_media_cover_only_does_not_download_primary_video() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let cover_path = manager.disk_cache_file_path("cover-fid");
    std::fs::write(&cover_path, b"cover").expect("write cover cache");
    let cover_record = FileManager::completed_cache_record(
        "cover-fid".to_string(),
        Some("cover-fid".to_string()),
        DEFAULT_HTTP_FILE_BUCKET.to_string(),
        "im".to_string(),
        None,
        Some("image/jpeg".to_string()),
        Some(format!("{:x}", md5::compute(b"cover"))),
        0,
        None,
        None,
        b"cover".len() as i64,
        cover_path.to_string_lossy().to_string(),
        "test_cover_cache".to_string(),
    );
    manager
        .upsert_disk_cache_index(&cover_record)
        .await
        .expect("upsert cover cache");

    let media = manager
        .get_or_prepare_media::<TestProgressCallback>(
            "video-fid",
            MediaAccessOptions {
                mode: MediaPrepareMode::CoverOnly,
                cover_file_id: Some("cover-fid".to_string()),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("prepare cover only");

    assert!(media.primary.is_none());
    assert_eq!(
        media.cover.as_ref().map(|handle| handle.file_id.as_str()),
        Some("cover-fid")
    );
    let calls = transport.method_calls();
    assert!(
        !calls.contains(&(ApiMethodId::ApiFileDownload as i32)),
        "CoverOnly should not download the primary video or already-cached cover"
    );
    assert!(
        manager
            .get_disk_cache_entry("video-fid")
            .await
            .expect("query video cache")
            .is_none(),
        "CoverOnly should not create a primary video cache entry"
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_get_or_prepare_media_primary_only_returns_playable_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let media = manager
        .get_or_prepare_media::<TestProgressCallback>(
            "video-fid",
            MediaAccessOptions {
                mode: MediaPrepareMode::PrimaryOnly,
                ..Default::default()
            },
            None,
        )
        .await
        .expect("prepare primary only");

    let primary = media.primary.expect("primary handle");
    assert_eq!(primary.file_id, "video-fid");
    assert!(media.cover.is_none());
    assert!(std::path::Path::new(&primary.local_path).exists());
    assert_eq!(
        std::fs::read(&primary.local_path).expect("read primary"),
        b"abc"
    );
    assert_eq!(
        transport
            .method_calls()
            .into_iter()
            .filter(|method_id| *method_id == ApiMethodId::ApiFileDownload as i32)
            .count(),
        1
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_get_or_prepare_media_metadata_only_does_not_download_primary_or_cover() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    manager
        .file_client
        .remember_file_metadata_hint(
            "video-fid",
            FileMetadataHint {
                media_metadata_json: Some(
                    serde_json::json!({
                        "duration_ms": 12000,
                        "width": 1920,
                        "height": 1080,
                        "video_codec": "h264"
                    })
                    .to_string(),
                ),
                media_relation_json: Some(
                    serde_json::json!({
                        "media_role": FileMediaRoleValue::FileMediaRoleOriginal as i32,
                        "relation_flags": 1,
                        "cover_file_id": "cover-fid"
                    })
                    .to_string(),
                ),
                ..Default::default()
            },
        )
        .await;

    let media = manager
        .get_or_prepare_media::<TestProgressCallback>(
            "video-fid",
            MediaAccessOptions {
                mode: MediaPrepareMode::MetadataOnly,
                ..Default::default()
            },
            None,
        )
        .await
        .expect("prepare metadata only");

    assert!(media.primary.is_none());
    assert!(media.cover.is_none());
    assert_eq!(media.cover_file_id.as_deref(), Some("cover-fid"));
    assert!(media.media_metadata_json.is_some());
    assert!(media.media_relation_json.is_some());
    assert!(
        !transport
            .method_calls()
            .contains(&(ApiMethodId::ApiFileDownload as i32)),
        "MetadataOnly must not download primary or cover payload"
    );
    assert!(
        manager
            .get_disk_cache_entry("video-fid")
            .await
            .expect("query video cache")
            .is_none(),
        "MetadataOnly must not create a primary cache entry"
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_get_or_prepare_media_cover_then_primary_and_full_prepare_both_resources() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    for mode in [MediaPrepareMode::CoverThenPrimary, MediaPrepareMode::Full] {
        manager
            .clear_cache()
            .await
            .expect("clear cache before media mode");
        let media = manager
            .get_or_prepare_media::<TestProgressCallback>(
                "video-fid",
                MediaAccessOptions {
                    mode,
                    cover_file_id: Some("cover-fid".to_string()),
                    ..Default::default()
                },
                None,
            )
            .await
            .expect("prepare full media");

        assert!(media.primary.is_some());
        assert!(media.cover.is_some());
        assert_eq!(media.cover_file_id.as_deref(), Some("cover-fid"));
        assert!(
            std::path::Path::new(&media.primary.as_ref().expect("primary").local_path).exists()
        );
        assert!(std::path::Path::new(&media.cover.as_ref().expect("cover").local_path).exists());
    }

    let download_count = transport
        .method_calls()
        .into_iter()
        .filter(|method_id| *method_id == ApiMethodId::ApiFileDownload as i32)
        .count();
    assert_eq!(
        download_count, 4,
        "CoverThenPrimary and Full should each prepare cover and primary"
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_requires_cover_success_before_video_has_cover() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mp4", Some("video/mp4"))
        .await
        .expect("prepare video");

    let err = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            "missing-cover",
            VideoUploadOptions::default(),
            None,
        )
        .await
        .expect_err("missing cover must stop before video upload");

    assert!(
        err.to_string().contains("cache file not found"),
        "unexpected error: {err}"
    );
    assert!(
        !transport
            .method_calls()
            .contains(&(ApiMethodId::ApiFileUpload as i32)),
        "video upload must not start when cover upload fails first"
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_encodes_cover_variant_params_in_file_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mp4", Some("video/mp4"))
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");

    let result = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions {
                cover: VideoCoverUploadOptions {
                    cover_time_ms: 1500,
                    cover_quality: 72,
                    cover_format: "jpg".to_string(),
                    cover_source: "uploaded".to_string(),
                },
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with cover");

    assert_eq!(result.cover.server_file_id, "fid-local");
    assert_eq!(result.video.server_file_id, "fid-local");
    let upload_payloads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
    assert_eq!(upload_payloads.len(), 2, "cover then video upload requests");

    let cover_req =
        FileUploadRequest::decode(upload_payloads[0].as_slice()).expect("cover request");
    let video_req =
        FileUploadRequest::decode(upload_payloads[1].as_slice()).expect("video request");

    let cover_media = crate::file_models::ParsedFileId::parse_v5_media(&cover_req.client_file_id)
        .expect("cover V5 media fields");
    assert_eq!(
        cover_media.media_role,
        FileMediaRoleValue::FileMediaRoleCover as u8
    );
    assert_eq!(
        cover_media.variant_type,
        FileVariantTypeValue::FileVariantTypeVideoCover as u8
    );
    assert_eq!(cover_media.variant_param_hash, result.variant_param_hash);

    let cover_relation = cover_req.media_relation.expect("cover relation");
    assert_eq!(
        cover_relation.media_role,
        FileMediaRoleValue::FileMediaRoleCover as i32
    );
    assert_eq!(cover_relation.variant_param_hash, result.variant_param_hash);
    assert_eq!(cover_relation.source_uuid, result.source_uuid);
    assert_eq!(
        cover_relation.cover_params_json.as_deref(),
        Some(result.cover_params_json.as_str())
    );

    let video_relation = video_req.media_relation.expect("video relation");
    assert_eq!(
        video_relation.media_role,
        FileMediaRoleValue::FileMediaRoleOriginal as i32
    );
    assert_eq!(video_relation.relation_flags, 1);
    assert_eq!(
        video_relation.cover_file_id.as_deref(),
        Some(result.cover.server_file_id.as_str())
    );
    assert_eq!(video_relation.source_uuid, result.source_uuid);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_prefers_sdk_ffmpeg_when_available() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"v"),
            "clip.mov",
            Some("video/quicktime"),
        )
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");
    let sdk_output = manager.disk_cache_dir.join("sdk-ffmpeg-output.mp4");
    std::fs::write(&sdk_output, b"s").expect("write sdk output");
    manager
        .set_test_sdk_ffmpeg_transcode_result(PlatformVideoTranscodeResult {
            engine: "sdk-ffmpeg-linked".to_string(),
            output_local_path: sdk_output.to_string_lossy().to_string(),
            result_json: Some(
                serde_json::json!({
                    "engine": "sdk-ffmpeg-linked",
                    "mock": true,
                })
                .to_string(),
            ),
        })
        .await;

    let platform = Arc::new(MockPlatformVideoTranscoder::new(
        "platform-native-light-compressor",
    ));
    manager
        .register_platform_video_transcoder(platform.clone())
        .await;

    let result = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions {
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::PreferSdkFfmpeg {
                        fallback_to_platform_native: true,
                    },
                    max_width: Some(1280),
                    max_height: Some(720),
                    target_bitrate: Some(1_200_000),
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with sdk ffmpeg transcode");

    let transcode = result.transcode.expect("transcode result");
    assert_eq!(transcode.engine, "sdk-ffmpeg-linked");
    assert_ne!(transcode.output_file_id, video.file_id);
    assert!(manager
        .get_disk_cache_entry(&transcode.output_file_id)
        .await
        .expect("query transcoded cache")
        .is_some());
    assert!(
        platform.calls().is_empty(),
        "platform fallback must not run"
    );

    let upload_payloads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
    assert_eq!(upload_payloads.len(), 2, "cover then video upload");
    let video_req =
        FileUploadRequest::decode(upload_payloads[1].as_slice()).expect("video request");
    assert_eq!(video_req.data, b"s");
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_forwards_transcode_skip_policy_and_final_metadata() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"v"),
            "clip.mov",
            Some("video/quicktime"),
        )
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");
    let sdk_output = manager.disk_cache_dir.join("sdk-ffmpeg-output-final.mp4");
    std::fs::write(&sdk_output, b"s").expect("write sdk output");
    manager
        .set_test_sdk_ffmpeg_transcode_result(PlatformVideoTranscodeResult {
            engine: "sdk-ffmpeg-linked".to_string(),
            output_local_path: sdk_output.to_string_lossy().to_string(),
            result_json: Some(
                serde_json::json!({
                    "engine": "sdk-ffmpeg-linked",
                    "skipped_reencode": true,
                    "skip_reason": "already_within_limits",
                    "width": 640,
                    "height": 360,
                    "video_codec": "h264"
                })
                .to_string(),
            ),
        })
        .await;

    let result = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions {
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::ForceSdkFfmpeg,
                    max_width: Some(640),
                    max_height: Some(360),
                    target_bitrate: Some(600_000),
                    keep_original_when_smaller: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with sdk ffmpeg transcode");

    let transcode = result.transcode.expect("transcode result");
    assert!(transcode.skipped_reencode);
    assert_eq!(
        transcode.skip_reason.as_deref(),
        Some("already_within_limits")
    );
    assert!(transcode.output_media_metadata_json.is_some());
    let metadata: serde_json::Value =
        serde_json::from_str(transcode.output_media_metadata_json.as_deref().unwrap())
            .expect("final metadata json");
    assert_eq!(metadata["width"], 640);
    assert_eq!(metadata["height"], 360);
    assert_eq!(result.video.local_file_id, video.file_id);
    assert_ne!(transcode.output_file_id, video.file_id);

    let upload_payloads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
    assert_eq!(upload_payloads.len(), 2, "cover then video upload");
    let video_req =
        FileUploadRequest::decode(upload_payloads[1].as_slice()).expect("video request");
    assert_eq!(
        video_req.data, b"v",
        "already_within_limits must upload the original cached video"
    );
    let video_metadata = video_req.media_metadata.expect("video media metadata");
    assert_eq!(video_metadata.width, Some(640));
    assert_eq!(video_metadata.height, Some(360));
    assert_eq!(video_metadata.video_codec.as_deref(), Some("h264"));

    let request_options = FileManager::video_transcode_media_task_options(&VideoTranscodeOptions {
        policy: VideoTranscodePolicy::ForceSdkFfmpeg,
        max_width: Some(640),
        max_height: Some(360),
        target_bitrate: Some(600_000),
        keep_original_when_smaller: true,
        ..Default::default()
    });
    assert_eq!(request_options["keep_original_when_smaller"], true);
}

/// The public upload path yields while reading VP9 and uploads its prepared cover first.
#[cfg(all(unix, feature = "im", feature = "ffmpeg-linked"))]
#[tokio::test]
async fn should_yield_and_upload_the_native_video_cover_before_the_video() {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;

    let fixture = include_bytes!("../../tests/fixtures/media/preview-vp9.webm");
    for (format, transcode) in [("jpg", false), ("png", true)] {
        let dir = tempdir().unwrap();
        let (file_client, transport) = make_protocol_file_client_with_mock(
            MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
                .with_multipart_threshold(1024 * 1024),
        )
        .await;
        let manager = FileManager::new_with_storage_options(
            file_client,
            Some(dir.path().join("sdk-data").to_str().unwrap().to_owned()),
            Some(crate::storage::StorageBackend::Rusqlite {
                path: ":memory:".into(),
            }),
        )
        .await
        .unwrap();
        let source = dir.path().join("upload-input.webm");
        let replacement = dir.path().join("complete-input.webm");
        std::fs::write(&replacement, fixture).unwrap();
        let fifo = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
        // SAFETY: The NUL-terminated path points into the test's temporary directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let source_id = "native-upload-input";
        manager
            .upsert_disk_cache_index(&MediaFileCacheRecord {
                file_id: source_id.to_owned(),
                local_path: source.to_str().unwrap().to_owned(),
                mime_type: Some("video/webm".to_owned()),
                file_size: fixture.len() as i64,
                ..Default::default()
            })
            .await
            .unwrap();

        let (opened, wait_for_reader) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let writer_path = source.clone();
        let writer = std::thread::spawn(move || {
            let mut pipe = std::fs::OpenOptions::new()
                .write(true)
                .open(&writer_path)
                .unwrap();
            opened.send(()).unwrap();
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            // Future readers use the complete file while FFmpeg holds the open pipe.
            std::fs::rename(replacement, writer_path).unwrap();
            pipe.write_all(fixture).unwrap();
        });
        let options = VideoUploadOptions {
            cover: VideoCoverUploadOptions {
                cover_format: format.to_owned(),
                cover_quality: 64,
                ..Default::default()
            },
            transcode: transcode.then(|| VideoTranscodeOptions {
                policy: VideoTranscodePolicy::ForceSdkFfmpeg,
                container: "webm".into(),
                video_codec: "copy".into(),
                audio_codec: "copy".into(),
                keep_original_when_smaller: false,
                ..Default::default()
            }),
            ..Default::default()
        };
        let cover_options = options.cover.clone();
        let mut upload = std::pin::pin!(manager
            .prepare_and_upload_video_extracting_cover::<TestProgressCallback>(
                source_id, options, None,
            ));
        tokio::select! {
            biased;
            completed = &mut upload => panic!("native upload preparation blocked the executor: {completed:?}"),
            ready = wait_for_reader => ready.unwrap(),
        }
        assert!(transport
            .payloads_for(ApiMethodId::ApiFileUpload as i32)
            .is_empty());
        assert!(
            release.send(()).is_ok(),
            "native upload preparation waited until the writer fallback"
        );
        let result = upload.await.unwrap();
        writer.join().unwrap();

        let uploads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
        assert_eq!(uploads.len(), 2);
        let cover = FileUploadRequest::decode(uploads[0].as_slice()).unwrap();
        let video = FileUploadRequest::decode(uploads[1].as_slice()).unwrap();
        let image = image::load_from_memory(&cover.data).unwrap();
        assert_eq!((image.width(), image.height()), (8, 8));
        assert_eq!(
            cover.media_relation.unwrap().media_role,
            FileMediaRoleValue::FileMediaRoleCover as i32
        );
        assert_eq!(
            video.media_relation.unwrap().cover_file_id.as_deref(),
            Some(result.cover.server_file_id.as_str())
        );
        let record = manager
            .get_disk_cache_entry(&result.cover.local_file_id)
            .await
            .unwrap()
            .unwrap();
        let mime = if format == "jpg" {
            "image/jpeg"
        } else {
            "image/png"
        };
        assert_eq!(record.mime_type.as_deref(), Some(mime));
        assert_eq!(std::fs::read(&record.local_path).unwrap(), cover.data);
        assert!(result
            .cover
            .local_file_id
            .starts_with(&result.video.local_file_id));
        let cached_cover = manager
            .extract_video_cover_to_cache(&result.video.local_file_id, &cover_options)
            .await
            .unwrap();
        assert_eq!(cached_cover, result.cover.local_file_id);
        let reused = manager
            .get_disk_cache_entry(&cached_cover)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            reused.server_file_id.as_deref(),
            Some(result.cover.server_file_id.as_str())
        );
        if transcode {
            let converted = result.transcode.unwrap();
            assert_eq!(result.video.local_file_id, converted.output_file_id);
            assert_eq!(
                std::fs::read(converted.output_local_path).unwrap(),
                video.data
            );
        } else {
            assert!(result.transcode.is_none());
            assert_eq!(video.data.as_slice(), fixture);
        }
    }
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_extracts_cover_from_final_upload_video() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mov", Some("video/mp4"))
        .await
        .expect("prepare video");
    let sdk_output = manager.disk_cache_dir.join("sdk-ffmpeg-final-video.mp4");
    std::fs::write(&sdk_output, b"transcoded-video").expect("write sdk output");
    manager
        .set_test_sdk_ffmpeg_transcode_result(PlatformVideoTranscodeResult {
            engine: "sdk-ffmpeg-linked".to_string(),
            output_local_path: sdk_output.to_string_lossy().to_string(),
            result_json: Some(
                serde_json::json!({
                    "engine": "sdk-ffmpeg-linked",
                    "width": 320,
                    "height": 180,
                    "video_codec": "h264",
                    "container": "mp4"
                })
                .to_string(),
            ),
        })
        .await;

    let test_cover_png = manager.disk_cache_dir.join("fixture-cover.png");
    {
        use image::ImageEncoder as _;
        let rgba = vec![0xCC; 4 * 4 * 4];
        let mut encoded = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
        encoder
            .write_image(&rgba, 4, 4, image::ColorType::Rgba8.into())
            .expect("encode cover png");
        std::fs::write(&test_cover_png, encoded).expect("write cover png");
    }
    manager
        .set_test_video_cover_extract_result(test_cover_png.to_string_lossy().to_string())
        .await;

    let result = manager
        .prepare_and_upload_video_extracting_cover::<TestProgressCallback>(
            &video.file_id,
            VideoUploadOptions {
                cover: VideoCoverUploadOptions {
                    cover_time_ms: 500,
                    cover_quality: 64,
                    cover_format: "jpg".to_string(),
                    cover_source: "sdk_final_video".to_string(),
                },
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::ForceSdkFfmpeg,
                    max_width: Some(320),
                    max_height: Some(180),
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with extracted cover");

    let transcode = result.transcode.expect("transcode result");
    assert_eq!(transcode.engine, "sdk-ffmpeg-linked");
    assert_eq!(result.video.local_file_id, transcode.output_file_id);
    assert!(
        result
            .cover
            .local_file_id
            .contains("__video_cover_500_q64_jpg"),
        "cover should be derived from final upload video id: {}",
        result.cover.local_file_id
    );

    let cover_entry = manager
        .get_disk_cache_entry(&result.cover.local_file_id)
        .await
        .expect("query extracted cover")
        .expect("extracted cover entry");
    assert_eq!(cover_entry.source, "derived_video_cover");
    assert_eq!(cover_entry.mime_type.as_deref(), Some("image/jpeg"));
    assert!(
        std::path::Path::new(&cover_entry.local_path).exists(),
        "extracted cover must exist in SDK cache"
    );

    let upload_payloads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
    assert_eq!(upload_payloads.len(), 2, "cover then video upload");
    let cover_req =
        FileUploadRequest::decode(upload_payloads[0].as_slice()).expect("cover request");
    assert_eq!(
        cover_req.media_relation.expect("cover relation").media_role,
        2
    );
    assert!(cover_req.data.starts_with(&[0xFF, 0xD8, 0xFF]));

    let video_req =
        FileUploadRequest::decode(upload_payloads[1].as_slice()).expect("video request");
    assert_eq!(video_req.data, b"transcoded-video");
    assert_eq!(
        video_req
            .media_relation
            .expect("video relation")
            .cover_file_id
            .as_deref(),
        Some(result.cover.server_file_id.as_str())
    );
    assert_eq!(
        video_req.media_metadata.expect("video metadata").width,
        Some(320)
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_extracting_cover_uses_platform_media_processor() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_multipart_threshold(1024 * 1024),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"original-video"),
            "clip.mov",
            Some("video/quicktime"),
        )
        .await
        .expect("prepare video");
    let processor = Arc::new(MockPlatformMediaProcessor::new(
        "platform-native-light-compressor",
    ));
    manager
        .register_platform_media_processor(processor.clone())
        .await;

    let result = manager
        .prepare_and_upload_video_extracting_cover::<TestProgressCallback>(
            &video.file_id,
            VideoUploadOptions {
                cover: VideoCoverUploadOptions {
                    cover_time_ms: 700,
                    cover_quality: 72,
                    cover_format: "jpg".to_string(),
                    cover_source: "platform_native".to_string(),
                },
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::ForcePlatformNative,
                    resolution_preset: Some("720p".to_string()),
                    quality: Some("medium".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with native processor");

    let calls = processor.calls();
    assert_eq!(calls.len(), 1, "native media processor must run once");
    assert_eq!(calls[0].input_file_id, video.file_id);
    assert_eq!(
        calls[0].transcode_options.resolution_preset.as_deref(),
        Some("720p")
    );
    assert_eq!(calls[0].cover_options.cover_quality, 72);
    assert_eq!(calls[0].cover_options.cover_format, "jpg");

    let transcode = result.transcode.expect("native transcode result");
    assert_eq!(transcode.engine, "platform-native-light-compressor");
    assert_ne!(result.video.local_file_id, video.file_id);
    assert!(
        result
            .cover
            .local_file_id
            .contains("__platform_native_cover_700_q72_jpg"),
        "cover id should encode native cover params: {}",
        result.cover.local_file_id
    );

    let upload_payloads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
    assert_eq!(upload_payloads.len(), 2, "cover then video upload");
    let cover_req =
        FileUploadRequest::decode(upload_payloads[0].as_slice()).expect("cover request");
    assert!(cover_req.data.starts_with(&[0xFF, 0xD8, 0xFF]));
    let video_req =
        FileUploadRequest::decode(upload_payloads[1].as_slice()).expect("video request");
    assert_eq!(video_req.data, b"native-processed-video");
    assert_eq!(
        video_req.media_metadata.expect("video metadata").width,
        Some(640)
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_extracting_cover_requires_platform_media_processor_when_forced(
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mov", Some("video/mp4"))
        .await
        .expect("prepare video");

    let err = manager
        .prepare_and_upload_video_extracting_cover::<TestProgressCallback>(
            &video.file_id,
            VideoUploadOptions {
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::ForcePlatformNative,
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect_err("forced native media processor should be required");

    assert!(
        err.to_string()
            .contains("platform_media_processor_not_registered"),
        "unexpected error: {err}"
    );
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_requests_platform_native_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mp4", Some("video/mp4"))
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");

    let platform = Arc::new(MockPlatformVideoTranscoder::new(
        "platform-native-light-compressor",
    ));
    manager
        .register_platform_video_transcoder(platform.clone())
        .await;

    let result = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions {
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::PreferSdkFfmpeg {
                        fallback_to_platform_native: true,
                    },
                    max_width: Some(960),
                    max_height: Some(540),
                    target_bitrate: Some(800_000),
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with platform fallback");

    let calls = platform.calls();
    assert_eq!(calls.len(), 1, "platform bridge must run once");
    assert_eq!(calls[0].input_file_id, video.file_id);
    assert_eq!(calls[0].options.max_width, Some(960));
    assert_eq!(calls[0].options.target_bitrate, Some(800_000));

    let transcode = result.transcode.expect("transcode result");
    assert_eq!(transcode.engine, "platform-native-light-compressor");
    assert_ne!(transcode.output_file_id, video.file_id);
    let imported = manager
        .get_disk_cache_entry(&transcode.output_file_id)
        .await
        .expect("query platform output cache")
        .expect("platform output imported");
    assert_eq!(imported.source, "local_media_import");
    assert!(std::path::Path::new(&imported.local_path).exists());

    let upload_payloads = transport.payloads_for(ApiMethodId::ApiFileUpload as i32);
    assert_eq!(upload_payloads.len(), 2, "cover then video upload");
    let video_req =
        FileUploadRequest::decode(upload_payloads[1].as_slice()).expect("video request");
    assert_eq!(video_req.data, b"v");
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_forwards_native_quality_and_resolution_options() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(
            Bytes::from_static(b"v"),
            "clip.mov",
            Some("video/quicktime"),
        )
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");
    let platform = Arc::new(MockPlatformVideoTranscoder::new(
        "platform-native-light-compressor",
    ));
    manager
        .register_platform_video_transcoder(platform.clone())
        .await;

    manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions {
                transcode: Some(VideoTranscodeOptions {
                    policy: VideoTranscodePolicy::ForcePlatformNative,
                    resolution_preset: Some("480p".to_string()),
                    quality: Some("low".to_string()),
                    target_bitrate: Some(1_200_000),
                    audio_codec: "none".to_string(),
                    disable_audio: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
        .await
        .expect("upload video with forced platform native transcode");

    let calls = platform.calls();
    assert_eq!(calls.len(), 1, "platform native bridge must run once");
    assert_eq!(calls[0].options.resolution_preset.as_deref(), Some("480p"));
    assert_eq!(calls[0].options.quality.as_deref(), Some("low"));
    assert_eq!(calls[0].options.target_bitrate, Some(1_200_000));
    assert_eq!(calls[0].options.audio_codec, "none");
    assert!(calls[0].options.disable_audio);
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_reports_composite_progress_phases() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, _transport) =
        make_protocol_file_client(FileStorageModeValue::FileStorageModeLocal as i32).await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mp4", Some("video/mp4"))
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");
    let progress = TestProgressCallback::new();

    let result = manager
        .prepare_and_upload_video_with_cover(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions::default(),
            Some(progress.clone()),
        )
        .await
        .expect("upload video with progress");

    let phases: Vec<&str> = result
        .progress
        .iter()
        .map(|event| event.phase.as_str())
        .collect();
    assert_eq!(
        phases,
        vec![
            "prepare",
            "probe",
            "transcode",
            "extract_cover",
            "upload_cover",
            "upload_video",
            "bind_relation"
        ]
    );
    assert!(result
        .progress
        .iter()
        .all(|event| event.status == VideoProcessingStatus::Completed));
    assert!(progress.events().contains(&(7, 7)));
}

#[cfg(feature = "im")]
#[tokio::test]
async fn test_prepare_and_upload_video_retry_reuses_completed_cover_upload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let (file_client, transport) = make_protocol_file_client_with_mock(
        MockFileTransport::new(FileStorageModeValue::FileStorageModeLocal as i32)
            .with_file_upload_failure(2),
    )
    .await;
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    let video = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"v"), "clip.mp4", Some("video/mp4"))
        .await
        .expect("prepare video");
    let cover = manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"c"), "cover.jpg", Some("image/jpeg"))
        .await
        .expect("prepare cover");

    let first = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions::default(),
            None,
        )
        .await
        .expect_err("injected video upload failure");
    assert!(
        first.to_string().contains("injected file upload failure"),
        "unexpected first error: {first}"
    );
    assert_eq!(
        transport
            .payloads_for(ApiMethodId::ApiFileUpload as i32)
            .len(),
        2,
        "first attempt uploads cover then fails video"
    );
    let cover_after_first = manager
        .get_disk_cache_entry(&cover.file_id)
        .await
        .expect("query cover")
        .expect("cover cache exists");
    assert_eq!(
        cover_after_first.server_file_id.as_deref(),
        Some("fid-local")
    );

    let result = manager
        .prepare_and_upload_video_with_cover::<TestProgressCallback>(
            &video.file_id,
            &cover.file_id,
            VideoUploadOptions::default(),
            None,
        )
        .await
        .expect("retry uploads only video");
    assert_eq!(result.cover.server_file_id, "fid-local");
    assert_eq!(
        transport
            .payloads_for(ApiMethodId::ApiFileUpload as i32)
            .len(),
        3,
        "retry must reuse completed cover upload and send only video"
    );
}

#[tokio::test]
async fn test_file_manager_memory_backend_disables_disk_cache() {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");

    let manager = FileManager::new_with_storage_options(
        file_client,
        None,
        Some(crate::storage::StorageBackend::Memory),
    )
    .await
    .expect("file manager");

    assert!(!manager.disk_cache_enabled);
    assert_eq!(manager.cache_index_backend, NativeCacheIndexBackend::Memory);
}

/// A blocked SQLite cache index must yield on the current-thread executor.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_yield_while_file_cache_index_is_locked() {
    // given
    let root = tempfile::tempdir().unwrap();
    let endpoint = "http://127.0.0.1:1".to_owned();
    let auth = AuthManager::new(endpoint.clone()).await.unwrap();
    let client = FileClient::new(endpoint, auth).await.unwrap();
    let manager = FileManager::new_with_storage_options(
        client,
        Some(root.path().join("sdk-data").to_string_lossy().into_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".into(),
        }),
    )
    .await
    .unwrap();
    manager
        .prepare_local_file_from_bytes(Bytes::from_static(b"persisted"), "cache.bin", None)
        .await
        .unwrap();
    let holder = rusqlite::Connection::open(&manager.disk_cache_db_path).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
        holder.execute_batch("ROLLBACK").unwrap();
    });

    // when
    let mut stats = std::pin::pin!(manager.get_cache_stats_report());
    tokio::select! {
        biased;
        result = &mut stats => panic!("cache stats finished before the executor could release SQLite: {result:?}"),
        _ = tokio::task::yield_now() => release.send(()).unwrap(),
    }

    // then
    let report = stats.await.unwrap();
    holder.join().unwrap();
    assert_eq!(report.total_files, 1);
    assert_eq!(report.total_size_bytes, 9);
}

#[tokio::test]
async fn test_file_manager_rusqlite_backend_uses_sqlite_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");

    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");

    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("file manager");

    assert!(manager.disk_cache_enabled);
    assert_eq!(
        manager.cache_index_backend,
        NativeCacheIndexBackend::Rusqlite
    );
    assert!(manager
        .disk_cache_db_path
        .ends_with("file_cache_index.sqlite"));
}

#[tokio::test]
async fn test_file_manager_redb_backend_uses_redb_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");

    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");

    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Redb {
            path: storage_root.join("sdk.redb").to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("file manager");

    assert!(manager.disk_cache_enabled);
    assert_eq!(manager.cache_index_backend, NativeCacheIndexBackend::Redb);
    assert!(manager
        .disk_cache_redb_path
        .ends_with("file_cache_index.redb"));
}

#[tokio::test]
async fn test_file_manager_disk_cache_paths_are_global() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");

    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");

    let manager = FileManager::new_with_storage_options_and_app_id(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
        1001,
    )
    .await
    .expect("file manager");

    assert!(manager.disk_cache_dir.ends_with("file_cache"));
    assert!(manager
        .disk_cache_db_path
        .to_string_lossy()
        .contains("file_cache/file_cache_index.sqlite"));
}

#[tokio::test]
async fn test_sqlite_disk_cache_index_uses_global_file_id_scope() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");

    let auth_a = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth a");
    let file_client_a = FileClient::new("https://api.example.com".to_string(), auth_a)
        .await
        .expect("file client a");
    let manager_a = FileManager::new_with_storage_options_and_app_id(
        file_client_a,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
        1001,
    )
    .await
    .expect("manager a");

    let auth_b = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth b");
    let file_client_b = FileClient::new("https://api.example.com".to_string(), auth_b)
        .await
        .expect("file client b");
    let manager_b = FileManager::new_with_storage_options_and_app_id(
        file_client_b,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
        2002,
    )
    .await
    .expect("manager b");

    let now = chrono::Utc::now().timestamp();
    let record_a = MediaFileCacheRecord {
        file_id: "same-file-id".to_string(),
        server_file_id: Some("same-file-id".to_string()),
        bucket: "default".to_string(),
        domain: "im".to_string(),
        scene_key: Some("dialog:1001".to_string()),
        mime_type: Some("application/octet-stream".to_string()),
        md5: Some("md5-a".to_string()),
        encrypt_type: 0,
        encryption_key: None,
        content_type: Some(0),
        file_size: 4,
        local_path: "/tmp/a.bin".to_string(),
        status: "completed".to_string(),
        source: "download".to_string(),
        created_at: now,
        updated_at: now,
        last_accessed_at: now,
        ..MediaFileCacheRecord::default()
    };
    manager_a
        .upsert_disk_cache_index(&record_a)
        .await
        .expect("upsert app a");

    let loaded_a = manager_a
        .get_disk_cache_entry("same-file-id")
        .await
        .expect("query app a")
        .expect("entry app a");
    assert_eq!(loaded_a.local_path, "/tmp/a.bin");

    let loaded_b_before = manager_b
        .get_disk_cache_entry("same-file-id")
        .await
        .expect("query app b before insert")
        .expect("entry visible globally");
    assert_eq!(loaded_b_before.local_path, "/tmp/a.bin");

    let mut record_b = record_a.clone();
    record_b.md5 = Some("md5-b".to_string());
    record_b.local_path = "/tmp/b.bin".to_string();
    manager_b
        .upsert_disk_cache_index(&record_b)
        .await
        .expect("upsert app b");

    let loaded_b = manager_b
        .get_disk_cache_entry("same-file-id")
        .await
        .expect("query app b")
        .expect("entry app b");
    assert_eq!(loaded_b.local_path, "/tmp/b.bin");
    assert_eq!(loaded_b.md5.as_deref(), Some("md5-b"));

    let loaded_a_after = manager_a
        .get_disk_cache_entry("same-file-id")
        .await
        .expect("query app a after")
        .expect("entry app a after");
    assert_eq!(loaded_a_after.md5.as_deref(), Some("md5-b"));
    assert_eq!(loaded_a_after.local_path, "/tmp/b.bin");
}

#[tokio::test]
async fn test_cache_stats_report_groups_by_domain_and_scene() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "fid-1".to_string(),
            server_file_id: Some("fid-1".to_string()),
            bucket: "public".to_string(),
            domain: "im".to_string(),
            scene_key: Some("dialog:1".to_string()),
            mime_type: Some("image/png".to_string()),
            md5: None,
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(1),
            file_size: 100,
            local_path: "/tmp/fid-1.bin".to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert 1");
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "fid-2".to_string(),
            server_file_id: Some("fid-2".to_string()),
            bucket: "public".to_string(),
            domain: "feed".to_string(),
            scene_key: Some("post:42".to_string()),
            mime_type: Some("video/mp4".to_string()),
            md5: None,
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(2),
            file_size: 200,
            local_path: "/tmp/fid-2.bin".to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert 2");

    let report = manager
        .get_cache_stats_report()
        .await
        .expect("stats report");
    assert_eq!(report.total_files, 2);
    assert_eq!(report.total_size_bytes, 300);
    assert_eq!(report.by_domain.get("im").map(|s| s.file_count), Some(1));
    assert_eq!(report.by_domain.get("feed").map(|s| s.file_count), Some(1));
    assert_eq!(
        report.by_scene.get("dialog:1").map(|s| s.total_size_bytes),
        Some(100)
    );
}

#[tokio::test]
async fn test_cleanup_policy_least_active_scene_prefers_sparse_scene() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let now = chrono::Utc::now().timestamp();
    for (idx, scene, size) in [
        (1, "dialog:a", 100_i64),
        (2, "dialog:a", 100_i64),
        (3, "dialog:b", 100_i64),
    ] {
        let path = storage_root
            .join("file_cache")
            .join(format!("scene-{}.bin", idx));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(&path, vec![idx as u8; size as usize]).expect("write payload");
        manager
            .upsert_disk_cache_index(&MediaFileCacheRecord {
                file_id: format!("scene-fid-{}", idx),
                server_file_id: Some(format!("scene-fid-{}", idx)),
                bucket: "public".to_string(),
                domain: "im".to_string(),
                scene_key: Some(scene.to_string()),
                mime_type: Some("application/octet-stream".to_string()),
                md5: None,
                encrypt_type: 0,
                encryption_key: None,
                content_type: Some(0),
                file_size: size,
                local_path: path.to_string_lossy().to_string(),
                status: "completed".to_string(),
                source: "download".to_string(),
                created_at: now,
                updated_at: now,
                last_accessed_at: now,
                ..MediaFileCacheRecord::default()
            })
            .await
            .expect("upsert");
    }

    manager
        .set_cache_cleanup_policy(FileCacheCleanupPolicy {
            max_size_bytes: 250,
            target_size_bytes: 200,
            strategy: FileCacheCleanupStrategy::LeastActiveScene,
            keep_recent_files: 0,
        })
        .await;
    let deleted = manager
        .enforce_cache_cleanup_policy()
        .await
        .expect("cleanup");
    assert_eq!(deleted, 1);

    // "dialog:b" has fewer files and should be evicted first.
    let removed = manager
        .get_disk_cache_entry("scene-fid-3")
        .await
        .expect("lookup")
        .is_none();
    assert!(removed);
}

#[tokio::test]
async fn test_cleanup_policy_removes_variant_family_when_source_is_evicted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let cache_dir = storage_root.join("file_cache");
    std::fs::create_dir_all(&cache_dir).expect("create cache dir");
    let source_path = cache_dir.join("family-source.bin");
    let variant_path = cache_dir.join("family-source-crop.png");
    std::fs::write(&source_path, vec![1_u8; 180]).expect("write source");
    std::fs::write(&variant_path, vec![2_u8; 80]).expect("write variant");

    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "family-source".to_string(),
            server_file_id: Some("family-source".to_string()),
            bucket: "public".to_string(),
            domain: "im".to_string(),
            scene_key: Some("dialog:family".to_string()),
            mime_type: Some("application/octet-stream".to_string()),
            md5: None,
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(0),
            file_size: 180,
            local_path: source_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now - 20,
            updated_at: now - 20,
            last_accessed_at: now - 20,
            source_file_id: Some("family-source".to_string()),
            variant_key: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            variant_kind: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
            cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert source");
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "family-source__variant_center_crop_4x4_png".to_string(),
            server_file_id: None,
            bucket: "public".to_string(),
            domain: "derived_image".to_string(),
            scene_key: Some("dialog:family".to_string()),
            mime_type: Some("image/png".to_string()),
            md5: None,
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(1),
            file_size: 80,
            local_path: variant_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "derived_crop".to_string(),
            created_at: now - 10,
            updated_at: now - 10,
            last_accessed_at: now - 10,
            source_file_id: Some("family-source".to_string()),
            variant_key: "center_crop:4x4:png".to_string(),
            variant_kind: "center_crop".to_string(),
            variant_width: Some(4),
            variant_height: Some(4),
            format: Some("png".to_string()),
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
            cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert variant");

    manager
        .set_cache_cleanup_policy(FileCacheCleanupPolicy {
            max_size_bytes: 250,
            target_size_bytes: 100,
            strategy: FileCacheCleanupStrategy::OldestFirst,
            keep_recent_files: 0,
        })
        .await;

    let deleted = manager
        .enforce_cache_cleanup_policy()
        .await
        .expect("cleanup");
    assert_eq!(deleted, 2);
    assert!(manager
        .get_disk_cache_entry("family-source")
        .await
        .expect("source lookup")
        .is_none());
    assert!(manager
        .get_disk_cache_entry("family-source__variant_center_crop_4x4_png")
        .await
        .expect("variant lookup")
        .is_none());
    assert!(!source_path.exists());
    assert!(!variant_path.exists());
}

#[tokio::test]
async fn test_file_send_records_can_be_queried_and_removed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let record = manager
        .record_file_send(
            "file-send-record-source",
            "user:42",
            Some("caption"),
            Some("msg-1"),
            Some("upload-task-1"),
        )
        .await
        .expect("record file send");

    let by_file = manager
        .list_file_send_records(Some("file-send-record-source"), None)
        .await
        .expect("list by file");
    assert_eq!(by_file.len(), 1);
    assert_eq!(by_file[0].record_id, record.record_id);
    assert_eq!(by_file[0].message_id.as_deref(), Some("msg-1"));
    assert_eq!(by_file[0].status, "sent");

    manager
        .remove_file_send_record(&record.record_id)
        .await
        .expect("remove send record");
    let after_remove = manager
        .list_file_send_records(Some("file-send-record-source"), None)
        .await
        .expect("list after remove");
    assert!(after_remove.is_empty());
}

#[tokio::test]
async fn test_remove_cached_file_family_removes_file_send_records() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let cache_dir = storage_root.join("file_cache");
    std::fs::create_dir_all(&cache_dir).expect("create cache dir");
    let source_path = cache_dir.join("send-family-source.bin");
    std::fs::write(&source_path, vec![1_u8; 16]).expect("write source");
    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "send-family-source".to_string(),
            server_file_id: Some("send-family-source".to_string()),
            bucket: "public".to_string(),
            domain: "im".to_string(),
            mime_type: Some("application/octet-stream".to_string()),
            file_size: 16,
            local_path: source_path.to_string_lossy().to_string(),
            status: FILE_CACHE_STATE_COMPLETED.to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            source_file_id: Some("send-family-source".to_string()),
            variant_key: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            variant_kind: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
            cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert source");
    manager
        .record_file_send("send-family-source", "user:42", None, Some("msg-1"), None)
        .await
        .expect("record file send");

    manager
        .remove_cached_file_family("send-family-source")
        .await
        .expect("remove family");

    assert!(manager
        .list_file_send_records(Some("send-family-source"), None)
        .await
        .expect("list after family removal")
        .is_empty());
    assert!(!source_path.exists());
}

#[tokio::test]
async fn test_reconcile_cache_index_removes_missing_index_and_orphan_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let cache_dir = storage_root.join("file_cache");
    std::fs::create_dir_all(&cache_dir).expect("create cache dir");
    let missing_path = cache_dir.join("missing.bin");
    let indexed_path = cache_dir.join("indexed.bin");
    let orphan_path = cache_dir.join("orphan.bin");
    let part_path = cache_dir.join("download.part");
    let resume_path = cache_dir.join("download.resume.json");
    let redb_sidecar_path = cache_dir.join("file_cache_index.redb.lock");
    std::fs::write(&indexed_path, vec![1_u8; 8]).expect("write indexed");
    std::fs::write(&orphan_path, vec![2_u8; 11]).expect("write orphan");
    std::fs::write(&part_path, vec![3_u8; 5]).expect("write part");
    std::fs::write(&resume_path, b"{}").expect("write resume");
    std::fs::write(&redb_sidecar_path, b"lock").expect("write redb sidecar");

    let now = chrono::Utc::now().timestamp();
    for (file_id, path, size) in [
        ("missing-index", missing_path.clone(), 13_i64),
        ("indexed-file", indexed_path.clone(), 8_i64),
    ] {
        manager
            .upsert_disk_cache_index(&MediaFileCacheRecord {
                file_id: file_id.to_string(),
                server_file_id: Some(file_id.to_string()),
                bucket: "public".to_string(),
                domain: "im".to_string(),
                mime_type: Some("application/octet-stream".to_string()),
                file_size: size,
                local_path: path.to_string_lossy().to_string(),
                status: FILE_CACHE_STATE_COMPLETED.to_string(),
                source: "download".to_string(),
                created_at: now,
                updated_at: now,
                last_accessed_at: now,
                cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
                cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
                ..MediaFileCacheRecord::default()
            })
            .await
            .expect("upsert");
    }

    let report = manager.reconcile_cache_index().await.expect("reconcile");

    assert_eq!(report.removed_missing_index_entries, 1);
    assert_eq!(report.removed_orphan_files, 1);
    assert_eq!(report.removed_orphan_bytes, 11);
    assert!(manager
        .get_disk_cache_entry("missing-index")
        .await
        .expect("missing lookup")
        .is_none());
    assert!(manager
        .get_disk_cache_entry("indexed-file")
        .await
        .expect("indexed lookup")
        .is_some());
    assert!(indexed_path.exists());
    assert!(!orphan_path.exists());
    assert!(part_path.exists());
    assert!(resume_path.exists());
    assert!(redb_sidecar_path.exists());
}

/// Cropping must let the executor release a delayed source read before publishing the derived image.
#[cfg(unix)]
#[tokio::test]
async fn should_yield_while_reading_the_native_image_source() {
    use image::ImageEncoder as _;
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;

    let dir = tempdir().unwrap();
    let root = dir.path().join("sdk-data");
    let base = "https://api.example.com".to_string();
    let auth = AuthManager::new(base.clone()).await.unwrap();
    let file_client = FileClient::new(base, auth).await.unwrap();
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(root.to_str().unwrap().to_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".into(),
        }),
    )
    .await
    .unwrap();
    let source = dir.path().join("delayed-image.png");
    let fifo = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
    // SAFETY: The C string is NUL-terminated and points into the test's temporary directory.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "delayed-source".into(),
            local_path: source.to_str().unwrap().to_owned(),
            mime_type: Some("image/png".into()),
            ..MediaFileCacheRecord::default()
        })
        .await
        .unwrap();
    let mut encoded = Vec::new();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(&[255; 4 * 4 * 4], 4, 4, image::ColorType::Rgba8.into())
        .unwrap();
    let (started, reader_open) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .open(source)
            .unwrap();
        started.send(()).unwrap();
        let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
        writer.write_all(&encoded).unwrap();
    });

    let mut crop = std::pin::pin!(manager.crop_cached_image("delayed-source", 2, 3));
    tokio::select! {
        biased;
        completed = &mut crop => panic!("image crop waited for the read on the async executor: {completed:?}"),
        ready = reader_open => ready.unwrap(),
    }
    assert!(
        release.send(()).is_ok(),
        "image crop blocked the async executor until the fallback released the read"
    );
    let output = crop.await.unwrap();
    writer.join().unwrap();
    let cropped = image::open(&output).unwrap();
    assert_eq!((cropped.width(), cropped.height()), (2, 3));
    let derived = manager
        .get_disk_cache_entry("delayed-source__crop_2x3")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(derived.local_path, output);
    assert_eq!(derived.mime_type.as_deref(), Some("image/png"));
}

#[tokio::test]
async fn test_crop_cached_image_persists_derived_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let src_file_id = "crop-src-1";
    let src_path = storage_root.join("file_cache").join("crop-src-1.png");
    if let Some(parent) = src_path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }

    let width = 8_u32;
    let height = 6_u32;
    let mut rgba = vec![0_u8; (width * height * 4) as usize];
    for px in rgba.chunks_mut(4) {
        px[0] = 0x11;
        px[1] = 0x22;
        px[2] = 0x33;
        px[3] = 0xFF;
    }
    let mut encoded = Vec::new();
    {
        use image::ImageEncoder as _;
        let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
        encoder
            .write_image(&rgba, width, height, image::ColorType::Rgba8.into())
            .expect("encode src png");
    }
    std::fs::write(&src_path, &encoded).expect("write src png");

    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: src_file_id.to_string(),
            server_file_id: Some(src_file_id.to_string()),
            bucket: "public".to_string(),
            domain: "im".to_string(),
            scene_key: Some("dialog:crop".to_string()),
            mime_type: Some("image/png".to_string()),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(1),
            file_size: encoded.len() as i64,
            local_path: src_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert source");

    let out = manager
        .crop_cached_image(src_file_id, 4, 4)
        .await
        .expect("crop image");
    assert!(std::path::Path::new(&out).exists());

    let derived_id = format!("{}__crop_{}x{}", src_file_id, 4, 4);
    let entry = manager
        .get_disk_cache_entry(&derived_id)
        .await
        .expect("query derived")
        .expect("derived entry exists");
    assert_eq!(entry.domain, "derived_image");
    assert_eq!(entry.source, "derived_crop");
    assert_eq!(entry.mime_type.as_deref(), Some("image/png"));
}

#[tokio::test]
async fn test_compress_cached_image_persists_derived_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let src_file_id = "compress-src-1";
    let src_path = storage_root.join("file_cache").join("compress-src-1.jpg");
    if let Some(parent) = src_path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }

    let width = 12_u32;
    let height = 8_u32;
    let mut rgb = vec![0_u8; (width * height * 3) as usize];
    for (idx, px) in rgb.chunks_mut(3).enumerate() {
        px[0] = ((idx % 255) as u8).saturating_add(1);
        px[1] = 0x55;
        px[2] = 0xAA;
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 95);
        encoder
            .encode(&rgb, width, height, image::ColorType::Rgb8.into())
            .expect("encode src jpeg");
    }
    std::fs::write(&src_path, &encoded).expect("write src jpeg");

    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: src_file_id.to_string(),
            server_file_id: Some(src_file_id.to_string()),
            bucket: "public".to_string(),
            domain: "im".to_string(),
            scene_key: Some("dialog:compress".to_string()),
            mime_type: Some("image/jpeg".to_string()),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(1),
            file_size: encoded.len() as i64,
            local_path: src_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert source");

    let out = manager
        .compress_cached_image(src_file_id, 40)
        .await
        .expect("compress image");
    assert!(std::path::Path::new(&out).exists());

    let derived_id = format!("{}__compress_q{}", src_file_id, 40);
    let entry = manager
        .get_disk_cache_entry(&derived_id)
        .await
        .expect("query derived")
        .expect("derived entry exists");
    assert_eq!(entry.domain, "derived_image");
    assert_eq!(entry.source, "derived_compress");
    assert_eq!(entry.mime_type.as_deref(), Some("image/jpeg"));
}

/// Cached PNG and RGBA manifests remain readable while the executor schedules other work.
#[cfg(unix)]
#[tokio::test]
async fn should_yield_while_reading_cached_webm_manifests() {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;

    let dir = tempdir().unwrap();
    let base = "https://api.example.com".to_string();
    let auth = AuthManager::new(base.clone()).await.unwrap();
    let manager = FileManager::new_with_storage_options(
        FileClient::new(base, auth).await.unwrap(),
        Some(dir.path().join("sdk-data").to_str().unwrap().to_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".into(),
        }),
    )
    .await
    .unwrap();
    let source = dir.path().join("cached.webm");
    std::fs::write(&source, b"cached source marker").unwrap();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: "webm-cache".into(),
            local_path: source.to_str().unwrap().to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();

    for (rgba, suffix) in [
        (false, "webm_frame_sequence"),
        (true, "webm_rgba_frame_sequence"),
    ] {
        let derived_id = format!("webm-cache__{suffix}");
        let sequence_dir = manager.disk_cache_dir.join(&derived_id);
        std::fs::create_dir_all(&sequence_dir).unwrap();
        let manifest = sequence_dir.join("manifest.json");
        let fifo = std::ffi::CString::new(manifest.as_os_str().as_bytes()).unwrap();
        // SAFETY: The path is NUL-terminated and refers to a file in the temporary test directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let expected = serde_json::json!({"file_id": derived_id, "frames": []}).to_string();
        let payload = expected.clone();
        let (started, reader_open) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let mut pipe = std::fs::OpenOptions::new()
                .write(true)
                .open(manifest)
                .unwrap();
            started.send(()).unwrap();
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            pipe.write_all(payload.as_bytes()).unwrap();
        });
        let mut read = std::pin::pin!(async {
            if rgba {
                manager
                    .decode_cached_webm_rgba_frame_sequence_json("webm-cache", 4, 33)
                    .await
            } else {
                manager
                    .decode_cached_webm_frame_sequence_json("webm-cache", 4, 33)
                    .await
            }
        });
        tokio::select! {
            biased;
            completed = &mut read => panic!("{suffix} blocked the async executor while waiting for its manifest: {completed:?}"),
            ready = reader_open => ready.unwrap(),
        }
        assert!(
            release.send(()).is_ok(),
            "{suffix} kept the executor waiting until the writer fallback"
        );
        assert_eq!(read.await.unwrap(), expected);
        writer.join().unwrap();
    }
}

/// Native preview work leaves the executor free while awaiting real VP9 bytes.
#[cfg(all(unix, feature = "ffmpeg-linked"))]
#[tokio::test]
async fn should_yield_and_respect_cancellation_for_native_video_preview() {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;

    let fixture = include_bytes!("../../tests/fixtures/media/preview-vp9.webm");
    let dir = tempdir().unwrap();
    let base = "https://api.example.com".to_owned();
    let auth = AuthManager::new(base.clone()).await.unwrap();
    let manager = FileManager::new_with_storage_options(
        FileClient::new(base, auth).await.unwrap(),
        Some(dir.path().join("sdk-data").to_str().unwrap().to_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".into(),
        }),
    )
    .await
    .unwrap();

    for (index, (op, format, cancel)) in [
        ("probe", "png", false),
        ("extract_thumbnail", "png", false),
        ("extract_thumbnail", "jpg", false),
        ("extract_thumbnail", "png", true),
    ]
    .into_iter()
    .enumerate()
    {
        let source = dir.path().join(format!("preview-{index}.webm"));
        let fifo = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
        // SAFETY: The NUL-terminated path points into the test's temporary directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let output = dir.path().join(format!("preview-output-{index}.{format}"));
        if cancel {
            std::fs::write(&output, b"existing thumbnail").unwrap();
        }
        let request = serde_json::json!({
            "op": op,
            "input": {"kind": "local_file", "local_path": source},
            "options": {"format": format, "output_local_path": output},
        })
        .to_string();
        let (opened, wait_for_reader) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let mut pipe = std::fs::OpenOptions::new()
                .write(true)
                .open(source)
                .unwrap();
            opened.send(()).unwrap();
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            pipe.write_all(fixture).unwrap();
        });
        let mut preview = std::pin::pin!(manager.enqueue_media_task_json(&request));
        tokio::select! {
            biased;
            completed = &mut preview => panic!("{op} blocked the executor until the VP9 read finished: {completed:?}"),
            ready = wait_for_reader => ready.unwrap(),
        }
        if cancel {
            let running: Vec<MediaTask> = serde_json::from_str(
                &manager
                    .list_media_tasks_json(Some("running"))
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(running.len(), 1);
            manager
                .cancel_media_task(&running[0].task_id)
                .await
                .unwrap();
        }
        assert!(
            release.send(()).is_ok(),
            "{op} kept the executor waiting until the writer fallback"
        );
        let task = preview.await.unwrap();
        writer.join().unwrap();
        if cancel {
            assert_eq!(task.status, MediaTaskStatus::Cancelled);
            assert_eq!(std::fs::read(&output).unwrap(), b"existing thumbnail");
            assert!(task.output_file_id.is_none());
            continue;
        }
        assert_eq!(task.status, MediaTaskStatus::Completed, "{task:?}");
        if op == "probe" {
            let result: serde_json::Value =
                serde_json::from_str(&task.result_json.unwrap()).unwrap();
            assert_eq!(result["streams"][0]["codec_name"], "vp9");
            assert_eq!(result["streams"][0]["width"], 8);
        } else {
            let thumbnail = image::open(&output).unwrap();
            assert_eq!((thumbnail.width(), thumbnail.height()), (8, 8));
            let entry = manager
                .get_disk_cache_entry(&task.output_file_id.unwrap())
                .await
                .unwrap()
                .unwrap();
            let mime = if format == "png" {
                "image/png"
            } else {
                "image/jpeg"
            };
            assert_eq!(entry.mime_type.as_deref(), Some(mime));
            assert_eq!(entry.local_path, output.to_str().unwrap());
        }
    }
}

/// Composition waits for native input off the executor and preserves an existing export on cancellation.
#[cfg(all(unix, feature = "ffmpeg-linked"))]
#[tokio::test]
async fn should_yield_and_preserve_the_target_during_native_media_composition() {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;

    let fixture = include_bytes!("../../tests/fixtures/media/preview-vp9.webm");
    let dir = tempdir().unwrap();
    let base = "https://api.example.com".to_owned();
    let auth = AuthManager::new(base.clone()).await.unwrap();
    let manager = FileManager::new_with_storage_options(
        FileClient::new(base, auth).await.unwrap(),
        Some(dir.path().join("sdk-data").to_str().unwrap().to_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".into(),
        }),
    )
    .await
    .unwrap();
    let capabilities: serde_json::Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).unwrap();
    if capabilities["has_h264_encoder"] != true || capabilities["has_aac_encoder"] != true {
        eprintln!("skip linked composition regression: H.264 and AAC encoders are required");
        return;
    }
    let source = dir.path().join("composition-input.webm");
    let fifo = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
    // SAFETY: The NUL-terminated path points into the test's temporary directory.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let audio = dir.path().join("composition-input.wav");
    FileManager::write_pcm_s16_wav(&audio, 48_000, 1, &vec![20_i16; 48_000]).unwrap();
    let overlay = dir.path().join("composition-overlay.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))
        .save(&overlay)
        .unwrap();
    for (file_id, path) in [("video", &source), ("audio", &audio), ("image", &overlay)] {
        manager
            .upsert_disk_cache_index(&MediaFileCacheRecord {
                file_id: file_id.into(),
                local_path: path.to_str().unwrap().into(),
                status: "completed".into(),
                ..MediaFileCacheRecord::default()
            })
            .await
            .unwrap();
    }
    let output = dir.path().join("composition-output.mp4");
    std::fs::write(&output, b"existing export").unwrap();
    let request = serde_json::json!({
        "op": "compose",
        "engine_policy": "ForceSdkFfmpeg",
        "output": {
            "container": "mp4", "video_codec": "h264", "audio_codec": "aac",
            "orientation_policy": "bake", "output_local_path": output,
        },
        "timeline": {
            "duration_ms": 500,
            "canvas": {"width": 8, "height": 8},
            "tracks": [
                {
                    "id": "video", "kind": "video",
                    "source": {"kind": "cached_file", "file_id": "video"},
                    "time": {"start_ms": 0, "duration_ms": 500, "source_start_ms": 0},
                    "transform": {
                        "coordinate_space": "normalized",
                        "anchor": {"x": 0.5, "y": 0.5},
                        "center": {"x": 0.5, "y": 0.5},
                        "size": {"width": 1.0, "height": 1.0},
                        "rotation_deg": 0, "scale": 1.0, "opacity": 1.0, "mirrored": false, "z_index": 0,
                    },
                },
                {
                    "id": "audio", "kind": "audio",
                    "source": {"kind": "cached_file", "file_id": "audio"},
                    "time": {"start_ms": 0, "duration_ms": 500, "source_start_ms": 0},
                    "mix": {"volume": 0.75, "fade_in_ms": 0, "fade_out_ms": 0},
                },
            ],
        },
    });
    let (opened, wait_for_reader) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let writer_path = source.clone();
    let writer = std::thread::spawn(move || {
        let mut pipe = std::fs::OpenOptions::new()
            .write(true)
            .open(writer_path)
            .unwrap();
        opened.send(()).unwrap();
        let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
        pipe.write_all(fixture).unwrap();
    });
    let request_json = request.to_string();
    let mut composition = std::pin::pin!(manager.enqueue_media_task_json(&request_json));
    tokio::select! {
        biased;
        completed = &mut composition => panic!("composition completed before releasing its reader: {completed:?}"),
        ready = wait_for_reader => ready.unwrap(),
    }
    let running: Vec<MediaTask> = serde_json::from_str(
        &manager
            .list_media_tasks_json(Some("running"))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        running.len(),
        1,
        "composition blocked the executor until the writer fallback"
    );
    manager
        .cancel_media_task(&running[0].task_id)
        .await
        .unwrap();
    assert!(
        release.send(()).is_ok(),
        "composition blocked the executor until the writer fallback"
    );
    let cancelled = composition.await.unwrap();
    writer.join().unwrap();
    assert_eq!(cancelled.status, MediaTaskStatus::Cancelled);
    assert_eq!(std::fs::read(&output).unwrap(), b"existing export");
    assert!(cancelled.output_file_id.is_none());

    // Reuse the registered source path with a seekable fixture for the complete pipeline.
    std::fs::remove_file(&source).unwrap();
    std::fs::write(&source, fixture).unwrap();
    let mut mix = request.clone();
    mix["output"]["audio_mix_policy"] = serde_json::json!("mix");
    let mut second_track = mix["timeline"]["tracks"][1].clone();
    second_track["id"] = serde_json::json!("second-audio");
    mix["timeline"]["tracks"]
        .as_array_mut()
        .unwrap()
        .push(second_track);

    let mut image_overlay = request.clone();
    image_overlay["output"]["audio_codec"] = serde_json::json!("none");
    image_overlay["timeline"]["tracks"][1] = serde_json::json!({
        "id": "sticker", "kind": "image",
        "source": {"kind": "cached_file", "file_id": "image"},
        "time": {"start_ms": 0, "duration_ms": 500, "source_start_ms": 0},
        "transform": {
            "coordinate_space": "normalized",
            "anchor": {"x": 0.5, "y": 0.5},
            "center": {"x": 0.5, "y": 0.5},
            "size": {"width": 0.5, "height": 0.5},
            "rotation_deg": 0, "scale": 1.0, "opacity": 1.0, "mirrored": false, "z_index": 1,
        },
    });
    let mut animated_track = image_overlay["timeline"]["tracks"][1].clone();
    animated_track["id"] = serde_json::json!("animated-sticker");
    animated_track["kind"] = serde_json::json!("webm");
    animated_track["source"]["file_id"] = serde_json::json!("video");
    animated_track["transform"]["z_index"] = serde_json::json!(2);
    animated_track["render"] = serde_json::json!({"loop": true, "background": "transparent"});
    let mut webm_overlay = image_overlay.clone();
    webm_overlay["timeline"]["tracks"][1] = animated_track.clone();
    let mut overlays = image_overlay.clone();
    overlays["timeline"]["tracks"]
        .as_array_mut()
        .unwrap()
        .push(animated_track);

    for (case, request, step, has_audio) in [
        ("replace audio", request, "/steps/mux", true),
        ("mix audio", mix, "/steps/mux", true),
        ("image overlay", image_overlay, "/steps/overlay", false),
        ("WebM overlay", webm_overlay, "/steps/overlay", false),
        ("multiple overlays", overlays, "/steps/overlays/1", false),
    ] {
        let completed = manager
            .enqueue_media_task_json(&request.to_string())
            .await
            .unwrap();
        assert_eq!(
            completed.status,
            MediaTaskStatus::Completed,
            "{case}: {completed:?}"
        );
        let result: serde_json::Value =
            serde_json::from_str(&completed.result_json.unwrap()).unwrap();
        assert_eq!(result["output"]["local_path"], output.to_str().unwrap());
        assert_eq!(
            result
                .pointer(&format!("{step}/output/local_path"))
                .unwrap(),
            output.to_str().unwrap()
        );
        if case == "mix audio" {
            assert_eq!(result["audio"]["tracks"].as_array().unwrap().len(), 2);
            assert_eq!(result["steps"]["audio_decode"].as_array().unwrap().len(), 2);
        }
        let entry = manager
            .get_disk_cache_entry(&completed.output_file_id.unwrap())
            .await
            .unwrap()
            .unwrap();
        let encoded = std::fs::read(&output).unwrap();
        assert_eq!(entry.file_size, encoded.len() as i64);
        assert_eq!(entry.md5.unwrap(), format!("{:x}", md5::compute(&encoded)));
        let probe: serde_json::Value =
            serde_json::from_str(&crate::media::ffmpeg::probe_media_file_json(&output).unwrap())
                .unwrap();
        assert_eq!(probe["streams"][0]["codec_name"], "h264");
        if has_audio {
            assert_eq!(probe["streams"][1]["codec_name"], "aac");
        } else {
            assert_eq!(probe["streams"].as_array().unwrap().len(), 1);
        }
    }

    let previous_output = std::fs::read(&output).unwrap();
    let previous_count = manager.get_cache_stats_report().await.unwrap().total_files;
    let index = rusqlite::Connection::open(&manager.disk_cache_db_path).unwrap();
    index
        .execute_batch(&format!(
            "CREATE TRIGGER fail_composition_index BEFORE INSERT ON {MEDIA_FILE_CACHE_TABLE}
             WHEN NEW.source = 'composition_export'
             BEGIN SELECT RAISE(ABORT, 'composition index rejected export'); END;"
        ))
        .unwrap();
    let failed = manager
        .enqueue_media_task_json(&request_json)
        .await
        .unwrap();
    assert_eq!(failed.status, MediaTaskStatus::Failed, "{failed:?}");
    assert!(failed
        .error
        .unwrap()
        .contains("composition index rejected export"));
    assert_eq!(
        manager.get_cache_stats_report().await.unwrap().total_files,
        previous_count
    );
    assert_eq!(std::fs::read(&output).unwrap(), previous_output);

    assert_eq!(
        std::fs::read_dir(dir.path().join(".mp-media-composition-tmp"))
            .unwrap()
            .count(),
        0
    );
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            != Some("part")
    }));
}

/// Remuxing and encoding yield while reading, preserve progress callbacks, and publish only a completed file.
#[cfg(all(unix, feature = "ffmpeg-linked"))]
#[tokio::test]
async fn should_yield_and_preserve_the_target_during_native_video_editing() {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;

    #[derive(Clone)]
    struct EditorProgress {
        thread: std::thread::ThreadId,
        updates: CollectingProgressCallback,
    }
    impl ProgressCallback for EditorProgress {
        /// Checks that native codec progress reaches the same executor as the task's public callbacks.
        fn on_progress(&self, current: u64, total: u64) {
            assert_eq!(std::thread::current().id(), self.thread);
            self.updates.on_progress(current, total);
        }
    }

    let fixture = include_bytes!("../../tests/fixtures/media/preview-vp9.webm");
    let dir = tempdir().unwrap();
    let base = "https://api.example.com".to_owned();
    let auth = AuthManager::new(base.clone()).await.unwrap();
    let manager = FileManager::new_with_storage_options(
        FileClient::new(base, auth).await.unwrap(),
        Some(dir.path().join("sdk-data").to_str().unwrap().to_owned()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".into(),
        }),
    )
    .await
    .unwrap();

    for (index, (op, container, cancel)) in [
        ("transmux", "webm", false),
        ("export_webm", "webm", false),
        ("export_mp4", "mp4", false),
        ("trim", "webm", false),
        ("transmux", "webm", true),
    ]
    .into_iter()
    .enumerate()
    {
        let source = dir.path().join(format!("editor-input-{index}.webm"));
        let fifo = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
        // SAFETY: The NUL-terminated path points into the test's temporary directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let output = dir
            .path()
            .join(format!("editor-output-{index}.{container}"));
        std::fs::write(&output, b"existing output").unwrap();
        let request = serde_json::json!({
            "op": op,
            "input": {"kind": "local_file", "local_path": source},
            "options": {"container": container, "output_local_path": output, "duration_ms": 1000},
        })
        .to_string();
        let (opened, wait_for_reader) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let mut pipe = std::fs::OpenOptions::new()
                .write(true)
                .open(source)
                .unwrap();
            opened.send(()).unwrap();
            let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
            pipe.write_all(fixture).unwrap();
        });
        let progress = EditorProgress {
            thread: std::thread::current().id(),
            updates: CollectingProgressCallback::new(),
        };
        let listener = (op == "export_webm").then(|| progress.clone());
        let mut edit =
            std::pin::pin!(manager.enqueue_media_task_json_with_progress(&request, listener));
        tokio::select! {
            biased;
            completed = &mut edit => panic!("{op} blocked the executor until the VP9 read finished: {completed:?}"),
            ready = wait_for_reader => ready.unwrap(),
        }
        assert_eq!(std::fs::read(&output).unwrap(), b"existing output");
        if cancel {
            let running: Vec<MediaTask> = serde_json::from_str(
                &manager
                    .list_media_tasks_json(Some("running"))
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(running.len(), 1);
            manager
                .cancel_media_task(&running[0].task_id)
                .await
                .unwrap();
        }
        assert!(
            release.send(()).is_ok(),
            "{op} kept the executor waiting until the writer fallback"
        );
        let task = edit.await.unwrap();
        writer.join().unwrap();
        if cancel {
            assert_eq!(task.status, MediaTaskStatus::Cancelled);
            assert!(task.output_file_id.is_none());
            assert_eq!(std::fs::read(&output).unwrap(), b"existing output");
        } else {
            assert_eq!(task.status, MediaTaskStatus::Completed, "{task:?}");
            let result: serde_json::Value =
                serde_json::from_str(&task.result_json.unwrap()).unwrap();
            assert_eq!(result["output"]["local_path"], output.to_str().unwrap());
            assert_eq!(result["output"]["container"], container);
            let bytes = std::fs::read(&output).unwrap();
            if container == "mp4" {
                assert_eq!(bytes.get(4..8), Some(b"ftyp".as_slice()));
            } else {
                assert!(bytes.starts_with(b"\x1a\x45\xdf\xa3"));
            }
            let entry = manager
                .get_disk_cache_entry(&task.output_file_id.unwrap())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(entry.local_path, output.to_str().unwrap());
            assert_eq!(entry.file_size, bytes.len() as i64);
            assert_eq!(entry.md5.unwrap(), format!("{:x}", md5::compute(&bytes)));
            if op == "export_webm" {
                let snapshots = progress.updates.snapshots();
                assert!(
                    snapshots.len() > 2,
                    "codec progress must reach the caller: {snapshots:?}"
                );
            }
        }
    }
    assert!(!std::fs::read_dir(dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "part")
    }));
}

#[cfg(feature = "ffmpeg-linked")]
#[tokio::test]
async fn test_decode_cached_webm_vp9_persists_first_frame_and_sequence() {
    let Some(ffmpeg_bin) = std::env::var_os("MP_TEST_FFMPEG_BIN")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::process::Command::new("which")
                .arg("ffmpeg")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    (!path.is_empty()).then(|| std::path::PathBuf::from(path))
                })
        })
    else {
        eprintln!("skip linked ffmpeg decode test: ffmpeg CLI not found");
        return;
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let src_file_id = "webm-vp9-src-1";
    let src_path = storage_root.join("file_cache").join("webm-vp9-src-1.webm");
    if let Some(parent) = src_path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }

    let ffmpeg_output = std::process::Command::new(ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=8x8:rate=2:duration=1",
            "-frames:v",
            "2",
            "-c:v",
            "libvpx-vp9",
            "-pix_fmt",
            "yuva420p",
        ])
        .arg(&src_path)
        .output()
        .expect("run ffmpeg");
    if !ffmpeg_output.status.success() {
        panic!(
            "ffmpeg failed to generate vp9 webm fixture: {}",
            String::from_utf8_lossy(&ffmpeg_output.stderr)
        );
    }

    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let encoded = std::fs::read(&src_path).expect("read webm fixture");
    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: src_file_id.to_string(),
            server_file_id: Some(src_file_id.to_string()),
            bucket: "custom-emoji".to_string(),
            domain: "emoji".to_string(),
            scene_key: Some("custom-emoji:webm-vp9".to_string()),
            mime_type: Some("video/webm".to_string()),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(2),
            file_size: encoded.len() as i64,
            local_path: src_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert webm source");

    let probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "cached_file", "file_id": src_file_id},
            })
            .to_string(),
        )
        .await
        .expect("probe media task");
    assert_eq!(probe_task.status, MediaTaskStatus::Completed);
    let probe_json = probe_task.result_json.expect("probe result json");
    let probe: serde_json::Value = serde_json::from_str(&probe_json).expect("probe json parses");
    assert_eq!(probe["engine"], "ffmpeg-linked");
    assert_eq!(probe["stream_count"], 1);
    assert_eq!(probe["streams"][0]["type"], "video");
    assert_eq!(probe["streams"][0]["codec_name"], "vp9");
    assert_eq!(probe["streams"][0]["width"], 8);
    assert_eq!(probe["streams"][0]["height"], 8);

    let first_frame = manager
        .decode_cached_webm_first_frame_png(src_file_id)
        .await
        .expect("decode first frame");
    let first_frame_bytes = std::fs::read(&first_frame).expect("read first frame png");
    assert!(first_frame_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    let first_frame_entry = manager
        .get_disk_cache_entry(&format!("{}__webm_first_frame_png", src_file_id))
        .await
        .expect("query first frame entry")
        .expect("first frame entry exists");
    assert_eq!(first_frame_entry.domain, "derived_media");
    assert_eq!(first_frame_entry.source, "derived_webm_first_frame");
    assert_eq!(first_frame_entry.mime_type.as_deref(), Some("image/png"));

    let manifest_json = manager
        .decode_cached_webm_frame_sequence_json(src_file_id, 4, 33)
        .await
        .expect("decode frame sequence");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_json).expect("frame sequence manifest json");
    let frames = manifest["frames"].as_array().expect("frames array");
    assert!(!frames.is_empty());
    for frame in frames {
        let frame_path = frame.as_str().expect("frame path");
        let frame_bytes = std::fs::read(frame_path).expect("read sequence frame png");
        assert!(frame_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    let sequence_entry = manager
        .get_disk_cache_entry(&format!("{}__webm_frame_sequence", src_file_id))
        .await
        .expect("query sequence entry")
        .expect("sequence entry exists");
    assert_eq!(sequence_entry.domain, "derived_media");
    assert_eq!(sequence_entry.source, "derived_webm_frame_sequence");
    assert_eq!(
        sequence_entry.mime_type.as_deref(),
        Some("application/json")
    );

    let rgba_manifest_json = manager
        .decode_cached_webm_rgba_frame_sequence_json(src_file_id, 4, 33)
        .await
        .expect("decode rgba frame sequence");
    let rgba_manifest: serde_json::Value =
        serde_json::from_str(&rgba_manifest_json).expect("rgba frame sequence manifest json");
    assert_eq!(rgba_manifest["format"], "rgba8_unpremultiplied");
    let rgba_frames = rgba_manifest["frames"]
        .as_array()
        .expect("rgba frames array");
    assert!(!rgba_frames.is_empty());
    for frame in rgba_frames {
        let frame_path = frame["path"].as_str().expect("rgba frame path");
        let width = frame["width"].as_u64().expect("rgba frame width");
        let height = frame["height"].as_u64().expect("rgba frame height");
        let byte_count = frame["byte_count"].as_u64().expect("rgba byte count");
        assert_eq!(byte_count, width * height * 4);
        let frame_bytes = std::fs::read(frame_path).expect("read rgba frame");
        assert_eq!(frame_bytes.len() as u64, byte_count);
    }

    let rgba_sequence_entry = manager
        .get_disk_cache_entry(&format!("{}__webm_rgba_frame_sequence", src_file_id))
        .await
        .expect("query rgba sequence entry")
        .expect("rgba sequence entry exists");
    assert_eq!(rgba_sequence_entry.domain, "derived_media");
    assert_eq!(
        rgba_sequence_entry.source,
        "derived_webm_rgba_frame_sequence"
    );
    assert_eq!(
        rgba_sequence_entry.mime_type.as_deref(),
        Some("application/vnd.mp.rgba-frame-sequence+json")
    );
}

#[cfg(feature = "ffmpeg-linked")]
#[tokio::test]
async fn test_transparent_webm_fixture_derives_render_frames() {
    let fixture_path = std::env::var_os("MP_TEST_CUSTOM_EMOJI_WEBM")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/media/alpha-vp9.webm")
        });
    assert!(
        fixture_path.is_file(),
        "custom emoji WebM fixture must exist at {}",
        fixture_path.display()
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let cache_dir = storage_root.join("file_cache");
    std::fs::create_dir_all(&cache_dir).expect("create cache dir");

    let src_file_id = "custom-emoji-real-webm-1";
    let src_path = cache_dir.join("custom-emoji-real-webm-1.webm");
    std::fs::copy(&fixture_path, &src_path).expect("copy custom emoji fixture");

    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let encoded = std::fs::read(&src_path).expect("read custom emoji fixture");
    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: src_file_id.to_string(),
            server_file_id: Some(src_file_id.to_string()),
            bucket: "custom-emoji".to_string(),
            domain: "emoji".to_string(),
            scene_key: Some("custom-emoji:real-webm".to_string()),
            mime_type: Some("video/webm".to_string()),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(2),
            file_size: encoded.len() as i64,
            local_path: src_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert custom emoji source");

    let probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "cached_file", "file_id": src_file_id},
            })
            .to_string(),
        )
        .await
        .expect("probe custom emoji");
    assert_eq!(probe_task.status, MediaTaskStatus::Completed);
    let probe_json = probe_task.result_json.expect("probe json");
    let probe: serde_json::Value = serde_json::from_str(&probe_json).expect("probe json parses");
    assert_eq!(probe["engine"], "ffmpeg-linked");
    assert!(
        probe["streams"]
            .as_array()
            .expect("probe streams")
            .iter()
            .any(|stream| stream["type"] == "video"),
        "custom emoji WebM should expose a video stream: {probe}"
    );

    let thumbnail_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "decode_webm_first_frame_png",
                "input": {"kind": "cached_file", "file_id": src_file_id},
            })
            .to_string(),
        )
        .await
        .expect("decode custom emoji first frame");
    assert_eq!(thumbnail_task.status, MediaTaskStatus::Completed);
    let first_frame_path = thumbnail_task
        .output_local_path
        .expect("first frame output path");
    let first_frame_bytes = std::fs::read(first_frame_path).expect("read first frame png");
    assert!(first_frame_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    let sequence_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "decode_webm_frame_sequence",
                "input": {"kind": "cached_file", "file_id": src_file_id},
                "options": {"max_frames": 8},
            })
            .to_string(),
        )
        .await
        .expect("decode custom emoji frame sequence");
    assert_eq!(sequence_task.status, MediaTaskStatus::Completed);
    let manifest_json = sequence_task.result_json.expect("sequence manifest json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_json).expect("sequence manifest parses");
    assert!(
        manifest["frame_duration_ms"].as_u64().unwrap_or_default() > 0,
        "custom emoji frame duration should be renderable: {manifest}"
    );
    let frames = manifest["frames"].as_array().expect("frames array");
    assert!(
        !frames.is_empty(),
        "custom emoji should derive render frames"
    );
    assert!(frames.len() <= 8);
    for frame in frames {
        let frame_path = frame.as_str().expect("frame path");
        let frame_bytes = std::fs::read(frame_path).expect("read render frame png");
        assert!(frame_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    let sequence_entry = manager
        .get_disk_cache_entry(&format!("{}__webm_frame_sequence", src_file_id))
        .await
        .expect("query sequence entry")
        .expect("sequence entry exists");
    assert_eq!(sequence_entry.domain, "derived_media");
    assert_eq!(sequence_entry.source, "derived_webm_frame_sequence");
    assert_eq!(
        sequence_entry.mime_type.as_deref(),
        Some("application/json")
    );

    let rgba_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "decode_webm_rgba_frame_sequence",
                "input": {"kind": "cached_file", "file_id": src_file_id},
                "options": {"max_frames": 8, "fallback_frame_interval_ms": 33},
            })
            .to_string(),
        )
        .await
        .expect("decode custom emoji rgba frame sequence");
    assert_eq!(rgba_task.status, MediaTaskStatus::Completed);
    let rgba_manifest_json = rgba_task.result_json.expect("rgba sequence manifest json");
    let rgba_manifest: serde_json::Value =
        serde_json::from_str(&rgba_manifest_json).expect("rgba sequence manifest parses");
    assert_eq!(rgba_manifest["format"], "rgba8_unpremultiplied");
    assert!(
        rgba_manifest["frame_duration_ms"]
            .as_u64()
            .unwrap_or_default()
            > 0,
        "custom emoji rgba frame duration should be renderable: {rgba_manifest}"
    );
    let rgba_frames = rgba_manifest["frames"]
        .as_array()
        .expect("rgba frames array");
    assert!(
        !rgba_frames.is_empty(),
        "custom emoji should derive rgba render frames"
    );
    assert!(rgba_frames.len() <= 8);
    for frame in rgba_frames {
        let frame_path = frame["path"].as_str().expect("rgba frame path");
        let width = frame["width"].as_u64().expect("rgba width");
        let height = frame["height"].as_u64().expect("rgba height");
        let byte_count = frame["byte_count"].as_u64().expect("rgba byte count");
        assert_eq!(byte_count, width * height * 4);
        let frame_bytes = std::fs::read(frame_path).expect("read rgba render frame");
        assert_eq!(frame_bytes.len() as u64, byte_count);
    }

    let rgba_sequence_entry = manager
        .get_disk_cache_entry(&format!("{}__webm_rgba_frame_sequence", src_file_id))
        .await
        .expect("query rgba sequence entry")
        .expect("rgba sequence entry exists");
    assert_eq!(rgba_sequence_entry.domain, "derived_media");
    assert_eq!(
        rgba_sequence_entry.source,
        "derived_webm_rgba_frame_sequence"
    );
    assert_eq!(
        rgba_sequence_entry.mime_type.as_deref(),
        Some("application/vnd.mp.rgba-frame-sequence+json")
    );
}

#[tokio::test]
async fn test_media_task_progress_listener_is_optional() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let request = serde_json::json!({
        "op": "probe",
        "input": {
            "kind": "local_file",
            "local_path": storage_root.join("missing.mp4").to_string_lossy(),
        },
    })
    .to_string();

    let without_listener = manager
        .enqueue_media_task_json(&request)
        .await
        .expect("media task without listener");
    assert_eq!(without_listener.status, MediaTaskStatus::Failed);

    let progress = CollectingProgressCallback::new();
    let task = manager
        .enqueue_media_task_json_with_progress(&request, Some(progress.clone()))
        .await
        .expect("media task with optional listener");
    assert_eq!(task.status, MediaTaskStatus::Failed);
    assert_eq!(progress.snapshots().first().copied(), Some((0, 100)));
    assert_eq!(progress.snapshots().last().copied(), Some((100, 100)));
}

#[tokio::test]
async fn test_crop_cached_jpeg_image_persists_derived_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let src_file_id = "crop-jpeg-src-1";
    let src_path = storage_root.join("file_cache").join("crop-jpeg-src-1.jpg");
    if let Some(parent) = src_path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }

    let width = 10_u32;
    let height = 6_u32;
    let mut rgb = vec![0_u8; (width * height * 3) as usize];
    for (idx, px) in rgb.chunks_mut(3).enumerate() {
        px[0] = ((idx % 255) as u8).saturating_add(1);
        px[1] = 0x66;
        px[2] = 0xCC;
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 90);
        encoder
            .encode(&rgb, width, height, image::ColorType::Rgb8.into())
            .expect("encode src jpeg");
    }
    std::fs::write(&src_path, &encoded).expect("write src jpeg");

    let now = chrono::Utc::now().timestamp();
    manager
        .upsert_disk_cache_index(&MediaFileCacheRecord {
            file_id: src_file_id.to_string(),
            server_file_id: Some(src_file_id.to_string()),
            bucket: "public".to_string(),
            domain: "im".to_string(),
            scene_key: Some("dialog:crop-jpeg".to_string()),
            mime_type: Some("image/jpeg".to_string()),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: Some(1),
            file_size: encoded.len() as i64,
            local_path: src_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "download".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        })
        .await
        .expect("upsert source");

    let out = manager
        .crop_cached_image(src_file_id, 4, 4)
        .await
        .expect("crop jpeg image");
    assert!(std::path::Path::new(&out).exists());

    let derived_id = format!("{}__crop_{}x{}", src_file_id, 4, 4);
    let entry = manager
        .get_disk_cache_entry(&derived_id)
        .await
        .expect("query derived")
        .expect("derived entry exists");
    assert_eq!(entry.domain, "derived_image");
    assert_eq!(entry.source, "derived_crop");
    assert_eq!(entry.mime_type.as_deref(), Some("image/jpeg"));
}

#[tokio::test]
async fn test_external_prefix_rank_search_provider_is_used() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage_root = dir.path().join("sdk-data");
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("auth");
    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("file client");
    let manager = FileManager::new_with_storage_options(
        file_client,
        Some(storage_root.to_string_lossy().to_string()),
        Some(crate::storage::StorageBackend::Rusqlite {
            path: ":memory:".to_string(),
        }),
    )
    .await
    .expect("manager");

    let now = chrono::Utc::now().timestamp();
    for (fid, updated_at) in [
        ("abc-file-1", now + 1),
        ("zzz-abc-file-2", now + 2),
        ("abc-file-3", now + 3),
    ] {
        let path = storage_root.join("file_cache").join(format!("{}.bin", fid));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(&path, b"x").expect("write payload");
        manager
            .upsert_disk_cache_index(&MediaFileCacheRecord {
                file_id: fid.to_string(),
                server_file_id: Some(fid.to_string()),
                bucket: "public".to_string(),
                domain: "im".to_string(),
                scene_key: Some("dialog:search".to_string()),
                mime_type: Some("application/octet-stream".to_string()),
                md5: None,
                encrypt_type: 0,
                encryption_key: None,
                content_type: Some(0),
                file_size: 1,
                local_path: path.to_string_lossy().to_string(),
                status: "completed".to_string(),
                source: "download".to_string(),
                created_at: now,
                updated_at,
                last_accessed_at: updated_at,
                ..MediaFileCacheRecord::default()
            })
            .await
            .expect("upsert");
    }

    manager
        .set_file_search_provider(Some(Arc::new(PrefixRankSearchProvider)))
        .await;
    let result = manager
        .search_cached_files(FileCacheSearchQuery {
            keyword: Some("abc".to_string()),
            bucket: Some("public".to_string()),
            domain: Some("im".to_string()),
            scene_key: Some("dialog:search".to_string()),
            mime_prefix: None,
            limit: 10,
        })
        .await
        .expect("search");

    // Prefix hits should appear before contains-only hit.
    assert_eq!(
        result.first().map(|h| h.file_id.as_str()),
        Some("abc-file-3")
    );
    assert_eq!(
        result.get(1).map(|h| h.file_id.as_str()),
        Some("abc-file-1")
    );
    assert_eq!(
        result.get(2).map(|h| h.file_id.as_str()),
        Some("zzz-abc-file-2")
    );
}

// Requires live API endpoint; keep ignored in unit runs.
#[tokio::test]
#[ignore = "TODO(S3, recorded): requires a live API endpoint (AuthManager::login against https://api.example.com)"]
async fn test_file_upload_with_auth() {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .unwrap();
    // Mock authentication for testing
    auth.login("testuser", "testpass").await.unwrap();

    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .unwrap();

    let data = Bytes::from("test file content");
    let callback = TestProgressCallback::new();

    // This will fail with network error since we're not connecting to a real server
    // but it tests the authentication check and basic flow
    let result = file_client
        .upload_with_progress(data, "test.txt", Some(callback))
        .await;

    // Should fail with network error, not auth error
    assert!(result.is_err());
    match result.unwrap_err() {
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::NetworkError(_),
            ..
        } => {} // Expected
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::AuthenticationError(_),
            ..
        } => panic!("Should not be auth error"),
        _ => {} // Other errors are also acceptable for this test
    }
}

// Requires live API endpoint; keep ignored in unit runs.
#[tokio::test]
#[ignore = "TODO(S3, recorded): requires a live API endpoint (AuthManager::login against https://api.example.com)"]
async fn test_file_manager_cache() {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .unwrap();
    auth.login("testuser", "testpass").await.unwrap();

    let file_client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .unwrap();
    let file_manager = FileManager::new(file_client).await.unwrap();

    assert_eq!(file_manager.get_cache_size().await, 0);
}
