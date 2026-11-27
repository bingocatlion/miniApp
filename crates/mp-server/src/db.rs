//! 数据库连接池模块

use diesel::r2d2::{ConnectionManager, HandleEvent, Pool};
use std::collections::BTreeMap;
use std::env;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};

use crate::monitoring::SystemMetrics;

#[cfg(feature = "diesel-backend")]
use diesel::{
    connection::{Connection, InstrumentationEvent},
    pg::PgConnection,
};

/// 数据库连接类型
#[cfg(feature = "diesel-backend")]
pub type DbConnection = PgConnection;

/// 数据库连接池类型
pub type DbPool = Pool<ConnectionManager<DbConnection>>;

/// Detects the platform IM migration namespace even when the caller's search path omits it.
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub(crate) fn im_schema_installed(conn: &mut PgConnection) -> diesel::QueryResult<bool> {
    use diesel::{sql_types::Bool, RunQueryDsl};

    #[derive(diesel::QueryableByName)]
    struct SchemaPresent {
        #[diesel(sql_type = Bool)]
        present: bool,
    }

    Ok(
        diesel::sql_query("SELECT pg_catalog.to_regnamespace('ab_im') IS NOT NULL AS present")
            .get_result::<SchemaPresent>(conn)?
            .present,
    )
}

#[derive(Debug, Default, Clone, Copy)]
struct SqlPoolGaugeSnapshot {
    open: u64,
    idle: u64,
    active: u64,
}

#[derive(Debug, Default)]
struct SqlPoolLifecycleState {
    connections: BTreeMap<u64, bool>,
}

impl SqlPoolLifecycleState {
    fn snapshot(&self) -> SqlPoolGaugeSnapshot {
        let open = self.connections.len() as u64;
        let active = self
            .connections
            .values()
            .filter(|checked_out| **checked_out)
            .count() as u64;
        let idle = open.saturating_sub(active);
        SqlPoolGaugeSnapshot { open, idle, active }
    }
}

struct SqlPoolMetricsBridge {
    db_backend: &'static str,
    lifecycle: Mutex<SqlPoolLifecycleState>,
    sink: RwLock<Option<Arc<SystemMetrics>>>,
}

impl std::fmt::Debug for SqlPoolMetricsBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlPoolMetricsBridge")
            .field("db_backend", &self.db_backend)
            .finish_non_exhaustive()
    }
}

impl SqlPoolMetricsBridge {
    fn new(db_backend: &'static str) -> Self {
        Self {
            db_backend,
            lifecycle: Mutex::new(SqlPoolLifecycleState::default()),
            sink: RwLock::new(None),
        }
    }

    /// Attach the sink and publish the latest state ordered with concurrent pool events.
    fn attach_system_metrics(&self, system_metrics: Arc<SystemMetrics>) {
        {
            let mut sink = self
                .sink
                .write()
                .expect("sql pool metrics sink lock poisoned");
            *sink = Some(system_metrics);
        }
        self.publish_snapshot(&self.lock_lifecycle());
    }

    /// Publish newly acquired idle connections while the lifecycle lock is held.
    fn handle_acquire(&self, connection_id: u64) {
        let mut lifecycle = self.lock_lifecycle();
        lifecycle.connections.insert(connection_id, false);
        self.publish_snapshot(&lifecycle);
    }

    /// Record the checkout wait before publishing the connection as active.
    fn handle_checkout(&self, connection_id: u64, duration: std::time::Duration) {
        let mut lifecycle = self.lock_lifecycle();
        lifecycle.connections.insert(connection_id, true);
        let sink = self
            .sink
            .read()
            .expect("sql pool metrics sink lock poisoned")
            .clone();
        if let Some(metrics) = sink {
            metrics.db.record_pool_wait(duration);
        }
        self.publish_snapshot(&lifecycle);
    }

    /// Publish the return of an active connection to the idle pool.
    fn handle_checkin(&self, connection_id: u64) {
        let mut lifecycle = self.lock_lifecycle();
        lifecycle.connections.insert(connection_id, false);
        self.publish_snapshot(&lifecycle);
    }

    /// Remove a closed connection and publish the resulting counts.
    fn handle_release(&self, connection_id: u64) {
        let mut lifecycle = self.lock_lifecycle();
        lifecycle.connections.remove(&connection_id);
        self.publish_snapshot(&lifecycle);
    }

    /// Record the timeout and refresh the gauge from the current lifecycle.
    fn handle_timeout(&self) {
        let sink = self
            .sink
            .read()
            .expect("sql pool metrics sink lock poisoned")
            .clone();
        if let Some(system_metrics) = sink {
            system_metrics.record_db_error(self.db_backend, "timeout");
        }
        self.publish_snapshot(&self.lock_lifecycle());
    }

    /// Serialize a lifecycle change through publication.
    fn lock_lifecycle(&self) -> MutexGuard<'_, SqlPoolLifecycleState> {
        self.lifecycle
            .lock()
            .expect("sql pool lifecycle lock poisoned")
    }

    /// Publish one coherent gauge while the caller still holds the lifecycle lock.
    fn publish_snapshot(&self, lifecycle: &MutexGuard<'_, SqlPoolLifecycleState>) {
        let sink = self
            .sink
            .read()
            .expect("sql pool metrics sink lock poisoned")
            .clone();
        if let Some(system_metrics) = sink {
            let snapshot = lifecycle.snapshot();
            system_metrics.db.set_pool_lifecycle(
                self.db_backend,
                snapshot.open,
                snapshot.idle,
                snapshot.active,
            );
        }
    }
}

#[derive(Debug, Clone)]
struct SqlPoolEventHandler {
    bridge: Arc<SqlPoolMetricsBridge>,
}

impl SqlPoolEventHandler {
    fn new(bridge: Arc<SqlPoolMetricsBridge>) -> Self {
        Self { bridge }
    }
}

impl HandleEvent for SqlPoolEventHandler {
    fn handle_acquire(&self, event: r2d2::event::AcquireEvent) {
        self.bridge.handle_acquire(event.connection_id());
    }

    fn handle_release(&self, event: r2d2::event::ReleaseEvent) {
        self.bridge.handle_release(event.connection_id());
    }

    fn handle_checkout(&self, event: r2d2::event::CheckoutEvent) {
        self.bridge
            .handle_checkout(event.connection_id(), event.duration());
    }

    fn handle_timeout(&self, _event: r2d2::event::TimeoutEvent) {
        self.bridge.handle_timeout();
    }

    fn handle_checkin(&self, event: r2d2::event::CheckinEvent) {
        self.bridge.handle_checkin(event.connection_id());
    }
}

fn db_backend_metric_label() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "postgres";
    }
    #[allow(unreachable_code)]
    "other"
}

fn sql_pool_metrics_bridge() -> Arc<SqlPoolMetricsBridge> {
    static SQL_POOL_METRICS_BRIDGE: OnceLock<Arc<SqlPoolMetricsBridge>> = OnceLock::new();
    Arc::clone(
        SQL_POOL_METRICS_BRIDGE
            .get_or_init(|| Arc::new(SqlPoolMetricsBridge::new(db_backend_metric_label()))),
    )
}

/// Counts only the structured denial emitted by the tenant policy.
#[cfg(feature = "diesel-backend")]
pub(crate) fn observe_rls_query(event: InstrumentationEvent<'_>) {
    let InstrumentationEvent::FinishQuery {
        error: Some(diesel::result::Error::DatabaseError(_, info)),
        ..
    } = event
    else {
        return;
    };
    if info.hint() != Some("mp_rls_tenant_unset") {
        return;
    }
    let Some(schema) = info.details() else {
        return;
    };
    let bridge = sql_pool_metrics_bridge();
    let sink = bridge
        .sink
        .read()
        .expect("sql pool metrics sink lock poisoned");
    if let Some(metrics) = sink.as_ref() {
        metrics.db.record_rls_unset_rejection(schema);
    }
}

#[cfg(feature = "diesel-backend")]
#[derive(Debug)]
struct PgInstrumentation;

#[cfg(feature = "diesel-backend")]
impl diesel::r2d2::CustomizeConnection<PgConnection, diesel::r2d2::Error> for PgInstrumentation {
    /// Installs the query observer on each newly opened pooled connection.
    fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), diesel::r2d2::Error> {
        conn.set_instrumentation(observe_rls_query);
        Ok(())
    }
}

fn database_url() -> Result<String, String> {
    #[cfg(feature = "diesel-backend")]
    {
        return env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL must be set in environment".to_string());
    }

    #[allow(unreachable_code)]
    Err("No SQL backend feature enabled".to_string())
}

/// 建立数据库连接池，返回 Result 以便调用方决定如何处理失败
pub fn establish_connection_pool() -> Result<DbPool, String> {
    let database_url = database_url()?;
    let manager = ConnectionManager::<DbConnection>::new(database_url);
    let event_handler = SqlPoolEventHandler::new(sql_pool_metrics_bridge());

    let builder = Pool::builder()
        .max_size(10)
        .min_idle(Some(2))
        .connection_timeout(std::time::Duration::from_secs(5))
        .idle_timeout(Some(std::time::Duration::from_secs(600)))
        .max_lifetime(Some(std::time::Duration::from_secs(1800)))
        .event_handler(Box::new(event_handler));
    #[cfg(feature = "diesel-backend")]
    let builder = builder.connection_customizer(Box::new(PgInstrumentation));

    builder
        .build(manager)
        .map_err(|e| format!("Failed to create database connection pool: {}", e))
}

/// 兼容旧调用：遇到错误时 panic（仅在需要行为不变的测试或迁移中使用）
#[allow(dead_code)]
pub fn establish_connection_pool_or_panic() -> DbPool {
    establish_connection_pool().unwrap()
}

pub fn attach_system_metrics(system_metrics: Arc<SystemMetrics>) {
    sql_pool_metrics_bridge().attach_system_metrics(system_metrics);
}

/// 获取单个连接 (用于测试)
#[allow(dead_code)]
pub fn establish_connection() -> DbConnection {
    use diesel::Connection;

    let database_url = database_url().expect("Database URL must be set in environment");

    DbConnection::establish(&database_url)
        .unwrap_or_else(|_| panic!("Error connecting to {}", database_url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    /// A completed pair of concurrent connection events must publish the newest complete gauge.
    #[test]
    fn should_publish_the_latest_complete_pool_snapshot_after_concurrent_events() {
        const ROUNDS: u64 = 512;

        let metrics = Arc::new(SystemMetrics::default());
        let bridge = SqlPoolMetricsBridge::new("postgres");
        bridge.attach_system_metrics(metrics.clone());
        let sync = Barrier::new(3);

        let mismatch = thread::scope(|scope| {
            for worker in 0..2 {
                let bridge = &bridge;
                let sync = &sync;
                scope.spawn(move || {
                    for round in 0..ROUNDS {
                        sync.wait();
                        bridge.handle_acquire(round * 2 + worker);
                        sync.wait();
                    }
                });
            }

            let mut mismatch = None;
            for round in 0..ROUNDS {
                sync.wait();
                sync.wait();
                let count = (round + 1) * 2;
                let mut rendered = String::new();
                metrics.db.append_prometheus_metrics(&mut rendered);
                for (state, value) in [("open", count), ("idle", count), ("active", 0)] {
                    let expected = format!(
                        "backend_db_pool_connections{{db_backend=\"postgres\",state=\"{state}\"}} {value}"
                    );
                    if !rendered.lines().any(|line| line == expected) && mismatch.is_none() {
                        mismatch = Some((round, expected));
                    }
                }
            }
            mismatch
        });

        assert_eq!(mismatch, None);
    }
}
