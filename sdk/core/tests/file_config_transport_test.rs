//! File configuration refresh over the native HTTP path.
#![cfg(not(target_arch = "wasm32"))]

use std::time::Duration;

use mp_sdk_core::{
    errors::SdkError,
    file_manager::{FileManager, FileManagerConfig},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const DEADLINE: Duration = Duration::from_secs(2);

const CONFIG: &str = r#"{"code":0,"message":"ok","data":{
    "storage_mode":"s3","max_file_size":8000,"allowed_mime_types":["image/*"],
    "multipart_threshold":4096,"buckets":[]
}}"#;

/// Reads one complete HTTP request head from the loopback SDK connection.
async fn request_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        assert!(head.len() < 4096, "request head exceeded fixture limit");
        head.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(head).unwrap()
}

/// Builds an isolated legacy FileManager with a fake credential and app ID.
fn manager(listener: &TcpListener, root: &std::path::Path) -> FileManager {
    FileManager::new_with_app_id(
        FileManagerConfig {
            cache_dir: root.join("cache"),
            db_path: root.join("metadata.redb"),
            max_concurrent_uploads: 1,
            max_concurrent_downloads: 1,
        },
        format!("http://{}", listener.local_addr().unwrap()),
        Some("fixture-access".into()),
        42,
    )
}

/// Replies with a controlled status and body over a real HTTP/1.1 connection.
async fn refresh_with_response(
    listener: &TcpListener,
    files: &FileManager,
    status: &str,
    extra_headers: &str,
    body: &str,
) -> Result<(), SdkError> {
    let serve = async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let head = request_head(&mut stream).await;
        assert!(head.starts_with("GET /api/v1/files/fs-config HTTP/1.1\r\n"));
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
    };
    tokio::time::timeout(DEADLINE, async {
        let (result, ()) = tokio::join!(files.refresh_fs_config(), serve);
        result
    })
    .await
    .unwrap()
}

/// Cancellation closes the in-flight HTTP request and leaves the configuration unchanged.
#[tokio::test]
async fn should_close_file_config_request_when_refresh_is_cancelled() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = manager(&listener, root.path());
    let (mut stream, head) = {
        let refresh = files.refresh_fs_config();
        tokio::pin!(refresh);
        let receive = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let head = request_head(&mut stream).await;
            (stream, head)
        };
        tokio::select! {
            received = tokio::time::timeout(DEADLINE, receive) => received.unwrap(),
            result = &mut refresh => panic!("refresh finished before the fixture replied: {result:?}"),
        }
    };

    assert!(head.starts_with("GET /api/v1/files/fs-config HTTP/1.1\r\n"));
    let head = head.to_ascii_lowercase();
    assert!(head.contains("\r\nauthorization: bearer fixture-access\r\n"));
    assert!(head.contains("\r\nx-app-id: 42\r\n"));
    let mut buffer = [0; 1];
    let closed = tokio::time::timeout(DEADLINE, stream.read(&mut buffer)).await;
    drop(stream);
    assert!(
        matches!(closed, Ok(Ok(0))),
        "the HTTP request survived cancellation: {closed:?}"
    );
    assert!(files.get_fs_config_snapshot().await.is_none());
}

/// Retains the last valid snapshot when a later HTTP or business-level request fails.
#[tokio::test]
async fn should_preserve_file_config_and_error_contract_across_refreshes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = manager(&listener, root.path());

    refresh_with_response(&listener, &files, "200 OK", "", CONFIG)
        .await
        .unwrap();
    let config = files.get_fs_config_snapshot().await.unwrap();
    assert_eq!(config.storage_mode, "s3");
    assert_eq!(config.max_file_size, 8000);
    assert_eq!(config.multipart_threshold, 4096);

    let rejected =
        refresh_with_response(&listener, &files, "503 Service Unavailable", "", "offline")
            .await
            .unwrap_err();
    assert!(matches!(rejected, SdkError::Api { code: 503, message } if message == "offline"));
    let business = refresh_with_response(
        &listener,
        &files,
        "200 OK",
        "",
        r#"{"code":1200,"message":"account disabled"}"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(business, SdkError::Api { code: 1200, message } if message == "account disabled")
    );
    let malformed = refresh_with_response(&listener, &files, "200 OK", "", "{}")
        .await
        .unwrap_err();
    assert!(matches!(malformed, SdkError::Parse(_)));
    assert_eq!(
        files.get_fs_config_snapshot().await.unwrap().max_file_size,
        8000
    );
}

/// A redirect is returned to the caller without forwarding the authenticated request.
#[tokio::test]
async fn should_refuse_to_follow_file_config_redirect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = manager(&listener, root.path());

    let result = refresh_with_response(
        &listener,
        &files,
        "307 Temporary Redirect",
        "Location: /alternate\r\n",
        "",
    )
    .await;
    assert!(matches!(result, Err(SdkError::Api { code: 307, .. })));
    assert!(files.get_fs_config_snapshot().await.is_none());
}
