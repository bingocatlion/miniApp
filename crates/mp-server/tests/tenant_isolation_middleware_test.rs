//! f2 task 7.1: request-layer tenant isolation — tenant from identity, `X-Tenant-Id` only for system-tenant
//! operators on admin, state refusals (1303 / 1301 / 3301 on dist / 1300).

#[path = "support/console_doubles.rs"]
mod console_doubles;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use actix_web::{test as atest, web, App, HttpMessage, HttpRequest};
use console_doubles::{RecordingChecker, Tenants, TokenTable, SYSTEM};
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::{AdminTenantsList, DistAppsList, MethodSpec, Surface, TenantSettingsUpdate};
use mp_server::errors::{ErrorCode, JsonApiError};
use mp_server::middleware::tenant::TenantContext;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::console::{ConsolePrincipal, Guarded, TenantDirectory};
use mp_server::surfaces::credentials::{
    Credential, CredentialKind, CredentialVerifier, WithCredential,
};
use mp_server::surfaces::disabled::FeatureSwitches;
use mp_server::surfaces::tenancy::{DistTenant, PgTenantDirectory};
use mp_server::surfaces::{self, ConsoleDeps, SurfaceChains};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use uuid::Uuid;

const A: Uuid = Uuid::from_u128(0xA);
const B: Uuid = Uuid::from_u128(0xB);
const PENDING: Uuid = Uuid::from_u128(0xC);
const SUSPENDED: Uuid = Uuid::from_u128(0xD);
const TOMBSTONED: Uuid = Uuid::from_u128(0xE);

/// Echoes the tenant of the request context.
#[derive(Clone)]
struct EchoTenant;

fn ctx_tenant(req: &HttpRequest) -> serde_json::Value {
    let tenant = req
        .extensions()
        .get::<TenantContext>()
        .map(|c| c.tenant_id.to_string());
    serde_json::json!({ "tenant": tenant })
}

impl Handle<TenantSettingsUpdate> for EchoTenant {
    type Error = JsonApiError;
    async fn handle(
        &self,
        req: HttpRequest,
        _: Vec<String>,
        _: <TenantSettingsUpdate as MethodSpec>::Req,
    ) -> Result<<TenantSettingsUpdate as MethodSpec>::Resp, JsonApiError> {
        Ok(ctx_tenant(&req))
    }
}

impl Handle<AdminTenantsList> for EchoTenant {
    type Error = JsonApiError;
    async fn handle(
        &self,
        req: HttpRequest,
        _: Vec<String>,
        _: <AdminTenantsList as MethodSpec>::Req,
    ) -> Result<<AdminTenantsList as MethodSpec>::Resp, JsonApiError> {
        Ok(ctx_tenant(&req))
    }
}

impl Handle<DistAppsList> for EchoTenant {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: <DistAppsList as MethodSpec>::Req,
    ) -> Result<serde_json::Value, JsonApiError> {
        Ok(serde_json::json!({ "items": [] }))
    }
}

/// Host credential of a host app belonging to `tenant`.
struct HostOf(Uuid);
impl CredentialVerifier for HostOf {
    fn kind(&self) -> CredentialKind {
        CredentialKind::HostSignature
    }
    fn verify(&self, _req: &HttpRequest) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
        let c = Credential {
            kind: CredentialKind::HostSignature,
            tenant_id: Some(self.0),
            subject: "hk_1".into(),
            scopes: Default::default(),
        };
        Box::pin(async move { Ok(c) })
    }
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

fn directory() -> Arc<dyn TenantDirectory> {
    Arc::new(Tenants(HashMap::from([
        (A, "active"),
        (B, "active"),
        (PENDING, "pending"),
        (SUSPENDED, "suspended"),
        (TOMBSTONED, "tombstoned"),
    ])))
}

async fn call(
    method: actix_web::http::Method,
    uri: &str,
    token: Option<&str>,
    tenant_header: Option<Uuid>,
    dist_tenant: Uuid,
) -> (u16, serde_json::Value) {
    let checker = Arc::new(RecordingChecker::default());
    let allow_all = Arc::new(AllowAll);
    let tokens = TokenTable(HashMap::from([
        ("member-a", principal(1, A, "mp-tenant")),
        ("member-b", principal(2, B, "mp-tenant")),
        ("member-pending", principal(3, PENDING, "mp-tenant")),
        ("member-suspended", principal(4, SUSPENDED, "mp-tenant")),
        ("member-tombstoned", principal(5, TOMBSTONED, "mp-tenant")),
        ("operator", principal(9, SYSTEM, "mp-ops")),
        ("ops-in-b", principal(10, B, "mp-ops")),
    ]));
    let chains = SurfaceChains {
        console: ConsoleDeps {
            verifier: Arc::new(tokens),
            tenants: directory(),
            permissions: checker,
        },
        features: FeatureSwitches::all_off(),
        idempotency: None,
    };
    let served = BTreeSet::from([RoleSurface::Console, RoleSurface::Dist]);
    let app = atest::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, prefix, c| match surface {
                    Surface::Tenant => surfaces::mount_method::<TenantSettingsUpdate, _>(
                        c,
                        prefix,
                        Guarded::new(EchoTenant, allow_all.clone()),
                    ),
                    Surface::Admin => surfaces::mount_method::<AdminTenantsList, _>(
                        c,
                        prefix,
                        Guarded::new(EchoTenant, allow_all.clone()),
                    ),
                    Surface::Dist => surfaces::mount_method::<DistAppsList, _>(
                        c,
                        prefix,
                        WithCredential::new(
                            DistTenant::new(EchoTenant, directory()),
                            Arc::new(HostOf(dist_tenant)),
                        ),
                    ),
                    _ => {}
                })
            })
            .default_service(web::to(surfaces::not_mounted)),
    )
    .await;
    let mut req = atest::TestRequest::default()
        .method(method)
        .uri(uri)
        .set_json(serde_json::json!({ "tenant_id": A.to_string() }));
    if let Some(t) = token {
        req = req.insert_header(("Authorization", format!("Bearer {t}")));
    }
    if let Some(h) = tenant_header {
        req = req.insert_header(("X-Tenant-Id", h.to_string()));
    }
    let res = atest::call_service(&app, req.to_request()).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

struct AllowAll;
impl mp_server::surfaces::console::PermissionChecker for AllowAll {
    fn allowed(
        &self,
        _: String,
        _: String,
        _: &'static str,
        _: &'static str,
    ) -> LocalBoxFuture<'static, Result<bool, ErrorCode>> {
        Box::pin(async { Ok(true) })
    }
}

const GET: actix_web::http::Method = actix_web::http::Method::GET;
const PATCH: actix_web::http::Method = actix_web::http::Method::PATCH;

#[actix_web::test]
async fn tenant_isolation_middleware_test() {
    // 1. Switch: a system-tenant operator targets tenant A on admin.
    let (status, body) = call(GET, "/api/v1/admin/tenants", Some("operator"), Some(A), A).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["tenant"], A.to_string());

    // 2. Ignore: a tenant-B member's header on the tenant console (and the body's tenant_id) changes nothing.
    let (status, body) = call(
        PATCH,
        "/api/v1/tenant/settings",
        Some("member-b"),
        Some(A),
        A,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["tenant"], B.to_string());

    // 3. Ignore: an admin-aud identity outside the system tenant cannot switch either.
    let (status, body) = call(GET, "/api/v1/admin/tenants", Some("ops-in-b"), Some(A), A).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["tenant"], B.to_string());

    // 4–6. State refusals on the console.
    for (token, code) in [
        ("member-suspended", 1301),
        ("member-pending", 1303),
        ("member-tombstoned", 1300),
    ] {
        let (status, body) = call(PATCH, "/api/v1/tenant/settings", Some(token), None, A).await;
        assert_eq!(body["code"], code, "{token}: {body}");
        assert!(status == 403 || status == 404, "{token}: {status}");
    }
}

#[actix_web::test]
async fn suspended_tenant_on_dist_answers_3301() {
    let (status, body) = call(
        GET,
        "/v1/dist/apps?host=hk_1&ts=1&sign=s",
        None,
        None,
        SUSPENDED,
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(3301)));
    let (status, _) = call(GET, "/v1/dist/apps?host=hk_1&ts=1&sign=s", None, None, A).await;
    assert_eq!(status, 200);
}

#[actix_web::test]
async fn pg_tenant_directory_reads_state_and_reports_missing_as_1300() {
    let pool = pg_test_db::fresh_pool_with_setup(
        "tenant_directory",
        2,
        &format!(
            "INSERT INTO public.tenants (id, name, domain, state) VALUES \
             ('{A}', 'a', 'a.test', 'active'), ('{SUSPENDED}', 's', 's.test', 'suspended');"
        ),
    );
    let dir = PgTenantDirectory::new(pool);
    assert_eq!(dir.lookup(A).await.unwrap().status, "active");
    assert_eq!(dir.lookup(SUSPENDED).await.unwrap().status, "suspended");
    assert_eq!(dir.lookup(B).await.unwrap_err(), ErrorCode::TenantNotFound);
}
