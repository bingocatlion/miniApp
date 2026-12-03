//! 认证服务模块 (迁移自 gf-vben middleware/gtoken.go)

pub mod console;
#[cfg(feature = "diesel-backend")]
pub mod console_login;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub mod console_mfa_enrollment;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub(crate) mod console_revocations;
#[cfg(feature = "diesel-backend")]
pub mod console_throttle;
#[cfg(feature = "diesel-backend")]
mod console_totp;

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use chrono::{Duration, Utc};
use jsonwebtoken::{
    decode, encode,
    errors::{Error as JwtError, ErrorKind as JwtErrorKind},
    DecodingKey, EncodingKey, Header, Validation,
};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::env;
use std::sync::Arc;
use uuid::Uuid;

use crate::analytics::AnalyticsManager;
use crate::audit::AuditLogManager;
use crate::errors::ErrorCode;
use crate::models::{LoginRequest, LoginResponse, RefreshTokenResponse, UserInfo};
use crate::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxRepository, AuthSessionScope,
    AuthorizationPolicyRepository, AuthorizationPolicyScope, NewAuthRefreshSessionEntity,
    RepositoryError, UserEntity, UserRepository,
};
#[cfg(feature = "im")]
use crate::repository::{DevicePushTokenScope, DeviceTokenEndpointRepository};
#[cfg(feature = "im")]
use crate::services::device_token_registration::DeviceTokenRegistrationService;

#[cfg(feature = "diesel-backend")]
use crate::db::DbPool;

/// JWT Claims
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,       // user_id
    pub tenant_id: String, // tenant_id
    pub app_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: String,
    pub exp: i64,           // expiration
    pub iat: i64,           // issued at
    pub token_type: String, // "access" or "refresh"
}

/// Server-trusted connection binding required before issuing IM credentials.
///
/// This type intentionally cannot be assembled from an arbitrary later
/// WebSocket control payload. The caller must derive it from a verified
/// handshake or registered device association.
#[derive(Debug, Clone)]
pub struct AuthLoginContext {
    pub app_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
}

impl AuthLoginContext {
    /// Validate the non-zero identity boundary shared by access and refresh tokens.
    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.app_id <= 0 || self.device_id <= 0 || self.protocol_session_id <= 0 {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(())
    }

    /// Binding for a device that proves a wire2 Noise static key: the device id is derived from the key
    /// (`im_protocol::wire2::device_id_for_static_key`), so the issued token can only authenticate a wire2
    /// channel opened with that key (wire2-spec §11 device binding). Feature `im` only.
    #[cfg(feature = "im")]
    pub fn for_device_static_key(
        app_id: i64,
        device_static_public: &[u8; 32],
    ) -> Result<Self, ErrorCode> {
        let mut context = Self::server_issued(app_id)?;
        context.device_id = im_protocol::wire2::device_id_for_static_key(device_static_public);
        context.validate()?;
        Ok(context)
    }

    /// Create a server-issued binding when no registered transport exists yet.
    /// The generated values are signed into the token; later WebSocket payloads
    /// may only echo them for equality checks.
    pub fn server_issued(app_id: i64) -> Result<Self, ErrorCode> {
        if app_id <= 0 {
            return Err(ErrorCode::InvalidParams);
        }
        let next_id = || (Uuid::new_v4().as_u128() & i64::MAX as u128) as i64;
        let context = Self {
            app_id,
            device_id: next_id().max(1),
            protocol_session_id: next_id().max(1),
        };
        context.validate()?;
        Ok(context)
    }
}

/// 认证服务
#[derive(Clone)]
pub struct AuthService {
    jwt_secret: String,
    access_expires_in: i64,
    refresh_expires_in: i64,
    user_repository: Option<Arc<dyn UserRepository>>,
    refresh_session_repository: Option<Arc<dyn AuthRefreshSessionRepository>>,
    authorization_policy_repository: Option<Arc<dyn AuthorizationPolicyRepository>>,
    auth_session_outbox_repository: Option<Arc<dyn AuthSessionOutboxRepository>>,
    #[cfg(feature = "im")]
    device_token_endpoint_cleanup: Option<Arc<dyn DeviceTokenEndpointRepository>>,
    audit: Option<Arc<AuditLogManager>>,
    analytics: Option<Arc<AnalyticsManager>>,
    #[cfg(feature = "diesel-backend")]
    session_pool: Option<DbPool>,
}

impl AuthService {
    fn map_jwt_decode_error(error: JwtError) -> ErrorCode {
        if matches!(error.kind(), JwtErrorKind::ExpiredSignature) {
            ErrorCode::TokenExpired
        } else {
            ErrorCode::TokenInvalid
        }
    }

    pub fn new() -> Self {
        Self {
            jwt_secret: env::var("JWT_SECRET").unwrap_or_else(|_| "default-secret".to_string()),
            access_expires_in: env::var("JWT_ACCESS_EXPIRES_IN")
                .unwrap_or_else(|_| "3600".to_string())
                .parse()
                .unwrap_or(3600),
            refresh_expires_in: env::var("JWT_REFRESH_EXPIRES_IN")
                .unwrap_or_else(|_| "604800".to_string())
                .parse()
                .unwrap_or(604800),
            user_repository: None,
            refresh_session_repository: None,
            authorization_policy_repository: None,
            auth_session_outbox_repository: None,
            #[cfg(feature = "im")]
            device_token_endpoint_cleanup: None,
            audit: None,
            analytics: None,
            #[cfg(feature = "diesel-backend")]
            session_pool: None,
        }
    }

    /// 配置用户仓储（用于登录/刷新 Token）
    pub fn with_user_repository(mut self, repository: Arc<dyn UserRepository>) -> Self {
        self.user_repository = Some(repository);
        self
    }

    /// 配置 refresh token 会话仓储。
    pub fn with_refresh_session_repository(
        mut self,
        repository: Arc<dyn AuthRefreshSessionRepository>,
    ) -> Self {
        self.refresh_session_repository = Some(repository);
        self
    }

    /// Configure the tenant/app/user policy source used during access-token validation.
    pub fn with_authorization_policy_repository(
        mut self,
        repository: Arc<dyn AuthorizationPolicyRepository>,
    ) -> Self {
        self.authorization_policy_repository = Some(repository);
        self
    }

    /// Configure the native transactional outbox used by logout entry points.
    pub fn with_auth_session_outbox_repository(
        mut self,
        repository: Arc<dyn AuthSessionOutboxRepository>,
    ) -> Self {
        self.auth_session_outbox_repository = Some(repository);
        self
    }

    /// Attaches the scoped IM endpoint store for cleanup after logout revocation.
    #[cfg(feature = "im")]
    pub fn with_device_token_endpoint_cleanup(
        mut self,
        endpoints: Arc<dyn DeviceTokenEndpointRepository>,
    ) -> Self {
        self.device_token_endpoint_cleanup = Some(endpoints);
        self
    }

    /// 配置审计日志管理器
    pub fn with_audit(mut self, audit: Arc<AuditLogManager>) -> Self {
        self.audit = Some(audit);
        self
    }

    /// 配置分析管理器
    pub fn with_analytics(mut self, analytics: Arc<AnalyticsManager>) -> Self {
        self.analytics = Some(analytics);
        self
    }

    /// 配置 SQL 连接池，用于服务端 refresh token 会话状态。
    #[cfg(feature = "diesel-backend")]
    pub fn with_session_pool(mut self, pool: DbPool) -> Self {
        self.session_pool = Some(pool);
        self
    }

    fn map_repository_error(&self, err: RepositoryError) -> ErrorCode {
        match err {
            RepositoryError::Validation(_) => ErrorCode::InvalidParams,
            _ => ErrorCode::General,
        }
    }

    fn require_repository(&self) -> Result<&Arc<dyn UserRepository>, ErrorCode> {
        self.user_repository.as_ref().ok_or(ErrorCode::General)
    }

    fn to_user_info(user: UserEntity) -> UserInfo {
        UserInfo {
            id: user.id,
            username: user.username,
            email: user.email,
            real_name: user.real_name,
            avatar: user.avatar,
            tenant_id: user.tenant_id,
            is_active: user.is_active,
            created_at: user.created_at,
            roles: vec![],
            desc: String::new(),
            home_path: None,
        }
    }

    /// 用户登录 (迁移自 middleware.Login)
    pub async fn login(
        &self,
        req: &LoginRequest,
        client_ip: Option<&str>,
        user_agent: Option<&str>,
        platform_id: Option<&str>,
    ) -> Result<LoginResponse, ErrorCode> {
        self.login_with_device_key(req, None, client_ip, user_agent, platform_id)
            .await
    }

    /// Login whose tokens are bound to a wire2 device Noise static key when one is supplied (HTTP header
    /// `X-Wire2-Device-Key`); without a key the device id is server-issued (such tokens cannot authenticate a
    /// wire2 channel, whose device id is derived from its static key).
    pub async fn login_with_device_key(
        &self,
        req: &LoginRequest,
        device_static_public: Option<[u8; 32]>,
        client_ip: Option<&str>,
        user_agent: Option<&str>,
        platform_id: Option<&str>,
    ) -> Result<LoginResponse, ErrorCode> {
        let app_id = crate::config::get_default_app_id();
        let context = match device_static_public {
            #[cfg(feature = "im")]
            Some(key) => AuthLoginContext::for_device_static_key(app_id, &key)?,
            // Without `im` there is no wire2 channel to bind to; the device key is ignored.
            #[cfg(not(feature = "im"))]
            Some(_) => AuthLoginContext::server_issued(app_id)?,
            None => AuthLoginContext::server_issued(app_id)?,
        };
        self.login_with_context(req, &context, client_ip, user_agent, platform_id)
            .await
    }

    /// Authenticate a user and issue an IM-bound access/refresh token pair.
    pub async fn login_with_context(
        &self,
        req: &LoginRequest,
        context: &AuthLoginContext,
        client_ip: Option<&str>,
        user_agent: Option<&str>,
        platform_id: Option<&str>,
    ) -> Result<LoginResponse, ErrorCode> {
        context.validate()?;
        let repository = self.require_repository()?;

        // 查询用户（全局用户名）
        let user = repository
            .find_by_username_global(&req.username)
            .await
            .map_err(|err| {
                log::warn!(
                    "Login user lookup failed for username={}: {:?}",
                    req.username,
                    err
                );
                ErrorCode::AuthFailed
            })?
            .ok_or(ErrorCode::AuthFailed)?;

        // 验证用户状态 (对应 u.Status == 0 检查)
        if !user.is_active {
            return Err(ErrorCode::UserDisabled);
        }

        // 密码验证 (改用 Argon2 替代 MD5)
        if !self.verify_password(&req.password, &user.password_hash) {
            // 记录登录失败审计日志
            if let Some(ref audit) = self.audit {
                audit
                    .log_login(
                        user.tenant_id,
                        user.id,
                        &req.username,
                        platform_id,
                        client_ip,
                        user_agent,
                        false, // 登录失败
                    )
                    .await;
            }
            return Err(ErrorCode::AuthFailed);
        }

        // Access and refresh tokens share one server-issued revocable session id.
        let auth_session_id = Uuid::new_v4();
        let scope = AuthSessionScope {
            tenant_id: user.tenant_id,
            app_id: context.app_id,
            user_id: user.id,
            device_id: context.device_id,
            protocol_session_id: context.protocol_session_id,
            auth_session_id,
        };
        let access_token = self.generate_access_token(&scope)?;
        let refresh_token = self.generate_refresh_token(&scope)?;
        let refresh_hash = hash_refresh_token(&refresh_token);
        let refresh_prefix = refresh_hash.chars().take(12).collect::<String>();
        let expires_at = Utc::now() + Duration::seconds(self.refresh_expires_in);
        let client_ip = client_ip.map(str::to_string);
        let user_agent = user_agent.map(str::to_string);
        let platform_id = platform_id.map(str::to_string);
        let refresh_sessions = self
            .refresh_session_repository
            .as_ref()
            .ok_or(ErrorCode::General)?;
        refresh_sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: user.tenant_id,
                app_id: context.app_id,
                user_id: user.id,
                device_id: context.device_id,
                protocol_session_id: context.protocol_session_id,
                auth_session_id,
                token_hash: refresh_hash,
                token_prefix: refresh_prefix,
                user_agent: user_agent.clone(),
                platform_id: platform_id.clone(),
                ip: client_ip.clone(),
                expires_at,
            })
            .await
            .map_err(|err| {
                log::warn!("persist refresh session failed: {}", err);
                ErrorCode::General
            })?;
        #[cfg(feature = "diesel-backend")]
        if let Some(pool) = self.session_pool.clone() {
            if let Err(err) = upsert_admin_login_device_profile(
                pool,
                user.tenant_id,
                user.id,
                client_ip.clone(),
                user_agent.clone(),
                platform_id.clone(),
            )
            .await
            {
                log::warn!(
                    "persist admin login device profile failed for user_id={}: {}",
                    user.id,
                    err
                );
            }
        }

        // 记录登录成功审计日志
        if let Some(ref audit) = self.audit {
            audit
                .log_login(
                    user.tenant_id,
                    user.id,
                    &user.username,
                    platform_id.as_deref(),
                    client_ip.as_deref(),
                    user_agent.as_deref(),
                    true, // 登录成功
                )
                .await;
        }

        // 记录分析事件
        if let Some(ref analytics) = self.analytics {
            analytics
                .track_login(user.tenant_id, platform_id.as_deref(), user.id)
                .await;
            analytics
                .track_activity(user.tenant_id, platform_id.as_deref(), user.id)
                .await;
        }

        Ok(LoginResponse {
            access_token,
            refresh_token,
            expires_in: self.access_expires_in,
            user: Self::to_user_info(user),
        })
    }

    /// 验证 Access Token
    pub fn validate_token(&self, token: &str) -> Result<Claims, ErrorCode> {
        let validation = Validation::default();

        let token_data = decode::<Claims>(
            token,
            &DecodingKey::from_secret(self.jwt_secret.as_bytes()),
            &validation,
        )
        .map_err(|e| {
            log::debug!("Token validation error: {:?}", e);
            Self::map_jwt_decode_error(e)
        })?;

        // 验证 token 类型
        if token_data.claims.token_type != "access" {
            return Err(ErrorCode::TokenInvalid);
        }

        Self::scope_from_claims(&token_data.claims)?;

        Ok(token_data.claims)
    }

    /// Verify an access token and its durable revocation state.
    pub async fn validate_active_access_token(&self, token: &str) -> Result<Claims, ErrorCode> {
        let claims = self.validate_token(token)?;
        let scope = Self::scope_from_claims(&claims)?;
        let repository = self
            .refresh_session_repository
            .as_ref()
            .ok_or(ErrorCode::ServiceUnavailable)?;
        let session = match repository.find_active_by_scope(&scope).await {
            Ok(Some(session)) => session,
            Ok(None) => return Err(ErrorCode::TokenInvalid),
            Err(err) => {
                log::warn!("access session validation failed: {}", err);
                return Err(ErrorCode::ServiceUnavailable);
            }
        };

        self.validate_authorization_policy_deadline(&scope, session.last_seen_at)
            .await?;

        Ok(claims)
    }

    /// Re-check that an authorization session scope is still active (wire2 SESSION RESUMED re-validation):
    /// the refresh session exists and is not revoked, and the authorization-policy deadline has not passed.
    pub async fn validate_active_scope(&self, scope: &AuthSessionScope) -> Result<(), ErrorCode> {
        let repository = self
            .refresh_session_repository
            .as_ref()
            .ok_or(ErrorCode::ServiceUnavailable)?;
        let session = match repository.find_active_by_scope(scope).await {
            Ok(Some(session)) => session,
            Ok(None) => return Err(ErrorCode::TokenInvalid),
            Err(err) => {
                log::warn!("authorization session revalidation failed: {}", err);
                return Err(ErrorCode::ServiceUnavailable);
            }
        };
        self.validate_authorization_policy_deadline(scope, session.last_seen_at)
            .await
    }

    async fn validate_authorization_policy_deadline(
        &self,
        scope: &AuthSessionScope,
        last_seen_at: chrono::DateTime<Utc>,
    ) -> Result<(), ErrorCode> {
        let Some(policy_repository) = &self.authorization_policy_repository else {
            return Ok(());
        };
        let policy_scope = AuthorizationPolicyScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
        };
        match policy_repository.get(&policy_scope).await {
            Ok(Some(policy)) => {
                if !(1..=3650).contains(&policy.authorization_ttl_days) {
                    log::error!(
                        "authorization policy has an invalid ttl: tenant_id={}, app_id={}, user_id={}, version={}",
                        policy_scope.tenant_id,
                        policy_scope.app_id,
                        policy_scope.user_id,
                        policy.version,
                    );
                    return Err(ErrorCode::ServiceUnavailable);
                }
                let deadline =
                    last_seen_at + Duration::days(i64::from(policy.authorization_ttl_days));
                if deadline <= Utc::now() {
                    return Err(ErrorCode::TokenInvalid);
                }
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(err) => {
                log::warn!(
                    "authorization policy validation failed: tenant_id={}, app_id={}, user_id={}, error={}",
                    policy_scope.tenant_id,
                    policy_scope.app_id,
                    policy_scope.user_id,
                    err,
                );
                Err(ErrorCode::ServiceUnavailable)
            }
        }
    }

    /// 刷新 Token
    pub async fn refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<RefreshTokenResponse, ErrorCode> {
        // 验证 refresh token
        let validation = Validation::default();

        let token_data = decode::<Claims>(
            refresh_token,
            &DecodingKey::from_secret(self.jwt_secret.as_bytes()),
            &validation,
        )
        .map_err(|e| {
            log::debug!("Refresh token validation error: {:?}", e);
            Self::map_jwt_decode_error(e)
        })?;

        // 验证 token 类型
        if token_data.claims.token_type != "refresh" {
            return Err(ErrorCode::TokenInvalid);
        }
        let scope = Self::scope_from_claims(&token_data.claims)?;
        let repository = self
            .refresh_session_repository
            .as_ref()
            .ok_or(ErrorCode::General)?;
        let session = match repository.find_active_by_scope(&scope).await {
            Ok(Some(session)) => session,
            Ok(None) => return Err(ErrorCode::TokenInvalid),
            Err(err) => {
                log::warn!("refresh session scope validation failed: {}", err);
                return Err(ErrorCode::ServiceUnavailable);
            }
        };
        self.validate_authorization_policy_deadline(&scope, session.last_seen_at)
            .await?;
        let refresh_hash = hash_refresh_token(refresh_token);
        match repository.touch(&refresh_hash).await {
            Ok(true) => {}
            Ok(false) => return Err(ErrorCode::TokenInvalid),
            Err(err) => {
                log::warn!("refresh session validation failed: {}", err);
                return Err(ErrorCode::ServiceUnavailable);
            }
        }
        // 获取用户信息
        let user_id = token_data
            .claims
            .sub
            .parse::<i64>()
            .map_err(|_| ErrorCode::TokenInvalid)?;

        let repository = self.require_repository()?;

        let user = repository
            .find_by_id(user_id)
            .await
            .map_err(|e| self.map_repository_error(e))?
            .ok_or(ErrorCode::TokenInvalid)?;

        if !user.is_active {
            return Err(ErrorCode::UserDisabled);
        }

        // 生成新的 access token
        let new_access_token = self.generate_access_token(&scope)?;

        Ok(RefreshTokenResponse {
            access_token: new_access_token,
            expires_in: self.access_expires_in,
        })
    }

    /// 撤销 refresh token 会话。
    pub async fn revoke_refresh_token(&self, refresh_token: &str) -> Result<bool, ErrorCode> {
        let repository = self
            .refresh_session_repository
            .as_ref()
            .ok_or(ErrorCode::General)?;
        let token_data = decode::<Claims>(
            refresh_token,
            &DecodingKey::from_secret(self.jwt_secret.as_bytes()),
            &Validation::default(),
        )
        .map_err(|_| ErrorCode::TokenInvalid)?;
        if token_data.claims.token_type != "refresh" {
            return Err(ErrorCode::TokenInvalid);
        }
        let scope = Self::scope_from_claims(&token_data.claims)?;
        repository
            .revoke_current_session(&scope, "refresh_token_logout")
            .await
            .map_err(|err| {
                log::warn!("revoke refresh session failed: {}", err);
                ErrorCode::ServiceUnavailable
            })
    }

    /// Revoke the exact server-verified authorization session used by an
    /// authenticated HTTP or WebSocket request. The caller must never derive
    /// this scope from an untrusted request body.
    pub async fn revoke_current_session(
        &self,
        scope: &AuthSessionScope,
        reason: &str,
    ) -> Result<bool, ErrorCode> {
        scope.validate().map_err(|_| ErrorCode::TokenInvalid)?;
        let repository = self
            .refresh_session_repository
            .as_ref()
            .ok_or(ErrorCode::General)?;
        repository
            .revoke_current_session(scope, reason)
            .await
            .map_err(|err| {
                log::warn!("revoke current authorization session failed: {}", err);
                ErrorCode::ServiceUnavailable
            })
    }

    /// Revoke one server-verified authorization session and persist its
    /// delivery intents in the same native storage transaction.
    pub async fn revoke_current_session_with_outbox(
        &self,
        scope: &AuthSessionScope,
        reason: &str,
    ) -> Result<bool, ErrorCode> {
        scope.validate().map_err(|_| ErrorCode::TokenInvalid)?;
        let repository = self
            .auth_session_outbox_repository
            .as_ref()
            .ok_or(ErrorCode::ServiceUnavailable)?;
        repository
            .revoke_current_session_with_outbox(scope, reason)
            .await
            .map_err(|err| {
                log::warn!(
                    "revoke current authorization session with outbox failed: {}",
                    err
                );
                ErrorCode::ServiceUnavailable
            })
    }

    /// Probe the durable logout dependency before a fail-closed public route
    /// reports unsupported. This performs no revoke and writes no outbox intent.
    pub async fn ensure_logout_dependencies_available(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<(), ErrorCode> {
        scope.validate().map_err(|_| ErrorCode::TokenInvalid)?;
        let repository = self
            .auth_session_outbox_repository
            .as_ref()
            .ok_or(ErrorCode::ServiceUnavailable)?;
        repository
            .list_by_authorization_session(scope.app_id, scope.auth_session_id)
            .await
            .map(|_| ())
            .map_err(|err| {
                log::warn!("logout dependency availability check failed: {}", err);
                ErrorCode::ServiceUnavailable
            })
    }

    /// Persist the durable side effects for a trusted current authorization session.
    ///
    /// Public Logout routes remain fail-closed until their full acceptance gates
    /// close; future successful routes must call this coordinator with middleware-
    /// verified session scope rather than accepting scope from request input.
    pub async fn logout_current_session(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<bool, ErrorCode> {
        let revoked = self
            .revoke_current_session_with_outbox(scope, "self_logout")
            .await?;
        #[cfg(feature = "im")]
        if let Some(endpoints) = self
            .device_token_endpoint_cleanup
            .as_ref()
            .filter(|_| revoked)
        {
            let removed = DeviceTokenRegistrationService::new()
                .unregister_current_device(
                    endpoints.as_ref(),
                    DevicePushTokenScope {
                        tenant_id: scope.tenant_id,
                        app_id: scope.app_id,
                        user_id: scope.user_id,
                        device_id: scope.device_id,
                    },
                )
                .await
                .map_err(|error| {
                    tracing::warn!(app_id = scope.app_id, %error, "device-token logout cleanup failed after revocation");
                    ErrorCode::ServiceUnavailable
                })?;
            tracing::debug!(
                app_id = scope.app_id,
                removed,
                "device-token logout cleanup completed"
            );
        }
        Ok(revoked)
    }

    /// Generate an access token for a server-verified authorization scope.
    ///
    /// Crate-private visibility permits HTTP middleware contract tests to use
    /// the same signing path as login without exposing token issuance as a
    /// public SDK surface.
    pub(crate) fn generate_access_token(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<String, ErrorCode> {
        let now = Utc::now();
        let exp = now + Duration::seconds(self.access_expires_in);

        let claims = Claims {
            sub: scope.user_id.to_string(),
            tenant_id: scope.tenant_id.to_string(),
            app_id: scope.app_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id.to_string(),
            exp: exp.timestamp(),
            iat: now.timestamp(),
            token_type: "access".to_string(),
        };

        encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(self.jwt_secret.as_bytes()),
        )
        .map_err(|_| ErrorCode::General)
    }

    /// 生成 Refresh Token
    pub(crate) fn generate_refresh_token(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<String, ErrorCode> {
        let now = Utc::now();
        let exp = now + Duration::seconds(self.refresh_expires_in);

        let claims = Claims {
            sub: scope.user_id.to_string(),
            tenant_id: scope.tenant_id.to_string(),
            app_id: scope.app_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id.to_string(),
            exp: exp.timestamp(),
            iat: now.timestamp(),
            token_type: "refresh".to_string(),
        };

        encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(self.jwt_secret.as_bytes()),
        )
        .map_err(|_| ErrorCode::General)
    }

    fn scope_from_claims(claims: &Claims) -> Result<AuthSessionScope, ErrorCode> {
        let scope = AuthSessionScope {
            tenant_id: Uuid::parse_str(&claims.tenant_id).map_err(|_| ErrorCode::TokenInvalid)?,
            app_id: claims.app_id,
            user_id: claims.sub.parse().map_err(|_| ErrorCode::TokenInvalid)?,
            device_id: claims.device_id,
            protocol_session_id: claims.protocol_session_id,
            auth_session_id: Uuid::parse_str(&claims.auth_session_id)
                .map_err(|_| ErrorCode::TokenInvalid)?,
        };
        scope.validate().map_err(|_| ErrorCode::TokenInvalid)?;
        Ok(scope)
    }

    /// 密码哈希 (使用 Argon2)
    pub fn hash_password(&self, password: &str) -> Result<String, ErrorCode> {
        let salt = SaltString::generate(&mut OsRng);
        let argon2 = Argon2::default();

        argon2
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| ErrorCode::General)
    }

    /// 验证密码
    fn verify_password(&self, password: &str, hash: &str) -> bool {
        let parsed_hash = match PasswordHash::new(hash) {
            Ok(parsed) => parsed,
            Err(err) => {
                log::warn!("Invalid password hash format: {}", err);
                return false;
            }
        };

        Argon2::default()
            .verify_password(password.as_bytes(), &parsed_hash)
            .is_ok()
    }
}

impl Default for AuthService {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn hash_refresh_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    format!("{:x}", hasher.finalize())
}

#[cfg(feature = "diesel-backend")]
fn create_admin_user_devices_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "CREATE TABLE IF NOT EXISTS admin_user_devices (\
            app_id BIGINT NOT NULL,\
            user_id BIGINT NOT NULL,\
            tenant_id UUID NOT NULL,\
            device_id BIGINT NOT NULL,\
            platform VARCHAR(64) NOT NULL,\
            status VARCHAR(32) NOT NULL DEFAULT 'active',\
            first_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            last_ip VARCHAR(128) NULL,\
            user_agent TEXT NULL,\
            capabilities TEXT NOT NULL DEFAULT '{}',\
            revoked_at TIMESTAMPTZ NULL,\
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            PRIMARY KEY (app_id, user_id, device_id)\
        )";
    }
    #[allow(unreachable_code)]
    ""
}

#[cfg(feature = "diesel-backend")]
fn upsert_admin_login_device_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "INSERT INTO admin_user_devices \
            (app_id, user_id, tenant_id, device_id, platform, status, last_ip, user_agent, capabilities) \
            VALUES ($1, $2, $3, $4, $5, 'active', $6, $7, $8) \
            ON CONFLICT (app_id, user_id, device_id) DO UPDATE SET \
            platform = EXCLUDED.platform,\
            status = CASE WHEN admin_user_devices.revoked_at IS NULL THEN 'active' ELSE admin_user_devices.status END,\
            last_seen_at = NOW(),\
            last_ip = EXCLUDED.last_ip,\
            user_agent = EXCLUDED.user_agent,\
            capabilities = EXCLUDED.capabilities,\
            updated_at = NOW()";
    }
    #[allow(unreachable_code)]
    ""
}

#[cfg(feature = "diesel-backend")]
async fn upsert_admin_login_device_profile(
    pool: DbPool,
    tenant_id: Uuid,
    user_id: i64,
    client_ip: Option<String>,
    user_agent: Option<String>,
    platform_id: Option<String>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        use diesel::prelude::*;

        let mut conn = pool.get().map_err(|err| err.to_string())?;
        diesel::sql_query(create_admin_user_devices_sql())
            .execute(&mut conn)
            .map_err(|err| err.to_string())?;
        let platform = platform_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("web-admin")
            .to_string();
        let device_id = stable_admin_login_device_id(
            user_id,
            platform.as_str(),
            client_ip.as_deref(),
            user_agent.as_deref(),
        );
        let capabilities = serde_json::json!({
            "source": "auth_refresh_sessions",
            "platform_id": platform,
            "has_client_ip": client_ip.is_some(),
            "has_user_agent": user_agent.is_some(),
        })
        .to_string();
        upsert_admin_login_device(
            &mut conn,
            tenant_id,
            user_id,
            device_id,
            platform,
            client_ip,
            user_agent,
            capabilities,
        )?;
        Ok(())
    })
    .await
    .map_err(|err| err.to_string())?
}

#[cfg(feature = "diesel-backend")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
fn upsert_admin_login_device(
    conn: &mut crate::db::DbConnection,
    tenant_id: Uuid,
    user_id: i64,
    device_id: i64,
    platform: String,
    client_ip: Option<String>,
    user_agent: Option<String>,
    capabilities: String,
) -> Result<(), String> {
    use diesel::prelude::*;
    use diesel::sql_types::{BigInt, Nullable, Text};

    #[cfg(feature = "diesel-backend")]
    {
        diesel::sql_query(upsert_admin_login_device_sql())
            .bind::<BigInt, _>(0_i64)
            .bind::<BigInt, _>(user_id)
            .bind::<diesel::sql_types::Uuid, _>(tenant_id)
            .bind::<BigInt, _>(device_id)
            .bind::<Text, _>(platform)
            .bind::<Nullable<Text>, _>(client_ip)
            .bind::<Nullable<Text>, _>(user_agent)
            .bind::<Text, _>(capabilities)
            .execute(conn)
            .map_err(|err| err.to_string())?;
        return Ok(());
    }

    #[allow(unreachable_code)]
    Ok(())
}

#[cfg(feature = "diesel-backend")]
fn stable_admin_login_device_id(
    user_id: i64,
    platform: &str,
    client_ip: Option<&str>,
    user_agent: Option<&str>,
) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(user_id.to_be_bytes());
    hasher.update(platform.as_bytes());
    hasher.update(client_ip.unwrap_or("").as_bytes());
    hasher.update(user_agent.unwrap_or("").as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let value = i64::from_be_bytes(bytes) & i64::MAX;
    value.max(1)
}

// Test-only: std Mutex guards serialize env/fixture state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{
        AuthRefreshSessionEntity, AuthRefreshSessionFilter, AuthSessionOutboxEntity,
        AuthSessionOutboxRepository, AuthorizationPolicyEntity, AuthorizationPolicyRepository,
        AuthorizationPolicyScope, NewUserEntity, PagedResult, Pagination,
        UnavailableAuthSessionOutboxRepository, UpdateUserEntity, UserFilter,
    };
    use async_trait::async_trait;
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct ScopeRecordingRefreshSessionRepository {
        revoked_scopes: Mutex<Vec<AuthSessionScope>>,
    }

    struct ScopeRecordingOutboxRepository {
        revoked_scopes: Mutex<Vec<(AuthSessionScope, String)>>,
    }

    #[derive(Default)]
    struct InMemoryAuthorizationPolicyRepository {
        policies: Mutex<HashMap<AuthorizationPolicyScope, AuthorizationPolicyEntity>>,
        fail_reads: bool,
    }

    #[async_trait]
    impl AuthorizationPolicyRepository for InMemoryAuthorizationPolicyRepository {
        async fn get(
            &self,
            scope: &AuthorizationPolicyScope,
        ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
            if self.fail_reads {
                return Err(RepositoryError::Connection(
                    "authorization policy store intentionally unavailable".to_string(),
                ));
            }
            Ok(self
                .policies
                .lock()
                .expect("policy fixture mutex")
                .get(scope)
                .cloned())
        }

        async fn compare_and_set(
            &self,
            _scope: &AuthorizationPolicyScope,
            _expected_version: Option<i64>,
            _authorization_ttl_days: i32,
            _actor_session_id: Uuid,
        ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
            unreachable!("auth validation fixture only reads authorization policy")
        }
    }

    #[derive(Default)]
    struct InMemoryRefreshSessionRepository {
        sessions: Mutex<HashMap<String, AuthRefreshSessionEntity>>,
    }

    impl InMemoryRefreshSessionRepository {
        fn insert(&self, session: AuthRefreshSessionEntity) {
            self.sessions
                .lock()
                .expect("refresh session mutex")
                .insert(session.token_hash.clone(), session);
        }
    }

    #[async_trait]
    impl AuthRefreshSessionRepository for InMemoryRefreshSessionRepository {
        async fn upsert(
            &self,
            session: NewAuthRefreshSessionEntity,
        ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
            let now = Utc::now();
            let entity = AuthRefreshSessionEntity {
                tenant_id: session.tenant_id,
                app_id: session.app_id,
                user_id: session.user_id,
                device_id: session.device_id,
                protocol_session_id: session.protocol_session_id,
                auth_session_id: session.auth_session_id,
                token_hash: session.token_hash,
                token_prefix: session.token_prefix,
                user_agent: session.user_agent,
                platform_id: session.platform_id,
                ip: session.ip,
                created_at: now,
                last_seen_at: now,
                expires_at: session.expires_at,
                revoked_at: None,
            };
            self.insert(entity.clone());
            Ok(entity)
        }

        async fn touch(&self, token_hash: &str) -> Result<bool, RepositoryError> {
            let mut sessions = self.sessions.lock().expect("refresh session mutex");
            let Some(session) = sessions.get_mut(token_hash) else {
                return Ok(false);
            };
            if session.revoked_at.is_some() || session.expires_at <= Utc::now() {
                return Ok(false);
            }
            session.last_seen_at = Utc::now();
            Ok(true)
        }

        async fn revoke_by_hash(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            unreachable!("not used by token scope isolation test")
        }

        async fn revoke_for_user(&self, _user_id: i64) -> Result<usize, RepositoryError> {
            unreachable!("not used by token scope isolation test")
        }

        async fn find_active_by_scope(
            &self,
            scope: &AuthSessionScope,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            let now = Utc::now();
            Ok(self
                .sessions
                .lock()
                .expect("refresh session mutex")
                .values()
                .find(|session| {
                    session.tenant_id == scope.tenant_id
                        && session.app_id == scope.app_id
                        && session.user_id == scope.user_id
                        && session.device_id == scope.device_id
                        && session.protocol_session_id == scope.protocol_session_id
                        && session.auth_session_id == scope.auth_session_id
                        && session.revoked_at.is_none()
                        && session.expires_at > now
                })
                .cloned())
        }

        async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
            Ok(self.find_active_by_scope(scope).await?.is_some())
        }

        async fn revoke_current_session(
            &self,
            scope: &AuthSessionScope,
            _reason: &str,
        ) -> Result<bool, RepositoryError> {
            let mut sessions = self.sessions.lock().expect("refresh session mutex");
            let Some(session) = sessions.values_mut().find(|session| {
                session.tenant_id == scope.tenant_id
                    && session.app_id == scope.app_id
                    && session.user_id == scope.user_id
                    && session.device_id == scope.device_id
                    && session.protocol_session_id == scope.protocol_session_id
                    && session.auth_session_id == scope.auth_session_id
            }) else {
                return Ok(false);
            };
            if session.revoked_at.is_some() || session.expires_at <= Utc::now() {
                return Ok(false);
            }
            session.revoked_at = Some(Utc::now());
            Ok(true)
        }

        async fn get_by_token_prefix(
            &self,
            _token_prefix: &str,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            unreachable!("not used by token scope isolation test")
        }

        async fn list(
            &self,
            _filter: AuthRefreshSessionFilter,
            _pagination: Pagination,
        ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
            unreachable!("not used by token scope isolation test")
        }
    }

    struct FixedActiveUserRepository {
        user: UserEntity,
    }

    #[async_trait]
    impl UserRepository for FixedActiveUserRepository {
        async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
            Ok((id == self.user.id).then(|| self.user.clone()))
        }

        async fn find_by_username_global(
            &self,
            username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok((username == self.user.username).then(|| self.user.clone()))
        }

        async fn find_by_username(
            &self,
            _tenant_id: Uuid,
            _username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn find_by_email(
            &self,
            _tenant_id: Uuid,
            _email: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn create(&self, _user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn update(
            &self,
            _id: i64,
            _update: UpdateUserEntity,
        ) -> Result<UserEntity, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn update_username(
            &self,
            _id: i64,
            _username: &str,
        ) -> Result<UserEntity, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn list(
            &self,
            _filter: UserFilter,
            _pagination: Pagination,
        ) -> Result<PagedResult<UserEntity>, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn username_exists(
            &self,
            _tenant_id: Uuid,
            _username: &str,
        ) -> Result<bool, RepositoryError> {
            unreachable!("not used by refresh token test")
        }

        async fn email_exists(
            &self,
            _tenant_id: Uuid,
            _email: &str,
        ) -> Result<bool, RepositoryError> {
            unreachable!("not used by refresh token test")
        }
    }

    #[async_trait]
    impl AuthSessionOutboxRepository for ScopeRecordingOutboxRepository {
        async fn revoke_current_session_with_outbox(
            &self,
            scope: &AuthSessionScope,
            reason: &str,
        ) -> Result<bool, RepositoryError> {
            self.revoked_scopes
                .lock()
                .expect("outbox recording mutex")
                .push((scope.clone(), reason.to_string()));
            Ok(true)
        }

        async fn list_by_authorization_session(
            &self,
            _app_id: i64,
            _auth_session_id: Uuid,
        ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
            unreachable!("not used by current-session outbox test")
        }

        async fn claim_due(
            &self,
            _lease_owner: &str,
            _now: chrono::DateTime<Utc>,
            _lease_duration: std::time::Duration,
            _limit: usize,
        ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
            unreachable!("not used by current-session outbox test")
        }

        async fn mark_delivery_failed(
            &self,
            _app_id: i64,
            _event_id: Uuid,
            _lease_owner: &str,
            _lease_token: &str,
            _error: &str,
            _next_attempt_at: chrono::DateTime<Utc>,
        ) -> Result<(), RepositoryError> {
            unreachable!("not used by current-session outbox test")
        }

        async fn mark_delivered(
            &self,
            _app_id: i64,
            _event_id: Uuid,
            _lease_owner: &str,
            _lease_token: &str,
        ) -> Result<(), RepositoryError> {
            unreachable!("not used by current-session outbox test")
        }
    }

    #[async_trait]
    impl AuthRefreshSessionRepository for ScopeRecordingRefreshSessionRepository {
        async fn upsert(
            &self,
            _session: NewAuthRefreshSessionEntity,
        ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
            unreachable!("not used by current-session revocation test")
        }

        async fn touch(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration(
                "refresh-session store intentionally unavailable".to_string(),
            ))
        }

        async fn revoke_by_hash(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            unreachable!("not used by current-session revocation test")
        }

        async fn revoke_for_user(&self, _user_id: i64) -> Result<usize, RepositoryError> {
            unreachable!("not used by current-session revocation test")
        }

        async fn find_active_by_scope(
            &self,
            _scope: &AuthSessionScope,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "refresh-session store intentionally unavailable".to_string(),
            ))
        }

        async fn validate_active(
            &self,
            _scope: &AuthSessionScope,
        ) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration(
                "refresh-session store intentionally unavailable".to_string(),
            ))
        }

        async fn revoke_current_session(
            &self,
            scope: &AuthSessionScope,
            _reason: &str,
        ) -> Result<bool, RepositoryError> {
            self.revoked_scopes
                .lock()
                .expect("scope recording mutex")
                .push(scope.clone());
            Ok(true)
        }

        async fn get_by_token_prefix(
            &self,
            _token_prefix: &str,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            unreachable!("not used by current-session revocation test")
        }

        async fn list(
            &self,
            _filter: AuthRefreshSessionFilter,
            _pagination: Pagination,
        ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
            unreachable!("not used by current-session revocation test")
        }
    }

    #[test]
    fn test_password_hash_and_verify() {
        let auth = AuthService::new();
        let password = "test_password_123";

        let hash = auth.hash_password(password).unwrap();
        assert!(!hash.is_empty());

        let verified = auth.verify_password(password, &hash);
        assert!(verified);

        let wrong = auth.verify_password("wrong_password", &hash);
        assert!(!wrong);
    }

    #[test]
    fn test_verify_password_with_invalid_hash_returns_false() {
        let auth = AuthService::new();
        let verified = auth.verify_password("whatever", "invalid-hash-format");
        assert!(!verified);
    }

    #[tokio::test]
    async fn revoke_current_session_uses_complete_server_verified_scope() {
        let repository = Arc::new(ScopeRecordingRefreshSessionRepository {
            revoked_scopes: Mutex::new(Vec::new()),
        });
        let auth = AuthService::new().with_refresh_session_repository(repository.clone());
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };

        assert!(auth
            .revoke_current_session(&scope, "http_auth_logout")
            .await
            .expect("complete scope should be revocable"));

        assert_eq!(
            repository
                .revoked_scopes
                .lock()
                .expect("scope recording mutex")
                .as_slice(),
            &[scope]
        );
    }

    #[tokio::test]
    async fn revoke_current_session_with_outbox_uses_complete_server_verified_scope() {
        let repository = Arc::new(ScopeRecordingOutboxRepository {
            revoked_scopes: Mutex::new(Vec::new()),
        });
        let auth = AuthService::new().with_auth_session_outbox_repository(repository.clone());
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };

        assert!(auth
            .revoke_current_session_with_outbox(&scope, "http_auth_logout")
            .await
            .expect("complete scope should be revocable with durable intent"));

        assert_eq!(
            repository
                .revoked_scopes
                .lock()
                .expect("outbox recording mutex")
                .as_slice(),
            &[(scope, "http_auth_logout".to_string())]
        );
    }

    #[tokio::test]
    async fn logout_current_session_uses_canonical_reason_and_complete_server_verified_scope() {
        let repository = Arc::new(ScopeRecordingOutboxRepository {
            revoked_scopes: Mutex::new(Vec::new()),
        });
        let auth = AuthService::new().with_auth_session_outbox_repository(repository.clone());
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 9,
            protocol_session_id: 11,
            auth_session_id: Uuid::new_v4(),
        };

        assert!(auth
            .logout_current_session(&scope)
            .await
            .expect("trusted scope should persist logout outbox intents"));
        assert_eq!(
            repository
                .revoked_scopes
                .lock()
                .expect("outbox recording mutex")
                .as_slice(),
            &[(scope, "self_logout".to_string())]
        );
    }

    #[tokio::test]
    async fn logout_current_session_maps_unavailable_native_outbox_to_service_unavailable() {
        let auth = AuthService::new()
            .with_auth_session_outbox_repository(Arc::new(UnavailableAuthSessionOutboxRepository));
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 9,
            protocol_session_id: 11,
            auth_session_id: Uuid::new_v4(),
        };

        assert_eq!(
            auth.logout_current_session(&scope).await,
            Err(ErrorCode::ServiceUnavailable)
        );
    }

    #[tokio::test]
    async fn unavailable_native_outbox_maps_to_service_unavailable() {
        let auth = AuthService::new()
            .with_auth_session_outbox_repository(Arc::new(UnavailableAuthSessionOutboxRepository));
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };

        assert_eq!(
            auth.revoke_current_session_with_outbox(&scope, "logout")
                .await,
            Err(ErrorCode::ServiceUnavailable)
        );
    }

    #[tokio::test]
    async fn unavailable_access_session_store_maps_to_service_unavailable() {
        let repository = Arc::new(ScopeRecordingRefreshSessionRepository {
            revoked_scopes: Mutex::new(Vec::new()),
        });
        let auth = AuthService::new().with_refresh_session_repository(repository);
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let access_token = auth
            .generate_access_token(&scope)
            .expect("generate valid scoped access token");

        assert!(matches!(
            auth.validate_active_access_token(&access_token).await,
            Err(ErrorCode::ServiceUnavailable)
        ));
    }

    #[tokio::test]
    async fn should_reject_access_token_when_authorization_policy_deadline_has_elapsed() {
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        let policy_repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let refresh_token = "expired-policy-refresh-token";
        sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: hash_refresh_token(refresh_token),
                token_prefix: "expired-policy".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + Duration::days(30),
            })
            .await
            .expect("seed active session");
        let policy_scope = AuthorizationPolicyScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
        };
        policy_repository
            .policies
            .lock()
            .expect("policy fixture mutex")
            .insert(
                policy_scope.clone(),
                AuthorizationPolicyEntity::new(policy_scope, 1, 1, Uuid::new_v4()),
            );
        let mut session_guard = sessions.sessions.lock().expect("refresh session mutex");
        let session = session_guard
            .get_mut(&hash_refresh_token(refresh_token))
            .expect("seeded session");
        session.last_seen_at = Utc::now() - Duration::days(2);
        drop(session_guard);

        let auth = AuthService::new()
            .with_refresh_session_repository(sessions)
            .with_authorization_policy_repository(policy_repository);
        let access_token = auth
            .generate_access_token(&scope)
            .expect("generate scoped access token");

        assert!(matches!(
            auth.validate_active_access_token(&access_token).await,
            Err(ErrorCode::TokenInvalid)
        ));
    }

    #[tokio::test]
    async fn should_allow_active_access_token_when_policy_is_missing_or_on_another_scope() {
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        let policy_repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let refresh_token = "scoped-policy-refresh-token";
        sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: hash_refresh_token(refresh_token),
                token_prefix: "scoped-policy".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + Duration::days(30),
            })
            .await
            .expect("seed active session");
        policy_repository
            .policies
            .lock()
            .expect("policy fixture mutex")
            .insert(
                AuthorizationPolicyScope {
                    tenant_id: scope.tenant_id,
                    app_id: scope.app_id + 1,
                    user_id: scope.user_id,
                },
                AuthorizationPolicyEntity::new(
                    AuthorizationPolicyScope {
                        tenant_id: scope.tenant_id,
                        app_id: scope.app_id + 1,
                        user_id: scope.user_id,
                    },
                    1,
                    1,
                    Uuid::new_v4(),
                ),
            );

        let auth = AuthService::new()
            .with_refresh_session_repository(sessions)
            .with_authorization_policy_repository(policy_repository);
        let access_token = auth
            .generate_access_token(&scope)
            .expect("generate scoped access token");

        assert!(auth
            .validate_active_access_token(&access_token)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn should_preserve_last_seen_when_access_token_is_valid_under_policy() {
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        let policy_repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let token_hash = hash_refresh_token("active-policy-refresh-token");
        sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: token_hash.clone(),
                token_prefix: "active-policy".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + Duration::days(30),
            })
            .await
            .expect("seed active session");
        let initial_last_seen_at = Utc::now() - Duration::hours(1);
        sessions
            .sessions
            .lock()
            .expect("refresh session mutex")
            .get_mut(&token_hash)
            .expect("seeded session")
            .last_seen_at = initial_last_seen_at;
        let policy_scope = AuthorizationPolicyScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
        };
        policy_repository
            .policies
            .lock()
            .expect("policy fixture mutex")
            .insert(
                policy_scope.clone(),
                AuthorizationPolicyEntity::new(policy_scope, 1, 1, Uuid::new_v4()),
            );
        let auth = AuthService::new()
            .with_refresh_session_repository(sessions.clone())
            .with_authorization_policy_repository(policy_repository);
        let access_token = auth
            .generate_access_token(&scope)
            .expect("generate scoped access token");

        assert!(auth
            .validate_active_access_token(&access_token)
            .await
            .is_ok());
        assert_eq!(
            sessions
                .sessions
                .lock()
                .expect("refresh session mutex")
                .get(&token_hash)
                .expect("seeded session")
                .last_seen_at,
            initial_last_seen_at,
            "only refresh-token activity advances the persisted inactivity clock"
        );
    }

    #[tokio::test]
    async fn should_reject_refresh_before_touch_when_authorization_policy_deadline_has_elapsed() {
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        let policy_repository = Arc::new(InMemoryAuthorizationPolicyRepository::default());
        let refresh_token = AuthService::new()
            .generate_refresh_token(&scope)
            .expect("generate scoped refresh token");
        let token_hash = hash_refresh_token(&refresh_token);
        sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: token_hash.clone(),
                token_prefix: "expired-refresh".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + Duration::days(30),
            })
            .await
            .expect("seed active session");
        let expired_last_seen_at = Utc::now() - Duration::days(2);
        sessions
            .sessions
            .lock()
            .expect("refresh session mutex")
            .get_mut(&token_hash)
            .expect("seeded session")
            .last_seen_at = expired_last_seen_at;
        let policy_scope = AuthorizationPolicyScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
        };
        policy_repository
            .policies
            .lock()
            .expect("policy fixture mutex")
            .insert(
                policy_scope.clone(),
                AuthorizationPolicyEntity::new(policy_scope, 1, 1, Uuid::new_v4()),
            );
        let auth = AuthService::new()
            .with_refresh_session_repository(sessions.clone())
            .with_authorization_policy_repository(policy_repository);

        assert!(matches!(
            auth.refresh_token(&refresh_token).await,
            Err(ErrorCode::TokenInvalid)
        ));
        assert_eq!(
            sessions
                .sessions
                .lock()
                .expect("refresh session mutex")
                .get(&token_hash)
                .expect("seeded session")
                .last_seen_at,
            expired_last_seen_at,
            "expired authorization must not be renewed by refresh"
        );
    }

    #[tokio::test]
    async fn should_fail_closed_when_authorization_policy_store_is_unavailable() {
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: hash_refresh_token("policy-store-outage"),
                token_prefix: "policy-store".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + Duration::days(30),
            })
            .await
            .expect("seed active session");
        let auth = AuthService::new()
            .with_refresh_session_repository(sessions)
            .with_authorization_policy_repository(Arc::new(
                InMemoryAuthorizationPolicyRepository {
                    fail_reads: true,
                    ..Default::default()
                },
            ));
        let access_token = auth
            .generate_access_token(&scope)
            .expect("generate scoped access token");

        assert!(matches!(
            auth.validate_active_access_token(&access_token).await,
            Err(ErrorCode::ServiceUnavailable)
        ));
    }

    #[tokio::test]
    async fn unavailable_refresh_session_store_maps_to_service_unavailable() {
        let repository = Arc::new(ScopeRecordingRefreshSessionRepository {
            revoked_scopes: Mutex::new(Vec::new()),
        });
        let auth = AuthService::new().with_refresh_session_repository(repository);
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let refresh_token = auth
            .generate_refresh_token(&scope)
            .expect("generate valid scoped refresh token");

        assert!(matches!(
            auth.refresh_token(&refresh_token).await,
            Err(ErrorCode::ServiceUnavailable)
        ));
    }

    #[tokio::test]
    async fn login_and_refresh_preserve_one_complete_authorization_session_scope() {
        let tenant_id = Uuid::new_v4();
        let password = "correct-horse-battery-staple";
        let auth = AuthService::new();
        let user = Arc::new(FixedActiveUserRepository {
            user: UserEntity {
                id: 42,
                tenant_id,
                username: "auth-008-user".to_string(),
                email: "auth-008@example.invalid".to_string(),
                password_hash: auth.hash_password(password).expect("hash test password"),
                real_name: None,
                avatar: None,
                phone: None,
                is_active: true,
                created_at: Utc::now(),
                updated_at: Utc::now(),
                deleted_at: None,
            },
        });
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        let auth = auth
            .with_user_repository(user)
            .with_refresh_session_repository(sessions);
        let login_context = AuthLoginContext {
            app_id: 101,
            device_id: 201,
            protocol_session_id: 301,
        };

        let login = auth
            .login_with_context(
                &LoginRequest {
                    username: "auth-008-user".to_string(),
                    password: password.to_string(),
                },
                &login_context,
                None,
                None,
                None,
            )
            .await
            .expect("login should issue a scoped JWT pair");
        let access_claims = auth
            .validate_token(&login.access_token)
            .expect("access token claims should decode");
        let refresh_claims = decode::<Claims>(
            &login.refresh_token,
            &DecodingKey::from_secret(auth.jwt_secret.as_bytes()),
            &Validation::default(),
        )
        .expect("refresh token claims should decode")
        .claims;

        assert_eq!(access_claims.token_type, "access");
        assert_eq!(refresh_claims.token_type, "refresh");
        assert_eq!(
            access_claims.auth_session_id,
            refresh_claims.auth_session_id
        );
        assert_eq!(access_claims.tenant_id, refresh_claims.tenant_id);
        assert_eq!(access_claims.sub, refresh_claims.sub);
        assert_eq!(access_claims.app_id, login_context.app_id);
        assert_eq!(refresh_claims.app_id, login_context.app_id);
        assert_eq!(access_claims.device_id, login_context.device_id);
        assert_eq!(refresh_claims.device_id, login_context.device_id);
        assert_eq!(
            access_claims.protocol_session_id,
            login_context.protocol_session_id
        );
        assert_eq!(
            refresh_claims.protocol_session_id,
            login_context.protocol_session_id
        );

        let refreshed = auth
            .refresh_token(&login.refresh_token)
            .await
            .expect("active refresh session should issue a replacement access token");
        let refreshed_claims = auth
            .validate_token(&refreshed.access_token)
            .expect("refreshed access token claims should decode");

        assert_eq!(
            refreshed_claims.auth_session_id,
            access_claims.auth_session_id
        );
        assert_eq!(refreshed_claims.tenant_id, access_claims.tenant_id);
        assert_eq!(refreshed_claims.sub, access_claims.sub);
        assert_eq!(refreshed_claims.app_id, access_claims.app_id);
        assert_eq!(refreshed_claims.device_id, access_claims.device_id);
        assert_eq!(
            refreshed_claims.protocol_session_id,
            access_claims.protocol_session_id
        );
    }

    #[test]
    fn access_token_validation_rejects_invalid_or_incomplete_authorization_scope_claims() {
        let auth = AuthService::new();
        let now = Utc::now().timestamp();
        let valid_claims = Claims {
            sub: "42".to_string(),
            tenant_id: Uuid::new_v4().to_string(),
            app_id: 101,
            device_id: 201,
            protocol_session_id: 301,
            auth_session_id: Uuid::new_v4().to_string(),
            exp: now + 3600,
            iat: now,
            token_type: "access".to_string(),
        };
        let encode_claims = |claims: &Claims| {
            encode(
                &Header::default(),
                claims,
                &EncodingKey::from_secret(auth.jwt_secret.as_bytes()),
            )
            .expect("test claims should be encodable")
        };

        assert!(auth.validate_token(&encode_claims(&valid_claims)).is_ok());

        let mut wrong_type = valid_claims.clone();
        wrong_type.token_type = "refresh".to_string();
        assert!(matches!(
            auth.validate_token(&encode_claims(&wrong_type)),
            Err(ErrorCode::TokenInvalid)
        ));

        let mut invalid_tenant = valid_claims.clone();
        invalid_tenant.tenant_id = "not-a-uuid".to_string();
        assert!(matches!(
            auth.validate_token(&encode_claims(&invalid_tenant)),
            Err(ErrorCode::TokenInvalid)
        ));

        let mut invalid_session = valid_claims.clone();
        invalid_session.auth_session_id = "not-a-uuid".to_string();
        assert!(matches!(
            auth.validate_token(&encode_claims(&invalid_session)),
            Err(ErrorCode::TokenInvalid)
        ));

        for invalid_scope in [
            Claims {
                app_id: 0,
                ..valid_claims.clone()
            },
            Claims {
                device_id: 0,
                ..valid_claims.clone()
            },
            Claims {
                protocol_session_id: 0,
                ..valid_claims.clone()
            },
        ] {
            assert!(matches!(
                auth.validate_token(&encode_claims(&invalid_scope)),
                Err(ErrorCode::TokenInvalid)
            ));
        }

        let mut expired = valid_claims.clone();
        // jsonwebtoken applies a default expiration leeway, so cross it by a
        // full minute to exercise the expired-signature branch deterministically.
        expired.exp = now - 120;
        assert!(matches!(
            auth.validate_token(&encode_claims(&expired)),
            Err(ErrorCode::TokenExpired)
        ));

        let incomplete_claims = serde_json::json!({
            "sub": valid_claims.sub,
            "tenant_id": valid_claims.tenant_id,
            "app_id": valid_claims.app_id,
            "device_id": valid_claims.device_id,
            "protocol_session_id": valid_claims.protocol_session_id,
            "exp": valid_claims.exp,
            "iat": valid_claims.iat,
            "token_type": "access"
        });
        let incomplete_token = encode(
            &Header::default(),
            &incomplete_claims,
            &EncodingKey::from_secret(auth.jwt_secret.as_bytes()),
        )
        .expect("incomplete claims should be encodable for rejection test");
        assert!(matches!(
            auth.validate_token(&incomplete_token),
            Err(ErrorCode::TokenInvalid)
        ));
    }

    #[tokio::test]
    async fn revoking_one_scope_invalidates_only_its_access_and_refresh_tokens() {
        let tenant_id = Uuid::new_v4();
        let target = AuthSessionScope {
            tenant_id,
            app_id: 101,
            user_id: 42,
            device_id: 201,
            protocol_session_id: 301,
            auth_session_id: Uuid::new_v4(),
        };
        let sibling_device = AuthSessionScope {
            tenant_id,
            app_id: 101,
            user_id: 42,
            device_id: 202,
            protocol_session_id: 302,
            auth_session_id: Uuid::new_v4(),
        };
        let sibling_app = AuthSessionScope {
            tenant_id,
            app_id: 102,
            user_id: 42,
            device_id: 201,
            protocol_session_id: 303,
            auth_session_id: Uuid::new_v4(),
        };
        let sessions = Arc::new(InMemoryRefreshSessionRepository::default());
        let user = Arc::new(FixedActiveUserRepository {
            user: UserEntity {
                id: target.user_id,
                tenant_id,
                username: "scope-test-user".to_string(),
                email: "scope-test@example.invalid".to_string(),
                password_hash: "not-used".to_string(),
                real_name: None,
                avatar: None,
                phone: None,
                is_active: true,
                created_at: Utc::now(),
                updated_at: Utc::now(),
                deleted_at: None,
            },
        });
        let auth = AuthService::new()
            .with_refresh_session_repository(sessions.clone())
            .with_user_repository(user);

        let issue_pair = |scope: &AuthSessionScope| {
            let access = auth
                .generate_access_token(scope)
                .expect("generate scoped access token");
            let refresh = auth
                .generate_refresh_token(scope)
                .expect("generate scoped refresh token");
            (access, refresh)
        };
        let target_tokens = issue_pair(&target);
        let sibling_device_tokens = issue_pair(&sibling_device);
        let sibling_app_tokens = issue_pair(&sibling_app);

        for (scope, refresh_token) in [
            (&target, &target_tokens.1),
            (&sibling_device, &sibling_device_tokens.1),
            (&sibling_app, &sibling_app_tokens.1),
        ] {
            sessions
                .upsert(NewAuthRefreshSessionEntity {
                    tenant_id: scope.tenant_id,
                    app_id: scope.app_id,
                    user_id: scope.user_id,
                    device_id: scope.device_id,
                    protocol_session_id: scope.protocol_session_id,
                    auth_session_id: scope.auth_session_id,
                    token_hash: hash_refresh_token(refresh_token),
                    token_prefix: "scope-token".to_string(),
                    user_agent: None,
                    platform_id: None,
                    ip: None,
                    expires_at: Utc::now() + Duration::days(7),
                })
                .await
                .expect("seed active scoped refresh session");
        }

        assert!(auth
            .validate_active_access_token(&target_tokens.0)
            .await
            .is_ok());
        assert!(auth.refresh_token(&target_tokens.1).await.is_ok());
        assert!(auth
            .revoke_current_session(&target, "logout")
            .await
            .expect("revoke target scope"));

        assert!(matches!(
            auth.validate_active_access_token(&target_tokens.0).await,
            Err(ErrorCode::TokenInvalid)
        ));
        assert!(matches!(
            auth.refresh_token(&target_tokens.1).await,
            Err(ErrorCode::TokenInvalid)
        ));

        for (access, refresh) in [&sibling_device_tokens, &sibling_app_tokens] {
            assert!(auth.validate_active_access_token(access).await.is_ok());
            assert!(auth.refresh_token(refresh).await.is_ok());
        }
    }
}
