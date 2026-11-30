//! Real HTTP contracts for host registration and OAuth device sessions.

#![cfg(not(target_arch = "wasm32"))]

use std::{collections::HashMap, sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey};
use mp_kernel::{
    host_key::{derive_sign_key, GeneratedHostKey},
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use mp_sdk_core::{
    device_session::{DeviceSessionProvider, DeviceSigner},
    MpConfig, MpSdkBuilder, SdkResult,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

struct TestSigner(SigningKey);

#[async_trait::async_trait]
impl DeviceSigner for TestSigner {
    /// Supply the test enrollment public key.
    fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Use the test key to sign the exact proof requested by the SDK.
    async fn sign(&self, message: &[u8]) -> SdkResult<[u8; 64]> {
        Ok(self.0.sign(message).to_bytes())
    }
}

struct CapturedRequest {
    body: Value,
    headers: HashMap<String, String>,
}

/// Capture and verify a signed request before replying with a platform envelope.
async fn exchange(
    listener: &TcpListener,
    path: &str,
    host: &str,
    sign_key: &[u8; 32],
    data: Value,
) -> CapturedRequest {
    exchange_envelope(
        listener,
        path,
        host,
        sign_key,
        "200 OK",
        json!({"code": 0, "data": data}),
    )
    .await
}

/// Capture the wire request and return a specified status and catalog envelope.
async fn exchange_envelope(
    listener: &TcpListener,
    path: &str,
    host: &str,
    sign_key: &[u8; 32],
    status: &str,
    response: Value,
) -> CapturedRequest {
    let (mut stream, headers, bytes) = read_request(listener, path).await;
    assert_eq!(headers["x-host-key"], host);
    let timestamp: i64 = headers["x-host-ts"].parse().unwrap();
    assert!(timestamp.abs_diff(chrono::Utc::now().timestamp()) < 15);
    let canonical = format!(
        "POST\n{path}\n\n{}\n{}",
        headers["x-host-ts"],
        hex::encode(Sha256::digest(&bytes))
    );
    ring::hmac::verify(
        &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, sign_key),
        canonical.as_bytes(),
        &hex::decode(&headers["x-host-sign"]).unwrap(),
    )
    .unwrap();
    let request_id = &headers["x-request-id"];
    assert_eq!(
        uuid::Uuid::parse_str(request_id).unwrap().get_version_num(),
        7
    );
    reply(&mut stream, status, response).await;
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["request_id"], request_id.as_str());
    CapturedRequest { body, headers }
}

/// Capture one request without assuming an authentication scheme or body encoding.
async fn read_request(
    listener: &TcpListener,
    path: &str,
) -> (
    BufReader<tokio::net::TcpStream>,
    HashMap<String, String>,
    Vec<u8>,
) {
    let (socket, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(socket);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
    let mut headers = HashMap::new();
    loop {
        line.clear();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.trim_end().split_once(": ").unwrap();
        assert!(headers
            .insert(name.to_ascii_lowercase(), value.to_owned())
            .is_none());
    }
    let mut bytes = vec![0; headers["content-length"].parse().unwrap()];
    stream.read_exact(&mut bytes).await.unwrap();
    (stream, headers, bytes)
}

/// Answer a request with a JSON envelope or OAuth receipt.
async fn reply(stream: &mut BufReader<tokio::net::TcpStream>, status: &str, response: Value) {
    let response = response.to_string();
    stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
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
        Err(mp_sdk_core::SdkError::OperationCancelled),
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

#[cfg(feature = "updates")]
struct AppBindingFixture {
    server: TcpListener,
    sdk: Arc<mp_sdk_core::MpSdk>,
    host: String,
    host_secret: zeroize::Zeroizing<String>,
    signing_key: zeroize::Zeroizing<[u8; 32]>,
    signer: Arc<TestSigner>,
    app_id: String,
    device_ref: String,
    user_ref: String,
    host_user: OpaqueToken,
    request_domains: Vec<String>,
    _temp: tempfile::TempDir,
}

#[cfg(feature = "updates")]
impl AppBindingFixture {
    /// Create an isolated SDK and its signed mock distribution and Auth server.
    async fn new() -> Self {
        Self::with_virtual_file_prefix("difile://").await
    }

    /// Configure the SDK with the same virtual scheme as its fixture host.
    async fn with_virtual_file_prefix(prefix: &str) -> Self {
        Self::with_builder(|builder| builder.virtual_file_prefix(prefix)).await
    }

    /// Applies optional host features before building the SDK.
    async fn with_builder(configure: impl FnOnce(MpSdkBuilder) -> MpSdkBuilder) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = GeneratedHostKey::generate().unwrap();
        let signing_key = derive_sign_key(&host.host_key, &host.secret);
        let signer = Arc::new(TestSigner(SigningKey::from_bytes(&[41; 32])));
        let temp = tempfile::tempdir().unwrap();
        let builder = MpSdkBuilder::new(MpConfig {
            host_key: host.host_key.clone(),
            host_secret: host.secret.clone(),
            base_url: format!("http://{}", server.local_addr().unwrap()),
            storage_root: temp.path().join("instance"),
        })
        .device("application-fixture", "ios", signer.clone());
        let sdk = configure(builder).build().await.unwrap();
        Self {
            server,
            sdk,
            host: host.host_key,
            host_secret: host.secret,
            signing_key,
            signer,
            app_id: PublicIdKind::MiniApp.encode(431),
            device_ref: PublicIdKind::DeviceKey.encode(432),
            user_ref: PublicIdKind::EndUser.encode(433),
            host_user: OpaqueToken::generate(TokenPrefix::HostUser).unwrap(),
            request_domains: Vec::new(),
            _temp: temp,
        }
    }

    /// Reconstructs the same private device scope after the live SDK is dropped.
    fn restart_config(&self) -> MpConfig {
        MpConfig {
            host_key: self.host.clone(),
            host_secret: self.host_secret.clone(),
            base_url: self.sdk.base_url().as_str().to_owned(),
            storage_root: self.sdk.storage_root().to_owned(),
        }
    }

    /// Issue an authentic launch ticket before exercising application binding.
    async fn authorize(&self, enroll: bool) -> String {
        self.authorize_with_capabilities(enroll, &["im"]).await
    }

    /// Issue a signed launch receipt with the requested reviewed capabilities.
    async fn authorize_with_capabilities(&self, enroll: bool, capabilities: &[&str]) -> String {
        self.authorize_for_release(enroll, capabilities, None, None)
            .await
    }

    /// Issue a signed launch receipt containing the selected release when supplied.
    async fn authorize_for_release(
        &self,
        enroll: bool,
        capabilities: &[&str],
        release: Option<(i64, &str)>,
        scene: Option<u32>,
    ) -> String {
        self.authorize_for_selector(&self.app_id, enroll, capabilities, release, scene)
            .await
    }

    /// Registers the signed receipt against a selector that may be an alias.
    async fn authorize_for_selector(
        &self,
        selector: &str,
        enroll: bool,
        capabilities: &[&str],
        release: Option<(i64, &str)>,
        scene: Option<u32>,
    ) -> String {
        self.authorize_for_scopes(
            selector,
            enroll,
            capabilities,
            release,
            scene,
            &["openid", "im.session", "offline_access"],
        )
        .await
    }

    /// Issue a receipt with the exact scopes approved for this application launch.
    async fn authorize_for_scopes(
        &self,
        selector: &str,
        enroll: bool,
        capabilities: &[&str],
        release: Option<(i64, &str)>,
        scene: Option<u32>,
        scopes: &[&str],
    ) -> String {
        let manifest = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
        let ticket = OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap();
        let peer = async {
            if enroll {
                exchange(&self.server, "/v1/dist/device:register", &self.host, &self.signing_key, json!({
                    "device_key_ref": self.device_ref,
                    "manifest_token": manifest.expose(),
                    "manifest_token_expires_at": (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339()
                })).await;
            }
            let mut receipt = json!({
                "allowed": true, "app_id": self.app_id, "path": "pages/index",
                "launch_ticket": ticket.expose(),
                "ticket_expires_at": (chrono::Utc::now() + chrono::Duration::hours(24)).to_rfc3339(),
                "capabilities": capabilities, "scopes": scopes,
                "allowed_domains": {"request": self.request_domains, "download": [], "upload": [], "socket": []}
            });
            if let Some((code, name)) = release {
                receipt["version_code"] = json!(code);
                receipt["version_name"] = json!(name);
            }
            exchange(
                &self.server,
                "/v1/dist/launch:check",
                &self.host,
                &self.signing_key,
                receipt,
            )
            .await;
        };
        let prepare = async {
            match scene {
                Some(scene) => {
                    self.sdk
                        .prepare_launch_in_scene(selector, Default::default(), scene)
                        .await
                }
                None => self.sdk.prepare_launch(selector).await,
            }
        };
        let ((), plan) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(peer, prepare)
        })
        .await
        .unwrap();
        plan.unwrap().ticket.unwrap()
    }

    /// Check the enrollment proof and respond with the requested Auth outcome.
    async fn reply_to_binding(&self, status: &str, response: Value) {
        self.reply_to_host_binding(Some(self.host_user.expose()), status, response)
            .await;
    }

    /// Checks that the device signed a fresh challenge for the supplied host account token.
    async fn reply_to_host_binding(
        &self,
        host_user_token: Option<&str>,
        status: &str,
        response: Value,
    ) {
        let raw = [22; 32];
        let challenge = URL_SAFE_NO_PAD.encode(raw);
        let request = exchange(
            &self.server,
            "/oauth2/device:challenge",
            &self.host,
            &self.signing_key,
            json!({"challenge": challenge, "expires_in": 60}),
        )
        .await;
        assert_eq!(request.body["device_key_ref"], self.device_ref);
        let request = exchange_envelope(
            &self.server,
            "/oauth2/device:session",
            &self.host,
            &self.signing_key,
            status,
            response,
        )
        .await;
        assert_eq!(request.body["device_key_ref"], self.device_ref);
        assert_eq!(request.body["challenge"], challenge);
        assert!(request.body["host_user_token"].as_str() == host_user_token);
        let mut message = raw.to_vec();
        message.extend_from_slice(b"https://127.0.0.1");
        let signature = URL_SAFE_NO_PAD
            .decode(request.body["signature"].as_str().unwrap())
            .unwrap();
        self.signer
            .0
            .verifying_key()
            .verify_strict(&message, &Signature::from_slice(&signature).unwrap())
            .unwrap();
    }

    /// Requests a fresh launch, optionally enrolling and authenticating the fixture device.
    async fn bind_launch(
        &self,
        device: Option<&OpaqueToken>,
        capabilities: &[&str],
    ) -> mp_sdk_core::app_session::AppSession {
        let ticket = self
            .authorize_with_capabilities(device.is_some(), capabilities)
            .await;
        let start = self.sdk.bind_app(
            &self.app_id,
            mp_sdk_core::app_session::BindOptions {
                launch_ticket: &ticket,
                host_user_token: Some(self.host_user.expose()),
            },
        );
        let Some(device) = device else {
            return start.await.unwrap();
        };
        let ((), session) = tokio::join!(
            self.reply_to_binding(
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": device.expose(), "expires_in": 86400,
                    "user_ref": self.user_ref,
                }})
            ),
            start,
        );
        session.unwrap()
    }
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
        Err(mp_sdk_core::SdkError::SerializationError(_))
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

/// A bound app applies the signed launch allowlist before sending one developer request.
#[cfg(all(feature = "updates", feature = "request"))]
#[tokio::test]
async fn should_return_9001_from_the_bound_request_when_tls_is_unavailable() {
    use mp_sdk_core::{app_session::BindOptions, trusted_request::TrustedRequest};

    // given
    let developer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = developer.local_addr().unwrap().port();
    let mut fixture = AppBindingFixture::new().await;
    fixture.request_domains.push(format!("localhost:{port}"));
    let ticket = fixture
        .authorize_with_capabilities(true, &["request"])
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), app) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding(
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": device.expose(), "expires_in": 86400, "user_ref": fixture.user_ref
                }}),
            ),
            fixture.sdk.bind_app(
                &fixture.app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: Some(fixture.host_user.expose()),
                },
            ),
        )
    })
    .await
    .unwrap();
    let app = app.unwrap();
    let request = |url| TrustedRequest {
        url,
        method: reqwest::Method::POST,
        headers: reqwest::header::HeaderMap::new(),
        body: Some(b"once".to_vec()),
        timeout: Duration::from_secs(2),
    };

    // when
    let blocked = app
        .trusted_request(
            request(format!("https://localhost:{port}/")),
            Some(&["unknown"]),
        )
        .await
        .unwrap_err();
    let attempt = async {
        let (mut stream, _) = developer.accept().await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 0x16, "TLS ClientHello");
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(
            app.trusted_request(request(format!("https://localhost:{port}/")), None),
            attempt,
        )
    })
    .await
    .unwrap();

    // then
    assert_eq!(blocked.error_code(), 3412);
    assert_eq!(result.unwrap_err().error_code(), 9001);
    assert_eq!(
        app.trusted_request(request("https://localhost/".into()), Some(&["openid"]))
            .await
            .unwrap_err()
            .error_code(),
        3416
    );
    let rid = uuid::Uuid::now_v7();
    let bridge = |url: String, headers: serde_json::Value| {
        json!({
            "__mp": {"v": 1, "appId": fixture.app_id, "ticket": ticket, "rid": rid},
            "url": url, "method": "POST", "headers": headers,
            "data": {"body": "once"}, "timeout_ms": 2000,
        })
        .to_string()
    };
    let denied = fixture
        .sdk
        .bridge_invoke_async(
            "MPRequest",
            "MPRequest.request",
            &bridge("https://localhost/".into(), json!({})),
            Some(&fixture.app_id),
        )
        .await
        .unwrap_err();
    assert_eq!(denied.error_code(), 3416);
    let url = format!("https://localhost:{port}/");
    let bad_headers = fixture
        .sdk
        .bridge_invoke_async(
            "MPRequest",
            "MPRequest.request",
            &bridge(url.clone(), json!({"Authorization": "denied"})),
            Some(&fixture.app_id),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_headers.error_code(), 1001);
    let payload = bridge(url, json!({}));
    let routed = fixture.sdk.bridge_invoke_async(
        "MPRequest",
        "MPRequest.request",
        &payload,
        Some(&fixture.app_id),
    );
    let (routed, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(routed, async {
            let (mut stream, _) = developer.accept().await.unwrap();
            assert_eq!(
                stream.read_u8().await.unwrap(),
                0x16,
                "bridge TLS ClientHello"
            );
        })
    })
    .await
    .unwrap();
    let failure = routed.unwrap_err().to_failure_body("MPRequest.request");
    assert_eq!(failure["code"], 9001);
    assert_eq!(failure["error_key"], "sdk.network_unreachable");
    assert_eq!(failure["request_id"], json!(rid));
    assert_eq!(failure["retryable"], true);
    let task_id = uuid::Uuid::now_v7();
    let mut pending: serde_json::Value =
        serde_json::from_str(&bridge(format!("https://localhost:{port}/"), json!({}))).unwrap();
    pending["task_id"] = json!(task_id);
    let pending = pending.to_string();
    let send = fixture.sdk.bridge_invoke_async(
        "MPRequest",
        "MPRequest.request",
        &pending,
        Some(&fixture.app_id),
    );
    let abort = async {
        let (mut stream, _) = developer.accept().await.unwrap();
        assert_eq!(
            stream.read_u8().await.unwrap(),
            0x16,
            "active request TLS ClientHello"
        );
        let cancellation = json!({
            "__mp": {"v": 1, "appId": fixture.app_id, "ticket": ticket, "rid": uuid::Uuid::now_v7()},
            "task_id": task_id,
        });
        let reply = fixture
            .sdk
            .bridge_invoke(
                "MPRequest",
                "MPRequest.abort",
                &cancellation.to_string(),
                Some(&fixture.app_id),
            )
            .unwrap();
        assert_eq!(reply, json!({}));
    };
    let (cancelled, ()) =
        tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(send, abort) })
            .await
            .unwrap();
    assert_eq!(cancelled.unwrap_err().error_code(), 9003);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), developer.accept())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fixture.server.accept())
            .await
            .is_err()
    );
}

/// The real bridge intake checks the signed launch ticket and the host's container identity.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_authorize_only_the_current_bridge_launch_and_redact_ticket_rejections() {
    #[derive(Clone, Default)]
    struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Logs {
        /// Captures the emitted security record without writing secrets to the console.
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        /// Captured records already reside in memory.
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let fixture = AppBindingFixture::new().await;
    let other_instance = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let other_app = PublicIdKind::MiniApp.encode(599);
    let request_id = uuid::Uuid::now_v7();
    let request = |app_id: &str| {
        json!({
            "__mp":{"v":1,"appId":app_id,"ticket":ticket,"rid":request_id},
            "session_id":"example"
        })
        .to_string()
    };
    let data = request(&fixture.app_id);
    for platform_app in [Some(fixture.app_id.as_str()), None] {
        let accepted = fixture
            .sdk
            .authorize_bridge_call(&data, platform_app)
            .unwrap();
        assert_eq!(accepted.policy.namespace.app_id(), fixture.app_id);
        assert_eq!(accepted.policy.capabilities, ["im"]);
        assert_eq!(accepted.request_id, request_id);
        assert_eq!(
            accepted.parameters,
            serde_json::Map::from_iter([("session_id".to_owned(), json!("example"))])
        );
    }

    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let forged = request(&other_app);
        let assert_ticket_rejected =
            |sdk: &mp_sdk_core::MpSdk, input: &str, platform_app_id: Option<&str>| {
                let failure = sdk
                    .authorize_bridge_call(input, platform_app_id)
                    .err()
                    .unwrap();
                assert_eq!(
                    failure.to_failure_body("MPUpdate.watch"),
                    json!({
                        "errCode":1302, "errMsg":"MPUpdate.watch:fail ticket mismatch",
                        "code":1302, "error_key":"error.tenant.access_denied", "request_id":request_id,
                        "retryable":false, "details":{"reason":"ticket_mismatch"}
                    })
                );
            };
        assert_ticket_rejected(&fixture.sdk, &data, Some(&other_app));
        assert_ticket_rejected(&fixture.sdk, &forged, Some(&other_app));
        assert_ticket_rejected(&other_instance.sdk, &data, None);
        fixture
            .sdk
            .close_launch_ticket(&ticket, &fixture.app_id)
            .unwrap();
        assert_ticket_rejected(&fixture.sdk, &data, Some(&fixture.app_id));
    });
    let records = logs.0.lock().unwrap();
    let text = std::str::from_utf8(&records).unwrap();
    assert_eq!(text.matches("launch ticket rejected").count(), 4);
    assert!(!text.contains("mplt_"));
}

/// The bridge rejects invalid ticket authority before dispatching a watch.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_validate_the_launch_ticket_before_bridge_watch_dispatch() {
    let fixture = AppBindingFixture::new().await;
    let missing = fixture
        .sdk
        .bridge_invoke("MPUpdate", "MPUpdate.watch", "{}", None);
    assert_eq!(missing.unwrap_err().error_code(), 1302);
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

/// Reads the build handshake and release receipt through the actual authorized bridge.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_report_build_capabilities_and_the_selected_release_for_each_ticket() {
    let fixture = AppBindingFixture::new().await;
    let caps = ["file", "media", "store", "request"];
    let first = fixture
        .authorize_for_release(true, &caps, Some((1, "1.0.0")), None)
        .await;
    let second = fixture
        .authorize_for_release(false, &["store"], Some((2, "2.0.0")), Some(1211))
        .await;
    let legacy = fixture.authorize_with_capabilities(false, &caps).await;
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let success = |module: &str, event: &str| {
        catalog["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["module"] == module)
            .unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["event"] == event)
            .unwrap()["success"]
            .clone()
    };
    let invoke = |module: &str, event: &str, ticket: &str| {
        let data = json!({"__mp": {"v":1, "appId":fixture.app_id, "ticket":ticket, "rid":uuid::Uuid::now_v7()}});
        fixture
            .sdk
            .bridge_invoke(module, event, &data.to_string(), Some(&fixture.app_id))
    };
    let mut modules = vec!["MPAuth"];
    for (module, compiled) in [
        ("MPFile", cfg!(feature = "file")),
        ("MPMedia", cfg!(feature = "media")),
        ("MPStore", cfg!(feature = "store")),
        ("MPRequest", cfg!(feature = "request")),
        ("MPUpdate", true),
        ("MPIM", cfg!(feature = "im")),
        ("MPP2P", cfg!(feature = "p2p")),
    ] {
        if compiled {
            modules.push(module);
        }
    }
    let contract = option_env!("MP_CONTRACT_RELEASE_ID")
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("dev-{}", mp_contract::CONTRACT_HASH));
    for module in &modules {
        let name = format!("{module}.__hello");
        let mut hello = success(module, "__hello");
        hello["platform"] = json!("ios");
        hello["modules"] = json!(modules);
        hello["contract_release_id"] = json!(contract);
        assert_eq!(invoke(module, &name, &first).unwrap(), hello);
        hello["capabilities"] = json!(["store"]);
        assert_eq!(invoke(module, &name, &second).unwrap(), hello);
    }
    let event = "MPUpdate.getLaunchInfo";
    let mut expected = success("MPUpdate", "getLaunchInfo");
    assert_eq!(invoke("MPUpdate", event, &first).unwrap(), expected);
    expected["version_code"] = json!(2);
    expected["version_name"] = json!("2.0.0");
    expected["scene"] = json!(1211);
    assert_eq!(invoke("MPUpdate", event, &second).unwrap(), expected);
    assert_eq!(
        invoke("MPUpdate", event, &legacy)
            .unwrap_err()
            .to_failure_body(event)["details"]["reason"],
        "launch_info_unavailable"
    );
    fixture
        .sdk
        .close_launch_ticket(&first, &fixture.app_id)
        .unwrap();
    assert_eq!(
        invoke("MPUpdate", event, &first).unwrap_err().error_code(),
        1302
    );
}

/// Rejects disallowed virtual paths before any file handler can use them.
#[cfg(all(feature = "updates", feature = "file"))]
#[tokio::test]
async fn should_check_virtual_paths_after_ticket_and_capability_gates() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture
        .authorize_with_capabilities(true, &["file", "media", "store"])
        .await;
    let restricted = fixture.authorize_with_capabilities(false, &[]).await;
    let other_app = PublicIdKind::MiniApp.encode(999);
    let invoke = |ticket: &str, event: &'static str, args: Value| {
        let mut frame = args;
        frame["__mp"] = json!({"v":1, "appId":fixture.app_id, "ticket":ticket,
            "rid":"0193fc00-0000-7000-8000-000000000001"});
        fixture
            .sdk
            .bridge_invoke(
                event.split_once('.').unwrap().0,
                event,
                &frame.to_string(),
                Some(&fixture.app_id),
            )
            .unwrap_err()
            .to_failure_body(event)
    };
    let upload = "MPFile.upload";
    for path in [
        "/tmp/private.png",
        "C:/private.png",
        "difile:///tmp/private.png",
        "difile://usr/../private.png",
        "difile://tmp/%2e%2E/private.png",
        "difile://tmp/%252e%252e/private.png",
        "difile://tmp/one%2ftwo.png",
        "difile://tmp/one\\two.png",
        "difile://tmp//private.png",
        "difile://tmp/%00private.png",
        "difile://tmp/private.png?root=usr",
        &format!("difile://usr/{other_app}/private.png"),
        &format!(
            "difile://usr/{}/private.png",
            other_app.to_ascii_lowercase()
        ),
    ] {
        let body = invoke(&ticket, upload, json!({"path":path}));
        assert_eq!(body["code"], 1103, "{path}");
        assert_eq!(body["error_key"], "error.permission.denied");
        assert_eq!(body["details"]["reason"], "invalid_virtual_path");
        assert!(!body.to_string().contains(path));
    }
    for path in [
        "difile://tmp/hello%20world.png",
        "difile://usr/图片.png",
        "difile://temporary.png",
        "difile://tmp/mp_app_avatar.png",
    ] {
        assert_eq!(invoke(&ticket, upload, json!({"path":path}))["code"], 9012);
    }
    assert_eq!(
        invoke("invalid", upload, json!({"path":"/private"}))["code"],
        1302
    );
    assert_eq!(
        invoke(&restricted, upload, json!({"path":"/private"}))["code"],
        3004
    );
    let download = "MPFile.download";
    let url = "https://files.example/file.png";
    assert_eq!(
        invoke(&ticket, download, json!({"url":url,"to":"/private"}))["code"],
        1103
    );
    assert_eq!(invoke(&ticket, download, json!({"url":url}))["code"], 9012);
    assert_eq!(invoke(&ticket, upload, json!({"path":1}))["code"], 1001);
    #[cfg(feature = "media")]
    assert_eq!(
        invoke(&ticket, "MPMedia.compressImage", json!({"path":"/private"}))["code"],
        1103
    );
    #[cfg(feature = "store")]
    assert_eq!(
        invoke(
            &ticket,
            "MPStore.set",
            json!({"key":"example","value":{"path":"/private"}})
        )["code"],
        9012
    );
}

/// The configured host scheme replaces the default for this SDK instance.
#[cfg(all(feature = "updates", feature = "file"))]
#[tokio::test]
async fn should_use_the_host_virtual_file_prefix() {
    let fixture = AppBindingFixture::with_virtual_file_prefix("  Fixture+File://  ").await;
    let ticket = fixture.authorize_with_capabilities(true, &["file"]).await;
    for (path, code) in [
        ("fixture+file://tmp/test.png", 9012),
        ("difile://tmp/test.png", 1103),
    ] {
        let frame = json!({"__mp":{"v":1, "appId":fixture.app_id, "ticket":ticket,
            "rid":"0193fc00-0000-7000-8000-000000000001"}, "path":path});
        let result = fixture.sdk.bridge_invoke(
            "MPFile",
            "MPFile.upload",
            &frame.to_string(),
            Some(&fixture.app_id),
        );
        assert_eq!(result.unwrap_err().error_code(), code);
    }
}

/// Recognizes the public group-open operation and applies the independent group feature gate.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_gate_bridge_group_open_before_dispatch() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize_with_capabilities(true, &["im"]).await;
    let event = "MPIM.groupOpen";
    let frame = json!({"__mp":{"v":1,"appId":fixture.app_id,"ticket":ticket,
        "rid":"0193fc00-0000-7000-8000-000000000001"},"group_id":"group_fixture"});
    let failure = fixture
        .sdk
        .bridge_invoke("MPIM", event, &frame.to_string(), Some(&fixture.app_id))
        .unwrap_err()
        .to_failure_body(event);
    let reason = if cfg!(feature = "im-group") {
        "not_implemented"
    } else {
        "not_compiled"
    };
    assert_eq!(failure["code"], 9012);
    assert_eq!(failure["details"]["reason"], reason);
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

/// Compares all pending routes with the versioned fixture and checks the gate order.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_enforce_catalog_feature_and_capability_gates_after_ticket_validation() {
    use mp_sdk_core::bridge::qualified_bridge_event;

    let sample: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let fixture = AppBindingFixture::new().await;
    let approved = [
        "file",
        "media",
        "animation",
        "store",
        "request",
        "im",
        "p2p",
    ];
    let ticket = fixture.authorize_with_capabilities(true, &approved).await;
    let restricted = fixture.authorize_with_capabilities(false, &[]).await;
    let media_only = fixture.authorize_with_capabilities(false, &["media"]).await;
    let frame = |ticket: &str| {
        let mut envelope = sample["envelope"].clone();
        envelope["ticket"] = json!(ticket);
        envelope["appId"] = json!(fixture.app_id);
        json!({"__mp": envelope}).to_string()
    };
    let expected_failure = |name: &str, event: &str| {
        let failures = sample["failures"].as_array().unwrap();
        let mut body = failures
            .iter()
            .find(|failure| failure["name"] == name)
            .unwrap()["result"]
            .clone();
        let message = body["errMsg"].as_str().unwrap();
        let (_, phrase) = message.split_once(":fail ").unwrap();
        body["errMsg"] = json!(format!("{event}:fail {phrase}"));
        body
    };
    // Resolve feature availability independently from the generated Rust events.
    let compiled = |feature: &Value| match feature.as_str() {
        None | Some("updates") => true,
        Some("file") => cfg!(feature = "file"),
        Some("media") => cfg!(feature = "media"),
        Some("animation") => cfg!(feature = "animation"),
        Some("store") => cfg!(feature = "store"),
        Some("request") => cfg!(feature = "request"),
        Some("im") => cfg!(feature = "im"),
        Some("im-group") => cfg!(feature = "im-group"),
        Some("p2p") => cfg!(feature = "p2p"),
        other => panic!("unexpected fixture feature {other:?}"),
    };
    let app = Some(fixture.app_id.as_str());
    for module in sample["modules"].as_array().unwrap() {
        let module_name = module["module"].as_str().unwrap();
        for event in module["events"].as_array().unwrap() {
            if event["implemented"] == true {
                continue;
            }
            let short = event["event"].as_str().unwrap();
            let qualified = format!("{module_name}.{short}");
            let name = qualified_bridge_event(&qualified);
            assert_eq!(name, qualified);
            let available = compiled(&module["feature"]) && compiled(&event["feature"]);
            let expected = if available {
                "not_implemented"
            } else {
                "surface_disabled"
            };
            let result = if short == "onEvent" {
                fixture
                    .sdk
                    .bridge_subscribe(module_name, &ticket, app)
                    .err()
                    .unwrap()
            } else {
                fixture
                    .sdk
                    .bridge_invoke(module_name, name, &frame(&ticket), app)
                    .unwrap_err()
            };
            let mut body = expected_failure(expected, name);
            if short == "onEvent" {
                body["request_id"] = Value::Null;
            }
            assert_eq!(result.to_failure_body(name), body, "{name}");
        }
    }

    let upload = |ticket| {
        fixture
            .sdk
            .bridge_invoke("MPFile", "MPFile.upload", &frame(ticket), app)
            .unwrap_err()
            .to_failure_body("MPFile.upload")
    };
    assert_eq!(
        upload("missing"),
        expected_failure("ticket_mismatch", "MPFile.upload")
    );
    let expected = if cfg!(feature = "file") {
        "capability_missing"
    } else {
        "surface_disabled"
    };
    assert_eq!(
        upload(&restricted),
        expected_failure(expected, "MPFile.upload")
    );

    let hello = fixture
        .sdk
        .bridge_invoke("MPFile", "MPFile.__hello", &frame(&restricted), app);
    if cfg!(feature = "file") {
        let result = hello.unwrap();
        assert_eq!(result["capabilities"], json!([]));
        assert_eq!(result["errMsg"], "MPFile.__hello:ok");
    } else {
        assert_eq!(
            hello.unwrap_err().to_failure_body("MPFile.__hello"),
            expected_failure("surface_disabled", "MPFile.__hello")
        );
    }

    let animation = fixture
        .sdk
        .bridge_invoke("MPMedia", "MPMedia.animationLoad", &frame(&media_only), app)
        .unwrap_err();
    let mut body = if cfg!(all(feature = "media", feature = "animation")) {
        let mut expected = expected_failure("capability_missing", "MPMedia.animationLoad");
        expected["details"]["capability"] = json!("animation");
        expected["errMsg"] = json!("MPMedia.animationLoad:fail capability not declared: animation");
        expected
    } else {
        expected_failure("surface_disabled", "MPMedia.animationLoad")
    };
    assert_eq!(animation.to_failure_body("MPMedia.animationLoad"), body);

    let restricted_stream = fixture
        .sdk
        .bridge_subscribe("MPFile", &restricted, app)
        .err()
        .unwrap();
    let expected = if cfg!(feature = "file") {
        "capability_missing"
    } else {
        "surface_disabled"
    };
    body = expected_failure(expected, "MPFile.onEvent");
    body["request_id"] = Value::Null;
    assert_eq!(restricted_stream.to_failure_body("MPFile.onEvent"), body);

    let unknown = fixture
        .sdk
        .bridge_invoke("MPFile", "upload", &frame(&ticket), app)
        .unwrap_err();
    assert_eq!(
        unknown.to_failure_body("MPBridge.unknown"),
        expected_failure("unknown_event", "MPBridge.unknown")
    );

    let over_limit = " ".repeat(512 * 1024 + 1);
    let bounded = fixture
        .sdk
        .bridge_invoke("MPStore", "MPStore.set", &over_limit, app)
        .unwrap_err();
    assert_eq!(
        bounded.to_failure_body("MPStore.set"),
        expected_failure("payload_too_large", "MPStore.set")
    );
}

/// Bridge watches are owned by one bound ticket even across containers of the same app.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_isolate_and_cancel_readiness_watches_in_the_host_bridge() {
    use mp_sdk_core::{app_session::BindOptions, bridge::BridgeEvent, readiness::ReadinessEvent};

    let fixture = AppBindingFixture::new().await;
    let first = fixture.authorize(true).await;
    let second = fixture.authorize(false).await;
    let unbound = fixture.authorize(false).await;
    let request = |ticket: &str, sub: Option<&str>| {
        let mut payload = json!({"__mp":{
            "v":1, "appId":fixture.app_id, "ticket":ticket, "rid":uuid::Uuid::now_v7()
        }});
        if let Some(sub) = sub {
            payload["sub"] = json!(sub);
        }
        payload.to_string()
    };
    let invoke = |event: &str, ticket: &str, sub: Option<&str>, caller: Option<&str>| {
        fixture
            .sdk
            .bridge_invoke("MPUpdate", event, &request(ticket, sub), caller)
    };
    let app = Some(fixture.app_id.as_str());
    assert_eq!(
        invoke("MPUpdate.watch", &first, None, app)
            .unwrap_err()
            .error_code(),
        9011
    );
    let mapping = Some(fixture.host_user.expose());
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), first_session) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions { launch_ticket: &first, host_user_token: mapping }),
        )
    }).await.unwrap();
    let first_session = first_session.unwrap();
    let second_session = fixture
        .sdk
        .bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &second,
                host_user_token: mapping,
            },
        )
        .await
        .unwrap();
    let foreign = PublicIdKind::MiniApp.encode(559);
    assert_eq!(
        invoke("MPUpdate.watch", &first, None, Some(&foreign))
            .unwrap_err()
            .error_code(),
        1302
    );
    let mut forged: Value = serde_json::from_str(&request(&first, None)).unwrap();
    forged["__mp"]["appId"] = json!(foreign);
    assert_eq!(
        fixture
            .sdk
            .bridge_invoke("MPUpdate", "MPUpdate.watch", &forged.to_string(), app)
            .unwrap_err()
            .error_code(),
        1302,
    );
    assert_eq!(
        invoke("MPUpdate.watch", &unbound, None, app)
            .unwrap_err()
            .error_code(),
        9011
    );
    assert_eq!(
        fixture
            .sdk
            .bridge_subscribe("MPUpdate", &first, app)
            .err()
            .unwrap()
            .error_code(),
        9012
    );

    let watch = |ticket: &str| {
        invoke("MPUpdate.watch", ticket, None, app).unwrap()["sub"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first_watch = watch(&first);
    let first_extra = watch(&first);
    let second_watch = watch(&second);
    invoke("MPUpdate.unwatch", &second, Some(&first_watch), app).unwrap();

    let expect = |sub: &str, vector| BridgeEvent::Event {
        sub: sub.to_owned(),
        seq: 1,
        payload: ReadinessEvent::Readiness { vector },
    };
    let mut first_events = fixture
        .sdk
        .bridge_subscribe("MPUpdate", &first, app)
        .unwrap();
    let mut second_events = fixture
        .sdk
        .bridge_subscribe("MPUpdate", &second, None)
        .unwrap();
    let first_frame = first_events.next().await;
    assert_eq!(
        first_frame,
        Some(expect(&first_watch, first_session.readiness().unwrap()))
    );
    assert_eq!(
        serde_json::to_value(first_frame).unwrap()["payload"]["kind"],
        "readiness"
    );
    assert_eq!(
        first_events.next().await,
        Some(expect(&first_extra, first_session.readiness().unwrap()))
    );
    assert_eq!(
        second_events.next().await,
        Some(expect(&second_watch, second_session.readiness().unwrap()))
    );

    for _ in 0..2 {
        invoke("MPUpdate.unwatch", &first, Some(&first_extra), app).unwrap();
    }
    fixture
        .sdk
        .close_launch_ticket(&first, &fixture.app_id)
        .unwrap();
    assert_eq!(
        first_events.next().await,
        Some(BridgeEvent::End { sub: first_watch })
    );
    assert_eq!(first_events.next().await, None);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), second_events.next())
            .await
            .is_err()
    );

    let cancel = second_events.cancellation();
    let (event, ()) = tokio::join!(second_events.next(), async {
        tokio::task::yield_now().await;
        tokio::task::spawn_blocking(move || {
            cancel();
            cancel();
        })
        .await
        .unwrap();
    });
    assert_eq!(event, None);
    assert!(fixture
        .sdk
        .bridge_subscribe("MPUpdate", &second, app)
        .is_err());
}

/// A bound container can recover on its existing host callback after delivery stalls.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_deliver_readiness_overflow_and_resume_on_the_same_host_callback() {
    use mp_sdk_core::{app_session::BindOptions, bridge::BridgeEvent};

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let options = BindOptions {
        launch_ticket: &ticket,
        host_user_token: Some(fixture.host_user.expose()),
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let ((), bound) = tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, options),
        );
        bound.unwrap();

        let invoke = |event: &str, data: Value| {
            let mut request = data;
            request["__mp"] =
                json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
            fixture
                .sdk
                .bridge_invoke(
                    "MPUpdate",
                    event,
                    &request.to_string(),
                    Some(&fixture.app_id),
                )
                .unwrap()
        };
        let watch = || {
            invoke("MPUpdate.watch", json!({}))["sub"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let first = watch();
        fixture
            .sdk
            .bind_app(&fixture.app_id, options)
            .await
            .unwrap();
        let mut host = fixture
            .sdk
            .bridge_subscribe("MPUpdate", &ticket, Some(&fixture.app_id))
            .unwrap();
        let initial = serde_json::to_value(host.next().await).unwrap();
        assert_eq!(initial["sub"], first);
        assert_eq!(initial["seq"], 1);
        assert_eq!(initial["payload"]["vector"]["account"], "authenticated");
        for (seq, account) in [(2, "binding"), (3, "authenticated")] {
            let packet = tokio::time::timeout(Duration::from_millis(150), host.next())
                .await
                .expect("account change between watch and host attachment should be buffered");
            let packet = serde_json::to_value(packet).unwrap();
            assert_eq!(packet["sub"], first);
            assert_eq!(packet["seq"], seq);
            assert_eq!(packet["payload"]["vector"]["account"], account);
        }

        for _ in 0..128 {
            fixture
                .sdk
                .bind_app(&fixture.app_id, options)
                .await
                .unwrap();
        }
        let oldest = serde_json::to_value(host.next().await).unwrap();
        assert_eq!(oldest["sub"], first);
        assert_eq!(oldest["seq"], 4);
        assert_eq!(oldest["payload"]["vector"]["account"], "binding");
        fixture
            .sdk
            .bind_app(&fixture.app_id, options)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(host.next().await).unwrap(),
            json!({
                "type":"error", "sub":first, "code":9015, "error_key":"sdk.event_overflow",
                "errMsg":"MPUpdate.onEvent:fail event queue overflow"
            })
        );

        invoke("MPUpdate.unwatch", json!({"sub":first}));
        let recovered = watch();
        assert_ne!(recovered, first);
        let latest = serde_json::to_value(host.next().await).unwrap();
        assert_eq!(latest["sub"], recovered);
        assert_eq!(latest["seq"], 1);
        assert_eq!(latest["payload"]["vector"]["account"], "authenticated");

        fixture
            .sdk
            .bind_app(&fixture.app_id, options)
            .await
            .unwrap();
        fixture
            .sdk
            .close_launch_ticket(&ticket, &fixture.app_id)
            .unwrap();
        assert_eq!(host.next().await, Some(BridgeEvent::End { sub: recovered }));
        assert_eq!(host.next().await, None);
    })
    .await
    .expect("bridge events should arrive and release the closed ticket");
}

/// An Auth receipt for the wrong WSS gateway must fail before the SDK opens a socket.
#[cfg(all(feature = "updates", feature = "im"))]
#[tokio::test]
async fn should_reject_a_different_im_gateway_before_opening_a_socket() {
    use mp_sdk_core::{app_session::BindOptions, SdkError};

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
        assert!(matches!(result, Err(SdkError::ConfigurationError(ref message))
            if message == "platform IM credentials point to a different gateway"));
        assert!(tokio::time::timeout(Duration::from_millis(25), wrong_gateway.accept()).await.is_err());
    }).await.unwrap();
    fixture.sdk.shutdown().await.unwrap();
}

/// A real credentials denial is sent to the IM stream for its originating launch only.
#[cfg(all(feature = "updates", feature = "im"))]
#[tokio::test]
async fn should_deliver_im_credentials_denial_only_to_the_originating_connection_watch() {
    use mp_sdk_core::app_session::BindOptions;

    let fixture =
        AppBindingFixture::with_builder(|builder| builder.im_wire2("mp_fixture", [24; 32])).await;
    let first = fixture.authorize(true).await;
    let second = fixture.authorize(false).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let bind = |ticket| {
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: ticket,
                host_user_token: Some(fixture.host_user.expose()),
            },
        )
    };
    let call = |event: &str, ticket: &str, args: Value| {
        let mut request = args;
        request["__mp"] =
            json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
        fixture
            .sdk
            .bridge_invoke("MPIM", event, &request.to_string(), Some(&fixture.app_id))
    };
    let watch = |ticket| call("MPIM.watch", ticket, json!({}));

    tokio::time::timeout(Duration::from_secs(5), async {
        let ((), bound) = tokio::join!(fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
            "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
        }})), bind(&first));
        let bound = bound.unwrap();
        bind(&second).await.unwrap();

        let active = watch(&first).unwrap()["sub"].as_str().unwrap().to_owned();
        let other = watch(&second).unwrap()["sub"].as_str().unwrap().to_owned();
        let attach = |ticket| fixture.sdk.bridge_subscribe("MPIM", ticket, Some(&fixture.app_id)).unwrap();
        let mut stream = attach(&first);
        let mut foreign_stream = attach(&second);
        for (stream, sub) in [(&mut stream, &active), (&mut foreign_stream, &other)] {
            assert_eq!(serde_json::to_value(stream.next().await).unwrap(), json!({
                "type":"event", "sub":sub, "seq":1, "payload":{"kind":"connection", "state":"offline"}
            }));
        }
        call("MPIM.unwatch", &second, json!({"sub":active})).unwrap();

        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let auth = async {
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/authorize").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["scope"], "im.session");
            reply(&mut wire, "200 OK", json!({"code":0,"data":{
                "status":"code", "code":code.expose(), "expires_in":60
            }})).await;
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert!(fields["code"] == code.expose());
            assert_eq!(body["code_challenge"], URL_SAFE_NO_PAD.encode(Sha256::digest(&fields["code_verifier"])));
            reply(&mut wire, "200 OK", json!({"access_token":access.expose(),"token_type":"Bearer","scope":"im.session","expires_in":900})).await;

            let (mut wire, headers, _) = read_request(&fixture.server, "/oauth2/im:credentials").await;
            assert!(headers["authorization"] == format!("Bearer {}", access.expose()));
            assert!(headers["x-device-session"] == device.expose());
            let mut proof_input = b"mp-im:wire2-device-key:v1\0".to_vec();
            proof_input.extend(device.hash());
            proof_input.extend(hex::decode(&headers["x-wire2-device-key"]).unwrap());
            let proof = Signature::from_slice(&hex::decode(&headers["x-wire2-device-proof"]).unwrap()).unwrap();
            fixture.signer.0.verifying_key().verify_strict(&proof_input, &proof).unwrap();
            reply(&mut wire, "403 Forbidden", json!({"code":3801,"error_key":"error.im.session","message":"private fixture denial"})).await;
        };
        let ((), denied) = tokio::join!(auth, bound.im());
        assert_eq!(denied.err().unwrap().error_code(), 3801);
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), json!({
            "type":"error", "sub":active, "code":3801,"error_key":"error.im.session",
            "errMsg":"MPIM.onEvent:fail IM session not allowed"
        }));
        assert!(tokio::time::timeout(Duration::from_millis(25), foreign_stream.next()).await.is_err());
        fixture.sdk.close_launch_ticket(&first, &fixture.app_id).unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), json!({"type":"end","sub":active}));
    }).await.expect("IM stream and fixture should settle");
}

/// One auth watch observes binding, issued scopes, and platform-confirmed grant revocation.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_stream_bound_account_and_confirmed_oauth_grant_changes() {
    use mp_sdk_core::app_session::BindOptions;

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let restricted = fixture
        .authorize_for_scopes(&fixture.app_id, false, &[], None, None, &["openid"])
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let call = |event, ticket: &str, mut args: Value| {
        args["__mp"] =
            json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
        fixture
            .sdk
            .bridge_invoke("MPAuth", event, &args.to_string(), Some(&fixture.app_id))
            .unwrap()
    };
    let sub = call("MPAuth.watch", &ticket, json!({}))["sub"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut stream = fixture
        .sdk
        .bridge_subscribe("MPAuth", &ticket, Some(&fixture.app_id))
        .unwrap();
    let event = |seq, payload| json!({"type":"event","sub":sub,"seq":seq,"payload":payload});
    let change = |account_state, scopes| json!({"kind":"auth_changed","account_state":account_state,"scopes":scopes});

    tokio::time::timeout(Duration::from_secs(5), async {
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(1, change("unbound", json!([]))));
        let ((), session) = tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {
                launch_ticket: &ticket, host_user_token: Some(fixture.host_user.expose())
            }),
        );
        let session = session.unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(2, change("authenticated", json!([]))));
        fixture.sdk.bind_app(&fixture.app_id, BindOptions {
            launch_ticket: &restricted, host_user_token: Some(fixture.host_user.expose()),
        }).await.unwrap();
        let restricted_sub = call("MPAuth.watch", &restricted, json!({}))["sub"].as_str().unwrap().to_owned();
        let mut restricted_stream = fixture.sdk.bridge_subscribe("MPAuth", &restricted, Some(&fixture.app_id)).unwrap();
        assert_eq!(serde_json::to_value(restricted_stream.next().await).unwrap(), json!({"type":"event","sub":restricted_sub,"seq":1,"payload":change("authenticated", json!([]))}));

        let tokens = session.token_provider(&["offline_access", "im.session"]).unwrap();
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let refresh = OpaqueToken::generate(TokenPrefix::RefreshToken).unwrap();
        let serve_grant = async {
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/authorize").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["scope"], "im.session offline_access");
            reply(&mut wire, "200 OK", json!({"code":0,"data":{
                "status":"code","code":code.expose(),"expires_in":60
            }})).await;
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert!(fields["code"] == code.expose());
            assert_eq!(body["code_challenge"], URL_SAFE_NO_PAD.encode(Sha256::digest(&fields["code_verifier"])));
            reply(&mut wire, "200 OK", json!({
                "access_token":access.expose(),"refresh_token":refresh.expose(),"token_type":"Bearer",
                "scope":"im.session offline_access","expires_in":2
            })).await;
        };
        let ((), receipt) = tokio::join!(serve_grant, tokens.current());
        let receipt = receipt.unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(3, change("authenticated", json!(["im.session", "offline_access"]))));
        assert!(tokio::time::timeout(Duration::from_millis(25), restricted_stream.next()).await.is_err());

        tokio::time::pause();
        let (expired, ()) = tokio::join!(stream.next(), async {
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(2)).await;
        });
        tokio::time::resume();
        assert_eq!(serde_json::to_value(expired).unwrap(), event(4, change("authenticated", json!([]))));

        let revoke = async {
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert!(fields["refresh_token"] == refresh.expose());
            reply(&mut wire, "401 Unauthorized", json!({"code":3414,"message":"private reason"})).await;
        };
        let ((), revoked) = tokio::join!(revoke, tokens.refresh_expired(&receipt));
        assert_eq!(revoked.unwrap_err().error_code(), 3414);
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(5, json!({"kind":"authorization_revoked"})));
        assert!(tokio::time::timeout(Duration::from_millis(25), restricted_stream.next()).await.is_err());
        fixture.sdk.close_launch_ticket(&ticket, &fixture.app_id).unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), json!({"type":"end","sub":sub}));
    }).await.expect("auth watch and signed fixture should settle");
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

/// Closing one launch ticket ends only that container's readiness subscription.
#[cfg(feature = "updates")]
#[tokio::test]
async fn should_end_only_the_closed_ticket_readiness_subscription() {
    use mp_sdk_core::{
        app_session::BindOptions,
        readiness::{AccountState, ConnectionState, ImState},
    };

    let fixture = AppBindingFixture::new().await;
    let first_ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let mapping = Some(fixture.host_user.expose());
    let ((), first) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {
                launch_ticket: &first_ticket,
                host_user_token: mapping,
            })
        )
    })
    .await
    .unwrap();
    let first = first.unwrap();
    let second_ticket = fixture.authorize(false).await;
    let second = fixture
        .sdk
        .bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &second_ticket,
                host_user_token: mapping,
            },
        )
        .await
        .unwrap();
    assert_eq!(first.epoch(), second.epoch());
    let mut first_events = first.subscribe_readiness().unwrap();
    let mut second_events = second.subscribe_readiness().unwrap();
    let initial = second_events.current().unwrap();
    assert_eq!(initial.account, AccountState::Authenticated);
    assert_eq!(
        (initial.connection, initial.im),
        (ConnectionState::Offline, ImState::Disabled)
    );
    #[cfg(feature = "im")]
    assert_eq!(second.im().await.err().unwrap().error_code(), 9012);

    let (ended, ()) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(1), first_events.next()),
        async {
            tokio::task::yield_now().await;
            fixture
                .sdk
                .close_launch_ticket(&first_ticket, &fixture.app_id)
                .unwrap();
        },
    );
    assert_eq!(ended.unwrap().unwrap_err().error_code(), 1302);
    assert_eq!(second_events.current().unwrap(), initial);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), second_events.next())
            .await
            .is_err()
    );
    fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    assert_eq!(second_events.next().await.unwrap_err().error_code(), 9010);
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
        exchange(&server, "/v1/dist/device:register", &host.host_key, &sign_key, json!({
            "device_key_ref": sample["launch_request"]["device_key_ref"],
            "manifest_token": manifest.expose(),
            "manifest_token_expires_at": (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339()
        })).await;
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
                return Err(mp_sdk_core::SdkError::Api {
                    code: 1101,
                    message: "fixture access token expired".into(),
                });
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
