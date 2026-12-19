//! Loopback contract for uploading through the platform Open API without IM.

#![cfg(all(feature = "file", not(target_arch = "wasm32")))]

#[allow(dead_code, unused_imports)]
#[path = "support/signed_host.rs"]
mod signed_host;

use bytes::Bytes;
use mp_sdk_core::{
    open_files::{OpenFileClient, OpenFileUploadCheckpoint},
    storage::{StorageBackend, StorageFactory},
    SdkResult,
};
use serde_json::{json, Value};
use signed_host::{read_request, read_request_with_method, reply};
use tokio::{io::AsyncWriteExt, net::TcpListener};

const FILE: &str = "mp_file_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
const COMPLETE: &str = "/v1/open/files/mp_file_01K99YKXYVF3ER0CQ2VP4SH0ZZ:complete";
const PART_SIZE: usize = 8 * 1024 * 1024;
const CHECKPOINT_KEY: &str = "test-open-upload-checkpoint";

/// Reopens the real SQLite store and retries with the same checkpoint and source.
async fn reopen_upload(backend: &StorageBackend, issuer: &str, data: Bytes) -> SdkResult<String> {
    let storage = StorageFactory::create_sdk_storage(backend).await?;
    let mut checkpoint = match storage.load_session_data(CHECKPOINT_KEY).await? {
        Some(saved) => {
            let view = String::from_utf8_lossy(&saved);
            assert!(!view.contains("signature="));
            assert!(!view.contains("fixture-bearer"));
            serde_json::from_slice(&saved).unwrap()
        }
        None => OpenFileUploadCheckpoint::default(),
    };
    let storage = storage.as_ref();
    OpenFileClient::new(issuer)?
        .upload_checkpointed(
            "fixture-bearer",
            "resume.txt",
            "text/plain",
            data,
            &mut checkpoint,
            async |checkpoint| {
                storage
                    .store_session_data(CHECKPOINT_KEY, &serde_json::to_vec(checkpoint).unwrap())
                    .await
            },
        )
        .await
}

/// Acknowledgements lost after a write still use the original session and publication key.
#[tokio::test]
async fn reopens_checkpoint_to_renew_missing_parts_and_replay_completion() {
    let directory = tempfile::tempdir().unwrap();
    let backend = StorageBackend::Rusqlite {
        path: directory
            .path()
            .join("files.sqlite")
            .to_str()
            .unwrap()
            .into(),
    };
    let platform = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", platform.local_addr().unwrap());
    let object = format!("http://{}", storage.local_addr().unwrap());
    let data = Bytes::from(vec![31; PART_SIZE + 3]);
    let session = uuid::Uuid::now_v7().to_string();

    let exchange = async {
        let (first_post, original, body) = read_request(&platform, "/v1/open/files:presign").await;
        let initial: Value = serde_json::from_slice(&body).unwrap();
        assert!(initial.get("upload_session_ref").is_none());
        assert_eq!(initial["sha256"].as_str().unwrap().len(), 64);
        drop(first_post);
        let (mut stream, first_headers, replay_body) =
            read_request(&platform, "/v1/open/files:presign").await;
        assert_eq!(first_headers["x-request-id"], original["x-request-id"]);
        assert_eq!(body, replay_body);
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": session, "complete_url": COMPLETE,
                "parts": [
                    {"n": 1, "url": format!("{object}/expired-first?signature=start")},
                    {"n": 2, "url": format!("{object}/expired?signature=start")}
                ]
            }}),
        )
        .await;
        let (mut stream, fresh_headers, body) =
            read_request(&platform, "/v1/open/files:presign").await;
        let fresh: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(fresh["upload_session_ref"], session);
        assert_ne!(fresh_headers["x-request-id"], first_headers["x-request-id"]);
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": session, "complete_url": COMPLETE,
                "parts": [
                    {"n": 1, "url": format!("{object}/first?signature=fresh")},
                    {"n": 2, "url": format!("{object}/second?signature=unused")}
                ], "uploaded_parts": []
            }}),
        )
        .await;
        let (first, headers, uploaded) =
            read_request_with_method(&storage, "PUT", "/first?signature=fresh").await;
        assert_eq!(uploaded, data.slice(..PART_SIZE));
        assert!(!headers.contains_key("authorization"));
        drop(first);

        let (mut stream, renewal_headers, body) =
            read_request(&platform, "/v1/open/files:presign").await;
        let mut renewed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(renewed["upload_session_ref"], session);
        renewed
            .as_object_mut()
            .unwrap()
            .remove("upload_session_ref");
        assert_eq!(renewed, initial);
        assert_ne!(
            renewal_headers["x-request-id"],
            first_headers["x-request-id"]
        );
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": session, "complete_url": COMPLETE,
                "parts": [{"n": 2, "url": format!("{object}/second?signature=fresh")}],
                "uploaded_parts": [{"n": 1, "etag": "\"first\""}]
            }}),
        )
        .await;
        let (mut second, headers, uploaded) =
            read_request_with_method(&storage, "PUT", "/second?signature=fresh").await;
        assert_eq!(uploaded, data.slice(PART_SIZE..));
        assert!(!headers.contains_key("authorization"));
        second.write_all(b"HTTP/1.1 200 OK\r\nETag: \"second\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        drop(second);

        let (lost, original_headers, original_body) = read_request(&platform, COMPLETE).await;
        let complete: Value = serde_json::from_slice(&original_body).unwrap();
        assert_eq!(complete["etags"], json!(["\"first\"", "\"second\""]));
        let complete_id = uuid::Uuid::parse_str(&original_headers["x-request-id"]).unwrap();
        assert_eq!(complete_id.get_version_num(), 7);
        assert_ne!(
            original_headers["x-request-id"],
            first_headers["x-request-id"]
        );
        drop(lost);
        let (mut stream, replay_headers, replay_body) = read_request(&platform, COMPLETE).await;
        assert_eq!(
            replay_headers["x-request-id"],
            original_headers["x-request-id"]
        );
        assert_eq!(replay_body, original_body);
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {"file_ref": FILE}}),
        )
        .await;
    };
    let uploads = async {
        assert!(reopen_upload(&backend, &issuer, data.clone())
            .await
            .is_err());
        let different_data = Bytes::from(vec![32; data.len()]);
        let changed = reopen_upload(&backend, &issuer, different_data)
            .await
            .unwrap_err();
        assert!(changed.to_string().contains("checkpoint source changed"));
        assert!(reopen_upload(&backend, &issuer, data.clone())
            .await
            .is_err());
        assert!(reopen_upload(&backend, &issuer, data.clone())
            .await
            .is_err());
        assert_eq!(
            reopen_upload(&backend, &issuer, data.clone())
                .await
                .unwrap(),
            FILE
        );
    };
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        tokio::join!(exchange, uploads);
    })
    .await
    .unwrap();
}

/// Checks bearer scope at the platform and receipt order after credential-free object PUTs.
#[tokio::test]
async fn uploads_parts_and_completes_without_sending_the_bearer_to_storage() {
    let platform = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", platform.local_addr().unwrap());
    let object = format!("http://{}", storage.local_addr().unwrap());
    let bearer = "fixture-user-file-bearer";
    let bytes = Bytes::from(vec![42; PART_SIZE + 3]);
    let client = OpenFileClient::new(&issuer).unwrap();
    let exchange = async {
        let (mut stream, headers, body) = read_request(&platform, "/v1/open/files:presign").await;
        assert_eq!(headers["authorization"], format!("Bearer {bearer}"));
        let presign_id = uuid::Uuid::parse_str(&headers["x-request-id"]).unwrap();
        assert_eq!(presign_id.get_version_num(), 7);
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["filename"], "example.txt");
        assert_eq!(request["content_type"], "text/plain");
        assert_eq!(request["size"], bytes.len());
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": "fixture-upload-session",
                "complete_url": COMPLETE,
                "parts": [
                    {"n": 2, "url": format!("{object}/part-2?signature=two")},
                    {"n": 1, "url": format!("{object}/part-1?signature=one")}
                ]
            }}),
        )
        .await;

        for (path, data, etag) in [
            ("/part-1?signature=one", &bytes[..PART_SIZE], "\"part-one\""),
            ("/part-2?signature=two", &bytes[PART_SIZE..], "\"part-two\""),
        ] {
            let (mut stream, headers, received) =
                read_request_with_method(&storage, "PUT", path).await;
            assert!(!headers.contains_key("authorization"));
            assert!(!headers.contains_key("cookie"));
            assert_eq!(received.as_slice(), data);
            stream
                .write_all(
                    format!(
                "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
        let (mut stream, headers, body) = read_request(&platform, COMPLETE).await;
        assert_eq!(headers["authorization"], format!("Bearer {bearer}"));
        let complete_id = uuid::Uuid::parse_str(&headers["x-request-id"]).unwrap();
        assert_eq!(complete_id.get_version_num(), 7);
        assert_ne!(presign_id, complete_id);
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["etags"], json!(["\"part-one\"", "\"part-two\""]));
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {"file_id": FILE}}),
        )
        .await;
    };

    let ((), outcome) = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        tokio::join!(
            exchange,
            client.upload(bearer, "example.txt", "text/plain", bytes.clone())
        )
    })
    .await
    .unwrap();
    assert_eq!(outcome.unwrap(), FILE);
}

/// Rejects a forged completion target before sending bytes to object storage.
#[tokio::test]
async fn refuses_a_completion_url_outside_the_platform() {
    let platform = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", platform.local_addr().unwrap());
    let object = format!("http://{}", storage.local_addr().unwrap());
    let client = OpenFileClient::new(&issuer).unwrap();
    let exchange = async {
        let (mut stream, _, _) = read_request(&platform, "/v1/open/files:presign").await;
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": "fixture-upload-session",
                "complete_url": format!("{object}{COMPLETE}"),
                "parts": [{"n": 1, "url": format!("{object}/part")}]
            }}),
        )
        .await;
    };
    let ((), outcome) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(
            exchange,
            client.upload(
                "fixture-bearer",
                "example.txt",
                "text/plain",
                Bytes::from_static(b"x")
            ),
        )
    })
    .await
    .unwrap();
    assert!(outcome.unwrap_err().to_string().contains("upload plan"));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), storage.accept())
            .await
            .is_err()
    );
}

/// Leaves the session uncompleted when storage accepts a part without returning its ETag.
#[tokio::test]
async fn never_completes_an_upload_without_all_part_receipts() {
    let platform = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", platform.local_addr().unwrap());
    let object = format!("http://{}", storage.local_addr().unwrap());
    let client = OpenFileClient::new(&issuer).unwrap();
    let exchange = async {
        let (mut stream, _, _) = read_request(&platform, "/v1/open/files:presign").await;
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": "fixture-upload-session",
                "complete_url": COMPLETE,
                "parts": [{"n": 1, "url": format!("{object}/part")}]
            }}),
        )
        .await;
        let (mut stream, _, _) = read_request_with_method(&storage, "PUT", "/part").await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    };
    let ((), outcome) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(
            exchange,
            client.upload(
                "fixture-bearer",
                "example.txt",
                "text/plain",
                Bytes::from_static(b"x")
            ),
        )
    })
    .await
    .unwrap();
    assert!(outcome.unwrap_err().to_string().contains("part receipt"));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), platform.accept())
            .await
            .is_err()
    );
}
