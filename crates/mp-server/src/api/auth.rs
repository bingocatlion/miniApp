//! 认证 API (迁移自 controller/user.go)

use actix_web::{post, web, HttpRequest, HttpResponse};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::errors::{ErrorResponse, SuccessResponse};
use crate::i18n::I18n;
use crate::middleware::i18n::get_locale;
use crate::models::{LoginRequest, RefreshTokenRequest, RegisterRequest};
use crate::repository::AuthSessionScope;
use crate::services::{AuthService, TenantService, UserService};

const AUTH_LOGIN_FAIL_LIMIT_DEFAULT: usize = 5;
const AUTH_LOGIN_FAIL_LIMIT_ENV_KEY: &str = "AUTH_LOGIN_FAIL_LIMIT";
const AUTH_LOGIN_FAIL_WINDOW_SECS_DEFAULT: u64 = 300;
const AUTH_LOGIN_FAIL_WINDOW_SECS_ENV_KEY: &str = "AUTH_LOGIN_FAIL_WINDOW_SECS";
const AUTH_LOGIN_LOCKOUT_SECS_DEFAULT: u64 = 600;
const AUTH_LOGIN_LOCKOUT_SECS_ENV_KEY: &str = "AUTH_LOGIN_LOCKOUT_SECS";

#[derive(Debug, Clone, Copy)]
struct LoginRateLimitConfig {
    max_failures: usize,
    window: Duration,
    lockout: Duration,
}

fn parse_env_usize_with_default(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(default)
}

fn parse_env_u64_with_default(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
}

fn auth_login_rate_limit_config() -> LoginRateLimitConfig {
    let max_failures =
        parse_env_usize_with_default(AUTH_LOGIN_FAIL_LIMIT_ENV_KEY, AUTH_LOGIN_FAIL_LIMIT_DEFAULT)
            .max(1);
    let window_secs = parse_env_u64_with_default(
        AUTH_LOGIN_FAIL_WINDOW_SECS_ENV_KEY,
        AUTH_LOGIN_FAIL_WINDOW_SECS_DEFAULT,
    )
    .max(1);
    let lockout_secs = parse_env_u64_with_default(
        AUTH_LOGIN_LOCKOUT_SECS_ENV_KEY,
        AUTH_LOGIN_LOCKOUT_SECS_DEFAULT,
    )
    .max(1);
    LoginRateLimitConfig {
        max_failures,
        window: Duration::from_secs(window_secs),
        lockout: Duration::from_secs(lockout_secs),
    }
}

#[derive(Debug, Default)]
struct LoginRateLimitEntry {
    failures: VecDeque<Instant>,
    locked_until: Option<Instant>,
}

#[derive(Debug, Default)]
struct LoginRateLimiter {
    entries: Mutex<HashMap<String, LoginRateLimitEntry>>,
}

impl LoginRateLimiter {
    fn check_locked(&self, key: &str, config: LoginRateLimitConfig) -> Option<Duration> {
        self.check_locked_at(key, config, Instant::now())
    }

    fn check_locked_at(
        &self,
        key: &str,
        config: LoginRateLimitConfig,
        now: Instant,
    ) -> Option<Duration> {
        let Ok(mut guard) = self.entries.lock() else {
            return None;
        };
        let entry = guard.entry(key.to_string()).or_default();
        Self::prune_entry(entry, config, now);
        if let Some(locked_until) = entry.locked_until {
            return Some(locked_until.saturating_duration_since(now));
        }
        if entry.failures.is_empty() {
            guard.remove(key);
        }
        None
    }

    fn record_failure(&self, key: &str, config: LoginRateLimitConfig) -> Option<Duration> {
        self.record_failure_at(key, config, Instant::now())
    }

    fn record_failure_at(
        &self,
        key: &str,
        config: LoginRateLimitConfig,
        now: Instant,
    ) -> Option<Duration> {
        let Ok(mut guard) = self.entries.lock() else {
            return None;
        };
        let entry = guard.entry(key.to_string()).or_default();
        Self::prune_entry(entry, config, now);
        if let Some(locked_until) = entry.locked_until {
            return Some(locked_until.saturating_duration_since(now));
        }

        entry.failures.push_back(now);
        if entry.failures.len() >= config.max_failures {
            entry.failures.clear();
            let locked_until = now + config.lockout;
            entry.locked_until = Some(locked_until);
            return Some(config.lockout);
        }
        None
    }

    fn reset(&self, key: &str) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.remove(key);
        }
    }

    fn prune_entry(entry: &mut LoginRateLimitEntry, config: LoginRateLimitConfig, now: Instant) {
        while let Some(front) = entry.failures.front() {
            if now.duration_since(*front) >= config.window {
                entry.failures.pop_front();
            } else {
                break;
            }
        }
        if let Some(locked_until) = entry.locked_until {
            if locked_until <= now {
                entry.locked_until = None;
            }
        }
    }
}

fn login_rate_limiter() -> &'static LoginRateLimiter {
    static LIMITER: OnceLock<LoginRateLimiter> = OnceLock::new();
    LIMITER.get_or_init(LoginRateLimiter::default)
}

fn login_rate_limit_key(req: &HttpRequest, username: &str) -> String {
    let normalized_username = {
        let trimmed = username.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            "<empty>".to_string()
        } else {
            trimmed
        }
    };
    let connection_info = req.connection_info();
    let client_ip = connection_info
        .realip_remote_addr()
        .unwrap_or("unknown")
        .to_string();
    format!("{normalized_username}|{client_ip}")
}

fn login_rate_limited_response(retry_after_secs: u64) -> HttpResponse {
    let retry_after = retry_after_secs.max(1);
    HttpResponse::TooManyRequests()
        .insert_header(("Retry-After", retry_after.to_string()))
        .json(
            ErrorResponse::new(
                crate::errors::ErrorCode::General,
                format!("登录失败次数过多，请在 {} 秒后重试", retry_after),
            )
            .with_details(json!({
                "error": "login_rate_limit_exceeded",
                "retry_after_seconds": retry_after
            })),
        )
}

/// HTTP header carrying the hex X25519 Noise static public key of the logging-in device.
pub const WIRE2_DEVICE_KEY_HEADER: &str = "X-Wire2-Device-Key";

/// Parse [`WIRE2_DEVICE_KEY_HEADER`]: absent → `Ok(None)`, malformed → `Err(())`.
fn parse_wire2_device_key(req: &HttpRequest) -> Result<Option<[u8; 32]>, ()> {
    let Some(value) = req.headers().get(WIRE2_DEVICE_KEY_HEADER) else {
        return Ok(None);
    };
    let text = value.to_str().map_err(|_| ())?.trim();
    let bytes = hex::decode(text).map_err(|_| ())?;
    let key: [u8; 32] = bytes.try_into().map_err(|_| ())?;
    Ok(Some(key))
}

/// POST /api/v1/auth/login
#[post("/api/v1/auth/login")]
pub async fn login(
    req: HttpRequest,
    auth_service: web::Data<Arc<AuthService>>,
    user_service: web::Data<Arc<UserService>>,
    tenant_service: web::Data<Arc<TenantService>>,
    enforcer: web::Data<std::sync::Arc<RwLock<casbin::Enforcer>>>,
    i18n: web::Data<I18n>,
    body: web::Json<LoginRequest>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let rate_limit_config = auth_login_rate_limit_config();
    let rate_limit_key = login_rate_limit_key(&req, &body.username);
    if let Some(remaining) = login_rate_limiter().check_locked(&rate_limit_key, rate_limit_config) {
        return login_rate_limited_response(remaining.as_secs());
    }

    // 提取客户端 IP 和 User-Agent
    let client_ip = req
        .connection_info()
        .realip_remote_addr()
        .map(|s| s.to_string());
    let user_agent = req
        .headers()
        .get("User-Agent")
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    // 提取平台号 (从请求头或查询参数)
    let platform_id = req
        .headers()
        .get("X-Platform-Id")
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    // wire2 device binding: a client that will open a wire2 channel names its Noise static public key so the
    // token's device id is derived from it (wire2-spec §11)
    let device_key = match parse_wire2_device_key(&req) {
        Ok(key) => key,
        Err(()) => {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "code": "INVALID_PARAMS",
                "message": "X-Wire2-Device-Key must be 64 hex characters",
            }))
        }
    };

    match auth_service
        .login_with_device_key(
            &body,
            device_key,
            client_ip.as_deref(),
            user_agent.as_deref(),
            platform_id.as_deref(),
        )
        .await
    {
        Ok(mut response) => {
            login_rate_limiter().reset(&rate_limit_key);
            // 获取租户 domain 以查询角色
            if let Ok(tenant) = tenant_service.get_tenant(response.user.tenant_id).await {
                let mut enforcer_guard = enforcer.write().await;
                if let Ok(user_info) = user_service
                    .get_info_with_roles(response.user.id, &tenant.domain, &mut *enforcer_guard)
                    .await
                {
                    response.user = user_info;
                }
            }

            let msg = i18n.success(&locale, "login");
            HttpResponse::Ok().json(SuccessResponse::with_data(msg, response))
        }
        Err(code) => {
            if code == crate::errors::ErrorCode::AuthFailed {
                if let Some(remaining) =
                    login_rate_limiter().record_failure(&rate_limit_key, rate_limit_config)
                {
                    return login_rate_limited_response(remaining.as_secs());
                }
            }
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// POST /api/v1/auth/register
#[post("/api/v1/auth/register")]
pub async fn register(
    req: HttpRequest,
    user_service: web::Data<Arc<UserService>>,
    i18n: web::Data<I18n>,
    body: web::Json<RegisterRequest>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 使用默认租户 (实际应从请求或配置获取)
    let default_tenant_id =
        Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap_or_else(|_| Uuid::new_v4());

    match user_service.register(default_tenant_id, &body).await {
        Ok(user_info) => {
            let msg = i18n.success(&locale, "register");
            HttpResponse::Created().json(SuccessResponse::with_data(msg, user_info))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// POST /api/v1/auth/refresh
#[post("/api/v1/auth/refresh")]
pub async fn refresh_token(
    req: HttpRequest,
    auth_service: web::Data<Arc<AuthService>>,
    i18n: web::Data<I18n>,
    body: web::Json<RefreshTokenRequest>,
) -> HttpResponse {
    let locale = get_locale(&req);

    match auth_service.refresh_token(&body.refresh_token).await {
        Ok(response) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// POST /api/v1/auth/logout
#[post("/api/v1/auth/logout")]
pub async fn logout(
    req: HttpRequest,
    auth_service: web::Data<Arc<AuthService>>,
    i18n: web::Data<I18n>,
    session: crate::middleware::AuthenticatedSession,
) -> HttpResponse {
    let locale = get_locale(&req);
    let scope = match auth_session_scope_from_authenticated_session(&session) {
        Ok(scope) => scope,
        Err(code) => {
            let message = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, message).to_response(code.http_status());
        }
    };
    match auth_service.logout_current_session(&scope).await {
        Ok(_) => {
            HttpResponse::Ok().json(SuccessResponse::<()>::ok(i18n.success(&locale, "logout")))
        }
        Err(code) => {
            let message = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, message).to_response(code.http_status())
        }
    }
}

/// Convert only middleware-verified identity into the exact durable logout scope.
fn auth_session_scope_from_authenticated_session(
    session: &crate::middleware::AuthenticatedSession,
) -> Result<AuthSessionScope, crate::errors::ErrorCode> {
    let scope = AuthSessionScope {
        tenant_id: session.tenant_id,
        app_id: session.app_id,
        user_id: session.user_id,
        device_id: session.device_id,
        protocol_session_id: session.protocol_session_id,
        auth_session_id: session.auth_session_id,
    };
    scope
        .validate()
        .map(|()| scope)
        .map_err(|_| crate::errors::ErrorCode::TokenInvalid)
}

/// GET /api/v1/auth/codes - 获取用户权限码 (对应前端 getAccessCodesApi)
#[actix_web::get("/api/v1/auth/codes")]
pub async fn get_access_codes(
    req: HttpRequest,
    user_service: web::Data<Arc<UserService>>,
    tenant_service: web::Data<Arc<TenantService>>,
    i18n: web::Data<I18n>,
    enforcer: web::Data<std::sync::Arc<RwLock<casbin::Enforcer>>>,
    user: crate::middleware::AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 获取租户 domain
    let tenant_domain = match tenant_service.get_tenant(user.tenant_id).await {
        Ok(tenant) => tenant.domain,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    // 获取 enforcer 写锁（隐式权限查询需要可变引用）
    let mut enforcer_guard = enforcer.write().await;

    match user_service
        .get_access_codes(user.user_id, &tenant_domain, &mut *enforcer_guard)
        .await
    {
        Ok(codes) => {
            // 前端期望直接返回 string[] 数组
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                codes.codes,
            ))
        }
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
    }
}

/// 配置认证路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(login)
        .service(register)
        .service(refresh_token)
        .service(logout)
        .service(get_access_codes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{
        dev::Service,
        http::StatusCode,
        test::{call_service, init_service, TestRequest},
        App, HttpMessage,
    };

    fn test_i18n() -> web::Data<I18n> {
        let locales_dir = format!("{}/locales", env!("CARGO_MANIFEST_DIR"));
        web::Data::new(I18n::new(&locales_dir).expect("test i18n should load"))
    }

    #[test]
    fn should_map_authenticated_session_to_exact_auth_scope_when_all_fields_are_valid() {
        let session = crate::middleware::AuthenticatedSession {
            user_id: 42,
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };

        let scope = auth_session_scope_from_authenticated_session(&session)
            .expect("complete middleware session must map to durable auth scope");

        assert_eq!(scope.tenant_id, session.tenant_id);
        assert_eq!(scope.app_id, session.app_id);
        assert_eq!(scope.user_id, session.user_id);
        assert_eq!(scope.device_id, session.device_id);
        assert_eq!(scope.protocol_session_id, session.protocol_session_id);
        assert_eq!(scope.auth_session_id, session.auth_session_id);
    }

    #[test]
    fn should_reject_authenticated_session_with_non_positive_scope_fields() {
        let session = crate::middleware::AuthenticatedSession {
            user_id: 42,
            tenant_id: Uuid::new_v4(),
            app_id: 0,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };

        assert!(auth_session_scope_from_authenticated_session(&session).is_err());
    }

    #[actix_rt::test]
    async fn logout_returns_503_without_mutating_when_durable_dependencies_are_absent() {
        let session = crate::middleware::AuthenticatedSession {
            user_id: 42,
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let middleware_session = session.clone();
        let app = init_service(
            App::new()
                .app_data(web::Data::new(Arc::new(AuthService::new())))
                .app_data(test_i18n())
                .wrap_fn(move |req, srv| {
                    req.extensions_mut().insert(middleware_session.clone());
                    srv.call(req)
                })
                .configure(configure),
        )
        .await;
        let response = call_service(
            &app,
            TestRequest::post().uri("/api/v1/auth/logout").to_request(),
        )
        .await;

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[actix_rt::test]
    async fn should_reject_invalid_middleware_scope_before_fail_closed_logout_response() {
        let invalid_session = crate::middleware::AuthenticatedSession {
            user_id: 42,
            tenant_id: Uuid::new_v4(),
            app_id: 0,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        let app = init_service(
            App::new()
                .app_data(web::Data::new(Arc::new(AuthService::new())))
                .app_data(test_i18n())
                .wrap_fn(move |req, srv| {
                    req.extensions_mut().insert(invalid_session.clone());
                    srv.call(req)
                })
                .configure(configure),
        )
        .await;

        let response = call_service(
            &app,
            TestRequest::post().uri("/api/v1/auth/logout").to_request(),
        )
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    /// Stage-B RED contract for PostgreSQL. The pool is held only after the
    /// production middleware establishes the authenticated scope, so a future
    /// 503 represents the public Outbox transaction rather than token lookup.
    #[cfg(feature = "diesel-backend")]
    #[actix_rt::test]
    async fn should_return_503_without_revoking_when_authenticated_postgres_public_logout_outbox_fails(
    ) {
        use crate::db::DbConnection;
        use crate::middleware::{AuthMiddleware, AuthenticatedSession};
        use crate::repository::{
            diesel_impl::DieselAuthRefreshSessionRepository, AuthRefreshSessionRepository,
            AuthSessionOutboxRepository, AuthSessionScope, NewAuthRefreshSessionEntity,
        };
        use chrono::{Duration as ChronoDuration, Utc};
        use diesel::{
            connection::SimpleConnection,
            r2d2::{ConnectionManager, Pool},
        };

        let database_url = match std::env::var("DATABASE_URL") {
            Ok(value) => value,
            Err(_)
                if std::env::var("AUTH_SESSION_PUBLIC_LOGOUT_POSTGRES_OUTBOX_RED_REQUIRED")
                    .as_deref()
                    == Ok("1") =>
            {
                panic!("DATABASE_URL is required for PostgreSQL public Logout Outbox RED")
            }
            Err(_) => return,
        };
        let pool = Pool::builder()
            .max_size(1)
            .connection_timeout(Duration::from_secs(1))
            .build(ConnectionManager::<DbConnection>::new(database_url))
            .expect("create bounded native PostgreSQL session pool");
        {
            let mut connection = pool.get().expect("get PostgreSQL migration connection");
            connection
                .batch_execute(include_str!(
                    "../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"
                ))
                .expect("apply PostgreSQL refresh-session migration");
            connection
                .batch_execute(include_str!(
                    "../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"
                ))
                .expect("apply PostgreSQL auth-session Outbox migration");
        }
        let repository = Arc::new(DieselAuthRefreshSessionRepository::new(pool.clone()));
        let auth_service = Arc::new(
            AuthService::new()
                .with_refresh_session_repository(repository.clone())
                .with_auth_session_outbox_repository(repository.clone()),
        );
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7_304,
            user_id: 44,
            device_id: 8_003,
            protocol_session_id: 9_003,
            auth_session_id: Uuid::new_v4(),
        };
        repository
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: format!(
                    "p1-2-public-logout-postgres-outbox-{}",
                    scope.auth_session_id
                ),
                token_prefix: "p1-2-pg-logout-outbox".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + ChronoDuration::days(1),
            })
            .await
            .expect("seed native PostgreSQL authorization session");
        let access_token = auth_service
            .generate_access_token(&scope)
            .expect("generate server-signed access token");
        let server_auth_service = Arc::clone(&auth_service);
        let outbox_failure_pool = pool.clone();
        let srv = actix_test::start(move || {
            let request_pool = outbox_failure_pool.clone();
            App::new()
                .app_data(web::Data::new(Arc::clone(&server_auth_service)))
                .app_data(test_i18n())
                .wrap_fn(move |req, srv| {
                    assert!(
                        req.extensions().get::<AuthenticatedSession>().is_some(),
                        "native PostgreSQL Outbox failure must be injected after production authentication"
                    );
                    let held_connection = request_pool
                        .get()
                        .expect("hold the only native PostgreSQL connection after authentication");
                    let response = srv.call(req);
                    async move {
                        let response = response.await?;
                        drop(held_connection);
                        Ok(response)
                    }
                })
                .wrap(AuthMiddleware::new(Arc::clone(&server_auth_service)))
                .configure(configure)
        });
        let mut response = awc::Client::default()
            .post(srv.url("/api/v1/auth/logout"))
            .insert_header(("Authorization", format!("Bearer {access_token}")))
            .send()
            .await
            .expect("authenticated public logout should respond during PostgreSQL Outbox outage");
        let status = response.status();
        let _body = response
            .body()
            .await
            .expect("PostgreSQL Outbox failure response body should be readable");

        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "public logout must map a post-auth native PostgreSQL Outbox failure to HTTP 503"
        );
        assert!(
            repository
                .validate_active(&scope)
                .await
                .expect("read target PostgreSQL session after native Outbox failure"),
            "a failed public logout PostgreSQL Outbox transaction must not revoke the target session"
        );
        assert!(
            repository
                .list_by_authorization_session(scope.app_id, scope.auth_session_id)
                .await
                .expect("read target PostgreSQL Outbox after native failure")
                .is_empty(),
            "a failed public logout PostgreSQL Outbox transaction must not persist partial intents"
        );
        assert!(
            auth_service
                .validate_active_access_token(&access_token)
                .await
                .is_ok(),
            "a failed public logout PostgreSQL Outbox transaction must retain target access"
        );

        drop(srv);
        drop(auth_service);
        drop(repository);
    }

    /// Stage-B RED contract for the PostgreSQL public success entry. This test
    /// is intentionally written before the route is opened so a `501` remains
    /// an attributable failure rather than being mistaken for missing setup.
    #[cfg(feature = "diesel-backend")]
    #[actix_rt::test]
    async fn should_revoke_authenticated_postgres_session_and_persist_outbox_when_public_logout_succeeds(
    ) {
        use crate::middleware::AuthMiddleware;
        use crate::repository::{
            diesel_impl::DieselAuthRefreshSessionRepository, AuthRefreshSessionRepository,
            AuthSessionOutboxRepository, AuthSessionScope, NewAuthRefreshSessionEntity,
        };
        use chrono::{Duration as ChronoDuration, Utc};
        use diesel::{
            connection::SimpleConnection,
            r2d2::{ConnectionManager, Pool},
        };

        let database_url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL is required for PostgreSQL public Logout success RED");
        let pool = Pool::builder()
            .max_size(4)
            .build(ConnectionManager::<crate::db::DbConnection>::new(
                database_url,
            ))
            .expect("create native PostgreSQL session pool");
        {
            let mut connection = pool.get().expect("get PostgreSQL migration connection");
            connection
                .batch_execute(include_str!(
                    "../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"
                ))
                .expect("apply PostgreSQL refresh-session migration");
            connection
                .batch_execute(include_str!(
                    "../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"
                ))
                .expect("apply PostgreSQL auth-session Outbox migration");
        }
        let repository = Arc::new(DieselAuthRefreshSessionRepository::new(pool));
        let auth_service = Arc::new(
            AuthService::new()
                .with_refresh_session_repository(repository.clone())
                .with_auth_session_outbox_repository(repository.clone()),
        );
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7_306,
            user_id: 46,
            device_id: 8_005,
            protocol_session_id: 9_005,
            auth_session_id: Uuid::new_v4(),
        };
        repository
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: format!(
                    "p1-2-public-logout-postgres-success-{}",
                    scope.auth_session_id
                ),
                token_prefix: "p1-2-pg-logout-success".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + ChronoDuration::days(1),
            })
            .await
            .expect("seed native PostgreSQL authorization session");
        let access_token = auth_service
            .generate_access_token(&scope)
            .expect("generate server-signed access token");
        let server_auth_service = Arc::clone(&auth_service);
        let srv = actix_test::start(move || {
            App::new()
                .app_data(web::Data::new(Arc::clone(&server_auth_service)))
                .app_data(test_i18n())
                .wrap(AuthMiddleware::new(Arc::clone(&server_auth_service)))
                .configure(configure)
        });
        let mut response = awc::Client::default()
            .post(srv.url("/api/v1/auth/logout"))
            .insert_header(("Authorization", format!("Bearer {access_token}")))
            .send()
            .await
            .expect("production PostgreSQL logout route should respond");
        let status = response.status();
        let _body = response
            .body()
            .await
            .expect("production PostgreSQL logout response body should be readable");

        assert_eq!(status, StatusCode::OK);
        assert!(!repository
            .validate_active(&scope)
            .await
            .expect("read PostgreSQL session after public logout"));
        assert_eq!(
            repository
                .list_by_authorization_session(scope.app_id, scope.auth_session_id)
                .await
                .expect("read PostgreSQL Outbox after public logout")
                .len(),
            2
        );
        drop(srv);
        drop(auth_service);
        drop(repository);
    }

    #[test]
    fn login_rate_limiter_locks_after_threshold() {
        let limiter = LoginRateLimiter::default();
        let config = LoginRateLimitConfig {
            max_failures: 3,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(120),
        };
        let key = "user@ip";
        let base = Instant::now();

        assert!(limiter.record_failure_at(key, config, base).is_none());
        assert!(limiter
            .record_failure_at(key, config, base + Duration::from_secs(1))
            .is_none());
        let remaining = limiter
            .record_failure_at(key, config, base + Duration::from_secs(2))
            .expect("should lock on threshold");
        assert!(remaining.as_secs() >= 119);
        assert!(limiter
            .check_locked_at(key, config, base + Duration::from_secs(3))
            .is_some());
    }

    #[test]
    fn login_rate_limiter_unlocks_after_lockout_window() {
        let limiter = LoginRateLimiter::default();
        let config = LoginRateLimitConfig {
            max_failures: 2,
            window: Duration::from_secs(30),
            lockout: Duration::from_secs(10),
        };
        let key = "user@ip";
        let base = Instant::now();

        assert!(limiter.record_failure_at(key, config, base).is_none());
        assert!(limiter
            .record_failure_at(key, config, base + Duration::from_secs(1))
            .is_some());
        assert!(limiter
            .check_locked_at(key, config, base + Duration::from_secs(5))
            .is_some());
        assert!(limiter
            .check_locked_at(key, config, base + Duration::from_secs(12))
            .is_none());
    }

    #[test]
    fn login_rate_limiter_reset_clears_failures() {
        let limiter = LoginRateLimiter::default();
        let config = LoginRateLimitConfig {
            max_failures: 2,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(30),
        };
        let key = "user@ip";
        let base = Instant::now();

        assert!(limiter.record_failure_at(key, config, base).is_none());
        limiter.reset(key);
        assert!(limiter
            .record_failure_at(key, config, base + Duration::from_secs(1))
            .is_none());
    }

    #[test]
    fn wire2_device_key_header_is_optional_and_strict() {
        use actix_web::test::TestRequest;
        assert_eq!(
            parse_wire2_device_key(&TestRequest::default().to_http_request()),
            Ok(None)
        );
        let key = [7u8; 32];
        let ok = TestRequest::default()
            .insert_header((WIRE2_DEVICE_KEY_HEADER, hex::encode(key)))
            .to_http_request();
        assert_eq!(parse_wire2_device_key(&ok), Ok(Some(key)));
        for bad in ["zz", "0102", &hex::encode([1u8; 33])] {
            let req = TestRequest::default()
                .insert_header((WIRE2_DEVICE_KEY_HEADER, bad))
                .to_http_request();
            assert_eq!(parse_wire2_device_key(&req), Err(()), "{bad}");
        }
    }

    #[cfg(feature = "im")]
    #[test]
    fn device_key_login_context_derives_the_wire2_device_id() {
        let key = [9u8; 32];
        let context =
            crate::services::auth::AuthLoginContext::for_device_static_key(1, &key).unwrap();
        assert_eq!(
            context.device_id,
            im_protocol::wire2::device_id_for_static_key(&key)
        );
        assert!(context.protocol_session_id > 0);
        assert!(crate::services::auth::AuthLoginContext::for_device_static_key(0, &key).is_err());
    }
}
