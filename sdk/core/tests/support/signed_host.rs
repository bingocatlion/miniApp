//! Loopback distribution and device-auth fixtures shared by native SDK contracts.

use std::{collections::HashMap, sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey};
use mp_kernel::{
    host_key::{derive_sign_key, GeneratedHostKey},
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use mp_sdk_core::{device_session::DeviceSigner, MpConfig, MpSdkBuilder, SdkResult};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

pub(super) struct TestSigner(pub(super) SigningKey);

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

pub(super) struct CapturedRequest {
    pub(super) body: Value,
    pub(super) headers: HashMap<String, String>,
}

/// Capture and verify a signed request before replying with a platform envelope.
pub(super) async fn exchange(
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
pub(super) async fn exchange_envelope(
    listener: &TcpListener,
    path: &str,
    host: &str,
    sign_key: &[u8; 32],
    status: &str,
    response: Value,
) -> CapturedRequest {
    let (mut stream, headers, bytes) = read_request(listener, path).await;
    assert_eq!(headers["x-sdk-version"], env!("CARGO_PKG_VERSION"));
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
pub(super) async fn read_request(
    listener: &TcpListener,
    path: &str,
) -> (
    BufReader<tokio::net::TcpStream>,
    HashMap<String, String>,
    Vec<u8>,
) {
    read_request_with_method(listener, "POST", path).await
}

/// Captures an HTTP request with an explicit method, allowing an empty GET or DELETE body.
pub(super) async fn read_request_with_method(
    listener: &TcpListener,
    method: &str,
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
    assert_eq!(line, format!("{method} {path} HTTP/1.1\r\n"));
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
    let content_length = if matches!(method, "GET" | "DELETE") {
        headers
            .get("content-length")
            .map(|value| value.parse().unwrap())
            .unwrap_or(0)
    } else {
        headers["content-length"].parse().unwrap()
    };
    let mut bytes = vec![0; content_length];
    stream.read_exact(&mut bytes).await.unwrap();
    (stream, headers, bytes)
}

/// Answer a request with a JSON envelope or OAuth receipt.
pub(super) async fn reply(
    stream: &mut BufReader<tokio::net::TcpStream>,
    status: &str,
    response: Value,
) {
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

#[cfg(feature = "updates")]
pub(super) struct AppBindingFixture {
    pub(super) server: TcpListener,
    pub(super) sdk: Arc<mp_sdk_core::MpSdk>,
    pub(super) host: String,
    pub(super) host_secret: zeroize::Zeroizing<String>,
    pub(super) signing_key: zeroize::Zeroizing<[u8; 32]>,
    pub(super) signer: Arc<TestSigner>,
    pub(super) app_id: String,
    pub(super) device_ref: String,
    pub(super) user_ref: String,
    pub(super) host_user: OpaqueToken,
    pub(super) request_domains: Vec<String>,
    pub(super) _temp: tempfile::TempDir,
}

#[cfg(feature = "updates")]
impl AppBindingFixture {
    /// Create an isolated SDK and its signed mock distribution and Auth server.
    pub(super) async fn new() -> Self {
        Self::with_virtual_file_prefix("difile://").await
    }

    /// Configure the SDK with the same virtual scheme as its fixture host.
    pub(super) async fn with_virtual_file_prefix(prefix: &str) -> Self {
        Self::with_builder(|builder| builder.virtual_file_prefix(prefix)).await
    }

    /// Applies optional host features before building the SDK.
    pub(super) async fn with_builder(configure: impl FnOnce(MpSdkBuilder) -> MpSdkBuilder) -> Self {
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
    pub(super) fn restart_config(&self) -> MpConfig {
        MpConfig {
            host_key: self.host.clone(),
            host_secret: self.host_secret.clone(),
            base_url: self.sdk.base_url().as_str().to_owned(),
            storage_root: self.sdk.storage_root().to_owned(),
        }
    }

    /// Issue an authentic launch ticket before exercising application binding.
    pub(super) async fn authorize(&self, enroll: bool) -> String {
        self.authorize_with_capabilities(enroll, &["im"]).await
    }

    /// Issue a signed launch receipt with the requested reviewed capabilities.
    pub(super) async fn authorize_with_capabilities(
        &self,
        enroll: bool,
        capabilities: &[&str],
    ) -> String {
        self.authorize_for_release(enroll, capabilities, None, None)
            .await
    }

    /// Issue a signed launch receipt containing the selected release when supplied.
    pub(super) async fn authorize_for_release(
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
    pub(super) async fn authorize_for_selector(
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
    pub(super) async fn authorize_for_scopes(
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
    pub(super) async fn reply_to_binding(&self, status: &str, response: Value) {
        self.reply_to_host_binding(Some(self.host_user.expose()), status, response)
            .await;
    }

    /// Checks that the device signed a fresh challenge for the supplied host account token.
    pub(super) async fn reply_to_host_binding(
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
    pub(super) async fn bind_launch(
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
