//! f2 task 5.7: unmounted routes answer 404 with the 1002 envelope; mounted catalog methods work
//! inside their surface scope.

#[path = "support/console_doubles.rs"]
mod console_doubles;

use actix_web::{test as atest, web, App, HttpRequest};
use mp_contract::server::Handle;
use mp_contract::{
    HttpMethod, MethodSpec, Surface, TenantHostAppsCreate, TenantHostAppsGet, ROUTED_METHODS,
};
use mp_server::errors::JsonApiError;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces;
use mp_server::surfaces::console::Guarded;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Test double for `tenant.host_apps.get`, the only method mounted here.
#[derive(Clone)]
struct GetHostApp;

impl Handle<TenantHostAppsGet> for GetHostApp {
    type Error = JsonApiError;

    async fn handle(
        &self,
        _req: HttpRequest,
        path: Vec<String>,
        _body: <TenantHostAppsGet as MethodSpec>::Req,
    ) -> Result<<TenantHostAppsGet as MethodSpec>::Resp, JsonApiError> {
        Ok(serde_json::json!({ "id": path.first().cloned().unwrap_or_default() }))
    }
}

fn all_surfaces() -> BTreeSet<RoleSurface> {
    BTreeSet::from([
        RoleSurface::Console,
        RoleSurface::Public,
        RoleSurface::Dist,
        RoleSurface::OAuth,
        RoleSurface::WellKnown,
        RoleSurface::Open,
        RoleSurface::Health,
    ])
}

/// Calls `uri` with the `tenant-admin` token, which may call `tenant.host_apps.get`.
async fn call(method: actix_web::http::Method, uri: &str) -> (u16, serde_json::Value) {
    let served = all_surfaces();
    let checker = Arc::new(console_doubles::RecordingChecker {
        allow: [(
            "u:1".to_string(),
            console_doubles::TENANT.to_string(),
            TenantHostAppsGet::ID.to_string(),
        )]
        .into(),
        ..Default::default()
    });
    let chains = console_doubles::chains(checker.clone());
    let app = atest::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, prefix, c| {
                    if surface == Surface::Tenant {
                        surfaces::mount_method::<TenantHostAppsGet, _>(
                            c,
                            prefix,
                            Guarded::new(GetHostApp, checker.clone()),
                        );
                    }
                })
            })
            .default_service(web::to(surfaces::not_mounted)),
    )
    .await;
    let req = atest::TestRequest::default()
        .method(method)
        .uri(uri)
        .insert_header(("Authorization", "Bearer tenant-admin"))
        .to_request();
    let res = atest::call_service(&app, req).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

#[actix_web::test]
async fn should_return_1002_when_route_not_mounted() {
    // Unknown path outside every surface.
    let (status, body) = call(actix_web::http::Method::GET, "/api/v2/dev/orgs").await;
    assert_eq!(status, 404);
    assert_eq!(body["code"], 1002);
    assert_eq!(body["error_key"], "error.resource.not_found");
    assert!(body["request_id"].is_string());

    // Catalog method that exists but is not mounted in this build.
    assert!(ROUTED_METHODS
        .iter()
        .any(|m| m.id == TenantHostAppsCreate::ID
            && m.method == HttpMethod::Post
            && m.full_path() == "/api/v1/tenant/host-apps"));
    let (status, body) = call(actix_web::http::Method::POST, "/api/v1/tenant/host-apps").await;
    assert_eq!(status, 404);
    assert_eq!(body["code"], 1002);
}

#[actix_web::test]
async fn unknown_path_in_every_surface_scope_returns_1002() {
    // The token is valid for the tenant console only; other console scopes reject it first.
    let skip = ["/api/v1/dev", "/api/v1/admin"];
    for prefix in surfaces::SURFACE_PREFIXES
        .iter()
        .map(|(_, p)| *p)
        .filter(|p| !skip.contains(p))
    {
        let (status, body) = call(actix_web::http::Method::GET, &format!("{prefix}/nope")).await;
        assert_eq!(
            (status, body["code"].as_i64()),
            (404, Some(1002)),
            "{prefix}"
        );
    }
}

#[actix_web::test]
async fn mounted_method_answers_with_success_envelope() {
    let (status, body) = call(
        actix_web::http::Method::GET,
        "/api/v1/tenant/host-apps/ha_1",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["code"], 0);
    assert_eq!(body["data"]["id"], "ha_1");
}

#[actix_web::test]
async fn surfaces_not_served_by_role_are_not_mounted() {
    let served = BTreeSet::from([RoleSurface::Health]);
    let chains = console_doubles::chains(Arc::default());
    let app = atest::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |_, prefix, c| {
                    surfaces::mount_method::<TenantHostAppsGet, _>(c, prefix, GetHostApp);
                })
            })
            .default_service(web::to(surfaces::not_mounted)),
    )
    .await;
    let req = atest::TestRequest::get()
        .uri("/api/v1/tenant/host-apps/ha_1")
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.status().as_u16(), 404);
}
