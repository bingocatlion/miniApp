//! Bound Open file queue contract against SQLite and loopback HTTP.

#![cfg(all(not(target_arch = "wasm32"), feature = "file", feature = "updates"))]

#[allow(dead_code)]
#[path = "support/signed_host.rs"]
mod signed_host;

use std::time::Duration;

use bytes::Bytes;
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_sdk_core::{
    app_session::{AppSession, BindOptions},
    file_transfer::FileTransferStatus,
    MpSdkBuilder,
};
use serde_json::{json, Value};
use signed_host::{read_request, read_request_with_method, reply, AppBindingFixture};
use tokio::{io::AsyncWriteExt, net::TcpListener};

const PRESIGN: &str = "/v1/open/files:presign";
const PART_SIZE: usize = 8 * 1024 * 1024;

/// Binds a launch whose signed policy permits file writes.
async fn bind_files(fixture: &AppBindingFixture, enroll: bool) -> AppSession {
    let ticket = fixture
        .authorize_for_scopes(
            &fixture.app_id,
            enroll,
            &["file"],
            None,
            None,
            &["file.write"],
        )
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

/// Issues an app bearer for the current bound device.
async fn grant(fixture: &AppBindingFixture) -> OpaqueToken {
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let (mut stream, _, request) = read_request(&fixture.server, "/oauth2/authorize").await;
    assert_eq!(
        serde_json::from_slice::<Value>(&request).unwrap()["scope"],
        "file.write"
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
        "access_token": access.expose(), "token_type": "Bearer", "scope": "file.write", "expires_in": 900,
    })).await;
    access
}

/// After shutdown, the same task resumes from SQLite and only sends its missing part.
#[tokio::test]
async fn open_queue_reopens_without_the_source_and_preserves_the_file_identity() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let mut fixture = AppBindingFixture::new().await;
        let app = bind_files(&fixture, true).await;
        let queue = app.open_file_queue().await.unwrap();
        let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let object = format!("http://{}", storage.local_addr().unwrap());
        let file = PublicIdKind::File.encode(132);
        let complete = format!("/v1/open/files/{file}:complete");
        let session = uuid::Uuid::now_v7().to_string();

        let task = queue.enqueue_upload("queue.txt", "text/plain", Bytes::from(vec![29; PART_SIZE + 3])).await.unwrap();
        let access = grant(&fixture).await;
        let (mut stream, headers, body) = read_request(&fixture.server, PRESIGN).await;
        assert_eq!(headers["authorization"], format!("Bearer {}", access.expose()));
        let original: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(original["content_type"], "text/plain");
        reply(&mut stream, "200 OK", json!({"code": 0, "data": {
            "upload_session_ref": session, "complete_url": complete,
            "parts": [{"n": 1, "url": format!("{object}/first")}, {"n": 2, "url": format!("{object}/stalled")}],
        }})).await;
        let (mut stream, headers, first) = read_request_with_method(&storage, "PUT", "/first").await;
        assert!(!headers.contains_key("authorization"));
        assert_eq!(first.len(), PART_SIZE);
        stream.write_all(b"HTTP/1.1 200 OK\r\nETag: first\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        drop(stream);
        let (stalled, _, _) = read_request_with_method(&storage, "PUT", "/stalled").await;
        let config = fixture.restart_config();
        fixture.sdk.shutdown().await.unwrap();
        drop(stalled);
        assert!(queue.get_task(&task.task_id).await.is_err());
        drop(queue);
        fixture.sdk = MpSdkBuilder::new(config)
            .device("application-fixture", "ios", fixture.signer.clone())
            .build().await.unwrap();
        let app = bind_files(&fixture, true).await;
        let reopened = app.open_file_queue().await.unwrap();
        assert_eq!(reopened.get_task(&task.task_id).await.unwrap().status, FileTransferStatus::Paused);
        reopened.resume_task(&task.task_id).await.unwrap();
        let access = grant(&fixture).await;
        let (mut stream, headers, body) = read_request(&fixture.server, PRESIGN).await;
        assert_eq!(headers["authorization"], format!("Bearer {}", access.expose()));
        let mut request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request.as_object_mut().unwrap().remove("upload_session_ref").unwrap(), session);
        assert_eq!(request, original);
        reply(&mut stream, "200 OK", json!({"code": 0, "data": {
            "upload_session_ref": session, "complete_url": complete,
            "parts": [{"n": 2, "url": format!("{object}/resumed")}],
            "uploaded_parts": [{"n": 1, "etag": "first"}],
        }})).await;
        let (mut stream, _, second) = read_request_with_method(&storage, "PUT", "/resumed").await;
        assert_eq!(second, vec![29; 3]);
        stream.write_all(b"HTTP/1.1 200 OK\r\nETag: second\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        drop(stream);
        let (mut stream, _, body) = read_request(&fixture.server, &complete).await;
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["etags"], json!(["first", "second"]));
        reply(&mut stream, "200 OK", json!({"code": 0, "data": {"file_ref": file}})).await;
        loop {
            let final_task = reopened.get_task(&task.task_id).await.unwrap();
            if final_task.status == FileTransferStatus::Completed {
                assert_eq!(final_task.file_id.as_deref(), Some(file.as_str()));
                break;
            }
            assert_ne!(final_task.status, FileTransferStatus::Failed, "{:?}", final_task.error_message);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        fixture.sdk.shutdown().await.unwrap();
    }).await.unwrap();
}

/// Coordinated shutdown returns to both callers on the owned executor and preserves a live upload.
#[tokio::test]
async fn owned_runtime_shutdown_returns_each_result_and_persists_upload() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut fixture = AppBindingFixture::new().await;
        let app = bind_files(&fixture, true).await;
        let queue = app.open_file_queue().await.unwrap();
        let payload = Bytes::from_static(b"unconfirmed file");
        let task = queue
            .enqueue_upload("pending.txt", "text/plain", payload.clone())
            .await
            .unwrap();
        grant(&fixture).await;
        let (stalled, _, _) = read_request(&fixture.server, PRESIGN).await;

        let reopened_config = fixture.restart_config();
        let sdk = fixture.sdk.clone();
        let (first, second) = fixture
            .sdk
            .runtime()
            .spawn(async move { tokio::join!(sdk.shutdown(), sdk.shutdown()) })
            .await
            .expect("return shutdown receipts on the SDK's executor");
        first.unwrap();
        second.unwrap();
        assert_eq!(
            fixture.sdk.readiness().foundation,
            mp_sdk_core::readiness::FoundationState::Stopped
        );
        let later = fixture.sdk.runtime().spawn(async {}).await;
        assert!(later.unwrap_err().is_cancelled());
        drop(stalled);

        fixture.sdk = MpSdkBuilder::new(reopened_config)
            .device("application-fixture", "ios", fixture.signer.clone())
            .build()
            .await
            .unwrap();
        let app = bind_files(&fixture, true).await;
        let restored = app
            .open_file_queue()
            .await
            .unwrap()
            .get_task(&task.task_id)
            .await
            .unwrap();
        assert_eq!(restored.status, FileTransferStatus::Paused);
        assert_eq!(restored.total_bytes, payload.len() as u64);
        fixture.sdk.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

/// Every authorized handle shares the app's limit, while another app has an independent queue.
#[tokio::test]
async fn open_queue_shares_admission_across_handles_and_isolates_applications() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut fixture = AppBindingFixture::new().await;
        let app = bind_files(&fixture, true).await;
        let first = app.open_file_queue().await.unwrap();
        let second = app.open_file_queue().await.unwrap();

        let first_app = fixture.app_id.clone();
        fixture.app_id = PublicIdKind::MiniApp.encode(934);
        let ticket = fixture
            .authorize_for_scopes(
                &fixture.app_id,
                false,
                &["file"],
                None,
                None,
                &["file.write"],
            )
            .await;
        let isolated = fixture
            .sdk
            .bind_app(
                &fixture.app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: Some(fixture.host_user.expose()),
                },
            )
            .await
            .unwrap()
            .open_file_queue()
            .await
            .unwrap();

        let data = Bytes::from_static(b"offline");
        for index in 0..50 {
            let queue = if index % 2 == 0 { &first } else { &second };
            queue
                .enqueue_upload(&format!("pending-{index}.txt"), "text/plain", data.clone())
                .await
                .unwrap();
        }
        assert_eq!(second.list_tasks().await.unwrap().len(), 50);
        let rejected = second
            .enqueue_upload("overflow.txt", "text/plain", data.clone())
            .await
            .unwrap_err();
        assert_eq!(rejected.code, 9017);

        assert!(isolated.list_tasks().await.unwrap().is_empty());
        isolated
            .enqueue_upload("independent.txt", "text/plain", data)
            .await
            .unwrap();
        fixture.sdk.unbind_app(&first_app, true).await.unwrap();
        assert!(first.list_tasks().await.is_err());
        fixture.sdk.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}
