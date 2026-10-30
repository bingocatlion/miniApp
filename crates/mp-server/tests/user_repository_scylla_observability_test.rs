#![cfg(feature = "scylla-backend")]

use mp_server::monitoring::SystemMetrics;
use mp_server::repository::{DatabaseManager, NewUserEntity};
use scylla::client::session_builder::SessionBuilder;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

static SCYLLA_DATABASE_ENV_MUTEX: Mutex<()> = Mutex::new(());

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

fn scylla_required() -> bool {
    std::env::var("USER_REPOSITORY_SCYLLA_OBSERVABILITY_REQUIRED").is_ok()
}

fn unique_keyspace_name() -> String {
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

fn require_scylla_contact_points() -> Option<String> {
    match std::env::var("SCYLLA_CONTACT_POINTS") {
        Ok(value) => Some(value),
        Err(_) if scylla_required() => {
            panic!(
                "SCYLLA_CONTACT_POINTS must be set when USER_REPOSITORY_SCYLLA_OBSERVABILITY_REQUIRED=1"
            )
        }
        Err(_) => None,
    }
}

async fn create_admin_session(contact_points: &str) -> scylla::client::session::Session {
    let points: Vec<&str> = contact_points.split(',').collect();
    SessionBuilder::new()
        .known_nodes(&points)
        .build()
        .await
        .expect("create scylla admin session")
}

#[test]
fn scylla_database_manager_real_repository_path_exports_db_observability_metrics() {
    let Some(contact_points) = require_scylla_contact_points() else {
        println!("Skipping ScyllaDB DB observability test: SCYLLA_CONTACT_POINTS not set");
        return;
    };

    let _env_guard = SCYLLA_DATABASE_ENV_MUTEX
        .lock()
        .expect("scylla database env mutex poisoned");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build scylla observability test runtime");

    let system_metrics = Arc::new(SystemMetrics::default());
    let keyspace_name = unique_keyspace_name();
    let _backend_restore = EnvVarRestore::capture("DATABASE_BACKEND");
    let _contact_points_restore = EnvVarRestore::capture("SCYLLA_CONTACT_POINTS");
    let _keyspace_restore = EnvVarRestore::capture("SCYLLA_KEYSPACE");

    let admin_session = runtime.block_on(create_admin_session(&contact_points));
    runtime
        .block_on(admin_session.query_unpaged(
            format!(
                "CREATE KEYSPACE IF NOT EXISTS {} WITH REPLICATION = {{'class': 'NetworkTopologyStrategy', 'datacenter1': 1}}",
                keyspace_name
            ),
            &[],
        ))
        .expect("create isolated scylla observability keyspace");

    std::env::set_var("DATABASE_BACKEND", "scylladb");
    std::env::set_var("SCYLLA_CONTACT_POINTS", &contact_points);
    std::env::set_var("SCYLLA_KEYSPACE", &keyspace_name);

    let mut manager = runtime
        .block_on(DatabaseManager::from_env())
        .expect("create scylla DatabaseManager from env");
    manager.set_system_metrics(Arc::clone(&system_metrics));

    runtime
        .block_on(mp_server::repository::scylla_impl::init_schema(
            manager
                .scylla_session()
                .expect("scylla DatabaseManager should expose session")
                .as_ref(),
        ))
        .expect("create scylla DatabaseManager schema");

    let repo = manager.user_repository();
    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000db41").expect("tenant id should be valid");

    let created = runtime
        .block_on(repo.create(NewUserEntity {
            id: 818181,
            tenant_id,
            username: "scylla_observed_user".to_string(),
            email: "scylla-observed-user@example.test".to_string(),
            password_hash: "scylla-observed-password-hash".to_string(),
            real_name: Some("Scylla Observed User".to_string()),
            avatar: None,
            phone: None,
            is_active: true,
        }))
        .expect("scylla observed user create should succeed");
    assert_eq!(created.id, 818181);

    let found = runtime
        .block_on(repo.find_by_id(818181))
        .expect("scylla observed user read should succeed")
        .expect("scylla observed user should exist");
    assert_eq!(found.username, "scylla_observed_user");

    runtime
        .block_on(
            manager
                .scylla_session()
                .expect("scylla DatabaseManager should expose session")
                .query_unpaged("DROP TABLE users", &[]),
        )
        .expect("drop scylla users table to exercise controlled read error");
    let missing = runtime.block_on(repo.find_by_id(818181));
    assert!(
        missing.is_err(),
        "missing scylla users table should produce a controlled repository error"
    );

    let mut metrics = String::new();
    system_metrics.db.append_prometheus_metrics(&mut metrics);

    assert!(
        metrics.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"user\",operation=\"write\",status=\"ok\"} 1"
        ),
        "scylla write metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"user\",operation=\"read\",status=\"ok\"} 1"
        ),
        "scylla read metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"user\",operation=\"read\",status=\"error\"} 1"
        ),
        "scylla controlled error metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_operation_duration_seconds_count{db_backend=\"scylladb\",repository=\"user\",operation=\"read\"} 2"
        ),
        "scylla duration count metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        metrics.contains(
            "backend_db_errors_total{db_backend=\"scylladb\",error_class=\"repository_error\"} 1"
        ),
        "scylla repository error metric missing from real DatabaseManager repository path: {metrics}"
    );
    assert!(
        !metrics.contains("818181")
            && !metrics.contains("scylla_observed_user")
            && !metrics.contains("scylla-observed-user@example.test"),
        "scylla DB metrics must not expose high-cardinality user data: {metrics}"
    );

    drop(manager);
    runtime
        .block_on(admin_session.query_unpaged(format!("DROP KEYSPACE {}", keyspace_name), &[]))
        .expect("drop isolated scylla observability keyspace");
}
