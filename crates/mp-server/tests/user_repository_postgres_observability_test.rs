#![cfg(feature = "diesel-backend")]

use diesel::connection::SimpleConnection;
use mp_server::monitoring::SystemMetrics;
use mp_server::repository::{DatabaseManager, NewUserEntity};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

static POSTGRES_DATABASE_ENV_MUTEX: Mutex<()> = Mutex::new(());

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

fn postgres_required() -> bool {
    std::env::var("USER_REPOSITORY_POSTGRES_OBSERVABILITY_REQUIRED").is_ok()
}

fn unique_schema_name() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_millis();
    format!(
        "obs_user_repo_{}_{}",
        std::process::id(),
        millis % 1_000_000_000
    )
}

fn require_database_url() -> Option<String> {
    match std::env::var("DATABASE_URL") {
        Ok(value) => Some(value),
        Err(_) if postgres_required() => {
            panic!(
                "DATABASE_URL must be set when USER_REPOSITORY_POSTGRES_OBSERVABILITY_REQUIRED=1"
            )
        }
        Err(_) => None,
    }
}

#[test]
fn postgres_database_manager_real_repository_path_exports_db_observability_metrics() {
    let Some(database_url) = require_database_url() else {
        println!("Skipping PostgreSQL DB observability test: DATABASE_URL not set");
        return;
    };

    let _env_guard = POSTGRES_DATABASE_ENV_MUTEX
        .lock()
        .expect("postgres database env mutex poisoned");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build postgres observability test runtime");

    let system_metrics = Arc::new(SystemMetrics::default());
    let schema_name = unique_schema_name();
    let _backend_restore = EnvVarRestore::capture("DATABASE_BACKEND");
    let _database_url_restore = EnvVarRestore::capture("DATABASE_URL");

    std::env::set_var("DATABASE_BACKEND", "postgres");
    let options_separator = if database_url.contains('?') { "&" } else { "?" };
    std::env::set_var(
        "DATABASE_URL",
        format!("{database_url}{options_separator}options=-csearch_path%3D{schema_name}"),
    );

    let mut manager = runtime
        .block_on(DatabaseManager::from_env())
        .expect("create postgres DatabaseManager from env");
    manager.set_system_metrics(Arc::clone(&system_metrics));

    {
        let pool = manager
            .diesel_pool()
            .expect("postgres DatabaseManager should expose diesel pool");
        let mut conn = pool.get().expect("get postgres DatabaseManager connection");
        conn.batch_execute(&format!(
            r#"
            CREATE SCHEMA IF NOT EXISTS {schema};
            SET search_path TO {schema};
            CREATE TABLE IF NOT EXISTS users (
                id BIGINT PRIMARY KEY,
                tenant_id UUID NOT NULL,
                username VARCHAR(50) NOT NULL,
                email VARCHAR(100) NOT NULL,
                password_hash VARCHAR(255) NOT NULL,
                real_name VARCHAR(100),
                avatar VARCHAR(500),
                phone VARCHAR(20),
                is_active BOOLEAN NOT NULL DEFAULT TRUE,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                deleted_at TIMESTAMPTZ,
                subject_id UUID NOT NULL, -- ab_im.users AB extension (S4-C04) written by the repository
                CONSTRAINT unique_tenant_username UNIQUE(tenant_id, username),
                CONSTRAINT unique_tenant_email UNIQUE(tenant_id, email)
            );
            "#,
            schema = schema_name
        ))
        .expect("create postgres DatabaseManager user schema");
    }

    let repo = manager.user_repository();
    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000db21").expect("tenant id should be valid");

    let created = runtime
        .block_on(repo.create(NewUserEntity {
            id: 616161,
            tenant_id,
            username: "postgres_observed_user".to_string(),
            email: "postgres-observed-user@example.test".to_string(),
            password_hash: "postgres-observed-password-hash".to_string(),
            real_name: Some("Postgres Observed User".to_string()),
            avatar: None,
            phone: None,
            is_active: true,
        }))
        .expect("postgres observed user create should succeed");
    assert_eq!(created.id, 616161);

    let found = runtime
        .block_on(repo.find_by_id(616161))
        .expect("postgres observed user read should succeed")
        .expect("postgres observed user should exist");
    assert_eq!(found.username, "postgres_observed_user");

    {
        let pool = manager
            .diesel_pool()
            .expect("postgres DatabaseManager should expose diesel pool");
        let mut conn = pool.get().expect("get postgres DatabaseManager connection");
        conn.batch_execute(&format!("DROP TABLE {schema}.users;", schema = schema_name))
            .expect("drop postgres users table to exercise controlled read error");
    }
    let missing = runtime.block_on(repo.find_by_id(616161));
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
    assert!(
        !metrics.contains("616161")
            && !metrics.contains("postgres_observed_user")
            && !metrics.contains("postgres-observed-user@example.test"),
        "postgres DB metrics must not expose high-cardinality user data: {metrics}"
    );

    {
        let pool = manager
            .diesel_pool()
            .expect("postgres DatabaseManager should expose diesel pool");
        let mut conn = pool.get().expect("get postgres DatabaseManager connection");
        conn.batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE;",
            schema = schema_name
        ))
        .expect("drop postgres observability schema");
    }
}
