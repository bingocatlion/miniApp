//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions against a
//! throwaway, fully migrated PostgreSQL database; metric labels use the PostgreSQL backend label.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use mp_server::monitoring::SystemMetrics;
use mp_server::repository::diesel_impl::DieselUserRepository;
use mp_server::repository::{DatabaseManager, NewUserEntity, UserRepository};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

static DATABASE_ENV_MUTEX: Mutex<()> = Mutex::new(());

/// Captures every core user operation on a non-owner connection with RLS active.
#[tokio::test]
async fn user_repository_methods_carry_tenant_predicates() {
    use diesel::{
        connection::SimpleConnection,
        prelude::*,
        r2d2::{ConnectionManager, Pool},
    };
    use mp_server::{
        assert_tenant_predicate,
        db::DbPool,
        repository::{Pagination, RepositoryError, UpdateUserEntity, UserFilter},
    };

    let url = pg_test_db::fresh_database_url("user_repository_tenant_predicates");
    let mut owner = PgConnection::establish(&url).unwrap();
    let own = Uuid::now_v7();
    let foreign = Uuid::now_v7();
    let login = format!("user_repo_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app TO {login};
         INSERT INTO public.tenants (id,name,domain) VALUES
           ('{own}','User tenant','users.fixture.test'), ('{foreign}','Other tenant','other.fixture.test');
         INSERT INTO public.users (id,tenant_id,username,email,password_hash) VALUES
           (911,'{own}','same-name','local@fixture.test','fixture'),
           (912,'{foreign}','same-name','foreign@fixture.test','fixture'),
           (913,'{foreign}','taken-globally','owner@fixture.test','fixture');"
    )).unwrap();
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username(&login).unwrap();
    runtime.set_password(None).unwrap();
    let pool: DbPool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(runtime.as_str()))
        .unwrap();
    let users = DieselUserRepository::new(pool.clone());

    assert_tenant_predicate!(pool, {
        let found = users
            .find_by_id(911)
            .await
            .unwrap()
            .expect("legacy ID lookup under RLS");
        assert_eq!(found.tenant_id, own);
        assert_eq!(
            users
                .find_by_username(own, "same-name")
                .await
                .unwrap()
                .unwrap()
                .id,
            911
        );
        assert_eq!(
            users
                .find_by_username(foreign, "same-name")
                .await
                .unwrap()
                .unwrap()
                .id,
            912
        );
        assert!(users
            .find_by_email(own, "foreign@fixture.test")
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            users
                .find_by_email(foreign, "foreign@fixture.test")
                .await
                .unwrap()
                .unwrap()
                .id,
            912
        );
        assert!(users
            .find_by_username_global("same-name")
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            users
                .find_by_username_global("taken-globally")
                .await
                .unwrap()
                .unwrap()
                .id,
            913
        );
        assert!(users.username_exists(own, "same-name").await.unwrap());
        assert!(!users.username_exists(own, "taken-globally").await.unwrap());
        assert!(users.email_exists(own, "local@fixture.test").await.unwrap());
        assert!(!users
            .email_exists(own, "foreign@fixture.test")
            .await
            .unwrap());

        let created = users
            .create(NewUserEntity::new(
                914,
                own,
                "tenant-create".into(),
                "new@fixture.test".into(),
                "fixture".into(),
            ))
            .await
            .unwrap();
        assert_eq!(created.tenant_id, own);
        assert!(matches!(
            users.update_username(914, "taken-globally").await,
            Err(RepositoryError::AlreadyExists(_))
        ));
        let updated = users
            .update(
                914,
                UpdateUserEntity {
                    real_name: Some("Scoped account".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.real_name.as_deref(), Some("Scoped account"));
        assert_eq!(
            users
                .update_username(914, "renamed")
                .await
                .unwrap()
                .username,
            "renamed"
        );
        let scoped = users
            .list(
                UserFilter {
                    tenant_id: Some(own),
                    ..Default::default()
                },
                Pagination::new(1, 20),
            )
            .await
            .unwrap();
        assert_eq!(scoped.total, 2);
        assert!(scoped.items.iter().all(|user| user.tenant_id == own));
        assert!(
            users
                .list(UserFilter::default(), Pagination::new(1, 20))
                .await
                .is_err(),
            "an identity writer has no operator directory access"
        );
        owner
            .batch_execute(&format!(
                "GRANT mp_ops_readonly TO {login} WITH INHERIT FALSE, SET TRUE"
            ))
            .unwrap();
        let system = users
            .list(
                UserFilter {
                    search: Some("fixture.test".into()),
                    ..Default::default()
                },
                Pagination::new(1, 20),
            )
            .await
            .unwrap();
        assert_eq!(system.total, 4);
        users.soft_delete(914).await.unwrap();
        assert!(users.find_by_id(914).await.unwrap().is_none());
        assert!(users
            .find_by_username_global("renamed")
            .await
            .unwrap()
            .is_none());
        assert!(!users.email_exists(own, "new@fixture.test").await.unwrap());
        users.soft_delete(-1).await.unwrap();
    });

    // The single pooled connection is reused across tenants and returns to its original role and scope.
    let mut conn = pool.get().unwrap();
    let visible: i64 = mp_server::schema::users::table
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(visible, 0);
    assert!(
        mp_server::repository::diesel_impl::tenant_tx::current_tenant(&mut conn)
            .unwrap()
            .is_none()
    );
    drop(conn);

    // Two different tenant accounts must not win the same global legacy rename.
    let concurrent_pool: DbPool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(runtime.as_str()))
        .unwrap();
    let concurrent_users = DieselUserRepository::new(concurrent_pool);
    let (left, right) = tokio::join!(
        concurrent_users.update_username(911, "contended-name"),
        concurrent_users.update_username(912, "contended-name"),
    );
    assert!(matches!(
        (left, right),
        (Ok(_), Err(RepositoryError::AlreadyExists(_)))
            | (Err(RepositoryError::AlreadyExists(_)), Ok(_))
    ));
}

struct EnvVarRestore {
    key: &'static str,
    value: Option<String>,
}

impl EnvVarRestore {
    fn capture(key: &'static str) -> Self {
        Self {
            key,
            value: std::env::var(key).ok(),
        }
    }
}

impl Drop for EnvVarRestore {
    fn drop(&mut self) {
        match &self.value {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

#[derive(Clone, Default)]
struct CapturedLogs {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl CapturedLogs {
    /// Captured JSON log text with the per-event `"timestamp":"…"` field removed: the timestamp is not log
    /// content, and its digits (e.g. `…47.770127Z`) can collide with the IDs the sanitization asserts reject.
    fn text(&self) -> String {
        let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
        let raw = String::from_utf8(bytes.clone()).expect("captured logs should be utf-8");
        strip_json_timestamps(&raw)
    }
}

/// Removes every `"timestamp":"<value>",` member emitted by the tracing JSON formatter.
fn strip_json_timestamps(raw: &str) -> String {
    const KEY: &str = "\"timestamp\":\"";
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find(KEY) {
        out.push_str(&rest[..start]);
        let after = &rest[start + KEY.len()..];
        let end = after.find('"').map(|i| i + 1).unwrap_or(after.len());
        let mut tail = &after[end..];
        if let Some(stripped) = tail.strip_prefix(',') {
            tail = stripped;
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

struct CapturedLogWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl Write for CapturedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes
            .lock()
            .expect("captured logs mutex poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CapturedLogWriter {
            bytes: Arc::clone(&self.bytes),
        }
    }
}

fn pg_pool() -> mp_server::db::DbPool {
    // SQLite parity: FK enforcement off, as in the original in-memory SQLite test.
    pg_test_db::fresh_pool_with_setup("user_repository", 1, "")
}

#[test]
fn postgres_user_repository_real_diesel_path_emits_slow_query_log() {
    // Serialize with the other tests in this binary (tracing callsite interest race; see auth refresh port).
    let _env_guard = DATABASE_ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    let previous_threshold = std::env::var("USER_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("USER_REPOSITORY_SLOW_QUERY_MS", "1");

    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000de01").expect("tenant id should be valid");
    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    let result = tracing::subscriber::with_default(subscriber, || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build user repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselUserRepository::new(pool);
        let result = runtime.block_on(repo.create(NewUserEntity {
            id: 424242,
            tenant_id,
            username: "commercial_launch_user".to_string(),
            email: "commercial-launch-user@example.test".to_string(),
            password_hash: "commercial-launch-password-hash".to_string(),
            real_name: Some("Commercial Launch User".to_string()),
            avatar: Some("https://cdn.example.test/users/commercial-launch.png".to_string()),
            phone: Some("+15550104242".to_string()),
            is_active: true,
        }));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("USER_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("USER_REPOSITORY_SLOW_QUERY_MS"),
    }

    let user = result.expect("postgres diesel user create should succeed");
    assert_eq!(user.id, 424242);
    assert_eq!(user.tenant_id, tenant_id);
    assert_eq!(user.username, "commercial_launch_user");
    assert_eq!(user.email, "commercial-launch-user@example.test");
    assert_eq!(user.password_hash, "commercial-launch-password-hash");
    assert_eq!(user.real_name.as_deref(), Some("Commercial Launch User"));
    assert_eq!(
        user.avatar.as_deref(),
        Some("https://cdn.example.test/users/commercial-launch.png")
    );
    assert_eq!(user.phone.as_deref(), Some("+15550104242"));
    assert!(user.is_active);

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel user repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"user\""));
    assert!(output.contains("\"op_name\":\"user_repository.diesel.create\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000de01")
            && !output.contains("424242")
            && !output.contains("commercial_launch_user")
            && !output.contains("commercial-launch-user@example.test")
            && !output.contains("commercial-launch-password-hash")
            && !output.contains("Commercial Launch User")
            && !output.contains("https://cdn.example.test/users/commercial-launch.png")
            && !output.contains("+15550104242")
            && !output.contains("INSERT")
            && !output.contains("users")
            && !output.contains("tenant_id")
            && !output.contains("username")
            && !output.contains("email")
            && !output.contains("password_hash")
            && !output.contains("real_name")
            && !output.contains("avatar")
            && !output.contains("phone"),
        "postgres diesel user slow-query logs must stay sanitized: {output}"
    );
}

#[test]
fn ported_sqlite_database_manager_real_repository_path_exports_db_observability_metrics() {
    let _env_guard = DATABASE_ENV_MUTEX
        .lock()
        .expect("postgres database env mutex poisoned");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build postgres observability test runtime");

    let system_metrics = Arc::new(SystemMetrics::default());
    let database_url = pg_test_db::with_relaxed_foreign_keys(&pg_test_db::fresh_database_url(
        "user_repository_manager",
    ));
    let _backend_restore = EnvVarRestore::capture("DATABASE_BACKEND");
    let _postgres_url_restore = EnvVarRestore::capture("SQLITE_DATABASE_URL");
    let _database_url_restore = EnvVarRestore::capture("DATABASE_URL");

    std::env::set_var("DATABASE_BACKEND", "postgres");
    std::env::remove_var("SQLITE_DATABASE_URL");
    std::env::set_var("DATABASE_URL", &database_url);

    let mut manager = runtime
        .block_on(DatabaseManager::from_env())
        .expect("create postgres DatabaseManager from env");
    manager.set_system_metrics(Arc::clone(&system_metrics));
    {
        use diesel::connection::SimpleConnection;
        let pool = manager
            .diesel_pool()
            .expect("postgres DatabaseManager should expose diesel pool");
        let mut conn = pool.get().expect("get postgres DatabaseManager connection");
        conn.batch_execute(
            r#"
            CREATE TABLE IF NOT EXISTS public.users (
                id BIGINT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                username VARCHAR(50) NOT NULL,
                email VARCHAR(100) NOT NULL,
                password_hash VARCHAR(255) NOT NULL,
                real_name VARCHAR(100),
                avatar VARCHAR(500),
                phone VARCHAR(20),
                is_active BOOLEAN NOT NULL DEFAULT TRUE,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                deleted_at TEXT,
                CONSTRAINT unique_tenant_username UNIQUE(tenant_id, username),
                CONSTRAINT unique_tenant_email UNIQUE(tenant_id, email)
            );
            "#,
        )
        .expect("create postgres DatabaseManager user schema");
    }
    let repo = manager.user_repository();
    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000db11").expect("tenant id should be valid");

    let created = runtime
        .block_on(repo.create(NewUserEntity {
            id: 515151,
            tenant_id,
            username: "postgres_observed_user".to_string(),
            email: "postgres-observed-user@example.test".to_string(),
            password_hash: "postgres-observed-password-hash".to_string(),
            real_name: Some("PostgreSQL Observed User".to_string()),
            avatar: None,
            phone: None,
            is_active: true,
        }))
        .expect("postgres observed user create should succeed");
    assert_eq!(created.id, 515151);

    let found = runtime
        .block_on(repo.find_by_id(515151))
        .expect("postgres observed user read should succeed")
        .expect("postgres observed user should exist");
    assert_eq!(found.username, "postgres_observed_user");

    {
        use diesel::connection::SimpleConnection;
        let pool = manager
            .diesel_pool()
            .expect("postgres DatabaseManager should expose diesel pool");
        let mut conn = pool.get().expect("get postgres DatabaseManager connection");
        // PostgreSQL schema has dependents (SQLite had none): CASCADE keeps the controlled-error scenario.
        conn.batch_execute("DROP TABLE users CASCADE;")
            .expect("drop postgres users table to exercise controlled read error");
    }
    let missing = runtime.block_on(repo.find_by_id(515151));
    assert!(
        missing.is_err(),
        "missing postgres users table should produce a controlled repository error"
    );

    let mut metrics = String::new();
    system_metrics.db.append_prometheus_metrics(&mut metrics);

    assert!(
        metrics.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"user\",operation=\"write\",status=\"ok\"} 1"
        ),
        "postgres write metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"user\",operation=\"read\",status=\"ok\"} 1"
        ),
        "postgres read metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"user\",operation=\"read\",status=\"error\"} 1"
        ),
        "postgres controlled error metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_operation_duration_seconds_count{db_backend=\"postgres\",repository=\"user\",operation=\"read\"} 2"
        ),
        "postgres duration count metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains("backend_db_errors_total{db_backend=\"postgres\",error_class=\"repository_error\"} 1"),
        "postgres repository error metric missing from real DatabaseManager repository path: {metrics}"
    );
    // Exact open/idle counts are timing-dependent here: r2d2 `min_idle` replenishment may open a third connection
    // after the read/write/error sequence (observed open=3 idle=3, recorded defect S3). Exact checkout/checkin
    // counts are asserted by `postgres_database_manager_pool_gauge_tracks_checkout_and_checkin`; this path asserts
    // that the gauges are exported and consistent and that no connection leaked. (The bridge is process-global, so
    // pools of earlier tests in this binary are counted too: no upper bound from this pool's max_size.)
    let gauges = pool_gauges(&system_metrics);
    assert_eq!(
        gauges.active, 0,
        "no connection may stay checked out: {gauges:?}"
    );
    assert_eq!(
        gauges.open, gauges.idle,
        "every open connection is idle after the sequence: {gauges:?}"
    );
    assert!(
        gauges.open >= 2,
        "the warmed pool (min_idle = 2) must be counted: {gauges:?}"
    );
    assert!(
        !metrics.contains("515151")
            && !metrics.contains("postgres_observed_user")
            && !metrics.contains("postgres-observed-user@example.test"),
        "postgres DB metrics must not expose high-cardinality user data: {metrics}"
    );
}

#[test]
fn postgres_database_manager_pool_gauge_tracks_checkout_and_checkin() {
    let _env_guard = DATABASE_ENV_MUTEX
        .lock()
        .expect("postgres database env mutex poisoned");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build postgres pool gauge test runtime");

    let system_metrics = Arc::new(SystemMetrics::default());
    let database_url = pg_test_db::with_relaxed_foreign_keys(&pg_test_db::fresh_database_url(
        "user_repository_manager",
    ));
    let _backend_restore = EnvVarRestore::capture("DATABASE_BACKEND");
    let _postgres_url_restore = EnvVarRestore::capture("SQLITE_DATABASE_URL");
    let _database_url_restore = EnvVarRestore::capture("DATABASE_URL");

    std::env::set_var("DATABASE_BACKEND", "postgres");
    std::env::remove_var("SQLITE_DATABASE_URL");
    std::env::set_var("DATABASE_URL", &database_url);

    let mut manager = runtime
        .block_on(DatabaseManager::from_env())
        .expect("create postgres DatabaseManager from env");
    manager.set_system_metrics(Arc::clone(&system_metrics));

    let pool = manager
        .diesel_pool()
        .expect("postgres DatabaseManager should expose diesel pool");

    // The pool metrics bridge is process-global (src/db.rs `sql_pool_metrics_bridge`): connections of pools that an
    // earlier test in this binary built and dropped stay counted. Checkout/checkin are therefore asserted as exact
    // deltas against the initial reading; the initial reading itself must show this pool warmed (min_idle = 2).
    let initial = pool_gauges(&system_metrics);
    assert_eq!(
        initial.active, 0,
        "no connection checked out initially: {initial:?}"
    );
    assert_eq!(
        initial.open, initial.idle,
        "initial connections are idle: {initial:?}"
    );
    assert!(
        initial.open >= 2,
        "postgres initial pool open gauge must reflect warmed pool: {initial:?}"
    );

    let held_conn = pool.get().expect("checkout postgres pooled connection");

    let checked_out = pool_gauges(&system_metrics);
    assert_eq!(
        checked_out,
        PoolGauges {
            open: initial.open,
            idle: initial.idle - 1,
            active: 1
        },
        "postgres checkout must keep open stable, decrement idle and increment active"
    );

    drop(held_conn);

    assert_eq!(
        pool_gauges(&system_metrics),
        initial,
        "postgres checkin must restore the initial gauges"
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PoolGauges {
    open: u64,
    idle: u64,
    active: u64,
}

/// Current `backend_db_pool_connections` gauges of the postgres backend.
fn pool_gauges(system_metrics: &SystemMetrics) -> PoolGauges {
    let mut metrics = String::new();
    system_metrics.db.append_prometheus_metrics(&mut metrics);
    let gauge = |state: &str| -> u64 {
        let prefix =
            format!("backend_db_pool_connections{{db_backend=\"postgres\",state=\"{state}\"}} ");
        metrics
            .lines()
            .find_map(|line| line.strip_prefix(prefix.as_str()))
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or_else(|| panic!("postgres pool {state} gauge missing: {metrics}"))
    };
    PoolGauges {
        open: gauge("open"),
        idle: gauge("idle"),
        active: gauge("active"),
    }
}

// f2 task 7.5: the shared RLS cases for public.users.
#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

tenant_rls_shared_cases! {
    users_rls,
    table: "public.users",
    role: "mp_identity_app",
    key: "tenant_id",
    seed: |t: uuid::Uuid, n: i64| format!("INSERT INTO public.users (id, tenant_id, username, email, password_hash) VALUES ({}, '{t}', 'rls_u{n}', 'rls{n}@x.test', 'h')", 7_500_000 + n),
}
