//! Real PostgreSQL contracts for transactional host registration and credential creation.
#![cfg(feature = "diesel-backend")]

#[cfg(feature = "redis-cache")]
#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection, sql_types::Bool, Connection, PgConnection, QueryableByName,
    RunQueryDsl,
};
use mp_server::{
    db::DbPool,
    errors::ErrorCode,
    repository::{
        diesel_impl::host_app::DieselHostAppRepository, HostAppRepository, RepositoryError,
    },
    security::kms::LocalKmsEnvelope,
    services::host_app::{CreateHostApp, HostAppService},
};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(0x4_2001);
const OTHER: Uuid = Uuid::from_u128(0x4_2002);
const KEY_REF: &str = "local:host-service-fixture";

/// Seed two tenants and use a non-owner application login for the service pool.
fn fixture(label: &str) -> (PgConnection, DbPool, Arc<LocalKmsEnvelope>) {
    let database = pg_test_db::fresh_database_url(label);
    fixture_in(&database)
}

/// Prepare a restricted service login on the supplied isolated database.
fn fixture_in(database: &str) -> (PgConnection, DbPool, Arc<LocalKmsEnvelope>) {
    let mut admin = PgConnection::establish(database).unwrap();
    admin
        .batch_execute(&format!(
            "INSERT INTO public.tenants(id, name, domain, state) VALUES
           ('{TENANT}', 'Fixture A', 'service-a.test', 'active'),
           ('{OTHER}', 'Fixture B', 'service-b.test', 'active');"
        ))
        .unwrap();
    let pool = scoped_pool(&mut admin, database, "host_service", "mp_identity_app", 4);
    let key_dir = tempfile::tempdir().unwrap();
    let path = key_dir.path().join("kms.key");
    std::fs::write(&path, [0x53; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &path).unwrap());
    (admin, pool, kms)
}

/// Open a restricted login with exactly the roles exercised by a fixture.
fn scoped_pool(
    admin: &mut PgConnection,
    database: &str,
    prefix: &str,
    fixture_roles: &str,
    max_size: u32,
) -> DbPool {
    let role = format!("{prefix}_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT {fixture_roles} TO {role};"
        ))
        .unwrap();
    let mut url = reqwest::Url::parse(database).unwrap();
    url.set_username(&role).unwrap();
    url.set_password(None).unwrap();
    DbPool::builder()
        .max_size(max_size)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap()
}

/// Valid host registration input with no caller-supplied identity.
fn profile(name: &str) -> CreateHostApp {
    CreateHostApp {
        name: name.into(),
        platforms: vec!["ios".into()],
        bundle_ids: json!({"ios": "test.fixture"}),
        user_source: "host".into(),
    }
}

#[derive(QueryableByName)]
struct StateCheck {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// The search route calls its query backend only with the verified host and tenant.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_bind_distribution_search_to_the_signed_host() {
    use actix_web::{test, web, App, HttpMessage, HttpRequest};
    use mp_contract::{server::Handle, DistSearch, DistSearchRequest, DistSearchResponse};
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        config::DistConfig,
        errors::JsonApiError,
        middleware::{rate_limit::dist_rate_limit::DistRateLimit, TenantContext},
        monitoring::SystemMetrics,
        security::host_signature::{sign, HostSignatureRequest},
        services::host_app::HostKeyEnvironment::Production,
        surfaces::{
            self,
            host_signature::{HostContext, HostSignatureMiddleware},
        },
        worker::SystemClock,
    };

    type Observed = (Uuid, Uuid, String, Option<i64>);
    #[derive(Clone)]
    struct ObserveSearch(Arc<std::sync::Mutex<Vec<Observed>>>);

    impl Handle<DistSearch> for ObserveSearch {
        type Error = JsonApiError;

        /// Records the verified scope and the normalized query received by the backend.
        async fn handle(
            &self,
            req: HttpRequest,
            _path: Vec<String>,
            input: DistSearchRequest,
        ) -> Result<DistSearchResponse, Self::Error> {
            let context = req.extensions();
            let tenant = context.get::<TenantContext>().unwrap().tenant_id;
            let host = context.get::<HostContext>().unwrap().host_app_id;
            self.0
                .lock()
                .unwrap()
                .push((tenant, host, input.q, input.limit));
            Ok(DistSearchResponse {
                items: Vec::new(),
                next_cursor: None,
            })
        }
    }

    const PATH: &str = "/v1/dist/search";
    let database = pg_test_db::fresh_database_url("dist_search_scope");
    let (mut admin, pool, kms) = fixture_in(&database);
    let identity = HostAppService::new(
        pool,
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    let host = identity
        .create(TENANT, profile("search-host"))
        .await
        .unwrap();
    let other = identity.create(OTHER, profile("other-host")).await.unwrap();
    let key = identity
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let other_key = identity
        .create_key(OTHER, other.id, Production)
        .await
        .unwrap();
    let dist = scoped_pool(&mut admin, &database, "dist_search", "mp_dist_app", 2);
    let signature = HostSignatureMiddleware::new(dist, kms, KEY_REF, Arc::new(SystemClock), 300);
    let quota = DistRateLimit::from_env(&DistConfig::default(), Arc::new(SystemMetrics::default()))
        .unwrap();
    let observations = ObserveSearch(Arc::default());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(signature))
            .app_data(web::Data::new(quota))
            .service(web::scope("/v1/dist").configure(|cfg| {
                surfaces::search::mount_dist(cfg, "/v1/dist", observations.clone())
            }))
            .default_service(web::to(surfaces::not_mounted)),
    )
    .await;
    let timestamp = chrono::Utc::now().timestamp().to_string();
    let material = derive_sign_key(&key.key.host_key, key.secret.expose().as_str());
    let signature_for = |query: &str| {
        sign(
            &material,
            &HostSignatureRequest {
                method: "GET",
                path: PATH,
                query,
                timestamp: &timestamp,
                body: b"",
            },
        )
        .unwrap()
    };

    let unsigned = test::TestRequest::get()
        .uri(&format!("{PATH}?q=maps"))
        .to_request();
    let body: serde_json::Value = test::call_and_read_body_json(&app, unsigned).await;
    assert_eq!(body["code"], 3400);

    let query = format!("host={}&q=maps", other_key.key.host_key);
    let mismatch = test::TestRequest::get()
        .uri(&format!("{PATH}?{query}"))
        .insert_header(("x-host-key", key.key.host_key.as_str()))
        .insert_header(("x-host-ts", timestamp.as_str()))
        .insert_header(("x-host-sign", signature_for(&query)))
        .to_request();
    let body: serde_json::Value = test::call_and_read_body_json(&app, mismatch).await;
    assert_eq!(body["code"], 3401);

    let request = |terms: &str| {
        let query = format!("host={}&ts={timestamp}&{terms}", key.key.host_key);
        test::TestRequest::get()
            .uri(&format!("{PATH}?{query}&sign={}", signature_for(&query)))
            .insert_header(("X-Tenant-Id", OTHER.to_string()))
            .to_request()
    };
    let invalid: serde_json::Value =
        test::call_and_read_body_json(&app, request("q=maps&limit=101")).await;
    assert_eq!(invalid["code"], 1001);
    assert!(observations.0.lock().unwrap().is_empty());
    let allowed: serde_json::Value =
        test::call_and_read_body_json(&app, request("q=+%E5%A4%A9%E6%B0%97+")).await;
    assert_eq!(allowed["code"], 0);
    assert!(allowed["data"]["next_cursor"].is_null());
    assert_eq!(
        *observations.0.lock().unwrap(),
        [(TENANT, host.id, "天気".into(), Some(20))]
    );
}

/// Lifecycle actions commit masked audit metadata, and an audit failure rolls back rotation.
#[actix_web::test]
async fn should_audit_host_and_key_changes_without_recording_credentials() {
    use diesel::sql_types::{Jsonb, Uuid as SqlUuid};
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::services::host_app::HostKeyEnvironment::Production;
    use serde_json::Value;

    #[derive(QueryableByName)]
    struct AuditRow {
        #[diesel(sql_type = Jsonb)]
        event: Value,
    }

    let log = tempfile::NamedTempFile::new().unwrap();
    let sink = log.reopen().unwrap();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .with_writer(std::sync::Mutex::new(sink))
            .finish(),
    )
    .unwrap();
    let (mut owner, pool, kms) = fixture("host_lifecycle_audit");
    let repo = Arc::new(DieselHostAppRepository);
    let service = HostAppService::new(pool, repo.clone(), kms, KEY_REF);
    let host = service
        .create(TENANT, profile("audited host"))
        .await
        .unwrap();
    let first = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let audit = |conn: &mut PgConnection| {
        diesel::sql_query(
            "SELECT jsonb_build_object('action',action,'resource',resource_ref,
                      'before',before,'after',after) AS event
             FROM mp_audit.audit_log WHERE tenant_id=$1 ORDER BY id",
        )
        .bind::<SqlUuid, _>(TENANT)
        .load::<AuditRow>(conn)
        .unwrap()
        .into_iter()
        .map(|row| row.event)
        .collect::<Vec<_>>()
    };
    let rows = audit(&mut owner);
    assert_eq!(
        rows.len(),
        2,
        "host registration and key issuance must each be audited"
    );
    assert_eq!(rows[0]["action"], "host_app.create");
    assert_eq!(rows[0]["resource"], host.host_ref);
    assert_eq!(rows[0]["after"]["to"], "active");
    assert_eq!(rows[1]["action"], "host_key.create");
    assert_eq!(
        rows[1]["after"],
        json!({"key_id":first.key.id,"mask":"[REDACTED]"})
    );

    owner
        .batch_execute(
            "ALTER TABLE mp_audit.audit_log ADD CONSTRAINT fixture_deny_rotation
           CHECK (action <> 'host_key.rotate')",
        )
        .unwrap();
    let error = service
        .rotate_key(TENANT, first.key.id)
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::ServiceUnavailable);
    let keys = repo.list_keys(&mut owner, TENANT, host.id).unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].state, "active");
    assert_eq!(audit(&mut owner), rows);
    owner
        .batch_execute("ALTER TABLE mp_audit.audit_log DROP CONSTRAINT fixture_deny_rotation")
        .unwrap();

    let second = service.rotate_key(TENANT, first.key.id).await.unwrap();
    for _ in 0..2 {
        service.revoke_key(TENANT, first.key.id).await.unwrap();
    }
    assert!(service.suspend(TENANT, host.id).await.unwrap());
    assert!(!service.suspend(TENANT, host.id).await.unwrap());
    assert!(service.unsuspend(TENANT, host.id).await.unwrap());
    assert!(!service.unsuspend(TENANT, host.id).await.unwrap());
    let rows = audit(&mut owner);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[2]["action"], "host_key.rotate");
    assert_eq!(
        rows[2]["after"],
        json!({"key_id":second.key.id,"mask":"[REDACTED]"})
    );
    assert_eq!(rows[3]["action"], "host_key.revoke");
    assert_eq!(
        rows[3]["after"],
        json!({"key_id":first.key.id,"mask":"[REDACTED]"})
    );
    assert_eq!(rows[4]["action"], "host_app.suspend");
    assert_eq!(rows[4]["before"]["from"], "active");
    assert_eq!(rows[4]["after"]["to"], "suspended");
    assert_eq!(rows[5]["action"], "host_app.unsuspend");
    assert_eq!(rows[5]["before"]["from"], "suspended");
    assert_eq!(rows[5]["after"]["to"], "active");

    let observed = std::fs::read_to_string(log.path()).unwrap();
    assert!(observed.contains("host key stored"));
    let saved = Value::Array(rows).to_string();
    for key in [first, second] {
        let secret = key.secret.expose().as_str();
        let sign_key = hex::encode(derive_sign_key(&key.key.host_key, secret).as_slice());
        for material in [secret, sign_key.as_str(), key.key.host_key.as_str()] {
            assert!(
                !saved.contains(material),
                "credential material leaked into audit"
            );
            assert!(
                !observed.contains(material),
                "credential material leaked into tracing"
            );
        }
    }
}

/// Rolls back a host transition, then races two suspends and confirms one R8 job.
#[actix_web::test]
async fn should_queue_one_revocation_with_the_host_suspension() {
    use mp_server::{
        oauth_revocation::OAuthRevocationWorker,
        repository::diesel_impl::manifest_token::{ManifestTokenRepository, ManifestTokenStatus},
        services::host_app::HostKeyEnvironment::Production,
        worker::{lease, SystemClock, Worker, WorkerCtx},
    };

    let database = pg_test_db::fresh_database_url("host_service_suspend");
    let (mut admin, pool, kms) = fixture_in(&database);
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = service.create(TENANT, profile("to suspend")).await.unwrap();
    let scoped_host = host.id;
    let device = Uuid::now_v7();
    admin.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key)
           VALUES ('{device}','{TENANT}','{scoped_host}',decode(repeat('40',32),'hex'),decode(repeat('41',32),'hex'));
         INSERT INTO mp_dist.manifest_token(token_hash,tenant_id,host_app_id,device_key_id,expires_at)
           VALUES (decode(repeat('42',32),'hex'),'{TENANT}','{scoped_host}','{device}',now()+interval '1 day');"
    )).unwrap();
    let dist_pool = scoped_pool(
        &mut admin,
        &database,
        "host_suspension_distribution",
        "mp_dist_app",
        2,
    );
    let manifest = || {
        ManifestTokenRepository::lookup(
            &mut dist_pool.get().unwrap(),
            &[0x42; 32],
            chrono::Utc::now(),
        )
        .unwrap()
    };
    assert!(matches!(manifest(), ManifestTokenStatus::Active(_)));
    assert_eq!(
        service.suspend(OTHER, scoped_host).await.unwrap_err().code,
        ErrorCode::ResourceNotFound
    );
    let mut conn = pool.get().unwrap();
    let rollback = conn.transaction::<(), RepositoryError, _>(|conn| {
        assert!(DieselHostAppRepository.set_suspended(conn, TENANT, scoped_host, true)?);
        Err(RepositoryError::Internal("fixture rollback".into()))
    });
    assert!(
        matches!(rollback, Err(RepositoryError::Internal(message)) if message == "fixture rollback")
    );
    drop(conn);
    let state = |conn: &mut PgConnection, expected_state: &str, revision, jobs| {
        diesel::sql_query(format!(
            "SELECT (SELECT state='{expected_state}' AND revision={revision}
                     FROM mp_identity.host_app WHERE tenant_id='{TENANT}' AND id='{scoped_host}')
                    AND (SELECT count(*) FROM mp_auth.revocation_job
                     WHERE tenant_id='{TENANT}' AND reason='host_app_suspended' AND state='pending'
                       AND done_at IS NULL AND scope=jsonb_build_object('host_app_id','{scoped_host}'::uuid))={jobs} AS ok"
        )).get_result::<StateCheck>(conn).unwrap().ok
    };
    assert!(state(&mut admin, "active", 1, 0));

    let (first, second) = tokio::join!(
        service.suspend(TENANT, scoped_host),
        service.suspend(TENANT, scoped_host),
    );
    assert_ne!(first.unwrap(), second.unwrap());
    assert!(state(&mut admin, "suspended", 2, 1));
    assert!(matches!(manifest(), ManifestTokenStatus::HostSuspended));
    let denied = service
        .create_key(TENANT, scoped_host, Production)
        .await
        .err()
        .unwrap();
    assert_eq!(denied.code, ErrorCode::HostAppSuspended);
    let worker = OAuthRevocationWorker::new(Arc::new(SystemClock));
    let worker_pool = scoped_pool(
        &mut admin,
        &database,
        "host_suspend_worker",
        "mp_platform_app, mp_auth_worker",
        2,
    );
    let holder = "host-suspension-fixture";
    let fencing = lease::acquire(
        &mut worker_pool.get().unwrap(),
        worker.name(),
        holder,
        std::time::Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let context = WorkerCtx {
        pool: worker_pool,
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    assert!(service.unsuspend(TENANT, scoped_host).await.unwrap());
    assert!(!service.unsuspend(TENANT, scoped_host).await.unwrap());
    assert!(state(&mut admin, "active", 3, 0));
    assert!(matches!(manifest(), ManifestTokenStatus::Revoked));

    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='tombstoned' WHERE id='{scoped_host}'",
        ))
        .unwrap();
    assert_eq!(
        service
            .unsuspend(TENANT, scoped_host)
            .await
            .unwrap_err()
            .code,
        ErrorCode::ResourceNotFound
    );
    assert!(state(&mut admin, "tombstoned", 3, 0));
}

/// Independent requests for the same tenant share the one-slot basic allowance.
#[actix_web::test]
async fn should_serialize_the_realtime_host_count_and_insert() {
    let (_admin, pool, kms) = fixture("host_service_quota");
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF);
    let (first, second) = tokio::join!(
        service.create(TENANT, profile("first")),
        service.create(TENANT, profile("second")),
    );
    let (host, error) = match (first, second) {
        (Ok(host), Err(error)) | (Err(error), Ok(host)) => (host, error),
        _ => panic!("exactly one host must be registered under the basic quota"),
    };
    assert_eq!(host.tenant_id, TENANT);
    assert_eq!(host.id.get_version_num(), 7);
    assert_eq!(host.host_ref.len(), 34);
    assert!(host.host_ref.starts_with("mp_host_"));
    assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        error.details.unwrap()["quota"],
        json!({"name":"max_host_apps","limit":1,"used":1})
    );
    assert!(service.create(OTHER, profile("independent")).await.is_ok());
}

/// A second active key in one environment is a 1304 response, independent of another environment.
#[actix_web::test]
async fn should_return_1304_when_active_key_exists() {
    use mp_server::services::host_app::HostKeyEnvironment::{Production, Sandbox};

    let (_admin, pool, kms) = fixture("host_service_duplicate_key");
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF);
    let host = service.create(TENANT, profile("test host")).await.unwrap();
    let issued = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    assert_eq!(issued.key.state, "active");
    assert_eq!(issued.key.environment, "production");
    assert_eq!(issued.secret.expose().len(), 43);
    let error = service
        .create_key(TENANT, host.id, Production)
        .await
        .err()
        .expect("duplicate key");
    assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        error.details.unwrap()["quota"],
        json!({"name":"host_keys","limit":1,"used":1})
    );
    let sandbox = service.create_key(TENANT, host.id, Sandbox).await.unwrap();
    assert_eq!(sandbox.key.environment, "sandbox");
    assert_ne!(sandbox.key.host_key, issued.key.host_key);
}

/// Read each plan at write time and count suspended hosts until they are tombstoned.
#[actix_web::test]
async fn should_apply_the_assigned_plan_and_count_only_live_hosts() {
    let (mut admin, pool, kms) = fixture("host_service_plan");
    let limited = Uuid::from_u128(0x4_2031);
    let unlimited = Uuid::from_u128(0x4_2032);
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_saas.tenant_plan(id, name, is_default, max_host_apps) VALUES
           ('{limited}', 'Limited', false, 2), ('{unlimited}', 'Unlimited', false, NULL),
           ('{}', 'Default', true, 0);
         UPDATE public.tenants SET plan_id = '{limited}' WHERE id = '{TENANT}';",
            Uuid::from_u128(0x4_2033)
        ))
        .unwrap();
    assert!(pool
        .get()
        .unwrap()
        .batch_execute("SELECT max_orgs FROM mp_saas.tenant_plan")
        .is_err());
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF);
    let first = service.create(TENANT, profile("first")).await.unwrap();
    let second = service.create(TENANT, profile("second")).await.unwrap();
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state = 'suspended' WHERE id = '{}'",
            first.id
        ))
        .unwrap();
    let error = service
        .create(TENANT, profile("denied"))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        error.details.unwrap()["quota"],
        json!({"name":"max_host_apps","limit":2,"used":2})
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state = 'tombstoned' WHERE id = '{}'",
            second.id
        ))
        .unwrap();
    service
        .create(TENANT, profile("replacement"))
        .await
        .unwrap();
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET plan_id = '{unlimited}' WHERE id = '{TENANT}'"
        ))
        .unwrap();
    for name in ["above previous quota", "another unlimited host"] {
        service.create(TENANT, profile(name)).await.unwrap();
    }
    let default = service
        .create(OTHER, profile("zero-capacity default"))
        .await
        .err()
        .unwrap();
    assert_eq!(default.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        default.details.unwrap()["quota"],
        json!({"name":"max_host_apps","limit":0,"used":0})
    );
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET plan_id = '{}' WHERE id = '{TENANT}'",
            Uuid::new_v4()
        ))
        .unwrap();
    assert_eq!(
        service
            .create(TENANT, profile("invalid assignment"))
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::ServiceUnavailable
    );
}

/// Only the returned receipt carries the plaintext secret. The persisted values are a verifier and an envelope.
#[actix_web::test]
async fn should_persist_an_argon2id_verifier_and_wrapped_signing_key() {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    use diesel::{
        sql_types::{Binary, Text, Uuid as SqlUuid},
        QueryableByName, RunQueryDsl,
    };
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        repository::HostAppRepository, security::kms::KmsEnvelope,
        services::host_app::HostKeyEnvironment::Production,
    };

    #[derive(QueryableByName)]
    struct StoredMaterials {
        #[diesel(sql_type = Text)]
        secret_hash: String,
        #[diesel(sql_type = Binary)]
        sign_key_enc: Vec<u8>,
    }

    let (mut admin, pool, kms) = fixture("host_service_wrapping");
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let issued = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let stored = diesel::sql_query(
        "SELECT secret_hash, sign_key_enc FROM mp_identity.host_app_key WHERE id = $1",
    )
    .bind::<SqlUuid, _>(issued.key.id)
    .get_result::<StoredMaterials>(&mut admin)
    .unwrap();
    let secret = issued.secret.expose().as_str();
    let hash = PasswordHash::new(&stored.secret_hash).unwrap();
    assert_eq!(hash.algorithm.as_str(), "argon2id");
    assert!(Argon2::default()
        .verify_password(secret.as_bytes(), &hash)
        .is_ok());
    assert!(!stored.secret_hash.contains(secret));
    let signing_key = derive_sign_key(&issued.key.host_key, secret);
    assert!(stored.sign_key_enc.as_slice() != signing_key.as_slice());
    let opened = kms.unwrap(KEY_REF, &stored.sign_key_enc).await.unwrap();
    assert!(opened.as_slice() == signing_key.as_slice());
    let listed = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, issued.key.id);
    assert_eq!(format!("{:?}", issued.secret), "[REDACTED]");
}

/// Both parallel requests prepare an envelope before the final row-locked slot check.
#[actix_web::test]
async fn should_commit_only_one_active_key_for_concurrent_requests() {
    use mp_server::{
        repository::HostAppRepository,
        security::kms::{KmsEnvelope, KmsEnvelopeError},
        services::host_app::HostKeyEnvironment::Production,
    };
    use std::time::Duration;
    use tokio::sync::Barrier;
    use zeroize::Zeroizing;

    struct GatedKms {
        kms: Arc<LocalKmsEnvelope>,
        gate: Barrier,
    }

    #[async_trait::async_trait]
    impl KmsEnvelope for GatedKms {
        /// Synchronize issuance attempts after both have passed the preliminary slot check.
        async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError> {
            self.gate.wait().await;
            self.kms.wrap(key_ref, plaintext).await
        }

        /// Preserve the real development KMS behaviour.
        async fn unwrap(
            &self,
            key_ref: &str,
            envelope: &[u8],
        ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
            self.kms.unwrap(key_ref, envelope).await
        }
    }

    let (_admin, pool, kms) = fixture("host_service_concurrent_key");
    let gated = GatedKms {
        kms,
        gate: Barrier::new(2),
    };
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        Arc::new(gated),
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let (first, second) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            service.create_key(TENANT, host.id, Production),
            service.create_key(TENANT, host.id, Production)
        )
    })
    .await
    .expect("both attempts complete");
    let winner = match (first, second) {
        (Ok(key), Err(error)) | (Err(error), Ok(key)) => {
            assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
            key
        }
        _ => panic!("one active key must win"),
    };
    let keys = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].id, winner.key.id);
}

/// Rejected requests avoid KMS, and a failed envelope write leaves the key slot unchanged.
#[actix_web::test]
async fn should_leave_the_slot_unchanged_when_wrapping_fails() {
    use mp_server::{
        repository::HostAppRepository,
        security::kms::{KmsEnvelope, KmsEnvelopeError},
        services::host_app::HostKeyEnvironment::{Production, Sandbox},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct FailingKms(AtomicUsize);

    #[async_trait::async_trait]
    impl KmsEnvelope for FailingKms {
        /// Fail and count only actual wrapping attempts.
        async fn wrap(
            &self,
            _key_ref: &str,
            _plaintext: &[u8],
        ) -> Result<Vec<u8>, KmsEnvelopeError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(KmsEnvelopeError::EncryptionUnavailable)
        }

        /// This provider cannot decrypt.
        async fn unwrap(
            &self,
            _key_ref: &str,
            _envelope: &[u8],
        ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
            Err(KmsEnvelopeError::BackendUnavailable)
        }
    }

    let (mut admin, pool, kms) = fixture("host_service_kms_failure");
    let good = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = good.create(TENANT, profile("host")).await.unwrap();
    good.create_key(TENANT, host.id, Production).await.unwrap();
    let kms = Arc::new(FailingKms::default());
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    for (tenant, environment, expected) in [
        (TENANT, Production, ErrorCode::TenantQuotaExceeded),
        (OTHER, Sandbox, ErrorCode::ResourceNotFound),
    ] {
        assert_eq!(
            service
                .create_key(tenant, host.id, environment)
                .await
                .err()
                .unwrap()
                .code,
            expected
        );
    }
    assert_eq!(kms.0.load(Ordering::Relaxed), 0);
    assert_eq!(
        service
            .create_key(TENANT, host.id, Sandbox)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::ServiceUnavailable
    );
    assert_eq!(kms.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        DieselHostAppRepository
            .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
            .unwrap()
            .len(),
        1
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}'",
            host.id
        ))
        .unwrap();
    assert_eq!(
        service
            .create_key(TENANT, host.id, Sandbox)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::HostAppSuspended
    );
    assert_eq!(kms.0.load(Ordering::Relaxed), 1);
}

/// A second rotation advances the active key and ends the oldest key's grace period immediately.
#[actix_web::test]
async fn should_revoke_previous_rotating_when_rotating_again() {
    use chrono::{TimeDelta, Utc};
    use mp_server::{
        repository::HostAppRepository,
        services::host_app::HostKeyEnvironment::{Production, Sandbox},
    };

    let (_admin, pool, kms) = fixture("host_service_repeat_rotation");
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let first = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let sandbox = service.create_key(TENANT, host.id, Sandbox).await.unwrap();
    assert_eq!(
        service
            .rotate_key(OTHER, first.key.id)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::ResourceNotFound
    );
    let second = service.rotate_key(TENANT, first.key.id).await.unwrap();
    assert_eq!(
        service
            .rotate_key(TENANT, first.key.id)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::HostKeyInvalid
    );
    let before = Utc::now();
    let third = service.rotate_key(TENANT, second.key.id).await.unwrap();
    let after = Utc::now();

    let keys = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(keys.len(), 4);
    let key = |id| keys.iter().find(|key| key.id == id).unwrap();
    assert_eq!(key(first.key.id).state, "revoked");
    let rotating = key(second.key.id);
    assert_eq!(rotating.state, "rotating");
    let expires_at = rotating.expires_at.unwrap();
    assert!(expires_at >= before + TimeDelta::days(7));
    assert!(expires_at <= after + TimeDelta::days(7));
    assert_eq!(key(third.key.id).state, "active");
    assert_eq!(key(third.key.id).expires_at, None);
    assert_eq!(key(sandbox.key.id).state, "active");
    assert_eq!(third.secret.expose().len(), 43);
    assert!(third.secret.expose() != second.secret.expose());
}

/// Revocation is durable, scoped to the tenant, and safe to retry for the same key.
#[actix_web::test]
async fn should_revoke_only_the_owned_key_and_allow_retries() {
    use mp_server::{
        repository::HostAppRepository,
        services::host_app::HostKeyEnvironment::{Production, Sandbox},
    };

    let (_admin, pool, kms) = fixture("host_service_revoke_key");
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let active = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let sandbox = service.create_key(TENANT, host.id, Sandbox).await.unwrap();
    assert_eq!(
        service
            .revoke_key(OTHER, active.key.id)
            .await
            .unwrap_err()
            .code,
        ErrorCode::ResourceNotFound
    );

    service.revoke_key(TENANT, active.key.id).await.unwrap();
    service.revoke_key(TENANT, active.key.id).await.unwrap();

    let keys = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(
        keys.iter()
            .find(|key| key.id == active.key.id)
            .unwrap()
            .state,
        "revoked"
    );
    assert_eq!(
        keys.iter()
            .find(|key| key.id == sandbox.key.id)
            .unwrap()
            .state,
        "active"
    );
    assert!(service
        .create_key(TENANT, host.id, Production)
        .await
        .is_ok());
}

/// An insertion error rolls back both of the older keys' state changes.
#[actix_web::test]
async fn should_rollback_a_rotation_when_the_replacement_cannot_be_inserted() {
    use mp_server::{
        repository::HostAppRepository, services::host_app::HostKeyEnvironment::Production,
    };

    let (mut admin, pool, kms) = fixture("host_service_rotation_rollback");
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let first = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let second = service.rotate_key(TENANT, first.key.id).await.unwrap();
    admin
        .batch_execute(&format!(
            "ALTER TABLE mp_identity.host_app_key ADD CONSTRAINT fixture_no_new_active
             CHECK (state <> 'active' OR id = '{}')",
            second.key.id
        ))
        .unwrap();

    let error = service
        .rotate_key(TENANT, second.key.id)
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::ServiceUnavailable);

    let keys = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(
        keys.iter()
            .find(|key| key.id == first.key.id)
            .unwrap()
            .state,
        "rotating"
    );
    assert_eq!(
        keys.iter()
            .find(|key| key.id == second.key.id)
            .unwrap()
            .state,
        "active"
    );
}

/// A peer receives only key IDs after the state commits, and affected Redis keys are removed.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_evict_changed_key_metadata_and_publish_committed_ids() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::{
        monitoring::SystemMetrics, services::host_app::HostKeyEnvironment::Production,
    };
    use std::time::Duration;

    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:test:hostkeys:{}:", Uuid::new_v4());
    let redis = CacheClient::open(
        &redis_url,
        CacheKeyspace::new("test", Some(&prefix)).unwrap(),
    )
    .unwrap();
    let (mut admin, pool, kms) = fixture("host_service_cache_eviction");
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF)
        .with_redis(redis.clone(), Arc::new(SystemMetrics::default()));
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let first = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let second = service.rotate_key(TENANT, first.key.id).await.unwrap();

    let first_cache = format!("mp:hostkey:{}", first.key.host_key);
    let second_cache = format!("mp:hostkey:{}", second.key.host_key);
    let unrelated_cache = "mp:hostkey:unrelated";
    let mut connection = redis.connect().await.unwrap();
    for name in [&*first_cache, &*second_cache, unrelated_cache] {
        connection
            .set(name, b"placeholder", Some(60))
            .await
            .unwrap();
    }
    let mut peer = redis.subscribe("mp:hostkey:evict").await.unwrap();

    // A second rotation affects both the former active and the former rotating key.
    let third = service.rotate_key(TENANT, second.key.id).await.unwrap();
    let mut evicted = Vec::new();
    for _ in 0..2 {
        let payload = tokio::time::timeout(Duration::from_secs(5), peer.next_payload())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        evicted.push(Uuid::parse_str(std::str::from_utf8(&payload).unwrap()).unwrap());
    }
    evicted.sort_unstable();
    let mut changed = [first.key.id, second.key.id];
    changed.sort_unstable();
    assert_eq!(evicted, changed);
    assert_eq!(
        connection
            .get::<Option<Vec<u8>>>(&first_cache)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        connection
            .get::<Option<Vec<u8>>>(&second_cache)
            .await
            .unwrap(),
        None
    );
    assert!(connection
        .get::<Option<Vec<u8>>>(unrelated_cache)
        .await
        .unwrap()
        .is_some());

    let third_cache = format!("mp:hostkey:{}", third.key.host_key);
    connection
        .set(&third_cache, b"active", Some(60))
        .await
        .unwrap();
    service.revoke_key(TENANT, third.key.id).await.unwrap();
    let payload = tokio::time::timeout(Duration::from_secs(5), peer.next_payload())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(payload, third.key.id.to_string().as_bytes());
    assert_eq!(
        connection
            .get::<Option<Vec<u8>>>(&third_cache)
            .await
            .unwrap(),
        None
    );

    #[derive(diesel::QueryableByName)]
    struct SavedState {
        #[diesel(sql_type = diesel::sql_types::Text)]
        state: String,
    }
    use diesel::RunQueryDsl;
    let state = diesel::sql_query("SELECT state FROM mp_identity.host_app_key WHERE id = $1")
        .bind::<diesel::sql_types::Uuid, _>(third.key.id)
        .get_result::<SavedState>(&mut admin)
        .unwrap();
    assert_eq!(state.state, "revoked");
}

/// Redis failure preserves the committed rotation and its only credential response.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_return_the_committed_credential_when_redis_is_unreachable() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::{
        monitoring::SystemMetrics, repository::HostAppRepository,
        services::host_app::HostKeyEnvironment::Production,
    };

    // Reserve a loopback port without accepting Redis commands on it.
    let unavailable = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let redis = CacheClient::open(
        &format!("redis://{}", unavailable.local_addr().unwrap()),
        CacheKeyspace::new("test", None).unwrap(),
    )
    .unwrap();
    let metrics = Arc::new(SystemMetrics::default());
    let (_admin, pool, kms) = fixture("host_service_cache_failure");
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    )
    .with_redis(redis, metrics.clone());
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let old = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();

    let next = service.rotate_key(TENANT, old.key.id).await.unwrap();

    assert_eq!(next.secret.expose().len(), 43);
    let keys = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert!(keys
        .iter()
        .any(|key| key.id == next.key.id && key.state == "active"));
    assert!(keys
        .iter()
        .any(|key| key.id == old.key.id && key.state == "rotating"));
    let mut exported = String::new();
    metrics.redis.append_prometheus_metrics(&mut exported);
    assert!(exported
        .lines()
        .any(|line| line == "mp_cache_errors_total{op=\"delete\"} 1"));
}

/// Move a worker's logical wall clock without waiting for the seven-day grace period.
struct ExpiryClock(std::sync::Mutex<chrono::DateTime<chrono::Utc>>);

impl mp_server::worker::Clock for ExpiryClock {
    /// Return the instant assigned by the test.
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        *self.0.lock().unwrap()
    }
}

/// Host session issuance and revocation use the clock of the signed distribution request.
#[actix_web::test]
async fn should_use_the_signed_request_clock_for_host_sessions() {
    use actix_web::{http::StatusCode, test, web, App};
    use chrono::{DateTime, TimeDelta, Utc};
    use diesel::sql_types::Timestamptz;
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        security::host_signature::{sign, HostSignatureRequest},
        services::host_app::HostKeyEnvironment::Production,
        surfaces::{host_session, host_signature::HostSignatureMiddleware},
    };
    use serde_json::Value;

    let database = pg_test_db::fresh_database_url("host_session_clock");
    let (mut admin, identity_pool, kms) = fixture_in(&database);
    let identity = HostAppService::new(
        identity_pool,
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    let host = identity
        .create(TENANT, profile("clock host"))
        .await
        .unwrap();
    let credential = identity
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let signing_key = derive_sign_key(
        &credential.key.host_key,
        credential.secret.expose().as_str(),
    );
    let before = DateTime::from_timestamp(Utc::now().timestamp() - 7_200, 0).unwrap();
    let clock = Arc::new(ExpiryClock(std::sync::Mutex::new(before)));
    let dist = scoped_pool(
        &mut admin,
        &database,
        "host_session_clock",
        "mp_dist_app, mp_auth_app",
        2,
    );
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(dist.clone()))
            .app_data(web::Data::new(HostSignatureMiddleware::new(
                dist,
                kms,
                KEY_REF,
                clock.clone(),
                300,
            )))
            .service(web::scope("/v1/dist").configure(|cfg| host_session::mount(cfg, "/v1/dist"))),
    )
    .await;
    let send = |path, body, at: DateTime<Utc>| {
        let timestamp = at.timestamp().to_string();
        let signature = sign(
            &signing_key,
            &HostSignatureRequest {
                method: "POST",
                path,
                query: "",
                timestamp: &timestamp,
                body,
            },
        )
        .unwrap();
        test::TestRequest::post()
            .uri(path)
            .insert_header(("content-type", "application/json"))
            .insert_header(("x-host-key", credential.key.host_key.as_str()))
            .insert_header(("x-host-ts", timestamp))
            .insert_header(("x-host-sign", signature))
            .set_payload(body)
            .to_request()
    };

    let issued = test::call_service(
        &app,
        send(
            "/v1/dist/host-sessions:issue",
            br#"{"host_user_id":"clock-user","ttl":180}"#,
            before,
        ),
    )
    .await;
    assert_eq!(issued.status(), StatusCode::OK);
    let body: Value = test::read_body_json(issued).await;
    let expiry = DateTime::parse_from_rfc3339(body["data"]["expires_at"].as_str().unwrap())
        .unwrap()
        .to_utc();
    assert_eq!(expiry, before + TimeDelta::seconds(180));

    let after = before + TimeDelta::seconds(30);
    *clock.0.lock().unwrap() = after;
    let revoked = test::call_service(
        &app,
        send(
            "/v1/dist/host-sessions:revoke",
            br#"{"host_user_id":"clock-user"}"#,
            after,
        ),
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::OK);
    let job = diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(created_at = $1 AND done_at = $1) AS ok
         FROM mp_auth.revocation_job WHERE reason = 'host_session_revoked'",
    )
    .bind::<Timestamptz, _>(after)
    .get_result::<StateCheck>(&mut admin)
    .unwrap();
    assert!(job.ok);
}

/// The challenge stops authorizing sessions when the application clock passes its expiry.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_reject_expired_device_challenge_while_redis_still_retains_it() {
    use actix_web::{http::StatusCode, test, web, App};
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use chrono::{DateTime, TimeDelta, Utc};
    use diesel::sql_types::{Binary, Uuid as SqlUuid};
    use ed25519_dalek::{Signer, SigningKey};
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_kernel::{host_key::derive_sign_key, ids::PublicIdKind};
    use mp_server::{
        security::host_signature::{sign, HostSignatureRequest},
        services::host_app::HostKeyEnvironment::Production,
        surfaces::{device_challenge, host_signature::HostSignatureMiddleware},
    };
    use serde_json::Value;

    const ISSUER_HOST: &str = "auth.mp_tnt_deviceclock.example.test";
    let database = pg_test_db::fresh_database_url("device_challenge_clock");
    let (mut admin, identity_pool, kms) = fixture_in(&database);
    let identity = HostAppService::new(
        identity_pool,
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    let host = identity
        .create(TENANT, profile("challenge host"))
        .await
        .unwrap();
    let credential = identity
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let sign_key = derive_sign_key(
        &credential.key.host_key,
        credential.secret.expose().as_str(),
    );
    let device_key = SigningKey::from_bytes(&[0x59; 32]);
    let device = Uuid::now_v7();
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET tenant_ref = 'mp_tnt_deviceclock' WHERE id = '{TENANT}'"
        ))
        .unwrap();
    diesel::sql_query(
        "INSERT INTO mp_auth.device_key (tenant_id, host_app_id, id, device_hash, public_key)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind::<SqlUuid, _>(TENANT)
    .bind::<SqlUuid, _>(host.id)
    .bind::<SqlUuid, _>(device)
    .bind::<Binary, _>([0x61; 32].as_slice())
    .bind::<Binary, _>(device_key.verifying_key().as_bytes())
    .execute(&mut admin)
    .unwrap();
    let device_ref = PublicIdKind::DeviceKey.encode(device.as_u128());
    let pool = scoped_pool(
        &mut admin,
        &database,
        "device_challenge_clock",
        "mp_auth_app, mp_dist_app",
        4,
    );
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let namespace = format!("mp:device-clock:{}:", Uuid::new_v4());
    let cache = CacheClient::open(
        &redis_url,
        CacheKeyspace::new("test", Some(&namespace)).unwrap(),
    )
    .unwrap();
    let before = Utc::now();
    let clock = Arc::new(ExpiryClock(std::sync::Mutex::new(before)));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(HostSignatureMiddleware::new(
                pool.clone(),
                kms,
                KEY_REF,
                clock.clone(),
                300,
            )))
            .app_data(web::Data::new(
                device_challenge::DeviceChallengeRuntime::new(
                    pool,
                    cache.clone(),
                    Some("example.test".into()),
                    clock.clone(),
                ),
            ))
            .service(
                web::scope("/oauth2").configure(|cfg| device_challenge::mount(cfg, "/oauth2")),
            ),
    )
    .await;
    let request = |path, body: Value, at: DateTime<Utc>| {
        let body = serde_json::to_vec(&body).unwrap();
        let timestamp = at.timestamp().to_string();
        let signature = sign(
            &sign_key,
            &HostSignatureRequest {
                method: "POST",
                path,
                query: "",
                timestamp: &timestamp,
                body: &body,
            },
        )
        .unwrap();
        test::TestRequest::post()
            .uri(path)
            .insert_header(("host", ISSUER_HOST))
            .insert_header(("content-type", "application/json"))
            .insert_header(("x-host-key", credential.key.host_key.as_str()))
            .insert_header(("x-host-ts", timestamp))
            .insert_header(("x-host-sign", signature))
            .set_payload(body)
            .to_request()
    };
    let issued = test::call_service(
        &app,
        request(
            "/oauth2/device:challenge",
            json!({"device_key_ref": device_ref}),
            before,
        ),
    )
    .await;
    assert_eq!(issued.status(), StatusCode::OK);
    let body: Value = test::read_body_json(issued).await;
    assert_eq!(body["data"]["expires_in"], 60);
    let challenge = body["data"]["challenge"].as_str().unwrap();
    let mut proof = URL_SAFE_NO_PAD.decode(challenge).unwrap();
    proof.extend_from_slice(format!("https://{ISSUER_HOST}").as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(device_key.sign(&proof).to_bytes());

    let mut redis = cache.connect().await.unwrap();
    let address = format!("mp:devch:{challenge}");
    let (stored, deadline) = redis
        .get_expiring::<String>(&address)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored, device.to_string());
    let after = DateTime::from_timestamp_millis(deadline).unwrap();
    assert!(after > before + TimeDelta::seconds(50));
    *clock.0.lock().unwrap() = after;
    let response = test::call_service(
        &app,
        request(
            "/oauth2/device:session",
            json!({"device_key_ref": device_ref, "challenge": challenge, "signature": signature}),
            after,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3411);
    assert_eq!(body["details"]["reason"], "challenge_invalid");
    let untouched: Option<String> = redis.get(&address).await.unwrap();
    assert_eq!(untouched.as_deref(), Some(stored.as_str()));
}

/// Run the expiry worker under a separate login with only its runtime roles.
fn expiry_context(admin: &mut PgConnection, database: &str) -> mp_server::worker::WorkerCtx {
    use mp_server::worker::{lease, WorkerCtx};
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    let pool = scoped_pool(
        admin,
        database,
        "host_expirer",
        "mp_platform_worker, mp_identity_worker",
        2,
    );
    let holder = "host-expiry-contract";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        "host_key_expirer",
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    WorkerCtx {
        pool,
        name: "host_key_expirer",
        domain: "identity",
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    }
}

/// Expiry after the grace cutoff writes one transactional audit row.
#[actix_web::test]
async fn should_expire_a_rotating_key_once_the_worker_clock_passes_its_deadline() {
    use chrono::TimeDelta;
    use diesel::{
        sql_types::{Jsonb, Text, Uuid as SqlUuid},
        QueryableByName, RunQueryDsl,
    };
    use mp_server::{
        audit::AuditLogManager,
        config::AuditConfig,
        host_key_expirer::HostKeyExpirer,
        repository::HostAppRepository,
        services::host_app::HostKeyEnvironment::Production,
        worker::{Worker, WorkerError},
    };
    use serde_json::Value;

    #[derive(QueryableByName)]
    struct ExpiryAudit {
        #[diesel(sql_type = SqlUuid)]
        tenant_id: Uuid,
        #[diesel(sql_type = Text)]
        resource_ref: String,
        #[diesel(sql_type = Jsonb)]
        before: Value,
        #[diesel(sql_type = Jsonb)]
        after: Value,
    }

    let database = pg_test_db::fresh_database_url("host_service_key_expiry");
    let (mut admin, pool, kms) = fixture_in(&database);
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let old = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let active = service.rotate_key(TENANT, old.key.id).await.unwrap();
    let repo = DieselHostAppRepository;
    let deadline = repo
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap()
        .into_iter()
        .find(|key| key.id == old.key.id)
        .unwrap()
        .expires_at
        .unwrap();
    let clock = Arc::new(ExpiryClock(std::sync::Mutex::new(deadline)));
    let ctx = expiry_context(&mut admin, &database);
    let audit = Arc::new(
        AuditLogManager::with_config(
            &AuditConfig {
                enabled: false,
                ..AuditConfig::default()
            },
            None,
        )
        .await
        .unwrap(),
    );
    let worker = HostKeyExpirer::new(clock.clone(), audit);
    #[cfg(feature = "redis-cache")]
    let (worker, mut redis_check, mut peer, cache_key) = {
        use mp_infra::cache::{CacheClient, CacheKeyspace};
        use mp_server::monitoring::SystemMetrics;

        let url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let prefix = format!("mp:test:hostkey-expiry:{}:", Uuid::new_v4());
        let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
        let redis = CacheClient::open(&url, keys).unwrap();
        let mut check = redis.connect().await.unwrap();
        let cache_key = format!("mp:hostkey:{}", old.key.host_key);
        check.set(&cache_key, b"rotating", Some(60)).await.unwrap();
        let peer = redis.subscribe("mp:hostkey:evict").await.unwrap();
        (
            worker.with_redis(redis, Arc::new(SystemMetrics::default())),
            check,
            peer,
            cache_key,
        )
    };

    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    let before_deadline = deadline - TimeDelta::microseconds(1);
    assert!(repo
        .find_signing_key(&mut admin, &old.key.host_key, before_deadline)
        .unwrap()
        .is_some());
    *clock.0.lock().unwrap() += TimeDelta::microseconds(1);

    let mut stale = ctx.clone();
    stale.fencing += 1;
    stale.cancel = tokio_util::sync::CancellationToken::new();
    assert!(matches!(
        worker.tick(&stale).await,
        Err(WorkerError::LeaseLost)
    ));
    assert!(stale.cancel.is_cancelled());

    // A transaction denied its audit append must preserve the original grace period.
    admin
        .batch_execute(
            "ALTER TABLE mp_audit.audit_log ADD CONSTRAINT fixture_deny_expiry
                       CHECK (action <> 'host_key.revoke')",
        )
        .unwrap();
    assert!(worker.tick(&ctx).await.is_err());
    assert!(repo
        .find_signing_key(&mut admin, &old.key.host_key, before_deadline)
        .unwrap()
        .is_some());
    #[cfg(feature = "redis-cache")]
    assert_eq!(
        redis_check
            .get::<Option<Vec<u8>>>(&cache_key)
            .await
            .unwrap(),
        Some(b"rotating".to_vec())
    );
    admin
        .batch_execute("ALTER TABLE mp_audit.audit_log DROP CONSTRAINT fixture_deny_expiry")
        .unwrap();

    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    #[cfg(feature = "redis-cache")]
    {
        assert_eq!(
            redis_check
                .get::<Option<Vec<u8>>>(&cache_key)
                .await
                .unwrap(),
            None
        );
        let payload = tokio::time::timeout(std::time::Duration::from_secs(5), peer.next_payload())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(payload, old.key.id.to_string().as_bytes());
    }
    assert!(repo
        .find_signing_key(&mut admin, &old.key.host_key, before_deadline)
        .unwrap()
        .is_none());
    assert!(repo
        .find_signing_key(&mut admin, &active.key.host_key, deadline)
        .unwrap()
        .is_some());
    let rows = diesel::sql_query(
        "SELECT tenant_id, resource_ref, before, after FROM mp_audit.audit_log WHERE action = 'host_key.revoke'"
    )
    .load::<ExpiryAudit>(&mut admin)
    .unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.tenant_id, TENANT);
    assert_eq!(row.resource_ref, format!("host_key:{}", old.key.id));
    assert_eq!(row.before, json!({"from":"rotating"}));
    assert_eq!(row.after, json!({"to":"revoked","reason":"grace_expired"}));
}

/// The real HTTP verifier stops accepting a rotating key after the worker expires it.
#[actix_web::test]
async fn should_reject_a_host_signed_request_after_its_grace_period() {
    use actix_web::{http::StatusCode, test, web, App, HttpResponse};
    use chrono::{DateTime, TimeDelta, Utc};
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        audit::AuditLogManager,
        config::AuditConfig,
        host_key_expirer::HostKeyExpirer,
        repository::HostAppRepository,
        security::host_signature::{sign, HostSignatureRequest},
        services::host_app::{HostKeyEnvironment::Production, IssuedHostKey},
        surfaces::host_signature::HostSignatureMiddleware,
        worker::Worker,
    };
    use serde_json::Value;

    const PATH: &str = "/v1/dist/launch:check";
    const BODY: &[u8] = br#"{  "app_id":"fixture-app" }"#;
    const MAX_BODY: usize = 1024 * 1024;

    let database = pg_test_db::fresh_database_url("host_signed_grace_http");
    let (mut admin, pool, kms) = fixture_in(&database);
    let rotated_at = DateTime::from_timestamp(Utc::now().timestamp() - 7_200, 0).unwrap();
    let clock = Arc::new(ExpiryClock(std::sync::Mutex::new(rotated_at)));
    let identity = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    )
    .with_clock(clock.clone());
    let host = identity.create(TENANT, profile("host")).await.unwrap();
    let old = identity
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let active = identity.rotate_key(TENANT, old.key.id).await.unwrap();
    let deadline = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap()
        .into_iter()
        .find(|key| key.id == old.key.id)
        .unwrap()
        .expires_at
        .unwrap();
    assert_eq!(deadline, rotated_at + TimeDelta::days(7));
    let before = deadline - TimeDelta::seconds(1);
    let after = deadline + TimeDelta::seconds(1);
    *clock.0.lock().unwrap() = before;

    let dist = scoped_pool(&mut admin, &database, "host_signed", "mp_dist_app", 2);
    let app = test::init_service(
        App::new().service(
            web::resource(PATH)
                .app_data(web::PayloadConfig::new(MAX_BODY))
                .wrap(HostSignatureMiddleware::new(
                    dist,
                    kms,
                    KEY_REF,
                    clock.clone(),
                    300,
                ))
                .route(
                    web::post().to(|body: web::Bytes| async move { HttpResponse::Ok().body(body) }),
                ),
        ),
    )
    .await;

    let request = |issued: &IssuedHostKey, now: DateTime<Utc>, signed: &[u8], sent: &[u8]| {
        let timestamp = now.timestamp().to_string();
        let signing_key = derive_sign_key(&issued.key.host_key, issued.secret.expose().as_str());
        let signature = sign(
            &signing_key,
            &HostSignatureRequest {
                method: "POST",
                path: PATH,
                query: "",
                timestamp: &timestamp,
                body: signed,
            },
        )
        .unwrap();
        test::TestRequest::post()
            .uri(PATH)
            .insert_header(("x-host-key", issued.key.host_key.as_str()))
            .insert_header(("x-host-ts", timestamp))
            .insert_header(("x-host-sign", signature))
            .set_payload(sent.to_vec())
            .to_request()
    };

    let response = test::call_service(&app, request(&old, before, BODY, BODY)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(test::read_body(response).await.as_ref(), BODY);
    let response = test::call_service(&app, request(&old, before, BODY, b"{}")).await;
    let error: Value = test::read_body_json(response).await;
    assert_eq!(error["code"], 3401);

    *clock.0.lock().unwrap() = after;
    let ctx = expiry_context(&mut admin, &database);
    let audit = AuditLogManager::with_config(
        &AuditConfig {
            enabled: false,
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap();
    let worker = HostKeyExpirer::new(clock, Arc::new(audit));
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);

    let response = test::call_service(&app, request(&old, after, BODY, BODY)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let error: Value = test::read_body_json(response).await;
    assert_eq!(error["code"], 3400);
    let response = test::call_service(&app, request(&active, after, BODY, BODY)).await;
    assert_eq!(response.status(), StatusCode::OK);

    let mut oversized = vec![b'x'; MAX_BODY + 1];
    let response = test::call_service(&app, request(&active, after, &oversized, &oversized)).await;
    let error: Value = test::read_body_json(response).await;
    assert_eq!(error["code"], 1001);
    oversized.pop();
    let response = test::call_service(&app, request(&active, after, &oversized, &oversized)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(test::read_body(response).await.len(), MAX_BODY);
}

/// A restricted login installs verified host authority and applies each resource's state policy.
#[actix_web::test]
async fn should_apply_signed_host_context_tenant_policy_and_usage_window() {
    use actix_web::{test, web, App, HttpMessage, HttpRequest, HttpResponse};
    use chrono::{TimeDelta, TimeZone, Utc};
    use diesel::{
        sql_types::{BigInt, Bool, Nullable, Timestamptz},
        QueryableByName, RunQueryDsl,
    };
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        middleware::TenantContext,
        monitoring::{self, SystemMetrics},
        repository::diesel_impl::TenantTx,
        security::host_signature::{sign, HostSignatureRequest},
        services::host_app::HostKeyEnvironment::Production,
        surfaces::host_signature::{HostContext, HostSignatureMiddleware, TenantSuspendedPolicy},
    };
    use serde_json::Value;

    const INDEX: &str = "/v1/dist/devices:register";
    const LAUNCH: &str = "/v1/dist/launch:check";
    let database = pg_test_db::fresh_database_url("host_scope_usage_http");
    let (mut admin, pool, kms) = fixture_in(&database);
    let identity = HostAppService::new(
        pool,
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    let host = identity
        .create(TENANT, profile("scope fixture"))
        .await
        .unwrap();
    let issued = identity
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let now = Utc.timestamp_opt(Utc::now().timestamp(), 0).unwrap();
    let clock = Arc::new(ExpiryClock(std::sync::Mutex::new(now)));
    let dist = scoped_pool(&mut admin, &database, "host_scope_dist", "mp_dist_app", 2);
    #[derive(QueryableByName)]
    struct Visibility {
        #[diesel(sql_type = Bool)]
        own_visible: bool,
    }
    let context = |req: HttpRequest| async move {
        let ext = req.extensions();
        let scoped = ext.get::<HostContext>().zip(ext.get::<TenantContext>());
        HttpResponse::Ok().json(scoped.map(|(host, tenant)| {
            let mut conn = req.app_data::<web::Data<DbPool>>().unwrap().get().unwrap();
            let visibility = TenantTx::run(&mut conn, tenant.tenant_id, |conn| {
                Ok(diesel::sql_query(format!(
                    "SELECT count(*) = 1 AND bool_and(id = '{TENANT}') AS own_visible
                    FROM public.tenants WHERE id IN ('{TENANT}', '{OTHER}')"
                ))
                .get_result::<Visibility>(conn)?)
            })
            .unwrap();
            json!({
                "host_app_id": host.host_app_id,
                "key_id": host.host_key_id,
                "environment": host.environment,
                "tenant_id": tenant.tenant_id,
                "domain": tenant.tenant_domain,
                "state": tenant.tenant_status,
                "system_admin": tenant.is_system_admin,
                "own_tenant_only": visibility.own_visible,
            })
        }))
    };
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(SystemMetrics::default()))
            .configure(monitoring::configure)
            .app_data(web::Data::new(dist.clone()))
            .service(
                web::resource(INDEX)
                    .wrap(HostSignatureMiddleware::new(
                        dist.clone(),
                        kms.clone(),
                        KEY_REF,
                        clock.clone(),
                        300,
                    ))
                    .route(web::post().to(context)),
            )
            .service(
                web::resource(LAUNCH)
                    .wrap(
                        HostSignatureMiddleware::new(dist, kms, KEY_REF, clock.clone(), 300)
                            .with_tenant_suspended_policy(TenantSuspendedPolicy::PassThrough),
                    )
                    .route(web::post().to(context)),
            ),
    )
    .await;
    let request = |path, key: &str| {
        let timestamp = clock.0.lock().unwrap().timestamp().to_string();
        let signing_key = derive_sign_key(&issued.key.host_key, issued.secret.expose().as_str());
        let signature = sign(
            &signing_key,
            &HostSignatureRequest {
                method: "POST",
                path,
                query: "",
                timestamp: &timestamp,
                body: b"{}",
            },
        )
        .unwrap();
        test::TestRequest::post()
            .uri(path)
            .insert_header(("x-host-key", key))
            .insert_header(("x-host-ts", timestamp))
            .insert_header(("x-host-sign", signature))
            .insert_header(("x-tenant-id", OTHER.to_string()))
            .set_payload("{}")
            .to_request()
    };
    let missing = test::call_service(&app, request(INDEX, "hk_not_present")).await;
    assert_eq!(
        test::read_body_json::<Value, _>(missing).await["code"],
        3400
    );
    let actual: Value =
        test::call_and_read_body_json(&app, request(INDEX, &issued.key.host_key)).await;
    assert_eq!(
        actual,
        json!({
            "host_app_id": host.id, "key_id": issued.key.id, "environment": "production",
            "tenant_id": TENANT, "domain": "service-a.test", "state": "active", "system_admin": false,
            "own_tenant_only": true,
        })
    );

    #[derive(QueryableByName)]
    struct AuditCount {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }
    let count_audit = |conn: &mut PgConnection| {
        diesel::sql_query("SELECT count(*) AS count FROM mp_audit.audit_log")
            .get_result::<AuditCount>(conn)
            .unwrap()
            .count
    };
    let audit_before = count_audit(&mut admin);
    for _ in 0..10 {
        let request = test::TestRequest::post()
            .uri(INDEX)
            .insert_header(("x-host-key", issued.key.host_key.as_str()))
            .insert_header(("x-host-ts", now.timestamp().to_string()))
            .insert_header(("x-host-sign", "0".repeat(64)))
            .set_payload("{}")
            .to_request();
        let failed: Value = test::call_and_read_body_json(&app, request).await;
        assert_eq!(failed["code"], 3401);
    }
    let scrape =
        test::call_and_read_body(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    let metrics = std::str::from_utf8(&scrape).unwrap();
    let failures = metrics.lines().find_map(|line| {
        line.strip_prefix("mp_host_signature_failures_total ")
            .and_then(|count| count.parse::<u64>().ok())
    });
    assert_eq!(
        failures,
        Some(11),
        "the unknown key and ten invalid signatures must be counted"
    );
    assert_eq!(count_audit(&mut admin), audit_before);

    #[derive(QueryableByName)]
    struct Usage {
        #[diesel(sql_type = Nullable<Timestamptz>)]
        last_used_at: Option<chrono::DateTime<Utc>>,
    }
    let used = |conn: &mut PgConnection| {
        diesel::sql_query(format!(
            "SELECT last_used_at FROM mp_identity.host_app_key WHERE id = '{}'",
            issued.key.id,
        ))
        .get_result::<Usage>(conn)
        .unwrap()
        .last_used_at
    };
    for (offset, expected) in [(0, 0), (59, 0), (60, 60)] {
        if offset != 0 {
            *clock.0.lock().unwrap() = now + TimeDelta::seconds(offset);
            assert!(
                test::call_service(&app, request(INDEX, &issued.key.host_key))
                    .await
                    .status()
                    .is_success()
            );
        }
        let expected = Some(now + TimeDelta::seconds(expected));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while used(&mut admin) != expected {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("best-effort usage reaches the expected timestamp");
    }

    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state = 'suspended' WHERE id = '{TENANT}'"
        ))
        .unwrap();
    let rejected = test::call_service(&app, request(INDEX, &issued.key.host_key)).await;
    assert_eq!(
        test::read_body_json::<Value, _>(rejected).await["code"],
        1301
    );
    let allowed: Value =
        test::call_and_read_body_json(&app, request(LAUNCH, &issued.key.host_key)).await;
    assert_eq!(allowed["state"], "suspended");
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state = 'suspended' WHERE id = '{}'",
            host.id
        ))
        .unwrap();
    let rejected = test::call_service(&app, request(LAUNCH, &issued.key.host_key)).await;
    assert_eq!(
        test::read_body_json::<Value, _>(rejected).await["code"],
        3403
    );
}

/// Redis stores only metadata and a peer consumes eviction notices for its local plaintext cache.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_only_use_cached_signing_material_when_postgres_confirms_the_key() {
    use actix_web::{http::StatusCode, test, web, App, HttpResponse};
    use chrono::Utc;
    use mp_infra::{
        cache::{CacheClient, CacheKeyspace},
        redis_state::RedisStateClient,
    };
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        monitoring::SystemMetrics,
        security::{
            host_signature::{sign, HostSignatureRequest},
            kms::{KmsEnvelope, KmsEnvelopeError},
        },
        services::host_app::HostKeyEnvironment::Production,
        surfaces::host_signature::HostSignatureMiddleware,
    };
    use serde_json::Value;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use zeroize::Zeroizing;

    struct CountedKms {
        real: Arc<LocalKmsEnvelope>,
        opens: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl KmsEnvelope for CountedKms {
        /// Use the real envelope backend for creation.
        async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError> {
            self.real.wrap(key_ref, plaintext).await
        }

        /// Count decryptions without observing key bytes.
        async fn unwrap(
            &self,
            key_ref: &str,
            envelope: &[u8],
        ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
            self.opens.fetch_add(1, Ordering::Relaxed);
            self.real.unwrap(key_ref, envelope).await
        }
    }

    const PATH: &str = "/v1/dist/search";
    let database = pg_test_db::fresh_database_url("host_signed_redis");
    let (mut admin, pool, kms) = fixture_in(&database);
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:test:host-signed:{}:", Uuid::new_v4());
    let redis = CacheClient::open(
        &redis_url,
        CacheKeyspace::new("test", Some(&prefix)).unwrap(),
    )
    .unwrap();
    let metrics = Arc::new(SystemMetrics::default());
    let identity = HostAppService::new(
        pool,
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    )
    .with_redis(redis.clone(), metrics.clone());
    let host = identity.create(TENANT, profile("host")).await.unwrap();
    let issued = identity
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let counted = Arc::new(CountedKms {
        real: kms,
        opens: AtomicUsize::new(0),
    });
    let now = Utc::now();
    let clock = Arc::new(ExpiryClock(std::sync::Mutex::new(now)));
    let dist = scoped_pool(&mut admin, &database, "host_signed", "mp_dist_app", 2);
    let signed = HostSignatureMiddleware::new(dist, counted.clone(), KEY_REF, clock, 300)
        .with_redis(redis.clone(), metrics);
    let mut peer = signed.subscribe_invalidations().await.unwrap().unwrap();
    let app = test::init_service(
        App::new().service(
            web::resource(PATH)
                .wrap(signed)
                .route(web::get().to(|| async { HttpResponse::Ok().finish() })),
        ),
    )
    .await;

    let signed_request = |sequence| {
        let timestamp = now.timestamp().to_string();
        let query = format!(
            "q=an+example&n={sequence}&%68ost={}&ts={timestamp}",
            issued.key.host_key
        );
        let key = derive_sign_key(&issued.key.host_key, issued.secret.expose().as_str());
        let signature = sign(
            &key,
            &HostSignatureRequest {
                method: "GET",
                path: PATH,
                query: &query,
                timestamp: &timestamp,
                body: b"",
            },
        )
        .unwrap();
        test::TestRequest::get()
            .uri(&format!("{PATH}?{query}&sign={signature}"))
            .to_request()
    };

    let response = test::call_service(&app, signed_request(1)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut cache = redis.connect().await.unwrap();
    let address = format!("mp:hostkey:{}", issued.key.host_key);
    let wire = cache.get::<Vec<u8>>(&address).await.unwrap();
    let metadata: Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(
        metadata,
        json!({
            "key_id": issued.key.id,
            "tenant_id": TENANT,
            "host_app_id": host.id,
            "state": "active",
            "environment": "production",
        })
    );
    let physical_address = format!("{prefix}hostkey:{}", issued.key.host_key);
    let mut inspect = RedisStateClient::open(&redis_url)
        .unwrap()
        .connect()
        .unwrap();
    let ttl = inspect.ttl(&physical_address).unwrap();
    assert!((55..=60).contains(&ttl));

    assert!(cache.expire(&address, Some(15)).await.unwrap());
    let response = test::call_service(&app, signed_request(2)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(counted.opens.load(Ordering::Relaxed), 1);
    let ttl = inspect.ttl(&physical_address).unwrap();
    assert!((10..=15).contains(&ttl));

    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state = 'suspended' WHERE id = '{TENANT}'"
        ))
        .unwrap();
    let response = test::call_service(&app, signed_request(5)).await;
    let error: Value = test::read_body_json(response).await;
    assert_eq!(error["code"], 1301);
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state = 'active' WHERE id = '{TENANT}';
        UPDATE mp_identity.host_app SET state = 'suspended' WHERE id = '{}'",
            host.id
        ))
        .unwrap();
    let response = test::call_service(&app, signed_request(6)).await;
    let error: Value = test::read_body_json(response).await;
    assert_eq!(error["code"], 3403);
    assert_eq!(counted.opens.load(Ordering::Relaxed), 1);
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state = 'active' WHERE id = '{}'",
            host.id
        ))
        .unwrap();

    let replacement = identity.rotate_key(TENANT, issued.key.id).await.unwrap();
    assert_eq!(cache.get::<Option<Vec<u8>>>(&address).await.unwrap(), None);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), peer.apply_next())
            .await
            .unwrap()
            .unwrap()
    );
    let response = test::call_service(&app, signed_request(3)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(counted.opens.load(Ordering::Relaxed), 2);

    // Simulate a committed revocation while the notifier is disconnected.
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app_key SET state = 'revoked' WHERE id = '{}'",
            issued.key.id
        ))
        .unwrap();
    assert!(cache
        .get::<Option<Vec<u8>>>(&address)
        .await
        .unwrap()
        .is_some());
    let response = test::call_service(&app, signed_request(4)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let error: Value = test::read_body_json(response).await;
    assert_eq!(error["code"], 3400);
    assert_ne!(replacement.key.id, issued.key.id);
}

#[cfg(feature = "redis-cache")]
mod replay_contract {
    use super::*;
    use actix_web::{http::StatusCode, test, web, App, HttpResponse};
    use chrono::Utc;
    use mp_infra::{
        cache::{CacheClient, CacheKeyspace},
        redis_state::RedisStateClient,
    };
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        monitoring::SystemMetrics,
        security::host_signature::{sign, HostSignatureRequest},
        services::host_app::HostKeyEnvironment::Production,
        surfaces::host_signature::HostSignatureMiddleware,
    };
    use serde_json::Value;

    const PATH: &str = "/v1/dist/events:batch";
    const PAYLOAD: &[u8] = br#"{ "events": [] }"#;

    struct SignedRequest {
        host_key: String,
        timestamp: String,
        value: String,
    }

    impl SignedRequest {
        /// Build another request with exactly the same signed fields and bytes.
        fn request(&self) -> actix_http::Request {
            self.with_payload(PAYLOAD)
        }

        /// Send the same signature with a controlled body for rejection tests.
        fn with_payload(&self, payload: &'static [u8]) -> actix_http::Request {
            test::TestRequest::post()
                .uri(PATH)
                .insert_header(("x-host-key", self.host_key.as_str()))
                .insert_header(("x-host-ts", self.timestamp.as_str()))
                .insert_header(("x-host-sign", self.value.as_str()))
                .set_payload(payload)
                .to_request()
        }
    }

    struct ReplayFixture {
        verifier: HostSignatureMiddleware,
        signed: SignedRequest,
        signals: Arc<SystemMetrics>,
        proxy: fixture_proxy::FixtureProxy,
        inspect: RedisStateClient,
        prefix: String,
    }

    /// Open a real Redis connection through a proxy that can be disconnected independently.
    async fn replay_fixture(label: &str) -> ReplayFixture {
        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let upstream = reqwest::Url::parse(&redis_url).unwrap();
        let mut addresses = tokio::net::lookup_host((
            upstream.host_str().unwrap(),
            upstream.port().unwrap_or(6379),
        ))
        .await
        .unwrap();
        let proxy = fixture_proxy::FixtureProxy::start(addresses.next().unwrap()).await;
        let prefix = format!("mp:test:host-replay:{}:", Uuid::new_v4());
        let redis = CacheClient::open(
            &format!("redis://{}", proxy.address),
            CacheKeyspace::new("test", Some(&prefix)).unwrap(),
        )
        .unwrap();
        let database = pg_test_db::fresh_database_url(label);
        let (mut admin, pool, kms) = fixture_in(&database);
        let identity = HostAppService::new(
            pool,
            Arc::new(DieselHostAppRepository),
            kms.clone(),
            KEY_REF,
        );
        let host = identity
            .create(TENANT, profile("replay host"))
            .await
            .unwrap();
        let issued = identity
            .create_key(TENANT, host.id, Production)
            .await
            .unwrap();
        let now = Utc::now();
        let timestamp = now.timestamp().to_string();
        let key = derive_sign_key(&issued.key.host_key, issued.secret.expose().as_str());
        let value = sign(
            &key,
            &HostSignatureRequest {
                method: "POST",
                path: PATH,
                query: "",
                timestamp: &timestamp,
                body: PAYLOAD,
            },
        )
        .unwrap();
        let dist = scoped_pool(&mut admin, &database, "host_replay", "mp_dist_app", 2);
        let signals = Arc::new(SystemMetrics::default());
        let verifier = HostSignatureMiddleware::new(
            dist,
            kms,
            KEY_REF,
            Arc::new(ExpiryClock(std::sync::Mutex::new(now))),
            300,
        )
        .with_redis(redis, signals.clone());
        ReplayFixture {
            verifier,
            signed: SignedRequest {
                host_key: issued.key.host_key,
                timestamp,
                value,
            },
            signals,
            proxy,
            inspect: RedisStateClient::open(&redis_url).unwrap(),
            prefix,
        }
    }

    /// Concurrent copies share one Redis reservation with the required 600-second expiry.
    #[actix_web::test]
    async fn should_reject_replay_with_reason_replay() {
        let ReplayFixture {
            verifier,
            signed,
            inspect,
            prefix,
            proxy,
            ..
        } = replay_fixture("host_signature_replay").await;
        let app = test::init_service(
            App::new().service(
                web::resource(PATH)
                    .wrap(verifier)
                    .route(web::post().to(|| async { HttpResponse::Ok().finish() })),
            ),
        )
        .await;
        let marker = format!("{prefix}hostsig:{}", signed.value);
        let mut redis = inspect.connect().unwrap();
        let tampered = test::call_service(&app, signed.with_payload(b"{}")).await;
        assert_eq!(tampered.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(redis.ttl(&marker).unwrap(), -2);

        let (first, second) = tokio::join!(
            test::call_service(&app, signed.request()),
            test::call_service(&app, signed.request()),
        );

        let rejected = match (first.status(), second.status()) {
            (StatusCode::OK, StatusCode::UNAUTHORIZED) => second,
            (StatusCode::UNAUTHORIZED, StatusCode::OK) => first,
            statuses => panic!("expected one accepted request, received {statuses:?}"),
        };
        let error: Value = test::read_body_json(rejected).await;
        assert_eq!(error["code"], 3401);
        assert_eq!(error["details"]["reason"], "replay");
        let ttl = redis.ttl(&marker).unwrap();
        assert!((595..=600).contains(&ttl));
        proxy.stop().await;
    }

    /// Failure of replay storage preserves verified requests and increments the public counter.
    #[actix_web::test]
    async fn should_skip_replay_check_and_count_when_redis_down() {
        let ReplayFixture {
            verifier,
            signed,
            signals,
            proxy,
            ..
        } = replay_fixture("host_signature_replay_fallback").await;
        let app = test::init_service(
            App::new().service(
                web::resource(PATH)
                    .wrap(verifier)
                    .route(web::post().to(|| async { HttpResponse::Ok().finish() })),
            ),
        )
        .await;

        let first = test::call_service(&app, signed.request()).await;
        assert_eq!(first.status(), StatusCode::OK);
        proxy.stop().await;
        let repeated = test::call_service(&app, signed.request()).await;
        assert_eq!(repeated.status(), StatusCode::OK);

        let metrics = signals.metrics_endpoint().await;
        let body = actix_web::body::to_bytes(metrics.into_body())
            .await
            .unwrap();
        let text = std::str::from_utf8(&body).unwrap();
        assert!(text
            .lines()
            .any(|line| line == "mp_host_sig_replay_check_skipped_total 1"));
    }
}
