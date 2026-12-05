//! Authorized search scope on the catalog routes with restricted PostgreSQL reads.
#![cfg(feature = "miniapp-distribution")]

#[path = "support/console_doubles.rs"]
mod console_doubles;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{test, App, HttpMessage, HttpRequest};
use diesel::connection::SimpleConnection;
use mp_contract::{
    server::Handle, DevSearch, DevSearchRequest, DevSearchResponse, DevSearchResponsePagination,
    Surface, TenantSearch, TenantSearchRequest, TenantSearchResponse,
    TenantSearchResponsePagination,
};
use mp_server::{
    db::DbPool,
    errors::JsonApiError,
    middleware::TenantContext,
    roles::Surface as RoleSurface,
    surfaces::{
        self,
        search::{self, DeveloperSearchScope},
    },
};
use uuid::Uuid;

const OWN: Uuid = Uuid::from_u128(0x201);
const OTHER: Uuid = Uuid::from_u128(0x202);
const REMOVED: Uuid = Uuid::from_u128(0x203);
const SUSPENDED: Uuid = Uuid::from_u128(0x204);
const CROSS: Uuid = Uuid::from_u128(0x205);
const TENANT_2: Uuid = Uuid::from_u128(0x101);

/// Seeds multiple visibility states and checks out the developer role without RLS bypass.
fn developer_pool() -> DbPool {
    let pool = pg_test_db::fresh_pool("search_scope", 1);
    let tenant = console_doubles::TENANT;
    let mut conn = pool.get().unwrap();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain,state) VALUES
            ('{tenant}','Search tenant','search-scope-one.test','active'),
            ('{TENANT_2}','Other search tenant','search-scope-two.test','active');
         INSERT INTO public.users(id,tenant_id,username,email,password_hash) VALUES
            (3,'{tenant}','developer','developer@search-scope-one.test','fixture'),
            (4,'{tenant}','other','other@search-scope-one.test','fixture'),
            (5,'{TENANT_2}','other-tenant','other@search-scope-two.test','fixture');
         INSERT INTO mp_developer.developer_org(id,tenant_id,org_ref,name,owner_user_id,state) VALUES
            ('{OWN}','{tenant}','org_own','Own',4,'active'),
            ('{OTHER}','{tenant}','org_other','Other',4,'active'),
            ('{REMOVED}','{tenant}','org_removed','Removed',4,'active'),
            ('{SUSPENDED}','{tenant}','org_suspended','Suspended',4,'suspended'),
            ('{CROSS}','{TENANT_2}','org_cross','Cross',5,'active');
         INSERT INTO mp_developer.developer_member(org_id,user_id,role,state) VALUES
            ('{OWN}',3,'viewer','active'),
            ('{OTHER}',4,'viewer','active'),
            ('{REMOVED}',3,'viewer','removed'),
            ('{SUSPENDED}',3,'viewer','active'),
            ('{CROSS}',3,'viewer','active');
         SET ROLE mp_developer_app;"
    )).unwrap();
    drop(conn);
    pool
}

#[derive(Clone)]
struct ObserveTenant(Arc<std::sync::Mutex<Vec<(Uuid, TenantSearchRequest)>>>);

impl Handle<TenantSearch> for ObserveTenant {
    type Error = JsonApiError;

    /// Records the tenant and normalized input delivered to the search backend.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        query: TenantSearchRequest,
    ) -> Result<TenantSearchResponse, Self::Error> {
        let tenant = req
            .extensions()
            .get::<TenantContext>()
            .expect("authorized tenant scope")
            .tenant_id;
        self.0.lock().unwrap().push((tenant, query));
        Ok(TenantSearchResponse {
            items: Vec::new(),
            fallback: false,
            pagination: TenantSearchResponsePagination {
                page: 2,
                page_size: 20,
                total: 0,
                total_pages: 0,
                estimated: None,
            },
        })
    }
}

#[actix_web::test]
async fn tenant_route_checks_authentication_permission_and_input_before_search() {
    let tenant = console_doubles::TENANT;
    let checker = Arc::new(console_doubles::RecordingChecker {
        allow: [("u:2".into(), tenant.to_string(), "tenant.search".into())].into(),
        ..Default::default()
    });
    let mut chains = console_doubles::chains(checker.clone());
    chains.features.search = true;
    let observations = ObserveTenant(Arc::default());
    let app = test::init_service(App::new().configure(|cfg| {
        surfaces::configure(
            cfg,
            &BTreeSet::from([RoleSurface::Console]),
            &chains,
            |surface, prefix, cfg| {
                if surface == Surface::Tenant {
                    search::mount_tenant(cfg, prefix, checker.clone(), observations.clone());
                }
            },
        );
    }))
    .await;
    for (query, token, expected) in [
        ("q=maps&type=orgs", None, 1102),
        ("q=maps&type=orgs", Some("tenant-admin"), 1103),
        ("q=maps&type=orgs", Some("dev-user"), 1102),
        ("q=++&type=orgs", Some("tenant-auditor"), 1001),
        ("q=maps&type=users", Some("tenant-auditor"), 1001),
        (
            "q=maps&type=orgs&page_size=201",
            Some("tenant-auditor"),
            1001,
        ),
    ] {
        let mut req = test::TestRequest::get().uri(&format!("/api/v1/tenant/search?{query}"));
        if let Some(token) = token {
            req = req.insert_header(("Authorization", format!("Bearer {token}")));
        }
        let body: serde_json::Value = test::call_and_read_body_json(&app, req.to_request()).await;
        assert_eq!(body["code"], expected, "{query} {token:?}");
        assert!(body.get("data").is_none());
    }
    assert!(observations.0.lock().unwrap().is_empty());

    let request = test::TestRequest::get()
        .uri("/api/v1/tenant/search?q=+maps+&type=orgs&page=2")
        .insert_header(("Authorization", "Bearer tenant-auditor"))
        .insert_header(("X-Tenant-Id", TENANT_2.to_string()))
        .to_request();
    let body: serde_json::Value = test::call_and_read_body_json(&app, request).await;
    assert_eq!(body["code"], 0);
    assert_eq!(body["pagination"]["page"], 2);
    assert!(body["data"].get("pagination").is_none());
    let calls = observations.0.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, tenant);
    assert_eq!(calls[0].1.q, "maps");
    assert_eq!(calls[0].1.page_size, Some(20));
}

#[derive(Clone)]
struct ObserveDeveloper(Arc<std::sync::Mutex<Vec<(DeveloperSearchScope, DevSearchRequest)>>>);

impl Handle<DevSearch> for ObserveDeveloper {
    type Error = JsonApiError;

    /// Records the scope delivered to an authorized backend call.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        query: DevSearchRequest,
    ) -> Result<DevSearchResponse, Self::Error> {
        let scope = req
            .extensions()
            .get::<DeveloperSearchScope>()
            .cloned()
            .expect("authorized developer scope");
        self.0.lock().unwrap().push((scope, query));
        Ok(DevSearchResponse {
            items: Vec::new(),
            fallback: true,
            pagination: DevSearchResponsePagination {
                page: 1,
                page_size: 20,
                total: 0,
                total_pages: 0,
                estimated: None,
            },
        })
    }
}

#[actix_web::test]
async fn developer_route_hands_only_current_member_orgs_to_search() {
    let pool = developer_pool();
    let tenant = console_doubles::TENANT;
    let checker = Arc::new(console_doubles::RecordingChecker {
        allow: [("u:3".into(), tenant.to_string(), "dev.search".into())].into(),
        ..Default::default()
    });
    let mut chains = console_doubles::chains(checker.clone());
    chains.features.search = true;
    let observations = ObserveDeveloper(Arc::default());
    let app = test::init_service(App::new().configure(|cfg| {
        surfaces::configure(
            cfg,
            &BTreeSet::from([RoleSurface::Console]),
            &chains,
            |surface, prefix, cfg| {
                if surface == Surface::Dev {
                    search::mount_dev(
                        cfg,
                        prefix,
                        pool.clone(),
                        checker.clone(),
                        observations.clone(),
                    );
                }
            },
        );
    }))
    .await;
    let uri = "/api/v1/dev/search?q=++%E5%A4%A9%E6%B0%97++&type=versions";
    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", "Bearer dev-user"))
            .to_request(),
    )
    .await;
    let status = response.status().as_u16();
    let body = test::read_body(response).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let page: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page["data"]["fallback"], true);
    assert_eq!(page["pagination"]["page_size"], 20);
    let calls = observations.0.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        DeveloperSearchScope {
            tenant_id: tenant,
            org_ids: vec![OWN]
        }
    );
    assert_eq!(calls[0].1.q, "天気");
    assert_eq!(calls[0].1.page, Some(1));
    assert_eq!(calls[0].1.page_size, Some(20));
}
