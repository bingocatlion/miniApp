//! f2 task 7.7 (`tenant-isolation` spec「Casbin 域隔离」): a role in tenant A's domain grants nothing in tenant B's;
//! platform roles live in the `*` domain. The PostgreSQL build runs the console chain with the generated
//! production catalog. Builds without PostgreSQL use equivalent in-memory fixtures.

#[path = "support/console_doubles.rs"]
mod console_doubles;
#[cfg(feature = "diesel-backend")]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use actix_web::{test as atest, web, App, HttpRequest};
use casbin::{CoreApi, DefaultModel, Enforcer};
#[cfg(not(feature = "diesel-backend"))]
use casbin::{MemoryAdapter, MgmtApi, RbacApi};
use console_doubles::{Tenants, TokenTable, SYSTEM};
use mp_contract::server::Handle;
use mp_contract::{AdminTenantsList, DevAppsGet, MethodSpec, Surface, TenantSettingsUpdate};
use mp_server::errors::JsonApiError;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::console::{ConsolePrincipal, Guarded, PermissionChecker};
use mp_server::surfaces::disabled::FeatureSwitches;
use mp_server::surfaces::{self, ConsoleDeps, SurfaceChains};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

const A: Uuid = Uuid::from_u128(0x77a);
const B: Uuid = Uuid::from_u128(0x77b);

#[derive(Clone)]
struct Ok200;

impl Handle<TenantSettingsUpdate> for Ok200 {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: <TenantSettingsUpdate as MethodSpec>::Req,
    ) -> Result<<TenantSettingsUpdate as MethodSpec>::Resp, JsonApiError> {
        Ok(serde_json::json!({}))
    }
}

impl Handle<AdminTenantsList> for Ok200 {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: <AdminTenantsList as MethodSpec>::Req,
    ) -> Result<<AdminTenantsList as MethodSpec>::Resp, JsonApiError> {
        Ok(serde_json::json!({ "items": [] }))
    }
}

impl Handle<DevAppsGet> for Ok200 {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: <DevAppsGet as MethodSpec>::Req,
    ) -> Result<<DevAppsGet as MethodSpec>::Resp, JsonApiError> {
        Ok(serde_json::json!({}))
    }
}

/// Loads the production policy generator and persists the test principals' actual role assignments.
#[cfg(feature = "diesel-backend")]
async fn enforcer() -> Arc<RwLock<Enforcer>> {
    use mp_server::repository::{diesel_impl::DieselCasbinRepository, DatabaseBackend};
    use mp_server::services::casbin::{CasbinService, RoleAssignmentRequest};
    use mp_server::services::casbin_adapter::DatabaseAdapter;

    let repo = Arc::new(DieselCasbinRepository::new(pg_test_db::fresh_pool(
        "ct04_catalog",
        2,
    )));
    let model = DefaultModel::from_file(concat!(env!("CARGO_MANIFEST_DIR"), "/casbin/model.conf"))
        .await
        .unwrap();
    let enforcer = Arc::new(RwLock::new(
        Enforcer::new(model, DatabaseAdapter::new(repo.clone()))
            .await
            .unwrap(),
    ));
    let policies = CasbinService::new(enforcer.clone(), repo).with_backend(DatabaseBackend::Diesel);
    policies.init_platform_policies().await.unwrap();
    policies.init_catalog_for_tenants(&[A, B]).await.unwrap();
    for (user_id, role, domain) in [
        (1, "tenant_admin", A.to_string()),
        (2, "tenant_admin", B.to_string()),
        (3, "developer_account", A.to_string()),
        (9, "platform_admin", "*".to_string()),
    ] {
        policies
            .assign_role(RoleAssignmentRequest {
                user_id,
                role: role.into(),
                domain,
            })
            .await
            .unwrap();
    }
    enforcer
}

/// Enforcer from the shipped model with fixture policies:
/// - each tenant domain grants `tenant_admin` `tenant.settings.update` (as `init_default_policies` will);
/// - `u:1` is `tenant_admin` in A only, `u:2` in B;
/// - `platform_admin` in `*` may call `admin.tenants.list`; `u:9` (system tenant operator) holds it.
#[cfg(not(feature = "diesel-backend"))]
async fn enforcer() -> Arc<RwLock<Enforcer>> {
    let model = DefaultModel::from_file(concat!(env!("CARGO_MANIFEST_DIR"), "/casbin/model.conf"))
        .await
        .expect("load casbin/model.conf");
    let mut e = Enforcer::new(model, MemoryAdapter::default())
        .await
        .expect("enforcer");
    for dom in [A, B] {
        e.add_policy(vec![
            "tenant_admin".into(),
            dom.to_string(),
            TenantSettingsUpdate::ID.into(),
            "call".into(),
        ])
        .await
        .unwrap();
    }
    e.add_policy(vec![
        "platform_admin".into(),
        "*".into(),
        AdminTenantsList::ID.into(),
        "call".into(),
    ])
    .await
    .unwrap();
    e.add_role_for_user("u:1", "tenant_admin", Some(&A.to_string()))
        .await
        .unwrap();
    e.add_role_for_user("u:2", "tenant_admin", Some(&B.to_string()))
        .await
        .unwrap();
    e.add_role_for_user("u:9", "platform_admin", Some("*"))
        .await
        .unwrap();
    e.add_policy(vec![
        "developer_account".into(),
        A.to_string(),
        DevAppsGet::ID.into(),
        "call".into(),
    ])
    .await
    .unwrap();
    e.add_role_for_user("u:3", "developer_account", Some(&A.to_string()))
        .await
        .unwrap();
    Arc::new(RwLock::new(e))
}

fn principal(user_id: i64, tenant_id: Uuid, aud: &str) -> ConsolePrincipal {
    ConsolePrincipal {
        user_id,
        tenant_id,
        aud: aud.into(),
        mfa_restricted: false,
        identity: None,
        locale: None,
    }
}

async fn call(method: actix_web::http::Method, uri: &str, token: &str) -> (u16, serde_json::Value) {
    let checker: Arc<dyn PermissionChecker> = Arc::new(enforcer().await);
    let chains = SurfaceChains {
        console: ConsoleDeps {
            verifier: Arc::new(TokenTable(HashMap::from([
                // u:1 holds tenant_admin in A but is acting with a tenant-B identity.
                ("u1-in-b", principal(1, B, "mp-tenant")),
                ("u2-in-b", principal(2, B, "mp-tenant")),
                ("developer-in-a", principal(3, A, "mp-dev")),
                ("developer-in-b", principal(3, B, "mp-dev")),
                ("u1-in-a-ops", principal(1, A, "mp-ops")),
                ("operator", principal(9, SYSTEM, "mp-ops")),
            ]))),
            tenants: Arc::new(Tenants(HashMap::from([(A, "active"), (B, "active")]))),
            permissions: checker.clone(),
        },
        features: FeatureSwitches::all_off(),
        idempotency: None,
    };
    let served = BTreeSet::from([RoleSurface::Console]);
    let app = atest::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, prefix, c| match surface {
                    Surface::Dev => surfaces::mount_method::<DevAppsGet, _>(
                        c,
                        prefix,
                        Guarded::new(Ok200, checker.clone()),
                    ),
                    Surface::Tenant => surfaces::mount_method::<TenantSettingsUpdate, _>(
                        c,
                        prefix,
                        Guarded::new(Ok200, checker.clone()),
                    ),
                    Surface::Admin => surfaces::mount_method::<AdminTenantsList, _>(
                        c,
                        prefix,
                        Guarded::new(Ok200, checker.clone()),
                    ),
                    _ => {}
                })
            })
            .default_service(web::to(surfaces::not_mounted)),
    )
    .await;
    let req = atest::TestRequest::default()
        .method(method)
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(serde_json::json!({}))
        .to_request();
    let res = atest::call_service(&app, req).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

#[actix_web::test]
async fn developer_account_uses_its_owned_tenant_domain() {
    let path = "/api/v1/dev/apps/app_1";
    let (status, body) = call(actix_web::http::Method::GET, path, "developer-in-a").await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = call(actix_web::http::Method::GET, path, "developer-in-b").await;
    assert_eq!((status, body["code"].as_i64()), (403, Some(1103)), "{body}");
}

#[actix_web::test]
async fn cross_domain_role_grants_nothing() {
    let (status, body) = call(
        actix_web::http::Method::PATCH,
        "/api/v1/tenant/settings",
        "u1-in-b",
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (403, Some(1103)), "{body}");
    // Control: the tenant-B admin may.
    let (status, _) = call(
        actix_web::http::Method::PATCH,
        "/api/v1/tenant/settings",
        "u2-in-b",
    )
    .await;
    assert_eq!(status, 200);
}

#[actix_web::test]
async fn platform_roles_live_in_the_star_domain() {
    let (status, body) = call(
        actix_web::http::Method::GET,
        "/api/v1/admin/tenants",
        "operator",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    // A tenant-domain role does not reach platform methods, even through the admin surface.
    let (status, body) = call(
        actix_web::http::Method::GET,
        "/api/v1/admin/tenants",
        "u1-in-a-ops",
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (403, Some(1103)), "{body}");
}

#[actix_web::test]
async fn enforcer_answers_match_the_spec_table() {
    let e = enforcer().await;
    let e = e.read().await;
    let a = A.to_string();
    let b = B.to_string();
    assert!(e
        .enforce(("u:1", a.as_str(), TenantSettingsUpdate::ID, "call"))
        .unwrap());
    assert!(!e
        .enforce(("u:1", b.as_str(), TenantSettingsUpdate::ID, "call"))
        .unwrap());
    assert!(e
        .enforce(("u:9", "*", AdminTenantsList::ID, "call"))
        .unwrap());
    assert!(!e
        .enforce(("u:1", a.as_str(), AdminTenantsList::ID, "call"))
        .unwrap());
}
