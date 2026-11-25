//! Real PostgreSQL contracts for the release snapshot read model.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::collections::HashSet;

use diesel::{connection::SimpleConnection, Connection, PgConnection, RunQueryDsl};
use mp_server::repository::diesel_impl::release_snapshot::{
    load_release_snapshot, ListingState, MiniAppState, TenantState,
};
use uuid::Uuid;

struct App {
    tenant: Uuid,
    app: Uuid,
    approved_host: Uuid,
    requested_host: Uuid,
}

/// Seed a tenant, a miniapp, and host bindings in the migrated schema.
fn seed_app(db: &mut PgConnection, label: &str, owner: i64) -> App {
    let tenant = Uuid::new_v4();
    let app = Uuid::new_v4();
    let org = Uuid::new_v4();
    let approved_host = Uuid::new_v4();
    let requested_host = Uuid::new_v4();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants(id, name, domain, default_locale)
             VALUES ('{tenant}', '{label}', '{label}.example', 'en-US');
         INSERT INTO public.users(id, tenant_id, username, email, password_hash)
             VALUES ({owner}, '{tenant}', 'owner', 'owner@example.test', 'fixture');
         INSERT INTO mp_developer.developer_org(id, tenant_id, org_ref, name, owner_user_id)
             VALUES ('{org}', '{tenant}', '{label}-org', 'Org', {owner});
         INSERT INTO mp_miniapp.miniapp
             (id, tenant_id, org_id, app_id, name, state, listing, capabilities, approved_scopes, min_dimina_version)
             VALUES ('{app}', '{tenant}', '{org}', 'mp_app_{label}', 'Default name', 'active',
                     'listed', '[\"file\",\"store\"]', ARRAY['openid'], '2.0.0');
         INSERT INTO mp_miniapp.miniapp_i18n(miniapp_id, locale, name)
             VALUES ('{app}', 'en-US', 'English name'), ('{app}', 'zh-CN', '中文名称');
         INSERT INTO mp_identity.host_app(id, tenant_id, host_ref, name, platforms)
             VALUES ('{approved_host}', '{tenant}', '{label}-approved', 'Approved', ARRAY['ios']),
                    ('{requested_host}', '{tenant}', '{label}-requested', 'Requested', ARRAY['ios']);
         INSERT INTO mp_release.miniapp_host_binding(tenant_id, miniapp_id, host_app_id, state)
             VALUES ('{tenant}', '{app}', '{approved_host}', 'approved'),
                    ('{tenant}', '{app}', '{requested_host}', 'requested');"
    ))
    .expect("seed miniapp and host bindings");
    App {
        tenant,
        app,
        approved_host,
        requested_host,
    }
}

/// Seed a package, version, and slot, returning the version UUID for bad-link fixtures.
fn seed_release(
    db: &mut PgConnection,
    app: &App,
    slot: &str,
    state: &str,
    code: i64,
    ratio: i32,
    config: &str,
) -> Uuid {
    let package = Uuid::new_v4();
    let version = Uuid::new_v4();
    let App { tenant, app, .. } = app;
    db.batch_execute(&format!(
        "INSERT INTO mp_miniapp.package_artifact
             (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes, main_size_bytes,
              file_count, app_config, pages, uploaded_by)
             VALUES ('{package}', '{tenant}', '{app}', 'packages/{code}.zip', decode(repeat('a', 64), 'hex'),
                     8000, 7000, 2, '{config}', ARRAY['pages/index'], 1);
         INSERT INTO mp_miniapp.miniapp_version
             (id, tenant_id, miniapp_id, version_name, package_id, state, submitted_by)
             VALUES ('{version}', '{tenant}', '{app}', 'v{code}', '{package}', 'online', 1);
         INSERT INTO mp_release.release(tenant_id, miniapp_id, version_id, version_code, slot, state, ratio, created_by)
             VALUES ('{tenant}', '{app}', '{version}', {code}, '{slot}', '{state}', {ratio}, 1);"
    ))
    .expect("seed release");
    version
}

/// Use a real login inheriting solely the distribution application role.
fn distribution_login(url: &str, db: &mut PgConnection) -> PgConnection {
    let role = format!("dist_snapshot_{}", Uuid::new_v4().simple());
    db.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS; GRANT mp_dist_app TO {role}"
    ))
    .expect("create restricted application login");
    let mut url = reqwest::Url::parse(url).unwrap();
    url.set_username(&role).unwrap();
    url.set_password(None).unwrap();
    PgConnection::establish(url.as_str()).expect("connect as restricted distribution login")
}

/// Read actual projections with the deployment's distribution privileges and tenant RLS.
#[test]
fn should_return_only_own_tenant_rows_under_rls() {
    let url = pg_test_db::fresh_database_url("release_snapshot");
    let mut admin = PgConnection::establish(&url).unwrap();
    let a = seed_app(&mut admin, "a", 73001);
    let b = seed_app(&mut admin, "b", 73002);
    seed_release(&mut admin, &a, "stable", "active", 2100, 100, "{}");
    seed_release(
        &mut admin,
        &a,
        "candidate",
        "active",
        2101,
        35,
        r#"{"app":{"ext":{"minDiminaVersion":"2.0.0"}}}"#,
    );
    seed_release(&mut admin, &a, "stable", "superseded", 2102, 100, "{}");
    seed_release(&mut admin, &b, "stable", "active", 2200, 100, "{}");
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_release.miniapp_host_binding(tenant_id, miniapp_id, host_app_id, state)
         VALUES ('{}', '{}', '{}', 'approved')",
            a.tenant, a.app, b.approved_host
        ))
        .unwrap();

    let mut reader = distribution_login(&url, &mut admin);
    let own = load_release_snapshot(&mut reader, a.tenant, a.app)
        .expect("read under distribution role")
        .expect("own app");
    assert_eq!(own.tenant_id, a.tenant);
    assert_eq!(own.miniapp_id, a.app);
    assert_eq!(own.state, MiniAppState::Active);
    assert_eq!(own.tenant_state, TenantState::Active);
    assert_eq!(own.listing, ListingState::Listed);
    assert_eq!(own.default_locale, "en-US");
    assert_eq!(own.default_name, "Default name");
    assert_eq!(own.i18n_names["zh-CN"], "中文名称");
    assert_eq!(own.capabilities, ["file", "store"]);
    assert_eq!(own.approved_scopes, ["openid"]);
    assert_eq!(own.host_ids, HashSet::from([a.approved_host]));
    assert!(!own.host_ids.contains(&a.requested_host));
    let stable = own.stable.unwrap();
    assert_eq!(stable.version_code, 2100);
    assert_eq!(stable.version_name, "v2100");
    assert_eq!(stable.storage_key, "packages/2100.zip");
    assert_eq!(stable.sha256, "a".repeat(64));
    assert_eq!(stable.size, 8000);
    assert_eq!(stable.min_dimina, None);
    let candidate = own.candidate.unwrap();
    assert_eq!(candidate.version_code, 2101);
    assert_eq!(candidate.ratio, 35);
    assert_eq!(candidate.min_dimina, Some("2.0.0".parse().unwrap()));
    assert!(load_release_snapshot(&mut reader, a.tenant, b.app)
        .unwrap()
        .is_none());
    assert_eq!(
        load_release_snapshot(&mut reader, b.tenant, b.app)
            .unwrap()
            .unwrap()
            .stable
            .unwrap()
            .version_code,
        2200
    );
    assert!(reader
        .batch_execute("SELECT app_secret_hash FROM mp_miniapp.miniapp")
        .is_err());
    assert!(reader
        .batch_execute("UPDATE mp_release.release SET ratio = 100")
        .is_err());
    // The tenant setting must be scoped to the SELECT transaction, even for unpooled reuse.
    let visible = diesel::sql_query("SELECT id FROM mp_miniapp.miniapp")
        .execute(&mut reader)
        .unwrap();
    assert_eq!(visible, 0);
}

/// Keep a miniapp visible without publishable slots and fail closed on malformed package versions.
#[test]
fn should_keep_unreleased_apps_and_reject_invalid_slot_metadata() {
    let url = pg_test_db::fresh_database_url("snapshot_slots");
    let mut admin = PgConnection::establish(&url).unwrap();
    let app = seed_app(&mut admin, "fixture", 73001);
    let mut reader = distribution_login(&url, &mut admin);
    let snapshot = load_release_snapshot(&mut reader, app.tenant, app.app)
        .unwrap()
        .unwrap();
    assert!(snapshot.stable.is_none() && snapshot.candidate.is_none());

    let foreign = seed_app(&mut admin, "foreign", 73002);
    let version = seed_release(&mut admin, &foreign, "stable", "active", 2300, 100, "{}");
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_release.release(tenant_id, miniapp_id, version_id, slot, created_by)
         VALUES ('{}', '{}', '{version}', 'stable', 1)",
            app.tenant, app.app,
        ))
        .unwrap();
    assert!(load_release_snapshot(&mut reader, app.tenant, app.app)
        .unwrap()
        .unwrap()
        .stable
        .is_none());

    seed_release(
        &mut admin,
        &app,
        "candidate",
        "active",
        2301,
        15,
        r#"{"app":{"ext":{"minDiminaVersion":"bad"}}}"#,
    );
    assert!(load_release_snapshot(&mut reader, app.tenant, app.app).is_err());
}
