//! f2 task 5.9: console chain order — Auth (aud by prefix) → TenantIsolation → Casbin (obj =
//! mounted method id, dom = tenant UUID or `*`) → handler.

#[path = "support/console_doubles.rs"]
mod console_doubles;

use actix_web::{test as atest, web, App, HttpMessage, HttpRequest};
use chrono::{DateTime, Utc};
use console_doubles::{RecordingChecker, SYSTEM, TENANT};
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::{AdminTenantsList, MethodSpec, Surface, TenantSettingsUpdate};
use mp_server::config::AppConfig;
use mp_server::errors::{ErrorCode, JsonApiError};
use mp_server::middleware::i18n::I18nMiddleware;
use mp_server::middleware::RequestIdMiddleware;
use mp_server::roles::Surface as RoleSurface;
use mp_server::services::auth::console::{
    AccountKind, Audience, ConsoleIdentity, ConsoleJwt, ConsoleSessionAccess,
};
use mp_server::surfaces::console::{ConsoleAuth, ConsoleSessionLookup, JwtConsoleTokens};
use mp_server::surfaces::{self, console::Guarded};
use mp_server::worker::Clock;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use uuid::Uuid;

/// A signed developer JWT authenticates on Dev; the Tenant surface rejects it before the session lookup.
#[actix_web::test]
async fn should_reject_dev_token_on_tenant_surface() {
    let directory = tempfile::tempdir().unwrap();
    let secrets = ["d".repeat(32), "t".repeat(32), "o".repeat(32)];
    let env = [
        ("JWT_SECRET_DEV".into(), secrets[0].clone()),
        ("JWT_SECRET_TENANT".into(), secrets[1].clone()),
        ("JWT_SECRET_OPS".into(), secrets[2].clone()),
    ]
    .into();
    let config = AppConfig::load_from(directory.path(), &env).unwrap();
    let now = Arc::new(TestTime(AtomicI64::new(1_900_000_000)));
    let jwt = ConsoleJwt::from_config(&config.jwt.console, now.clone())
        .unwrap()
        .unwrap();
    let subject = ConsoleIdentity {
        tenant_id: TENANT,
        user_id: 71,
        public_id: Uuid::now_v7(),
        session_id: Uuid::now_v7(),
        kind: AccountKind::Developer,
        mfa: true,
    };
    let token = jwt.issue_access(Audience::Dev, &subject).unwrap();
    for (audience, identity, ttl, key) in [
        (Audience::Dev, subject, 3600, &secrets[0]),
        (
            Audience::Tenant,
            ConsoleIdentity {
                kind: AccountKind::TenantStaff,
                ..subject
            },
            3600,
            &secrets[1],
        ),
        (
            Audience::Ops,
            ConsoleIdentity {
                tenant_id: SYSTEM,
                kind: AccountKind::Operator,
                mfa: false,
                ..subject
            },
            1800,
            &secrets[2],
        ),
    ] {
        use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
        let issued = jwt.issue_access(audience, &identity).unwrap();
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_audience(&[audience.as_str()]);
        validation.validate_exp = false;
        let claims = decode::<serde_json::Value>(
            &issued,
            &DecodingKey::from_secret(key.as_bytes()),
            &validation,
        )
        .unwrap()
        .claims;
        assert_eq!(claims["iss"], "mp-platform");
        assert_eq!(claims["token_type"], "access");
        assert_eq!(claims["uid"], identity.user_id);
        assert_eq!(claims["sid"], identity.session_id.to_string());
        assert_eq!(claims["mfa"], identity.mfa);
        assert_eq!(
            claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
            ttl
        );
        assert!(claims.get("device_id").is_none());
    }
    assert!(matches!(
        jwt.issue_access(Audience::Ops, &subject),
        Err(ErrorCode::TokenInvalid)
    ));
    let sessions = Arc::new(OneSession {
        subject,
        active: AtomicBool::new(true),
        lookups: AtomicUsize::new(0),
    });
    let verifier = Arc::new(JwtConsoleTokens::new(jwt, sessions.clone()));
    let app = atest::init_service(App::new().configure(|cfg| {
        for surface in [Surface::Dev, Surface::Tenant] {
            cfg.service(
                web::scope(surface.prefix())
                    .wrap(ConsoleAuth::new(surface, verifier.clone()))
                    .route(
                        "/user/info",
                        web::get().to(|| async { actix_web::HttpResponse::Ok().finish() }),
                    ),
            );
        }
    }))
    .await;
    let request = |path| {
        atest::TestRequest::get()
            .uri(path)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    assert_eq!(
        Audience::from_path_prefix("/api/v1/tenant/user/info"),
        Some(Audience::Tenant)
    );
    assert_eq!(
        Audience::from_path_prefix("/api/v1/admin"),
        Some(Audience::Ops)
    );
    assert_eq!(
        Audience::from_path_prefix("/api/v1/developer/user/info"),
        None
    );
    let denied = atest::call_service(&app, request("/api/v1/tenant/user/info")).await;
    assert_eq!(denied.status(), 401);
    let body: serde_json::Value = atest::read_body_json(denied).await;
    assert_eq!(body["code"], 1102);
    assert_eq!(sessions.lookups.load(Ordering::Relaxed), 0);

    let allowed = atest::call_service(&app, request("/api/v1/dev/user/info")).await;
    assert_eq!(allowed.status(), 200);
    assert_eq!(sessions.lookups.load(Ordering::Relaxed), 1);

    sessions.active.store(false, Ordering::Relaxed);
    let revoked = atest::call_service(&app, request("/api/v1/dev/user/info")).await;
    assert_eq!(revoked.status(), 401);
    let body: serde_json::Value = atest::read_body_json(revoked).await;
    assert_eq!(body["code"], 1102);
    assert_eq!(sessions.lookups.load(Ordering::Relaxed), 2);

    now.0.fetch_add(3600, Ordering::Relaxed);
    let expired = atest::call_service(&app, request("/api/v1/dev/user/info")).await;
    assert_eq!(expired.status(), 401);
    let body: serde_json::Value = atest::read_body_json(expired).await;
    assert_eq!(body["code"], 1101);
    assert_eq!(sessions.lookups.load(Ordering::Relaxed), 2);
}

/// A forward-only test clock for exact expiry boundaries.
struct TestTime(AtomicI64);

impl Clock for TestTime {
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.0.load(Ordering::Relaxed), 0).unwrap()
    }
}

/// A session directory with one account-bound Dev session.
struct OneSession {
    subject: ConsoleIdentity,
    active: AtomicBool,
    lookups: AtomicUsize,
}

impl ConsoleSessionLookup for OneSession {
    fn require_active(
        &self,
        audience: Audience,
        identity: &ConsoleIdentity,
    ) -> LocalBoxFuture<'static, Result<ConsoleSessionAccess, ErrorCode>> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        let active = self.active.load(Ordering::Relaxed)
            && (audience == Audience::Ops) == self.subject.tenant_id.is_nil()
            && self.subject == *identity;
        Box::pin(async move {
            active
                .then(|| ConsoleSessionAccess {
                    locale: Some("en-US".to_owned()),
                    mfa_restricted: false,
                })
                .ok_or(ErrorCode::TokenInvalid)
        })
    }
}

/// A signed, unenrolled operator credential reaches only the account recovery routes.
#[actix_web::test]
async fn restricts_unverified_operator_before_console_handlers() {
    use actix_web::{http::Method, HttpResponse};

    let directory = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        directory.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let jwt = ConsoleJwt::from_config(
        &config.jwt.console,
        Arc::new(TestTime(AtomicI64::new(1_900_000_000))),
    )
    .unwrap()
    .unwrap();
    let subject = ConsoleIdentity {
        tenant_id: SYSTEM,
        user_id: 72,
        public_id: Uuid::now_v7(),
        session_id: Uuid::now_v7(),
        kind: AccountKind::Operator,
        mfa: false,
    };
    let token = jwt.issue_access(Audience::Ops, &subject).unwrap();
    let verifier = Arc::new(JwtConsoleTokens::new(
        jwt,
        Arc::new(OneSession {
            subject,
            active: AtomicBool::new(true),
            lookups: AtomicUsize::new(0),
        }),
    ));
    let routes = [
        (Method::GET, "/menu/user", false),
        (Method::POST, "/auth/mfa:enroll", true),
        (Method::POST, "/auth/mfa:verify", true),
        (Method::POST, "/auth/mfa:disable", true),
        (Method::GET, "/user/info", true),
        (Method::POST, "/auth/logout", true),
        (Method::GET, "/auth/mfa:enroll", false),
        (Method::POST, "/auth/mfa:enroll-extra", false),
        (Method::GET, "/user/info/private", false),
    ];
    let app = atest::init_service(App::new().service({
        let mut scope = web::scope(Surface::Admin.prefix());
        for (method, path, _) in &routes {
            scope = scope.route(
                path,
                web::method(method.clone()).to(|| async { HttpResponse::Ok().finish() }),
            );
        }
        scope.wrap(ConsoleAuth::new(Surface::Admin, verifier))
    }))
    .await;
    for (method, path, allowed) in routes {
        let response = atest::call_service(
            &app,
            atest::TestRequest::default()
                .method(method.clone())
                .uri(&format!("{}{path}", Surface::Admin.prefix()))
                .insert_header(("Authorization", format!("Bearer {token}")))
                .to_request(),
        )
        .await;
        assert_eq!(
            response.status().as_u16(),
            if allowed { 200 } else { 403 },
            "{method} {path}"
        );
        if !allowed {
            let body: serde_json::Value = atest::read_body_json(response).await;
            assert_eq!(body["code"], 1103);
        }
    }
}

/// Counts handler executions; a handler run is where the idempotency record would be written.
#[derive(Clone, Default)]
struct Counting(Arc<AtomicUsize>);

impl Handle<TenantSettingsUpdate> for Counting {
    type Error = JsonApiError;
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        _body: <TenantSettingsUpdate as MethodSpec>::Req,
    ) -> Result<<TenantSettingsUpdate as MethodSpec>::Resp, JsonApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let method = req
            .extensions()
            .get::<mp_contract::server::MountedMethod>()
            .map(|m| m.0);
        Ok(serde_json::json!({ "method": method }))
    }
}

impl Handle<AdminTenantsList> for Counting {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _req: HttpRequest,
        _path: Vec<String>,
        _body: <AdminTenantsList as MethodSpec>::Req,
    ) -> Result<<AdminTenantsList as MethodSpec>::Resp, JsonApiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::json!({ "items": [] }))
    }
}

struct Harness {
    checker: Arc<RecordingChecker>,
    handled: Counting,
}

fn harness() -> Harness {
    Harness {
        checker: Arc::new(RecordingChecker {
            allow: [
                (
                    "u:1".to_string(),
                    TENANT.to_string(),
                    TenantSettingsUpdate::ID.to_string(),
                ),
                (
                    "u:9".to_string(),
                    "*".to_string(),
                    AdminTenantsList::ID.to_string(),
                ),
            ]
            .into(),
            ..Default::default()
        }),
        handled: Counting::default(),
    }
}

async fn send(
    h: &Harness,
    method: actix_web::http::Method,
    uri: &str,
    token: Option<&str>,
    extra: Option<(&str, String)>,
) -> (u16, serde_json::Value) {
    let served = BTreeSet::from([RoleSurface::Console]);
    let chains = console_doubles::chains(h.checker.clone());
    let checker = h.checker.clone();
    let handled = h.handled.clone();
    let app = atest::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, prefix, c| match surface {
                    Surface::Tenant => surfaces::mount_method::<TenantSettingsUpdate, _>(
                        c,
                        prefix,
                        Guarded::new(handled.clone(), checker.clone()),
                    ),
                    Surface::Admin => surfaces::mount_method::<AdminTenantsList, _>(
                        c,
                        prefix,
                        Guarded::new(handled.clone(), checker.clone()),
                    ),
                    _ => {}
                })
            })
            .default_service(web::to(surfaces::not_mounted))
            .wrap(I18nMiddleware)
            .wrap(RequestIdMiddleware),
    )
    .await;
    let mut req = atest::TestRequest::default()
        .method(method)
        .uri(uri)
        .set_json(serde_json::json!({}));
    if let Some(t) = token {
        req = req.insert_header(("Authorization", format!("Bearer {t}")));
    }
    if let Some((k, v)) = extra {
        req = req.insert_header((k, v));
    }
    let res = atest::call_service(&app, req.to_request()).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

const PATCH: actix_web::http::Method = actix_web::http::Method::PATCH;
const GET: actix_web::http::Method = actix_web::http::Method::GET;

#[actix_web::test]
async fn console_chain_order_test() {
    // 1. Unauthenticated: 1102 and Casbin is never consulted.
    let h = harness();
    let (status, body) = send(&h, PATCH, "/api/v1/tenant/settings", None, None).await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(1102)));
    assert!(h.checker.calls().is_empty(), "casbin consulted");
    assert_eq!(h.handled.0.load(Ordering::SeqCst), 0);

    // 2. Authenticated without permission: 1103 and the handler (which writes the idempotency
    //    record inside its transaction) never runs.
    let (status, body) = send(
        &h,
        PATCH,
        "/api/v1/tenant/settings",
        Some("tenant-auditor"),
        None,
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (403, Some(1103)));
    assert_eq!(h.handled.0.load(Ordering::SeqCst), 0, "idempotency record");
    assert_eq!(
        h.checker.calls(),
        vec![(
            "u:2".to_string(),
            TENANT.to_string(),
            "tenant.settings.update".to_string(),
            "call".to_string()
        )]
    );

    // 3. aud crossing: an mp-dev token on the tenant console is 1102.
    let (status, body) = send(&h, PATCH, "/api/v1/tenant/settings", Some("dev-user"), None).await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(1102)));
    assert_eq!(
        h.checker.calls().len(),
        1,
        "casbin consulted on aud crossing"
    );
}

#[actix_web::test]
async fn permitted_call_reaches_handler_with_mounted_method_id() {
    let h = harness();
    let (status, body) = send(
        &h,
        PATCH,
        "/api/v1/tenant/settings",
        Some("tenant-admin"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["method"], "tenant.settings.update");
    assert_eq!(h.handled.0.load(Ordering::SeqCst), 1);
}

#[actix_web::test]
async fn operator_uses_platform_domain_and_tenant_header_only_on_admin() {
    let h = harness();
    let (status, _) = send(&h, GET, "/api/v1/admin/tenants", Some("operator"), None).await;
    assert_eq!(status, 200);
    assert_eq!(h.checker.calls()[0].1, "*");

    // X-Tenant-Id on admin points the operator's TenantContext at a tenant; platform roles live
    // only in the `*` domain, so Casbin still decides in `*`.
    let (status, _) = send(
        &h,
        GET,
        "/api/v1/admin/tenants",
        Some("operator"),
        Some(("X-Tenant-Id", TENANT.to_string())),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(h.checker.calls()[1].1, "*");

    // The header is ignored on the tenant console.
    let (status, _) = send(
        &h,
        PATCH,
        "/api/v1/tenant/settings",
        Some("tenant-admin"),
        Some(("X-Tenant-Id", SYSTEM.to_string())),
    )
    .await;
    assert_eq!(status, 200);
}

#[actix_web::test]
async fn suspended_tenant_is_refused_before_casbin() {
    let h = harness();
    let (status, body) = send(
        &h,
        PATCH,
        "/api/v1/tenant/settings",
        Some("suspended"),
        None,
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (403, Some(1301)));
    assert!(h.checker.calls().is_empty());
}
