#![allow(dead_code)]

//! 认证中间件 (迁移自 gf-vben middleware.AuthAfterFunc)

use actix_web::{
    body::EitherBody,
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    http::header::{self, AUTHORIZATION},
    Error, FromRequest, HttpMessage, HttpRequest, HttpResponse, ResponseError,
};
use futures_util::future::{ok, LocalBoxFuture, Ready};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use crate::errors::JsonApiError;
use crate::middleware::tenant::SYSTEM_ADMIN_TENANT_ID;
use crate::services::AuthService;

const DEFAULT_CRON_AUTH_USER_ID: &str = "192";

fn env_non_empty_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn cron_auth_token() -> Option<String> {
    env_non_empty_value("CRON_AUTH_TOKEN")
}

fn cron_auth_user_id() -> i64 {
    env_non_empty_value("CRON_AUTH_USER_ID")
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or_else(|| {
            DEFAULT_CRON_AUTH_USER_ID
                .parse::<i64>()
                .expect("valid default cron auth user id")
        })
}

fn system_admin_tenant_id() -> Uuid {
    Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid system admin tenant id")
}

/// Preserve CORS visibility for errors returned before the inner service runs.
///
/// The global CORS transform cannot decorate a response that authentication
/// short-circuits, so only a configured origin may be echoed here.
fn add_early_response_cors_headers(req: &ServiceRequest, response: &mut HttpResponse) {
    let Some(origin) = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return;
    };

    let allowed_origins = std::env::var("CORS_ALLOWED_ORIGINS")
        .unwrap_or_else(|_| "http://localhost:5555,http://127.0.0.1:5555".to_string());
    let origin_is_allowed = allowed_origins
        .split(',')
        .map(str::trim)
        .any(|allowed| allowed == origin);
    if !origin_is_allowed {
        return;
    }

    let Ok(origin) = header::HeaderValue::from_str(origin) else {
        return;
    };
    response
        .headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    if std::env::var("CORS_SUPPORTS_CREDENTIALS")
        .unwrap_or_else(|_| "true".to_string())
        .parse::<bool>()
        .unwrap_or(true)
    {
        response.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            header::HeaderValue::from_static("true"),
        );
    }
}

/// 已认证用户信息
#[derive(Debug, Clone)]
pub struct AuthenticatedUser {
    pub user_id: i64,
    pub tenant_id: Uuid,
}

/// Full, server-verified authorization session identity for HTTP handlers that
/// need device or session-aware behavior. ApiMethodId is intentionally absent:
/// it is a fixed wire routing discriminator, not persisted auth state.
#[derive(Debug, Clone)]
pub struct AuthenticatedSession {
    pub user_id: i64,
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: Uuid,
}

impl FromRequest for AuthenticatedUser {
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        let req = req.clone();

        Box::pin(async move {
            // 从请求扩展中获取已认证用户
            req.extensions()
                .get::<AuthenticatedUser>()
                .cloned()
                .ok_or_else(|| JsonApiError::unauthorized("Authentication required").into())
        })
    }
}

impl FromRequest for AuthenticatedSession {
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        let req = req.clone();
        Box::pin(async move {
            req.extensions()
                .get::<AuthenticatedSession>()
                .cloned()
                .ok_or_else(|| {
                    JsonApiError::unauthorized("Active authorization session required").into()
                })
        })
    }
}

/// 认证中间件
pub struct AuthMiddleware {
    auth_service: Arc<AuthService>,
}

impl AuthMiddleware {
    /// Use the application-owned AuthService so HTTP observes the same durable
    /// session revocations as WebSocket and RPC authentication.
    pub fn new(auth_service: Arc<AuthService>) -> Self {
        Self { auth_service }
    }
}

impl<S, B> Transform<S, ServiceRequest> for AuthMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = AuthMiddlewareService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(AuthMiddlewareService {
            service: Rc::new(service),
            auth_service: Arc::clone(&self.auth_service),
        })
    }
}

pub struct AuthMiddlewareService<S> {
    service: Rc<S>,
    auth_service: Arc<AuthService>,
}

impl<S, B> Service<ServiceRequest> for AuthMiddlewareService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        // 从 Authorization header 提取 Bearer token
        let auth_header = req
            .headers()
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let token = auth_header.and_then(|h| {
            if h.starts_with("Bearer ") {
                Some(h[7..].to_string())
            } else {
                None
            }
        });

        let auth_service = Arc::clone(&self.auth_service);
        let service = Rc::clone(&self.service);

        Box::pin(async move {
            if let Some(token) = token {
                if cron_auth_token().as_deref() == Some(token.as_str()) {
                    req.extensions_mut().insert(AuthenticatedUser {
                        user_id: cron_auth_user_id(),
                        tenant_id: system_admin_tenant_id(),
                    });
                } else {
                    match auth_service.validate_active_access_token(&token).await {
                        Ok(claims) => {
                            let principal = (|| {
                                Ok::<AuthenticatedSession, ()>(AuthenticatedSession {
                                    user_id: claims.sub.parse().map_err(|_| ())?,
                                    tenant_id: Uuid::parse_str(&claims.tenant_id)
                                        .map_err(|_| ())?,
                                    app_id: claims.app_id,
                                    device_id: claims.device_id,
                                    protocol_session_id: claims.protocol_session_id,
                                    auth_session_id: Uuid::parse_str(&claims.auth_session_id)
                                        .map_err(|_| ())?,
                                })
                            })();
                            if let Ok(principal) = principal {
                                req.extensions_mut().insert(AuthenticatedUser {
                                    user_id: principal.user_id,
                                    tenant_id: principal.tenant_id,
                                });
                                req.extensions_mut().insert(principal);
                            }
                        }
                        Err(crate::errors::ErrorCode::ServiceUnavailable) => {
                            let mut response = JsonApiError::service_unavailable(
                                "Authorization session service unavailable",
                            )
                            .error_response();
                            add_early_response_cors_headers(&req, &mut response);
                            return Ok(req.into_response(response).map_into_right_body());
                        }
                        Err(_) => {}
                    }
                }
            }

            Ok(service.call(req).await?.map_into_left_body())
        })
    }
}

/// 获取 Bearer Token (用于手动提取)
pub fn extract_bearer_token(req: &HttpRequest) -> Option<String> {
    req.headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| {
            if h.starts_with("Bearer ") {
                Some(h[7..].to_string())
            } else {
                None
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{
        http::StatusCode,
        test,
        web::{self, Data},
        App, HttpMessage, HttpResponse,
    };
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(feature = "diesel-backend")]
    use diesel::connection::SimpleConnection;
    #[cfg(feature = "diesel-backend")]
    use diesel::r2d2::{ConnectionManager, Pool};
    #[cfg(feature = "diesel-backend")]
    use std::env;
    #[cfg(feature = "diesel-backend")]
    use std::time::Duration;

    use crate::repository::{
        AuthRefreshSessionEntity, AuthRefreshSessionFilter, AuthRefreshSessionRepository,
        AuthSessionScope, NewAuthRefreshSessionEntity, PagedResult, Pagination, RepositoryError,
    };

    struct UnavailableSessionRepository;

    #[async_trait]
    impl AuthRefreshSessionRepository for UnavailableSessionRepository {
        async fn upsert(
            &self,
            _session: NewAuthRefreshSessionEntity,
        ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn touch(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn revoke_by_hash(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn revoke_for_user(&self, _user_id: i64) -> Result<usize, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn find_active_by_scope(
            &self,
            _scope: &AuthSessionScope,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn validate_active(
            &self,
            _scope: &AuthSessionScope,
        ) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn revoke_current_session(
            &self,
            _scope: &AuthSessionScope,
            _reason: &str,
        ) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn get_by_token_prefix(
            &self,
            _token_prefix: &str,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }

        async fn list(
            &self,
            _filter: AuthRefreshSessionFilter,
            _pagination: Pagination,
        ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "test session repository unavailable".to_string(),
            ))
        }
    }

    #[actix_rt::test]
    async fn authenticated_session_extractor_requires_server_verified_extension() {
        let request = test::TestRequest::default().to_http_request();
        let mut payload = actix_web::dev::Payload::None;
        assert!(AuthenticatedSession::from_request(&request, &mut payload)
            .await
            .is_err());

        let expected = AuthenticatedSession {
            user_id: 42,
            tenant_id: Uuid::new_v4(),
            app_id: 7,
            device_id: 8,
            protocol_session_id: 9,
            auth_session_id: Uuid::new_v4(),
        };
        request.extensions_mut().insert(expected.clone());

        let extracted = AuthenticatedSession::from_request(&request, &mut payload)
            .await
            .expect("server middleware session extension should be extractable");
        assert_eq!(extracted.user_id, expected.user_id);
        assert_eq!(extracted.tenant_id, expected.tenant_id);
        assert_eq!(extracted.app_id, expected.app_id);
        assert_eq!(extracted.device_id, expected.device_id);
        assert_eq!(extracted.protocol_session_id, expected.protocol_session_id);
        assert_eq!(extracted.auth_session_id, expected.auth_session_id);
    }

    #[actix_rt::test]
    async fn unavailable_authorization_session_store_returns_http_503_without_calling_handler() {
        let auth_service = Arc::new(
            AuthService::new()
                .with_refresh_session_repository(Arc::new(UnavailableSessionRepository)),
        );
        let access_token = auth_service
            .generate_access_token(&AuthSessionScope {
                tenant_id: Uuid::new_v4(),
                app_id: 7,
                user_id: 42,
                device_id: 8,
                protocol_session_id: 9,
                auth_session_id: Uuid::new_v4(),
            })
            .expect("valid scoped access token");
        let handler_calls = Arc::new(AtomicUsize::new(0));
        let app = test::init_service(
            App::new()
                .app_data(Data::new(Arc::clone(&handler_calls)))
                .wrap(AuthMiddleware::new(auth_service))
                .route(
                    "/protected",
                    web::get().to(|calls: Data<Arc<AtomicUsize>>| async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        HttpResponse::Ok().finish()
                    }),
                ),
        )
        .await;

        let response = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/protected")
                .insert_header((AUTHORIZATION, format!("Bearer {access_token}")))
                .to_request(),
        )
        .await;

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(handler_calls.load(Ordering::SeqCst), 0);
        let body = test::read_body(response).await;
        let body = std::str::from_utf8(&body).expect("JSON error response is UTF-8");
        assert!(body.contains("service.unavailable"));
        assert!(body.contains("Authorization session service unavailable"));
    }

    /// HTTP clients must see an explicit dependency failure before the logout
    /// handler can return its fail-closed `501` placeholder response.
    #[actix_rt::test]
    async fn unavailable_authorization_session_store_returns_503_from_real_logout_http_route() {
        let auth_service = Arc::new(
            AuthService::new()
                .with_refresh_session_repository(Arc::new(UnavailableSessionRepository)),
        );
        let access_token = auth_service
            .generate_access_token(&AuthSessionScope {
                tenant_id: Uuid::new_v4(),
                app_id: 7,
                user_id: 42,
                device_id: 8,
                protocol_session_id: 9,
                auth_session_id: Uuid::new_v4(),
            })
            .expect("valid scoped access token");
        let srv = actix_test::start(move || {
            App::new()
                .wrap(AuthMiddleware::new(Arc::clone(&auth_service)))
                .configure(crate::api::auth::configure)
        });

        let mut response = awc::Client::default()
            .post(srv.url("/api/v1/auth/logout"))
            .insert_header((AUTHORIZATION, format!("Bearer {access_token}")))
            .send()
            .await
            .expect("real HTTP request should receive a response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = response
            .body()
            .await
            .expect("503 response body should be readable");
        let body = std::str::from_utf8(&body).expect("JSON error response is UTF-8");
        assert!(body.contains("service.unavailable"));
        assert!(body.contains("Authorization session service unavailable"));
        assert!(
            !body.contains("auth.LoggedOut"),
            "dependency failure must never produce a logout-success payload"
        );
    }

    #[actix_rt::test]
    async fn unavailable_logout_session_store_keeps_cors_headers_for_allowed_browser_origin() {
        let previous_origins = std::env::var("CORS_ALLOWED_ORIGINS").ok();
        let previous_credentials = std::env::var("CORS_SUPPORTS_CREDENTIALS").ok();
        std::env::set_var("CORS_ALLOWED_ORIGINS", "http://127.0.0.1:18455");
        std::env::set_var("CORS_SUPPORTS_CREDENTIALS", "true");

        let auth_service = Arc::new(
            AuthService::new()
                .with_refresh_session_repository(Arc::new(UnavailableSessionRepository)),
        );
        let access_token = auth_service
            .generate_access_token(&AuthSessionScope {
                tenant_id: Uuid::new_v4(),
                app_id: 7,
                user_id: 42,
                device_id: 8,
                protocol_session_id: 9,
                auth_session_id: Uuid::new_v4(),
            })
            .expect("valid scoped access token");
        let srv = actix_test::start(move || {
            App::new()
                .wrap(AuthMiddleware::new(Arc::clone(&auth_service)))
                .configure(crate::api::auth::configure)
        });

        let response = awc::Client::default()
            .post(srv.url("/api/v1/auth/logout"))
            .insert_header(("Origin", "http://127.0.0.1:18455"))
            .insert_header((AUTHORIZATION, format!("Bearer {access_token}")))
            .send()
            .await
            .expect("real HTTP request should receive a response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response
                .headers()
                .get("access-control-allow-origin")
                .and_then(|value| value.to_str().ok()),
            Some("http://127.0.0.1:18455")
        );

        match previous_origins {
            Some(value) => std::env::set_var("CORS_ALLOWED_ORIGINS", value),
            None => std::env::remove_var("CORS_ALLOWED_ORIGINS"),
        }
        match previous_credentials {
            Some(value) => std::env::set_var("CORS_SUPPORTS_CREDENTIALS", value),
            None => std::env::remove_var("CORS_SUPPORTS_CREDENTIALS"),
        }
    }

    /// A Docker-backed native PostgreSQL pool outage must fail closed at the
    /// actual HTTP route instead of falling through to the logout handler.
    #[cfg(feature = "diesel-backend")]
    #[actix_rt::test]
    async fn native_postgres_session_pool_exhaustion_returns_503_from_real_logout_http_route() {
        use crate::db::DbConnection;
        use crate::repository::diesel_impl::DieselAuthRefreshSessionRepository;
        use crate::repository::NewAuthRefreshSessionEntity;
        use chrono::{Duration as ChronoDuration, Utc};

        let database_url = match env::var("DATABASE_URL") {
            Ok(value) => value,
            Err(_) if env::var("AUTH_SESSION_HTTP_503_POSTGRES_REQUIRED").as_deref() == Ok("1") => {
                panic!("DATABASE_URL is required for PostgreSQL HTTP 503 contract")
            }
            Err(_) => return,
        };
        let pool = Pool::builder()
            .max_size(1)
            // PostgreSQL needs more than the old 50 ms budget for its initial
            // Docker TCP connection, while a held connection must still fail the
            // HTTP request before awc's five-second client timeout.
            .connection_timeout(Duration::from_secs(1))
            .build(ConnectionManager::<DbConnection>::new(database_url))
            .expect("create native PostgreSQL session pool");
        {
            let mut connection = pool.get().expect("get PostgreSQL migration connection");
            connection
                .batch_execute(include_str!(
                    "../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"
                ))
                .expect("apply PostgreSQL refresh-session migration");
        }
        let repository = Arc::new(DieselAuthRefreshSessionRepository::new(pool.clone()));
        let auth_service =
            Arc::new(AuthService::new().with_refresh_session_repository(repository.clone()));
        let scope = AuthSessionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7_503,
            user_id: 42,
            device_id: 8,
            protocol_session_id: 9,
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
                token_hash: format!("native-postgres-http-503-{}", Uuid::new_v4().simple()),
                token_prefix: "native-postgres-http-503".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + ChronoDuration::days(1),
            })
            .await
            .expect("seed native PostgreSQL authorization session");
        let access_token = auth_service
            .generate_access_token(&scope)
            .expect("valid scoped access token");
        let held_connection = pool.get().expect("hold native PostgreSQL connection");
        let srv = actix_test::start(move || {
            App::new()
                .wrap(AuthMiddleware::new(Arc::clone(&auth_service)))
                .configure(crate::api::auth::configure)
        });

        let mut response = awc::Client::default()
            .post(srv.url("/api/v1/auth/logout"))
            .insert_header((AUTHORIZATION, format!("Bearer {access_token}")))
            .send()
            .await
            .expect("real HTTP request should receive a response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = response
            .body()
            .await
            .expect("503 response body should be readable");
        let body = std::str::from_utf8(&body).expect("JSON error response is UTF-8");
        assert!(body.contains("service.unavailable"));
        assert!(!body.contains("auth.LoggedOut"));
        drop(held_connection);
    }
}
