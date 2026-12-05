//! Loopback contract for uploading through the platform Open API without IM.

#![cfg(all(feature = "file", not(target_arch = "wasm32")))]

#[allow(dead_code, unused_imports)]
#[path = "support/signed_host.rs"]
mod signed_host;

use bytes::Bytes;
use mp_sdk_core::open_files::OpenFileClient;
use serde_json::{json, Value};
use signed_host::{read_request, read_request_with_method, reply};
use tokio::{io::AsyncWriteExt, net::TcpListener};

const FILE: &str = "mp_file_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
const COMPLETE: &str = "/v1/open/files/mp_file_01K99YKXYVF3ER0CQ2VP4SH0ZZ:complete";
const PART_SIZE: usize = 8 * 1024 * 1024;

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
