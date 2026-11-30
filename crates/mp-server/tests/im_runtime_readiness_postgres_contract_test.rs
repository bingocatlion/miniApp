//! Exercises the IM process against a migrated database without runtime schema privileges.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{fs, net::TcpListener, path::Path, process::Stdio, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine};
use diesel::{
    connection::SimpleConnection,
    r2d2::ConnectionManager,
    sql_types::{Bool, Text},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use im_protocol::server::ServerStorage;
use mp_server::{
    db::DbPool,
    messaging::{
        protocol_id_allocator::ProtocolIdAllocator,
        protocol_storage::{build_protocol_storage, ProtocolStorageBackend, ProtocolStorageConfig},
    },
    repository::{
        diesel_impl::PostgresAuthorizationPolicyRepository,
        AuthorizationPolicyEventOutboxRepository, AuthorizationPolicyExpiryRepository,
        AuthorizationPolicyRepository, AuthorizationPolicyScope, DatabaseManager,
    },
    security::kms::{KmsEnvelope, LocalKmsEnvelope},
};
use serde_json::Value;
use tokio::process::{Child, Command};
use uuid::Uuid;

/// Records exactly the migrations applied by the shared PG fixture.
fn record_migrations(admin: &mut PgConnection) {
    admin
        .batch_execute(
            "CREATE TABLE public.__diesel_schema_migrations (
        version varchar(50) PRIMARY KEY, run_on timestamp NOT NULL DEFAULT now()
    );",
        )
        .unwrap();
    for (path, _) in mp_migrations::embedded::EMBEDDED_FILES {
        if let Some((_, version)) = path
            .strip_suffix("/up.sql")
            .and_then(|path| path.split_once('/'))
        {
            let version = version.split_once('_').unwrap().0.replace('-', "");
            diesel::sql_query("INSERT INTO public.__diesel_schema_migrations(version) VALUES ($1)")
                .bind::<Text, _>(version)
                .execute(admin)
                .unwrap();
        }
    }
}

/// Creates a service login with the same runtime memberships as the local Compose fixture.
fn runtime_url(admin: &mut PgConnection, admin_url: &str) -> String {
    let login = format!("im_boot_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         DO $$ DECLARE domain_role text; BEGIN
           FOR domain_role IN SELECT rolname FROM pg_roles
             WHERE rolname LIKE 'mp\\_%\\_app' OR rolname LIKE 'mp\\_%\\_worker'
                OR rolname IN ('ab_im_app', 'ab_im_worker', 'mp_ops_readonly')
           LOOP EXECUTE format('GRANT %I TO {login}', domain_role); END LOOP;
         END $$;
         GRANT SELECT ON public.__diesel_schema_migrations TO {login};"
        ))
        .unwrap();
    let mut url = reqwest::Url::parse(admin_url).unwrap();
    url.set_username(&login).unwrap();
    url.set_password(None).unwrap();
    url.to_string()
}

/// Generates a loopback TLS identity and its trust pin for the test client.
async fn tls_identity(dir: &Path) -> reqwest::Certificate {
    let config = dir.join("tls.conf");
    fs::write(&config, "[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n[dn]\nCN = localhost\n[ext]\nsubjectAltName = IP:127.0.0.1\nbasicConstraints = critical,CA:FALSE\n").unwrap();
    let certificate = dir.join("cert.pem");
    let output = Command::new("openssl")
        .args([
            "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config",
        ])
        .arg(config)
        .arg("-out")
        .arg(&certificate)
        .arg("-keyout")
        .arg(dir.join("tls.key"))
        .output()
        .await
        .expect("openssl in the test environment");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    reqwest::Certificate::from_pem(&fs::read(certificate).unwrap()).unwrap()
}

/// Starts a real platform-authorized IM gateway using an isolated working directory.
async fn serve(dir: &Path, url: &str, tls: bool, deployment: &[(&str, &str)]) -> (Child, u16) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let locales = dir.join("locales");
    fs::create_dir_all(&locales).unwrap();
    for name in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
        fs::copy(repo.join("locales").join(name), locales.join(name)).unwrap();
    }
    let wrapper = dir.join("local-kms.key");
    fs::write(&wrapper, [0x32; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &wrapper).unwrap();
    let envelope = kms
        .wrap("local:im-runtime-test", &[0x41; 32])
        .await
        .unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let log = fs::File::create(dir.join("runtime.log")).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(dir)
        .env("DATABASE_URL", url)
        .env("CASBIN_MODEL_PATH", repo.join("casbin/model.conf"))
        .env("MP_ROLE", "im")
        .env("RUN_MODE", "development")
        .env("KMS_BACKEND", "local")
        .env("KMS_LOCAL_KEY_FILE", wrapper)
        .env("IM_JWT_WRAP_KEY_REF", "local:im-runtime-test")
        .env("JWT_SECRET_IM", STANDARD.encode(envelope))
        .env("PROTOCOL_STORAGE_BACKEND", "postgres")
        .env("UPDATES_STORAGE_BACKEND", "diesel")
        .envs(deployment.iter().copied())
        .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .kill_on_drop(true);
    if tls {
        command
            .env("APP_TLS_ENABLED", "true")
            .env("TLS_CERT_PATH", dir.join("cert.pem"))
            .env("TLS_KEY_PATH", dir.join("tls.key"));
    }
    for name in [
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "LD_LIBRARY_PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    (command.spawn().unwrap(), port)
}

/// Waits for the HTTP endpoint and preserves startup evidence if the process exits early.
async fn readiness(
    dir: &Path,
    child: &mut Child,
    origin: &str,
    client: &reqwest::Client,
) -> (u16, Value) {
    let url = format!("{origin}/api/v1/health/ready");
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                panic!(
                    "IM gateway exited {status}\n{}",
                    fs::read_to_string(dir.join("runtime.log")).unwrap()
                );
            }
            if let Ok(response) = client.get(&url).send().await {
                return (response.status().as_u16(), response.json().await.unwrap());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("gateway readiness responds")
}

/// Checks the service permissions and verifies that the old shadow tables were never created.
fn assert_no_runtime_ddl(runtime: &mut PgConnection) {
    #[derive(QueryableByName)]
    struct Condition {
        #[diesel(sql_type = Bool)]
        matches: bool,
    }
    let row = diesel::sql_query(
        "SELECT NOT has_schema_privilege(current_user, 'public', 'CREATE')
        AND NOT has_schema_privilege(current_user, 'ab_im', 'CREATE')
        AND to_regclass('public.device_ids') IS NULL
        AND to_regclass('public.device_records') IS NULL
        AND to_regclass('public.randoms') IS NULL
        AND to_regclass('public.protocol_id_allocators') IS NULL
        AND to_regclass('public.billing_quotas') IS NULL AS matches",
    )
    .get_result::<Condition>(runtime)
    .unwrap();
    assert!(row.matches);
}

/// Reads a migrated policy as the same restricted service login used for Wire2 authentication.
#[tokio::test]
async fn should_read_authorization_policy_without_schema_create_grants() {
    let url = pg_test_db::fresh_database_url("im_authorization_policy_no_ddl");
    let mut admin = PgConnection::establish(&url).unwrap();
    record_migrations(&mut admin);
    let runtime_url = runtime_url(&mut admin, &url);
    let scoped_url = format!("{runtime_url}&options=-c%20search_path%3Dab_im,public");
    let mut runtime = PgConnection::establish(&scoped_url).unwrap();
    assert_no_runtime_ddl(&mut runtime);

    let tenant_id = Uuid::new_v4();
    let policy_scope = AuthorizationPolicyScope {
        tenant_id,
        app_id: 1,
        user_id: 902,
    };
    admin
        .batch_execute(&format!(
            "INSERT INTO ab_im.authorization_policies
                 (tenant_id, app_id, user_id, authorization_ttl_days, version, updated_by_session_id)
             VALUES ('{tenant_id}', 1, 902, 17, 1, '{}')",
            Uuid::new_v4()
        ))
        .unwrap();
    let pool = DbPool::builder()
        .max_size(1)
        .build(ConnectionManager::new(scoped_url))
        .unwrap();
    let policies = PostgresAuthorizationPolicyRepository::new(pool);
    let policy = policies
        .get(&policy_scope)
        .await
        .unwrap()
        .expect("tenant policy must be visible under RLS");
    assert_eq!(policy.scope, policy_scope);
    assert_eq!(policy.authorization_ttl_days, 17);
    let missing_scope = AuthorizationPolicyScope {
        tenant_id: Uuid::new_v4(),
        ..policy_scope
    };
    assert!(policies.get(&missing_scope).await.unwrap().is_none());
}

/// Polls both queues concurrently and discovers the session written without IM side effects.
#[tokio::test]
async fn should_dispatch_authorization_policies_without_runtime_ddl() {
    let url = pg_test_db::fresh_database_url("im_policy_runtime_no_ddl");
    let mut admin = PgConnection::establish(&url).unwrap();
    record_migrations(&mut admin);
    let login = runtime_url(&mut admin, &url);
    let scoped_url = format!("{login}&options=-c%20search_path%3Dab_im,public");
    let mut runtime = PgConnection::establish(&scoped_url).unwrap();
    assert_no_runtime_ddl(&mut runtime);
    let pool = DbPool::builder()
        .max_size(4)
        .build(ConnectionManager::new(scoped_url))
        .unwrap();
    let policies = PostgresAuthorizationPolicyRepository::new(pool);
    let events = policies.policy_event_outbox_repository();
    let expiry = policies.policy_expiry_repository();
    let scope = AuthorizationPolicyScope {
        tenant_id: Uuid::new_v4(),
        app_id: 1,
        user_id: 904,
    };
    let now = chrono::Utc::now();
    let outcome = policies
        .set_policy_and_revoke_expired_sessions(&scope, None, 1, Uuid::new_v4(), now)
        .await
        .expect("write policy under the restricted login")
        .expect("new scope has no policy");
    assert_eq!(outcome.policy.version, 1);
    assert!(outcome.revoked_sessions.is_empty());

    let session = Uuid::new_v4();
    runtime
        .batch_execute(&format!(
            "BEGIN; SET LOCAL ROLE mp_identity_app;
             SELECT set_config('ab.tenant_id', '{tenant}', true);
             INSERT INTO public.auth_refresh_sessions
                 (token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id,
                  auth_session_id, token_prefix, last_seen_at, expires_at)
             VALUES ('im-expiry-fixture', '{tenant}', 1, 904, 73, 94, '{session}', 'test',
                     now() - interval '2 days', now() + interval '7 days');
             COMMIT;",
            tenant = scope.tenant_id,
        ))
        .unwrap();
    #[derive(QueryableByName)]
    struct QueueState {
        #[diesel(sql_type = Bool)]
        empty: bool,
    }
    let queue = diesel::sql_query(
        "SELECT NOT EXISTS (SELECT 1 FROM ab_im.authorization_policy_expiry) AS empty",
    )
    .get_result::<QueueState>(&mut runtime)
    .unwrap();
    assert!(queue.empty, "the core write leaves expiry scheduling to IM");

    let lease = Duration::from_secs(30);
    let (first, second) = tokio::join!(
        events.claim_due("replica-a", now, lease, 1),
        events.claim_due("replica-b", now, lease, 1),
    );
    let event_claims: Vec<_> = first.unwrap().into_iter().chain(second.unwrap()).collect();
    let [event] = event_claims.as_slice() else {
        panic!("the policy change must be claimed exactly once");
    };
    assert_eq!(event.scope, scope);
    events
        .mark_delivered(
            event.event_id,
            event.lease_owner.as_deref().unwrap(),
            &event.lease_token.unwrap().to_string(),
        )
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        expiry.claim_due("replica-a", now, lease, 1),
        expiry.claim_due("replica-b", now, lease, 1),
    );
    let expiry_claims: Vec<_> = first.unwrap().into_iter().chain(second.unwrap()).collect();
    let [claim] = expiry_claims.as_slice() else {
        panic!("the refresh session must be scheduled and claimed exactly once");
    };
    assert_eq!(claim.scope, scope);
    let retired = expiry.process_claim(claim, now).await.unwrap();
    assert_eq!(retired.revoked_sessions.len(), 1);
    assert_eq!(retired.revoked_sessions[0].auth_session_id, session);
    assert!(retired.next_due_at.is_none());
}

/// Opens shared protocol storage with a restricted caller whose default path omits IM.
#[tokio::test]
async fn should_reopen_shared_migrated_protocol_storage_without_ddl() {
    use mp_im::protocol::storage::open_migrated_postgres;

    // given
    let url = pg_test_db::fresh_database_url("shared_protocol_storage");
    let mut admin = PgConnection::establish(&url).unwrap();
    record_migrations(&mut admin);
    let url = format!(
        "{}&options=-c%20search_path%3Dpublic",
        runtime_url(&mut admin, &url)
    );
    assert_no_runtime_ddl(&mut PgConnection::establish(&url).unwrap());
    admin
        .batch_execute(
            "INSERT INTO ab_im.device_ids(device_id, created_at, updated_at) VALUES (431, 1, 1)",
        )
        .unwrap();

    // when
    let storage = open_migrated_postgres(&url).unwrap();
    assert!(storage.device_id_exists(431).await.unwrap());
    storage.store_device_id(432).await.unwrap();
    drop(storage);

    // then
    let reopened = open_migrated_postgres(&url).unwrap();
    assert!(reopened.device_id_exists(432).await.unwrap());
}

/// Independent allocator instances share the persisted counter under a restricted PostgreSQL login.
#[tokio::test]
async fn should_allocate_distinct_shared_protocol_ids_from_the_persisted_floor() {
    use mp_im::protocol::id_allocator::ProtocolIdAllocator as SharedAllocator;

    // given
    let url = pg_test_db::fresh_database_url("shared_protocol_id_allocator");
    let mut admin = PgConnection::establish(&url).unwrap();
    record_migrations(&mut admin);
    let url = format!(
        "{}&options=-c%20search_path%3Dpublic",
        runtime_url(&mut admin, &url)
    );
    assert_no_runtime_ddl(&mut PgConnection::establish(&url).unwrap());
    admin
        .batch_execute(
            "INSERT INTO ab_im.protocol_id_allocators(app_id, peer_type, next_id, min_id, max_id)
             VALUES (912, 'user', 67000, 65536, 1099511627775)",
        )
        .unwrap();
    let pool = || {
        DbPool::builder()
            .max_size(1)
            .build(ConnectionManager::new(url.clone()))
            .unwrap()
    };
    let first = SharedAllocator::from_postgres(pool());
    let second = SharedAllocator::from_postgres(pool());

    // when
    let (left, right) = tokio::join!(first.allocate_user_id(912), second.allocate_user_id(912));

    // then
    let mut allocated = [left.unwrap(), right.unwrap()];
    allocated.sort_unstable();
    assert_eq!(allocated, [67_000, 67_001]);
    drop((first, second));
    let reopened = SharedAllocator::from_postgres(pool());
    assert_eq!(reopened.allocate_user_id(912).await.unwrap(), 67_002);
    assert_eq!(reopened.allocate_user_id(913).await.unwrap(), 65_536);
}

/// Validates canonical storage, a persisted allocator floor and role-aware process readiness.
#[tokio::test]
async fn should_serve_im_readiness_without_schema_create_grants() {
    let url = pg_test_db::fresh_database_url("im_runtime_no_ddl");
    let mut admin = PgConnection::establish(&url).unwrap();
    record_migrations(&mut admin);
    let runtime_url = runtime_url(&mut admin, &url);
    let unscoped_url = format!("{runtime_url}&options=-c%20search_path%3Dpublic");
    let mut runtime = PgConnection::establish(&unscoped_url).unwrap();
    assert_no_runtime_ddl(&mut runtime);
    admin
        .batch_execute(
            "INSERT INTO ab_im.device_ids(device_id, created_at, updated_at) VALUES (431, 1, 1);
         INSERT INTO ab_im.protocol_id_allocators(app_id, peer_type, next_id, min_id, max_id)
         VALUES (912, 'user', 67000, 65536, 1099511627775);",
        )
        .unwrap();
    let storage = build_protocol_storage(&ProtocolStorageConfig {
        backend: ProtocolStorageBackend::Postgres,
        postgres_url: Some(unscoped_url.clone()),
    })
    .unwrap();
    assert!(storage.device_id_exists(431).await.unwrap());
    storage.store_device_id(432).await.unwrap();
    assert!(storage.device_id_exists(432).await.unwrap());
    let pool = DbPool::builder()
        .max_size(2)
        .build(ConnectionManager::new(unscoped_url.clone()))
        .unwrap();
    let allocator =
        ProtocolIdAllocator::from_database_manager(&DatabaseManager::with_diesel_pool(pool))
            .unwrap();
    allocator.ensure_schema(912).await.unwrap();
    assert_eq!(allocator.allocate_user_id(912).await.unwrap(), 67_000);
    assert_eq!(allocator.allocate_user_id(912).await.unwrap(), 67_001);

    let invalid = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let (mut child, port) = serve(invalid.path(), &unscoped_url, false, &[]).await;
    let (status, body) = readiness(
        invalid.path(),
        &mut child,
        &format!("http://127.0.0.1:{port}"),
        &client,
    )
    .await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(
        body["checks"]["im"]["error"],
        "IM Updates storage unavailable"
    );
    child.kill().await.unwrap();

    let ready = tempfile::tempdir().unwrap();
    let scoped_url = format!("{runtime_url}&options=-c%20search_path%3Dab_im,public");
    let certificate = tls_identity(ready.path()).await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .http1_only()
        .add_root_certificate(certificate)
        .build()
        .unwrap();
    let (mut child, port) = serve(
        ready.path(),
        &scoped_url,
        true,
        &[("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED", "true")],
    )
    .await;
    let origin = format!("https://127.0.0.1:{port}");
    let (status, body) = readiness(ready.path(), &mut child, &origin, &client).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["checks"]["im"]["status"], "ok");
    assert_eq!(body["checks"]["migrations"]["status"], "ok");
    let startup_log = fs::read_to_string(ready.path().join("runtime.log")).unwrap();
    assert!(
        !startup_log.contains("billing sql persistence initialization failed"),
        "the retired configuration must not initialize a quota table"
    );
    let upgrade = client
        .get(format!("{origin}/ws/integrated"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            STANDARD.encode(Uuid::new_v4().as_bytes()),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(upgrade.status(), reqwest::StatusCode::SWITCHING_PROTOCOLS);
    drop(upgrade);
    child.kill().await.unwrap();
    assert_no_runtime_ddl(&mut runtime);
}

/// Replica identities supplied by the deployment must survive as two distinct Redis nodes.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_register_both_im_replicas_in_shared_redis() {
    use mp_infra::{cache::CacheKeyspace, redis_state::RedisStateClient};

    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("start the disposable Redis fixture");
    let url = pg_test_db::fresh_database_url("im_replica_identity");
    let mut admin = PgConnection::establish(&url).unwrap();
    record_migrations(&mut admin);
    let runtime_url = runtime_url(&mut admin, &url);
    let scoped_url = format!("{runtime_url}&options=-c%20search_path%3Dab_im,public");
    let prefix = format!("mp-test-{}:", Uuid::now_v7().simple());
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();

    let mut replicas = Vec::new();
    for uid in [Uuid::new_v4(), Uuid::new_v4()] {
        let dir = tempfile::tempdir().unwrap();
        let (mut child, port) = serve(
            dir.path(),
            &scoped_url,
            false,
            &[
                ("MP_INSTANCE_COUNT", "2"),
                ("CACHE_BACKEND", "redis"),
                ("REDIS_URL", &redis_url),
                ("REDIS_KEY_PREFIX", &prefix),
                ("UPDATES_CLUSTER_TOTAL_SHARDS", "2"),
                ("MP_IM_POD_UID", &uid.to_string()),
                ("SHUTDOWN_DRAIN_SECS", "0"),
                ("SHUTDOWN_TIMEOUT_SECS", "2"),
            ],
        )
        .await;
        let (status, body) = readiness(
            dir.path(),
            &mut child,
            &format!("http://127.0.0.1:{port}"),
            &client,
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["checks"]["im"]["status"], "ok");
        replicas.push((dir, child, port));
    }

    let mut redis = RedisStateClient::open(&redis_url)
        .unwrap()
        .connect()
        .unwrap();
    let nodes = redis
        .hash_entries(&format!("{prefix}im:cluster:nodes"))
        .unwrap();
    assert_eq!(
        nodes.len(),
        2,
        "both ready gateways must have their own Redis node"
    );
    let channel = CacheKeyspace::new("development", Some(&prefix))
        .unwrap()
        .key("mp:im:cluster:push")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while redis.publish(channel.as_str(), b"").unwrap() != 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both ready gateways subscribe to cross-node delivery");

    let tenant = Uuid::new_v4();
    let session = Uuid::new_v4();
    admin
        .batch_execute(&format!(
            "INSERT INTO ab_im.authorization_policies
                (tenant_id, app_id, user_id, authorization_ttl_days, version, updated_by_session_id)
             VALUES ('{tenant}', 1, 906, 1, 1, '{session}');
             INSERT INTO ab_im.authorization_policy_event_outbox
                (event_id, tenant_id, app_id, user_id, policy_version, status, next_attempt_at_ms)
             VALUES ('{session}', '{tenant}', 1, 906, 1, 'pending', 0);
             INSERT INTO public.auth_refresh_sessions
                (token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id,
                 auth_session_id, token_prefix, last_seen_at, expires_at)
             VALUES ('im-replica-expiry-fixture', '{tenant}', 1, 906, 73, 94, '{session}', 'test',
                     now() - interval '2 days', now() + interval '7 days');"
        ))
        .unwrap();
    #[derive(QueryableByName)]
    struct WorkerProgress {
        #[diesel(sql_type = Bool)]
        delivered_and_revoked: bool,
    }
    let worker_progress = format!(
        "SELECT EXISTS (SELECT 1 FROM ab_im.authorization_policy_event_outbox
                        WHERE event_id = '{session}' AND status = 'delivered')
            AND EXISTS (SELECT 1 FROM public.auth_refresh_sessions
                        WHERE auth_session_id = '{session}' AND revoked_at IS NOT NULL)
            AND (SELECT count(*) FROM public.auth_session_outbox
                 WHERE auth_session_id = '{session}' AND status = 'delivered') = 2 AS delivered_and_revoked"
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if diesel::sql_query(&worker_progress)
                .get_result::<WorkerProgress>(&mut admin)
                .unwrap()
                .delivered_and_revoked
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("real replica workers deliver the policy change and expire the core session");
    for (index, (dir, mut child, port)) in replicas.into_iter().enumerate() {
        let address = format!("http://127.0.0.1:{port}");
        assert!(
            nodes.values().any(|entry| entry.contains(&address)),
            "missing {address}"
        );
        if cfg!(unix) {
            assert!(Command::new("kill")
                .args(["-TERM", &child.id().unwrap().to_string()])
                .status()
                .await
                .unwrap()
                .success());
            let status = tokio::time::timeout(Duration::from_secs(15), child.wait())
                .await
                .expect("gateway shutdown completes")
                .unwrap();
            assert!(
                status.success(),
                "gateway shutdown exited {status}\n{}",
                fs::read_to_string(dir.path().join("runtime.log")).unwrap()
            );
            let remaining = redis
                .hash_entries(&format!("{prefix}im:cluster:nodes"))
                .unwrap();
            assert_eq!(remaining.len(), 1 - index, "only this replica unregisters");
            assert!(remaining.values().all(|entry| !entry.contains(&address)));
        } else {
            child.kill().await.unwrap();
        }
    }
}
