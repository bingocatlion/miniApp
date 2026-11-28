use mp_sdk_core::{
    AuthManager, FileClient, FileManager, FileTransferKind, FileTransferStatus, StorageBackend,
};
use tokio::time::{sleep, Duration};

async fn test_file_client(app_id: i64) -> FileClient {
    let auth = AuthManager::new("http://127.0.0.1:1".to_string())
        .await
        .expect("auth manager");
    let client = FileClient::new("http://127.0.0.1:1".to_string(), auth)
        .await
        .expect("file client");
    client.set_app_id(app_id);
    client
}

async fn authenticated_file_client(api_endpoint: String, app_id: i64) -> FileClient {
    let auth = AuthManager::new(api_endpoint.clone())
        .await
        .expect("auth manager");
    auth.login("tester", "password").await.expect("test login");
    let client = FileClient::new(api_endpoint, auth)
        .await
        .expect("file client");
    client.set_app_id(app_id);
    client
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum RangeHeaders {
    Standard,
    Legacy,
    WrongOffset,
    StallOnceAt(usize),
}

#[cfg(not(target_arch = "wasm32"))]
type RangeRequests = std::sync::Arc<std::sync::Mutex<Vec<(usize, usize)>>>;

/// Serves deterministic range responses and records the offset requested by the SDK.
#[cfg(not(target_arch = "wasm32"))]
async fn spawn_range_download_server(
    payload: bytes::Bytes,
    headers: RangeHeaders,
) -> (String, RangeRequests) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let ranges: RangeRequests = Default::default();
    let recorded = ranges.clone();
    tokio::spawn(async move {
        let mut stalled = false;
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut request_buf = vec![0u8; 4096];
            let read = stream.read(&mut request_buf).await.expect("read request");
            let request_text = String::from_utf8_lossy(&request_buf[..read]);
            let request_line = request_text.lines().next().unwrap_or_default();
            let path = request_line.split_whitespace().nth(1).unwrap_or("/");
            if path == "/auth/login" || path == "/api/v1/auth/login" {
                let body = r#"{"access_token":"token","expires_in":3600,"token_type":"Bearer","user_id":"1001","username":"tester"}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write login response");
                continue;
            }
            if !path.starts_with("/api/v1/files/") || !path.ends_with("/download") {
                let response =
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write 404");
                continue;
            }

            let range_header = request_text
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find_map(|(name, value)| {
                    name.eq_ignore_ascii_case("range")
                        .then(|| value.trim().strip_prefix("bytes="))
                        .flatten()
                });
            let bounds = range_header.and_then(|range| {
                let (start, end) = range.split_once('-')?;
                Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?))
            });
            if let Some(bounds) = bounds {
                recorded.lock().unwrap().push(bounds);
            }
            if !stalled
                && matches!((headers, bounds), (RangeHeaders::StallOnceAt(offset), Some((start, _))) if offset == start)
            {
                stalled = true;
                let _ = stream.read(&mut [0u8; 1]).await;
                continue;
            }
            let (start, requested_end) = bounds.unwrap_or((0, payload.len().saturating_sub(1)));
            let end = requested_end.min(payload.len().saturating_sub(1));
            let body = if start < payload.len() && start <= end {
                &payload[start..=end]
            } else {
                &[]
            };
            let status = match (bounds, body.is_empty()) {
                (None, _) => "200 OK",
                (Some(_), true) => "416 Range Not Satisfiable",
                (Some(_), false) => "206 Partial Content",
            };
            let content_range = match (bounds, body.is_empty(), headers) {
                (Some(_), true, _) => format!("Content-Range: bytes */{}\r\n", payload.len()),
                (Some(_), false, RangeHeaders::Standard | RangeHeaders::StallOnceAt(_)) => {
                    format!("Content-Range: bytes {start}-{end}/{}\r\n", payload.len())
                }
                (Some(_), false, RangeHeaders::WrongOffset) => format!(
                    "Content-Range: bytes {}-{end}/{}\r\n",
                    start + 1,
                    payload.len()
                ),
                _ => String::new(),
            };
            let response_header = format!(
                "HTTP/1.1 {}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\n{content_range}Connection: close\r\n\r\n",
                status,
                body.len()
            );
            stream
                .write_all(response_header.as_bytes())
                .await
                .expect("write header");
            stream.write_all(body).await.expect("write body");
        }
    });
    (format!("http://{}", addr), ranges)
}

#[tokio::test]
async fn file_manager_exposes_transfer_queue_api() {
    let client = test_file_client(1).await;
    let manager = FileManager::new_with_storage_options_and_app_id(
        client,
        None,
        Some(StorageBackend::Memory),
        1,
    )
    .await
    .expect("file manager");

    manager.pause_all_uploads().await.expect("pause uploads");
    let task = manager
        .enqueue_upload_file(bytes::Bytes::from_static(b"abc"), "a.bin")
        .await
        .expect("enqueue upload");

    assert_eq!(task.kind, FileTransferKind::Upload);
    sleep(Duration::from_millis(80)).await;

    let pending = manager
        .get_transfer_task(&task.task_id)
        .await
        .expect("get task");
    assert_eq!(pending.status, FileTransferStatus::Pending);

    let uploads = manager
        .list_transfer_tasks(Some(FileTransferKind::Upload), None)
        .await;
    assert_eq!(uploads.len(), 1);

    manager
        .cancel_transfer(&task.task_id)
        .await
        .expect("cancel task");
    let cancelled = manager
        .get_transfer_task(&task.task_id)
        .await
        .expect("get cancelled");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn file_manager_enforces_the_same_upload_quota_after_reopening_storage() {
    let temp = tempfile::tempdir().unwrap();
    let backend = StorageBackend::Rusqlite {
        path: temp
            .path()
            .join("quota.sqlite")
            .to_string_lossy()
            .into_owned(),
    };
    let build = async |app_id| {
        let manager = FileManager::new_with_storage_options_and_app_id(
            test_file_client(app_id).await,
            None,
            Some(backend.clone()),
            app_id,
        )
        .await
        .unwrap();
        manager.pause_all_uploads().await.unwrap();
        manager
    };
    let manager = build(39).await;
    for index in 0..50 {
        manager
            .enqueue_upload_file(bytes::Bytes::from_static(b"x"), &format!("{index}.bin"))
            .await
            .unwrap();
    }
    assert_eq!(
        manager
            .enqueue_upload_file(bytes::Bytes::from_static(b"x"), "overflow.bin")
            .await
            .unwrap_err()
            .error_code(),
        9017
    );
    drop(manager);

    let manager = build(39).await;
    assert_eq!(
        manager
            .list_transfer_tasks(
                Some(FileTransferKind::Upload),
                Some(FileTransferStatus::Paused)
            )
            .await
            .len(),
        50
    );
    assert_eq!(
        manager
            .enqueue_upload_file(bytes::Bytes::from_static(b"x"), "overflow.bin")
            .await
            .unwrap_err()
            .error_code(),
        9017
    );
    let other = build(40).await;
    other
        .enqueue_upload_file(bytes::Bytes::from_static(b"x"), "other.bin")
        .await
        .unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn file_manager_restores_transfer_task_snapshots_from_storage_backend() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("sdk.sqlite");
    let backend = StorageBackend::Rusqlite {
        path: db_path.to_string_lossy().to_string(),
    };

    let first_manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7).await,
        None,
        Some(backend.clone()),
        7,
    )
    .await
    .expect("first file manager");
    first_manager
        .pause_all_downloads()
        .await
        .expect("pause downloads");
    let task = first_manager
        .enqueue_download_file("file-persisted")
        .await
        .expect("enqueue download");

    let second_manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7).await,
        None,
        Some(backend),
        7,
    )
    .await
    .expect("second file manager");

    let restored = second_manager
        .list_transfer_tasks(Some(FileTransferKind::Download), None)
        .await;
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].task_id, task.task_id);
    assert_eq!(restored[0].status, FileTransferStatus::Paused);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn queued_download_to_path_uses_resume_downloader_and_completes_file() {
    let (api_endpoint, _) =
        spawn_range_download_server(bytes::Bytes::from_static(b"abcdef"), RangeHeaders::Standard)
            .await;
    let client = authenticated_file_client(api_endpoint, 9).await;
    let manager = FileManager::new_with_storage_options_and_app_id(
        client,
        None,
        Some(StorageBackend::Memory),
        9,
    )
    .await
    .expect("file manager");

    let dir = tempfile::tempdir().expect("temp dir");
    let output_path = dir.path().join("queued.bin");
    let task = manager
        .enqueue_download_file_to_path("file-a", output_path.to_string_lossy().as_ref())
        .await
        .expect("enqueue download to path");

    for _ in 0..20 {
        let snapshot = manager
            .get_transfer_task(&task.task_id)
            .await
            .expect("get task");
        if snapshot.status == FileTransferStatus::Completed {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }

    let completed = manager
        .get_transfer_task(&task.task_id)
        .await
        .expect("completed task");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(
        std::fs::read(&output_path).expect("downloaded file"),
        b"abcdef"
    );
    assert!(!output_path.with_extension("resume.json").exists());
}

/// A full intermediate range must leave the queued download active until its final byte.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_complete_every_range_when_downloading_to_path() {
    // given
    const CHUNK: usize = 1024 * 1024;
    let mut payload = vec![0x17; CHUNK];
    payload.extend(vec![0xa4; CHUNK]);
    payload.extend_from_slice(b"\0tail\xff");
    let payload = bytes::Bytes::from(payload);
    let (endpoint, requested) =
        spawn_range_download_server(payload.clone(), RangeHeaders::Standard).await;
    let manager = FileManager::new_with_storage_options_and_app_id(
        authenticated_file_client(endpoint, 9).await,
        None,
        Some(StorageBackend::Memory),
        9,
    )
    .await
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("output.bin");

    // when
    let task = manager
        .enqueue_download_file_to_path("file-a", path.to_str().unwrap())
        .await
        .unwrap();
    let completed = wait_for_download(&manager, &task.task_id).await;

    // then
    assert_eq!(
        completed.status,
        FileTransferStatus::Completed,
        "{completed:?}"
    );
    let actual = std::fs::read(&path).unwrap();
    assert_eq!(actual.len(), payload.len());
    assert_eq!(actual.as_slice(), payload.as_ref());
    let starts: Vec<_> = requested
        .lock()
        .unwrap()
        .iter()
        .map(|(start, _)| *start)
        .collect();
    assert_eq!(starts, [0, CHUNK, 2 * CHUNK]);
    assert!(!path.with_extension("resume.json").exists());
}

/// Waits for an authenticated queue request to publish a terminal result.
#[cfg(not(target_arch = "wasm32"))]
async fn wait_for_download(manager: &FileManager, task_id: &str) -> mp_sdk_core::FileTransferTask {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let state = manager.get_transfer_task(task_id).await.unwrap();
            if matches!(
                state.status,
                FileTransferStatus::Completed | FileTransferStatus::Failed
            ) {
                return state;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

/// A legacy checkpoint is an offset, and any trailing uncommitted bytes must be discarded.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_resume_a_legacy_download_from_its_confirmed_offset() {
    // given
    const CHUNK: usize = 1024 * 1024;
    let mut payload = vec![0x37; CHUNK];
    payload.extend_from_slice(b"verified tail");
    let payload = bytes::Bytes::from(payload);
    let (endpoint, requested) =
        spawn_range_download_server(payload.clone(), RangeHeaders::Standard).await;
    let manager = path_download_manager(endpoint).await;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queued.bin");
    let mut stale = payload[..CHUNK].to_vec();
    stale.extend_from_slice(b"uncommitted local bytes");
    std::fs::write(path.with_extension("part"), stale).unwrap();
    let checkpoint = serde_json::json!({
        "file_id": "file-a", "chunk_size": CHUNK, "total_size": CHUNK,
        "completed_chunks": [true], "temp_path": path.with_extension("part"),
        "final_path": path, "updated_at": 1,
    });
    std::fs::write(
        path.with_extension("resume.json"),
        serde_json::to_vec(&checkpoint).unwrap(),
    )
    .unwrap();

    // when
    let task = manager
        .enqueue_download_file_to_path("file-a", path.to_str().unwrap())
        .await
        .unwrap();
    let completed = wait_for_download(&manager, &task.task_id).await;

    // then
    assert_eq!(
        completed.status,
        FileTransferStatus::Completed,
        "{completed:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), payload.as_ref());
    assert_eq!(
        requested.lock().unwrap().as_slice(),
        [(CHUNK, 2 * CHUNK - 1)]
    );
    assert!(!path.with_extension("resume.json").exists());
}

/// A legacy server without Content-Range on 206 may confirm the end with a 416 total.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_confirm_eof_after_a_full_legacy_range() {
    // given
    const CHUNK: usize = 1024 * 1024;
    let payload = bytes::Bytes::from(vec![0x52; CHUNK]);
    let (endpoint, requested) =
        spawn_range_download_server(payload.clone(), RangeHeaders::Legacy).await;
    let manager = path_download_manager(endpoint).await;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queued.bin");

    // when
    let task = manager
        .enqueue_download_file_to_path("file-a", path.to_str().unwrap())
        .await
        .unwrap();
    let completed = wait_for_download(&manager, &task.task_id).await;

    // then
    assert_eq!(
        completed.status,
        FileTransferStatus::Completed,
        "{completed:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), payload.as_ref());
    assert_eq!(
        requested.lock().unwrap().as_slice(),
        [(0, CHUNK - 1), (CHUNK, 2 * CHUNK - 1)]
    );
}

/// A response for the wrong offset must never replace an existing output or move the checkpoint.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_keep_output_untouched_when_content_range_has_wrong_offset() {
    // given
    let (endpoint, _) = spawn_range_download_server(
        bytes::Bytes::from_static(b"new data"),
        RangeHeaders::WrongOffset,
    )
    .await;
    let manager = path_download_manager(endpoint).await;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("queued.bin");
    std::fs::write(&path, b"existing data").unwrap();

    // when
    let task = manager
        .enqueue_download_file_to_path("file-a", path.to_str().unwrap())
        .await
        .unwrap();
    let failed = wait_for_download(&manager, &task.task_id).await;

    // then
    assert_eq!(failed.status, FileTransferStatus::Failed, "{failed:?}");
    assert_eq!(std::fs::read(&path).unwrap(), b"existing data");
    assert_eq!(
        std::fs::metadata(path.with_extension("part"))
            .unwrap()
            .len(),
        0
    );
    assert!(!path.with_extension("resume.json").exists());
}

/// Creates an isolated queued downloader using the supplied loopback host.
#[cfg(not(target_arch = "wasm32"))]
async fn path_download_manager(endpoint: String) -> FileManager {
    let client = authenticated_file_client(endpoint, 9).await;
    FileManager::new_with_storage_options_and_app_id(client, None, Some(StorageBackend::Memory), 9)
        .await
        .unwrap()
}

/// Pausing an in-flight range preserves the journal without exposing a partial destination.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_resume_after_pause_without_exposing_the_partial_destination() {
    // given
    const CHUNK: usize = 1024 * 1024;
    let mut payload = vec![0x31; CHUNK];
    payload.extend_from_slice(b"last bytes");
    let payload = bytes::Bytes::from(payload);
    let (endpoint, requests) =
        spawn_range_download_server(payload.clone(), RangeHeaders::StallOnceAt(CHUNK)).await;
    let manager = path_download_manager(endpoint).await;
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("queued.part");
    let task = manager
        .enqueue_download_file_to_path("file-a", destination.to_str().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while requests.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    // when
    manager.pause_transfer(&task.task_id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while manager
            .get_transfer_task(&task.task_id)
            .await
            .unwrap()
            .status
            != FileTransferStatus::Paused
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    // then
    assert!(
        !destination.exists(),
        "paused bytes were published to the destination"
    );
    let checkpoint: serde_json::Value =
        serde_json::from_slice(&std::fs::read(destination.with_extension("resume.json")).unwrap())
            .unwrap();
    assert_eq!(checkpoint["committed_bytes"], CHUNK);
    manager.resume_transfer(&task.task_id).await.unwrap();
    let completed = wait_for_download(&manager, &task.task_id).await;
    assert_eq!(
        completed.status,
        FileTransferStatus::Completed,
        "{completed:?}"
    );
    assert_eq!(std::fs::read(&destination).unwrap(), payload.as_ref());
    let offsets: Vec<_> = requests
        .lock()
        .unwrap()
        .iter()
        .map(|(start, _)| *start)
        .collect();
    assert_eq!(offsets, [0, CHUNK, CHUNK]);
    assert!(!destination.with_extension("resume.json").exists());
}
