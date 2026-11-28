#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

use bytes::Bytes;
use im_protocol::client::ClientConfig;
use im_protocol::wire2::{channel::now_us, control::MESSAGE_ENVELOPE_V2, keys::x25519_public};
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::wire2_config::Wire2Settings;
use mp_sdk_core::{
    AuthManager, FileClient, FileManager, FileProtocolClient, FileProtocolRuntime,
    FileResourceTaskStatus, FileTransferConnectionConfig, FileTransferStatus, FileTransportMode,
    SdkError, SdkResult, StorageBackend, TransportConfig,
};
use std::path::Path;
use tokio::time::{sleep, Duration, Instant};

fn base_url() -> String {
    std::env::var("SDK_BACKEND_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".to_string())
}

fn username() -> String {
    std::env::var("E2E_TEST_USERNAME").unwrap_or_else(|_| "testuser2".to_string())
}

fn password() -> String {
    std::env::var("E2E_TEST_PASSWORD").unwrap_or_else(|_| "test123".to_string())
}

fn unique_bytes(size: usize, label: &str) -> Vec<u8> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    let prefix = format!("sdk-file-queue-{label}-{stamp}:");
    let mut data = prefix.into_bytes();
    data.extend((data.len()..size).map(|idx| (idx % 251) as u8));
    data.truncate(size);
    data
}

/// Logs in the fixture account with the Noise static key that each Wire2 bearer will prove.
async fn login_wire2() -> SdkResult<ClientConfig> {
    let mut settings = Wire2Settings::from_auth_json(&serde_json::json!({
        "wire2_server_public_key": std::env::var("AB_WIRE2_SERVER_PUBKEY")
            .map_err(|_| SdkError::config("AB_WIRE2_SERVER_PUBKEY is required"))?,
        "wire2_device_key": std::env::var("AB_WIRE2_DEVICE_KEY")
            .map_err(|_| SdkError::config("AB_WIRE2_DEVICE_KEY is required"))?,
        "wire2_app_ref": std::env::var("AB_WIRE2_APP_REF").ok(),
    }))?;
    let origin = base_url();
    let login: serde_json::Value = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| SdkError::network(format!("Wire2 fixture client failed: {error}")))?
        .post(format!(
            "{}/api/v1/auth/login",
            origin.trim_end_matches('/')
        ))
        .header(
            "X-Wire2-Device-Key",
            hex::encode(x25519_public(&settings.device_static_key)),
        )
        .json(&serde_json::json!({ "username": username(), "password": password() }))
        .send()
        .await
        .map_err(|error| SdkError::network(format!("Wire2 fixture login failed: {error}")))?
        .error_for_status()
        .map_err(|error| SdkError::auth(format!("Wire2 fixture login rejected: {error}")))?
        .json()
        .await
        .map_err(|error| {
            SdkError::serialization(format!("invalid fixture login response: {error}"))
        })?;
    let access_token = login["data"]["accessToken"]
        .as_str()
        .ok_or_else(|| SdkError::auth("missing device-bound access token after login"))?;

    settings.access_token = Some(access_token.to_owned());
    Ok(ClientConfig {
        wire: Some(settings.wire_client_config(now_us())?),
        ..ClientConfig::default()
    })
}

fn websocket_base_url() -> String {
    let mut url = base_url();
    if let Some(rest) = url.strip_prefix("https://") {
        url = format!("wss://{rest}");
    } else if let Some(rest) = url.strip_prefix("http://") {
        url = format!("ws://{rest}");
    }
    format!("{}/ws/integrated", url.trim_end_matches('/'))
}

/// Starts a normal Wire2 reader so the test can check that the file bearers do not emit updates.
async fn connect_normal_runtime(client_config: ClientConfig) -> SdkResult<ProtocolClientRuntime> {
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: websocket_base_url(),
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        client_config,
    )
    .await?;
    runtime.set_app_id(1)?;
    runtime
        .client()
        .start()
        .await
        .map_err(|err| SdkError::internal(format!("normal protocol handshake failed: {err}")))?;
    runtime.start_receive_loop();
    Ok(runtime)
}

/// Opens and authenticates a dedicated file bearer with the same bound device credentials.
async fn connect_file_runtime_from_normal(
    normal: &ProtocolClientRuntime,
    mut client_config: ClientConfig,
    request_timeout_ms: u64,
) -> SdkResult<FileProtocolRuntime> {
    let snapshot = normal
        .client()
        .authenticated_session()
        .await
        .map_err(|err| {
            SdkError::internal(format!("authenticated session snapshot failed: {err}"))
        })?;
    // V2 negotiation leaves the connection pending so its first file RPC can select WITHOUT_UPDATES.
    client_config
        .wire
        .as_mut()
        .expect("fixture Wire2 configuration")
        .capabilities
        .push(MESSAGE_ENVELOPE_V2.to_owned());
    let runtime = FileProtocolRuntime::connect(
        TransportConfig {
            server_url: websocket_base_url(),
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        client_config,
        FileTransferConnectionConfig {
            request_timeout_ms,
            ..Default::default()
        },
    )
    .await?;
    runtime.set_app_id(1)?;
    runtime
        .restore_pre_authenticated_session(snapshot.device_id, snapshot.session_id)
        .await?;
    Ok(runtime)
}

/// Creates an isolated transfer queue backed by its own authenticated file-only connection.
async fn create_rpc_file_manager(
    normal: &ProtocolClientRuntime,
    auth: &AuthManager,
    client_config: ClientConfig,
    request_timeout_ms: u64,
) -> SdkResult<(FileManager, FileProtocolRuntime)> {
    let client = FileClient::new(base_url(), auth.clone()).await?;
    client.set_app_id(1);
    client
        .try_set_file_transport_mode(FileTransportMode::Rpc)
        .expect("file transport mode lock should be available");

    let file_runtime =
        connect_file_runtime_from_normal(normal, client_config, request_timeout_ms).await?;
    client
        .try_set_protocol_client(FileProtocolClient::from_file_runtime(&file_runtime))
        .expect("file protocol client lock should be available");

    let manager = FileManager::new_with_storage_options_and_app_id(
        client,
        None,
        Some(StorageBackend::Memory),
        1,
    )
    .await?;
    manager.set_file_transport_mode(FileTransportMode::Rpc);
    Ok((manager, file_runtime))
}

async fn wait_for_status(
    manager: &FileManager,
    task_id: &str,
    expected: FileTransferStatus,
    timeout: Duration,
) -> SdkResult<mp_sdk_core::FileTransferTask> {
    let deadline = Instant::now() + timeout;
    loop {
        let task = manager.get_transfer_task(task_id).await?;
        if task.status == expected {
            return Ok(task);
        }
        if task.status == FileTransferStatus::Failed || Instant::now() >= deadline {
            return Err(SdkError::file_operation(format!(
                "task {task_id} did not reach {expected:?} (status {:?}, error {:?})",
                task.status, task.error_message
            )));
        }
        sleep(Duration::from_millis(
            if task.status == FileTransferStatus::Running {
                10
            } else {
                50
            },
        ))
        .await;
    }
}

async fn wait_for_running_or_completed(
    manager: &FileManager,
    task_id: &str,
    timeout: Duration,
) -> SdkResult<mp_sdk_core::FileTransferTask> {
    let deadline = Instant::now() + timeout;
    loop {
        let task = manager.get_transfer_task(task_id).await?;
        if matches!(
            task.status,
            FileTransferStatus::Running | FileTransferStatus::Completed
        ) {
            return Ok(task);
        }
        if task.status == FileTransferStatus::Failed || Instant::now() >= deadline {
            return Err(SdkError::file_operation(format!(
                "task {task_id} did not start (status {:?}, error {:?})",
                task.status, task.error_message
            )));
        }
        sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_resource_status(
    manager: &FileManager,
    task_id: &str,
    expected: FileResourceTaskStatus,
    timeout: Duration,
) -> SdkResult<mp_sdk_core::FileResourceTask> {
    let deadline = Instant::now() + timeout;
    loop {
        let task = manager.get_file_resource_task(task_id).await?;
        if task.status == expected {
            return Ok(task);
        }
        if task.status == FileResourceTaskStatus::Failed || Instant::now() >= deadline {
            return Err(SdkError::file_operation(format!(
                "resource task {task_id} did not reach {expected:?} (status {:?}, error {:?})",
                task.status, task.error_message
            )));
        }
        sleep(Duration::from_millis(50)).await;
    }
}

fn assert_file_bytes(path: &Path, expected: &[u8]) {
    let actual = std::fs::read(path).expect("downloaded file should be readable");
    assert_eq!(
        actual, expected,
        "downloaded file bytes should match upload"
    );
}

#[tokio::test]
#[ignore = "requires an authenticated HTTP and Wire2 backend with file storage"]
async fn sdk_file_manager_queue_pause_cancel_against_real_backend() -> SdkResult<()> {
    // FileClient needs the account metadata retained by its HTTP login for file ownership.
    let auth = AuthManager::new(base_url()).await?;
    auth.login(&username(), &password()).await?;
    let client_config = login_wire2().await?;
    let normal_runtime = connect_normal_runtime(client_config.clone()).await?;
    let (manager, file_runtime_a) =
        create_rpc_file_manager(&normal_runtime, &auth, client_config.clone(), 60_000).await?;
    let (parallel_manager, file_runtime_b) =
        create_rpc_file_manager(&normal_runtime, &auth, client_config, 60_000).await?;
    manager.set_upload_concurrency(2).await;
    manager.set_download_concurrency(2).await;
    parallel_manager.set_upload_concurrency(2).await;
    parallel_manager.set_download_concurrency(2).await;

    let rpc_bytes = Bytes::from(unique_bytes(8 * 1024, "rpc-parallel-a"));
    let rpc_parallel_a = manager
        .enqueue_upload_file(rpc_bytes.clone(), "rpc_parallel_a.bin")
        .await?;
    let rpc_parallel_b = parallel_manager
        .enqueue_upload_file(
            Bytes::from(unique_bytes(8 * 1024, "rpc-parallel-b")),
            "rpc_parallel_b.bin",
        )
        .await?;
    let (rpc_done_a, rpc_done_b) = tokio::try_join!(
        wait_for_status(
            &manager,
            &rpc_parallel_a.task_id,
            FileTransferStatus::Completed,
            Duration::from_secs(45),
        ),
        wait_for_status(
            &parallel_manager,
            &rpc_parallel_b.task_id,
            FileTransferStatus::Completed,
            Duration::from_secs(45),
        )
    )?;
    assert!(rpc_done_a.file_id.is_some());
    assert!(rpc_done_b.file_id.is_some());

    let rpc_download_dir = tempfile::tempdir().expect("temp dir");
    let rpc_download_path_a = rpc_download_dir.path().join("rpc_parallel_a.bin");
    let rpc_download_a = manager
        .enqueue_download_file_to_path(
            rpc_done_a.file_id.as_deref().expect("rpc file id"),
            rpc_download_path_a.to_string_lossy().as_ref(),
        )
        .await?;
    wait_for_status(
        &manager,
        &rpc_download_a.task_id,
        FileTransferStatus::Completed,
        Duration::from_secs(45),
    )
    .await?;
    assert_file_bytes(&rpc_download_path_a, &rpc_bytes);
    assert!(
        normal_runtime.drain_received_updates().is_empty(),
        "file RPC traffic must not create normal runtime updates"
    );
    assert!(
        file_runtime_a.drain_diagnostics().is_empty(),
        "file runtime A must not receive non-file frames"
    );
    assert!(
        file_runtime_b.drain_diagnostics().is_empty(),
        "file runtime B must not receive non-file frames"
    );

    manager.set_file_transport_mode(FileTransportMode::Http);
    parallel_manager.set_file_transport_mode(FileTransportMode::Http);

    let paused_upload_bytes = unique_bytes(128 * 1024, "paused-upload");
    manager.pause_all_uploads().await?;
    let paused_upload = manager
        .enqueue_upload_file(
            Bytes::from(paused_upload_bytes.clone()),
            "paused_upload.bin",
        )
        .await?;
    sleep(Duration::from_millis(120)).await;
    assert_eq!(
        manager
            .get_transfer_task(&paused_upload.task_id)
            .await?
            .status,
        FileTransferStatus::Pending,
        "global upload pause should hold newly enqueued uploads in the queue"
    );
    manager.resume_all_uploads().await?;
    let paused_completed = wait_for_status(
        &manager,
        &paused_upload.task_id,
        FileTransferStatus::Completed,
        Duration::from_secs(30),
    )
    .await?;
    let paused_file_id = paused_completed
        .file_id
        .clone()
        .expect("completed upload should expose backend file_id");

    let first_parallel = manager
        .enqueue_upload_file(
            Bytes::from(unique_bytes(96 * 1024, "parallel-a")),
            "parallel_a.bin",
        )
        .await?;
    let second_parallel = manager
        .enqueue_upload_file(
            Bytes::from(unique_bytes(96 * 1024, "parallel-b")),
            "parallel_b.bin",
        )
        .await?;
    let first_done = wait_for_status(
        &manager,
        &first_parallel.task_id,
        FileTransferStatus::Completed,
        Duration::from_secs(30),
    )
    .await?;
    let second_done = wait_for_status(
        &manager,
        &second_parallel.task_id,
        FileTransferStatus::Completed,
        Duration::from_secs(30),
    )
    .await?;
    assert!(first_done.file_id.is_some());
    assert!(second_done.file_id.is_some());

    let large_upload = manager
        .enqueue_upload_file(
            Bytes::from(unique_bytes(24 * 1024 * 1024, "pause-running")),
            "pause_running.bin",
        )
        .await?;
    let large_started =
        wait_for_running_or_completed(&manager, &large_upload.task_id, Duration::from_secs(10))
            .await?;
    if large_started.status == FileTransferStatus::Running {
        manager.pause_transfer(&large_upload.task_id).await?;
        wait_for_status(
            &manager,
            &large_upload.task_id,
            FileTransferStatus::Paused,
            Duration::from_secs(20),
        )
        .await?;
        manager.resume_transfer(&large_upload.task_id).await?;
    }
    wait_for_status(
        &manager,
        &large_upload.task_id,
        FileTransferStatus::Completed,
        Duration::from_secs(60),
    )
    .await?;

    manager.pause_all_uploads().await?;
    let cancelled_upload = manager
        .enqueue_upload_file(
            Bytes::from(unique_bytes(64 * 1024, "cancel-upload")),
            "cancel_upload.bin",
        )
        .await?;
    manager.cancel_transfer(&cancelled_upload.task_id).await?;
    assert_eq!(
        manager
            .get_transfer_task(&cancelled_upload.task_id)
            .await?
            .status,
        FileTransferStatus::Cancelled
    );
    manager.resume_all_uploads().await?;

    let dir = tempfile::tempdir().expect("temp dir");
    let paused_download_path = dir.path().join("paused_download.bin");
    manager.pause_all_downloads().await?;
    let paused_download = manager
        .enqueue_download_file_to_path(
            &paused_file_id,
            paused_download_path.to_string_lossy().as_ref(),
        )
        .await?;
    sleep(Duration::from_millis(120)).await;
    assert_eq!(
        manager
            .get_transfer_task(&paused_download.task_id)
            .await?
            .status,
        FileTransferStatus::Pending,
        "global download pause should hold newly enqueued downloads in the queue"
    );
    manager.resume_all_downloads().await?;
    wait_for_status(
        &manager,
        &paused_download.task_id,
        FileTransferStatus::Completed,
        Duration::from_secs(30),
    )
    .await?;
    assert_file_bytes(&paused_download_path, &paused_upload_bytes);

    manager.pause_all_downloads().await?;
    let cancelled_download = manager
        .enqueue_download_file_to_path(
            &paused_file_id,
            dir.path()
                .join("cancelled_download.bin")
                .to_string_lossy()
                .as_ref(),
        )
        .await?;
    manager.cancel_transfer(&cancelled_download.task_id).await?;
    assert_eq!(
        manager
            .get_transfer_task(&cancelled_download.task_id)
            .await?
            .status,
        FileTransferStatus::Cancelled
    );
    manager.resume_all_downloads().await?;

    let resource_upload_bytes = unique_bytes(128 * 1024, "resource-upload");
    let prepared = manager
        .prepare_local_file_from_bytes(
            Bytes::from(resource_upload_bytes.clone()),
            "resource_upload.bin",
            Some("application/octet-stream"),
        )
        .await?;
    manager.pause_all_uploads().await?;
    let resource_upload = manager
        .enqueue_upload_cached_file(&prepared.file_id, None)
        .await?;
    manager
        .pause_file_resource_task(&resource_upload.task_id)
        .await?;
    let paused_resource_upload = wait_for_resource_status(
        &manager,
        &resource_upload.task_id,
        FileResourceTaskStatus::Paused,
        Duration::from_secs(10),
    )
    .await?;
    let child_upload_task_id = paused_resource_upload
        .child_transfer_task_id
        .as_deref()
        .expect("resource upload should expose child task");
    assert_eq!(
        manager
            .get_transfer_task(child_upload_task_id)
            .await?
            .status,
        FileTransferStatus::Paused
    );
    manager.resume_all_uploads().await?;
    manager
        .resume_file_resource_task(&resource_upload.task_id)
        .await?;
    let completed_resource_upload = wait_for_resource_status(
        &manager,
        &resource_upload.task_id,
        FileResourceTaskStatus::Completed,
        Duration::from_secs(30),
    )
    .await?;
    let resource_upload_result: serde_json::Value = serde_json::from_str(
        completed_resource_upload
            .output_json
            .as_deref()
            .expect("resource upload output json"),
    )
    .expect("decode resource upload output");
    let resource_file_id = resource_upload_result["server_file_id"]
        .as_str()
        .expect("resource upload output should contain server_file_id")
        .to_string();

    manager.pause_all_downloads().await?;
    let resource_cancel_download_path = dir.path().join("resource_cancel_download.bin");
    std::fs::write(
        resource_cancel_download_path.with_extension("part"),
        b"partial",
    )
    .expect("write resource part sidecar");
    std::fs::write(
        resource_cancel_download_path.with_extension("resume.json"),
        b"{}",
    )
    .expect("write resource resume sidecar");
    let resource_download = manager
        .enqueue_get_or_prepare_file_to_path(
            &resource_file_id,
            resource_cancel_download_path.to_string_lossy().as_ref(),
            Default::default(),
        )
        .await?;
    manager
        .cancel_file_resource_task(&resource_download.task_id)
        .await?;
    wait_for_resource_status(
        &manager,
        &resource_download.task_id,
        FileResourceTaskStatus::Cancelled,
        Duration::from_secs(10),
    )
    .await?;
    assert!(
        !resource_cancel_download_path
            .with_extension("part")
            .exists(),
        "resource download cancel should delete .part sidecar"
    );
    assert!(
        !resource_cancel_download_path
            .with_extension("resume.json")
            .exists(),
        "resource download cancel should delete .resume.json sidecar"
    );
    manager.resume_all_downloads().await?;

    Ok(())
}
