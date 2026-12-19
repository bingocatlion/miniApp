//! Casbin 权限系统集成测试
//!
//! 测试策略 CRUD、权限验证、角色继承、多租户隔离等场景
//!
//! f2 task 4.2 (CT-04 until f3 provides the seed policies): runs in the default build. Repository tests use a fresh
//! migrated throwaway database (tests/support/pg_test_db.rs; a missing DATABASE_URL fails them). Enforcer tests
//! use the production `casbin/model.conf` with in-test fixture policies, because `casbin/policy.csv` is an
//! example file that is not loaded at runtime and was cleared of IM policies (backend-copy-plan §1).

#[cfg(feature = "diesel-backend")]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[cfg(feature = "diesel-backend")]
use mp_server::repository::diesel_impl::DieselCasbinRepository;
use mp_server::repository::{CasbinFilter, CasbinRepository, CasbinRule};

/// Undoing this conversion restores legacy rows while preserving existing canonical assignments.
#[cfg(feature = "diesel-backend")]
#[test]
fn rolling_back_catalog_subjects_preserves_preexisting_console_roles() {
    use diesel::connection::SimpleConnection;
    use diesel::{Connection, PgConnection};

    let url = pg_test_db::fresh_database_url_before_migration(
        "casbin_subject_upgrade",
        "2026-12-03-000081_0081_casbin_catalog_scope",
    );
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute(
        "INSERT INTO public.casbin_rule (id,ptype,v0,v1,v2) VALUES
            (101,'g','42','legacy_admin','*'),
            (102,'g','u:43','platform_reviewer','*'),
            (103,'g','platform_admin','platform_reviewer','*');",
    )
    .unwrap();
    let up = include_str!(
        "../../../db/migrations/core/2026-12-03-000081_0081_casbin_catalog_scope/up.sql"
    );
    let down = include_str!(
        "../../../db/migrations/core/2026-12-03-000081_0081_casbin_catalog_scope/down.sql"
    );
    conn.transaction(|conn| conn.batch_execute(up)).unwrap();
    conn.batch_execute(
        "DO $$ BEGIN
            ASSERT (SELECT v0 FROM public.casbin_rule WHERE id=101) = 'u:42';
            ASSERT (SELECT v0 FROM public.casbin_rule WHERE id=103) = 'platform_admin';
         END $$;",
    )
    .unwrap();
    conn.transaction(|conn| conn.batch_execute(down)).unwrap();
    conn.batch_execute(
        "DO $$ BEGIN
            ASSERT (SELECT v0 FROM public.casbin_rule WHERE id=101) = '42';
            ASSERT (SELECT v0 FROM public.casbin_rule WHERE id=102) = 'u:43',
                'preexisting canonical binding changed';
         END $$;",
    )
    .unwrap();
}

/// A failed catalog write rolls back the new tenant; a retry seeds its live enforcer.
#[cfg(feature = "diesel-backend")]
#[actix_web::test]
async fn new_tenant_and_policy_catalog_commit_together() {
    use casbin::{CoreApi, DefaultModel, Enforcer};
    use diesel::connection::SimpleConnection;
    use mp_server::models::NewTenant;
    use mp_server::repository::diesel_impl::DieselTenantRepository;
    use mp_server::services::casbin_adapter::DatabaseAdapter;
    use mp_server::services::TenantService;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let pool = pg_test_db::fresh_pool("casbin_new_tenant", 2);
    let tenant_repo = Arc::new(DieselTenantRepository::new(pool.clone()));
    let policy_repo = Arc::new(DieselCasbinRepository::new(pool.clone()));
    let model = DefaultModel::from_file(concat!(env!("CARGO_MANIFEST_DIR"), "/casbin/model.conf"))
        .await
        .unwrap();
    let enforcer = Arc::new(RwLock::new(
        Enforcer::new(model, DatabaseAdapter::new(policy_repo.clone()))
            .await
            .unwrap(),
    ));
    let service = TenantService::new(tenant_repo).with_policy_catalog(enforcer.clone());
    let tenant = NewTenant {
        name: "New catalog tenant".into(),
        domain: "new.catalog.invalid".into(),
        config: None,
        status: Some("active".into()),
    };
    pool.get()
        .unwrap()
        .batch_execute(
            "CREATE FUNCTION public.reject_catalog_fixture() RETURNS trigger LANGUAGE plpgsql AS
            $$ BEGIN RAISE EXCEPTION 'fixture seed write rejected'; END $$;
         CREATE TRIGGER reject_catalog_fixture BEFORE INSERT ON public.casbin_rule
            FOR EACH ROW EXECUTE FUNCTION public.reject_catalog_fixture();",
        )
        .unwrap();
    assert!(service.create_tenant(tenant.clone()).await.is_err());
    assert!(service.get_tenant_by_domain(&tenant.domain).await.is_err());
    pool.get()
        .unwrap()
        .batch_execute(
            "DROP TRIGGER reject_catalog_fixture ON public.casbin_rule;
         DROP FUNCTION public.reject_catalog_fixture();",
        )
        .unwrap();
    let id = service.create_tenant(tenant).await.unwrap();
    let domain = id.to_string();
    assert!(policy_repo
        .load_policies()
        .await
        .unwrap()
        .iter()
        .any(|rule| rule.ptype == "g"
            && rule.v0 == "tenant_owner"
            && rule.v1 == "tenant_admin"
            && rule.v2 == domain));
    assert!(enforcer
        .read()
        .await
        .enforce((
            "tenant_owner",
            domain.as_str(),
            "tenant.settings.update",
            "call"
        ))
        .unwrap());
}

/// PostgreSQL seeds the catalog for the three console audiences and enforces their real method IDs.
#[cfg(feature = "diesel-backend")]
#[actix_web::test]
async fn should_cover_every_method_id_with_at_least_one_role() {
    use casbin::{CoreApi, DefaultModel, Enforcer};
    use mp_server::repository::DatabaseBackend;
    use mp_server::services::casbin::{CasbinService, RoleAssignmentRequest};
    use mp_server::services::casbin_adapter::DatabaseAdapter;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let pool = pg_test_db::fresh_pool("casbin_catalog_seed", 2);
    let repository = Arc::new(DieselCasbinRepository::new(pool));
    let model = DefaultModel::from_file(concat!(env!("CARGO_MANIFEST_DIR"), "/casbin/model.conf"))
        .await
        .unwrap();
    let enforcer = Enforcer::new(model, DatabaseAdapter::new(repository.clone()))
        .await
        .unwrap();
    let enforcer = Arc::new(RwLock::new(enforcer));
    let service = CasbinService::new(enforcer.clone(), repository.clone())
        .with_backend(DatabaseBackend::Diesel);
    let a = "019a0000-0000-7000-8000-000000000009";
    let b = "019a0000-0000-7000-8000-000000000010";
    service.init_platform_policies().await.unwrap();
    service.init_default_policies(a).await.unwrap();
    service.init_default_policies(b).await.unwrap();

    let rules = repository.load_policies().await.unwrap();
    let source: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/product/permissions.json")).unwrap();
    for (method, policy) in source["methods"].as_object().unwrap() {
        if policy["casbin"] == false {
            continue;
        }
        let domain = if method.starts_with("admin.") { "*" } else { a };
        assert!(
            rules
                .iter()
                .any(|r| r.ptype == "p" && r.v1 == domain && r.v2 == *method && r.v3 == "call"),
            "missing catalog policy for {method} in {domain}",
        );
    }

    for (user_id, role, domain) in [
        (81, "developer_account", a),
        (82, "tenant_reviewer", a),
        (83, "platform_admin", "*"),
    ] {
        service
            .assign_role(RoleAssignmentRequest {
                user_id,
                role: role.into(),
                domain: domain.into(),
            })
            .await
            .unwrap();
    }
    let e = enforcer.read().await;
    assert!(e.enforce(("u:81", a, "dev.apps.delete", "call")).unwrap());
    assert!(!e.enforce(("u:81", b, "dev.apps.delete", "call")).unwrap());
    assert!(e
        .enforce(("u:82", a, "tenant.reviews.decide", "call"))
        .unwrap());
    assert!(!e
        .enforce(("u:82", a, "tenant.settings.update", "call"))
        .unwrap());
    assert!(e
        .enforce(("u:83", "*", "admin.analytics.backend.get", "call"))
        .unwrap());
    assert!(!e
        .enforce(("u:82", "*", "admin.analytics.backend.get", "call"))
        .unwrap());
}

/// Up rewrites all known domain columns, leaves wildcard rules intact and down restores tenant names.
#[cfg(feature = "diesel-backend")]
#[test]
fn should_rewrite_domain_to_uuid_and_leave_no_text_domain() {
    use diesel::connection::SimpleConnection;
    use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};

    #[derive(Debug, PartialEq, QueryableByName)]
    struct DomainRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        domain: String,
    }

    let database = pg_test_db::fresh_database_url_before_migration(
        "casbin_domain_upgrade",
        "2026-12-03-000080_0001b_casbin_domain_uuid",
    );
    let mut conn = PgConnection::establish(&database).unwrap();
    let up = include_str!(
        "../../../db/migrations/core/2026-12-03-000080_0001b_casbin_domain_uuid/up.sql"
    );
    let down = include_str!(
        "../../../db/migrations/core/2026-12-03-000080_0001b_casbin_domain_uuid/down.sql"
    );
    conn.batch_execute(
        "INSERT INTO public.tenants (id, name, domain) VALUES
            ('019a0000-0000-7000-8000-000000000001', 'Acme', 'acme.example.com'),
            ('019a0000-0000-7000-8000-000000000002', 'Beta', 'beta.example.com');
         INSERT INTO public.casbin_rule (ptype, v0, v1, v2, v3) VALUES
            ('p', 'tenant_admin', 'acme.example.com', 'tenant.settings.update', 'call'),
            ('g', '42', 'tenant_admin', 'acme.example.com', ''),
            ('g2', 'tenant_owner', 'tenant_admin', 'acme.example.com', ''),
            ('meta', 'domain_title', 'acme.example.com', 'Acme Console', ''),
            ('meta', 'role_title', 'acme.example.com', 'tenant_admin', 'Acme Administrator'),
            ('p', 'tenant_reviewer', '019a0000-0000-7000-8000-000000000002', 'tenant.reviews.decide', 'call'),
            ('p', 'platform_admin', '*', 'admin.tenants.list', 'call'),
            ('g', '99', 'platform_admin', '*', '');",
    )
    .unwrap();
    let read_domains = |conn: &mut PgConnection| {
        diesel::sql_query(
            "SELECT CASE WHEN ptype IN ('g','g2') THEN v2 ELSE v1 END::text AS domain
             FROM public.casbin_rule ORDER BY id",
        )
        .load::<DomainRow>(conn)
        .unwrap()
        .into_iter()
        .map(|row| row.domain)
        .collect::<Vec<_>>()
    };

    conn.batch_execute(
        "INSERT INTO public.tenants (id, name, domain) VALUES
            ('019a0000-0000-7000-8000-000000000003', 'Collision', '019a0000-0000-7000-8000-000000000001');
         INSERT INTO public.casbin_rule (id, ptype, v0, v1, v2, v3) VALUES
            (101, 'p', 'orphan_role', 'default', 'tenant.settings.update', 'call'),
            (102, 'g', '43', 'tenant_admin', '019a0000-0000-7000-8000-000000000001', '');",
    )
    .unwrap();
    let before = read_domains(&mut conn);
    let error = conn
        .transaction(|conn| conn.batch_execute(up))
        .unwrap_err()
        .to_string();
    assert!(error.contains("101 (p, 'default', unmapped)"), "{error}");
    assert!(
        error.contains("102 (g, '019a0000-0000-7000-8000-000000000001', ambiguous)"),
        "{error}"
    );
    assert_eq!(read_domains(&mut conn), before);
    conn.batch_execute("DELETE FROM public.casbin_rule WHERE id IN (101,102)")
        .unwrap();

    conn.transaction(|conn| conn.batch_execute(up))
        .expect("upgrade legacy Casbin domains");
    let acme_uuid = "019a0000-0000-7000-8000-000000000001";
    let beta_uuid = "019a0000-0000-7000-8000-000000000002";
    assert_eq!(
        read_domains(&mut conn),
        [acme_uuid, acme_uuid, acme_uuid, acme_uuid, acme_uuid, beta_uuid, "*", "*"],
    );

    conn.transaction(|conn| conn.batch_execute(down))
        .expect("restore legacy tenant domain names");
    let acme = "acme.example.com";
    assert_eq!(
        read_domains(&mut conn),
        [acme, acme, acme, acme, acme, "beta.example.com", "*", "*"],
    );
}

/// An existing path-based permission still resolves after its stored domain is rewritten.
#[cfg(feature = "diesel-backend")]
#[actix_web::test]
async fn postgres_legacy_http_permission_uses_the_migrated_tenant_uuid() {
    use actix_web::{test, web, FromRequest, HttpMessage};
    use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi, RbacApi};
    use diesel::{sql_query, RunQueryDsl};
    use mp_server::errors::ErrorCode;
    use mp_server::middleware::{AuthenticatedUser, Permission};
    use mp_server::repository::{diesel_impl::DieselTenantRepository, DatabaseBackend};
    use mp_server::services::casbin::{AddPolicyRequest, CasbinService};
    use mp_server::services::TenantService;
    use std::sync::Arc;
    use tokio::sync::RwLock;
    use uuid::Uuid;

    let pool = pg_test_db::fresh_pool("casbin_legacy_http", 1);
    let tenant_id = Uuid::parse_str("019a0000-0000-7000-8000-000000000007").unwrap();
    sql_query("INSERT INTO public.tenants (id,name,domain) VALUES ($1,'Acme','acme.example.com')")
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .execute(&mut pool.get().unwrap())
        .unwrap();
    let repository = Arc::new(DieselCasbinRepository::new(pool.clone()));
    let tenants = TenantService::new(Arc::new(DieselTenantRepository::new(pool)));
    let model = DefaultModel::from_file(concat!(env!("CARGO_MANIFEST_DIR"), "/casbin/model.conf"))
        .await
        .unwrap();
    let mut enforcer = Enforcer::new(model, MemoryAdapter::default())
        .await
        .unwrap();
    enforcer
        .add_policy(vec![
            "tenant_admin".into(),
            tenant_id.to_string(),
            "/api/v1/menu/tree".into(),
            "read".into(),
        ])
        .await
        .unwrap();
    enforcer
        .add_role_for_user("u:42", "tenant_admin", Some(&tenant_id.to_string()))
        .await
        .unwrap();
    let enforcer = Arc::new(RwLock::new(enforcer));
    let policies = CasbinService::new(enforcer.clone(), repository.clone())
        .with_backend(DatabaseBackend::Diesel);
    let req = test::TestRequest::get()
        .uri("/api/v1/menu/tree")
        .app_data(web::Data::new(DatabaseBackend::Diesel))
        .app_data(web::Data::new(Arc::new(tenants)))
        .app_data(web::Data::new(enforcer))
        .to_http_request();
    req.extensions_mut().insert(AuthenticatedUser {
        user_id: 42,
        tenant_id,
    });
    let permission = Permission::extract(&req)
        .await
        .expect("existing tenant can still use a permission after its domain is migrated");
    assert_eq!(permission.domain, tenant_id.to_string());

    policies.init_platform_policies().await.unwrap();
    assert!(policies.list_domains().await.unwrap().is_empty());
    policies
        .init_default_policies(&tenant_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        policies.list_domains().await.unwrap(),
        [tenant_id.to_string()]
    );
    assert!(matches!(
        policies
            .add_policy(AddPolicyRequest {
                subject: "tenant_admin".into(),
                domain: "acme.example.com".into(),
                object: "/api/v1/menu/tree".into(),
                action: "read".into(),
            })
            .await,
        Err(ErrorCode::InvalidParams)
    ));
    assert!(repository
        .load_policies()
        .await
        .unwrap()
        .iter()
        .all(|rule| {
            let domain = if rule.ptype == "p" {
                &rule.v1
            } else {
                &rule.v2
            };
            domain == "*" || *domain == tenant_id.to_string()
        }));
}

// ============================================================================
// CasbinRule 单元测试
// ============================================================================

#[test]
fn test_casbin_rule_new_policy() {
    let rule = CasbinRule::new_policy("admin", "default", "/api/v1/users/*", "read");

    assert_eq!(rule.ptype, "p");
    assert_eq!(rule.v0, "admin");
    assert_eq!(rule.v1, "default");
    assert_eq!(rule.v2, "/api/v1/users/*");
    assert_eq!(rule.v3, "read");
    assert!(rule.v4.is_empty());
    assert!(rule.v5.is_empty());
}

#[test]
fn test_casbin_rule_new_role_assignment() {
    let user_id = "user-123";
    let rule = CasbinRule::new_role_assignment(user_id, "admin", "tenant-1");

    assert_eq!(rule.ptype, "g");
    assert_eq!(rule.v0, user_id);
    assert_eq!(rule.v1, "admin");
    assert_eq!(rule.v2, "tenant-1");
}

#[test]
fn test_casbin_rule_new_role_inheritance() {
    let rule = CasbinRule::new_role_inheritance("admin", "user", "default");

    assert_eq!(rule.ptype, "g2");
    assert_eq!(rule.v0, "admin");
    assert_eq!(rule.v1, "user");
    assert_eq!(rule.v2, "default");
}

#[test]
fn test_casbin_rule_to_vec() {
    let rule = CasbinRule::new_policy("admin", "default", "/api/**", "*");
    let vec = rule.to_vec();

    assert_eq!(vec, vec!["admin", "default", "/api/**", "*"]);
}

// ============================================================================
// Casbin Enforcer 测试 (使用内存模型)
// ============================================================================

#[cfg(test)]
mod enforcer_tests {
    use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi, RbacApi};

    const MODEL_CONF: &str = r#"
[request_definition]
r = sub, dom, obj, act

[policy_definition]
p = sub, dom, obj, act

[role_definition]
g = _, _, _
g2 = _, _, _

[policy_effect]
e = some(where (p.eft == allow))

[matchers]
m = (g(r.sub, p.sub, r.dom) || g2(r.sub, p.sub, r.dom)) && \
    (r.dom == p.dom || p.dom == "*") && \
    keyMatch2(r.obj, p.obj) && \
    (r.act == p.act || p.act == "*" || (p.act == "manage" && (r.act == "read" || r.act == "write" || r.act == "delete" || r.act == "manage")))
"#;

    async fn create_enforcer() -> Enforcer {
        let model = DefaultModel::from_str(MODEL_CONF).await.unwrap();
        let adapter = MemoryAdapter::default();
        Enforcer::new(model, adapter).await.unwrap()
    }

    #[tokio::test]
    async fn test_basic_permission_check() {
        let mut enforcer = create_enforcer().await;

        // 添加策略: admin 角色在 default 域有 /api/v1/users/* 的 read 权限
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/users/*".to_string(),
                "read".to_string(),
            ])
            .await
            .unwrap();

        // 为用户分配角色
        enforcer
            .add_role_for_user("user-123", "admin", Some("default"))
            .await
            .unwrap();

        // 测试权限检查
        let allowed = enforcer
            .enforce(("user-123", "default", "/api/v1/users/456", "read"))
            .unwrap();
        assert!(allowed, "User should have read access to /api/v1/users/456");

        // 测试无权限场景
        let denied = enforcer
            .enforce(("user-123", "default", "/api/v1/users/456", "delete"))
            .unwrap();
        assert!(!denied, "User should not have delete access");
    }

    #[tokio::test]
    async fn test_wildcard_action() {
        let mut enforcer = create_enforcer().await;

        // 添加策略: admin 可以执行任何操作
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("super-user", "admin", Some("default"))
            .await
            .unwrap();

        // 测试各种操作
        assert!(enforcer
            .enforce(("super-user", "default", "/api/v1/users", "read"))
            .unwrap());
        assert!(enforcer
            .enforce(("super-user", "default", "/api/v1/users", "write"))
            .unwrap());
        assert!(enforcer
            .enforce((
                "super-user",
                "default",
                "/api/v1/users/123/profile",
                "delete"
            ))
            .unwrap());
    }

    #[tokio::test]
    async fn test_manage_action_covers_read_write_delete() {
        let mut enforcer = create_enforcer().await;

        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/**".to_string(),
                "manage".to_string(),
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("ops-admin", "admin", Some("default"))
            .await
            .unwrap();

        assert!(enforcer
            .enforce(("ops-admin", "default", "/api/v1/admin/channels", "read"))
            .unwrap());
        assert!(enforcer
            .enforce(("ops-admin", "default", "/api/v1/admin/channels", "write"))
            .unwrap());
        assert!(enforcer
            .enforce(("ops-admin", "default", "/api/v1/admin/channels", "delete"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_multi_tenant_isolation() {
        let mut enforcer = create_enforcer().await;

        // 租户 A 的管理员
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "tenant-a".to_string(),
                "/api/v1/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        // 租户 B 的管理员
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "tenant-b".to_string(),
                "/api/v1/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("user-a", "admin", Some("tenant-a"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("user-b", "admin", Some("tenant-b"))
            .await
            .unwrap();

        // 用户只能访问自己租户的资源
        assert!(enforcer
            .enforce(("user-a", "tenant-a", "/api/v1/users", "read"))
            .unwrap());
        assert!(!enforcer
            .enforce(("user-a", "tenant-b", "/api/v1/users", "read"))
            .unwrap());

        assert!(enforcer
            .enforce(("user-b", "tenant-b", "/api/v1/users", "read"))
            .unwrap());
        assert!(!enforcer
            .enforce(("user-b", "tenant-a", "/api/v1/users", "read"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_super_admin_cross_tenant() {
        let mut enforcer = create_enforcer().await;

        // 超级管理员可以访问任何租户
        // 注意：需要使用 god 直接作为主体，而不是通过角色
        // 因为 g(god, super_admin, tenant-a) 不会匹配 g(god, super_admin, *)
        enforcer
            .add_policy(vec![
                "god".to_string(),
                "*".to_string(),
                "/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        // 超级管理员可以访问任何租户（p.dom == "*" 匹配任何请求域）
        assert!(enforcer
            .enforce(("god", "tenant-a", "/api/v1/users", "delete"))
            .unwrap());
        assert!(enforcer
            .enforce(("god", "tenant-b", "/api/v1/settings", "write"))
            .unwrap());
        assert!(enforcer
            .enforce(("god", "default", "/admin/system", "manage"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_super_admin_via_role_inheritance() {
        let mut enforcer = create_enforcer().await;

        // 使用 g2 角色继承让 super_admin 成为所有域的管理员
        // 首先定义 admin 在各域的权限
        enforcer
            .add_policies(vec![
                vec![
                    "admin".to_string(),
                    "tenant-a".to_string(),
                    "/api/**".to_string(),
                    "*".to_string(),
                ],
                vec![
                    "admin".to_string(),
                    "tenant-b".to_string(),
                    "/api/**".to_string(),
                    "*".to_string(),
                ],
            ])
            .await
            .unwrap();

        // 使用 g2 让 super_admin 继承 admin 角色
        enforcer
            .add_named_grouping_policy(
                "g2",
                vec![
                    "super_admin".to_string(),
                    "admin".to_string(),
                    "tenant-a".to_string(),
                ],
            )
            .await
            .unwrap();
        enforcer
            .add_named_grouping_policy(
                "g2",
                vec![
                    "super_admin".to_string(),
                    "admin".to_string(),
                    "tenant-b".to_string(),
                ],
            )
            .await
            .unwrap();

        // 为用户分配 super_admin 角色
        enforcer
            .add_role_for_user("boss", "super_admin", Some("tenant-a"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("boss", "super_admin", Some("tenant-b"))
            .await
            .unwrap();

        // 验证 boss 可以访问两个租户
        assert!(enforcer
            .enforce(("boss", "tenant-a", "/api/users", "read"))
            .unwrap());
        assert!(enforcer
            .enforce(("boss", "tenant-b", "/api/users", "write"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_keymatch2_patterns() {
        let mut enforcer = create_enforcer().await;

        // 测试各种 keyMatch2 模式
        enforcer
            .add_policies(vec![
                // /users/:id 模式
                vec![
                    "viewer".to_string(),
                    "default".to_string(),
                    "/api/v1/users/:id".to_string(),
                    "read".to_string(),
                ],
                // /users/:id/* 模式
                vec![
                    "editor".to_string(),
                    "default".to_string(),
                    "/api/v1/users/:id/*".to_string(),
                    "write".to_string(),
                ],
                // /** 深度通配符
                vec![
                    "admin".to_string(),
                    "default".to_string(),
                    "/api/v1/**".to_string(),
                    "*".to_string(),
                ],
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("user-1", "viewer", Some("default"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("user-2", "editor", Some("default"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("user-3", "admin", Some("default"))
            .await
            .unwrap();

        // viewer 只能读取单个用户
        assert!(enforcer
            .enforce(("user-1", "default", "/api/v1/users/123", "read"))
            .unwrap());
        assert!(!enforcer
            .enforce(("user-1", "default", "/api/v1/users/123/profile", "read"))
            .unwrap());

        // editor 可以修改用户的子资源
        assert!(enforcer
            .enforce(("user-2", "default", "/api/v1/users/123/profile", "write"))
            .unwrap());
        assert!(enforcer
            .enforce(("user-2", "default", "/api/v1/users/456/settings", "write"))
            .unwrap());

        // admin 可以访问任何资源
        assert!(enforcer
            .enforce(("user-3", "default", "/api/v1/users", "read"))
            .unwrap());
        assert!(enforcer
            .enforce((
                "user-3",
                "default",
                "/api/v1/settings/system/advanced",
                "delete"
            ))
            .unwrap());
    }

    #[tokio::test]
    async fn test_role_management() {
        let mut enforcer = create_enforcer().await;

        // 添加策略
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/admin/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        // 分配角色
        let assigned = enforcer
            .add_role_for_user("user-1", "admin", Some("default"))
            .await
            .unwrap();
        assert!(assigned);

        // 验证角色
        let roles = enforcer.get_roles_for_user("user-1", Some("default"));
        assert!(roles.contains(&"admin".to_string()));

        // 验证权限
        assert!(enforcer
            .enforce(("user-1", "default", "/admin/dashboard", "read"))
            .unwrap());

        // 移除角色
        let removed = enforcer
            .delete_role_for_user("user-1", "admin", Some("default"))
            .await
            .unwrap();
        assert!(removed);

        // 验证权限已移除
        assert!(!enforcer
            .enforce(("user-1", "default", "/admin/dashboard", "read"))
            .unwrap());
    }
}

// ============================================================================
// Repository 集成测试 (需要数据库连接)
// ============================================================================

#[cfg(feature = "diesel-backend")]
mod repository_tests {
    use super::*;

    /// Repository over a fresh migrated database: tests own their rows and never see each other's policies.
    fn test_repository(label: &str) -> DieselCasbinRepository {
        DieselCasbinRepository::new(pg_test_db::fresh_pool(label, 2))
    }

    #[tokio::test]
    async fn test_save_and_load_policies() {
        let repo = test_repository("casbin_save_and_load_policies");

        // 清除现有策略
        let _ = repo.clear_policies().await;

        // 保存策略
        let rule = CasbinRule::new_policy("test-role", "test-domain", "/test/path", "read");
        repo.save_policy(rule.clone()).await.unwrap();

        // 加载策略
        let policies = repo.load_policies().await.unwrap();
        assert!(policies
            .iter()
            .any(|p| p.v0 == "test-role" && p.v2 == "/test/path"));

        // 清理
        repo.remove_policy(rule).await.unwrap();
    }

    #[tokio::test]
    async fn test_role_assignment() {
        let repo = test_repository("casbin_role_assignment");

        let user_id = "test-user-12345";
        let role = "test-admin";
        let domain = "test-domain";

        // 分配角色
        repo.add_role_for_user(user_id, role, domain).await.unwrap();

        // 验证角色
        let roles = repo.get_roles_for_user(user_id, domain).await.unwrap();
        assert!(roles.contains(&role.to_string()));

        // 移除角色
        repo.remove_role_for_user(user_id, role, domain)
            .await
            .unwrap();

        // 验证移除
        let roles = repo.get_roles_for_user(user_id, domain).await.unwrap();
        assert!(!roles.contains(&role.to_string()));
    }

    #[tokio::test]
    async fn test_find_policies_with_filter() {
        let repo = test_repository("casbin_find_policies_with_filter");

        // 保存多个策略
        let rules = vec![
            CasbinRule::new_policy("role-a", "domain-1", "/path-a", "read"),
            CasbinRule::new_policy("role-b", "domain-1", "/path-b", "write"),
            CasbinRule::new_policy("role-a", "domain-2", "/path-c", "read"),
        ];

        for rule in &rules {
            let _ = repo.save_policy(rule.clone()).await;
        }

        // 按域过滤
        let filter = CasbinFilter {
            ptype: Some("p".to_string()),
            domain: Some("domain-1".to_string()),
            ..Default::default()
        };

        let filtered = repo.find_policies(filter).await.unwrap();
        assert!(filtered.iter().all(|p| p.v1 == "domain-1"));

        // 清理
        for rule in rules {
            let _ = repo.remove_policy(rule).await;
        }
    }

    #[tokio::test]
    async fn test_batch_operations() {
        let repo = test_repository("casbin_batch_operations");

        let rules = vec![
            CasbinRule::new_policy("batch-role-1", "batch-domain", "/batch/1", "read"),
            CasbinRule::new_policy("batch-role-2", "batch-domain", "/batch/2", "write"),
            CasbinRule::new_policy("batch-role-3", "batch-domain", "/batch/3", "delete"),
        ];

        // 批量保存
        repo.save_policies(rules.clone()).await.unwrap();

        // 验证
        let filter = CasbinFilter {
            domain: Some("batch-domain".to_string()),
            ..Default::default()
        };
        let loaded = repo.find_policies(filter).await.unwrap();
        assert!(loaded.len() >= 3);

        // 批量删除
        repo.remove_policies(rules).await.unwrap();
    }
}

// ============================================================================
// 生产模型 + 测试夹具策略（CT-04 前半；三 aud 种子策略由 f3 提供后复跑）
// ============================================================================

mod production_model_tests {
    use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi};

    fn crate_file(relative: &str) -> String {
        format!("{}/{relative}", env!("CARGO_MANIFEST_DIR"))
    }

    /// Enforcer over the production `casbin/model.conf` with fixture policies: a platform role bound in the `*`
    /// domain and a tenant role bound to one tenant domain (domains are tenant UUID strings, db/schema.md §1).
    async fn fixture_enforcer() -> Enforcer {
        let model = DefaultModel::from_file(crate_file("casbin/model.conf"))
            .await
            .expect("load production casbin model");
        let mut enforcer = Enforcer::new(model, MemoryAdapter::default())
            .await
            .expect("create enforcer");
        for policy in [
            ["platform_admin", "*", "/api/v1/admin/**", "manage"],
            ["tenant_admin", TENANT_A, "/api/v1/users/**", "manage"],
            ["tenant_admin", TENANT_B, "/api/v1/users/**", "manage"],
        ] {
            enforcer
                .add_policy(policy.iter().map(|v| v.to_string()).collect())
                .await
                .expect("add fixture policy");
        }
        for grouping in [
            ["ops-user", "platform_admin", "*"],
            ["tenant-a-user", "tenant_admin", TENANT_A],
        ] {
            enforcer
                .add_named_grouping_policy("g", grouping.iter().map(|v| v.to_string()).collect())
                .await
                .expect("add fixture role assignment");
        }
        enforcer
    }

    const TENANT_A: &str = "0192f000-0000-7000-8000-00000000000a";
    const TENANT_B: &str = "0192f000-0000-7000-8000-00000000000b";

    #[tokio::test]
    async fn should_allow_tenant_role_only_inside_its_own_domain() {
        let enforcer = fixture_enforcer().await;

        assert!(enforcer
            .enforce(("tenant-a-user", TENANT_A, "/api/v1/users/42", "write"))
            .unwrap());
        assert!(
            !enforcer
                .enforce(("tenant-a-user", TENANT_B, "/api/v1/users/42", "write"))
                .unwrap(),
            "a tenant role must not grant access in another tenant's domain"
        );
        assert!(
            !enforcer
                .enforce(("tenant-a-user", TENANT_A, "/api/v1/admin/tenants", "read"))
                .unwrap(),
            "a tenant role must not reach platform admin routes"
        );
    }

    #[tokio::test]
    async fn should_apply_platform_role_bound_in_wildcard_domain_to_every_tenant() {
        let enforcer = fixture_enforcer().await;

        for domain in [TENANT_A, TENANT_B] {
            assert!(enforcer
                .enforce(("ops-user", domain, "/api/v1/admin/tenants", "delete"))
                .unwrap());
        }
        assert!(
            !enforcer
                .enforce(("ops-user", TENANT_A, "/api/v1/users/42", "read"))
                .unwrap(),
            "the platform role only carries the policies granted to it"
        );
        assert!(!enforcer
            .enforce(("unknown-user", TENANT_A, "/api/v1/admin/tenants", "read"))
            .unwrap());
    }

    #[test]
    fn example_policy_file_has_no_im_policies() {
        // backend-copy-plan §1: casbin/policy.csv is cleared of IM / social policies.
        let policies =
            std::fs::read_to_string(crate_file("casbin/policy.csv")).expect("read policy.csv");
        for line in policies
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
        {
            for im in ["/api/v1/messages", "websocket", "message_admin"] {
                assert!(
                    !line.contains(im),
                    "IM policy left in casbin/policy.csv: {line}"
                );
            }
        }
    }
}
