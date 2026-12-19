//! Authentication FFI wrapper
//!
//! This module provides FFI wrappers for authentication functionality.

use crate::error::{convert_result, FfiResult};
use crate::helpers::{AuthStatus, AuthToken, SessionInfo};
use crate::runtime::InstanceRuntime;
use mp_sdk_core::auth::AuthManager as CoreAuthManager;
use std::collections::HashMap;
use std::sync::Arc;

/// Authentication event listener trait for FFI
pub trait AuthEventListener: Send + Sync {
    fn on_auth_status_changed(&self, status: AuthStatus);
    fn on_token_refreshed(&self, token: AuthToken);
    fn on_token_expired(&self);
    fn on_login_success(&self, session: SessionInfo);
    fn on_login_failed(&self, error_message: String);
    fn on_logout(&self);
}

/// FFI wrapper for AuthManager
pub struct AuthManager {
    runtime: InstanceRuntime,
    pub inner: CoreAuthManager,
    event_listener: Arc<tokio::sync::RwLock<Option<Arc<dyn AuthEventListener>>>>,
}

impl AuthManager {
    /// Returns the executor used by this authentication handle.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Shares the runtime with file handles created from this authentication manager.
    pub(crate) fn runtime(&self) -> &InstanceRuntime {
        &self.runtime
    }

    /// Get access to the inner AuthManager
    pub fn inner(&self) -> &CoreAuthManager {
        &self.inner
    }

    /// Create a new AuthManager wrapper
    pub fn from_core(inner: CoreAuthManager) -> Self {
        Self::from_core_on_runtime(inner, InstanceRuntime::default())
    }

    /// Wraps a core manager using the executor of its owning SDK.
    pub(crate) fn from_core_on_runtime(inner: CoreAuthManager, runtime: InstanceRuntime) -> Self {
        Self {
            runtime,
            inner,
            event_listener: Arc::new(tokio::sync::RwLock::new(None)),
        }
    }

    /// Configures the manager without network I/O for existing binding callers.
    pub fn new(api_endpoint: String) -> FfiResult<Self> {
        let inner = convert_result(CoreAuthManager::from_endpoint(api_endpoint))?;
        Ok(Self::from_core(inner))
    }

    /// Creates a manager without running its initialization on the foreign executor.
    pub async fn create(api_endpoint: String) -> FfiResult<Self> {
        let runtime = InstanceRuntime::default();
        let inner = convert_result(runtime.run(CoreAuthManager::new(api_endpoint)).await?)?;
        Ok(Self::from_core_on_runtime(inner, runtime))
    }

    /// Login with username and password
    pub async fn login(&self, username: String, password: String) -> FfiResult<()> {
        let inner = self.inner.clone();
        let listener = self.event_listener.clone();

        let result = self
            .runtime
            .run(async move {
                // Notify status change
                if let Some(listener) = listener.read().await.as_ref() {
                    listener.on_auth_status_changed(AuthStatus::Authenticating);
                }

                let result = inner.login(&username, &password).await;

                match &result {
                    Ok(_) => {
                        if let Some(listener) = listener.read().await.as_ref() {
                            listener.on_auth_status_changed(AuthStatus::Authenticated);

                            // Create session info from auth manager
                            if let Some(session_info) = inner.get_session_info().await {
                                let ffi_session = SessionInfo {
                                    user_id: session_info.user_id.clone(),
                                    username: session_info.username.clone(),
                                    display_name: None,
                                    email: None,
                                    created_at: session_info.created_at,
                                    last_accessed: session_info.last_accessed,
                                    expires_at: session_info.expires_at,
                                    device_id: "unknown".to_string(),
                                    device_name: "Unknown Device".to_string(),
                                    user_metadata: None,
                                };
                                listener.on_login_success(ffi_session);
                            }
                        }
                    }
                    Err(e) => {
                        if let Some(listener) = listener.read().await.as_ref() {
                            listener.on_auth_status_changed(AuthStatus::AuthenticationFailed);
                            listener.on_login_failed(e.to_string());
                        }
                    }
                }

                result
            })
            .await?;
        convert_result(result)
    }

    /// Restore a Backend-issued access token for authenticated SDK operations.
    pub async fn login_with_token(&self, token: String) -> FfiResult<()> {
        let inner = self.inner.clone();
        let listener = self.event_listener.clone();

        let result = self
            .runtime
            .run(async move {
                // Notify status change
                if let Some(listener) = listener.read().await.as_ref() {
                    listener.on_auth_status_changed(AuthStatus::Authenticating);
                }

                let result = inner.restore_access_token(token).await;

                match &result {
                    Ok(_) => {
                        if let Some(listener) = listener.read().await.as_ref() {
                            listener.on_auth_status_changed(AuthStatus::Authenticated);
                        }
                    }
                    Err(e) => {
                        if let Some(listener) = listener.read().await.as_ref() {
                            listener.on_auth_status_changed(AuthStatus::AuthenticationFailed);
                            listener.on_login_failed(format!("Token login failed: {:?}", e));
                        }
                    }
                }

                result
            })
            .await?;
        convert_result(result)
    }

    /// Logout and clear tokens
    pub async fn logout(&self) -> FfiResult<()> {
        let inner = self.inner.clone();
        let listener = self.event_listener.clone();

        let result = self
            .runtime
            .run(async move {
                let result = inner.logout().await;

                if result.is_ok() {
                    if let Some(listener) = listener.read().await.as_ref() {
                        listener.on_auth_status_changed(AuthStatus::NotAuthenticated);
                        listener.on_logout();
                    }
                }

                result
            })
            .await?;
        convert_result(result)
    }

    /// Logout from all devices
    pub async fn logout_all_devices(&self) -> FfiResult<()> {
        // For now, this is the same as regular logout
        // In a full implementation, this would notify the server to invalidate all sessions
        self.logout().await
    }

    /// Get the current access token
    pub async fn get_access_token(&self) -> Option<String> {
        self.inner.get_token().await
    }

    /// Get the current refresh token
    pub fn get_refresh_token(&self) -> Option<String> {
        // For now, return None as the core AuthManager doesn't expose refresh token separately
        // In a full implementation, this would return the refresh token
        None
    }

    /// Get token information
    pub async fn get_token_info(&self) -> Option<AuthToken> {
        let inner = &self.inner;
        if let Some(token) = inner.get_token().await {
            Some(AuthToken {
                access_token: token,
                refresh_token: None,
                expires_at: 0, // Would need to get from core
                token_type: "Bearer".to_string(),
                scopes: None,
                user_id: inner.get_current_user().await,
                claims: None,
            })
        } else {
            None
        }
    }

    /// Check if the user is authenticated
    pub async fn is_authenticated(&self) -> bool {
        self.inner.is_authenticated().await
    }

    /// Check if token is expired
    pub async fn is_token_expired(&self) -> bool {
        !self.inner.is_authenticated().await
    }

    /// Get token expiry timestamp
    pub fn get_token_expiry(&self) -> Option<u64> {
        // For now, return None as the core AuthManager doesn't expose expiry directly
        // In a full implementation, this would return the token expiry timestamp
        None
    }

    /// Refresh the authentication token
    pub async fn refresh_token(&self) -> FfiResult<()> {
        let inner = self.inner.clone();
        let listener = self.event_listener.clone();

        let result = self
            .runtime
            .run(async move {
                // Notify status change
                if let Some(listener) = listener.read().await.as_ref() {
                    listener.on_auth_status_changed(AuthStatus::RefreshingToken);
                }

                let result = inner.refresh_token().await;

                match &result {
                    Ok(_) => {
                        if let Some(listener) = listener.read().await.as_ref() {
                            listener.on_auth_status_changed(AuthStatus::Authenticated);

                            // Create token info and notify
                            if let Some(token) = inner.get_token().await {
                                let auth_token = AuthToken {
                                    access_token: token,
                                    refresh_token: None,
                                    expires_at: 0,
                                    token_type: "Bearer".to_string(),
                                    scopes: None,
                                    user_id: inner.get_current_user().await,
                                    claims: None,
                                };
                                listener.on_token_refreshed(auth_token);
                            }
                        }
                    }
                    Err(_) => {
                        if let Some(listener) = listener.read().await.as_ref() {
                            listener.on_auth_status_changed(AuthStatus::TokenExpired);
                            listener.on_token_expired();
                        }
                    }
                }

                result
            })
            .await?;
        convert_result(result)
    }

    /// Revoke token
    pub async fn revoke_token(&self) -> FfiResult<()> {
        // For now, this is the same as logout
        // In a full implementation, this would revoke the token on the server
        self.logout().await
    }

    /// Get current session information
    pub async fn get_session_info(&self) -> Option<SessionInfo> {
        let inner = &self.inner;
        if let Some(session_info) = inner.get_session_info().await {
            Some(SessionInfo {
                user_id: session_info.user_id.clone(),
                username: session_info.username.clone(),
                display_name: None,
                email: None,
                created_at: session_info.created_at,
                last_accessed: session_info.last_accessed,
                expires_at: session_info.expires_at,
                device_id: "unknown".to_string(),
                device_name: "Unknown Device".to_string(),
                user_metadata: None,
            })
        } else {
            None
        }
    }

    /// Get authentication status
    pub async fn get_auth_status(&self) -> AuthStatus {
        if self.is_authenticated().await {
            AuthStatus::Authenticated
        } else {
            AuthStatus::NotAuthenticated
        }
    }

    /// Update session metadata
    pub fn update_session_metadata(&self, _metadata: HashMap<String, String>) -> FfiResult<()> {
        // For now, return an error as this would require core SDK support
        Err(crate::error::SdkError::feature_not_supported())
    }

    /// Enable multi-factor authentication
    pub fn enable_mfa(&self, _method: String) -> FfiResult<()> {
        // For now, return an error as this would require core SDK support
        Err(crate::error::SdkError::feature_not_supported())
    }

    /// Disable multi-factor authentication
    pub fn disable_mfa(&self) -> FfiResult<()> {
        // For now, return an error as this would require core SDK support
        Err(crate::error::SdkError::feature_not_supported())
    }

    /// Verify MFA code
    pub fn verify_mfa_code(&self, _code: String) -> FfiResult<()> {
        // For now, return an error as this would require core SDK support
        Err(crate::error::SdkError::feature_not_supported())
    }

    /// Change password
    pub fn change_password(&self, _old_password: String, _new_password: String) -> FfiResult<()> {
        // For now, return an error as this would require core SDK support
        Err(crate::error::SdkError::feature_not_supported())
    }

    /// Reset password
    pub fn reset_password(&self, _email: String) -> FfiResult<()> {
        // For now, return an error as this would require core SDK support
        Err(crate::error::SdkError::feature_not_supported())
    }

    /// Set authentication event listener
    pub fn set_auth_event_listener(&self, listener: Option<Arc<dyn AuthEventListener>>) {
        let event_listener = self.event_listener.clone();
        self.executor().spawn(async move {
            let mut guard = event_listener.write().await;
            *guard = listener;
        });
    }

    /// Validate credentials
    pub fn validate_credentials(&self, username: String, password: String) -> FfiResult<()> {
        // Basic validation
        if username.trim().is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        if password.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        if username.len() > 255 {
            return Err(crate::error::SdkError::invalid_input());
        }
        if password.len() > 1024 {
            return Err(crate::error::SdkError::invalid_input());
        }
        Ok(())
    }

    /// Get supported authentication methods
    pub fn get_supported_auth_methods(&self) -> Vec<String> {
        vec!["password".to_string(), "token".to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An async host can construct authentication and restore an existing session.
    #[tokio::test]
    async fn should_restore_authentication_on_a_foreign_executor() {
        let auth = AuthManager::create("https://api.example.com".into())
            .await
            .unwrap();
        auth.login_with_token("platform-access-token".into())
            .await
            .unwrap();
        assert!(auth.is_authenticated().await);
        assert_eq!(
            auth.get_access_token().await.as_deref(),
            Some("platform-access-token")
        );
    }

    #[tokio::test]
    async fn test_auth_manager_creation() {
        let auth = AuthManager::create("https://api.example.com".to_string()).await;
        assert!(auth.is_ok());

        let auth = auth.unwrap();
        assert!(!auth.is_authenticated().await);
        assert!(auth.get_access_token().await.is_none());
    }

    #[tokio::test]
    async fn test_auth_status() {
        let auth = AuthManager::create("https://api.example.com".to_string())
            .await
            .unwrap();
        assert_eq!(auth.get_auth_status().await, AuthStatus::NotAuthenticated);
    }

    #[tokio::test]
    async fn test_supported_auth_methods() {
        let auth = AuthManager::create("https://api.example.com".to_string())
            .await
            .unwrap();
        let methods = auth.get_supported_auth_methods();
        assert!(methods.contains(&"password".to_string()));
        assert!(methods.contains(&"token".to_string()));
    }

    #[tokio::test]
    async fn should_map_invalid_token_to_ffi_invalid_input_when_restoring_access_token() {
        let auth = AuthManager::create("https://api.example.com".to_string())
            .await
            .unwrap();

        let error = auth
            .login_with_token("   ".to_string())
            .await
            .expect_err("an empty access token must be rejected");

        assert!(matches!(error, crate::error::SdkError::InvalidInput { .. }));
    }

    #[tokio::test]
    async fn test_credential_validation() {
        let auth = AuthManager::create("https://api.example.com".to_string())
            .await
            .unwrap();

        // Valid credentials
        assert!(auth
            .validate_credentials("user".to_string(), "pass".to_string())
            .is_ok());

        // Invalid credentials
        assert!(auth
            .validate_credentials("".to_string(), "pass".to_string())
            .is_err());
        assert!(auth
            .validate_credentials("user".to_string(), "".to_string())
            .is_err());

        // Too long credentials
        let long_username = "a".repeat(256);
        let long_password = "a".repeat(1025);
        assert!(auth
            .validate_credentials(long_username, "pass".to_string())
            .is_err());
        assert!(auth
            .validate_credentials("user".to_string(), long_password)
            .is_err());
    }

    #[tokio::test]
    async fn test_token_info() {
        let auth = AuthManager::create("https://api.example.com".to_string())
            .await
            .unwrap();

        // No token initially
        assert!(auth.get_token_info().await.is_none());
        assert!(auth.get_access_token().await.is_none());
        assert!(auth.get_refresh_token().is_none());
        assert!(auth.get_token_expiry().is_none());
        assert!(auth.is_token_expired().await);
    }
}
