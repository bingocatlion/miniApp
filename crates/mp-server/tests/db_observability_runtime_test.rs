//! Ported from the upstream PostgreSQL runtime test (migration S2, decision Q7-A): the PostgreSQL r2d2 pool built by
//! `establish_connection_pool` must drive the same pool gauge lifecycle (label db_backend="postgres").
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use mp_server::monitoring::SystemMetrics;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

static DATABASE_ENV_MUTEX: Mutex<()> = Mutex::new(());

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

fn db_metrics_text(metrics: &SystemMetrics) -> String {
    let mut text = String::new();
    metrics.db.append_prometheus_metrics(&mut text);
    text
}

fn assert_db_pool_gauge(metrics: &SystemMetrics, state: &str, value: u64) {
    let expected = format!(
        "backend_db_pool_connections{{db_backend=\"postgres\",state=\"{}\"}} {}",
        state, value
    );
    let text = db_metrics_text(metrics);
    assert!(
        text.contains(&expected),
        "missing expected DB pool gauge `{expected}` in metrics:\n{text}"
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DbPoolGaugeSnapshot {
    open: u64,
    idle: u64,
    active: u64,
}

fn db_pool_gauge_value(text: &str, state: &str) -> Option<u64> {
    let prefix =
        format!("backend_db_pool_connections{{db_backend=\"postgres\",state=\"{state}\"}} ");
    text.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .and_then(|value| value.trim().parse::<u64>().ok())
}

fn db_pool_gauge_snapshot(metrics: &SystemMetrics) -> Option<DbPoolGaugeSnapshot> {
    let text = db_metrics_text(metrics);
    Some(DbPoolGaugeSnapshot {
        open: db_pool_gauge_value(&text, "open")?,
        idle: db_pool_gauge_value(&text, "idle")?,
        active: db_pool_gauge_value(&text, "active")?,
    })
}

fn wait_for_db_pool_gauge_snapshot(
    metrics: &SystemMetrics,
    description: &str,
    predicate: impl Fn(DbPoolGaugeSnapshot) -> bool,
) -> DbPoolGaugeSnapshot {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let text = db_metrics_text(metrics);
        if let Some(snapshot) = db_pool_gauge_snapshot(metrics) {
            if predicate(snapshot) {
                return snapshot;
            }
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {description} in metrics:\n{text}");
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn postgres_r2d2_events_drive_db_pool_connection_gauge_lifecycle() {
    let _env_guard = DATABASE_ENV_MUTEX
        .lock()
        .expect("postgres database env mutex poisoned");
    let _sqlite_url_restore = EnvVarRestore::capture("SQLITE_DATABASE_URL");
    let _database_url_restore = EnvVarRestore::capture("DATABASE_URL");

    let database_url = pg_test_db::fresh_database_url("db_observability");
    std::env::remove_var("SQLITE_DATABASE_URL");
    std::env::set_var("DATABASE_URL", &database_url);

    let metrics = Arc::new(SystemMetrics::default());
    mp_server::db::attach_system_metrics(Arc::clone(&metrics));

    assert_db_pool_gauge(&metrics, "open", 0);
    assert_db_pool_gauge(&metrics, "idle", 0);
    assert_db_pool_gauge(&metrics, "active", 0);

    let pool = mp_server::db::establish_connection_pool()
        .expect("PostgreSQL connection pool against the throwaway test database");

    let ready_snapshot = wait_for_db_pool_gauge_snapshot(
        &metrics,
        "postgres pool to publish a ready lifecycle snapshot",
        |snapshot| {
            snapshot.open >= 2
                && snapshot.idle > 0
                && snapshot.open == snapshot.idle + snapshot.active
        },
    );

    let checked_out = pool.get().expect("checkout postgres pooled connection");
    let histogram = db_metrics_text(&metrics);
    assert!(
        histogram
            .lines()
            .any(|line| line == r#"mp_db_pool_wait_seconds_count{domain="platform"} 1"#),
        "the pool wait alert requires real checkout samples"
    );
    assert!(histogram
        .lines()
        .any(|line| line == r#"mp_db_pool_wait_seconds_bucket{domain="platform",le="+Inf"} 1"#));

    wait_for_db_pool_gauge_snapshot(
        &metrics,
        "postgres pool checkout to move one idle connection to active",
        |snapshot| {
            snapshot.open == ready_snapshot.open
                && snapshot.idle + 1 == ready_snapshot.idle
                && snapshot.active == ready_snapshot.active + 1
        },
    );

    drop(checked_out);

    wait_for_db_pool_gauge_snapshot(
        &metrics,
        "postgres pool checkin to restore the pre-checkout lifecycle snapshot",
        |snapshot| snapshot == ready_snapshot,
    );

    // r2d2 does not guarantee a user-observable release event for every pooled
    // connection during process shutdown. The production signal needed for
    // runtime observability is checkout/checkin state movement while the pool is
    // alive.
    drop(pool);
}
