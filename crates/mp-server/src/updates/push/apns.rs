//! APNS（Apple Push Notification Service）推送提供者。
//!
//! 使用 Token-based (JWT) 认证，通过 HTTP/2 接口发送推送通知。
//! 配置缺失时优雅降级为不可用状态。
//!
//! ## 环境变量
//!
//! - `APNS_KEY_ID` — APNS 密钥 ID
//! - `APNS_TEAM_ID` — Apple Developer Team ID
//! - `APNS_PRIVATE_KEY_PATH` — APNS 私钥文件路径（.p8 格式）
//! - `APNS_TOPIC` — APNS 主题（通常为 App Bundle ID）
//! - `APNS_ENVIRONMENT` — 环境：`production` 或 `sandbox`（默认 sandbox）

use super::provider::{ExternalPushProvider, PushPayload, PushResult};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const APNS_PRODUCTION_URL: &str = "https://api.push.apple.com";
const APNS_SANDBOX_URL: &str = "https://api.sandbox.push.apple.com";
/// APNS JWT token validity (recommended refresh at ≤ 60 min)
const APNS_JWT_VALIDITY_SECS: u64 = 3300; // 55 minutes

fn token_log_fingerprint(token: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    (token.len(), hasher.finish())
}

/// APNS 推送提供者配置
#[derive(Debug, Clone)]
pub struct ApnsConfig {
    /// APNS 密钥 ID
    pub key_id: Option<String>,
    /// Apple Developer Team ID
    pub team_id: Option<String>,
    /// APNS 私钥文件路径
    pub private_key_path: Option<String>,
    /// APNS 主题（Bundle ID）
    pub topic: Option<String>,
    /// APNS 证书路径（可选，启用证书模式时用于过期预警）
    pub certificate_path: Option<String>,
    /// 是否使用生产环境
    pub production: bool,
}

impl ApnsConfig {
    /// 从环境变量加载配置
    pub fn from_env() -> Self {
        let production = std::env::var("APNS_ENVIRONMENT")
            .ok()
            .map(|v| v.to_lowercase() == "production")
            .unwrap_or(false);
        Self {
            key_id: std::env::var("APNS_KEY_ID").ok().filter(|s| !s.is_empty()),
            team_id: std::env::var("APNS_TEAM_ID").ok().filter(|s| !s.is_empty()),
            private_key_path: std::env::var("APNS_PRIVATE_KEY_PATH")
                .ok()
                .filter(|s| !s.is_empty()),
            certificate_path: std::env::var("APNS_CERT_PEM_PATH")
                .ok()
                .filter(|s| !s.is_empty()),
            topic: std::env::var("APNS_TOPIC").ok().filter(|s| !s.is_empty()),
            production,
        }
    }

    /// 配置是否有效
    pub fn is_configured(&self) -> bool {
        self.key_id.is_some()
            && self.team_id.is_some()
            && self.private_key_path.is_some()
            && self.topic.is_some()
    }

    #[cfg(test)]
    fn base_url(&self) -> &str {
        if self.production {
            APNS_PRODUCTION_URL
        } else {
            APNS_SANDBOX_URL
        }
    }

    /// Select the APNS host from the endpoint's immutable sandbox bit.
    fn endpoint_base_url(app_sandbox: bool) -> &'static str {
        if app_sandbox {
            APNS_SANDBOX_URL
        } else {
            APNS_PRODUCTION_URL
        }
    }
}

/// APNS 推送提供者
pub struct ApnsProvider {
    config: ApnsConfig,
    client: reqwest::Client,
    /// Cached private key bytes (loaded once at construction)
    private_key_pem: Option<Vec<u8>>,
    /// Cached JWT token and its creation timestamp
    jwt_cache: std::sync::Mutex<Option<(String, u64)>>,
    #[cfg(test)]
    test_base_url: Option<String>,
}

impl std::fmt::Debug for ApnsProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApnsProvider")
            .field("config", &self.config)
            .field("has_private_key", &self.private_key_pem.is_some())
            .finish()
    }
}

impl ApnsProvider {
    /// 创建新的 APNS 推送提供者
    pub fn new(config: ApnsConfig) -> Self {
        Self::warn_certificate_expiry(config.certificate_path.as_deref());

        let private_key_pem =
            config
                .private_key_path
                .as_deref()
                .and_then(|path| match std::fs::read(path) {
                    Ok(data) => {
                        log::info!("APNS: loaded private key");
                        Some(data)
                    }
                    Err(e) => {
                        log::error!("APNS: failed to read private key: {}", e);
                        None
                    }
                });

        if config.is_configured() && private_key_pem.is_some() {
            log::info!(
                "APNS push provider initialized (env={}, topic={:?})",
                if config.production {
                    "production"
                } else {
                    "sandbox"
                },
                config.topic,
            );
        } else {
            log::warn!("APNS push provider created but not fully configured");
        }

        Self::with_private_key(config, private_key_pem)
    }

    /// Builds an APNs provider from one host's decrypted credential without reading a file.
    #[cfg(feature = "diesel-backend")]
    pub(super) fn from_host_credential(
        team_id: String,
        key_id: String,
        topic: String,
        private_key_pem: Vec<u8>,
        production: bool,
    ) -> Self {
        Self::with_private_key(
            ApnsConfig {
                key_id: Some(key_id),
                team_id: Some(team_id),
                private_key_path: None,
                topic: Some(topic),
                certificate_path: None,
                production,
            },
            Some(private_key_pem),
        )
    }

    /// Shares transport and JWT setup between file and host credential sources.
    fn with_private_key(config: ApnsConfig, private_key_pem: Option<Vec<u8>>) -> Self {
        let client_builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10));
        #[cfg(test)]
        let client_builder = client_builder.no_proxy();
        let client = client_builder.build().unwrap_or_default();

        Self {
            config,
            client,
            private_key_pem,
            jwt_cache: std::sync::Mutex::new(None),
            #[cfg(test)]
            test_base_url: None,
        }
    }

    /// 从环境变量创建
    pub fn from_env() -> Self {
        Self::new(ApnsConfig::from_env())
    }

    #[cfg(test)]
    fn with_test_base_url(config: ApnsConfig, base_url: String) -> Self {
        let mut provider = Self::new(config);
        provider.test_base_url = Some(base_url);
        provider
    }

    fn warn_certificate_expiry(cert_path: Option<&str>) {
        let Some(path) = cert_path else {
            return;
        };

        let cert_bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) => {
                log::warn!("APNS cert warning check skipped, read failed: error={}", e);
                return;
            }
        };

        let mut reader = std::io::BufReader::new(cert_bytes.as_slice());
        let certs: Vec<rustls::pki_types::CertificateDer<'static>> =
            rustls_pemfile::certs(&mut reader)
                .filter_map(Result::ok)
                .collect();

        if certs.is_empty() {
            log::warn!("APNS cert warning check skipped: no certificate found");
            return;
        }

        let now_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        for cert in certs {
            match x509_parser::parse_x509_certificate(cert.as_ref()) {
                Ok((_, parsed)) => {
                    let not_after_ts = parsed.validity().not_after.timestamp();
                    let secs_left = not_after_ts - now_ts;
                    let days_left = secs_left / 86_400;

                    if days_left <= 30 {
                        log::warn!(
                            "APNS certificate expires soon: days_left={}, not_after_unix={}",
                            days_left,
                            not_after_ts
                        );
                    } else {
                        log::info!("APNS certificate validity check: days_left={}", days_left);
                    }
                }
                Err(e) => {
                    log::warn!("APNS cert parse failed during expiry check: error={}", e);
                }
            }
        }
    }

    /// Generate or return cached APNS JWT token
    fn get_jwt_token(&self) -> Result<String, String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Check cache
        {
            let cache = self.jwt_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((ref token, created_at)) = *cache {
                if now - created_at < APNS_JWT_VALIDITY_SECS {
                    return Ok(token.clone());
                }
            }
        }

        // Generate new token
        let key_id = self.config.key_id.as_deref().ok_or("missing key_id")?;
        let team_id = self.config.team_id.as_deref().ok_or("missing team_id")?;
        let pem = self
            .private_key_pem
            .as_deref()
            .ok_or("missing private key")?;

        let encoding_key = jsonwebtoken::EncodingKey::from_ec_pem(pem)
            .map_err(|e| format!("invalid APNS P8 key: {}", e))?;

        let header = jsonwebtoken::Header {
            alg: jsonwebtoken::Algorithm::ES256,
            kid: Some(key_id.to_string()),
            ..Default::default()
        };

        #[derive(serde::Serialize)]
        struct Claims {
            iss: String,
            iat: u64,
        }

        let claims = Claims {
            iss: team_id.to_string(),
            iat: now,
        };

        let token = jsonwebtoken::encode(&header, &claims, &encoding_key)
            .map_err(|e| format!("JWT encode failed: {}", e))?;

        // Update cache
        {
            let mut cache = self.jwt_cache.lock().unwrap_or_else(|e| e.into_inner());
            *cache = Some((token.clone(), now));
        }

        Ok(token)
    }

    /// Select the APNS push type for normal or VoIP delivery.
    fn endpoint_push_type(apns_voip: bool) -> &'static str {
        if apns_voip {
            "voip"
        } else {
            "alert"
        }
    }

    /// Send using endpoint-specific APNS host and push-type options.
    async fn send_with_endpoint_options(
        &self,
        device_token: &str,
        payload: &PushPayload,
        app_sandbox: bool,
        apns_voip: bool,
    ) -> PushResult {
        if !self.is_available() {
            return PushResult::Unavailable("APNS not configured".to_string());
        }

        let token = match self.get_jwt_token() {
            Ok(t) => t,
            Err(e) => {
                log::error!("APNS: JWT generation failed: {}", e);
                return PushResult::Unavailable(format!("APNS JWT error: {}", e));
            }
        };

        let base_url = {
            #[cfg(test)]
            if let Some(base_url) = self.test_base_url.as_deref() {
                base_url.to_string()
            } else {
                ApnsConfig::endpoint_base_url(app_sandbox).to_string()
            }
            #[cfg(not(test))]
            {
                ApnsConfig::endpoint_base_url(app_sandbox).to_string()
            }
        };
        let url = format!("{base_url}/3/device/{device_token}");

        let mut alert = serde_json::Map::new();
        if let Some(ref title) = payload.title {
            alert.insert(
                "title".to_string(),
                serde_json::Value::String(title.clone()),
            );
        }
        if let Some(ref body) = payload.body {
            alert.insert("body".to_string(), serde_json::Value::String(body.clone()));
        }

        let mut aps = serde_json::Map::new();
        if !alert.is_empty() {
            aps.insert("alert".to_string(), serde_json::Value::Object(alert));
        }
        if let Some(badge) = payload.badge {
            aps.insert("badge".to_string(), serde_json::Value::Number(badge.into()));
        }
        if let Some(ref sound) = payload.sound {
            aps.insert(
                "sound".to_string(),
                serde_json::Value::String(sound.clone()),
            );
        }

        let mut body_json = serde_json::Map::new();
        body_json.insert("aps".to_string(), serde_json::Value::Object(aps));
        for (k, v) in &payload.data {
            body_json.insert(k.clone(), serde_json::Value::String(v.clone()));
        }

        let (token_len, token_hash) = token_log_fingerprint(device_token);
        log::debug!(
            "APNS push: sending to token_hash={:016x}, token_len={}",
            token_hash,
            token_len
        );

        let topic = self.config.topic.as_deref().unwrap_or("");
        let response = match self
            .client
            .post(&url)
            .header("authorization", format!("bearer {}", token))
            .header("apns-topic", topic)
            .header("apns-push-type", Self::endpoint_push_type(apns_voip))
            .json(&body_json)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(error) => {
                log::warn!(
                    "APNS push: HTTP request failed: timeout={}, connect={}",
                    error.is_timeout(),
                    error.is_connect()
                );
                return PushResult::Transient("APNS HTTP request failed".to_string());
            }
        };

        let status = response.status();
        if status.is_success() {
            log::debug!(
                "APNS push: sent successfully to token_hash={:016x}, token_len={}",
                token_hash,
                token_len
            );
            PushResult::Sent
        } else if status == reqwest::StatusCode::GONE || status == reqwest::StatusCode::BAD_REQUEST
        {
            let problem = response
                .json::<serde_json::Value>()
                .await
                .unwrap_or_default();
            let reason = problem["reason"].as_str();
            if status == reqwest::StatusCode::GONE || reason == Some("BadDeviceToken") {
                log::info!(
                    "APNS push: invalid token_hash={:016x}, token_len={}, status={}, reason_present={}",
                    token_hash,
                    token_len,
                    status,
                    reason.is_some()
                );
                PushResult::InvalidToken
            } else {
                log::warn!(
                    "APNS push: bad request status={}, reason_present={}",
                    status,
                    reason.is_some()
                );
                PushResult::Unavailable(format!("APNS rejected request: {status}"))
            }
        } else if status == reqwest::StatusCode::FORBIDDEN {
            log::error!("APNS push: authentication failed (403)");
            PushResult::CredentialRejected
        } else if status.is_server_error() {
            log::warn!("APNS push: server error status={}", status);
            PushResult::Transient(format!("APNS server error: {}", status))
        } else {
            let body_text = response.text().await.unwrap_or_default();
            log::warn!(
                "APNS push: unexpected status={}, reason_present={}",
                status,
                !body_text.is_empty()
            );
            PushResult::Transient(format!("APNS error: status={}", status))
        }
    }
}

#[async_trait::async_trait]
impl ExternalPushProvider for ApnsProvider {
    fn name(&self) -> &str {
        "apns"
    }

    async fn send(&self, device_token: &str, payload: &PushPayload) -> PushResult {
        self.send_with_endpoint_options(device_token, payload, !self.config.production, false)
            .await
    }

    async fn send_endpoint(
        &self,
        endpoint: &crate::updates::push::ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
    ) -> PushResult {
        if endpoint.provider != crate::repository::DevicePushProvider::Apns {
            return PushResult::Unavailable("provider does not match endpoint mode".to_string());
        }
        if endpoint.key.token_type != 1 && endpoint.key.token_type != 9 {
            return PushResult::Unavailable("unsupported APNS endpoint token type".to_string());
        }
        if endpoint.apns_voip != (endpoint.key.token_type == 9) {
            return PushResult::Unavailable("invalid APNS VoIP endpoint metadata".to_string());
        }
        if endpoint.key.app_sandbox != endpoint.app_sandbox {
            return PushResult::Unavailable("invalid APNS sandbox endpoint metadata".to_string());
        }
        match endpoint.open_secret() {
            Ok(Some(_)) if !endpoint.apns_voip => {
                return PushResult::Unavailable(
                    "APNS alert endpoint cannot carry a secret".to_string(),
                )
            }
            Ok(_) => {}
            Err(error) => {
                return PushResult::Unavailable(format!(
                    "APNS endpoint secret unavailable: {error}"
                ))
            }
        }
        let token = match endpoint.open_token() {
            Ok(token) => token,
            Err(error) => {
                return PushResult::Unavailable(format!(
                    "device-token envelope unavailable: {error}"
                ))
            }
        };
        let token = match String::from_utf8(token) {
            Ok(token) => token,
            Err(_) => return PushResult::Unavailable("device token is not UTF-8".to_string()),
        };
        self.send_with_endpoint_options(&token, payload, endpoint.app_sandbox, endpoint.apns_voip)
            .await
    }

    fn is_available(&self) -> bool {
        self.config.key_id.is_some()
            && self.config.team_id.is_some()
            && self.config.topic.is_some()
            && self.private_key_pem.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::push::test_http;
    use std::io::Write;

    /// Generates a throwaway ES256 (P-256) PKCS#8 PEM key at test runtime.
    /// Replaces the PEM literal that was embedded in the source (license report R6):
    /// no key material is committed, and every run signs with a fresh key.
    fn test_ec_private_key() -> String {
        use aws_lc_rs::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
        let key =
            EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).expect("generate P-256 key");
        let der = key.to_pkcs8v1().expect("encode PKCS#8");
        crate::updates::push::test_http::pkcs8_pem(der.as_ref())
    }

    fn test_apns_config(key_path: &std::path::Path) -> ApnsConfig {
        ApnsConfig {
            key_id: Some("test-key".to_string()),
            team_id: Some("test-team".to_string()),
            private_key_path: Some(key_path.display().to_string()),
            certificate_path: None,
            topic: Some("com.example.test".to_string()),
            production: false,
        }
    }

    #[test]
    fn apns_config_not_configured_by_default() {
        let config = ApnsConfig {
            key_id: None,
            team_id: None,
            private_key_path: None,
            certificate_path: None,
            topic: None,
            production: false,
        };
        assert!(!config.is_configured());
    }

    #[test]
    fn apns_config_requires_all_three_fields() {
        let config = ApnsConfig {
            key_id: Some("KEY123".to_string()),
            team_id: Some("TEAM456".to_string()),
            private_key_path: None,
            certificate_path: None,
            topic: Some("com.example.app".to_string()),
            production: false,
        };
        assert!(
            !config.is_configured(),
            "missing private_key_path should be not configured"
        );
    }

    #[test]
    fn apns_config_configured_with_all_fields() {
        let config = ApnsConfig {
            key_id: Some("KEY123".to_string()),
            team_id: Some("TEAM456".to_string()),
            private_key_path: Some("/path/to/key.p8".to_string()),
            certificate_path: None,
            topic: Some("com.example.app".to_string()),
            production: true,
        };
        assert!(config.is_configured());
    }

    #[tokio::test]
    async fn apns_provider_unavailable_without_config() {
        let provider = ApnsProvider::new(ApnsConfig {
            key_id: None,
            team_id: None,
            private_key_path: None,
            certificate_path: None,
            topic: None,
            production: false,
        });
        assert!(!provider.is_available());
        let result = provider
            .send(
                "test-token",
                &PushPayload {
                    title: None,
                    body: Some("test".to_string()),
                    data: Default::default(),
                    badge: None,
                    sound: None,
                },
            )
            .await;
        assert!(matches!(result, PushResult::Unavailable(_)));
    }

    #[test]
    fn apns_base_url_matches_environment() {
        let sandbox = ApnsConfig {
            key_id: Some("K".to_string()),
            team_id: Some("T".to_string()),
            private_key_path: Some("/p".to_string()),
            certificate_path: None,
            topic: None,
            production: false,
        };
        assert_eq!(sandbox.base_url(), APNS_SANDBOX_URL);

        let prod = ApnsConfig {
            key_id: Some("K".to_string()),
            team_id: Some("T".to_string()),
            private_key_path: Some("/p".to_string()),
            certificate_path: None,
            topic: None,
            production: true,
        };
        assert_eq!(prod.base_url(), APNS_PRODUCTION_URL);
    }

    #[test]
    fn endpoint_metadata_selects_sandbox_and_voip_headers() {
        assert_eq!(ApnsConfig::endpoint_base_url(true), APNS_SANDBOX_URL);
        assert_eq!(ApnsConfig::endpoint_base_url(false), APNS_PRODUCTION_URL);
        assert_eq!(ApnsProvider::endpoint_push_type(true), "voip");
        assert_eq!(ApnsProvider::endpoint_push_type(false), "alert");
    }

    #[tokio::test]
    async fn apns_http_contract_sends_topic_push_type_and_json_payload() {
        let mut key = tempfile::NamedTempFile::new().expect("temporary APNS key");
        key.write_all(test_ec_private_key().as_bytes())
            .expect("write APNS key");
        let (base_url, requests, server) = test_http::spawn(vec![(200, String::new())]);
        let provider = ApnsProvider::with_test_base_url(test_apns_config(key.path()), base_url);
        let result = provider
            .send(
                "apns-token",
                &PushPayload {
                    title: Some("title".to_string()),
                    body: Some("body".to_string()),
                    data: [("event".to_string(), "message".to_string())]
                        .into_iter()
                        .collect(),
                    badge: Some(3),
                    sound: Some("default".to_string()),
                },
            )
            .await;
        assert!(matches!(result, PushResult::Sent));
        let request = requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("APNS request captured");
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/3/device/apns-token");
        assert!(request.headers.contains("apns-topic: com.example.test"));
        assert!(request.headers.contains("apns-push-type: alert"));
        assert!(request.headers.contains("authorization: bearer "));
        let body: serde_json::Value = serde_json::from_slice(&request.body).expect("APNS JSON");
        assert_eq!(body["aps"]["alert"]["title"], "title");
        assert_eq!(body["aps"]["badge"], 3);
        assert_eq!(body["event"], "message");
        server.join().expect("APNS fixture thread");
    }

    #[tokio::test]
    async fn apns_http_contract_classifies_unregistered_token_as_invalid() {
        let mut key = tempfile::NamedTempFile::new().expect("temporary APNS key");
        key.write_all(test_ec_private_key().as_bytes())
            .expect("write APNS key");
        let (base_url, requests, server) =
            test_http::spawn(vec![(410, r#"{"reason":"Unregistered"}"#.to_string())]);
        let provider = ApnsProvider::with_test_base_url(test_apns_config(key.path()), base_url);
        let result = provider
            .send(
                "stale-token",
                &PushPayload::from_notification(&crate::updates::types::PushNotification {
                    app_id: 1,
                    user_id: 2,
                    device_ids: vec![3],
                    push_type: crate::updates::types::PushType::PtsUpdate,
                    update_message: None,
                    seq: None,
                }),
            )
            .await;
        assert!(matches!(result, PushResult::InvalidToken));
        requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("APNS invalid-token request captured");
        server.join().expect("APNS fixture thread");
    }

    /// Replays a rejected signing key without exposing the provider response body.
    #[tokio::test]
    async fn should_classify_apns_rejected_credentials_separately() {
        let mut key = tempfile::NamedTempFile::new().expect("temporary APNS key");
        key.write_all(test_ec_private_key().as_bytes()).unwrap();
        let (base_url, requests, server) = test_http::spawn(vec![(
            403,
            r#"{"reason":"InvalidProviderToken","extra":"fixture-private-detail"}"#.into(),
        )]);
        let provider = ApnsProvider::with_test_base_url(test_apns_config(key.path()), base_url);
        let result = provider
            .send(
                "fixture-device-token",
                &PushPayload {
                    title: None,
                    body: None,
                    data: Default::default(),
                    badge: None,
                    sound: None,
                },
            )
            .await;
        server.join().unwrap();
        assert_eq!(requests.try_iter().count(), 1);
        assert!(
            matches!(result, PushResult::CredentialRejected),
            "{result:?}"
        );
    }
}
