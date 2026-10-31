//! f2 task 5.9: console chain order — Auth (aud by prefix) → TenantIsolation → Casbin (obj =
//! mounted method id, dom = tenant UUID or `*`) → handler.

#[path = "support/console_doubles.rs"]
mod console_doubles;

use actix_web::{test as atest, web, App, HttpMessage, HttpRequest};
use console_doubles::{RecordingChecker, SYSTEM, TENANT};
use mp_contract::server::Handle;
use mp_contract::{AdminTenantsList, MethodSpec, Surface, TenantSettingsUpdate};
use mp_server::errors::JsonApiError;
use mp_server::middleware::i18n::I18nMiddleware;
use mp_server::middleware::RequestIdMiddleware;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::{self, console::Guarded};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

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
