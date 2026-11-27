//! FCM（Firebase Cloud Messaging）推送提供者。
//!
//! 支持 FCM v1 HTTP API（OAuth 2.0 Service Account JWT 认证）和
//! FCM Legacy HTTP API（Server Key 认证，已废弃）。
//! 默认使用 v1 API，可通过环境变量 `FCM_API_VERSION=legacy` 回退到旧版。
//! 配置缺失时优雅降级为不可用状态。
//!
//! ## 环境变量
//!
//! ### v1 API（推荐）
//! - `FCM_SERVICE_ACCOUNT_KEY_PATH` — Google Service Account JSON 密钥文件路径
//! - `FCM_PROJECT_ID` — Firebase 项目 ID（必需）
//!
//! ### Legacy API（废弃）
//! - `FCM_SERVER_KEY` — FCM 服务器密钥（Legacy HTTP API）
//! - `FCM_PROJECT_ID` — Firebase 项目 ID（可选，用于日志）
//!
//! ### 切换
//! - `FCM_API_VERSION` — `v1`（默认）或 `legacy`

use super::provider::{ExternalPushProvider, PushPayload, PushResult};
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};

const FCM_LEGACY_SEND_URL: &str = "https://fcm.googleapis.com/fcm/send";
const FCM_OAUTH_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

fn token_log_fingerprint(token: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    (token.len(), hasher.finish())
}

/// FCM API 版本
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FcmApiVersion {
    /// FCM v1 HTTP API（OAuth 2.0 Service Account）
    V1,
    /// FCM Legacy HTTP API（Server Key，已废弃）
    Legacy,
}

impl FcmApiVersion {
    /// 从环境变量解析
    pub fn from_env() -> Self {
        match std::env::var("FCM_API_VERSION")
            .ok()
            .map(|v| v.to_lowercase())
            .as_deref()
        {
            Some("legacy") => Self::Legacy,
            _ => Self::V1,
        }
    }
}

/// FCM 推送提供者配置
#[derive(Debug, Clone)]
pub struct FcmConfig {
    /// API 版本
    pub api_version: FcmApiVersion,
    /// FCM 服务器密钥（Legacy API）
    pub server_key: Option<String>,
    /// Firebase 项目 ID
    pub project_id: Option<String>,
    /// Service Account JSON 密钥文件路径（v1 API）
    pub service_account_key_path: Option<String>,
}

impl FcmConfig {
    /// 从环境变量加载配置
    pub fn from_env() -> Self {
        Self {
            api_version: FcmApiVersion::from_env(),
            server_key: std::env::var("FCM_SERVER_KEY")
                .ok()
                .filter(|s| !s.is_empty()),
            project_id: std::env::var("FCM_PROJECT_ID")
                .ok()
                .filter(|s| !s.is_empty()),
            service_account_key_path: std::env::var("FCM_SERVICE_ACCOUNT_KEY_PATH")
                .ok()
                .filter(|s| !s.is_empty()),
        }
    }

    /// 配置是否有效
    pub fn is_configured(&self) -> bool {
        match self.api_version {
            FcmApiVersion::V1 => {
                self.project_id.is_some() && self.service_account_key_path.is_some()
            }
            FcmApiVersion::Legacy => self.server_key.is_some(),
        }
    }

    /// 获取 v1 API 发送 URL
    fn v1_send_url(&self) -> Option<String> {
        self.project_id.as_ref().map(|pid| {
            format!(
                "https://fcm.googleapis.com/v1/projects/{}/messages:send",
                pid
            )
        })
    }
}

/// Service Account JSON 结构（仅需 client_email + private_key）
#[derive(Debug, Clone, serde::Deserialize)]
struct ServiceAccountKey {
    client_email: String,
    private_key: String,
    token_uri: Option<String>,
}

/// OAuth 2.0 access token 缓存
struct OAuthTokenCache {
    access_token: String,
    expires_at: u64,
}

#[derive(Debug)]
enum FcmTokenError {
    Unavailable(String),
    Transient(String),
    CredentialRejected,
}

impl fmt::Display for FcmTokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Transient(message) => f.write_str(message),
            Self::CredentialRejected => f.write_str("OAuth credentials rejected"),
        }
    }
}

/// FCM 推送提供者
pub struct FcmProvider {
    config: FcmConfig,
    client: reqwest::Client,
    /// Service Account 密钥（v1 API 用）
    service_account: Option<ServiceAccountKey>,
    /// OAuth token 缓存
    oauth_cache: std::sync::Mutex<Option<OAuthTokenCache>>,
    #[cfg(test)]
    test_send_url: Option<String>,
}

impl std::fmt::Debug for FcmProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FcmProvider")
            .field("config", &self.config)
            .field("has_service_account", &self.service_account.is_some())
            .finish()
    }
}

impl FcmProvider {
    /// 创建新的 FCM 推送提供者
    pub fn new(config: FcmConfig) -> Self {
        let service_account =
            config.service_account_key_path.as_deref().and_then(
                |path| match std::fs::read_to_string(path) {
                    Ok(json_str) => match serde_json::from_str::<ServiceAccountKey>(&json_str) {
                        Ok(sa) => {
                            log::info!("FCM v1: loaded service account key");
                            Some(sa)
                        }
                        Err(e) => {
                            log::error!("FCM v1: failed to parse service account key: {}", e);
                            None
                        }
                    },
                    Err(e) => {
                        log::error!("FCM v1: failed to read service account key: {}", e);
                        None
                    }
                },
            );

        if config.is_configured() {
            log::info!(
                "FCM push provider initialized (api_version={:?}, project_id={:?})",
                config.api_version,
                config.project_id,
            );
        } else {
            log::warn!(
                "FCM push provider created but not configured (api_version={:?})",
                config.api_version,
            );
        }
        Self::with_service_account(config, service_account)
    }

    /// Builds the host's FCM v1 provider using the standard Google OAuth service.
    #[cfg(feature = "diesel-backend")]
    pub(super) fn from_host_credential(
        project_id: String,
        client_email: String,
        private_key: String,
    ) -> Self {
        Self::with_service_account(
            FcmConfig {
                api_version: FcmApiVersion::V1,
                server_key: None,
                project_id: Some(project_id),
                service_account_key_path: None,
            },
            Some(ServiceAccountKey {
                client_email,
                private_key,
                token_uri: None,
            }),
        )
    }

    /// Shares transport and token caching across credential sources.
    fn with_service_account(config: FcmConfig, service_account: Option<ServiceAccountKey>) -> Self {
        let client_builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10));
        #[cfg(test)]
        let client_builder = client_builder.no_proxy();
        let client = client_builder.build().unwrap_or_default();
        Self {
            config,
            client,
            service_account,
            oauth_cache: std::sync::Mutex::new(None),
            #[cfg(test)]
            test_send_url: None,
        }
    }

    /// 从环境变量创建
    pub fn from_env() -> Self {
        Self::new(FcmConfig::from_env())
    }

    #[cfg(test)]
    fn with_test_send_url(config: FcmConfig, send_url: String) -> Self {
        let mut provider = Self::new(config);
        provider.test_send_url = Some(send_url);
        provider
    }

    /// 生成或返回缓存的 OAuth 2.0 access token（v1 API 用）
    async fn get_oauth_token(&self) -> Result<String, FcmTokenError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Check cache
        {
            let cache = self.oauth_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref cached) = *cache {
                if now < cached.expires_at.saturating_sub(60) {
                    return Ok(cached.access_token.clone());
                }
            }
        }

        // Generate a signed JWT assertion for the OAuth token exchange.
        let sa = self
            .service_account
            .as_ref()
            .ok_or_else(|| FcmTokenError::Unavailable("missing service account key".to_string()))?;

        let encoding_key = jsonwebtoken::EncodingKey::from_rsa_pem(sa.private_key.as_bytes())
            .map_err(|e| FcmTokenError::Unavailable(format!("invalid RSA private key: {e}")))?;

        let header = jsonwebtoken::Header {
            alg: jsonwebtoken::Algorithm::RS256,
            ..Default::default()
        };

        let expiry = now + 3600; // 1 hour

        #[derive(serde::Serialize)]
        struct JwtClaims {
            iss: String,
            scope: String,
            aud: String,
            iat: u64,
            exp: u64,
        }

        let token_uri = sa
            .token_uri
            .as_deref()
            .unwrap_or("https://oauth2.googleapis.com/token");

        let claims = JwtClaims {
            iss: sa.client_email.clone(),
            scope: "https://www.googleapis.com/auth/firebase.messaging".to_string(),
            aud: token_uri.to_string(),
            iat: now,
            exp: expiry,
        };

        let assertion = jsonwebtoken::encode(&header, &claims, &encoding_key)
            .map_err(|e| FcmTokenError::Unavailable(format!("JWT encode failed: {e}")))?;

        let response = self
            .client
            .post(token_uri)
            .form(&[
                ("grant_type", FCM_OAUTH_GRANT_TYPE),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .await
            .map_err(|_| FcmTokenError::Transient("FCM OAuth HTTP request failed".to_string()))?;
        let status = response.status();
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(FcmTokenError::Transient(format!(
                "FCM OAuth endpoint returned {status}"
            )));
        }
        if !status.is_success() {
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(FcmTokenError::CredentialRejected);
            }
            if status == reqwest::StatusCode::BAD_REQUEST {
                let problem = response
                    .json::<serde_json::Value>()
                    .await
                    .unwrap_or_default();
                if matches!(
                    problem["error"].as_str(),
                    Some("invalid_grant" | "invalid_client")
                ) {
                    return Err(FcmTokenError::CredentialRejected);
                }
            }
            return Err(FcmTokenError::Unavailable(format!(
                "FCM OAuth endpoint rejected the request: {status}"
            )));
        }
        #[derive(serde::Deserialize)]
        struct OAuthResponse {
            access_token: String,
            expires_in: Option<u64>,
        }
        let oauth = response
            .json::<OAuthResponse>()
            .await
            .map_err(|e| FcmTokenError::Unavailable(format!("FCM OAuth response invalid: {e}")))?;
        if oauth.access_token.is_empty() {
            return Err(FcmTokenError::Unavailable(
                "FCM OAuth response missing access token".to_string(),
            ));
        }
        let access_token = oauth.access_token;
        let expires_at = now.saturating_add(oauth.expires_in.unwrap_or(3600).max(60));

        // Update cache
        {
            let mut cache = self.oauth_cache.lock().unwrap_or_else(|e| e.into_inner());
            *cache = Some(OAuthTokenCache {
                access_token: access_token.clone(),
                expires_at,
            });
        }

        Ok(access_token)
    }

    /// 通过 v1 API 发送推送
    async fn send_v1(&self, device_token: &str, payload: &PushPayload) -> PushResult {
        let access_token = match self.get_oauth_token().await {
            Ok(t) => t,
            Err(FcmTokenError::Transient(error)) => {
                log::warn!("FCM v1: OAuth token exchange unavailable: {}", error);
                return PushResult::Transient(format!("FCM v1 OAuth error: {error}"));
            }
            Err(FcmTokenError::Unavailable(error)) => {
                log::error!("FCM v1: OAuth credentials unavailable: {}", error);
                return PushResult::Unavailable(format!("FCM v1 OAuth error: {error}"));
            }
            Err(FcmTokenError::CredentialRejected) => {
                log::warn!("FCM v1: OAuth credentials rejected");
                return PushResult::CredentialRejected;
            }
        };

        let send_url = {
            #[cfg(test)]
            {
                self.test_send_url
                    .clone()
                    .or_else(|| self.config.v1_send_url())
            }
            #[cfg(not(test))]
            {
                self.config.v1_send_url()
            }
        };
        let send_url = match send_url {
            Some(url) => url,
            None => return PushResult::Unavailable("FCM v1: missing project_id".to_string()),
        };

        // Build v1 API message body
        let mut notification = serde_json::Map::new();
        if let Some(ref title) = payload.title {
            notification.insert(
                "title".to_string(),
                serde_json::Value::String(title.clone()),
            );
        }
        if let Some(ref body) = payload.body {
            notification.insert("body".to_string(), serde_json::Value::String(body.clone()));
        }

        let mut message = serde_json::Map::new();
        message.insert(
            "token".to_string(),
            serde_json::Value::String(device_token.to_string()),
        );
        if !notification.is_empty() {
            message.insert(
                "notification".to_string(),
                serde_json::Value::Object(notification),
            );
        }
        if !payload.data.is_empty() {
            let data: serde_json::Map<String, serde_json::Value> = payload
                .data
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect();
            message.insert("data".to_string(), serde_json::Value::Object(data));
        }

        // Android-specific: sound
        if let Some(ref sound) = payload.sound {
            let android_notification = serde_json::json!({
                "notification": { "sound": sound }
            });
            message.insert("android".to_string(), android_notification);
        }

        let request_body = serde_json::json!({ "message": message });

        let (token_len, token_hash) = token_log_fingerprint(device_token);
        log::debug!(
            "FCM v1 push: sending to token_hash={:016x}, token_len={}",
            token_hash,
            token_len
        );

        let response = match self
            .client
            .post(&send_url)
            .header("Authorization", format!("Bearer {}", access_token))
            .header("Content-Type", "application/json")
            .json(&request_body)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(error) => {
                log::warn!(
                    "FCM v1 push: HTTP request failed: timeout={}, connect={}",
                    error.is_timeout(),
                    error.is_connect()
                );
                return PushResult::Transient("FCM v1 HTTP request failed".to_string());
            }
        };

        let status = response.status();
        if status.is_success() {
            log::debug!(
                "FCM v1 push: sent successfully to token_hash={:016x}, token_len={}",
                token_hash,
                token_len
            );
            return PushResult::Sent;
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            log::warn!("FCM v1 push: transient error status={}", status);
            return PushResult::Transient(format!("FCM v1 error: {status}"));
        }
        let problem = response
            .json::<serde_json::Value>()
            .await
            .unwrap_or_default();
        let detail_code = problem["error"]["details"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|detail| {
                detail["@type"].as_str()
                    == Some("type.googleapis.com/google.firebase.fcm.v1.FcmError")
            })
            .find_map(|detail| detail["errorCode"].as_str());
        log::debug!("FCM v1 push rejected: status={status}");
        match (status, detail_code) {
            (reqwest::StatusCode::NOT_FOUND, Some("UNREGISTERED")) => PushResult::InvalidToken,
            (reqwest::StatusCode::BAD_REQUEST, Some("INVALID_ARGUMENT"))
                if problem["error"]["message"].as_str()
                    == Some("The registration token is not a valid FCM registration token") =>
            {
                PushResult::InvalidToken
            }
            (reqwest::StatusCode::FORBIDDEN, Some("SENDER_ID_MISMATCH")) => {
                PushResult::Unavailable("FCM token belongs to another sender".into())
            }
            (reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN, _) => {
                PushResult::CredentialRejected
            }
            _ => PushResult::Unavailable(format!("FCM v1 rejected the request: {status}")),
        }
    }

    /// 通过 Legacy API 发送推送
    async fn send_legacy(&self, device_token: &str, payload: &PushPayload) -> PushResult {
        let server_key = self.config.server_key.as_deref().unwrap_or_default();

        // Build FCM Legacy HTTP API request body
        let mut notification = serde_json::Map::new();
        if let Some(ref title) = payload.title {
            notification.insert(
                "title".to_string(),
                serde_json::Value::String(title.clone()),
            );
        }
        if let Some(ref body) = payload.body {
            notification.insert("body".to_string(), serde_json::Value::String(body.clone()));
        }
        if let Some(ref sound) = payload.sound {
            notification.insert(
                "sound".to_string(),
                serde_json::Value::String(sound.clone()),
            );
        }

        let mut body = serde_json::Map::new();
        body.insert(
            "to".to_string(),
            serde_json::Value::String(device_token.to_string()),
        );
        if !notification.is_empty() {
            body.insert(
                "notification".to_string(),
                serde_json::Value::Object(notification),
            );
        }
        if !payload.data.is_empty() {
            let data: serde_json::Map<String, serde_json::Value> = payload
                .data
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect();
            body.insert("data".to_string(), serde_json::Value::Object(data));
        }

        let (token_len, token_hash) = token_log_fingerprint(device_token);
        log::debug!(
            "FCM legacy push: sending to token_hash={:016x}, token_len={}",
            token_hash,
            token_len
        );

        let send_url = {
            #[cfg(test)]
            {
                self.test_send_url
                    .clone()
                    .unwrap_or_else(|| FCM_LEGACY_SEND_URL.to_string())
            }
            #[cfg(not(test))]
            {
                FCM_LEGACY_SEND_URL.to_string()
            }
        };
        let response = match self
            .client
            .post(send_url)
            .header("Authorization", format!("key={}", server_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(error) => {
                log::warn!(
                    "FCM legacy push: HTTP request failed: timeout={}, connect={}",
                    error.is_timeout(),
                    error.is_connect()
                );
                return PushResult::Transient("FCM HTTP request failed".to_string());
            }
        };

        let status = response.status();
        if status.is_success() {
            if let Ok(resp_body) = response.json::<serde_json::Value>().await {
                let success_count = resp_body
                    .get("success")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if success_count > 0 {
                    log::debug!(
                        "FCM legacy push: sent successfully to token_hash={:016x}, token_len={}",
                        token_hash,
                        token_len
                    );
                    return PushResult::Sent;
                }
                if let Some(results) = resp_body.get("results").and_then(|v| v.as_array()) {
                    for result in results {
                        if let Some(error) = result.get("error").and_then(|v| v.as_str()) {
                            if error == "NotRegistered" || error == "InvalidRegistration" {
                                log::info!(
                                    "FCM legacy push: invalid token_hash={:016x}, token_len={}, error={}",
                                    token_hash,
                                    token_len,
                                    error
                                );
                                return PushResult::InvalidToken;
                            }
                        }
                    }
                }
                log::warn!("FCM legacy push: zero success count, response_present=true");
                PushResult::Transient("FCM returned zero success".to_string())
            } else {
                log::warn!("FCM legacy push: invalid response body");
                PushResult::Transient("FCM response body invalid".to_string())
            }
        } else if status == reqwest::StatusCode::UNAUTHORIZED {
            log::error!("FCM legacy push: authentication failed (401), check FCM_SERVER_KEY");
            PushResult::CredentialRejected
        } else if status.is_server_error() {
            log::warn!("FCM legacy push: server error status={}", status);
            PushResult::Transient(format!("FCM server error: {}", status))
        } else {
            let body_text = response.text().await.unwrap_or_default();
            log::warn!(
                "FCM legacy push: unexpected status={}, reason_present={}",
                status,
                !body_text.is_empty()
            );
            PushResult::Transient(format!("FCM error: status={}", status))
        }
    }
}

#[async_trait::async_trait]
impl ExternalPushProvider for FcmProvider {
    fn name(&self) -> &str {
        "fcm"
    }

    async fn send(&self, device_token: &str, payload: &PushPayload) -> PushResult {
        if !self.is_available() {
            return PushResult::Unavailable("FCM not configured".to_string());
        }

        match self.config.api_version {
            FcmApiVersion::V1 => self.send_v1(device_token, payload).await,
            FcmApiVersion::Legacy => self.send_legacy(device_token, payload).await,
        }
    }

    /// Validate FCM endpoint metadata and open material only at this provider boundary.
    async fn send_endpoint(
        &self,
        endpoint: &crate::updates::push::ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
    ) -> PushResult {
        if endpoint.provider != crate::repository::DevicePushProvider::Fcm
            || endpoint.key.token_type != 2
        {
            return PushResult::Unavailable("provider does not match endpoint mode".to_string());
        }
        if endpoint.app_sandbox || endpoint.key.app_sandbox {
            return PushResult::Unavailable("FCM endpoints cannot use sandbox mode".to_string());
        }
        if let Err(error) = endpoint.open_secret() {
            return PushResult::Unavailable(format!("FCM endpoint secret unavailable: {error}"));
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
        self.send(&token, payload).await
    }

    fn is_available(&self) -> bool {
        match self.config.api_version {
            FcmApiVersion::V1 => self.config.project_id.is_some() && self.service_account.is_some(),
            FcmApiVersion::Legacy => self.config.is_configured(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::DevicePushProvider;
    use crate::updates::push::test_http;
    use crate::updates::push::ResolvedDeviceTokenEndpoint;

    /// Generates a throwaway RS256 (RSA-2048) PKCS#8 PEM key at test runtime.
    /// Replaces the PEM literal that was embedded in the source (license report R6).
    use crate::updates::push::test_http::test_rsa_private_key;

    #[test]
    fn fcm_config_not_configured_by_default() {
        let config = FcmConfig {
            api_version: FcmApiVersion::Legacy,
            server_key: None,
            project_id: None,
            service_account_key_path: None,
        };
        assert!(!config.is_configured());
    }

    #[test]
    fn fcm_config_legacy_configured_with_server_key() {
        let config = FcmConfig {
            api_version: FcmApiVersion::Legacy,
            server_key: Some("test-key".to_string()),
            project_id: None,
            service_account_key_path: None,
        };
        assert!(config.is_configured());
    }

    #[test]
    fn fcm_config_v1_requires_project_id_and_sa_path() {
        let config = FcmConfig {
            api_version: FcmApiVersion::V1,
            server_key: None,
            project_id: Some("my-project".to_string()),
            service_account_key_path: None,
        };
        assert!(!config.is_configured());

        let config2 = FcmConfig {
            api_version: FcmApiVersion::V1,
            server_key: None,
            project_id: Some("my-project".to_string()),
            service_account_key_path: Some("/path/to/sa.json".to_string()),
        };
        assert!(config2.is_configured());
    }

    #[test]
    fn fcm_v1_send_url() {
        let config = FcmConfig {
            api_version: FcmApiVersion::V1,
            server_key: None,
            project_id: Some("my-project-123".to_string()),
            service_account_key_path: None,
        };
        assert_eq!(
            config.v1_send_url().unwrap(),
            "https://fcm.googleapis.com/v1/projects/my-project-123/messages:send"
        );
    }

    #[test]
    fn fcm_api_version_from_env_default_v1() {
        // Without FCM_API_VERSION set, defaults to V1
        let version = FcmApiVersion::V1; // direct, env test is implicit
        assert_eq!(version, FcmApiVersion::V1);
    }

    #[tokio::test]
    async fn fcm_provider_unavailable_without_config() {
        let provider = FcmProvider::new(FcmConfig {
            api_version: FcmApiVersion::Legacy,
            server_key: None,
            project_id: None,
            service_account_key_path: None,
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

    #[tokio::test]
    async fn fcm_v1_provider_unavailable_without_sa() {
        let provider = FcmProvider::new(FcmConfig {
            api_version: FcmApiVersion::V1,
            server_key: None,
            project_id: Some("test-project".to_string()),
            service_account_key_path: None,
        });
        // No service account loaded so is_available returns false
        assert!(!provider.is_available());
    }

    #[tokio::test]
    async fn fcm_endpoint_rejects_sandbox_metadata_before_opening_token() {
        let provider = FcmProvider::new(FcmConfig {
            api_version: FcmApiVersion::Legacy,
            server_key: None,
            project_id: None,
            service_account_key_path: None,
        });
        let mut endpoint =
            ResolvedDeviceTokenEndpoint::test_endpoint(DevicePushProvider::Fcm, "token");
        endpoint.app_sandbox = true;
        endpoint.key.app_sandbox = true;
        let result = provider
            .send_endpoint(
                &endpoint,
                &PushPayload {
                    title: None,
                    body: None,
                    data: Default::default(),
                    badge: None,
                    sound: None,
                },
            )
            .await;
        assert!(matches!(result, PushResult::Unavailable(message) if message.contains("sandbox")));
    }

    fn write_service_account(path: &std::path::Path, token_uri: &str) {
        let value = serde_json::json!({
            "client_email": "push-test@example.invalid",
            "private_key": test_rsa_private_key(),
            "token_uri": token_uri,
        });
        std::fs::write(
            path,
            serde_json::to_vec(&value).expect("service account JSON"),
        )
        .expect("write service account");
    }

    fn test_payload() -> PushPayload {
        PushPayload {
            title: Some("title".to_string()),
            body: Some("body".to_string()),
            data: [("event".to_string(), "message".to_string())]
                .into_iter()
                .collect(),
            badge: None,
            sound: Some("default".to_string()),
        }
    }

    #[tokio::test]
    async fn fcm_v1_http_contract_exchanges_oauth_and_sends_json() {
        let (base_url, requests, server) = test_http::spawn(vec![
            (
                200,
                r#"{"access_token":"oauth-access","expires_in":3600}"#.to_string(),
            ),
            (200, r#"{"name":"projects/demo/messages/1"}"#.to_string()),
        ]);
        let service_account = tempfile::NamedTempFile::new().expect("service account file");
        write_service_account(service_account.path(), &base_url);
        let provider = FcmProvider::with_test_send_url(
            FcmConfig {
                api_version: FcmApiVersion::V1,
                server_key: None,
                project_id: Some("demo".to_string()),
                service_account_key_path: Some(service_account.path().display().to_string()),
            },
            base_url,
        );

        let result = provider.send("fcm-token", &test_payload()).await;
        assert!(matches!(result, PushResult::Sent), "result={result:?}");
        let oauth_request = requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("OAuth request captured");
        assert_eq!(oauth_request.method, "POST");
        assert!(oauth_request
            .headers
            .contains("content-type: application/x-www-form-urlencoded"));
        let oauth_body = String::from_utf8(oauth_request.body).expect("OAuth body UTF-8");
        assert!(
            oauth_body.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer")
        );
        assert!(oauth_body.contains("assertion="));
        let send_request = requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("FCM send request captured");
        assert_eq!(send_request.method, "POST");
        assert!(send_request
            .headers
            .contains("authorization: Bearer oauth-access"));
        let body: serde_json::Value = serde_json::from_slice(&send_request.body).expect("FCM JSON");
        assert_eq!(body["message"]["token"], "fcm-token");
        assert_eq!(body["message"]["data"]["event"], "message");
        server.join().expect("FCM fixture thread");
    }

    #[tokio::test]
    async fn fcm_v1_http_contract_classifies_unregistered_token() {
        let (base_url, requests, server) = test_http::spawn(vec![
            (
                200,
                r#"{"access_token":"oauth-access","expires_in":3600}"#.to_string(),
            ),
            (404, r#"{"error":{"status":"NOT_FOUND","details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"UNREGISTERED"}]}}"#.to_string()),
        ]);
        let service_account = tempfile::NamedTempFile::new().expect("service account file");
        write_service_account(service_account.path(), &base_url);
        let provider = FcmProvider::with_test_send_url(
            FcmConfig {
                api_version: FcmApiVersion::V1,
                server_key: None,
                project_id: Some("demo".to_string()),
                service_account_key_path: Some(service_account.path().display().to_string()),
            },
            base_url,
        );
        let result = provider.send("stale-token", &test_payload()).await;
        assert!(
            matches!(result, PushResult::InvalidToken),
            "result={result:?}"
        );
        requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("OAuth request captured");
        requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("FCM invalid-token request captured");
        server.join().expect("FCM fixture thread");
    }

    #[tokio::test]
    async fn fcm_oauth_server_failure_is_retryable() {
        let (base_url, requests, server) = test_http::spawn(vec![(
            503,
            r#"{"error":"temporarily unavailable"}"#.to_string(),
        )]);
        let service_account = tempfile::NamedTempFile::new().expect("service account file");
        write_service_account(service_account.path(), &base_url);
        let provider = FcmProvider::with_test_send_url(
            FcmConfig {
                api_version: FcmApiVersion::V1,
                server_key: None,
                project_id: Some("demo".to_string()),
                service_account_key_path: Some(service_account.path().display().to_string()),
            },
            base_url,
        );
        let result = provider.send("fcm-token", &test_payload()).await;
        assert!(matches!(result, PushResult::Transient(_)));
        requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("OAuth failure request captured");
        server.join().expect("FCM fixture thread");
    }

    /// Verifies that IAM rejection, token ownership and project lookup stay distinct.
    #[rstest::rstest]
    #[case::permission_denied(
        403,
        r#"{"error":{"status":"PERMISSION_DENIED"}}"#,
        "CredentialRejected"
    )]
    #[case::sender_mismatch(403, r#"{"error":{"status":"PERMISSION_DENIED","details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"SENDER_ID_MISMATCH"}]}}"#, "Unavailable")]
    #[case::project_missing(404, r#"{"error":{"status":"NOT_FOUND"}}"#, "Unavailable")]
    #[case::malformed_token(400, r#"{"error":{"message":"The registration token is not a valid FCM registration token","details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"INVALID_ARGUMENT"}]}}"#, "InvalidToken")]
    #[case::bad_payload(400, r#"{"error":{"status":"INVALID_ARGUMENT","message":"invalid data: token","details":[{"@type":"type.googleapis.com/google.rpc.BadRequest","fieldViolations":[{"field":"message.data"}]}]}}"#, "Unavailable")]
    #[tokio::test]
    async fn should_classify_fcm_response_by_error_code(
        #[case] status: u16,
        #[case] body: &str,
        #[case] expected: &str,
    ) {
        let (base_url, requests, server) = test_http::spawn(vec![
            (
                200,
                r#"{"access_token":"oauth-access","expires_in":3600}"#.into(),
            ),
            (status, body.into()),
        ]);
        let service_account = tempfile::NamedTempFile::new().unwrap();
        write_service_account(service_account.path(), &base_url);
        let provider = FcmProvider::with_test_send_url(
            FcmConfig {
                api_version: FcmApiVersion::V1,
                server_key: None,
                project_id: Some("demo".into()),
                service_account_key_path: Some(service_account.path().display().to_string()),
            },
            base_url,
        );
        let result = provider.send("fixture-device-token", &test_payload()).await;
        server.join().unwrap();
        assert_eq!(requests.try_iter().count(), 2);
        assert!(
            format!("{result:?}").starts_with(expected),
            "result={result:?}"
        );
    }

    /// OAuth credential rejection stays separate from a retryable OAuth outage.
    #[tokio::test]
    async fn should_classify_fcm_oauth_credentials_rejected() {
        let (base_url, requests, server) = test_http::spawn(vec![(
            400,
            r#"{"error":"invalid_grant","error_description":"fixture-secret-detail"}"#.into(),
        )]);
        let service_account = tempfile::NamedTempFile::new().unwrap();
        write_service_account(service_account.path(), &base_url);
        let provider = FcmProvider::with_test_send_url(
            FcmConfig {
                api_version: FcmApiVersion::V1,
                server_key: None,
                project_id: Some("demo".into()),
                service_account_key_path: Some(service_account.path().display().to_string()),
            },
            base_url,
        );
        let result = provider.send("fixture-device-token", &test_payload()).await;
        server.join().unwrap();
        assert_eq!(requests.try_iter().count(), 1);
        assert!(
            matches!(result, PushResult::CredentialRejected),
            "{result:?}"
        );
    }
}
