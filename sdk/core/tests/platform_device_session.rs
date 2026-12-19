//! Real HTTP contracts for host registration and OAuth device sessions.

#![cfg(not(target_arch = "wasm32"))]

use std::{collections::HashMap, sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, SigningKey};
use mp_kernel::{
    host_key::{derive_sign_key, GeneratedHostKey},
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use mp_sdk_core::{
    device_session::{DeviceSessionProvider, DeviceSigner},
    MpConfig, MpSdkBuilder,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Trace lines from a real signed distribution request carry the app context and correlation ID.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_log_signed_launch_metadata_without_logging_the_device_session() {
    struct LogSink(tokio::sync::mpsc::UnboundedSender<String>);

    impl mp_sdk_core::logging::SdkLogSink for LogSink {
        /// Captures the sanitized operation text in request order.
        fn log(&self, _: tracing::Level, _: &str, message: &str) {
            let _ = self.0.send(message.into());
        }
    }

    let (send, mut received) = tokio::sync::mpsc::unbounded_channel();
    let fixture = AppBindingFixture::with_builder(|builder| {
        builder
            .logging(mp_sdk_core::LoggingConfig {
                level: "debug".into(),
                ..Default::default()
            })
            .log_sink(Arc::new(LogSink(send)))
    })
    .await;
    // An unconfigured SDK may be the first to reach the shared tracing callsites.
    let unlogged = AppBindingFixture::new().await;
    unlogged.authorize(true).await;
    unlogged.sdk.shutdown().await.unwrap();

    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    fixture.bind_launch(Some(&device), &[]).await;
    fixture.sdk.shutdown().await.unwrap();

    let lines = tokio::time::timeout(Duration::from_secs(4), async {
        let mut lines = Vec::new();
        while let Some(line) = received.recv().await {
            lines.push(line);
        }
        lines
    })
    .await
    .unwrap();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("method=dist.launch.check")
                && line.contains(&format!("app_id={}", fixture.app_id))
                && line.contains("request_id=")),
        "missing signed launch correlation in {lines:?}"
    );
    assert!(lines.iter().all(|line| !line.contains(device.expose())));
    assert_eq!(
        lines
            .iter()
            .filter(|line| {
                line.starts_with("sending signed platform request")
                    && line.contains("method=dist.launch.check")
            })
            .count(),
        1,
        "each logged request must belong to the configured instance: {lines:?}"
    );
}

#[path = "support/signed_host.rs"]
mod signed_host;

#[cfg(feature = "updates")]
#[path = "support/persisted_app_tokens.rs"]
mod persisted_app_tokens;

#[cfg(feature = "updates")]
use mp_sdk_core::app_session::{BindOptions, HostTokenRefreshReason, HostUserTokenProvider};
#[cfg(feature = "updates")]
use signed_host::AppBindingFixture;
use signed_host::{exchange, exchange_envelope, read_request, reply, TestSigner};

/// Records refresh signals from the SDK while providing a cached host token.
#[cfg(feature = "updates")]
struct TestHostTokenProvider {
    token: OpaqueToken,
    reads: std::sync::atomic::AtomicUsize,
    refreshes: std::sync::Mutex<Vec<HostTokenRefreshReason>>,
}

#[cfg(feature = "updates")]
impl TestHostTokenProvider {
    /// Starts with a unique fixture token and no refresh signals.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            token: OpaqueToken::generate(TokenPrefix::HostUser).unwrap(),
            reads: Default::default(),
            refreshes: Default::default(),
        })
    }
}

#[cfg(feature = "updates")]
impl HostUserTokenProvider for TestHostTokenProvider {
    /// Supplies the fixture's locally cached token.
    fn current_token(&self) -> Option<String> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(self.token.expose().to_owned())
    }

    /// Stores the refresh reason without running a network operation.
    fn request_refresh(&self, reason: HostTokenRefreshReason) {
        self.refreshes.lock().unwrap().push(reason);
    }
}

/// Closing one SDK on a shared runtime aborts its signed request while another SDK still enrolls.
#[tokio::test]
async fn should_cancel_only_the_closed_foundations_requests_on_a_host_runtime() {
    let closing_peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live_peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let host = tokio::runtime::Handle::current();
    let closing_key = GeneratedHostKey::generate().unwrap();
    let live_key = GeneratedHostKey::generate().unwrap();
    let builder = |key: &GeneratedHostKey, peer: &TcpListener, scope: &str| {
        MpSdkBuilder::new(MpConfig {
            host_key: key.host_key.clone(),
            host_secret: key.secret.clone(),
            base_url: format!("http://{}", peer.local_addr().unwrap()),
            storage_root: directory.path().join(scope),
        })
        .runtime(host.clone())
    };
    let closing = builder(&closing_key, &closing_peer, "closing")
        .build()
        .await
        .unwrap();
    let live = builder(&live_key, &live_peer, "live")
        .build()
        .await
        .unwrap();
    let signer = Arc::new(TestSigner(SigningKey::from_bytes(&[47; 32])));
    let old_device =
        DeviceSessionProvider::new(&closing, "closing-device", "ios", signer.clone()).unwrap();
    let live_device = DeviceSessionProvider::new(&live, "live-device", "ios", signer).unwrap();

    let enrolling = tokio::spawn(async move { old_device.initial_manifest().await });
    let (mut abandoned, _, _) = tokio::time::timeout(
        Duration::from_secs(2),
        read_request(&closing_peer, "/v1/dist/device:register"),
    )
    .await
    .unwrap();
    closing.shutdown().await.unwrap();
    assert!(matches!(
        enrolling.await.unwrap(),
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::OperationCancelled,
            ..
        }),
    ));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), abandoned.read(&mut [0u8; 1]))
            .await
            .unwrap()
            .unwrap(),
        0
    );

    let signing_key = derive_sign_key(&live_key.host_key, &live_key.secret);
    let manifest = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let valid_until = chrono::Utc::now() + chrono::Duration::days(7);
    let (receipt, _) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            live_device.initial_manifest(),
            exchange(
                &live_peer,
                "/v1/dist/device:register",
                &live_key.host_key,
                &signing_key,
                json!({
                    "device_key_ref": PublicIdKind::DeviceKey.encode(27),
                    "manifest_token": manifest.expose(),
                    "manifest_token_expires_at": valid_until.to_rfc3339(),
                })
            ),
        )
    })
    .await
    .unwrap();
    assert_eq!(receipt.unwrap().token(), manifest.expose());
    live.shutdown().await.unwrap();
    assert_eq!(host.spawn(async { 42 }).await.unwrap(), 42);
}

/// Reads the mapped host's cached token and requests one refresh for a shared rejection.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_read_the_mapped_host_port_and_notify_once_after_device_binding_is_rejected() {
    let port = TestHostTokenProvider::new();
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.host_user_token_provider(port.clone()))
            .await;
    let invalid = fixture
        .sdk
        .bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: "invalid",
                host_user_token: None,
            },
        )
        .await;
    assert_eq!(invalid.unwrap_err().error_code(), 1302);
    assert_eq!(port.reads.load(std::sync::atomic::Ordering::Relaxed), 0);
    let ticket = fixture.authorize(true).await;
    let bind = || {
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: None,
            },
        )
    };
    let (first, second, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            bind(),
            bind(),
            fixture.reply_to_host_binding(
                Some(port.token.expose()),
                "401 Unauthorized",
                json!({"code":3414}),
            ),
        )
    })
    .await
    .unwrap();
    assert_eq!(first.unwrap_err().error_code(), 3414);
    assert_eq!(second.unwrap_err().error_code(), 3414);
    assert_eq!(
        *port.refreshes.lock().unwrap(),
        [HostTokenRefreshReason::Rejected]
    );
}

/// A rejected background renewal signals the mapped host and accepts a same-user replacement.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_notify_the_host_when_a_bound_device_renewal_is_rejected() {
    let port = TestHostTokenProvider::new();
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.host_user_token_provider(port.clone()))
            .await;
    let ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let binding = fixture.sdk.bind_app(
        &fixture.app_id,
        BindOptions {
            launch_ticket: &ticket,
            host_user_token: None,
        },
    );
    let (bound, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(binding, fixture.reply_to_host_binding(Some(port.token.expose()), "200 OK", json!({"code":0,"data":{
            "device_session":device.expose(), "expires_in":3600, "user_ref":fixture.user_ref,
        }})))
    }).await.unwrap();
    let bound = bound.unwrap();
    let tokens = bound.token_provider(&["openid"]).unwrap();
    let (declined, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            tokens.current(),
            fixture.reply_to_host_binding(None, "401 Unauthorized", json!({"code":3414}))
        )
    })
    .await
    .unwrap();
    assert_eq!(declined.unwrap_err().error_code(), 3414);
    assert_eq!(
        *port.refreshes.lock().unwrap(),
        [HostTokenRefreshReason::Rejected]
    );

    let rotated = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
    let replacement = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let (updated, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(fixture.sdk.update_host_user_token(rotated.expose().to_owned()), fixture.reply_to_host_binding(Some(rotated.expose()), "200 OK", json!({"code":0,"data":{
            "device_session":replacement.expose(), "expires_in":86400, "user_ref":fixture.user_ref,
        }})))
    }).await.unwrap();
    updated.unwrap();
    assert_eq!(bound.user_ref().unwrap(), fixture.user_ref);
    let current = tokio::time::timeout(
        Duration::from_secs(1),
        fixture
            .sdk
            .device_sessions()
            .unwrap()
            .current(Some(rotated.expose())),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(current.token() == replacement.expose());
}

/// A refreshed host token is accepted only for the current account and never after logout.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_refresh_the_mapped_host_account_without_rebinding_its_apps() {
    use mp_sdk_core::readiness::AccountState;

    let fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let first = fixture.bind_launch(Some(&device), &[]).await;
    let second = fixture.bind_launch(None, &[]).await;
    let rotated = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
    let rotated_session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let refresh = || {
            fixture
                .sdk
                .update_host_user_token(rotated.expose().to_owned())
        };
        tokio::join!(
            refresh(),
            refresh(),
            fixture.reply_to_host_binding(
                Some(rotated.expose()),
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": rotated_session.expose(), "expires_in": 86400,
                    "user_ref": fixture.user_ref,
                }}),
            ),
        )
    })
    .await
    .unwrap();
    result.0.unwrap();
    result.1.unwrap();
    assert_eq!(first.user_ref().unwrap(), fixture.user_ref);
    assert_eq!(second.user_ref().unwrap(), fixture.user_ref);
    assert_eq!(fixture.sdk.readiness().account, AccountState::Authenticated);
    let current = fixture
        .sdk
        .device_sessions()
        .unwrap()
        .current(Some(rotated.expose()));
    let current = tokio::time::timeout(Duration::from_secs(1), current)
        .await
        .unwrap()
        .unwrap();
    assert!(current.token() == rotated_session.expose());

    fixture.sdk.on_host_logout().await.unwrap();
    assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
    assert!(first.user_ref().is_err());
    assert!(second.user_ref().is_err());
    assert_eq!(
        fixture
            .sdk
            .update_host_user_token(rotated.expose().to_owned())
            .await
            .unwrap_err()
            .error_code(),
        9011
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.server.accept())
            .await
            .is_err()
    );
}

/// A changed principal requires another launch instead of inheriting approved tickets.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_revoke_existing_launches_when_a_refresh_changes_the_host_account() {
    use mp_sdk_core::readiness::AccountState;

    let fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let bound = fixture.bind_launch(Some(&device), &[]).await;
    let ticket = fixture.authorize_with_capabilities(false, &[]).await;
    let replacement = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
    let replacement_session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let other_user = PublicIdKind::EndUser.encode(uuid::Uuid::now_v7().as_u128());
    let (rejected, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture
                .sdk
                .update_host_user_token(replacement.expose().to_owned()),
            fixture.reply_to_host_binding(
                Some(replacement.expose()),
                "401 Unauthorized",
                json!({"code": 3414, "message": "host token rejected"}),
            ),
        )
    })
    .await
    .unwrap();
    assert_eq!(rejected.unwrap_err().error_code(), 3414);
    assert_eq!(
        fixture.sdk.readiness().account,
        AccountState::ReauthRequired
    );
    assert!(bound.user_ref().is_err());

    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture
                .sdk
                .update_host_user_token(replacement.expose().to_owned()),
            fixture.reply_to_host_binding(
                Some(replacement.expose()),
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": replacement_session.expose(), "expires_in": 86400,
                    "user_ref": other_user,
                }}),
            ),
        )
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err().error_code(), 3414);
    assert!(bound.user_ref().is_err());
    assert!(fixture
        .sdk
        .verify_launch_ticket(&ticket, &fixture.app_id)
        .is_err());
    assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
}

/// Native registration replaces the anonymous receipt and authorizes the waiting app launch.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_bind_app_with_registered_native_device_session() {
    use mp_sdk_core::{
        native_account::{NativeLoginIdKind, NativeOtpPurpose},
        readiness::AccountState,
        HostIdentity,
    };

    // given
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.identity(HostIdentity::Native)).await;
    let ticket = fixture.authorize_with_capabilities(true, &[]).await;
    let anonymous = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let enrolled = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let account = fixture.sdk.native_account().unwrap();
    let auth = async {
        fixture
            .reply_to_host_binding(
                None,
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": anonymous.expose(), "expires_in": 86400,
                }}),
            )
            .await;
        let authorized = format!("Device {}", anonymous.expose());
        let (mut stream, headers, body) = read_request(&fixture.server, "/oauth2/native:otp").await;
        assert_eq!(headers["authorization"], authorized);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "login_id": "fixture@example.org", "purpose": "register"
            })
        );
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {"expires_in": 600}}),
        )
        .await;
        let (mut stream, headers, body) =
            read_request(&fixture.server, "/oauth2/native:register").await;
        assert_eq!(headers["authorization"], authorized);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "login_id": "fixture@example.org", "login_id_kind": "email",
                "password": "fixture-password", "otp": "012345"
            })
        );
        reply(&mut stream, "200 OK", json!({"code": 0, "data": {
            "device_session": enrolled.expose(), "expires_in": 86400, "user_ref": fixture.user_ref,
        }})).await;
    };

    // when
    let flow = async {
        let ttl = account
            .request_code("fixture@example.org", NativeOtpPurpose::Register)
            .await
            .unwrap();
        assert_eq!(ttl, Duration::from_secs(600));
        assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
        account
            .register(
                "fixture@example.org",
                NativeLoginIdKind::Email,
                "fixture-password",
                "012345",
            )
            .await
            .unwrap()
    };
    let ((), user_ref) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(auth, flow) })
            .await
            .unwrap();

    // then
    assert_eq!(user_ref, fixture.user_ref);
    assert_eq!(fixture.sdk.readiness().account, AccountState::Authenticated);
    let bound = tokio::time::timeout(
        Duration::from_secs(2),
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: None,
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(bound.user_ref().unwrap(), fixture.user_ref);
    assert_eq!(
        fixture
            .sdk
            .device_sessions()
            .unwrap()
            .current(None)
            .await
            .unwrap()
            .token(),
        enrolled.expose()
    );
}

/// The MFA rejection keeps the anonymous device available for an explicit OTP login.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_use_same_anonymous_device_when_native_login_requires_otp() {
    use mp_sdk_core::{
        native_account::{NativeLoginProof, NativeOtpPurpose},
        readiness::AccountState,
        HostIdentity,
    };

    // given
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.identity(HostIdentity::Native)).await;
    fixture.authorize_with_capabilities(true, &[]).await;
    let anonymous = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let enrolled = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let account = fixture.sdk.native_account().unwrap();
    let auth =
        async {
            fixture
                .reply_to_host_binding(
                    None,
                    "200 OK",
                    json!({"code":0,"data":{
                        "device_session": anonymous.expose(), "expires_in":86400,
                    }}),
                )
                .await;
            let authorized = format!("Device {}", anonymous.expose());
            let (mut stream, headers, body) =
                read_request(&fixture.server, "/oauth2/native:login").await;
            assert_eq!(headers["authorization"], authorized);
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "login_id": "+12025550124", "password": "fixture-password",
                })
            );
            reply(&mut stream, "401 Unauthorized", json!({"code":1104})).await;
            let (mut stream, headers, body) =
                read_request(&fixture.server, "/oauth2/native:otp").await;
            assert_eq!(headers["authorization"], authorized);
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "login_id": "+12025550124", "purpose": "login",
                })
            );
            reply(
                &mut stream,
                "200 OK",
                json!({"code":0,"data":{"expires_in":600}}),
            )
            .await;
            let (mut stream, headers, body) =
                read_request(&fixture.server, "/oauth2/native:login").await;
            assert_eq!(headers["authorization"], authorized);
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "login_id": "+12025550124", "otp": "032145",
                })
            );
            reply(&mut stream, "200 OK", json!({"code":0,"data":{
            "device_session":enrolled.expose(),"expires_in":86400,"user_ref":fixture.user_ref,
        }})).await;
        };

    // when
    let flow = async {
        let error = account
            .login(
                "+12025550124",
                NativeLoginProof::Password("fixture-password"),
            )
            .await
            .unwrap_err();
        assert_eq!(error.error_code(), 1104);
        assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
        account
            .request_code("+12025550124", NativeOtpPurpose::Login)
            .await
            .unwrap();
        account
            .login("+12025550124", NativeLoginProof::Otp("032145"))
            .await
            .unwrap()
    };
    let ((), user_ref) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(auth, flow) })
            .await
            .unwrap();

    // then
    assert_eq!(user_ref, fixture.user_ref);
    assert_eq!(fixture.sdk.readiness().account, AccountState::Authenticated);
    assert_eq!(
        fixture
            .sdk
            .device_sessions()
            .unwrap()
            .current(None)
            .await
            .unwrap()
            .token(),
        enrolled.expose()
    );
    assert_eq!(
        account
            .request_code("+12025550124", NativeOtpPurpose::Login)
            .await
            .unwrap_err()
            .error_code(),
        9011
    );
}

/// A newly anonymous device invalidates launches from the previous native account.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_revoke_old_app_when_native_device_becomes_anonymous() {
    use mp_sdk_core::{native_account::NativeOtpPurpose, readiness::AccountState, HostIdentity};

    // given
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.identity(HostIdentity::Native)).await;
    let ticket = fixture.authorize_with_capabilities(true, &[]).await;
    let previous = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let anonymous = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), previous_app) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_host_binding(None, "200 OK", json!({"code":0,"data":{
                "device_session":previous.expose(), "expires_in":3600,"user_ref":fixture.user_ref,
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {launch_ticket: &ticket, host_user_token: None})
        )
    }).await.unwrap();
    let previous_app = previous_app.unwrap();
    let account = fixture.sdk.native_account().unwrap();
    let auth = async {
        fixture
            .reply_to_host_binding(
                None,
                "200 OK",
                json!({"code":0,"data":{
                    "device_session":anonymous.expose(),"expires_in":86400,
                }}),
            )
            .await;
        let (mut stream, headers, _) = read_request(&fixture.server, "/oauth2/native:otp").await;
        assert_eq!(
            headers["authorization"],
            format!("Device {}", anonymous.expose())
        );
        reply(
            &mut stream,
            "200 OK",
            json!({"code":0,"data":{"expires_in":600}}),
        )
        .await;
    };

    // when
    let ((), result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            auth,
            account.request_code("fixture@example.org", NativeOtpPurpose::Login)
        )
    })
    .await
    .unwrap();

    // then
    assert_eq!(result.unwrap(), Duration::from_secs(600));
    assert!(previous_app.user_ref().is_err());
    assert!(fixture
        .sdk
        .verify_launch_ticket(&ticket, &fixture.app_id)
        .is_err());
    assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
}

/// A revoked receipt is retired without resending the OTP request automatically.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_issue_fresh_device_session_on_explicit_retry_after_native_otp_revocation() {
    use mp_sdk_core::{native_account::NativeOtpPurpose, HostIdentity};

    // given
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.identity(HostIdentity::Native)).await;
    fixture.authorize_with_capabilities(true, &[]).await;
    let revoked = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let fresh = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let account = fixture.sdk.native_account().unwrap();
    let request_code = || account.request_code("fixture@example.org", NativeOtpPurpose::Login);
    let auth = async {
        for (receipt, status, response) in [
            (&revoked, "401 Unauthorized", json!({"code":3414})),
            (
                &fresh,
                "200 OK",
                json!({"code":0,"data":{"expires_in":600}}),
            ),
        ] {
            fixture
                .reply_to_host_binding(
                    None,
                    "200 OK",
                    json!({"code":0,"data":{
                        "device_session":receipt.expose(), "expires_in":86400,
                    }}),
                )
                .await;
            let (mut stream, headers, _) =
                read_request(&fixture.server, "/oauth2/native:otp").await;
            assert_eq!(
                headers["authorization"],
                format!("Device {}", receipt.expose())
            );
            reply(&mut stream, status, response).await;
        }
    };

    // when
    let flow = async {
        let error = request_code().await.unwrap_err();
        assert_eq!(error.error_code(), 3414);
        request_code().await
    };
    let ((), result) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(auth, flow) })
            .await
            .unwrap();

    // then
    assert_eq!(result.unwrap(), Duration::from_secs(600));
}

/// Native logout uses the last device credential after clearing all local app authority.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_send_native_logout_to_auth_even_when_it_rejects_the_request() {
    use mp_sdk_core::{app_session::BindOptions, readiness::AccountState, HostIdentity};

    for (status, code) in [("200 OK", 0), ("503 Service Unavailable", 1003)] {
        let fixture =
            AppBindingFixture::with_builder(|builder| builder.identity(HostIdentity::Native)).await;
        let ticket = fixture.authorize_with_capabilities(true, &[]).await;
        let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let ((), bound) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                fixture.reply_to_host_binding(
                    None,
                    "200 OK",
                    json!({"code":0,"data":{
                        "device_session": device.expose(), "expires_in": 86400,
                        "user_ref": fixture.user_ref,
                    }})
                ),
                fixture.sdk.bind_app(
                    &fixture.app_id,
                    BindOptions {
                        launch_ticket: &ticket,
                        host_user_token: None,
                    }
                ),
            )
        })
        .await
        .unwrap();
        let bound = bound.unwrap();
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(fixture.sdk.on_host_logout(), async {
                let (mut stream, headers, bytes) =
                    read_request(&fixture.server, "/oauth2/session:logout").await;
                assert!(headers["authorization"] == format!("Device {}", device.expose()));
                assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json!({}));
                assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
                assert!(bound.user_ref().is_err());
                assert!(fixture
                    .sdk
                    .verify_launch_ticket(&ticket, &fixture.app_id)
                    .is_err());
                reply(&mut stream, status, json!({"code": code, "data": {}})).await;
            })
        })
        .await
        .unwrap();
        assert_eq!(
            result.err().map(|error| error.error_code()),
            (code != 0).then_some(code)
        );
    }
}

/// A host can record a distribution event while the platform origin is unreachable.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_persist_distribution_events_before_enrollment_or_network_io() {
    use mp_sdk_core::mini_updates::events::DistEvent;

    // given
    let fixture = AppBindingFixture::new().await;
    let events = fixture.sdk.event_queue(&fixture.app_id).unwrap();

    // when
    let pending = events
        .enqueue(vec![DistEvent {
            app_id: fixture.app_id.clone(),
            event_id: None,
            locale: "zh-CN".into(),
            reason: None,
            scene: "1001".into(),
            ts: chrono::Utc::now().to_rfc3339(),
            r#type: "launch".into(),
            version_code: 1,
        }])
        .await
        .unwrap();

    // then
    assert_eq!(pending, 1);
    assert_eq!(
        fixture
            .sdk
            .event_queue(&fixture.app_id)
            .unwrap()
            .pending_count()
            .await
            .unwrap(),
        1
    );
    assert!(fixture.sdk.event_queue("unresolved_alias").is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fixture.server.accept())
            .await
            .is_err()
    );
}

/// The event outbox persists the server's Retry-After and suppresses early attempts.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_retain_distribution_events_and_defer_flush_after_1005() {
    use mp_sdk_core::mini_updates::events::{DistEvent, EventFlush};

    // given
    let fixture = AppBindingFixture::new().await;
    let events = fixture.sdk.event_queue(&fixture.app_id).unwrap();
    events
        .enqueue(vec![DistEvent {
            app_id: fixture.app_id.clone(),
            event_id: Some("stable-event".into()),
            locale: "zh-CN".into(),
            reason: None,
            scene: "1001".into(),
            ts: chrono::Utc::now().to_rfc3339(),
            r#type: "launch".into(),
            version_code: 7,
        }])
        .await
        .unwrap();
    let before = chrono::Utc::now();
    let peer = async {
        let (mut stream, headers, content) = read_request(&fixture.server, "/v1/dist/events").await;
        assert_eq!(headers["x-host-key"], fixture.host);
        let canonical = format!(
            "POST\n/v1/dist/events\n\n{}\n{}",
            headers["x-host-ts"],
            hex::encode(Sha256::digest(&content)),
        );
        ring::hmac::verify(
            &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, fixture.signing_key.as_slice()),
            canonical.as_bytes(),
            &hex::decode(&headers["x-host-sign"]).unwrap(),
        )
        .unwrap();
        let batch: Value = serde_json::from_slice(&content).unwrap();
        assert_eq!(batch["events"][0]["event_id"], "stable-event");
        assert_eq!(batch["events"][0]["app_id"], fixture.app_id);
        assert_eq!(batch["device"], "application-fixture");
        assert_eq!(batch["dimina"], "4.0.0");
        let body = br#"{"code":1005,"message":"rate limited","data":null}"#;
        let header = format!("HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 17\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    };

    // when
    let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(
            fixture.sdk.flush_events(&fixture.app_id, "4.0.0", "ios"),
            peer
        )
    })
    .await
    .unwrap();
    let EventFlush::Deferred { not_before } = result.unwrap() else {
        panic!("expected Retry-After deferral");
    };

    // then
    assert!(not_before >= before + chrono::Duration::seconds(17));
    assert!(not_before <= chrono::Utc::now() + chrono::Duration::seconds(17));
    assert_eq!(events.pending_count().await.unwrap(), 1);
    assert_eq!(
        fixture
            .sdk
            .flush_events(&fixture.app_id, "4.0.0", "ios")
            .await
            .unwrap(),
        EventFlush::Deferred { not_before },
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fixture.server.accept())
            .await
            .is_err()
    );
}

/// An application removes only acknowledged entries and protects concurrent admissions.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_acknowledge_only_the_claimed_distribution_batch() {
    use mp_sdk_core::mini_updates::events::{DistEvent, EventFlush};

    // given
    let fixture = AppBindingFixture::new().await;
    let queue = fixture.sdk.event_queue(&fixture.app_id).unwrap();
    let event = |id: &str| DistEvent {
        app_id: fixture.app_id.clone(),
        event_id: Some(id.into()),
        locale: "zh-CN".into(),
        reason: None,
        scene: "1001".into(),
        ts: chrono::Utc::now().to_rfc3339(),
        r#type: "launch".into(),
        version_code: 1,
    };
    queue.enqueue(vec![event("old")]).await.unwrap();
    let flush = || fixture.sdk.flush_events(&fixture.app_id, "4", "ios");
    let invalid_ack = async {
        let sent = exchange(
            &fixture.server,
            "/v1/dist/events",
            &fixture.host,
            &fixture.signing_key,
            json!({"accepted": 0, "dropped": 0}),
        )
        .await;
        assert_eq!(sent.body["events"].as_array().unwrap().len(), 1);
        assert_eq!(sent.body["events"][0]["event_id"], "old");
    };

    // when
    let (invalid, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(flush(), invalid_ack)
    })
    .await
    .unwrap();
    assert!(matches!(
        invalid,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::SerializationError(_),
            ..
        })
    ));
    assert_eq!(queue.pending_count().await.unwrap(), 1);
    let peer = async {
        let (mut stream, _, bytes) = read_request(&fixture.server, "/v1/dist/events").await;
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(request["events"][0]["event_id"], "old");
        assert!(matches!(
            flush().await.unwrap(),
            EventFlush::Deferred { .. }
        ));
        assert_eq!(
            queue
                .enqueue(vec![event("arrived-in-flight")])
                .await
                .unwrap(),
            2
        );
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {"accepted": 1, "dropped": 0}}),
        )
        .await;
    };
    let (accepted, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(flush(), peer)
    })
    .await
    .unwrap();

    // then
    assert_eq!(
        accepted.unwrap(),
        EventFlush::Delivered {
            accepted: 1,
            dropped: 0
        }
    );
    assert_eq!(queue.pending_count().await.unwrap(), 1);
    let peer = async {
        let sent = exchange(
            &fixture.server,
            "/v1/dist/events",
            &fixture.host,
            &fixture.signing_key,
            json!({"accepted": 0, "dropped": 1}),
        )
        .await;
        assert_eq!(sent.body["events"].as_array().unwrap().len(), 1);
        assert_eq!(sent.body["events"][0]["event_id"], "arrived-in-flight");
    };
    let (dropped, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(flush(), peer)
    })
    .await
    .unwrap();
    assert_eq!(
        dropped.unwrap(),
        EventFlush::Delivered {
            accepted: 0,
            dropped: 1
        }
    );
    assert_eq!(queue.pending_count().await.unwrap(), 0);
    assert_eq!(flush().await.unwrap(), EventFlush::Empty);
}

/// Foreground polling sends even a single queued record exactly when the virtual interval elapses.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_flush_foreground_events_after_30_seconds_on_the_host_clock() {
    use mp_sdk_core::mini_updates::events::DistEvent;
    use tokio::sync::watch;

    // given
    let fixture = AppBindingFixture::new().await;
    let reporter = fixture
        .sdk
        .event_reporter(&fixture.app_id, "4", "ios")
        .unwrap();
    reporter
        .enqueue(vec![DistEvent {
            app_id: fixture.app_id.clone(),
            event_id: Some("periodic".into()),
            locale: "zh-CN".into(),
            reason: None,
            scene: "1001".into(),
            ts: chrono::Utc::now().to_rfc3339(),
            r#type: "launch".into(),
            version_code: 1,
        }])
        .await
        .unwrap();
    let (lifecycle, foreground) = watch::channel(true);
    let run = reporter.run(foreground);
    tokio::pin!(run);

    // when
    tokio::time::pause();
    tokio::select! {
        biased;
        ended = &mut run => panic!("reporter returned early: {ended:?}"),
        () = tokio::task::yield_now() => {},
    }
    tokio::time::advance(Duration::from_secs(29)).await;
    tokio::select! {
        biased;
        _ = fixture.server.accept() => panic!("periodic request arrived early"),
        ended = &mut run => panic!("reporter returned early: {ended:?}"),
        () = tokio::task::yield_now() => {},
    }
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    let sent = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            ended = &mut run => panic!("reporter returned early: {ended:?}"),
            sent = exchange(&fixture.server, "/v1/dist/events", &fixture.host, &fixture.signing_key,
                json!({"accepted": 1, "dropped": 0})) => sent,
        }
    })
    .await
    .unwrap();

    // then
    assert_eq!(sent.body["events"][0]["event_id"], "periodic");
    drop(lifecycle);
    tokio::time::timeout(Duration::from_secs(3), &mut run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fixture
            .sdk
            .event_queue(&fixture.app_id)
            .unwrap()
            .pending_count()
            .await
            .unwrap(),
        0
    );
}

/// A foreground batch starts at 100 entries and switching to background drains the remainder.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_flush_at_100_events_and_again_on_entering_background() {
    use mp_sdk_core::mini_updates::events::DistEvent;
    use tokio::sync::watch;

    // given
    let fixture = AppBindingFixture::new().await;
    let reporter = fixture
        .sdk
        .event_reporter(&fixture.app_id, "4", "ios")
        .unwrap();
    let queue = fixture.sdk.event_queue(&fixture.app_id).unwrap();
    let (lifecycle, foreground) = watch::channel(true);
    let event = |index: usize| DistEvent {
        app_id: fixture.app_id.clone(),
        event_id: Some(format!("edge-{index}")),
        locale: "zh-CN".into(),
        reason: None,
        scene: "1001".into(),
        ts: chrono::Utc::now().to_rfc3339(),
        r#type: "launch".into(),
        version_code: 1,
    };

    // when / then
    let scenario = async {
        assert_eq!(
            reporter
                .enqueue((1..100).map(event).collect())
                .await
                .unwrap(),
            99
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), fixture.server.accept())
                .await
                .is_err()
        );
        assert_eq!(reporter.enqueue(vec![event(100)]).await.unwrap(), 100);
        let sent = exchange(
            &fixture.server,
            "/v1/dist/events",
            &fixture.host,
            &fixture.signing_key,
            json!({"accepted": 100, "dropped": 0}),
        )
        .await;
        assert_eq!(sent.body["events"].as_array().unwrap().len(), 100);
        assert_eq!(sent.body["events"][0]["event_id"], "edge-1");
        assert_eq!(sent.body["events"][99]["event_id"], "edge-100");
        while queue.pending_count().await.unwrap() != 0 {
            tokio::task::yield_now().await;
        }

        assert_eq!(reporter.enqueue(vec![event(101)]).await.unwrap(), 1);
        lifecycle.send(false).unwrap();
        let sent = exchange(
            &fixture.server,
            "/v1/dist/events",
            &fixture.host,
            &fixture.signing_key,
            json!({"accepted": 1, "dropped": 0}),
        )
        .await;
        assert_eq!(sent.body["events"][0]["event_id"], "edge-101");
        while queue.pending_count().await.unwrap() != 0 {
            tokio::task::yield_now().await;
        }

        assert_eq!(
            reporter
                .enqueue((102..202).map(event).collect())
                .await
                .unwrap(),
            100
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), fixture.server.accept())
                .await
                .is_err()
        );
        drop(lifecycle);
    };
    let (run, ()) = tokio::time::timeout(Duration::from_secs(6), async {
        tokio::join!(reporter.run(foreground), scenario)
    })
    .await
    .unwrap();
    run.unwrap();
    assert_eq!(queue.pending_count().await.unwrap(), 100);
}

/// The reporter resumes at the server-provided deadline rather than at the 30-second tick.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_replay_the_same_event_ids_when_reporter_retry_after_elapses() {
    use mp_sdk_core::mini_updates::events::DistEvent;
    use tokio::sync::watch;

    // given
    let fixture = AppBindingFixture::new().await;
    let reporter = fixture
        .sdk
        .event_reporter(&fixture.app_id, "4", "ios")
        .unwrap();
    let queue = fixture.sdk.event_queue(&fixture.app_id).unwrap();
    reporter
        .enqueue(
            (0..100)
                .map(|index| DistEvent {
                    app_id: fixture.app_id.clone(),
                    event_id: Some(format!("retry-{index}")),
                    locale: "zh-CN".into(),
                    reason: None,
                    scene: "1001".into(),
                    ts: chrono::Utc::now().to_rfc3339(),
                    r#type: "launch".into(),
                    version_code: 1,
                })
                .collect(),
        )
        .await
        .unwrap();
    let (lifecycle, foreground) = watch::channel(true);

    // when / then
    let peer = async {
        let (mut stream, _, bytes) = read_request(&fixture.server, "/v1/dist/events").await;
        let original: Value = serde_json::from_slice(&bytes).unwrap();
        let body = br#"{"code":1005,"message":"rate limited","data":null}"#;
        let header = format!("HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let replied_at = tokio::time::Instant::now();
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        drop(stream);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), fixture.server.accept())
                .await
                .is_err()
        );
        let replay = exchange(
            &fixture.server,
            "/v1/dist/events",
            &fixture.host,
            &fixture.signing_key,
            json!({"accepted": 100, "dropped": 0}),
        )
        .await;
        assert!(replied_at.elapsed() >= Duration::from_secs(1));
        assert_eq!(replay.body["events"], original["events"]);
        assert_ne!(replay.body["request_id"], original["request_id"]);
        while queue.pending_count().await.unwrap() != 0 {
            tokio::task::yield_now().await;
        }
        drop(lifecycle);
    };
    let (run, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(reporter.run(foreground), peer)
    })
    .await
    .unwrap();
    run.unwrap();
}

/// A device rejection leaves the ticket usable only for the auth bridge until rebinding.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_allow_only_auth_bridge_calls_when_device_requires_reauthentication() {
    use mp_sdk_core::{app_session::BindOptions, readiness::AccountState};

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture
        .authorize_for_release(true, &["im"], Some((1, "1.0.0")), None)
        .await;
    let invoke = |module, event| {
        let data = json!({"__mp": {
            "v": 1, "appId": fixture.app_id, "ticket": ticket, "rid": uuid::Uuid::now_v7()
        }});
        fixture
            .sdk
            .bridge_invoke(module, event, &data.to_string(), Some(&fixture.app_id))
    };
    let bind = || {
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: Some(fixture.host_user.expose()),
            },
        )
    };
    let info = || invoke("MPUpdate", "MPUpdate.getLaunchInfo");
    assert_eq!(info().unwrap()["version_code"], 1);

    tokio::time::timeout(Duration::from_secs(5), async {
        let auth = invoke("MPAuth", "MPAuth.watch").unwrap();
        let mut events = fixture
            .sdk
            .bridge_subscribe("MPAuth", &ticket, Some(&fixture.app_id))
            .unwrap();
        let initial = serde_json::to_value(events.next().await.unwrap()).unwrap();
        assert_eq!(initial["sub"], auth["sub"]);
        assert_eq!(initial["payload"]["account_state"], "unbound");

        let ((), rejected) = tokio::join!(
            fixture.reply_to_binding(
                "401 Unauthorized",
                json!({"code":3414, "message":"device session invalid"}),
            ),
            bind(),
        );
        assert_eq!(rejected.unwrap_err().error_code(), 3414);
        assert_eq!(
            fixture.sdk.readiness().account,
            AccountState::ReauthRequired
        );

        assert_eq!(info().unwrap_err().error_code(), 9011);
        let rejected_stream = fixture
            .sdk
            .bridge_subscribe("MPUpdate", &ticket, Some(&fixture.app_id))
            .err()
            .expect("only the auth stream may attach");
        assert_eq!(rejected_stream.error_code(), 9011);

        let event = serde_json::to_value(events.next().await.unwrap()).unwrap();
        assert_eq!(event["sub"], auth["sub"]);
        assert_eq!(event["payload"]["account_state"], "reauth_required");
        assert_eq!(event["payload"]["scopes"], json!([]));

        let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let rotated = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
        let (refreshed, ()) = tokio::join!(
            biased;
            fixture.sdk.update_host_user_token(rotated.expose().to_owned()),
            async {
                assert_eq!(info().unwrap_err().error_code(), 9011);
                fixture
                    .reply_to_host_binding(
                        Some(rotated.expose()),
                        "200 OK",
                        json!({"code": 0, "data": {
                            "device_session": device.expose(), "expires_in": 86400,
                            "user_ref": fixture.user_ref,
                        }}),
                    )
                    .await;
            },
        );
        refreshed.unwrap();
        let event = serde_json::to_value(events.next().await.unwrap()).unwrap();
        assert_eq!(event["payload"]["account_state"], "unbound");
        let rebound = fixture
            .sdk
            .bind_app(
                &fixture.app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: Some(rotated.expose()),
                },
            )
            .await
            .unwrap();
        assert_eq!(rebound.user_ref().unwrap(), fixture.user_ref);
        assert_eq!(fixture.sdk.readiness().account, AccountState::Authenticated);
        let event = serde_json::to_value(events.next().await.unwrap()).unwrap();
        assert_eq!(event["payload"]["account_state"], "authenticated");
        assert_eq!(info().unwrap()["version_code"], 1);
    })
    .await
    .expect("the rejected attempt and recovery should finish");
}

/// A launch grant cannot activate Store when the trusted host has disabled it.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_deny_store_in_a_host_that_did_not_enable_it() {
    use mp_sdk_core::{readiness::StoreState, ModuleSet, SdkModule};

    tokio::time::timeout(Duration::from_secs(8), async {
        let fixture = AppBindingFixture::with_builder(|builder| {
            builder.modules(ModuleSet::empty().with(SdkModule::Updates))
        })
        .await;
        let ticket = fixture.authorize_with_capabilities(true, &["store"]).await;
        let token = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let ((), session) = tokio::join!(
            fixture.reply_to_binding(
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": token.expose(), "expires_in": 86400,
                    "user_ref": fixture.user_ref,
                }}),
            ),
            fixture.sdk.bind_app(
                &fixture.app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: Some(fixture.host_user.expose()),
                },
            ),
        );
        let session = session.unwrap();
        let request = json!({"__mp": {
            "v": 1, "appId": fixture.app_id, "ticket": ticket,
            "rid": uuid::Uuid::now_v7(),
        }})
        .to_string();

        let disabled = session
            .store()
            .err()
            .expect("host-disabled Store must reject");
        assert_eq!(disabled.error_code(), 9012);
        assert_eq!(session.readiness().unwrap().store, StoreState::Disabled);
        let hello = fixture
            .sdk
            .bridge_invoke("MPAuth", "MPAuth.__hello", &request, None)
            .unwrap();
        assert!(hello["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("MPUpdate")));
        assert!(!hello["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("MPStore")));
        let error = fixture
            .sdk
            .bridge_invoke("MPStore", "MPStore.__hello", &request, None)
            .unwrap_err();
        assert_eq!(error.error_code(), 9012);
        assert_eq!(
            error.to_failure_body("MPStore.__hello")["details"]["reason"],
            "disabled_by_host"
        );
    })
    .await
    .expect("the local binding fixture must finish");
}

/// A configured gateway and a launch grant cannot override a disabled IM module.
#[cfg(all(feature = "updates", feature = "im"))]
#[tokio::test]
async fn should_refuse_wire2_credentials_when_the_host_disables_im() {
    use mp_sdk_core::{readiness::ImState, ModuleSet, SdkModule};

    tokio::time::timeout(Duration::from_secs(8), async {
        let fixture = AppBindingFixture::with_builder(|builder| {
            builder
                .modules(ModuleSet::empty().with(SdkModule::Updates))
                .im_wire2("sample-host", [29; 32])
        })
        .await;
        let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let session = fixture.bind_launch(Some(&device), &["im"]).await;

        let error = tokio::select! {
            biased;
            request = fixture.server.accept() => panic!("host-disabled IM contacted Auth: {request:?}"),
            result = session.im() => result.err().expect("host-disabled IM must reject"),
        };
        assert_eq!(error.error_code(), 9012);
        assert_eq!(session.readiness().unwrap().im, ImState::Disabled);
    })
    .await
    .expect("the local binding fixture must finish");
}

/// Uses the same KV key in two applications and two independent SDK roots.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_isolate_app_session_kv_across_apps_and_foundations() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut first = AppBindingFixture::new().await;
        let second = AppBindingFixture::new().await;
        let first_app = first.app_id.clone();
        let first_device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let second_device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let a = first
            .bind_launch(Some(&first_device), &["store"])
            .await
            .store()
            .unwrap();
        let c = second
            .bind_launch(Some(&second_device), &["store"])
            .await
            .store()
            .unwrap();
        first.app_id = PublicIdKind::MiniApp.encode(434);
        let sibling = first.bind_launch(None, &["store"]).await;
        assert_eq!(
            sibling.readiness().unwrap().store,
            mp_sdk_core::readiness::StoreState::Ready
        );
        let b = sibling.store().unwrap();
        let restricted = first.bind_launch(None, &[]).await;
        assert_eq!(
            restricted.readiness().unwrap().store,
            mp_sdk_core::readiness::StoreState::Disabled
        );
        assert_eq!(restricted.store().err().unwrap().error_code(), 3004);

        let key = "same::key";
        a.set(key, b"first-a".to_vec(), None).await.unwrap();
        b.set(key, b"first-b".to_vec(), None).await.unwrap();
        c.set(key, b"second-a".to_vec(), None).await.unwrap();
        assert_eq!(
            a.get(key).await.unwrap().as_deref(),
            Some(b"first-a".as_slice())
        );
        assert_eq!(
            b.get(key).await.unwrap().as_deref(),
            Some(b"first-b".as_slice())
        );
        assert_eq!(
            c.get(key).await.unwrap().as_deref(),
            Some(b"second-a".as_slice())
        );
        a.set("expired", b"discard".to_vec(), Some(0))
            .await
            .unwrap();
        assert!(a.get("expired").await.unwrap().is_none());
        a.set("remove", b"discard".to_vec(), None).await.unwrap();
        a.delete("remove").await.unwrap();
        assert!(a.get("remove").await.unwrap().is_none());

        first.sdk.unbind_app(&first_app, true).await.unwrap();
        assert_eq!(a.get(key).await.unwrap_err().error_code(), 9010);
        first.app_id = first_app.clone();
        let reopened = first.bind_launch(None, &["store"]).await.store().unwrap();
        assert_eq!(
            reopened.get(key).await.unwrap().as_deref(),
            Some(b"first-a".as_slice())
        );
        first.sdk.unbind_app(&first_app, false).await.unwrap();
        let cleared = first.bind_launch(None, &["store"]).await.store().unwrap();
        assert!(cleared.get(key).await.unwrap().is_none());
        assert_eq!(
            b.get(key).await.unwrap().as_deref(),
            Some(b"first-b".as_slice())
        );
        assert_eq!(
            c.get(key).await.unwrap().as_deref(),
            Some(b"second-a".as_slice())
        );
    })
    .await
    .expect("the isolated storage operations should finish");
}

/// Pages live values without treating SQL wildcard characters as patterns.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_page_only_live_store_entries_with_a_literal_prefix() {
    let mut fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let store = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    for (key, ttl) in [
        ("draft%_a", None),
        ("draft%_b", Some(0)),
        ("draft%_c", None),
        ("draftXYd", None),
    ] {
        store.set(key, key.as_bytes().to_vec(), ttl).await.unwrap();
    }

    let first = store.query("draft%_", 1, None).await.unwrap();
    let [item] = first.items.as_slice() else {
        panic!("expected one live entry");
    };
    assert_eq!(item.key, "draft%_a");
    assert_eq!(item.value, b"draft%_a");
    assert!(item.updated_at_ms > 0);
    let cursor = first.next_cursor.as_deref().unwrap();
    let second = store.query("draft%_", 1, Some(cursor)).await.unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|item| item.key.as_str())
            .collect::<Vec<_>>(),
        ["draft%_c"]
    );
    assert!(second.next_cursor.is_none());
    assert!(matches!(
        store.query("draft", 1, Some(cursor)).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        })
    ));
}

/// Store writes through a previous binding cannot mutate a newer generation's data.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_return_9022_for_store_writes_through_a_replaced_binding() {
    let fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let first = fixture.bind_launch(Some(&device), &["store"]).await;
    let stale = first.store().unwrap();
    stale
        .set("draft", b"original".to_vec(), None)
        .await
        .unwrap();
    fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    assert_eq!(stale.delete("draft").await.unwrap_err().error_code(), 9010);

    let second = fixture.bind_launch(None, &["store"]).await;
    assert!(second.epoch() > first.epoch());
    let current = second.store().unwrap();
    for error in [
        stale
            .set("draft", b"stale".to_vec(), None)
            .await
            .unwrap_err(),
        stale.delete("draft").await.unwrap_err(),
        stale.clear().await.unwrap_err(),
    ] {
        assert_eq!(error.error_code(), 9022);
        let info = error.local_error().unwrap();
        assert_eq!(info.error_key, "sdk.store_epoch_fenced");
        assert!(!info.retryable);
    }
    assert_eq!(stale.get("draft").await.unwrap_err().error_code(), 9010);
    assert_eq!(
        current.get("draft").await.unwrap().as_deref(),
        Some(b"original".as_slice())
    );
    fixture.sdk.shutdown().await.unwrap();
}

/// In-memory Store data follows the app across kept bindings and is cleared only for that app.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_keep_memory_store_through_rebind_and_clear_only_the_unbound_app() {
    use mp_sdk_core::app_store::AppStoreBackend;

    let mut fixture = AppBindingFixture::with_builder(|builder| {
        builder
            .store_backend(AppStoreBackend::Memory)
            .store_limit_bytes(8)
    })
    .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let app_id = fixture.app_id.clone();
    let session = fixture.bind_launch(Some(&device), &["store"]).await;
    let database = session
        .namespace()
        .file_dir(fixture.sdk.storage_root())
        .join("app-kv.sqlite3");
    let store = session.store().unwrap();
    store.set("key", vec![1; 5], None).await.unwrap();
    assert_eq!(store.info().await.unwrap().bytes, 8);
    assert_eq!(
        store
            .set("extra", vec![0], None)
            .await
            .unwrap_err()
            .error_code(),
        1304
    );
    assert!(!database.exists());

    fixture.app_id = PublicIdKind::MiniApp.encode(434);
    let other = fixture.bind_launch(None, &["store"]).await.store().unwrap();
    assert_eq!(other.get("key").await.unwrap(), None);
    other.set("key", vec![2], None).await.unwrap();

    fixture.app_id = app_id.clone();
    fixture.sdk.unbind_app(&app_id, true).await.unwrap();
    assert_eq!(store.get("key").await.unwrap_err().error_code(), 9010);
    let reopened = fixture.bind_launch(None, &["store"]).await.store().unwrap();
    assert_eq!(reopened.get("key").await.unwrap(), Some(vec![1; 5]));
    fixture.sdk.unbind_app(&app_id, false).await.unwrap();
    let cleared = fixture.bind_launch(None, &["store"]).await.store().unwrap();
    assert_eq!(cleared.get("key").await.unwrap(), None);
    assert_eq!(other.get("key").await.unwrap(), Some(vec![2]));
    assert!(!database.exists());
    fixture.sdk.shutdown().await.unwrap();
}

/// A memory-only instance sees no persistent keys and leaves SQLite data available after restart.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_reopen_persistent_store_unchanged_after_using_memory_on_the_same_root() {
    use mp_sdk_core::app_store::AppStoreBackend;

    async fn restart(fixture: &mut AppBindingFixture, backend: AppStoreBackend) {
        fixture.sdk.shutdown().await.unwrap();
        fixture.sdk = MpSdkBuilder::new(fixture.restart_config())
            .device("application-fixture", "ios", fixture.signer.clone())
            .store_backend(backend)
            .build()
            .await
            .unwrap();
    }

    let mut fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let persistent = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    persistent.set("key", vec![1], None).await.unwrap();

    restart(&mut fixture, AppStoreBackend::Memory).await;
    let memory = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    assert_eq!(memory.get("key").await.unwrap(), None);
    memory.set("key", vec![2], None).await.unwrap();

    restart(&mut fixture, AppStoreBackend::Sqlite).await;
    let persistent = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    assert_eq!(persistent.get("key").await.unwrap(), Some(vec![1]));

    restart(&mut fixture, AppStoreBackend::Memory).await;
    let memory = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    assert_eq!(memory.get("key").await.unwrap(), None);
    fixture.sdk.shutdown().await.unwrap();
}

/// A corrupt database produces local storage metadata and leaves the bytes available for recovery.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_return_local_storage_metadata_when_the_database_is_corrupt() {
    let fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let session = fixture.bind_launch(Some(&device), &["store"]).await;
    let directory = session.namespace().file_dir(fixture.sdk.storage_root());
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("app-kv.sqlite3");
    let invalid_database = b"fixture database with invalid header";
    std::fs::write(&database, invalid_database).unwrap();
    let error = session.store().unwrap().get("key").await.unwrap_err();
    let info = error.local_error().unwrap();
    assert_eq!(info.code, 9020);
    assert_eq!(info.error_key, "sdk.storage_error");
    assert!(!info.retryable);
    assert_eq!(std::fs::read(&database).unwrap(), invalid_database);
    fixture.sdk.shutdown().await.unwrap();
}

/// Enforces the default logical Store limit without deleting existing values.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_reject_store_growth_at_the_default_quota() {
    let fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let store = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    let limit = 10 * 1024 * 1024;
    let key = "existing";
    store
        .set(key, vec![0; limit - key.len()], None)
        .await
        .unwrap();

    let error = store.set("extra", vec![1], None).await.unwrap_err();

    assert_eq!(error.error_code(), 1304);
    assert_eq!(
        error.record().details.as_ref().unwrap()["quota"],
        json!({
            "name": "store_bytes", "limit": limit, "used": limit,
        })
    );
    assert_eq!(store.get("extra").await.unwrap(), None);
    let info = store.info().await.unwrap();
    assert_eq!(
        (info.keys, info.bytes, info.limit_bytes),
        (1, limit as u64, limit as u64)
    );
    fixture.sdk.shutdown().await.unwrap();
}

/// Replacement and expiry free logical bytes without affecting a different app's allowance.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_reuse_store_quota_after_replacement_expiry_and_delete() {
    let mut fixture = AppBindingFixture::with_builder(|builder| builder.store_limit_bytes(8)).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let store = fixture
        .bind_launch(Some(&device), &["store"])
        .await
        .store()
        .unwrap();
    fixture.app_id = PublicIdKind::MiniApp.encode(434);
    let other = fixture.bind_launch(None, &["store"]).await.store().unwrap();
    store.set("a", vec![0; 7], None).await.unwrap();
    store.set("é", vec![1; 8], Some(0)).await.unwrap();
    assert_eq!(store.info().await.unwrap().bytes, 8);
    assert_eq!(
        store
            .set("a", vec![0; 8], None)
            .await
            .unwrap_err()
            .error_code(),
        1304
    );
    assert_eq!(store.get("a").await.unwrap(), Some(vec![0; 7]));
    store.set("a", vec![0; 3], None).await.unwrap();
    store.set("é", vec![1; 2], None).await.unwrap();
    let info = store.info().await.unwrap();
    assert_eq!((info.keys, info.bytes, info.limit_bytes), (2, 8, 8));
    other.set("x", vec![2; 7], None).await.unwrap();
    store.delete("a").await.unwrap();
    assert_eq!(store.info().await.unwrap().bytes, 4);
    assert_eq!(other.info().await.unwrap().bytes, 8);
    fixture.sdk.shutdown().await.unwrap();
}

/// Clears all records for one app, with existing handles for other apps still usable.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_clear_only_the_current_app_store_and_count_removed_rows() {
    let mut fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let session = fixture.bind_launch(Some(&device), &["store"]).await;
    let first = session.store().unwrap();
    fixture.app_id = PublicIdKind::MiniApp.encode(434);
    let second = fixture.bind_launch(None, &["store"]).await.store().unwrap();
    first.set("shared", vec![1], None).await.unwrap();
    first.set("expired", vec![1], Some(0)).await.unwrap();
    second.set("shared", vec![2], None).await.unwrap();

    assert_eq!(first.clear().await.unwrap(), 2);
    assert!(first.query("", 0, None).await.unwrap().items.is_empty());
    assert_eq!(first.clear().await.unwrap(), 0);
    assert_eq!(second.get("shared").await.unwrap(), Some(vec![2]));
    fixture.sdk.on_host_logout().await.unwrap();
    assert_eq!(first.clear().await.unwrap_err().error_code(), 9010);
}

/// An identical OAuth scope is independently granted and cached by app and instance.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_isolate_equal_scope_tokens_across_applications_and_foundations() {
    use mp_sdk_core::app_token::{AppAccessToken, AppTokenProvider};

    /// Serves one PKCE exchange for a specific app and device session.
    async fn grant(
        fixture: &AppBindingFixture,
        provider: &AppTokenProvider,
        app_id: &str,
        device: &OpaqueToken,
    ) -> Arc<AppAccessToken> {
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let client_id = format!("{app_id}.sdk");
        let authorization = format!("Device {}", device.expose());
        let peer = async {
            let (mut stream, headers, bytes) =
                read_request(&fixture.server, "/oauth2/authorize").await;
            assert!(headers["authorization"] == authorization);
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["client_id"], client_id);
            assert_eq!(body["scope"], "openid");
            reply(
                &mut stream,
                "200 OK",
                json!({"code": 0, "data": {
                    "status": "code", "code": code.expose(), "expires_in": 60,
                }}),
            )
            .await;
            let (mut stream, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == authorization);
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert_eq!(fields["client_id"], client_id);
            assert!(fields["code"] == code.expose());
            assert_eq!(
                URL_SAFE_NO_PAD.encode(Sha256::digest(&fields["code_verifier"])),
                body["code_challenge"]
            );
            reply(
                &mut stream,
                "200 OK",
                json!({
                    "access_token": access.expose(), "token_type": "Bearer",
                    "scope": "openid", "expires_in": 900,
                }),
            )
            .await;
        };
        let ((), receipt) = tokio::join!(peer, provider.current());
        let receipt = receipt.unwrap();
        assert!(receipt.access_token() == access.expose());
        receipt
    }

    tokio::time::timeout(Duration::from_secs(8), async {
        let mut first = AppBindingFixture::new().await;
        let second = AppBindingFixture::new().await;
        let canonical = first.app_id.clone();
        let first_device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let second_device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let a = first
            .bind_launch(Some(&first_device), &[])
            .await
            .token_provider(&["openid"])
            .unwrap();
        let c = second
            .bind_launch(Some(&second_device), &[])
            .await
            .token_provider(&["openid"])
            .unwrap();
        first.app_id = PublicIdKind::MiniApp.encode(434);
        let b = first
            .bind_launch(None, &[])
            .await
            .token_provider(&["openid"])
            .unwrap();
        let token_a = grant(&first, &a, &canonical, &first_device).await;
        let token_b = grant(&first, &b, &first.app_id, &first_device).await;
        let token_c = grant(&second, &c, &canonical, &second_device).await;

        assert!(Arc::ptr_eq(&a.current().await.unwrap(), &token_a));
        assert!(Arc::ptr_eq(&b.current().await.unwrap(), &token_b));
        assert!(Arc::ptr_eq(&c.current().await.unwrap(), &token_c));
        for other in [&b, &c] {
            assert_eq!(
                other
                    .refresh_expired(&token_a)
                    .await
                    .unwrap_err()
                    .error_code(),
                9010
            );
        }
        first.sdk.unbind_app(&canonical, true).await.unwrap();
        assert_eq!(a.current().await.unwrap_err().error_code(), 9010);
        assert!(Arc::ptr_eq(&b.current().await.unwrap(), &token_b));
        first.sdk.on_host_logout().await.unwrap();
        assert_eq!(b.current().await.unwrap_err().error_code(), 9010);
        assert!(Arc::ptr_eq(&c.current().await.unwrap(), &token_c));
    })
    .await
    .expect("independent credential exchanges should finish");
}

/// A lost response leaves the exact queued batch available after rebinding the app.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_replay_store_batch_after_reopening_the_binding() {
    verify_store_batch_replay(mp_sdk_core::app_store::AppStoreBackend::Sqlite).await;
}

/// A kept in-memory Store replays the exact same batch after a lost response and rebinding.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_replay_memory_store_batch_after_reopening_the_binding() {
    verify_store_batch_replay(mp_sdk_core::app_store::AppStoreBackend::Memory).await;
}

/// Runs the same authenticated batch replay contract for both native backends.
#[cfg(all(feature = "updates", feature = "store"))]
async fn verify_store_batch_replay(backend: mp_sdk_core::app_store::AppStoreBackend) {
    let fixture = AppBindingFixture::with_builder(|builder| builder.store_backend(backend)).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let bind = |enroll| {
        let fixture = &fixture;
        let device = &device;
        async move {
            let ticket = fixture
                .authorize_for_scopes(
                    &fixture.app_id,
                    enroll,
                    &["store"],
                    None,
                    None,
                    &["store.sync"],
                )
                .await;
            let app = fixture.sdk.bind_app(
                &fixture.app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: Some(fixture.host_user.expose()),
                },
            );
            if enroll {
                let (bound, ()) =
                    tokio::join!(app, fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session": device.expose(), "expires_in": 86400,"user_ref":fixture.user_ref
            }})));
                bound.unwrap().store().unwrap()
            } else {
                app.await.unwrap().store().unwrap()
            }
        }
    };
    let store = bind(true).await;
    store.set("draft", vec![0, 231], None).await.unwrap();

    let peer = || async {
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let (mut stream, _, body) = read_request(&fixture.server, "/oauth2/authorize").await;
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["scope"],
            "store.sync"
        );
        reply(
            &mut stream,
            "200 OK",
            json!({"code":0,"data":{"status":"code","code":code.expose(),"expires_in":60}}),
        )
        .await;
        let (mut stream, _, _) = read_request(&fixture.server, "/oauth2/token").await;
        reply(&mut stream,"200 OK",json!({"access_token":access.expose(),"token_type":"Bearer","scope":"store.sync","expires_in":900})).await;
        let (stream, headers, body) = read_request(&fixture.server, "/v1/open/store:push").await;
        assert_eq!(
            headers["authorization"],
            format!("Bearer {}", access.expose())
        );
        (stream, headers["x-request-id"].clone(), body)
    };
    tokio::time::timeout(Duration::from_secs(12), async {
        let interrupted = async {
            let (stream, id, body) = peer().await;
            drop(stream);
            (id, body)
        };
        let (result, (id, body)) = tokio::join!(store.sync(), interrupted);
        assert!(result.is_err());
        fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
        let reopened = bind(false).await;
        assert_eq!(reopened.get("draft").await.unwrap(), Some(vec![0, 231]));

        let replay = async {
            let (mut stream, resent_id, resent) = peer().await;
            assert_eq!(resent_id,id);
            assert_eq!(resent,body);
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["items"][0]["base_version"], 0);
            assert_eq!(request["items"][0]["key"], "draft");
            reply(&mut stream,"200 OK",json!({"code":0,"data":{"applied":[],"conflicts":[{"key":"draft","server_version":1,"server_value":"earlier"}]}})).await;
            let (mut stream, retry, body) = read_request(&fixture.server,"/v1/open/store:push").await;
            assert_ne!(retry["x-request-id"], id);
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["items"][0]["base_version"], 1);
            reply(&mut stream,"200 OK",json!({"code":0,"data":{"applied":[{"key":"draft","version":2}],"conflicts":[]}})).await;
            let (mut stream, _, _) = signed_host::read_request_with_method(&fixture.server,"GET","/v1/open/store?since=0").await;
            reply(&mut stream,"200 OK",json!({"code":0,"data":{"items":[{"key":"remote","value":{"enabled":true},"deleted":false,"version":3}],"next_since":3,"has_more":false}})).await;
        };
        let (result, ()) = tokio::join!(reopened.sync(), replay);
        let report = result.unwrap();
        assert_eq!((report.pushed,report.pulled,report.conflicts),(1,1,1));
        assert_eq!(reopened.get("remote").await.unwrap().as_deref(),Some(br#"{"enabled":true}"#.as_slice()));
        assert_eq!(reopened.get("__conflict::draft").await.unwrap().as_deref(),Some(br#""earlier""#.as_slice()));
        assert_eq!(reopened.get("draft").await.unwrap(),Some(vec![0,231]));
        let poll = async {
            let (mut stream, _, _) = signed_host::read_request_with_method(&fixture.server,"GET","/v1/open/store?since=3").await;
            reply(&mut stream,"200 OK",json!({"code":0,"data":{"items":[{"key":"remote","value":null,"deleted":true,"version":4}],"next_since":4,"has_more":false}})).await;
        };
        let (result, ()) = tokio::join!(reopened.sync(), poll);
        assert_eq!(result.unwrap().pulled, 1);
        assert!(reopened.get("remote").await.unwrap().is_none());
    }).await.expect("Store replay must finish on the loopback issuer");
}

/// A second account in the same SDK root cannot read the first account's cloud Store or the legacy local Store.
#[cfg(all(feature = "updates", feature = "store"))]
#[tokio::test]
async fn should_keep_cloud_store_values_with_their_bound_account() {
    async fn bind_cloud(
        fixture: &AppBindingFixture,
        enroll: bool,
    ) -> mp_sdk_core::app_store::StoreClient {
        let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
        let ticket = fixture
            .authorize_for_scopes(
                &fixture.app_id,
                enroll,
                &["store"],
                None,
                None,
                &["store.sync"],
            )
            .await;
        let (bound, ()) = tokio::join!(fixture.sdk.bind_app(&fixture.app_id, BindOptions {
            launch_ticket: &ticket, host_user_token: Some(fixture.host_user.expose())
        }), fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
            "device_session": device.expose(), "expires_in": 86400, "user_ref":fixture.user_ref
        }})));
        bound.unwrap().store().unwrap()
    }
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut fixture = AppBindingFixture::new().await;
        let first = bind_cloud(&fixture, true).await;
        first.set("draft", vec![4], None).await.unwrap();
        let legacy = fixture.bind_launch(None, &["store"]).await.store().unwrap();
        legacy.set("legacy", vec![5], None).await.unwrap();
        assert_eq!(first.get("legacy").await.unwrap(), None);
        assert_eq!(legacy.sync().await.unwrap_err().error_code(), 3413);
        fixture.sdk.on_host_logout().await.unwrap();
        fixture.user_ref = PublicIdKind::EndUser.encode(42133);
        fixture.host_user = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
        let second = bind_cloud(&fixture, false).await;
        assert_eq!(second.get("draft").await.unwrap(), None);
        assert_eq!(second.get("legacy").await.unwrap(), None);
        assert_eq!(first.get("draft").await.unwrap_err().error_code(), 9010);
        assert!(second.query("", 0, None).await.unwrap().items.is_empty());
    })
    .await
    .expect("bound account isolation must finish on the loopback issuer");
}

/// Obtains a fresh app bearer after 1101 and projects only the requested UserInfo fields.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_read_userinfo_with_a_fresh_bearer_and_drop_unrequested_claims() {
    let mut fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let app = fixture.bind_launch(Some(&device), &[]).await;
    let simulate = async {
        for attempt in 0..2 {
            let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
            let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
            let (mut stream, headers, data) =
                read_request(&fixture.server, "/oauth2/authorize").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let request: Value = serde_json::from_slice(&data).unwrap();
            assert_eq!(request["scope"], "openid");
            reply(
                &mut stream,
                "200 OK",
                json!({"code":0,"data":{
                    "status":"code","code":code.expose(),"expires_in":60
                }}),
            )
            .await;
            let (mut stream, headers, _) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            reply(&mut stream, "200 OK", json!({
                "access_token":access.expose(),"token_type":"Bearer","scope":"openid","expires_in":900
            })).await;
            let (mut stream, headers, bytes) =
                signed_host::read_request_with_method(&fixture.server, "GET", "/oauth2/userinfo")
                    .await;
            assert!(headers["authorization"] == format!("Bearer {}", access.expose()));
            assert_eq!(
                headers.get("x-sdk-version").map(String::as_str),
                Some(env!("CARGO_PKG_VERSION"))
            );
            assert!(bytes.is_empty());
            if attempt == 0 {
                reply(&mut stream, "401 Unauthorized", json!({"code":1101})).await;
            } else {
                reply(
                    &mut stream,
                    "200 OK",
                    json!({
                        "sub":"o_fixture_profile","name":"Unexpected profile",
                        "phone_number":"+12025550123","email":"fixture@example.test"
                    }),
                )
                .await;
            }
        }
    };
    let ((), profile) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(simulate, app.get_user_info(&[]))
    })
    .await
    .unwrap();
    let profile = profile.unwrap();
    assert_eq!(profile.openid, "o_fixture_profile");
    assert!(profile.nickname.is_none());
    assert!(profile.phone_number.is_none());
    assert!(profile.email.is_none());
}

/// Retains the quota rejection and retries completion with a new app-scoped write grant.
#[cfg(all(feature = "file", feature = "updates"))]
#[tokio::test]
async fn open_file_upload_uses_the_app_write_grant_and_preserves_quota_errors() {
    let fixture = AppBindingFixture::new().await;
    let storage = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let object = format!("http://{}", storage.local_addr().unwrap());
    let file_ref = PublicIdKind::File.encode(834);
    let complete_path = format!("/v1/open/files/{file_ref}:complete");
    let ticket = fixture
        .authorize_for_scopes(
            &fixture.app_id,
            true,
            &["file"],
            None,
            None,
            &["file.write"],
        )
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), app) = tokio::join!(
        fixture.reply_to_binding(
            "200 OK",
            json!({"code": 0, "data": {
                "device_session": device.expose(), "expires_in": 86400,
                "user_ref": fixture.user_ref,
            }}),
        ),
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: Some(fixture.host_user.expose()),
            },
        ),
    );
    let app = app.unwrap();
    let issue_bearer = async |access: &OpaqueToken| {
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let (mut stream, headers, body) = read_request(&fixture.server, "/oauth2/authorize").await;
        assert_eq!(
            headers["authorization"],
            format!("Device {}", device.expose())
        );
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["scope"], "file.write");
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "status": "code", "code": code.expose(), "expires_in": 60,
            }}),
        )
        .await;
        let (mut stream, _, _) = read_request(&fixture.server, "/oauth2/token").await;
        reply(
            &mut stream,
            "200 OK",
            json!({
                "access_token": access.expose(), "token_type": "Bearer",
                "scope": "file.write", "expires_in": 900,
            }),
        )
        .await;
    };
    let exchange = async {
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        issue_bearer(&access).await;
        let (mut stream, headers, _) =
            read_request(&fixture.server, "/v1/open/files:presign").await;
        assert_eq!(
            headers["authorization"],
            format!("Bearer {}", access.expose())
        );
        reply(
            &mut stream,
            "403 Forbidden",
            json!({
                "code": 3700, "request_id": "file-quota-fixture", "details": {"left_bytes": 0},
            }),
        )
        .await;

        let (mut stream, headers, _) =
            read_request(&fixture.server, "/v1/open/files:presign").await;
        assert_eq!(
            headers["authorization"],
            format!("Bearer {}", access.expose())
        );
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": "fixture-upload-session",
                "complete_url": complete_path,
                "parts": [{"n": 1, "url": format!("{object}/upload")}],
            }}),
        )
        .await;
        let (mut stream, headers, data) =
            signed_host::read_request_with_method(&storage, "PUT", "/upload").await;
        assert!(!headers.contains_key("authorization"));
        assert_eq!(data, b"data");
        stream.write_all(
            b"HTTP/1.1 200 OK\r\nETag: \"part-one\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ).await.unwrap();

        let (mut stream, headers, body) = read_request(&fixture.server, &complete_path).await;
        assert_eq!(
            headers["authorization"],
            format!("Bearer {}", access.expose())
        );
        let request_id = &headers["x-request-id"];
        let receipts: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(receipts["etags"], json!(["\"part-one\""]));
        reply(&mut stream, "401 Unauthorized", json!({"code": 1101})).await;

        let refreshed = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        issue_bearer(&refreshed).await;
        let (mut stream, headers, replay) = read_request(&fixture.server, &complete_path).await;
        assert_eq!(
            headers["authorization"],
            format!("Bearer {}", refreshed.expose())
        );
        assert_eq!(&headers["x-request-id"], request_id);
        assert_eq!(replay, body);
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {"file_id": file_ref}}),
        )
        .await;
    };
    let ((), complete) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(exchange, async {
            let error = app
                .upload_file(
                    "quota.txt",
                    "text/plain",
                    bytes::Bytes::from_static(b"data"),
                )
                .await
                .unwrap_err();
            assert_eq!(error.code, 3700);
            assert_eq!(error.request_id.as_deref(), Some("file-quota-fixture"));
            assert_eq!(error.details.as_ref(), Some(&json!({"left_bytes": 0})));
            app.upload_file(
                "example.txt",
                "text/plain",
                bytes::Bytes::from_static(b"data"),
            )
            .await
        })
    })
    .await
    .unwrap();
    assert_eq!(complete.unwrap(), file_ref);

    let checkpointed = async {
        use mp_sdk_core::open_files::OpenFileUploadCheckpoint;
        let mut checkpoint = OpenFileUploadCheckpoint::default();
        let bytes = bytes::Bytes::from_static(b"data");
        let mut committed = Vec::new();
        {
            let result = app
                .upload_file_checkpointed(
                    "queued.txt",
                    "text/plain",
                    bytes.clone(),
                    &mut checkpoint,
                    async |state| {
                        committed = serde_json::to_vec(state).unwrap();
                        Ok(())
                    },
                )
                .await;
            assert!(result.is_err());
        }
        let mut restored = serde_json::from_slice(&committed).unwrap();
        app.upload_file_checkpointed(
            "queued.txt",
            "text/plain",
            bytes,
            &mut restored,
            async |_| Ok(()),
        )
        .await
    };
    let recovery = async {
        let (mut stream, headers, _) =
            read_request(&fixture.server, "/v1/open/files:presign").await;
        let authorization = headers["authorization"].clone();
        assert!(authorization.starts_with("Bearer mpat_"));
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {
                "upload_session_ref": uuid::Uuid::now_v7().to_string(),
                "complete_url": complete_path,
                "parts": [{"n": 1, "url": format!("{object}/queued")}]
            }}),
        )
        .await;
        let (mut stream, headers, data) =
            signed_host::read_request_with_method(&storage, "PUT", "/queued").await;
        assert!(!headers.contains_key("authorization"));
        assert_eq!(data, b"data");
        stream.write_all(b"HTTP/1.1 200 OK\r\nETag: \"queued\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        let (stream, first, body) = read_request(&fixture.server, &complete_path).await;
        assert_eq!(first["authorization"], authorization);
        drop(stream);
        let (mut stream, repeated, replay_body) =
            read_request(&fixture.server, &complete_path).await;
        assert_eq!(repeated["authorization"], authorization);
        assert_eq!(repeated["x-request-id"], first["x-request-id"]);
        assert_eq!(
            serde_json::from_slice::<Value>(&replay_body).unwrap(),
            json!({"etags": ["\"queued\""]})
        );
        assert_eq!(body, replay_body);
        reply(
            &mut stream,
            "200 OK",
            json!({"code": 0, "data": {"file_ref": file_ref}}),
        )
        .await;
    };
    let ((), outcome) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(recovery, checkpointed)
    })
    .await
    .unwrap();
    assert_eq!(outcome.unwrap(), file_ref);
}

/// Uses an SDK Bearer to read the authorization for the bound application only.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_list_authorizations_for_the_bound_application() {
    let fixture = AppBindingFixture::new().await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let app = fixture.bind_launch(Some(&device), &[]).await;
    let authorization_id = uuid::Uuid::now_v7();
    let simulate = async {
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let (mut stream, headers, data) = read_request(&fixture.server, "/oauth2/authorize").await;
        assert!(headers["authorization"] == format!("Device {}", device.expose()));
        let request: Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(request["client_id"], format!("{}.sdk", fixture.app_id));
        assert_eq!(request["scope"], "openid");
        reply(
            &mut stream,
            "200 OK",
            json!({"code":0,"data":{
                "status":"code","code":code.expose(),"expires_in":60
            }}),
        )
        .await;
        let (mut stream, _, _) = read_request(&fixture.server, "/oauth2/token").await;
        reply(&mut stream, "200 OK", json!({
            "access_token":access.expose(),"token_type":"Bearer","scope":"openid","expires_in":900
        })).await;
        let foreign_app = PublicIdKind::MiniApp.encode(999);
        for (app_id, next_cursor) in [
            (fixture.app_id.as_str(), None),
            (foreign_app.as_str(), None),
            (fixture.app_id.as_str(), Some("unexpected-account-cursor")),
        ] {
            let (mut stream, headers, body) = signed_host::read_request_with_method(
                &fixture.server,
                "GET",
                "/v1/open/authorizations?view=app",
            )
            .await;
            assert!(headers["authorization"] == format!("Bearer {}", access.expose()));
            assert!(body.is_empty());
            reply(&mut stream, "200 OK", json!({"code":0,"data":{
                "items":[{"id": authorization_id, "app_id": app_id, "name":"Fixture", "scopes":["profile"],
                           "granted_at":"2026-12-03T11:00:00Z", "last_used_at":null}],
                "next_cursor": next_cursor,
            }})).await;
        }
    };
    let read = async {
        let receipts = app.get_authorizations().await.unwrap();
        for _ in 0..2 {
            assert!(matches!(
                app.get_authorizations().await,
                Err(mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::SerializationError(_),
                    ..
                })
            ));
        }
        receipts
    };
    let ((), items) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(simulate, read)
    })
    .await
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, authorization_id);
    assert_eq!(items[0].scopes, ["profile"]);
    assert!(items[0].last_used_at.is_none());
}

/// A transport failure can admit another container without reviving the closed launch ticket.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_open_offline_with_a_fresh_ticket_and_cached_policy() {
    let fixture = AppBindingFixture::new().await;
    let online_ticket = fixture
        .authorize_for_release(true, &["file"], Some((12, "1.2.0")), Some(1001))
        .await;
    let config = fixture.restart_config();
    let AppBindingFixture {
        sdk,
        app_id,
        server,
        signer,
        _temp,
        ..
    } = fixture;
    sdk.close_launch_ticket(&online_ticket, &app_id).unwrap();
    drop(server);

    let offline = sdk.prepare_launch(&app_id).await.unwrap();
    assert!(offline.allowed);
    assert_eq!(offline.entry_path.as_deref(), Some("pages/index"));
    let local_ticket = offline.ticket.unwrap();
    assert_ne!(local_ticket, online_ticket);
    assert_eq!(
        sdk.launch_policy(&local_ticket, &app_id)
            .unwrap()
            .capabilities,
        ["file"]
    );
    assert_eq!(
        sdk.verify_launch_ticket(&online_ticket, &app_id)
            .unwrap_err()
            .error_code(),
        1302
    );
    let body = json!({"__mp": {"v": 1, "appId": app_id, "ticket": local_ticket,
        "rid":"0193fc00-0000-7000-8000-000000000001"}});
    let info = sdk
        .bridge_invoke(
            "MPUpdate",
            "MPUpdate.getLaunchInfo",
            &body.to_string(),
            Some(&app_id),
        )
        .unwrap();
    assert_eq!(info["from_cache"], true);
    assert_eq!(info["version_code"], 12);
    drop(sdk);
    let restored = MpSdkBuilder::new(config)
        .device("application-fixture", "ios", signer)
        .build()
        .await
        .unwrap();
    let after_restart = restored.prepare_launch(&app_id).await.unwrap();
    assert!(after_restart.from_cache);
    assert_ne!(after_restart.ticket.as_deref(), Some(local_ticket.as_str()));
}

/// Persists delisting under the canonical app even after an alias and SDK restart.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_keep_an_alias_denial_after_restart_and_isolate_device_cache() {
    let fixture = AppBindingFixture::new().await;
    let alias = "demo_alias";
    let online_ticket = fixture
        .authorize_for_selector(alias, true, &["im"], None, None)
        .await;
    let config = fixture.restart_config();
    let other_device = fixture.restart_config();
    let (denied, _) = tokio::join!(
        fixture.sdk.prepare_launch(alias),
        exchange(
            &fixture.server,
            "/v1/dist/launch:check",
            &fixture.host,
            &fixture.signing_key,
            json!({"allowed":false,"reason":"delisted","action":"uninstall","launch_ticket":null}),
        )
    );
    assert!(!denied.unwrap().from_cache);
    assert_eq!(
        fixture
            .sdk
            .verify_launch_ticket(&online_ticket, &fixture.app_id)
            .unwrap_err()
            .error_code(),
        1302
    );
    let AppBindingFixture {
        sdk,
        app_id,
        server,
        signer,
        _temp,
        ..
    } = fixture;
    drop(server);
    drop(sdk);
    let restored = MpSdkBuilder::new(config)
        .device("application-fixture", "ios", signer)
        .build()
        .await
        .unwrap();
    for selector in [alias, app_id.as_str()] {
        let refused = restored.prepare_launch(selector).await.unwrap();
        assert!(!refused.allowed && refused.from_cache && refused.ticket.is_none());
        assert_eq!(refused.app_id.as_deref(), Some(app_id.as_str()));
        assert_eq!(refused.reason.as_deref(), Some("delisted"));
        assert_eq!(refused.action.as_deref(), Some("uninstall"));
    }
    drop(restored);
    let changed = MpSdkBuilder::new(other_device)
        .device(
            "application-fixture",
            "ios",
            Arc::new(TestSigner(SigningKey::from_bytes(&[42; 32]))),
        )
        .build()
        .await
        .unwrap();
    assert_eq!(
        changed
            .prepare_launch(&app_id)
            .await
            .unwrap_err()
            .error_code(),
        9001
    );
}

/// Live receipts still identify the denied app when persisting the decision is unavailable.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_resolve_a_denied_alias_from_live_tickets_when_cache_is_unavailable() {
    let fixture = AppBindingFixture::new().await;
    let alias = "demo_alias";
    let first = fixture
        .authorize_for_selector(alias, true, &[], None, None)
        .await;
    let second = fixture.authorize(false).await;
    let cache_lock = std::fs::read_dir(fixture.sdk.storage_root())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("launch-cache-v1-")
                && path
                    .extension()
                    .is_some_and(|extension| extension == "lock")
        })
        .unwrap();
    std::fs::remove_file(&cache_lock).unwrap();
    std::fs::create_dir(cache_lock).unwrap();

    let (denied, _) = tokio::join!(
        fixture.sdk.prepare_launch(alias),
        exchange(
            &fixture.server,
            "/v1/dist/launch:check",
            &fixture.host,
            &fixture.signing_key,
            json!({"allowed":false,"reason":"delisted","action":"uninstall","launch_ticket":null}),
        )
    );
    let refusal = denied.unwrap().require_allowed().unwrap_err();
    assert_eq!(refusal.details.action.as_deref(), Some("uninstall"));
    assert_eq!(refusal.app_id.as_deref(), Some(fixture.app_id.as_str()));
    for ticket in [first, second] {
        assert_eq!(
            fixture
                .sdk
                .verify_launch_ticket(&ticket, &fixture.app_id)
                .unwrap_err()
                .error_code(),
            1302
        );
    }
}

/// An explicit host-key failure never falls back and invalidates positive offline grants.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_invalidate_offline_grants_after_authority_rejection() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let (rejected, _) = tokio::join!(
        fixture.sdk.prepare_launch(&fixture.app_id),
        exchange_envelope(
            &fixture.server,
            "/v1/dist/launch:check",
            &fixture.host,
            &fixture.signing_key,
            "401 Unauthorized",
            json!({"code":3400,"message":"Invalid host key"}),
        )
    );
    assert_eq!(rejected.unwrap_err().error_code(), 3400);
    assert_eq!(
        fixture
            .sdk
            .verify_launch_ticket(&ticket, &fixture.app_id)
            .unwrap_err()
            .error_code(),
        1302
    );
    let AppBindingFixture {
        sdk,
        app_id,
        server,
        _temp,
        ..
    } = fixture;
    drop(server);
    assert_eq!(
        sdk.prepare_launch(&app_id).await.unwrap_err().error_code(),
        9001
    );
}

/// An Auth receipt for the wrong WSS gateway must fail before the SDK opens a socket.
#[cfg(all(feature = "updates", feature = "im"))]
#[tokio::test]
async fn should_reject_a_different_im_gateway_before_opening_a_socket() {
    use mp_sdk_core::app_session::BindOptions;

    let wrong_gateway = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let announced = format!(
        "wss://{}/ws/integrated",
        wrong_gateway.local_addr().unwrap()
    );
    let expected = "wss://im.example.test/ws/integrated".parse().unwrap();
    let fixture = AppBindingFixture::with_builder(|builder| {
        builder
            .im_wire2_with_expected_gateway("mp_fixture", [24; 32], expected)
            .unwrap()
    })
    .await;
    let ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        let ((), session) = tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {
                launch_ticket: &ticket,
                host_user_token: Some(fixture.host_user.expose()),
            })
        );
        let session = session.unwrap();
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let auth = async {
            let (mut wire, _, _) = read_request(&fixture.server, "/oauth2/authorize").await;
            reply(&mut wire, "200 OK", json!({"code":0,"data":{
                "status":"code", "code":code.expose(), "expires_in":60
            }})).await;
            let (mut wire, _, _) = read_request(&fixture.server, "/oauth2/token").await;
            reply(&mut wire, "200 OK", json!({"access_token":access.expose(),"token_type":"Bearer","scope":"im.session","expires_in":900})).await;
            let (mut wire, headers, _) = read_request(&fixture.server, "/oauth2/im:credentials").await;
            assert!(headers["authorization"] == format!("Bearer {}", access.expose()));
            reply(&mut wire, "200 OK", json!({"code":0,"data":{
                "endpoint":announced, "expires_in":900, "im_app_id":"42", "im_user_id":"314",
                "im_device_id":"27", "protocol_token":"fixture-protocol-token",
                "server_static_key":hex::encode([0x55; 32]), "wire_major":"2"
            }})).await;
        };
        let ((), result) = tokio::join!(auth, session.im());
        assert!(matches!(result, Err(mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::ConfigurationError(ref message), .. })
            if message == "platform IM credentials point to a different gateway"));
        assert!(tokio::time::timeout(Duration::from_millis(25), wrong_gateway.accept()).await.is_err());
    }).await.unwrap();
    fixture.sdk.shutdown().await.unwrap();
}

/// Concurrent binds share one device proof and return one application generation.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_bind_one_device_session_for_five_identical_app_calls() {
    use mp_sdk_core::{
        app_session::BindOptions,
        readiness::{AccountState, FoundationState},
    };

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    assert_eq!(fixture.sdk.readiness().foundation, FoundationState::Ready);
    assert_eq!(fixture.sdk.readiness().account, AccountState::Unbound);
    let receipt = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let options = BindOptions {
        launch_ticket: &ticket,
        host_user_token: Some(fixture.host_user.expose()),
    };
    let callers =
        futures::future::join_all((0..5).map(|_| fixture.sdk.bind_app(&fixture.app_id, options)));
    let ((), results) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":receipt.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            callers
        )
    })
    .await
    .unwrap();
    let sessions: Vec<_> = results.into_iter().map(Result::unwrap).collect();
    assert_eq!(sessions[0].namespace().app_id(), fixture.app_id);
    assert_eq!(sessions[0].user_ref().unwrap(), fixture.user_ref);
    assert_eq!(sessions[0].readiness().unwrap().capabilities, ["im"]);
    assert_eq!(fixture.sdk.readiness().account, AccountState::Authenticated);
    assert!(sessions
        .iter()
        .all(|session| session.epoch() == sessions[0].epoch()));
    let app_files = fixture.sdk.storage_root().join(&fixture.app_id);
    let peer_files = fixture
        .sdk
        .storage_root()
        .join(PublicIdKind::MiniApp.encode(55));
    for directory in [&app_files, &peer_files] {
        std::fs::create_dir_all(directory).unwrap();
        std::fs::write(directory.join("sample"), b"app file").unwrap();
    }
    fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    assert_eq!(sessions[0].user_ref().unwrap_err().error_code(), 9010);
    assert!(app_files.join("sample").exists());
    let new_ticket = fixture.authorize(false).await;
    let new_session = tokio::time::timeout(
        Duration::from_secs(5),
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &new_ticket,
                ..options
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(new_session.epoch() > sessions[0].epoch());
    fixture
        .sdk
        .unbind_app(&fixture.app_id, false)
        .await
        .unwrap();
    assert_eq!(new_session.user_ref().unwrap_err().error_code(), 9010);
    assert!(!app_files.exists());
    assert_eq!(
        std::fs::read(peer_files.join("sample")).unwrap(),
        b"app file"
    );
}

/// All waiting callers observe the original device quota rejection and the account is unbound.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_share_device_quota_failure_and_return_to_unbound() {
    use mp_sdk_core::{app_session::BindOptions, readiness::AccountState};

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let options = BindOptions {
        launch_ticket: &ticket,
        host_user_token: Some(fixture.host_user.expose()),
    };
    let mut events = fixture.sdk.subscribe_readiness();
    assert_eq!(events.borrow_and_update().account, AccountState::Unbound);
    let peer = async {
        let previous = events
            .wait_for(|state| state.account == AccountState::Binding)
            .await
            .unwrap()
            .clone();
        assert_eq!(previous.account, AccountState::Binding);
        fixture
            .reply_to_binding(
                "409 Conflict",
                json!({"code":1206,"message":"device limit"}),
            )
            .await;
    };
    let calls =
        futures::future::join_all((0..5).map(|_| fixture.sdk.bind_app(&fixture.app_id, options)));
    let ((), rejected) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(peer, calls) })
            .await
            .unwrap();
    for result in rejected {
        assert_eq!(result.unwrap_err().error_code(), 1206);
    }
    assert_eq!(events.borrow_and_update().account, AccountState::Unbound);

    let receipt = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), rebound) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":receipt.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, options)
        )
    })
    .await
    .unwrap();
    assert_eq!(rebound.unwrap().user_ref().unwrap(), fixture.user_ref);
    assert_eq!(
        events.borrow_and_update().account,
        AccountState::Authenticated
    );
}

/// A transient rotation failure keeps the unexpired receipt; revoked devices fail closed.
#[tokio::test]
async fn should_keep_a_valid_manifest_during_a_temporary_rotation_failure() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = GeneratedHostKey::generate().unwrap();
    let sign_key = derive_sign_key(&host.host_key, &host.secret);
    let temp = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: host.host_key.clone(),
        host_secret: host.secret,
        base_url: format!("http://{}", server.local_addr().unwrap()),
        storage_root: temp.path().join("instance"),
    })
    .device(
        "manifest-fixture",
        "ios",
        Arc::new(TestSigner(SigningKey::from_bytes(&[32; 32]))),
    )
    .build()
    .await
    .unwrap();
    let device = sdk.device_sessions().unwrap();
    let old = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let old_digest = old.hash();
    let expiry = chrono::Utc::now() + chrono::Duration::days(6);
    let peer = tokio::spawn(async move {
        exchange(
            &server,
            "/v1/dist/device:register",
            &host.host_key,
            &sign_key,
            json!({
                "device_key_ref": PublicIdKind::DeviceKey.encode(22),
                "manifest_token": old.expose(),
                "manifest_token_expires_at": expiry.to_rfc3339()
            }),
        )
        .await;
        exchange_envelope(
            &server,
            "/v1/dist/manifest-token:rotate",
            &host.host_key,
            &sign_key,
            "503 Service Unavailable",
            json!({"code": 1003, "message": "unavailable"}),
        )
        .await;
        exchange_envelope(&server, "/v1/dist/manifest-token:rotate", &host.host_key, &sign_key,
            "401 Unauthorized", json!({"code": 3400, "message": "invalid key", "details": {"reason": "device_unknown"}})).await;
    });
    let original = device.initial_manifest().await.unwrap();
    let provider = device.manifest_tokens();
    let reused = provider.current().await.unwrap();
    assert!(Arc::ptr_eq(&original, &reused));
    assert_eq!(
        OpaqueToken::presented_hash(TokenPrefix::Manifest, reused.token()),
        Some(old_digest)
    );
    assert_eq!(reused.expires_at(), expiry);
    assert_eq!(provider.current().await.err().unwrap().error_code(), 3400);
    peer.await.unwrap();
}

/// The launch result binds an alias to its canonical app and retains authority by ticket.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_prepare_a_signed_launch_with_a_canonical_ticket_and_policy() {
    use mp_sdk_core::mini_updates::launch::LaunchOptions;

    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", server.local_addr().unwrap());
    let host = GeneratedHostKey::generate().unwrap();
    let sign_key = derive_sign_key(&host.host_key, &host.secret);
    let temp = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: host.host_key.clone(),
        host_secret: host.secret,
        base_url: origin.clone(),
        storage_root: temp.path().join("instance"),
    })
    .locale("ja-JP")
    .device(
        "launch-host-device",
        "ios",
        Arc::new(TestSigner(SigningKey::from_bytes(&[31; 32]))),
    )
    .build()
    .await
    .unwrap();
    let sample: Value = serde_json::from_str(include_str!(
        "../../../docs/contracts/fixtures/dist/launch.json"
    ))
    .unwrap();
    let manifest = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let ticket = OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap();
    let app_id = sample["allowed_response"]["data"]["app_id"]
        .as_str()
        .unwrap();
    let manifest_sample: Value = serde_json::from_str(include_str!(
        "../../../docs/contracts/fixtures/dist/manifest.json"
    ))
    .unwrap();
    assert_eq!(manifest_sample["request"]["app_id"], app_id);
    let locale = manifest_sample["request"]["query"]["lang"]
        .as_str()
        .unwrap();
    let launch = async {
        let enrollment = exchange(&server, "/v1/dist/device:register", &host.host_key, &sign_key, json!({
            "device_key_ref": sample["launch_request"]["device_key_ref"],
            "manifest_token": manifest.expose(),
            "manifest_token_expires_at": (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339()
        })).await;
        assert_eq!(enrollment.headers["accept-language"], "ja-JP");
        let mut result = sample["allowed_response"]["data"].clone();
        result["launch_ticket"] = json!(ticket.expose());
        result["ticket_expires_at"] =
            json!((chrono::Utc::now() + chrono::Duration::hours(24)).to_rfc3339());
        let receipt = exchange(
            &server,
            "/v1/dist/launch:check",
            &host.host_key,
            &sign_key,
            result,
        )
        .await;
        for (key, value) in sample["launch_request"].as_object().unwrap() {
            assert_eq!(&receipt.body[key], value);
        }
        assert_eq!(receipt.headers["accept-language"], locale);
        assert_eq!(receipt.headers["x-dimina-version"], "1.8.1");
    };
    let plan = sdk.prepare_launch_with(
        "demo_app",
        LaunchOptions {
            locale,
            dimina_version: Some("1.8.1"),
            installed_version_code: Some(12),
        },
    );
    let ((), plan) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(launch, plan) })
            .await
            .unwrap();
    let plan = plan.unwrap();
    assert!(plan.allowed);
    assert_eq!(plan.app_id.as_deref(), Some(app_id));
    assert_eq!(plan.entry_path.as_deref(), Some("pages/index"));
    assert!(plan.ticket.as_deref() == Some(ticket.expose()));
    let manifest_url = url::Url::parse(plan.manifest_url.as_deref().unwrap()).unwrap();
    assert_eq!(
        manifest_url.path(),
        format!("/v1/dist/apps/{app_id}/manifest")
    );
    let query: Vec<_> = manifest_url.query_pairs().collect();
    assert_eq!(query.len(), 2);
    assert!(query
        .iter()
        .any(|(key, value)| key == "mt" && value == manifest.expose()));
    assert!(query
        .iter()
        .any(|(key, value)| key == "lang" && value == locale));
    sdk.verify_launch_ticket(ticket.expose(), app_id).unwrap();
    assert_eq!(
        sdk.verify_launch_ticket(ticket.expose(), "demo_app")
            .unwrap_err()
            .error_code(),
        1302
    );
    let policy = sdk.launch_policy(ticket.expose(), app_id).unwrap();
    assert_eq!(policy.capabilities, ["file", "im"]);
    assert_eq!(policy.scopes, ["openid"]);
    assert_eq!(policy.allowed_domains.request, ["api.example.test"]);
    assert!(!format!("{plan:?}").contains(ticket.expose()));
    assert!(!format!("{plan:?}").contains(manifest.expose()));
    assert_eq!(plan.clone().require_allowed().unwrap(), plan);

    let frame = json!({"__mp": {"v": 1, "appId": app_id, "ticket": ticket.expose(), "rid": uuid::Uuid::now_v7()}});
    let bridge_error = sdk
        .bridge_invoke(
            "MPUpdate",
            "MPUpdate.LaunchRefused",
            &frame.to_string(),
            Some(app_id),
        )
        .unwrap_err();
    assert_eq!(bridge_error.error_code(), 9013);

    let refused_receipt = exchange(
        &server,
        "/v1/dist/launch:check",
        &host.host_key,
        &sign_key,
        sample["refused_response"]["data"].clone(),
    );
    let (request, refused) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(refused_receipt, sdk.prepare_launch("demo_app"))
    })
    .await
    .unwrap();
    assert_eq!(request.body["app_id"], "demo_app");
    let refused = refused.unwrap();
    assert!(!refused.allowed);
    assert_eq!(refused.reason.as_deref(), Some("delisted"));
    assert_eq!(refused.action.as_deref(), Some("uninstall"));
    assert!(refused.ticket.is_none() && refused.manifest_url.is_none());
    let refusal = refused.require_allowed().unwrap_err();
    assert_eq!(mp_sdk_core::mini_updates::LaunchRefused::CODE, 9018);
    assert_eq!(
        mp_sdk_core::mini_updates::LaunchRefused::ERROR_KEY,
        "sdk.launch_refused"
    );
    assert_eq!(refusal.app_id.as_deref(), Some(app_id));
    assert_eq!(
        serde_json::to_value(refusal.details).unwrap(),
        json!({"reason":"delisted", "action":"uninstall"})
    );
    assert_eq!(
        sdk.verify_launch_ticket(ticket.expose(), app_id)
            .unwrap_err()
            .error_code(),
        1302
    );
}

/// Five callers share one enrollment and challenge exchange across the two platform origins.
#[tokio::test]
async fn should_enroll_and_prove_the_device_once_for_concurrent_callers() {
    let dist = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let auth = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dist_origin = format!("http://{}", dist.local_addr().unwrap());
    let auth_origin = format!("http://{}", auth.local_addr().unwrap());
    let host = GeneratedHostKey::generate().unwrap();
    let sign_key = derive_sign_key(&host.host_key, &host.secret);
    let device_key_ref = PublicIdKind::DeviceKey.encode(27);
    let account = PublicIdKind::EndUser.encode(42);
    let device_token = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let manifest_token = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let host_user = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
    let signer = Arc::new(TestSigner(SigningKey::from_bytes(&[31; 32])));
    let temp = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: host.host_key.clone(),
        host_secret: host.secret,
        base_url: dist_origin,
        storage_root: temp.path().join("instance"),
    })
    .auth_issuer(auth_origin)
    .build()
    .await
    .unwrap();

    let provider =
        DeviceSessionProvider::new(&sdk, "device-fixture", "ios", signer.clone()).unwrap();
    let receipts = async {
        let bytes = [9; 32];
        let encoded = URL_SAFE_NO_PAD.encode(bytes);
        let registration = exchange(
            &dist,
            "/v1/dist/device:register",
            &host.host_key,
            &sign_key,
            json!({
                "device_key_ref": device_key_ref,
                "manifest_token": manifest_token.expose(),
                "manifest_token_expires_at": (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339(),
            }),
        )
        .await
        .body;
        assert_eq!(registration["device"], "device-fixture");
        assert_eq!(registration["platform"], "ios");
        assert_eq!(
            registration["public_key"],
            URL_SAFE_NO_PAD.encode(signer.public_key())
        );
        let request = exchange(
            &auth,
            "/oauth2/device:challenge",
            &host.host_key,
            &sign_key,
            json!({"challenge": encoded, "expires_in": 60}),
        )
        .await
        .body;
        assert_eq!(request["device_key_ref"], device_key_ref);
        let session = exchange(
            &auth,
            "/oauth2/device:session",
            &host.host_key,
            &sign_key,
            json!({"device_session": device_token.expose(), "expires_in": 86400, "user_ref": account}),
        )
        .await
        .body;
        assert_eq!(session["device_key_ref"], device_key_ref);
        assert_eq!(session["challenge"], encoded);
        assert!(session["host_user_token"] == host_user.expose());
        let mut message = bytes.to_vec();
        message.extend_from_slice(b"https://127.0.0.1");
        let signature = URL_SAFE_NO_PAD
            .decode(session["signature"].as_str().unwrap())
            .unwrap();
        signer
            .0
            .verifying_key()
            .verify_strict(&message, &Signature::from_slice(&signature).unwrap())
            .unwrap();
    };
    let callers =
        futures::future::join_all((0..5).map(|_| provider.current(Some(host_user.expose()))));
    let ((), results) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(receipts, callers)
    })
    .await
    .unwrap();
    let sessions = results.into_iter().map(Result::unwrap).collect::<Vec<_>>();
    assert!(sessions
        .iter()
        .all(|value| Arc::ptr_eq(value, &sessions[0])));
    assert!(sessions[0].token() == device_token.expose());
    assert_eq!(sessions[0].user_ref(), Some(account.as_str()));
    let registered = provider.initial_manifest().await.unwrap();
    assert!(registered.token() == manifest_token.expose());
    assert!(registered.expires_at() > chrono::Utc::now() + chrono::Duration::days(29));
}

/// A token inside the renewal window is replaced once with proof from the enrolled key.
#[tokio::test]
async fn should_rotate_a_manifest_once_inside_its_renewal_window() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = GeneratedHostKey::generate().unwrap();
    let sign_key = derive_sign_key(&host.host_key, &host.secret);
    let temp = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: host.host_key.clone(),
        host_secret: host.secret,
        base_url: format!("http://{}", server.local_addr().unwrap()),
        storage_root: temp.path().join("instance"),
    })
    .build()
    .await
    .unwrap();
    let signer = Arc::new(TestSigner(SigningKey::from_bytes(&[36; 32])));
    let verifier = signer.0.verifying_key();
    let provider = DeviceSessionProvider::new(&sdk, "manifest-fixture", "web", signer).unwrap();
    let old = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let new = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let old_expiry = chrono::Utc::now() + chrono::Duration::days(6);
    let new_expiry = chrono::Utc::now() + chrono::Duration::days(30);
    let expected = new.hash();
    let device_key = PublicIdKind::DeviceKey.encode(77);
    let peer = tokio::spawn(async move {
        exchange(
            &server,
            "/v1/dist/device:register",
            &host.host_key,
            &sign_key,
            json!({
                "device_key_ref": device_key,
                "manifest_token": old.expose(),
                "manifest_token_expires_at": old_expiry.to_rfc3339()
            }),
        )
        .await;
        let rotation = exchange(
            &server,
            "/v1/dist/manifest-token:rotate",
            &host.host_key,
            &sign_key,
            json!({
                "manifest_token": new.expose(),
                "expires_at": new_expiry.to_rfc3339()
            }),
        )
        .await;
        assert_eq!(rotation.body["device_key_ref"], device_key);
        let time: i64 = rotation.headers["x-device-ts"].parse().unwrap();
        assert!(time.abs_diff(chrono::Utc::now().timestamp()) < 15);
        let proof = format!("mp-mt-rotate\n{device_key}\n{time}");
        let signature = URL_SAFE_NO_PAD
            .decode(&rotation.headers["x-device-sign"])
            .unwrap();
        verifier
            .verify_strict(
                proof.as_bytes(),
                &Signature::from_slice(&signature).unwrap(),
            )
            .unwrap();
    });
    let manifests = provider.manifest_tokens();
    let (first, second) = tokio::join!(manifests.current(), manifests.current());
    let first = first.unwrap();
    assert_eq!(first.expires_at(), new_expiry);
    assert_eq!(
        OpaqueToken::presented_hash(TokenPrefix::Manifest, first.token()),
        Some(expected)
    );
    assert!(Arc::ptr_eq(&first, &second.unwrap()));
    assert!(Arc::ptr_eq(&first, &manifests.current().await.unwrap()));
    peer.await.unwrap();
}

/// The 23-hour threshold and a revoked receipt each renew once without enrolling again.
#[tokio::test]
async fn should_renew_a_due_or_revoked_session_without_reenrolling() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = GeneratedHostKey::generate().unwrap();
    let sign_key = derive_sign_key(&host.host_key, &host.secret);
    let device_key = PublicIdKind::DeviceKey.encode(7);
    let tokens: Vec<_> = (0..3)
        .map(|_| OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap())
        .collect();
    let expected: Vec<_> = tokens.iter().map(OpaqueToken::hash).collect();
    let temp = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: host.host_key.clone(),
        host_secret: host.secret,
        base_url: format!("http://{}", server.local_addr().unwrap()),
        storage_root: temp.path().join("instance"),
    })
    .build()
    .await
    .unwrap();
    let provider = DeviceSessionProvider::new(
        &sdk,
        "device-fixture",
        "android",
        Arc::new(TestSigner(SigningKey::from_bytes(&[31; 32]))),
    )
    .unwrap();
    let peer = tokio::spawn(async move {
        let manifest = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
        exchange(
            &server,
            "/v1/dist/device:register",
            &host.host_key,
            &sign_key,
            json!({
                "device_key_ref": device_key,
                "manifest_token": manifest.expose(),
                "manifest_token_expires_at": (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339()
            }),
        )
        .await;
        for (index, token) in tokens.iter().enumerate() {
            exchange(
                &server,
                "/oauth2/device:challenge",
                &host.host_key,
                &sign_key,
                json!({"challenge": URL_SAFE_NO_PAD.encode([index as u8; 32]), "expires_in": 60}),
            )
            .await;
            exchange(
                &server,
                "/oauth2/device:session",
                &host.host_key,
                &sign_key,
                json!({"device_session": token.expose(), "expires_in": 86400}),
            )
            .await;
        }
    });
    let initial = provider.current(None).await.unwrap();
    let hash = |session: &mp_sdk_core::device_session::DeviceSession| {
        OpaqueToken::presented_hash(TokenPrefix::DeviceSession, session.token()).unwrap()
    };
    assert_eq!(hash(&initial), expected[0]);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(23 * 3600 - 1)).await;
    assert!(Arc::ptr_eq(
        &initial,
        &provider.current(None).await.unwrap()
    ));
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    let renewed = provider.current(None).await.unwrap();
    assert_eq!(hash(&renewed), expected[1]);
    let (first, second) = tokio::join!(
        provider.refresh_revoked(&renewed, None),
        provider.refresh_revoked(&renewed, None),
    );
    let first = first.unwrap();
    assert_eq!(hash(&first), expected[2]);
    assert!(Arc::ptr_eq(&first, &second.unwrap()));
    peer.await.unwrap();
}

/// Ten rejected access receipts share one device-authorized refresh without reusing the old token.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_make_one_sdk_refresh_for_ten_expired_access_receipts() {
    use mp_sdk_core::app_session::BindOptions;

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let mapping = Some(fixture.host_user.expose());
    let ((), session) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {
                launch_ticket: &ticket,
                host_user_token: mapping,
            })
        )
    })
    .await
    .unwrap();
    let session = session.unwrap();
    let provider = session
        .token_provider(&["im.session", "offline_access"])
        .unwrap();
    let client = format!("{}.sdk", fixture.app_id);
    let authorization = format!("Device {}", device.expose());
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let refresh = OpaqueToken::generate(TokenPrefix::RefreshToken).unwrap();
    let serve_initial = async {
        let (mut stream, headers, bytes) = read_request(&fixture.server, "/oauth2/authorize").await;
        assert_eq!(headers["authorization"], authorization);
        assert_eq!(headers["content-type"], "application/json");
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["client_id"], client);
        assert_eq!(body["code_challenge_method"], "S256");
        assert_eq!(body["prompt"], "none");
        assert_eq!(body["scope"], "im.session offline_access");
        let challenge = body["code_challenge"].as_str().unwrap();
        reply(
            &mut stream,
            "200 OK",
            json!({"code":0,"data":{
                "status":"code", "code":code.expose(), "expires_in":60
            }}),
        )
        .await;
        let (mut stream, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
        assert_eq!(headers["authorization"], authorization);
        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
        let form: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
        assert_eq!(form["client_id"], client);
        assert_eq!(form["grant_type"], "authorization_code");
        assert!(form["code"] == code.expose());
        assert_eq!(
            challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]))
        );
        reply(
            &mut stream,
            "200 OK",
            json!({
                "access_token": access.expose(), "refresh_token": refresh.expose(),
                "token_type": "Bearer", "scope": "im.session offline_access", "expires_in": 900
            }),
        )
        .await;
    };
    let ((), first) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve_initial, provider.current())
    })
    .await
    .unwrap();
    let first = first.unwrap();
    assert!(first.access_token() == access.expose());

    let next_access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let next_refresh = OpaqueToken::generate(TokenPrefix::RefreshToken).unwrap();
    let serve_refresh = async {
        let (mut stream, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
        assert_eq!(headers["authorization"], authorization);
        let form: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
        assert_eq!(form["client_id"], client);
        assert_eq!(form["grant_type"], "refresh_token");
        assert!(form["refresh_token"] == refresh.expose());
        reply(
            &mut stream,
            "200 OK",
            json!({
                "access_token": next_access.expose(), "refresh_token": next_refresh.expose(),
                "token_type": "Bearer", "scope": "im.session offline_access", "expires_in": 900
            }),
        )
        .await;
    };
    let all_rejected = tokio::sync::Barrier::new(10);
    let callers = futures::future::join_all((0..10).map(|_| {
        let all_rejected = &all_rejected;
        let first = &first;
        provider.with_access(async |receipt| {
            if std::ptr::eq(receipt, first.as_ref()) {
                all_rejected.wait().await;
                return Err(mp_sdk_core::SdkError::api_failure(
                    1101,
                    "fixture access token expired".into(),
                ));
            }
            Ok(receipt.access_token() == next_access.expose())
        })
    }));
    let ((), refreshed) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve_refresh, callers)
    })
    .await
    .unwrap();
    assert!(refreshed.into_iter().all(Result::unwrap));
    let shared = session
        .token_provider(&["offline_access", "im.session"])
        .unwrap();
    let replaced = provider.current().await.unwrap();
    assert!(Arc::ptr_eq(&shared.current().await.unwrap(), &replaced));
    assert!(Arc::ptr_eq(
        &provider.refresh_expired(&first).await.unwrap(),
        &replaced
    ));
    let different_scope = session.token_provider(&["openid"]).unwrap();
    assert_eq!(
        different_scope
            .refresh_expired(&first)
            .await
            .unwrap_err()
            .error_code(),
        9010
    );
    assert_eq!(
        session
            .token_provider(&["unknown.scope"])
            .err()
            .unwrap()
            .error_code(),
        3412
    );

    let serve_ambiguous_failure = async {
        let (mut stream, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
        assert_eq!(headers["authorization"], authorization);
        let form: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
        assert_eq!(form["grant_type"], "refresh_token");
        assert!(form["refresh_token"] == next_refresh.expose());
        reply(
            &mut stream,
            "503 Service Unavailable",
            json!({"code": 1003}),
        )
        .await;
    };
    let callers = futures::future::join_all((0..10).map(|_| provider.refresh_expired(&replaced)));
    let ((), failures) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve_ambiguous_failure, callers)
    })
    .await
    .unwrap();
    assert!(failures
        .into_iter()
        .all(|result| result.unwrap_err().error_code() == 1003));
    assert_eq!(
        provider
            .refresh_expired(&replaced)
            .await
            .unwrap_err()
            .error_code(),
        1003
    );

    let serve_new_authorization = async {
        let (mut stream, headers, _) = read_request(&fixture.server, "/oauth2/authorize").await;
        assert_eq!(headers["authorization"], authorization);
        reply(&mut stream, "403 Forbidden", json!({"code": 3413})).await;
    };
    let ((), restarted) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve_new_authorization, provider.current())
    })
    .await
    .unwrap();
    assert_eq!(restarted.unwrap_err().error_code(), 3413);
    fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    assert_eq!(provider.current().await.unwrap_err().error_code(), 9010);
}
