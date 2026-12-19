//! f2 task 12.3: console RPM is resolved after authentication and isolated by tenant.

use actix_web::{test, web, App, HttpResponse};
use futures_util::future::LocalBoxFuture;
use mp_contract::Surface;
use mp_server::errors::ErrorCode;
use mp_server::middleware::{HttpRateLimitConfig, HttpRateLimiter};
use mp_server::roles::Surface as RoleSurface;
use mp_server::services::auth::console::Audience;
use mp_server::surfaces::console::{
    ConsolePrincipal, ConsoleTokenVerifier, PermissionChecker, TenantDirectory, TenantInfo,
};
use mp_server::surfaces::{self, ConsoleDeps, SurfaceChains};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

const TENANT_A: Uuid = Uuid::from_u128(0xA);
const TENANT_B: Uuid = Uuid::from_u128(0xB);

struct Tokens;

impl ConsoleTokenVerifier for Tokens {
    fn verify(
        &self,
        _audience: Audience,
        token: &str,
    ) -> LocalBoxFuture<'static, Result<ConsolePrincipal, ErrorCode>> {
        let result = match token {
            "tenant-a" => Ok(ConsolePrincipal {
                user_id: 1,
                tenant_id: TENANT_A,
                aud: "mp-tenant".into(),
                mfa_restricted: false,
                identity: None,
                locale: None,
            }),
            "tenant-b" => Ok(ConsolePrincipal {
                user_id: 2,
                tenant_id: TENANT_B,
                aud: "mp-tenant".into(),
                mfa_restricted: false,
                identity: None,
                locale: None,
            }),
            "tenant-a-dev" => Ok(ConsolePrincipal {
                user_id: 3,
                tenant_id: TENANT_A,
                aud: "mp-dev".into(),
                mfa_restricted: false,
                identity: None,
                locale: None,
            }),
            _ => Err(ErrorCode::TokenInvalid),
        };
        Box::pin(async move { result })
    }
}

struct Tenants;

impl TenantDirectory for Tenants {
    fn lookup(&self, tenant_id: Uuid) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>> {
        let rate_limit_rpm = if tenant_id == TENANT_A { 600 } else { 2 };
        Box::pin(async move {
            Ok(TenantInfo {
                tenant_id,
                status: "active".into(),
                default_locale: Some("en-US".into()),
                rate_limit_rpm,
            })
        })
    }
}

struct Allow;

impl PermissionChecker for Allow {
    fn allowed(
        &self,
        _sub: String,
        _dom: String,
        _obj: &'static str,
        _act: &'static str,
    ) -> LocalBoxFuture<'static, Result<bool, ErrorCode>> {
        Box::pin(async { Ok(true) })
    }
}

fn auth(uri: &'static str, token: &'static str) -> test::TestRequest {
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
}

#[actix_web::test]
async fn should_limit_basic_tenant_at_600_rpm_without_affecting_others() {
    // given: production console chain resolves the authenticated tenant and its plan quota
    let chains = SurfaceChains {
        console: ConsoleDeps {
            verifier: Arc::new(Tokens),
            tenants: Arc::new(Tenants),
            permissions: Arc::new(Allow),
        },
        features: mp_server::surfaces::disabled::FeatureSwitches::all_off(),
        idempotency: None,
    };
    let served = BTreeSet::from([RoleSurface::Console]);
    let app = test::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, _prefix, cfg| {
                    if matches!(surface, Surface::Tenant | Surface::Dev) {
                        cfg.route(
                            "/probe",
                            web::get().to(|| async { HttpResponse::Ok().finish() }),
                        );
                    }
                });
            })
            .wrap(HttpRateLimiter::new(HttpRateLimitConfig::default())),
    )
    .await;

    // when: tenant A sends 601 requests in one rolling minute
    let first =
        test::call_service(&app, auth("/api/v1/tenant/probe", "tenant-a").to_request()).await;
    assert_eq!(first.status(), actix_web::http::StatusCode::OK);
    for _ in 1..600 {
        let response =
            test::call_service(&app, auth("/api/v1/tenant/probe", "tenant-a").to_request()).await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
    }
    let limited =
        test::call_service(&app, auth("/api/v1/dev/probe", "tenant-a-dev").to_request()).await;

    // then: A is limited while B receives its own configured quota window
    assert_eq!(
        limited.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(limited.headers().get("RateLimit-Limit").unwrap(), "600");
    assert_eq!(first.headers().get("RateLimit-Limit").unwrap(), "600");
    assert_eq!(first.headers().get("RateLimit-Remaining").unwrap(), "599");
    assert_eq!(limited.headers().get("RateLimit-Remaining").unwrap(), "0");
    assert!(limited.headers().contains_key("Retry-After"));
    let limited_body: serde_json::Value = test::read_body_json(limited).await;
    assert_eq!(limited_body["code"], 1005);
    for expected_remaining in ["1", "0"] {
        let response =
            test::call_service(&app, auth("/api/v1/tenant/probe", "tenant-b").to_request()).await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
        assert_eq!(response.headers().get("RateLimit-Limit").unwrap(), "2");
        assert_eq!(
            response.headers().get("RateLimit-Remaining").unwrap(),
            expected_remaining
        );
    }
    let b_limited =
        test::call_service(&app, auth("/api/v1/tenant/probe", "tenant-b").to_request()).await;
    assert_eq!(
        b_limited.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    let b_limited_body: serde_json::Value = test::read_body_json(b_limited).await;
    assert_eq!(b_limited_body["code"], 1005);
}
