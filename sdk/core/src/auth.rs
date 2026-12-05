//! Authentication module
//!
//! This module provides authentication functionality including login, logout,
//! token management, session persistence, and secure credential storage.

use crate::storage_manager::StorageManager;
use crate::{SdkError, SdkResult};
#[cfg(not(target_arch = "wasm32"))]
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
#[cfg(target_arch = "wasm32")]
use web_time::{SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
fn fill_random_bytes(buf: &mut [u8]) -> SdkResult<()> {
    getrandom::getrandom(buf)
        .map_err(|e| SdkError::internal(format!("Failed to generate nonce: {:?}", e)))
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_random_bytes(buf: &mut [u8]) -> SdkResult<()> {
    let rng = SystemRandom::new();
    rng.fill(buf)
        .map_err(|e| SdkError::internal(format!("Failed to generate nonce: {:?}", e)))
}

/// Secure credentials for authentication
#[derive(Debug, Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl Drop for Credentials {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.username.zeroize();
        self.password.zeroize();
    }
}

impl Credentials {
    /// Create new credentials with input validation
    pub fn new(username: String, password: String) -> SdkResult<Self> {
        // Validate input parameters (Requirement 14.1)
        if username.trim().is_empty() {
            return Err(SdkError::invalid_input("Username cannot be empty"));
        }
        if password.is_empty() {
            return Err(SdkError::invalid_input("Password cannot be empty"));
        }
        if username.len() > 255 {
            return Err(SdkError::invalid_input(
                "Username too long (max 255 characters)",
            ));
        }
        if password.len() > 1024 {
            return Err(SdkError::invalid_input(
                "Password too long (max 1024 characters)",
            ));
        }

        Ok(Self { username, password })
    }
}

/// Session information for persistence
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub user_id: String,
    pub username: String,
    pub created_at: u64,
    pub last_accessed: u64,
    pub expires_at: Option<u64>,
}

impl Drop for SessionInfo {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.user_id.zeroize();
        self.username.zeroize();
    }
}

impl SessionInfo {
    pub fn new(user_id: String, username: String, expires_in_seconds: Option<u64>) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let expires_at = expires_in_seconds.map(|secs| now + secs);

        Self {
            user_id,
            username,
            created_at: now,
            last_accessed: now,
            expires_at,
        }
    }

    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            now >= expires_at
        } else {
            false
        }
    }

    pub fn update_last_accessed(&mut self) {
        self.last_accessed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
    }
}

/// Authentication token
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub token_type: String,
    pub scope: Option<String>,
}

impl Drop for AuthToken {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        if let Some(ref mut refresh_token) = self.refresh_token {
            refresh_token.zeroize();
        }
        self.token_type.zeroize();
        if let Some(ref mut scope) = self.scope {
            scope.zeroize();
        }
    }
}

impl AuthToken {
    /// Create a new token with validation
    pub fn new(
        access_token: String,
        refresh_token: Option<String>,
        expires_in_seconds: Option<i64>,
        token_type: Option<String>,
        scope: Option<String>,
    ) -> SdkResult<Self> {
        // Validate input parameters (Requirement 14.1)
        if access_token.trim().is_empty() {
            return Err(SdkError::invalid_input("Access token cannot be empty"));
        }

        let expires_at =
            expires_in_seconds.map(|secs| crate::time::utc_now() + chrono::Duration::seconds(secs));

        Ok(Self {
            access_token,
            refresh_token,
            expires_at,
            token_type: token_type.unwrap_or_else(|| "Bearer".to_string()),
            scope,
        })
    }

    /// Check if the token is expired
    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            expires_at <= crate::time::utc_now()
        } else {
            false
        }
    }

    /// Check if the token will expire within the given duration
    pub fn expires_within(&self, duration: Duration) -> bool {
        if let Some(expires_at) = self.expires_at {
            let threshold =
                crate::time::utc_now() + chrono::Duration::from_std(duration).unwrap_or_default();
            expires_at <= threshold
        } else {
            false
        }
    }
}

/// Authentication manager with secure credential storage and session persistence
#[derive(Clone)]
pub struct AuthManager {
    api_endpoint: String,
    token: Arc<RwLock<Option<AuthToken>>>,
    session: Arc<RwLock<Option<SessionInfo>>>,
    client: reqwest::Client,
    storage: Option<Arc<dyn StorageManager>>,
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    rng: Arc<SystemRandom>,
}

impl AuthManager {
    /// Create a new authentication manager
    pub async fn new(api_endpoint: String) -> SdkResult<Self> {
        Self::from_endpoint(api_endpoint)
    }

    /// Configures an authentication manager without connecting to its endpoint.
    pub fn from_endpoint(api_endpoint: String) -> SdkResult<Self> {
        // Validate input parameters (Requirement 14.1)
        if api_endpoint.trim().is_empty() {
            return Err(SdkError::invalid_input("API endpoint cannot be empty"));
        }

        // Validate URL format
        let _url = url::Url::parse(&api_endpoint)
            .map_err(|e| SdkError::invalid_input(format!("Invalid API endpoint URL: {}", e)))?;

        #[cfg(not(target_arch = "wasm32"))]
        let builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30));
        #[cfg(target_arch = "wasm32")]
        let builder = reqwest::Client::builder();
        let client = builder
            .user_agent("Mp-SDK/0.1.0")
            .build()
            .map_err(|e| SdkError::network(e.to_string()))?;

        #[cfg(not(target_arch = "wasm32"))]
        let rng = Arc::new(SystemRandom::new()); // Secure random number generation (Requirement 14.5)

        Ok(Self {
            api_endpoint,
            token: Arc::new(RwLock::new(None)),
            session: Arc::new(RwLock::new(None)),
            client,
            storage: None,
            #[cfg(not(target_arch = "wasm32"))]
            rng,
        })
    }

    /// Create a new authentication manager with storage for session persistence
    pub async fn with_storage(
        api_endpoint: String,
        storage: Arc<dyn StorageManager>,
    ) -> SdkResult<Self> {
        let mut auth_manager = Self::new(api_endpoint).await?;
        auth_manager.storage = Some(storage);

        // Try to restore session from storage
        auth_manager.restore_session().await?;

        Ok(auth_manager)
    }

    /// Login with username and password
    pub async fn login(&self, username: &str, password: &str) -> SdkResult<()> {
        // Validate credentials (Requirement 14.1)
        let credentials = Credentials::new(username.to_string(), password.to_string())?;

        tracing::info!("Logging in user: {}", credentials.username);

        // Generate secure nonce for request (Requirement 14.5)
        let mut nonce = [0u8; 16];
        fill_random_bytes(&mut nonce)?;
        let nonce_hex = hex::encode(nonce);

        let login_data = serde_json::json!({
            "username": credentials.username,
            "password": credentials.password,
            "nonce": nonce_hex,
            "client_info": {
                "sdk_version": env!("CARGO_PKG_VERSION"),
                "platform": std::env::consts::OS,
            }
        });

        let login_response = self.send_login_request(&login_data).await?;
        let login_response = login_response.get("data").unwrap_or(&login_response);

        // Extract token information
        let access_token = Self::json_str(login_response, &["access_token", "accessToken"])
            .ok_or_else(|| SdkError::auth("Missing access_token in response"))?
            .to_string();

        let refresh_token = Self::json_str(login_response, &["refresh_token", "refreshToken"])
            .map(|s| s.to_string());

        let expires_in = Self::json_i64(login_response, &["expires_in", "expiresIn"]);

        let token_type =
            Self::json_str(login_response, &["token_type", "tokenType"]).map(|s| s.to_string());

        let scope = login_response["scope"].as_str().map(|s| s.to_string());

        // Create and store token
        let token = AuthToken::new(access_token, refresh_token, expires_in, token_type, scope)?;

        // Create session info
        let user_id =
            Self::json_to_string(login_response, &["user_id", "userId"]).unwrap_or_else(|| {
                login_response
                    .get("user")
                    .and_then(|user| Self::json_to_string(user, &["user_id", "userId", "id"]))
                    .unwrap_or_else(|| "unknown".to_string())
            });

        let session = SessionInfo::new(
            user_id,
            credentials.username.clone(),
            expires_in.map(|secs| secs as u64),
        );

        // Store in memory
        {
            let mut token_guard = self.token.write().await;
            *token_guard = Some(token);
        }

        {
            let mut session_guard = self.session.write().await;
            *session_guard = Some(session);
        }

        // Persist session if storage is available
        self.persist_session().await?;

        tracing::info!("User logged in successfully: {}", credentials.username);
        Ok(())
    }

    async fn send_login_request(
        &self,
        login_data: &serde_json::Value,
    ) -> SdkResult<serde_json::Value> {
        let login_paths = ["/api/v1/auth/login", "/auth/login"];
        let mut last_error = None;

        for path in login_paths {
            let login_url = format!("{}{}", self.api_endpoint, path);
            let response = self
                .client
                .post(&login_url)
                .json(login_data)
                .send()
                .await
                .map_err(|e| SdkError::network(format!("Login request failed: {}", e)))?;

            if response.status().is_success() {
                let login_response: serde_json::Value = response.json().await.map_err(|e| {
                    SdkError::serialization(format!("Failed to parse login response: {}", e))
                })?;
                if let Some(code) = login_response.get("code").and_then(|v| v.as_i64()) {
                    if code != 0 {
                        let message = login_response
                            .get("message")
                            .and_then(|v| v.as_str())
                            .unwrap_or("login failed");
                        return Err(SdkError::auth(message));
                    }
                }
                return Ok(login_response);
            }

            let status = response.status();
            let error_text = response.text().await.unwrap_or_default();
            last_error = Some(format!(
                "Login failed with status {}: {}",
                status, error_text
            ));
            if status != reqwest::StatusCode::NOT_FOUND {
                break;
            }
        }

        Err(SdkError::auth(
            last_error.unwrap_or_else(|| "Login failed".to_string()),
        ))
    }

    fn json_str<'a>(value: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
        keys.iter()
            .find_map(|key| value.get(*key).and_then(|v| v.as_str()))
    }

    fn json_i64(value: &serde_json::Value, keys: &[&str]) -> Option<i64> {
        keys.iter()
            .find_map(|key| value.get(*key).and_then(|v| v.as_i64()))
    }

    fn json_to_string(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|key| {
            value.get(*key).and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
        })
    }

    /// Restore an access token that was issued by the configured backend.
    ///
    /// Platform bindings use this after their own authenticated bootstrap. It
    /// intentionally does not validate or decode the JWT locally: the Backend
    /// remains the authority when a subsequent authenticated operation runs.
    pub async fn restore_access_token(&self, access_token: String) -> SdkResult<()> {
        let token = AuthToken::new(access_token, None, None, Some("Bearer".to_string()), None)?;
        let mut token_guard = self.token.write().await;
        *token_guard = Some(token);
        Ok(())
    }

    /// Revoke the current Backend session and clear local tokens on success.
    pub async fn logout(&self) -> SdkResult<()> {
        let authorization = self.get_auth_header().await?;
        tracing::debug!(endpoint = %self.api_endpoint, "Sending current-session logout request");

        let response = self
            .client
            .post(format!(
                "{}/api/v1/auth/logout",
                self.api_endpoint.trim_end_matches('/')
            ))
            .header(reqwest::header::AUTHORIZATION, authorization)
            .send()
            .await
            .map_err(|error| SdkError::network(format!("Logout request failed: {error}")))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(crate::SdkError::api_failure(
                status.as_u16() as i32,
                format!("Logout failed with status {}: {}", status.as_u16(), body),
            ));
        }

        // The durable server-side revoke succeeded; now clear local state.
        self.clear_persisted_session().await?;

        // Clear from memory with secure cleanup (Requirement 14.4)
        {
            let mut token_guard = self.token.write().await;
            if let Some(token) = token_guard.take() {
                // Drop will handle cleanup automatically
                drop(token);
            }
        }

        {
            let mut session_guard = self.session.write().await;
            if let Some(session) = session_guard.take() {
                // Drop will handle cleanup automatically
                drop(session);
            }
        }

        tracing::info!("User logged out successfully");
        Ok(())
    }

    /// Get the current token
    pub async fn get_token(&self) -> Option<String> {
        let token_guard = self.token.read().await;
        token_guard.as_ref().map(|t| t.access_token.clone())
    }

    /// Check if the user is authenticated
    pub async fn is_authenticated(&self) -> bool {
        let token_guard = self.token.read().await;
        match token_guard.as_ref() {
            Some(token) => !token.is_expired(),
            None => false,
        }
    }

    /// Refresh the authentication token
    pub async fn refresh_token(&self) -> SdkResult<()> {
        tracing::info!("Refreshing authentication token");

        let refresh_token = {
            let token_guard = self.token.read().await;
            token_guard
                .as_ref()
                .and_then(|t| t.refresh_token.as_ref())
                .cloned()
                .ok_or_else(|| SdkError::auth("No refresh token available"))?
        };

        // Generate secure nonce for request (Requirement 14.5)
        let mut nonce = [0u8; 16];
        fill_random_bytes(&mut nonce)?;
        let nonce_hex = hex::encode(nonce);

        // Make refresh request
        let refresh_url = format!("{}/auth/refresh", self.api_endpoint);
        let refresh_data = serde_json::json!({
            "refresh_token": refresh_token,
            "nonce": nonce_hex,
        });

        let response = self
            .client
            .post(&refresh_url)
            .json(&refresh_data)
            .send()
            .await
            .map_err(|e| SdkError::network(format!("Token refresh request failed: {}", e)))?;

        if !response.status().is_success() {
            let status = response.status();
            let error_text = response.text().await.unwrap_or_default();
            return Err(SdkError::auth(format!(
                "Token refresh failed with status {}: {}",
                status, error_text
            )));
        }

        // Parse response
        let refresh_response: serde_json::Value = response.json().await.map_err(|e| {
            SdkError::serialization(format!("Failed to parse refresh response: {}", e))
        })?;

        // Extract new token information
        let access_token = refresh_response["access_token"]
            .as_str()
            .ok_or_else(|| SdkError::auth("Missing access_token in refresh response"))?
            .to_string();

        let new_refresh_token = refresh_response["refresh_token"]
            .as_str()
            .map(|s| s.to_string())
            .or(Some(refresh_token)); // Keep old refresh token if new one not provided

        let expires_in = refresh_response["expires_in"].as_i64();

        let token_type = refresh_response["token_type"]
            .as_str()
            .map(|s| s.to_string());

        let scope = refresh_response["scope"].as_str().map(|s| s.to_string());

        // Create new token
        let new_token = AuthToken::new(
            access_token,
            new_refresh_token,
            expires_in,
            token_type,
            scope,
        )?;

        // Update stored token
        {
            let mut token_guard = self.token.write().await;
            *token_guard = Some(new_token);
        }

        // Update session last accessed time
        {
            let mut session_guard = self.session.write().await;
            if let Some(ref mut session) = *session_guard {
                session.update_last_accessed();
            }
        }

        // Persist updated session
        self.persist_session().await?;

        tracing::info!("Token refreshed successfully");
        Ok(())
    }

    /// Get authorization header value
    pub async fn get_auth_header(&self) -> SdkResult<String> {
        let token_guard = self.token.read().await;
        match token_guard.as_ref() {
            Some(token) => {
                if token.is_expired() {
                    Err(SdkError::auth("Token has expired"))
                } else {
                    Ok(format!("{} {}", token.token_type, token.access_token))
                }
            }
            None => Err(SdkError::auth("Not authenticated")),
        }
    }

    /// Get current session information
    pub async fn get_session_info(&self) -> Option<SessionInfo> {
        let session_guard = self.session.read().await;
        session_guard.clone()
    }

    /// Get current user identifier
    pub async fn get_current_user(&self) -> Option<String> {
        let session_guard = self.session.read().await;
        session_guard.as_ref().map(|s| s.username.clone())
    }

    /// Check if token needs refresh (expires within 5 minutes)
    pub async fn needs_refresh(&self) -> bool {
        let token_guard = self.token.read().await;
        match token_guard.as_ref() {
            Some(token) => token.expires_within(Duration::from_secs(300)), // 5 minutes
            None => false,
        }
    }

    /// Automatically refresh token if needed
    pub async fn ensure_valid_token(&self) -> SdkResult<()> {
        if !self.is_authenticated().await {
            return Err(SdkError::auth("Not authenticated"));
        }

        if self.needs_refresh().await {
            self.refresh_token().await?;
        }

        Ok(())
    }

    /// Restore session from persistent storage
    async fn restore_session(&self) -> SdkResult<()> {
        if let Some(storage) = &self.storage {
            if let Ok(Some(session_data)) = storage.load_session_data("auth_session").await {
                if let Ok(session_str) = String::from_utf8(session_data) {
                    if let Ok(session) = serde_json::from_str::<SessionInfo>(&session_str) {
                        if !session.is_expired() {
                            let mut session_guard = self.session.write().await;
                            *session_guard = Some(session);
                            tracing::info!("Session restored from storage");
                        } else {
                            tracing::info!("Stored session has expired, clearing");
                            self.clear_persisted_session().await?;
                        }
                    }
                }
            }

            if let Ok(Some(token_data)) = storage.load_session_data("auth_token").await {
                if let Ok(token_str) = String::from_utf8(token_data) {
                    if let Ok(token) = serde_json::from_str::<AuthToken>(&token_str) {
                        if !token.is_expired() {
                            let mut token_guard = self.token.write().await;
                            *token_guard = Some(token);
                            tracing::info!("Token restored from storage");
                        } else {
                            tracing::info!("Stored token has expired, clearing");
                            storage
                                .delete_session_data("auth_token")
                                .await
                                .map_err(|e| SdkError::storage(e.to_string()))?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Persist session to storage
    async fn persist_session(&self) -> SdkResult<()> {
        if let Some(storage) = &self.storage {
            // Persist session info
            if let Some(session) = self.get_session_info().await {
                let session_json = serde_json::to_string(&session).map_err(|e| {
                    SdkError::serialization(format!("Failed to serialize session: {}", e))
                })?;
                storage
                    .store_session_data("auth_session", &session_json.into_bytes())
                    .await
                    .map_err(|e| SdkError::storage(e.to_string()))?;
            }

            // Persist token
            let token_guard = self.token.read().await;
            if let Some(token) = token_guard.as_ref() {
                let token_json = serde_json::to_string(token).map_err(|e| {
                    SdkError::serialization(format!("Failed to serialize token: {}", e))
                })?;
                storage
                    .store_session_data("auth_token", &token_json.into_bytes())
                    .await
                    .map_err(|e| SdkError::storage(e.to_string()))?;
            }
        }
        Ok(())
    }

    /// Clear persisted session from storage
    async fn clear_persisted_session(&self) -> SdkResult<()> {
        if let Some(storage) = &self.storage {
            storage
                .delete_session_data("auth_session")
                .await
                .map_err(|e| SdkError::storage(e.to_string()))?;
            storage
                .delete_session_data("auth_token")
                .await
                .map_err(|e| SdkError::storage(e.to_string()))?;
        }
        Ok(())
    }

    /// Set token for testing purposes
    #[cfg(test)]
    pub async fn set_token_for_testing(&self, token: AuthToken) {
        let mut token_guard = self.token.write().await;
        *token_guard = Some(token);
    }

    /// Set session for testing purposes
    #[cfg(test)]
    pub async fn set_session_for_testing(&self, session: SessionInfo) {
        let mut session_guard = self.session.write().await;
        *session_guard = Some(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorageManager;

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_preserve_access_token_when_remote_logout_returns_service_unavailable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let endpoint = format!("http://{}", listener.local_addr().expect("test address"));
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept logout request");
            let mut request = [0_u8; 2048];
            let read = stream
                .read(&mut request)
                .await
                .expect("read logout request");
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(request.starts_with("POST /api/v1/auth/logout HTTP/1.1"));
            assert!(request.contains("authorization: Bearer server-issued-access-token"));
            stream
                .write_all(
                    b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await
                .expect("write logout response");
        });

        let auth = AuthManager::new(endpoint)
            .await
            .expect("create auth manager");
        auth.restore_access_token("server-issued-access-token".to_string())
            .await
            .expect("restore server-issued access token");

        let error = auth.logout().await.expect_err("503 must fail logout");

        assert!(matches!(
            error,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::Api { code: 503, .. },
                ..
            }
        ));
        assert_eq!(
            auth.get_token().await.as_deref(),
            Some("server-issued-access-token")
        );
        server.await.expect("test server task");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_clear_access_token_when_remote_logout_succeeds() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let endpoint = format!("http://{}", listener.local_addr().expect("test address"));
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept logout request");
            let mut request = [0_u8; 2048];
            let read = stream
                .read(&mut request)
                .await
                .expect("read logout request");
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(request.starts_with("POST /api/v1/auth/logout HTTP/1.1"));
            assert!(request.contains("authorization: Bearer server-issued-access-token"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .await
                .expect("write logout response");
        });

        let auth = AuthManager::new(endpoint)
            .await
            .expect("create auth manager");
        auth.restore_access_token("server-issued-access-token".to_string())
            .await
            .expect("restore server-issued access token");

        auth.logout().await.expect("successful logout");

        assert!(auth.get_token().await.is_none());
        server.await.expect("test server task");
    }

    #[tokio::test]
    async fn test_auth_manager_creation() {
        let auth = AuthManager::new("https://api.example.com".to_string()).await;
        assert!(auth.is_ok());

        let auth = auth.unwrap();
        assert!(!auth.is_authenticated().await);
        assert!(auth.get_token().await.is_none());
    }

    #[tokio::test]
    async fn test_invalid_endpoint() {
        let result = AuthManager::new("".to_string()).await;
        assert!(result.is_err());

        let result = AuthManager::new("invalid-url".to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_credentials_validation() {
        let result = Credentials::new("".to_string(), "password".to_string());
        assert!(result.is_err());

        let result = Credentials::new("username".to_string(), "".to_string());
        assert!(result.is_err());

        let result = Credentials::new("valid_user".to_string(), "valid_pass".to_string());
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_auth_token_creation() {
        let token = AuthToken::new(
            "access_token".to_string(),
            Some("refresh_token".to_string()),
            Some(3600),
            Some("Bearer".to_string()),
            None,
        );
        assert!(token.is_ok());

        let token = token.unwrap();
        assert!(!token.is_expired());
        assert!(!token.expires_within(Duration::from_secs(3000)));
        assert!(token.expires_within(Duration::from_secs(4000)));
    }

    #[tokio::test]
    async fn test_session_info() {
        let session = SessionInfo::new("user123".to_string(), "testuser".to_string(), Some(3600));

        assert!(!session.is_expired());
        assert_eq!(session.user_id, "user123");
        assert_eq!(session.username, "testuser");
    }

    #[tokio::test]
    async fn test_auth_manager_with_storage() {
        let config = crate::storage_manager::StorageConfig::default();
        let storage = Arc::new(crate::storage_manager::InMemoryStorageManager::new(config))
            as Arc<dyn StorageManager>;
        let auth = AuthManager::with_storage("https://api.example.com".to_string(), storage).await;
        assert!(auth.is_ok());
    }

    #[tokio::test]
    async fn test_token_validation() {
        let auth = AuthManager::new("https://api.example.com".to_string())
            .await
            .unwrap();

        // Should fail when not authenticated
        let result = auth.ensure_valid_token().await;
        assert!(result.is_err());

        // Should fail when getting auth header without token
        let result = auth.get_auth_header().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_secure_cleanup() {
        let credentials = Credentials::new("testuser".to_string(), "testpass".to_string()).unwrap();

        // Drop should handle cleanup automatically when dropped
        drop(credentials);

        let token = AuthToken::new(
            "access_token".to_string(),
            Some("refresh_token".to_string()),
            Some(3600),
            Some("Bearer".to_string()),
            None,
        )
        .unwrap();

        // Drop should handle cleanup automatically when dropped
        drop(token);
    }
}
