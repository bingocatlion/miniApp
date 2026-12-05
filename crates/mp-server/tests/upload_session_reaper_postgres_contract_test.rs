//! Real PostgreSQL and MinIO contracts for the upload-session reaper.
#![cfg(all(feature = "diesel-backend", feature = "s3-storage"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_query,
    sql_types::{BigInt, Text, Timestamptz},
};
use mp_server::{
    config::{BucketConfig, BucketPolicy, LocalStorageConfig, S3StorageConfig},
    db::DbPool,
    repository::diesel_impl::upload_session::{
        NewUploadSession, UploadPurpose, UploadSession, UploadSessionRepository, UploadSessionState,
    },
    services::upload_session::{CreateUploadSession, UploadSessionScope, UploadSessionService},
    storage::{
        DirectS3StorageBackend, LocalStorageBackend, ObjectKey, StorageBackend, StorageError,
    },
    upload_session_reaper::UploadSessionReaper,
    worker::{lease, Clock, Worker, WorkerCtx, WorkerError},
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const BUCKET: &str = "mp-reaper-contract";

struct TestClock(Mutex<DateTime<Utc>>);

impl Clock for TestClock {
    /// Reads the time at which the test wants to run maintenance.
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// Prepares a migrated database and a non-owner login for the real worker process.
fn runtime_database() -> (PgConnection, String) {
    let url = pg_test_db::fresh_database_url("upload_reaper_runtime");
    let mut admin = PgConnection::establish(&url).unwrap();
    admin
        .batch_execute(concat!(
            "DO $$ BEGIN CREATE ROLE mp_upload_reaper_runtime LOGIN; ",
            "EXCEPTION WHEN duplicate_object THEN NULL; END $$; ",
            // Startup initializes the PostgreSQL Casbin catalog using the identity app role.
            "GRANT mp_platform_worker, mp_file_worker, mp_analytics_worker, mp_identity_app ",
            "TO mp_upload_reaper_runtime; ",
            "CREATE TABLE public.__diesel_schema_migrations (",
            "version varchar(50) PRIMARY KEY, run_on timestamp NOT NULL DEFAULT now()); ",
            "GRANT SELECT ON public.__diesel_schema_migrations TO mp_upload_reaper_runtime;"
        ))
        .unwrap();
    for (path, _) in mp_migrations::embedded::EMBEDDED_FILES {
        let Some((set, migration)) = path
            .strip_suffix("/up.sql")
            .and_then(|path| path.split_once('/'))
        else {
            continue;
        };
        if set == "im" && !cfg!(feature = "im") {
            continue;
        }
        let version = migration.split_once('_').unwrap().0.replace('-', "");
        sql_query("INSERT INTO public.__diesel_schema_migrations (version) VALUES ($1)")
            .bind::<Text, _>(version)
            .execute(&mut admin)
            .unwrap();
    }
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username("mp_upload_reaper_runtime").unwrap();
    runtime.set_password(None).unwrap();
    (admin, runtime.to_string())
}

/// Starts the unmodified server binary with the worker role and the fixture's local volume.
fn runtime_command(
    directory: &Path,
    database_url: &str,
    storage_path: &Path,
    port: u16,
) -> tokio::process::Command {
    let locales = directory.join("locales");
    std::fs::create_dir(&locales).unwrap();
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    for locale in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
        std::fs::copy(project.join("locales").join(locale), locales.join(locale)).unwrap();
    }
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(directory)
        .env("DATABASE_URL", database_url)
        .env("CASBIN_MODEL_PATH", project.join("casbin/model.conf"))
        .env("MP_ROLE", "worker")
        .env("AUDIT_BACKEND", "none")
        .env("STORAGE_BACKEND", "local")
        .env("FS_LOCAL_BASE_PATH", storage_path)
        .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true);
    for name in [
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "LD_LIBRARY_PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// Configures clients against the disposable MinIO fixture.
fn minio_config() -> S3StorageConfig {
    let endpoint = std::env::var("MP_TEST_S3_ENDPOINT").expect("isolated MinIO fixture");
    let url = reqwest::Url::parse(&endpoint).unwrap();
    assert!(url
        .socket_addrs(|| None)
        .unwrap()
        .iter()
        .all(|address| address.ip().is_loopback()));
    S3StorageConfig {
        endpoint,
        access_key: std::env::var("MP_TEST_S3_ACCESS_KEY")
            .unwrap_or_else(|_| "mp_test_only".into())
            .into(),
        secret_key: std::env::var("MP_TEST_S3_SECRET_KEY")
            .unwrap_or_else(|_| "mp_test_only_password".into())
            .into(),
        buckets: vec![BucketConfig {
            name: BUCKET.into(),
            policy: BucketPolicy::Private,
        }],
        ..Default::default()
    }
}

/// Uses the production storage client against the disposable MinIO fixture.
async fn minio() -> Arc<dyn StorageBackend> {
    let storage = DirectS3StorageBackend::new(minio_config());
    storage.init().await.unwrap();
    Arc::new(storage)
}

/// Opens a real file-worker lease for one disposable database.
fn worker_context(pool: &DbPool, worker: &UploadSessionReaper) -> WorkerCtx {
    let holder = "upload-reaper-contract";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        holder,
        Duration::from_secs(120),
    )
    .unwrap()
    .unwrap();
    WorkerCtx {
        pool: pool.clone(),
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    }
}

/// Reads one row using the repository's tenant-scoped path.
fn read_session(pool: &DbPool, tenant: Uuid, id: Uuid) -> UploadSession {
    UploadSessionRepository::find(&mut pool.get().unwrap(), tenant, id)
        .unwrap()
        .unwrap()
}

/// A persisted MinIO session survives its exact boundary and is reclaimed a minute later.
#[tokio::test]
async fn should_reap_a_minio_upload_after_its_24_hour_expiration() {
    // given
    let storage = minio().await;
    let pool = pg_test_db::fresh_pool("minio_upload_reaper", 2);
    let tenant = Uuid::new_v4();
    let app = Uuid::new_v4();
    let key = ObjectKey::package(tenant, app, Uuid::new_v4());
    let service = UploadSessionService::new(pool.clone(), storage.clone());
    let created = service
        .create(
            tenant,
            CreateUploadSession {
                miniapp_id: app,
                user_id: None,
                file_id: None,
                purpose: UploadPurpose::Package,
                bucket: BUCKET.into(),
                key: key.clone(),
                content_type: None,
                total_size: 4,
                part_size: None,
                max_total_size: 4,
                sha256: None,
                meta: Default::default(),
            },
        )
        .await
        .unwrap();
    let upload_id = read_session(&pool, tenant, created.id)
        .data
        .storage_upload_id
        .unwrap();
    storage
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"data".to_vec())
        .await
        .unwrap();
    let clock = Arc::new(TestClock(Mutex::new(created.expires_at)));
    let worker = UploadSessionReaper::with_clock(storage.clone(), clock.clone());
    let context = worker_context(&pool, &worker);
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    assert_eq!(
        read_session(&pool, tenant, created.id).state,
        UploadSessionState::Open
    );
    assert_eq!(
        storage
            .list_parts(BUCKET, key.as_str(), &upload_id)
            .await
            .unwrap()
            .len(),
        1
    );

    // when
    *clock.0.lock().unwrap() += TimeDelta::minutes(1);
    let stale = WorkerCtx {
        fencing: context.fencing + 1,
        cancel: CancellationToken::new(),
        ..context.clone()
    };
    assert!(matches!(
        worker.tick(&stale).await,
        Err(WorkerError::LeaseLost)
    ));
    assert!(stale.cancel.is_cancelled());
    assert_eq!(
        read_session(&pool, tenant, created.id).state,
        UploadSessionState::Open
    );
    assert_eq!(
        storage
            .list_parts(BUCKET, key.as_str(), &upload_id)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(worker.tick(&context).await.unwrap(), 1);

    // then
    assert_eq!(
        read_session(&pool, tenant, created.id).state,
        UploadSessionState::Expired
    );
    assert!(matches!(
        storage.list_parts(BUCKET, key.as_str(), &upload_id).await,
        Err(StorageError::MultipartError(_)),
    ));
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
}

/// A failed MinIO cleanup keeps its row retryable and allows other rows to progress.
#[tokio::test]
async fn should_retry_an_unpublished_minio_object_after_storage_access_recovers() {
    use mp_server::errors::{ErrorCode, JsonApiError};

    // given
    let backend = minio().await;
    let pool = pg_test_db::fresh_pool("upload_reaper_retry", 2);
    let tenant = Uuid::new_v4();
    let app = Uuid::new_v4();
    let key = ObjectKey::package(tenant, app, Uuid::new_v4());
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let upload = service
        .create(
            tenant,
            CreateUploadSession {
                miniapp_id: app,
                user_id: None,
                file_id: None,
                purpose: UploadPurpose::Package,
                bucket: BUCKET.into(),
                key: key.clone(),
                content_type: None,
                total_size: 4,
                part_size: None,
                max_total_size: 4,
                sha256: None,
                meta: Default::default(),
            },
        )
        .await
        .unwrap();
    let upload_id = read_session(&pool, tenant, upload.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"data".to_vec())
        .await
        .unwrap();
    let scope = UploadSessionScope {
        tenant_id: tenant,
        miniapp_id: app,
        purpose: UploadPurpose::Package,
        user_id: None,
    };
    let result = service
        .complete(scope, upload.id, vec![part.etag], |_, _, _| {
            Err(JsonApiError::new(ErrorCode::ServiceUnavailable))
        })
        .await;
    assert_eq!(result.unwrap_err().code, ErrorCode::ServiceUnavailable);
    assert_eq!(
        backend.download(BUCKET, key.as_str()).await.unwrap(),
        b"data"
    );
    let uninitialized = UploadSessionRepository::create(
        &mut pool.get().unwrap(),
        tenant,
        &NewUploadSession {
            miniapp_id: app,
            user_id: None,
            file_id: None,
            purpose: UploadPurpose::Package,
            meta: serde_json::json!({}),
            storage_upload_id: None,
            part_size: 8 * 1024 * 1024,
            total_size: 4,
            sha256: None,
            expires_at: upload.expires_at + TimeDelta::seconds(1),
        },
    )
    .unwrap();
    let clock = Arc::new(TestClock(Mutex::new(
        upload.expires_at + TimeDelta::minutes(1),
    )));
    let reaper = UploadSessionReaper::with_clock(backend.clone(), clock.clone());
    let context = worker_context(&pool, &reaper);
    let mut rejected_config = minio_config();
    rejected_config.secret_key = "fixture-invalid-key".to_owned().into();
    let denied = UploadSessionReaper::with_clock(
        Arc::new(DirectS3StorageBackend::new(rejected_config)),
        clock,
    );

    // when
    assert!(denied.tick(&context).await.is_err());
    assert_eq!(
        read_session(&pool, tenant, upload.id).state,
        UploadSessionState::Open
    );
    assert_eq!(
        read_session(&pool, tenant, uninitialized.id).state,
        UploadSessionState::Expired
    );
    assert!(backend.exists(BUCKET, key.as_str()).await.unwrap());
    assert_eq!(reaper.tick(&context).await.unwrap(), 1);

    // then
    let stored = read_session(&pool, tenant, upload.id);
    assert_eq!(stored.state, UploadSessionState::Expired);
    assert!(stored.parts_done.is_empty());
    assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
}

/// A tick reclaims at most 1,000 eligible rows across tenants.
#[tokio::test]
async fn should_reap_at_most_one_thousand_sessions_in_one_tick() {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }

    // given
    let pool = pg_test_db::fresh_pool("upload_reaper_batch", 2);
    let now = Utc::now();
    sql_query(concat!(
        "INSERT INTO mp_file.upload_session (tenant_id, miniapp_id, purpose, part_size, total_size, expires_at) ",
        "SELECT (CASE WHEN n % 2 = 0 THEN '00000000-0000-0000-0000-000000000001' ",
        "ELSE '00000000-0000-0000-0000-000000000002' END)::uuid, ",
        "'00000000-0000-0000-0000-000000000003'::uuid, 'package', 8388608, 4, $1 ",
        "FROM generate_series(1, 1001) AS rows(n)"
    )).bind::<Timestamptz, _>(now - TimeDelta::minutes(1))
        .execute(&mut pool.get().unwrap()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorageBackend::new(LocalStorageConfig {
        base_path: scratch.path().to_str().unwrap().into(),
        ..Default::default()
    }));
    let worker = UploadSessionReaper::with_clock(storage, Arc::new(TestClock(Mutex::new(now))));
    let context = worker_context(&pool, &worker);

    // when
    assert_eq!(worker.tick(&context).await.unwrap(), 1000);

    // then
    let remaining = sql_query(
        "SELECT count(*)::bigint AS count FROM mp_file.upload_session WHERE state='open'",
    )
    .get_result::<Count>(&mut pool.get().unwrap())
    .unwrap();
    assert_eq!(remaining.count, 1);
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
}

/// The real worker startup runs the reaper under the restricted login.
#[tokio::test]
async fn should_register_the_reaper_in_the_worker_process() {
    // given
    let (mut admin, runtime_url) = runtime_database();
    let scratch = tempfile::tempdir().unwrap();
    let local = scratch.path().join("uploads");
    let backend = LocalStorageBackend::new(LocalStorageConfig {
        base_path: local.to_str().unwrap().into(),
        ..Default::default()
    });
    backend.init().await.unwrap();
    let tenant = Uuid::new_v4();
    let app = Uuid::new_v4();
    let key = ObjectKey::package(tenant, app, Uuid::new_v4());
    let upload_id = backend
        .init_multipart("private", key.as_str(), None)
        .await
        .unwrap();
    backend
        .upload_part("private", key.as_str(), &upload_id, 1, b"data".to_vec())
        .await
        .unwrap();
    let session = UploadSessionRepository::create(
        &mut admin,
        tenant,
        &NewUploadSession {
            miniapp_id: app,
            user_id: None,
            file_id: None,
            purpose: UploadPurpose::Package,
            meta: serde_json::json!({"bucket":"private","storage_key":key.as_str()}),
            storage_upload_id: Some(upload_id.clone()),
            part_size: 8 * 1024 * 1024,
            total_size: 4,
            sha256: None,
            expires_at: Utc::now() - TimeDelta::minutes(1),
        },
    )
    .unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    // when
    let mut process = runtime_command(scratch.path(), &runtime_url, &local, port)
        .spawn()
        .unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/api/v1/health/ready");
    let mut booted = false;
    let result = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            assert!(
                process.try_wait().unwrap().is_none(),
                "worker process exited during startup"
            );
            if !booted {
                booted = client.get(&url).send().await.is_ok();
            }
            if booted
                && UploadSessionRepository::find(&mut admin, tenant, session.id)
                    .unwrap()
                    .unwrap()
                    .state
                    == UploadSessionState::Expired
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(70)).await;
        }
    })
    .await;
    process.kill().await.unwrap();

    // then
    assert!(booted, "worker process must reach the HTTP entry point");
    result.expect("worker process should expire the queued upload");
    assert!(matches!(
        backend
            .list_parts("private", key.as_str(), &upload_id)
            .await,
        Err(StorageError::MultipartError(_)),
    ));
}
