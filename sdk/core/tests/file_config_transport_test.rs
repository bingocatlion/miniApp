//! Configuration and range reads over the native file HTTP path.
#![cfg(not(target_arch = "wasm32"))]

use std::time::Duration;

use mp_sdk_core::{
    errors::SdkError,
    file_manager::{FileManager, FileManagerConfig, FileStatus},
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
            max_concurrent_downloads: 2,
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
    assert!(
        matches!(rejected, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 503, message }, .. } if message == "offline")
    );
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
        matches!(business, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 1200, message }, .. } if message == "account disabled")
    );
    let malformed = refresh_with_response(&listener, &files, "200 OK", "", "{}")
        .await
        .unwrap_err();
    assert!(matches!(
        malformed,
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Parse(_),
            ..
        }
    ));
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
    assert!(matches!(
        result,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 307, .. },
            ..
        })
    ));
    assert!(files.get_fs_config_snapshot().await.is_none());
}

/// A cancelled range is discarded and the next download requests only the uncommitted bytes.
#[tokio::test]
async fn should_close_cancelled_range_and_resume_after_committed_bytes() {
    use mp_sdk_core::file_client::DEFAULT_CHUNK_SIZE;

    const FILE_ID: &str = "range-fixture";
    const TAIL: &[u8] = b"\x00tail\xff";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = initialized_manager(&listener, root.path()).await;

    let total = DEFAULT_CHUNK_SIZE + TAIL.len();
    let info_path = format!("/api/v1/files/{FILE_ID}/info");
    let info = file_info(FILE_ID, total, "none");
    let tail_path = format!(
        "/api/v1/file-download/{FILE_ID}?bucket=public&start={DEFAULT_CHUNK_SIZE}&end={}",
        total - 1
    );
    let tail_range = format!(
        "Content-Range: bytes {DEFAULT_CHUNK_SIZE}-{}/{total}\r\n",
        total - 1
    );
    let first = vec![0xb3; DEFAULT_CHUNK_SIZE];
    let mut cancelled = {
        let initial = files.download_file(FILE_ID.into(), None, None);
        tokio::pin!(initial);
        let serve = async {
            reply_to_file_request(&listener, &info_path, "200 OK", "", &info).await;
            reply_to_file_request(
                &listener,
                &format!(
                    "/api/v1/file-download/{FILE_ID}?bucket=public&start=0&end={}",
                    DEFAULT_CHUNK_SIZE - 1
                ),
                "206 Partial Content",
                &format!(
                    "Content-Range: bytes 0-{}/{total}\r\n",
                    DEFAULT_CHUNK_SIZE - 1
                ),
                &first,
            )
            .await;
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_file_request(&mut stream, &tail_path).await;
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\n{tail_range}\r\n",
                TAIL.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&TAIL[..1]).await.unwrap();
            stream
        };
        tokio::select! {
            pending = tokio::time::timeout(DEADLINE, serve) => pending.unwrap(),
            result = &mut initial => panic!("download finished before complete tail: {result:?}"),
        }
    };

    let closed = tokio::time::timeout(DEADLINE, cancelled.read(&mut [0; 1])).await;
    drop(cancelled);
    // Closing with an unread HTTP body may issue a TCP reset.
    let disconnected = matches!(&closed, Ok(Ok(0)))
        || matches!(&closed, Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionReset);
    assert!(disconnected, "the range survived cancellation: {closed:?}");
    let metadata = files.get_metadata(FILE_ID).await.unwrap().unwrap();
    assert_eq!(metadata.status, FileStatus::Downloading);
    assert_eq!(metadata.downloaded_bytes, DEFAULT_CHUNK_SIZE as i64);
    let partial = metadata.local_path.unwrap();
    assert_eq!(std::fs::read(&partial).unwrap(), first);

    // Simulate a process interruption after appending bytes but before the Redb commit.
    let mut raw = tokio::fs::OpenOptions::new()
        .append(true)
        .open(partial)
        .await
        .unwrap();
    raw.write_all(b"bad").await.unwrap();
    raw.flush().await.unwrap();
    drop(raw);

    let finish = async {
        reply_to_file_request(&listener, &info_path, "200 OK", "", &info).await;
        reply_to_file_request(
            &listener,
            &tail_path,
            "206 Partial Content",
            &tail_range,
            TAIL,
        )
        .await;
    };
    let (downloaded, ()) = tokio::time::timeout(DEADLINE, async {
        tokio::join!(files.download_file(FILE_ID.into(), None, None), finish)
    })
    .await
    .unwrap();
    let bytes = downloaded.unwrap();
    assert_eq!(&bytes[..DEFAULT_CHUNK_SIZE], &first);
    assert_eq!(&bytes[DEFAULT_CHUNK_SIZE..], TAIL);
    let metadata = files.get_metadata(FILE_ID).await.unwrap().unwrap();
    assert_eq!(metadata.status, FileStatus::Completed);
    assert_eq!(metadata.downloaded_bytes, total as i64);
}

/// A full raw cache still needs decryption after an unsuccessful key attempt.
#[tokio::test]
async fn should_retry_decryption_of_completed_range_bytes_with_correct_key() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use mp_sdk_core::{
        crypto::{serialize_encrypted, FileEncryptor},
        file_models::EncryptType,
    };

    const FILE_ID: &str = "encrypted-range";
    const PLAIN: &[u8] = b"\x00range-plaintext\xff";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = initialized_manager(&listener, root.path()).await;
    let key = [7; 32];
    let encrypted = FileEncryptor::new(EncryptType::AesGcm, &key)
        .unwrap()
        .encrypt(PLAIN)
        .unwrap();
    let encoded = serialize_encrypted(&encrypted);
    assert!(encoded.len() <= 64);
    let info_path = format!("/api/v1/files/{FILE_ID}/info");
    let info = file_info(FILE_ID, encoded.len(), "aes_gcm");
    let last = encoded.len() - 1;
    let range_path = format!("/api/v1/file-download/{FILE_ID}?bucket=public&start=0&end={last}");
    let range_header = format!("Content-Range: bytes 0-{last}/{}\r\n", encoded.len());
    let serve = async {
        reply_to_file_request(&listener, &info_path, "200 OK", "", &info).await;
        for _ in 0..2 {
            reply_to_file_request(
                &listener,
                &range_path,
                "206 Partial Content",
                &range_header,
                &encoded,
            )
            .await;
        }
    };
    let (wrong_key, ()) = tokio::time::timeout(DEADLINE, async {
        tokio::join!(
            files.download_file(FILE_ID.into(), Some(STANDARD.encode([8; 32])), None),
            serve
        )
    })
    .await
    .unwrap();
    assert!(matches!(
        wrong_key,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Crypto(_),
            ..
        })
    ));
    let metadata = files.get_metadata(FILE_ID).await.unwrap().unwrap();
    assert_eq!(metadata.status, FileStatus::Downloading);
    assert_eq!(metadata.downloaded_bytes, encoded.len() as i64);
    assert_eq!(
        std::fs::read(metadata.local_path.unwrap()).unwrap(),
        encoded
    );

    let (resumed, ()) = tokio::time::timeout(DEADLINE, async {
        tokio::join!(
            files.download_file(FILE_ID.into(), Some(STANDARD.encode(key)), None),
            reply_to_file_request(&listener, &info_path, "200 OK", "", &info),
        )
    })
    .await
    .unwrap();
    assert_eq!(
        resumed.unwrap(),
        PLAIN,
        "a full raw cache still needs decryption"
    );
    let metadata = files.get_metadata(FILE_ID).await.unwrap().unwrap();
    assert_eq!(metadata.status, FileStatus::Completed);
    assert_eq!(std::fs::read(metadata.local_path.unwrap()).unwrap(), PLAIN);
}

/// Range failures leave the in-memory resume offset untouched until a valid reply arrives.
#[tokio::test]
async fn should_reject_mismatched_ranges_without_advancing_the_resume_offset() {
    use mp_sdk_core::file_client::ResumableDownloader;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut downloader = ResumableDownloader::new_with_app_id(
        &format!("http://{}", listener.local_addr().unwrap()),
        "memory-file",
        "private",
        4,
        Some("fixture-access".into()),
        42,
    )
    .with_chunk_size(2);
    let first = "/api/v1/file-download/memory-file?bucket=private&start=0&end=1";
    for (status, headers, data) in [
        ("200 OK", "", b"AB".as_slice()),
        (
            "206 Partial Content",
            "Content-Range: bytes 0-1/5\r\n",
            b"AB".as_slice(),
        ),
        (
            "206 Partial Content",
            "Content-Range: bytes 1-2/4\r\n",
            b"BC".as_slice(),
        ),
        (
            "206 Partial Content",
            "Content-Range: bytes 0-1/4\r\n",
            b"A".as_slice(),
        ),
    ] {
        let (response, ()) = tokio::time::timeout(DEADLINE, async {
            tokio::join!(
                downloader.download_next_chunk(),
                reply_to_file_request(&listener, first, status, headers, data),
            )
        })
        .await
        .unwrap();
        assert!(response.is_err());
        assert_eq!(downloader.downloaded_bytes(), 0);
    }

    let serve = async {
        reply_to_file_request(
            &listener,
            first,
            "206 Partial Content",
            "Content-Range: bytes 0-1/4\r\n",
            b"AB",
        )
        .await;
        reply_to_file_request(
            &listener,
            "/api/v1/file-download/memory-file?bucket=private&start=2&end=3",
            "206 Partial Content",
            "Content-Range: bytes 2-3/4\r\n",
            b"CD",
        )
        .await;
    };
    let (response, ()) = tokio::time::timeout(DEADLINE, async {
        tokio::join!(downloader.download_all(), serve)
    })
    .await
    .unwrap();
    response.unwrap();
    assert_eq!(downloader.get_raw_data(), b"ABCD");
    assert_eq!(downloader.progress(), 1.0);
}

/// A concurrent caller of the same file waits for the active writer and reuses its cache.
#[tokio::test]
async fn should_serialize_concurrent_downloads_of_the_same_file() {
    const FILE_ID: &str = "shared-range";
    const DATA: &[u8] = b"data";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = initialized_manager(&listener, root.path()).await;
    let info = file_info(FILE_ID, DATA.len(), "none");
    let path = format!("/api/v1/files/{FILE_ID}/info");
    let first = files.download_file(FILE_ID.into(), None, None);
    tokio::pin!(first);
    let serve = async {
        reply_to_file_request(&listener, &path, "200 OK", "", &info).await;
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_file_request(
            &mut stream,
            "/api/v1/file-download/shared-range?bucket=public&start=0&end=3",
        )
        .await;
        stream
    };
    let mut pending = tokio::select! {
        stream = tokio::time::timeout(DEADLINE, serve) => stream.unwrap(),
        result = &mut first => panic!("download finished without bytes: {result:?}"),
    };

    let sibling = files.clone();
    let second = sibling.download_file(FILE_ID.into(), None, None);
    tokio::pin!(second);
    tokio::select! {
        additional = tokio::time::timeout(Duration::from_millis(100), listener.accept()) => {
            assert!(additional.is_err(), "a second writer started an HTTP request for the same file");
        },
        result = &mut second => panic!("second download finished before cache was committed: {result:?}"),
    }
    pending
        .write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 4\r\nContent-Range: bytes 0-3/4\r\n\r\ndata")
        .await
        .unwrap();
    let (first, second) = tokio::time::timeout(DEADLINE, async { tokio::join!(first, second) })
        .await
        .unwrap();
    assert_eq!(first.unwrap(), DATA);
    assert_eq!(second.unwrap(), DATA);
    let metadata = files.get_metadata(FILE_ID).await.unwrap().unwrap();
    assert_eq!(std::fs::read(metadata.local_path.unwrap()).unwrap(), DATA);
}

/// A whole-file request releases its connection when the caller cancels.
#[tokio::test]
async fn should_close_cancelled_whole_file_download() {
    use mp_sdk_core::file_client::FileClient;

    // given
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = FileClient::with_auth(
        format!("http://{}", listener.local_addr().unwrap()),
        "fixture-access".into(),
    );
    client.set_app_id(42);

    // when
    let mut socket = {
        let download = client.download("whole-file", None);
        tokio::pin!(download);
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_file_request(
                &mut stream,
                "/api/v1/file-download/whole-file?bucket=public",
            )
            .await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n")
                .await
                .unwrap();
            stream
        };
        tokio::select! {
            stream = tokio::time::timeout(DEADLINE, serve) => stream.unwrap(),
            result = &mut download => panic!("download finished without body: {result:?}"),
        }
    };

    // then
    let closed = tokio::time::timeout(DEADLINE, socket.read(&mut [0; 1])).await;
    drop(socket);
    let disconnected = matches!(&closed, Ok(Ok(0)))
        || matches!(&closed, Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionReset);
    assert!(
        disconnected,
        "whole-file request survived cancellation: {closed:?}"
    );
}

/// Dropping a tracked download also discards its cancellation token.
#[tokio::test]
async fn should_release_enhanced_operation_when_download_is_dropped() {
    use mp_sdk_core::EnhancedFileClient;

    // given
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = EnhancedFileClient::with_auth(
        format!("http://{}", listener.local_addr().unwrap()),
        "fixture-access".into(),
    );
    client.set_app_id(42);

    // when
    let socket = {
        let download = client.download_with_progress("with-progress", None, None);
        tokio::pin!(download);
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_file_request(
                &mut stream,
                "/api/v1/file-download/with-progress?bucket=public",
            )
            .await;
            stream
        };
        tokio::select! {
            stream = tokio::time::timeout(DEADLINE, serve) => stream.unwrap(),
            result = &mut download => panic!("download finished without response: {result:?}"),
        }
    };

    // then
    assert_eq!(client.active_operations_count(), 0);
    drop(socket);
}

/// Presigned PUTs preserve the signed query and return the object's real ETag.
#[tokio::test]
async fn should_confirm_presigned_multipart_with_received_etag() {
    use mp_sdk_core::{file_client::DirectS3MultipartUploader, file_models::EncryptType};
    use serde_json::json;

    // given
    const PAYLOAD: &[u8] = b"\0upload\xff";
    let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let object = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_url = format!("http://{}", api.local_addr().unwrap());
    let object_path = "/private/fixture?partNumber=1&Signature=signed%2Bvalue";
    let object_url = format!("http://{}{object_path}", object.local_addr().unwrap());

    let serve = async {
        let (mut stream, _) = api.accept().await.unwrap();
        let (head, body) = read_request_body(&mut stream).await;
        assert_authenticated_request(&head, "POST", "/api/v1/files/presigned/multipart/init");
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            payload,
            json!({"bucket": "private", "filename": "source.bin", "size": PAYLOAD.len(), "encrypt_type": "none"})
        );
        write_ok_json(&mut stream, json!({
            "file_id": "object-id", "upload_id": "upload-id", "part_size": PAYLOAD.len(),
            "total_parts": 1, "part_urls": [{"part_number": 1, "upload_url": object_url, "expires_at": 9999999999i64}]
        })).await;
        drop(stream);

        let (mut stream, _) = object.accept().await.unwrap();
        let (head, body) = read_request_body(&mut stream).await;
        assert!(head.starts_with(&format!("PUT {object_path} HTTP/1.1\r\n")));
        let head = head.to_ascii_lowercase();
        assert!(!head.contains("\r\nauthorization:"));
        assert!(!head.contains("\r\nx-app-id:"));
        assert!(head.contains("\r\ncontent-type: application/octet-stream\r\n"));
        assert_eq!(body, PAYLOAD);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nETag: \"s3-etag\"\r\nConnection: close\r\n\r\n").await.unwrap();
        drop(stream);

        let (mut stream, _) = api.accept().await.unwrap();
        let (head, body) = read_request_body(&mut stream).await;
        assert_authenticated_request(&head, "POST", "/api/v1/files/presigned/multipart/complete");
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            payload,
            json!({"bucket": "private", "file_id": "object-id", "upload_id": "upload-id", "parts": [{"part_number": 1, "etag": "s3-etag"}]})
        );
        write_ok_json(&mut stream, json!({
            "file_id": "object-id", "storage_path": "private/fixture", "file_size": PAYLOAD.len(), "md5": "fixture"
        })).await;
    };

    // when
    let upload = async {
        let mut upload = DirectS3MultipartUploader::init_with_options_with_app_id(
            &api_url,
            "private",
            "source.bin",
            PAYLOAD.len(),
            EncryptType::None,
            None,
            None,
            Some("fixture-access".into()),
            42,
        )
        .await
        .unwrap();
        assert_eq!(upload.upload_part(1, PAYLOAD).await.unwrap(), "s3-etag");
        upload.complete().await.unwrap()
    };
    let (result, ()) = tokio::time::timeout(DEADLINE, async { tokio::join!(upload, serve) })
        .await
        .unwrap();

    // then
    assert_eq!(result.file_id, "object-id");
    assert_eq!(result.file_size, PAYLOAD.len() as i64);
}

/// A cancelled proxied upload retains just the confirmed part of its original session.
#[tokio::test]
async fn should_resume_proxied_upload_using_only_confirmed_parts() {
    use mp_sdk_core::{file_client::DEFAULT_CHUNK_SIZE, file_models::EncryptType};
    use serde_json::json;

    // given
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = initialized_manager(&listener, root.path()).await;
    let mut data = vec![0xca; DEFAULT_CHUNK_SIZE];
    let tail = b"\0\xff";
    data.extend_from_slice(tail);
    let upload = || {
        files.upload_file(
            data.clone(),
            "ranges.bin".into(),
            "private".into(),
            EncryptType::None,
            None,
            None,
        )
    };

    // when
    let mut pending = {
        let initial = upload();
        let initial = std::pin::pin!(initial);
        let fixture = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (head, body) = read_request_body(&mut stream).await;
            assert_authenticated_request(&head, "POST", "/api/v1/files/multipart/init");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                json!({"bucket": "private", "filename": "ranges.bin", "size": data.len(), "encrypt_type": "none"})
            );
            write_ok_json(
                &mut stream,
                json!({"file_id": "proxy-file", "upload_id": "proxy-session", "total_parts": 2}),
            )
            .await;
            drop(stream);

            let mut first = receive_proxied_part(&listener, 1, &data[..DEFAULT_CHUNK_SIZE]).await;
            write_ok_json(&mut first, json!({"part_number": 1, "etag": "first-etag"})).await;
            drop(first);
            receive_proxied_part(&listener, 2, tail).await
        };
        tokio::select! {
            part = tokio::time::timeout(DEADLINE, fixture) => part.unwrap(),
            result = initial => panic!("upload completed without the final part receipt: {result:?}"),
        }
    };

    // then
    assert!(matches!(
        tokio::time::timeout(DEADLINE, pending.read(&mut [0; 1])).await,
        Ok(Ok(0))
    ));
    drop(pending);
    let serve = async {
        let mut stream = receive_proxied_part(&listener, 2, tail).await;
        write_ok_json(&mut stream, json!({"part_number": 2, "etag": "tail-etag"})).await;
        drop(stream);

        let (mut stream, _) = listener.accept().await.unwrap();
        let (head, body) = read_request_body(&mut stream).await;
        assert_authenticated_request(&head, "POST", "/api/v1/files/multipart/complete");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            json!({
                "file_id": "proxy-file", "upload_id": "proxy-session", "bucket": "private",
                "parts": [{"part_number": 1, "etag": "first-etag", "size": DEFAULT_CHUNK_SIZE},
                          {"part_number": 2, "etag": "tail-etag", "size": tail.len()}]
            })
        );
        write_ok_json(
            &mut stream,
            json!({"file_id": "proxy-file", "storage_path": "private/ranges.bin"}),
        )
        .await;
    };
    let (result, ()) = tokio::time::timeout(DEADLINE, async { tokio::join!(upload(), serve) })
        .await
        .unwrap();
    assert_eq!(result.unwrap(), "proxy-file");
    let cache = files.get_metadata("proxy-file").await.unwrap().unwrap();
    assert_eq!(cache.status, FileStatus::Completed);
    assert_eq!(std::fs::read(cache.local_path.unwrap()).unwrap(), data);
}

/// Checks the file bytes and original session of a proxied multipart request.
async fn receive_proxied_part(listener: &TcpListener, part_number: i32, data: &[u8]) -> TcpStream {
    let (mut stream, _) = listener.accept().await.unwrap();
    let (head, body) = read_request_body(&mut stream).await;
    assert_authenticated_request(&head, "POST", "/api/v1/files/multipart/upload");
    let boundary = head
        .lines()
        .find_map(|line| line.split_once("multipart/form-data; boundary="))
        .unwrap()
        .1;
    let file_header = b"Content-Type: application/octet-stream\r\n\r\n";
    let file_start = body
        .windows(file_header.len())
        .position(|window| window == file_header)
        .unwrap()
        + file_header.len();
    let fields = std::str::from_utf8(&body[..file_start]).unwrap();
    assert!(fields.contains("name=\"file_id\"\r\n\r\nproxy-file\r\n"));
    assert!(fields.contains("name=\"upload_id\"\r\n\r\nproxy-session\r\n"));
    assert!(fields.contains(&format!("name=\"part_number\"\r\n\r\n{part_number}\r\n")));
    let file_end = file_start + data.len();
    assert_eq!(&body[file_start..file_end], data);
    assert_eq!(
        &body[file_end..],
        format!("\r\n--{boundary}--\r\n").as_bytes()
    );
    stream
}

/// Waiting for local cache bytes leaves a current-thread executor available.
#[cfg(unix)]
#[tokio::test]
async fn should_yield_while_a_completed_native_cache_read_waits() {
    use std::io::Write;

    // given
    const FILE_ID: &str = "cache-read";
    const DATA: &[u8] = b"cached";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = initialized_manager(&listener, root.path()).await;
    let path = download_plain_cache(&listener, &files, FILE_ID, DATA).await;
    std::fs::remove_file(&path).unwrap();
    assert!(std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let (ready, opened) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        ready.send(()).unwrap();
        // Let RED finish even if the cache read monopolizes the executor.
        let _ = wait.recv_timeout(DEADLINE);
        file.write_all(DATA).unwrap();
    });

    // when
    let mut cached = std::pin::pin!(files.download_file(FILE_ID.into(), None, None));
    tokio::select! {
        biased;
        result = &mut cached => panic!("cache read finished before the executor could release its writer: {result:?}"),
        result = opened => {
            result.unwrap();
            release.send(()).unwrap();
        }
    }

    // then
    assert_eq!(
        tokio::time::timeout(DEADLINE, cached)
            .await
            .unwrap()
            .unwrap(),
        DATA
    );
    writer.join().unwrap();
}

/// A disk removal error leaves the completed cache registered so cleanup can be retried.
#[tokio::test]
async fn should_preserve_metadata_when_cache_cleanup_cannot_remove_content() {
    // given
    const FILE_ID: &str = "cache-cleanup";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let files = initialized_manager(&listener, root.path()).await;
    let path = download_plain_cache(&listener, &files, FILE_ID, b"cached").await;
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();

    // when
    let result = files.clean_cache_by_ids(&[FILE_ID.into()]).await;

    // then
    assert!(
        matches!(
            result,
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Io(_),
                ..
            })
        ),
        "{result:?}"
    );
    let record = files.get_metadata(FILE_ID).await.unwrap().unwrap();
    assert_eq!(record.status, FileStatus::Completed);
    assert_eq!(record.local_path.as_deref(), Some(path.as_str()));
}

/// Initializes the Redb namespace and fetches the configuration from the fixture.
async fn initialized_manager(listener: &TcpListener, root: &std::path::Path) -> FileManager {
    let files = manager(listener, root);
    let initialize = async {
        reply_to_file_request(
            listener,
            "/api/v1/files/fs-config",
            "200 OK",
            "",
            CONFIG.as_bytes(),
        )
        .await;
        Ok(())
    };
    tokio::time::timeout(DEADLINE, async {
        tokio::try_join!(files.init(), initialize)
    })
    .await
    .expect("file manager initialization deadline")
    .expect("initialize file manager");
    files
}

/// Downloads a fixture over the public API and returns its registered native cache path.
async fn download_plain_cache(
    listener: &TcpListener,
    files: &FileManager,
    file_id: &str,
    data: &[u8],
) -> String {
    let end = data.len() - 1;
    let fixture = async {
        reply_to_file_request(
            listener,
            &format!("/api/v1/files/{file_id}/info"),
            "200 OK",
            "",
            &file_info(file_id, data.len(), "none"),
        )
        .await;
        reply_to_file_request(
            listener,
            &format!("/api/v1/file-download/{file_id}?bucket=public&start=0&end={end}"),
            "206 Partial Content",
            &format!("Content-Range: bytes 0-{end}/{}\r\n", data.len()),
            data,
        )
        .await;
    };
    let (download, ()) = tokio::time::timeout(DEADLINE, async {
        tokio::join!(files.download_file(file_id.into(), None, None), fixture)
    })
    .await
    .unwrap();
    assert_eq!(download.unwrap(), data);
    files
        .get_metadata(file_id)
        .await
        .unwrap()
        .unwrap()
        .local_path
        .unwrap()
}

/// Produces the metadata envelope for a plaintext or encrypted fixture.
fn file_info(file_id: &str, size: usize, encryption: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "code": 0, "message": "ok", "data": {
            "file_id": file_id, "file_size": size, "original_name": "fixture.bin",
            "mime_type": "application/octet-stream", "md5_hash": "",
            "encrypt_type": encryption, "content_type": "other",
            "created_at": "2026-11-29T00:00:00Z"
        }
    }))
    .unwrap()
}

/// Checks the exact route and authentication of a download or metadata read.
async fn assert_file_request(stream: &mut TcpStream, path: &str) {
    let head = request_head(stream).await;
    assert_authenticated_request(&head, "GET", path);
}

/// Checks a fixture's app-scoped API request without logging its credentials.
fn assert_authenticated_request(head: &str, method: &str, path: &str) {
    assert!(head.starts_with(&format!("{method} {path} HTTP/1.1\r\n")));
    let head = head.to_ascii_lowercase();
    assert!(head.contains("\r\nauthorization: bearer fixture-access\r\n"));
    assert!(head.contains("\r\nx-app-id: 42\r\n"));
}

/// Reads a fixture request with a known-size body.
async fn read_request_body(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let head = request_head(stream).await;
    let len = head
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await.unwrap();
    (head, body)
}

/// Sends an API success envelope and closes the connection after the response.
async fn write_ok_json(stream: &mut TcpStream, data: serde_json::Value) {
    let body =
        serde_json::to_vec(&serde_json::json!({"code": 0, "message": "ok", "data": data})).unwrap();
    let header = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len());
    stream.write_all(header.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
}

/// Writes a file response and closes this fixture connection.
async fn reply_to_file_request(
    listener: &TcpListener,
    path: &str,
    status: &str,
    headers: &str,
    body: &[u8],
) {
    let (mut stream, _) = listener.accept().await.unwrap();
    assert_file_request(&mut stream, path).await;
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    stream.write_all(reply.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
}
