//! Native app-scoped Open file downloads against separate issuer and storage origins.

#![cfg(all(not(target_arch = "wasm32"), feature = "file", feature = "updates"))]

#[allow(dead_code)]
#[path = "support/signed_host.rs"]
mod signed_host;

use std::time::Duration;

use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_sdk_core::app_session::{AppSession, BindOptions};
use serde_json::{json, Value};
use signed_host::{read_request, read_request_with_method, reply, AppBindingFixture};
use tokio::{io::AsyncWriteExt, net::TcpListener};

const CONTENT: &[u8] = b"authorized file";
const CREATED_AT: &str = "2026-12-05T00:00:00Z";

/// Binds a signed file-capable launch and enrolls its native device.
async fn bind_reader(fixture: &AppBindingFixture) -> AppSession {
    let ticket = fixture
        .authorize_for_scopes(&fixture.app_id, true, &["file"], None, None, &["file.read"])
        .await;
    let token = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), session) =
        tokio::join!(
        fixture.reply_to_binding("200 OK", json!({"code": 0, "data": {
            "device_session": token.expose(), "expires_in": 86400, "user_ref": fixture.user_ref,
        }})),
        fixture.sdk.bind_app(&fixture.app_id, BindOptions {
            launch_ticket: &ticket, host_user_token: Some(fixture.host_user.expose()),
        })
    );
    session.unwrap()
}

/// Gives the bound SDK a read-only bearer for the Open API.
async fn grant_reader(fixture: &AppBindingFixture) -> OpaqueToken {
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let (mut stream, _, request) = read_request(&fixture.server, "/oauth2/authorize").await;
    assert_eq!(
        serde_json::from_slice::<Value>(&request).unwrap()["scope"],
        "file.read"
    );
    reply(
        &mut stream,
        "200 OK",
        json!({"code": 0, "data": {
            "status": "code", "code": code.expose(), "expires_in": 60,
        }}),
    )
    .await;
    let (mut stream, _, _) = read_request(&fixture.server, "/oauth2/token").await;
    reply(&mut stream, "200 OK", json!({
        "access_token": access.expose(), "token_type": "Bearer", "scope": "file.read", "expires_in": 900,
    })).await;
    access
}

/// Verifies issuer authentication and replies with a redirect to an independent storage origin.
async fn authorize_download(fixture: &AppBindingFixture, file: &str, location: &str) {
    let access = grant_reader(fixture).await;
    let auth = format!("Bearer {}", access.expose());
    let path = format!("/v1/open/files/{file}");
    let (mut stream, headers, _) = read_request_with_method(&fixture.server, "GET", &path).await;
    assert_eq!(headers["authorization"], auth);
    reply(
        &mut stream,
        "200 OK",
        json!({"code": 0, "data": {
            "file_ref": file, "filename": "attachment.txt", "size": CONTENT.len(),
            "content_type": "text/plain", "created_at": CREATED_AT,
        }}),
    )
    .await;
    let (mut stream, headers, _) =
        read_request_with_method(&fixture.server, "GET", &format!("{path}:download")).await;
    assert_eq!(headers["authorization"], auth);
    stream.write_all(format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    ).as_bytes()).await.unwrap();
}

/// Uses the app bearer only at the issuer and replaces the destination with the full object.
#[tokio::test]
async fn publishes_download_without_forwarding_platform_credentials() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let fixture = AppBindingFixture::new().await;
        let app = bind_reader(&fixture).await;
        let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let location = format!(
            "http://{}/attachment?signature=opaque",
            storage.local_addr().unwrap()
        );
        let file = PublicIdKind::File.encode(132);
        let destination_dir = tempfile::tempdir().unwrap();
        let destination = destination_dir.path().join("selected.txt");
        std::fs::write(&destination, b"existing bytes").unwrap();
        let serve = async {
            authorize_download(&fixture, &file, &location).await;
            let (mut stream, headers, _) =
                read_request_with_method(&storage, "GET", "/attachment?signature=opaque").await;
            for header in [
                "authorization",
                "cookie",
                "referer",
                "x-sdk-version",
                "x-host-key",
                "x-device-session",
            ] {
                assert!(
                    !headers.contains_key(header),
                    "object request included {header}"
                );
            }
            assert_eq!(std::fs::read(&destination).unwrap(), b"existing bytes");
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        CONTENT.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(CONTENT).await.unwrap();
        };
        let ((), result) = tokio::join!(serve, app.download_file_to_path(&file, &destination));
        let metadata = result.unwrap();
        assert_eq!(metadata.file_ref, file);
        assert_eq!(metadata.filename, "attachment.txt");
        assert_eq!(metadata.size, CONTENT.len() as u64);
        assert_eq!(metadata.content_type, "text/plain");
        assert_eq!(metadata.created_at, CREATED_AT);
        assert_eq!(std::fs::read(&destination).unwrap(), CONTENT);
        assert_eq!(
            std::fs::read_dir(destination_dir.path()).unwrap().count(),
            1
        );
        fixture.sdk.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

/// Preserves an existing destination when a streamed object is incomplete or oversized.
#[tokio::test]
async fn keeps_destination_and_cleans_staging_after_size_mismatch() {
    tokio::time::timeout(Duration::from_secs(15), async {
        for chunk in [b"short".as_slice(), b"object larger than its receipt"] {
            let fixture = AppBindingFixture::new().await;
            let app = bind_reader(&fixture).await;
            let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let location = format!("http://{}/attachment", storage.local_addr().unwrap());
            let file = PublicIdKind::File.encode(133);
            let directory = tempfile::tempdir().unwrap();
            let destination = directory.path().join("selected.txt");
            std::fs::write(&destination, b"previous bytes").unwrap();
            let serve = async {
                authorize_download(&fixture, &file, &location).await;
                let (mut stream, _, _) =
                    read_request_with_method(&storage, "GET", "/attachment").await;
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                stream.write_all(chunk).await.unwrap();
            };
            let ((), result) = tokio::join!(serve, app.download_file_to_path(&file, &destination));
            let error = result.unwrap_err();
            assert!(
                error.to_string().contains("object size did not match"),
                "{error}"
            );
            assert_eq!(std::fs::read(&destination).unwrap(), b"previous bytes");
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
            fixture.sdk.shutdown().await.unwrap();
        }
    })
    .await
    .unwrap();
}

/// Rejects a second redirect and never contacts its destination.
#[tokio::test]
async fn refuses_an_object_storage_redirect() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let fixture = AppBindingFixture::new().await;
        let app = bind_reader(&fixture).await;
        let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unexpected = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let location = format!("http://{}/attachment", storage.local_addr().unwrap());
        let file = PublicIdKind::File.encode(134);
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("selected.txt");
        let serve = async {
            authorize_download(&fixture, &file, &location).await;
            let (mut stream, _, _) =
                read_request_with_method(&storage, "GET", "/attachment").await;
            stream.write_all(format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{}/unexpected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                unexpected.local_addr().unwrap()
            ).as_bytes()).await.unwrap();
        };
        let result = tokio::select! {
            result = async { tokio::join!(serve, app.download_file_to_path(&file, &destination)).1 } => result,
            _ = unexpected.accept() => panic!("object redirect was followed"),
        };
        assert!(result.unwrap_err().to_string().contains("rejected the download"));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
        fixture.sdk.shutdown().await.unwrap();
    }).await.unwrap();
}

/// Cancels a stalled object read on unbind and leaves the original destination visible.
#[tokio::test]
async fn cancels_in_progress_download_when_the_app_unbinds() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let fixture = AppBindingFixture::new().await;
        let app = bind_reader(&fixture).await;
        let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let location = format!("http://{}/attachment", storage.local_addr().unwrap());
        let file = PublicIdKind::File.encode(135);
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("selected.txt");
        std::fs::write(&destination, b"existing bytes").unwrap();
        let serve = async {
            authorize_download(&fixture, &file, &location).await;
            let (mut stream, _, _) = read_request_with_method(&storage, "GET", "/attachment").await;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        CONTENT.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(&CONTENT[..3]).await.unwrap();
            while std::fs::read_dir(directory.path()).unwrap().count() != 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
            stream
        };
        let (held_open, result) =
            tokio::join!(serve, app.download_file_to_path(&file, &destination));
        assert_eq!(result.unwrap_err().error_code(), 9010);
        drop(held_open);
        while std::fs::read_dir(directory.path()).unwrap().count() != 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(std::fs::read(&destination).unwrap(), b"existing bytes");
        fixture.sdk.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}
