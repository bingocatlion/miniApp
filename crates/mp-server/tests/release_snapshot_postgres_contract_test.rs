//! Real PostgreSQL contracts for the release snapshot read model.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::collections::HashSet;

#[cfg(feature = "redis-cache")]
#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
#[cfg(feature = "redis-cache")]
use mp_server::{
    db::DbPool, middleware::TenantContext, monitoring::SystemMetrics,
    services::snapshot_reader::SnapshotReader,
};
#[cfg(feature = "redis-cache")]
use std::{sync::Arc, time::Duration};

use diesel::{connection::SimpleConnection, Connection, PgConnection, RunQueryDsl};
use mp_server::repository::diesel_impl::release_snapshot::{
    load_launch_runtime_settings, load_release_snapshot, LaunchAllowedDomains, ListingState,
    MiniAppState, TenantState,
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
fn distribution_url(url: &str, db: &mut PgConnection) -> reqwest::Url {
    let role = format!("dist_snapshot_{}", Uuid::new_v4().simple());
    db.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS; GRANT mp_dist_app TO {role}"
    ))
    .expect("create restricted application login");
    let mut url = reqwest::Url::parse(url).unwrap();
    url.set_username(&role).unwrap();
    url.set_password(None).unwrap();
    url
}

/// Checks canonical app identity, package entry precedence and OAuth environment isolation.
#[test]
fn should_read_launch_runtime_settings_for_the_scoped_version_and_environment() {
    // given
    let database_url = pg_test_db::fresh_database_url("launch_runtime_settings");
    let mut admin = PgConnection::establish(&database_url).unwrap();
    let app = seed_app(&mut admin, "launchconfig", 73411);
    let other = seed_app(&mut admin, "otherlaunch", 73412);
    let selected_version = seed_release(
        &mut admin,
        &app,
        "candidate",
        "active",
        7_101,
        100,
        r#"{"app":{"entryPagePath":"pages/welcome"}}"#,
    );
    seed_release(&mut admin, &app, "stable", "active", 7_102, 100, "{}");
    seed_release(&mut admin, &other, "stable", "active", 7_103, 100, "{}");
    let App {
        tenant,
        app: miniapp,
        ..
    } = app;
    admin
        .batch_execute(&format!(
            "UPDATE mp_miniapp.package_artifact
                SET pages = ARRAY['pages/index', 'pages/welcome']
              WHERE id = (SELECT package_id FROM mp_miniapp.miniapp_version
                          WHERE id = '{selected_version}');
             INSERT INTO mp_auth.oauth_client
                 (tenant_id, miniapp_id, environment, client_id, allowed_domains)
             VALUES ('{tenant}', '{miniapp}', 'production', 'launch-prod',
                     '{{\"request\":[\"api.example.test\"]}}'),
                    ('{tenant}', '{miniapp}', 'sandbox', 'launch-sandbox',
                     '{{\"socket\":[\"ws.example.test\"]}}');"
        ))
        .unwrap();
    let restricted_url = distribution_url(&database_url, &mut admin);
    let mut reader = PgConnection::establish(restricted_url.as_str()).unwrap();

    // when
    let production =
        load_launch_runtime_settings(&mut reader, tenant, miniapp, Some(7_101), "production")
            .unwrap()
            .unwrap();

    // then
    assert_eq!(production.app_id, "mp_app_launchconfig");
    assert_eq!(production.entry_path.as_deref(), Some("pages/welcome"));
    assert_eq!(
        production.allowed_domains,
        LaunchAllowedDomains {
            request: vec!["api.example.test".into()],
            ..Default::default()
        }
    );
    let sandbox =
        load_launch_runtime_settings(&mut reader, tenant, miniapp, Some(7_102), "sandbox")
            .unwrap()
            .unwrap();
    assert_eq!(sandbox.entry_path.as_deref(), Some("pages/index"));
    assert_eq!(
        sandbox.allowed_domains,
        LaunchAllowedDomains {
            socket: vec!["ws.example.test".into()],
            ..Default::default()
        }
    );
    let wrong_release =
        load_launch_runtime_settings(&mut reader, tenant, miniapp, Some(7_103), "production")
            .unwrap()
            .unwrap();
    assert_eq!(wrong_release.entry_path, None);
    assert!(load_launch_runtime_settings(
        &mut reader,
        other.tenant,
        miniapp,
        Some(7_101),
        "production"
    )
    .unwrap()
    .is_none());
}

/// MF-06 uses the distribution read model and the standard HTTP error envelope.
#[actix_web::test]
async fn should_return_not_in_rollout_when_no_stable_and_not_bucketed() {
    use actix_web::{body::to_bytes, http::StatusCode, ResponseError};
    use mp_server::services::manifest_release::select_manifest_slot;

    let url = pg_test_db::fresh_database_url("manifest_slot");
    let mut admin = PgConnection::establish(&url).unwrap();
    let app = seed_app(&mut admin, "rollout", 73201);
    seed_release(&mut admin, &app, "candidate", "active", 2101, 20, "{}");
    let mut reader = PgConnection::establish(distribution_url(&url, &mut admin).as_str()).unwrap();
    let snapshot = load_release_snapshot(&mut reader, app.tenant, app.app)
        .unwrap()
        .unwrap();
    assert!(snapshot.stable.is_none());

    let find_device = |bucket_number| {
        (0..=u16::MAX)
            .map(|index| {
                let mut hash = [0xa5; 32];
                hash[..2].copy_from_slice(&index.to_le_bytes());
                hash
            })
            .find(|hash| mp_dist::bucketing::bucket(hash, app.app) == bucket_number)
            .expect("a device at the rollout threshold")
    };
    assert_eq!(
        select_manifest_slot(&snapshot, &find_device(19))
            .unwrap()
            .version_code,
        2101
    );
    let excluded = select_manifest_slot(&snapshot, &find_device(20)).unwrap_err();
    let response = excluded.error_response();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body()).await.unwrap()).unwrap();
    assert_eq!(body["code"], 3302);
    assert_eq!(body["details"]["reason"], "not_in_bucket");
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

    let mut reader = PgConnection::establish(distribution_url(&url, &mut admin).as_str()).unwrap();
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
    let mut reader = PgConnection::establish(distribution_url(&url, &mut admin).as_str()).unwrap();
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

/// Check PG authority, Redis TTL and invalidation of another reader's process cache.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_read_both_cache_levels_and_evict_peer_after_invalidation() {
    use diesel::r2d2::{ConnectionManager, Pool};
    use mp_infra::{
        cache::{CacheClient, CacheKeyspace},
        redis_state::RedisStateClient,
    };

    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let url = pg_test_db::fresh_database_url("release_snapshot_cache");
    let mut admin = PgConnection::establish(&url).unwrap();
    let a = seed_app(&mut admin, "a", 73001);
    let b = seed_app(&mut admin, "b", 73002);
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(
            distribution_url(&url, &mut admin).as_str(),
        ))
        .unwrap();
    let prefix = format!("mp:test:snapshots:{}:", Uuid::new_v4());
    let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    let redis = CacheClient::open(&redis_url, keys).unwrap();
    let metrics = Arc::new(SystemMetrics::default());
    let reader = SnapshotReader::new(pool.clone()).with_redis(redis.clone(), metrics.clone());
    let peer = SnapshotReader::new(pool.clone()).with_redis(redis.clone(), metrics.clone());
    let mut subscription = peer.subscribe_invalidations().await.unwrap().unwrap();
    let a_context = request_context(a.tenant);
    let b_context = request_context(b.tenant);
    let mut inspect = RedisStateClient::open(&redis_url)
        .unwrap()
        .connect()
        .unwrap();
    let key = format!("{prefix}{}:manifest:{}", a.tenant, a.app);
    let foreign_key = format!("{prefix}{}:manifest:{}", b.tenant, a.app);

    let initial = reader.read(&a_context, a.app).await.unwrap().unwrap();
    assert_eq!(initial.default_name, "Default name");
    assert!((290..=300).contains(&inspect.ttl(&key).unwrap()));
    assert!(reader.read(&b_context, a.app).await.unwrap().is_none());
    assert!(!inspect.exists(&foreign_key).unwrap());
    // A valid serialized value cached under the wrong tenant is discarded.
    let encoded = serde_json::to_vec(initial.as_ref()).unwrap();
    let mut connection = redis.connect().await.unwrap();
    connection
        .set(
            &format!("mp:{}:manifest:{}", b.tenant, a.app),
            &encoded,
            Some(300),
        )
        .await
        .unwrap();
    let cold_peer = SnapshotReader::new(pool).with_redis(redis, metrics.clone());
    assert!(cold_peer.read(&b_context, a.app).await.unwrap().is_none());

    admin
        .batch_execute(&format!(
            "UPDATE mp_miniapp.miniapp SET name = 'Published name' WHERE id = '{}'",
            a.app,
        ))
        .unwrap();

    assert_eq!(
        peer.read(&a_context, a.app)
            .await
            .unwrap()
            .unwrap()
            .default_name,
        "Default name"
    );
    inspect.delete(&key).unwrap();
    let local = reader.read(&a_context, a.app).await.unwrap().unwrap();
    assert!(std::sync::Arc::ptr_eq(&local, &initial));
    inspect.set_bytes(&key, &encoded).unwrap();
    inspect.set_expiry(&key, 300).unwrap();

    let sibling = reader.read(&b_context, b.app).await.unwrap().unwrap();
    let sibling_key = format!("{prefix}{}:manifest:{}", b.tenant, b.app);
    reader.invalidate_tenant(a.tenant).await.unwrap();
    assert!(!inspect.exists(&key).unwrap());
    assert!(inspect.exists(&sibling_key).unwrap());
    assert!(Arc::ptr_eq(
        &reader.read(&b_context, b.app).await.unwrap().unwrap(),
        &sibling
    ));
    assert!(
        tokio::time::timeout(Duration::from_secs(2), subscription.apply_next())
            .await
            .unwrap()
            .unwrap()
    );
    let updated = peer.read(&a_context, a.app).await.unwrap().unwrap();
    assert_eq!(updated.default_name, "Published name");
    assert!((290..=300).contains(&inspect.ttl(&key).unwrap()));
}

/// A restricted database pool and a disposable connection to real Redis.
#[cfg(feature = "redis-cache")]
async fn cache_failure_fixture(
    label: &str,
) -> (
    PgConnection,
    String,
    DbPool,
    App,
    fixture_proxy::FixtureProxy,
) {
    use diesel::r2d2::{ConnectionManager, Pool};

    let url = pg_test_db::fresh_database_url(label);
    let mut admin = PgConnection::establish(&url).unwrap();
    let app = seed_app(&mut admin, "a", 73001);
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(
            distribution_url(&url, &mut admin).as_str(),
        ))
        .unwrap();
    let redis_url =
        reqwest::Url::parse(&std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture"))
            .unwrap();
    let upstream = (
        redis_url.host_str().unwrap(),
        redis_url.port().unwrap_or(6379),
    );
    let mut addresses = tokio::net::lookup_host(upstream).await.unwrap();
    let proxy = fixture_proxy::FixtureProxy::start(addresses.next().unwrap()).await;
    (admin, url, pool, app, proxy)
}

/// Open a cache client through the isolated fixture proxy.
#[cfg(feature = "redis-cache")]
fn proxied_cache(proxy: &fixture_proxy::FixtureProxy) -> mp_infra::cache::CacheClient {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    let prefix = format!("mp:test:snapshot-failure:{}:", Uuid::new_v4());
    CacheClient::open(
        &format!("redis://{}", proxy.address),
        CacheKeyspace::new("test", Some(&prefix)).unwrap(),
    )
    .unwrap()
}

/// Use the request tenant consistently across cache and database reads.
#[cfg(feature = "redis-cache")]
fn request_context(tenant_id: Uuid) -> TenantContext {
    TenantContext {
        tenant_id,
        tenant_domain: "example.test".into(),
        tenant_status: "active".into(),
        is_system_admin: false,
    }
}

/// Read the public Prometheus response from the shared process registry.
#[cfg(feature = "redis-cache")]
async fn metrics_text(metrics: &SystemMetrics) -> String {
    let response = metrics.metrics_endpoint().await;
    String::from_utf8(
        actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

/// After losing Redis, a cold reader returns the latest committed row and counts one GET error.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_read_latest_snapshot_and_count_get_when_redis_disconnects() {
    let (mut admin, _url, pool, app, proxy) =
        cache_failure_fixture("snapshot_get_disconnect").await;
    let client = proxied_cache(&proxy);
    let context = request_context(app.tenant);
    let metrics = Arc::new(SystemMetrics::default());
    let warm = SnapshotReader::new(pool.clone()).with_redis(client.clone(), metrics.clone());
    assert_eq!(
        warm.read(&context, app.app)
            .await
            .unwrap()
            .unwrap()
            .default_name,
        "Default name"
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_miniapp.miniapp SET name = 'Authoritative name' WHERE id = '{}'",
            app.app,
        ))
        .unwrap();

    proxy.stop().await;
    let cold = SnapshotReader::new(pool).with_redis(client, metrics.clone());
    assert_eq!(
        cold.read(&context, app.app)
            .await
            .unwrap()
            .unwrap()
            .default_name,
        "Authoritative name"
    );
    cold.read(&context, app.app).await.unwrap().unwrap();
    let text = metrics_text(&metrics).await;
    assert!(
        text.lines()
            .any(|line| line == r#"mp_cache_errors_total{op="get"} 1"#),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|line| line == r#"mp_cache_errors_total{op="set"} 0"#),
        "{text}"
    );
}

/// Redis may also disconnect after a cache miss while PostgreSQL is still reading.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_return_postgres_snapshot_and_count_set_when_redis_disconnects_during_load() {
    use diesel::{sql_types::Bool, QueryableByName};
    #[derive(QueryableByName)]
    struct Ready {
        #[diesel(sql_type = Bool)]
        ready: bool,
    }

    let (mut admin, url, pool, app, proxy) = cache_failure_fixture("snapshot_set_disconnect").await;
    let client = proxied_cache(&proxy);
    let context = request_context(app.tenant);
    let metrics = Arc::new(SystemMetrics::default());
    let reader = SnapshotReader::new(pool).with_redis(client, metrics.clone());
    admin
        .batch_execute("BEGIN; LOCK TABLE mp_miniapp.miniapp IN ACCESS EXCLUSIVE MODE")
        .unwrap();

    let read = tokio::spawn(async move { reader.read(&context, app.app).await.unwrap().unwrap() });
    let mut monitor = PgConnection::establish(&url).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let blocked = diesel::sql_query(
                "SELECT EXISTS (
                   SELECT FROM pg_stat_activity WHERE datname = current_database()
                    AND usename LIKE 'dist_snapshot_%' AND wait_event_type = 'Lock'
                    AND query LIKE '%jsonb_build_object%'
                 ) AS ready",
            )
            .get_result::<Ready>(&mut monitor)
            .unwrap();
            if blocked.ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("PG read blocked after a Redis miss");
    proxy.stop().await;
    admin.batch_execute("COMMIT").unwrap();

    let snapshot = read.await.unwrap();
    assert_eq!(snapshot.default_name, "Default name");
    let text = metrics_text(&metrics).await;
    assert!(
        text.lines()
            .any(|line| line == r#"mp_cache_errors_total{op="set"} 1"#),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|line| line == r#"mp_cache_errors_total{op="get"} 0"#),
        "{text}"
    );
}
