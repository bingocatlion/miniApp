use mp_sdk_core::{
    AuthManager, FileClient, FileManager, FileTransferKind, FileTransferStatus, StorageBackend,
};
use tokio::time::{sleep, Duration};

async fn test_file_client(app_id: i64) -> FileClient {
    let auth = AuthManager::new("http://127.0.0.1:1".to_string())
        .await
        .expect("auth manager");
    let mut client = FileClient::new("http://127.0.0.1:1".to_string(), auth)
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
    let mut client = FileClient::new(api_endpoint, auth)
        .await
        .expect("file client");
    client.set_app_id(app_id);
    client
}

#[cfg(not(target_arch = "wasm32"))]
async fn spawn_range_download_server(payload: &'static [u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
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
                .find_map(|line| line.strip_prefix("Range: bytes="));
            let (start, end) = range_header
                .and_then(|range| {
                    let mut parts = range.split('-');
                    let start = parts.next()?.parse::<usize>().ok()?;
                    let end = parts.next()?.parse::<usize>().ok()?;
                    Some((start, end.min(payload.len().saturating_sub(1))))
                })
                .unwrap_or((0, payload.len().saturating_sub(1)));
            let body = if start < payload.len() && start <= end {
                &payload[start..=end]
            } else {
                &[]
            };
            let status = if range_header.is_some() {
                "206 Partial Content"
            } else {
                "200 OK"
            };
            let response_header = format!(
                "HTTP/1.1 {}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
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
    format!("http://{}", addr)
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
    let api_endpoint = spawn_range_download_server(b"abcdef").await;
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
