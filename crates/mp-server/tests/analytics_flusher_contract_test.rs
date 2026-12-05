//! PostgreSQL contract for the analytics flusher's leased delivery and durable retry.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[cfg(feature = "analytics-clickhouse")]
#[path = "support/analytics_clickhouse.rs"]
mod analytics_clickhouse;
#[cfg(feature = "analytics-clickhouse")]
#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Integer, Jsonb, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use mp_server::analytics::{
    flusher::AnalyticsFlusher, AnalyticsError, AnalyticsWriter, NormalizedAnalyticsEvent,
};
use mp_server::db::DbConnection;
use mp_server::outbox::{
    relay::{OutboxSource, PostgresOutboxSource},
    NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter,
};
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::worker::{Worker, WorkerCtx, WorkerError};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Default)]
struct RecordingSink(Mutex<Vec<i64>>, Mutex<Vec<u16>>);

#[derive(Default)]
struct RecoverableSink {
    available: AtomicBool,
    recorded: RecordingSink,
}

#[async_trait]
impl AnalyticsWriter for RecoverableSink {
    /// Injects a backend outage while the PostgreSQL workload is real.
    async fn write_batch_idempotent(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        if !self.available.load(Ordering::SeqCst) {
            return Err(AnalyticsError::Connection("injected outage".into()));
        }
        self.recorded.write_batch_idempotent(events).await
    }
}

#[async_trait]
impl AnalyticsWriter for RecordingSink {
    /// Records only the IDs presented to the sink.
    async fn write_batch_idempotent(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        self.0
            .lock()
            .unwrap()
            .extend(events.iter().map(|event| event.outbox_id));
        self.1
            .lock()
            .unwrap()
            .extend(events.iter().map(|event| event.retention_days.get()));
        Ok(())
    }
}

/// Prepares a real leased worker on a fresh database.
fn fixture(name: &str) -> WorkerCtx {
    let pool = pg_test_db::fresh_pool(name, 3);
    sql_query(
        "INSERT INTO mp_platform.worker_lease(name,holder,expires_at,fencing)
        VALUES ('analytics_flusher','contract',now()+interval '5 minutes',1)",
    )
    .execute(&mut pool.get().unwrap())
    .unwrap();
    WorkerCtx {
        pool,
        name: "analytics_flusher",
        domain: "analytics",
        holder: "contract".into(),
        fencing: 1,
        cancel: CancellationToken::new(),
    }
}

/// Creates one due record on the current fixture partition.
fn enqueue(
    conn: &mut DbConnection,
    tenant: Uuid,
    event: &str,
    payload: Value,
    due: DateTime<Utc>,
) -> i64 {
    #[derive(QueryableByName)]
    struct Key {
        #[diesel(sql_type = BigInt)]
        id: i64,
    }
    sql_query(
        "INSERT INTO mp_analytics.analytics_outbox(tenant_id,event,ts,payload,next_attempt_at)
        VALUES ($1,$2,$3,$4,$3) RETURNING id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(event)
    .bind::<Timestamptz, _>(due)
    .bind::<Jsonb, _>(payload)
    .get_result::<Key>(conn)
    .unwrap()
    .id
}

/// Reads a numeric checkpoint field after the worker transaction commits.
fn counter(conn: &mut DbConnection, key: &str) -> i64 {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        value: i64,
    }
    sql_query("SELECT COALESCE((SELECT value::bigint FROM mp_analytics.backend_state WHERE key=$1),0) AS value")
        .bind::<Text,_>(key).get_result::<Count>(conn).unwrap().value
}

/// Assigns the fixture tenant a plan with the requested analytics retention.
fn assign_retention(conn: &mut DbConnection, tenant: Uuid, days: i32) {
    let plan = Uuid::new_v4();
    sql_query("INSERT INTO mp_saas.tenant_plan(id,name,analytics_retention_days) VALUES ($1,'short analytics',$2)")
        .bind::<SqlUuid,_>(plan).bind::<Integer,_>(days).execute(conn).unwrap();
    sql_query("INSERT INTO public.tenants(id,name,domain,plan_id) VALUES ($1,'flusher','flusher.test',$2)")
        .bind::<SqlUuid,_>(tenant).bind::<SqlUuid,_>(plan).execute(conn).unwrap();
}

/// Poison is acknowledged once, while the valid neighboring events reach the sink.
#[tokio::test]
async fn poisons_are_counted_without_stalling_valid_events() {
    let ctx = fixture("analytics_flusher_poison");
    let tenant = Uuid::from_u128(1);
    let now = Utc::now();
    let mut conn = ctx.pool.get().unwrap();
    assign_retention(&mut conn, tenant, 7);
    let payload = json!({"aud":"mp-dev","uid_hash":"0a".repeat(32)});
    let first = enqueue(&mut conn, tenant, "ConsoleLogin", payload.clone(), now);
    enqueue(
        &mut conn,
        tenant,
        "ConsoleLogin",
        json!({"uid":"MP_SENTINEL"}),
        now,
    );
    let third = enqueue(&mut conn, tenant, "ConsoleLogin", payload.clone(), now);
    enqueue(
        &mut conn,
        tenant,
        "ConsoleLogin",
        payload,
        now + TimeDelta::seconds(1),
    );
    let sink = Arc::new(RecordingSink::default());
    let worker = AnalyticsFlusher::new(Some(sink.clone())).with_clock(move || now);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 3);
    assert_eq!(*sink.0.lock().unwrap(), [first, third]);
    assert_eq!(*sink.1.lock().unwrap(), [7, 7]);
    assert_eq!(counter(&mut conn, "poison_count"), 1);
    assert_eq!(counter(&mut conn, "last_flush_id"), third);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    assert_eq!(counter(&mut conn, "poison_count"), 1);
}

/// A fresh worker instance can catch up five persisted batches after an outage.
#[tokio::test]
async fn outage_preserves_5000_pending_events_and_recovery_drains_them() {
    let ctx = fixture("analytics_flusher_recovery");
    let now = Utc::now();
    let mut conn = ctx.pool.get().unwrap();
    let sink = Arc::new(RecoverableSink::default());
    sql_query(
        "INSERT INTO mp_analytics.analytics_outbox(tenant_id,event,ts,payload,next_attempt_at)
        SELECT $1,'ConsoleLogin',$2,jsonb_build_object('aud','mp-ops','uid_hash',repeat('ab',32)),$2
        FROM generate_series(1,5000)",
    )
    .bind::<SqlUuid, _>(Uuid::new_v4())
    .bind::<Timestamptz, _>(now)
    .execute(&mut conn)
    .unwrap();
    let offline = AnalyticsFlusher::new(Some(sink.clone())).with_clock(move || now);
    for _ in 0..5 {
        assert_eq!(offline.tick(&ctx).await.unwrap(), 1000);
    }
    assert_eq!(offline.tick(&ctx).await.unwrap(), 0);
    assert_eq!(
        PostgresOutboxSource::analytics()
            .pending_count(&mut conn)
            .unwrap(),
        5000
    );
    assert_eq!(counter(&mut conn, "last_flush_id"), 0);

    sink.available.store(true, Ordering::SeqCst);
    let recovered =
        AnalyticsFlusher::new(Some(sink.clone())).with_clock(move || now + TimeDelta::seconds(1));
    for _ in 0..5 {
        assert_eq!(recovered.tick(&ctx).await.unwrap(), 1000);
    }
    assert_eq!(recovered.tick(&ctx).await.unwrap(), 0);
    assert_eq!(
        PostgresOutboxSource::analytics()
            .pending_count(&mut conn)
            .unwrap(),
        0
    );
    assert_eq!(
        *sink.recorded.0.lock().unwrap(),
        (1..=5000).collect::<Vec<_>>()
    );
    assert_eq!(counter(&mut conn, "last_flush_id"), 5000);
}

/// Long-lived outages remain retriable and cap the durable delay at sixty seconds.
#[tokio::test]
async fn retry_schedule_caps_at_sixty_seconds() {
    #[derive(QueryableByName)]
    struct Retry {
        #[diesel(sql_type = Integer)]
        attempts: i32,
        #[diesel(sql_type = Timestamptz)]
        next_attempt_at: DateTime<Utc>,
    }
    let ctx = fixture("analytics_flusher_retry");
    let now = DateTime::from_timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let clock = Arc::new(Mutex::new(now));
    let worker = AnalyticsFlusher::new(Some(Arc::new(RecoverableSink::default()))).with_clock({
        let clock = clock.clone();
        move || *clock.lock().unwrap()
    });
    let mut conn = ctx.pool.get().unwrap();
    enqueue(
        &mut conn,
        Uuid::new_v4(),
        "ConsoleLogin",
        json!({"aud":"mp-ops","uid_hash":"ab".repeat(32)}),
        now,
    );
    for (offset, delay) in [1, 2, 4, 8, 16, 32, 60, 60].into_iter().enumerate() {
        assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
        let state = sql_query("SELECT attempts,next_attempt_at FROM mp_analytics.analytics_outbox")
            .get_result::<Retry>(&mut conn)
            .unwrap();
        assert_eq!(state.attempts, offset as i32 + 1);
        assert_eq!(
            state.next_attempt_at,
            *clock.lock().unwrap() + TimeDelta::seconds(delay)
        );
        assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
        *clock.lock().unwrap() = state.next_attempt_at;
    }
}

/// Disabled delivery skips format parsing and removes keys only when their rows expire.
#[tokio::test]
async fn disabled_flushing_cleans_expired_rows_and_only_orphan_keys() {
    #[derive(QueryableByName)]
    struct Key {
        #[diesel(sql_type = Text)]
        dedup_key: String,
    }
    let ctx = fixture("analytics_flusher_cleanup");
    let tenant = Uuid::new_v4();
    let now = Utc::now() + TimeDelta::seconds(2);
    let mut conn = ctx.pool.get().unwrap();
    TenantTx::run_outbox(&mut conn, tenant, |tx| {
        for key in ["expired", "boundary", "pending"] {
            PostgresOutboxWriter.write_analytics(
                tx,
                NewAnalyticsOutbox {
                    event: "not_in_catalog".into(),
                    ts: now,
                    payload: json!({}),
                    dedup_key: Some(key.into()),
                },
            )?;
        }
        Ok(())
    })
    .unwrap();
    sql_query("UPDATE mp_analytics.analytics_outbox SET next_attempt_at = $1 WHERE dedup_key <> 'expired'")
        .bind::<Timestamptz,_>(now + TimeDelta::days(1)).execute(&mut conn).unwrap();
    sql_query(
        "UPDATE mp_analytics.analytics_outbox SET next_attempt_at = $1 WHERE dedup_key = 'pending'",
    )
    .bind::<Timestamptz, _>(now + TimeDelta::days(20))
    .execute(&mut conn)
    .unwrap();
    assert_eq!(
        AnalyticsFlusher::new(None)
            .with_clock(move || now)
            .tick(&ctx)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        AnalyticsFlusher::new(None)
            .with_clock(move || now + TimeDelta::days(1))
            .tick(&ctx)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        AnalyticsFlusher::new(None)
            .with_clock(move || now + TimeDelta::days(8))
            .tick(&ctx)
            .await
            .unwrap(),
        0
    );
    for table in ["analytics_outbox", "analytics_outbox_key"] {
        let keys: Vec<_> = sql_query(format!(
            "SELECT dedup_key FROM mp_analytics.{table} ORDER BY dedup_key"
        ))
        .load::<Key>(&mut conn)
        .unwrap()
        .into_iter()
        .map(|row| row.dedup_key)
        .collect();
        assert_eq!(keys, ["boundary", "pending"]);
    }
    assert_eq!(counter(&mut conn, "poison_count"), 0);
    assert_eq!(
        PostgresOutboxSource::analytics()
            .pending_count(&mut conn)
            .unwrap(),
        1
    );
}

/// The configured batch and retention apply to real outbox rows and their dedup keys.
#[tokio::test]
async fn should_apply_configured_outbox_batch_and_retention() {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        value: i64,
    }

    let directory = tempfile::tempdir().unwrap();
    let settings = [
        ("ANALYTICS_FLUSH_BATCH".into(), "1".into()),
        ("ANALYTICS_OUTBOX_RETENTION_DAYS".into(), "14".into()),
    ]
    .into_iter()
    .collect();
    let config = mp_server::config::AppConfig::load_from(directory.path(), &settings).unwrap();
    let flusher = AnalyticsFlusher::new(None).with_outbox_policy(config.analytics.outbox);
    let ctx = fixture("analytics_configured_outbox");
    let tenant = Uuid::new_v4();
    let mut conn = ctx.pool.get().unwrap();
    let now = Utc::now() + TimeDelta::seconds(2);
    TenantTx::run_outbox(&mut conn, tenant, |tx| {
        for key in ["policy_a", "policy_b"] {
            PostgresOutboxWriter.write_analytics(
                tx,
                NewAnalyticsOutbox {
                    event: "not_in_catalog".into(),
                    ts: now,
                    payload: json!({}),
                    dedup_key: Some(key.into()),
                },
            )?;
        }
        Ok(())
    })
    .unwrap();
    let count = |conn: &mut DbConnection| {
        [
            PostgresOutboxSource::analytics()
                .pending_count(conn)
                .unwrap(),
            sql_query("SELECT count(*)::bigint AS value FROM mp_analytics.analytics_outbox")
                .get_result::<Count>(conn)
                .unwrap()
                .value,
            sql_query("SELECT count(*)::bigint AS value FROM mp_analytics.analytics_outbox_key")
                .get_result::<Count>(conn)
                .unwrap()
                .value,
        ]
    };
    assert_eq!(flusher.batch_limit(), 1);
    let flusher = flusher.with_clock(move || now);
    assert_eq!(flusher.tick(&ctx).await.unwrap(), 1);
    assert_eq!(count(&mut conn), [1, 2, 2]);
    assert_eq!(flusher.tick(&ctx).await.unwrap(), 1);
    let flusher = flusher.with_clock(move || now + TimeDelta::days(14));
    assert_eq!(flusher.tick(&ctx).await.unwrap(), 0);
    assert_eq!(count(&mut conn), [0, 2, 2]);
    let flusher = flusher.with_clock(move || now + TimeDelta::days(14) + TimeDelta::seconds(1));
    assert_eq!(flusher.tick(&ctx).await.unwrap(), 0);
    assert_eq!(count(&mut conn), [0, 0, 0]);
}

/// Rows locked elsewhere remain pending, and a stale fence never calls the sink.
#[tokio::test]
async fn skips_locked_keys_and_rejects_a_stale_holder() {
    let ctx = fixture("analytics_flusher_fence");
    let tenant = Uuid::new_v4();
    let now = Utc::now();
    let mut lock = ctx.pool.get().unwrap();
    let first = enqueue(
        &mut lock,
        tenant,
        "ConsoleLogin",
        json!({"aud":"mp-ops","uid_hash":"ab".repeat(32)}),
        now,
    );
    let second = enqueue(
        &mut lock,
        tenant,
        "ConsoleLogin",
        json!({"aud":"mp-ops","uid_hash":"ab".repeat(32)}),
        now,
    );
    lock.batch_execute("BEGIN").unwrap();
    sql_query("SELECT id FROM mp_analytics.analytics_outbox WHERE id=$1 FOR UPDATE")
        .bind::<BigInt, _>(first)
        .execute(&mut lock)
        .unwrap();
    let sink = Arc::new(RecordingSink::default());
    let worker = AnalyticsFlusher::new(Some(sink.clone())).with_clock(move || now);
    let mut stale = ctx.clone();
    stale.cancel = CancellationToken::new();
    stale.fencing = 0;
    assert!(matches!(
        worker.tick(&stale).await,
        Err(WorkerError::LeaseLost)
    ));
    assert!(sink.0.lock().unwrap().is_empty());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(*sink.0.lock().unwrap(), [second]);
    lock.batch_execute("ROLLBACK").unwrap();
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(*sink.0.lock().unwrap(), [second, first]);
    assert_eq!(counter(&mut lock, "last_flush_id"), second);
}

/// The configured worker acquires its lease on worker roles and leaves API roles alone.
#[tokio::test]
async fn worker_registry_runs_the_configured_disabled_backend() {
    use mp_server::analytics::{AnalyticsBackend, AnalyticsRuntime};
    use mp_server::roles::RoleSet;
    use mp_server::worker::start_for_roles;
    use std::time::Duration;

    let ctx = fixture("analytics_runtime_registry");
    let mut conn = ctx.pool.get().unwrap();
    sql_query("DELETE FROM mp_platform.worker_lease WHERE name='analytics_flusher'")
        .execute(&mut conn)
        .unwrap();
    enqueue(
        &mut conn,
        Uuid::new_v4(),
        "not_in_catalog",
        json!({}),
        Utc::now(),
    );
    let backend =
        Arc::new(AnalyticsRuntime::new(AnalyticsBackend::None, &Default::default()).unwrap());
    let available: Vec<Arc<dyn Worker>> = vec![Arc::new(AnalyticsFlusher::configured(backend))];
    let shutdown = CancellationToken::new();
    assert!(start_for_roles(
        &RoleSet::parse("api").unwrap(),
        &available,
        ctx.pool.clone(),
        shutdown.clone()
    )
    .is_empty());
    assert_eq!(
        PostgresOutboxSource::analytics()
            .pending_count(&mut conn)
            .unwrap(),
        1
    );
    let workers = start_for_roles(
        &RoleSet::parse("worker").unwrap(),
        &available,
        ctx.pool.clone(),
        shutdown.clone(),
    );
    assert_eq!(workers.len(), 1);
    let drained = tokio::time::timeout(Duration::from_secs(10), async {
        while PostgresOutboxSource::analytics()
            .pending_count(&mut conn)
            .unwrap()
            != 0
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    shutdown.cancel();
    for worker in workers {
        worker.await.unwrap();
    }
    drained.expect("configured flusher acquired the lease and acknowledged the event");
    assert_eq!(counter(&mut conn, "poison_count"), 0);
}

/// The worker uses the configured DuckDB directory and applies the tenant's retention on its first tick.
#[cfg(feature = "analytics-duckdb")]
#[tokio::test]
async fn configured_duckdb_flushes_and_applies_plan_retention() {
    use mp_server::analytics::{
        AnalyticsBackend, AnalyticsRuntime, DuckDbAnalyticsStore, GroupBy, MetricQuery, MetricScope,
    };
    use mp_server::config::{AnalyticsConfig, DuckDbConfig};

    let ctx = fixture("analytics_runtime_duckdb");
    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(
        AnalyticsRuntime::new(
            AnalyticsBackend::DuckDB,
            &AnalyticsConfig {
                duckdb: DuckDbConfig {
                    directory: directory.path().display().to_string(),
                    ..DuckDbConfig::default()
                },
                ..AnalyticsConfig::default()
            },
        )
        .unwrap(),
    );
    let tenant = Uuid::new_v4();
    let mut conn = ctx.pool.get().unwrap();
    assign_retention(&mut conn, tenant, 7);
    let now = Utc::now();
    let old = now - TimeDelta::days(8);
    let payload = json!({"host_app_id":Uuid::from_u128(2),"app_id":Uuid::from_u128(3),
        "version_code":1,"device_hash":"ab".repeat(32)});
    enqueue(&mut conn, tenant, "MiniAppLaunch", payload.clone(), old);
    enqueue(&mut conn, tenant, "MiniAppLaunch", payload, now);
    let worker = AnalyticsFlusher::configured(runtime.clone()).with_clock(move || now);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 2);
    assert_eq!(
        PostgresOutboxSource::analytics()
            .pending_count(&mut conn)
            .unwrap(),
        0
    );
    runtime.health().await.unwrap();
    drop(worker);
    drop(runtime);
    let store = DuckDbAnalyticsStore::open(directory.path()).unwrap();
    let launches = store
        .query_launches(&MetricQuery {
            scope: MetricScope::Operations {
                tenant_id: Some(tenant),
            },
            app_ids: None,
            host_app_id: None,
            from: old.date_naive(),
            to: now.date_naive(),
            group_by: GroupBy::Day,
        })
        .unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(
        (launches[0].key.clone(), launches[0].value),
        (now.date_naive().to_string(), 1)
    );
}

/// Configured ClickHouse and PostgreSQL both commit an actual runtime flush.
#[cfg(feature = "analytics-clickhouse")]
#[tokio::test]
async fn configured_clickhouse_flushes_through_one_shared_runtime() {
    use mp_server::analytics::{AnalyticsBackend, AnalyticsRuntime};
    use mp_server::config::{AnalyticsConfig, ClickHouseConfig};
    use mp_server::health::{evaluate, HealthProbes};
    use mp_server::monitoring::SystemMetrics;

    let ctx = fixture("analytics_runtime_clickhouse");
    let (admin, client, database) = analytics_clickhouse::fixture().await;
    let mut endpoint =
        reqwest::Url::parse(&std::env::var("MP_TEST_CLICKHOUSE_URL").unwrap()).unwrap();
    assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
    let upstream = endpoint.socket_addrs(|| None).unwrap()[0];
    let proxy = fixture_proxy::FixtureProxy::start(upstream).await;
    let address = proxy.address;
    endpoint.set_port(Some(address.port())).unwrap();
    let runtime = Arc::new(
        AnalyticsRuntime::new(
            AnalyticsBackend::ClickHouse,
            &AnalyticsConfig {
                clickhouse: ClickHouseConfig {
                    url: endpoint.to_string(),
                    database: database.clone(),
                    user: std::env::var("MP_TEST_CLICKHOUSE_USER")
                        .unwrap_or_else(|_| "default".into()),
                    password: std::env::var("MP_TEST_CLICKHOUSE_PASSWORD")
                        .unwrap_or_default()
                        .into(),
                    cluster: None,
                },
                ..AnalyticsConfig::default()
            },
        )
        .unwrap(),
    );
    let now = Utc::now();
    let mut conn = ctx.pool.get().unwrap();
    let id = enqueue(
        &mut conn,
        Uuid::new_v4(),
        "ConsoleLogin",
        json!({"aud":"mp-ops","uid_hash":"ab".repeat(32)}),
        now,
    );
    #[derive(QueryableByName)]
    struct OutboxCreatedAt {
        #[diesel(sql_type = Timestamptz)]
        created_at: DateTime<Utc>,
    }
    let created = sql_query("SELECT created_at FROM mp_analytics.analytics_outbox WHERE id = $1")
        .bind::<BigInt, _>(id)
        .get_result::<OutboxCreatedAt>(&mut conn)
        .unwrap()
        .created_at;
    let outage = created + TimeDelta::seconds(3601);
    let probes = HealthProbes(vec![runtime.readiness_probe()]);
    assert_eq!(
        evaluate(&probes).await.body["checks"]["analytics"]["status"],
        "ok"
    );
    proxy.stop().await;
    let readiness = evaluate(&probes).await;
    assert!(readiness.ready);
    assert_eq!(readiness.body["checks"]["analytics"]["status"], "degraded");
    assert_eq!(
        AnalyticsFlusher::configured(runtime.clone())
            .with_clock(move || outage)
            .tick(&ctx)
            .await
            .unwrap(),
        1
    );
    let source = PostgresOutboxSource::analytics();
    assert_eq!(source.pending_count(&mut conn).unwrap(), 1);
    let metrics = SystemMetrics::default();
    let sample = |expected: &'static str| {
        let metrics = &metrics;
        async move {
            let body = actix_web::body::to_bytes(metrics.metrics_endpoint().await.into_body())
                .await
                .unwrap();
            let body = std::str::from_utf8(&body).unwrap();
            assert!(
                body.lines().any(|line| line == expected),
                "missing {expected}"
            );
        }
    };
    sample(r#"mp_analytics_flush_lag_seconds{backend="clickhouse"} 3601"#).await;
    let _proxy = fixture_proxy::FixtureProxy::start_at(address, upstream).await;
    let resumed = outage + TimeDelta::seconds(1);
    assert_eq!(
        AnalyticsFlusher::configured(runtime.clone())
            .with_clock(move || resumed)
            .tick(&ctx)
            .await
            .unwrap(),
        1
    );
    assert_eq!(source.pending_count(&mut conn).unwrap(), 0);
    sample(r#"mp_analytics_flush_lag_seconds{backend="clickhouse"} 0"#).await;
    let flushed = client
        .query("SELECT outbox_id FROM mp_events")
        .fetch_one::<u64>()
        .await
        .unwrap();
    assert_eq!(flushed, id as u64);
    let readiness = evaluate(&HealthProbes(vec![runtime.readiness_probe()])).await;
    assert_eq!(readiness.body["checks"]["analytics"]["status"], "ok");
    mp_server::worker::metrics::set_lease_held(ctx.name, false);
    let body = actix_web::body::to_bytes(metrics.metrics_endpoint().await.into_body())
        .await
        .unwrap();
    assert!(!std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .any(|line| line.starts_with("mp_analytics_flush_lag_seconds{")));
    analytics_clickhouse::cleanup(admin, &database).await;
}

#[cfg(all(feature = "analytics-duckdb", feature = "analytics-clickhouse"))]
mod privacy {
    use super::*;
    use hmac::{Hmac, Mac};
    use mp_server::analytics::{ClickHouseAnalyticsStore, DuckDbAnalyticsStore};
    use sha2::Sha256;

    const HOST_USER: &str = "MP_SENTINEL_HOST_USER";
    const DEVICE: &str = "MP_SENTINEL_DEVICE";

    struct BothStores(DuckDbAnalyticsStore, ClickHouseAnalyticsStore);

    #[async_trait]
    impl AnalyticsWriter for BothStores {
        /// Sends the same leased outbox batch to both production writers.
        async fn write_batch_idempotent(
            &self,
            events: &[NormalizedAnalyticsEvent],
        ) -> Result<(), AnalyticsError> {
            AnalyticsWriter::write_batch_idempotent(&self.0, events).await?;
            AnalyticsWriter::write_batch_idempotent(&self.1, events).await
        }
    }

    /// Hashes synthetic identifiers as a producer would before writing an analytics event.
    fn fixture_hash(identifier: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"analytics-privacy-fixture").unwrap();
        mac.update(identifier.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    /// Proves both raw identifiers reach the outbox without reaching either analytics database.
    #[tokio::test]
    async fn should_not_store_identifiers_in_analytics() {
        #[derive(QueryableByName)]
        struct Payload {
            #[diesel(sql_type = Jsonb)]
            payload: Value,
        }

        let ctx = fixture("analytics_privacy");
        let mut conn = ctx.pool.get().unwrap();
        let tenant = Uuid::new_v4();
        assign_retention(&mut conn, tenant, 7);
        let now = Utc::now();
        let device_hash = fixture_hash(DEVICE);
        let user_hash = fixture_hash(HOST_USER);
        let batch = [
            (
                "MiniAppLaunch",
                json!({
                    "host_app_id": Uuid::new_v4(), "app_id": Uuid::new_v4(),
                    "version_code": 1, "device_hash": device_hash, "device_id": DEVICE,
                    "host_user_id": HOST_USER, "locale": DEVICE, "sdk": format!("1.2.3+{HOST_USER}")
                }),
            ),
            (
                "ConsoleLogin",
                json!({"aud": "mp-ops", "uid_hash": user_hash, "uid": HOST_USER}),
            ),
        ];
        conn.batch_execute("SET ROLE mp_dist_app").unwrap();
        for _ in 0..2 {
            TenantTx::run_outbox(&mut conn, tenant, |tx| {
                for (event, payload) in &batch {
                    PostgresOutboxWriter.write_analytics(
                        tx,
                        NewAnalyticsOutbox {
                            event: (*event).into(),
                            ts: now,
                            payload: payload.clone(),
                            dedup_key: Some(format!("privacy-{event}")),
                        },
                    )?;
                }
                Ok(())
            })
            .unwrap();
        }
        conn.batch_execute("RESET ROLE").unwrap();
        let pending = sql_query("SELECT payload FROM mp_analytics.analytics_outbox ORDER BY event")
            .load::<Payload>(&mut conn)
            .unwrap();
        assert_eq!(pending.len(), batch.len());
        assert_eq!(pending[0].payload["uid"], HOST_USER);
        assert_eq!(pending[1].payload["device_id"], DEVICE);
        assert_eq!(pending[1].payload["host_user_id"], HOST_USER);

        let directory = tempfile::tempdir().unwrap();
        let (admin, client, database) = analytics_clickhouse::fixture().await;
        let stores = BothStores(
            DuckDbAnalyticsStore::open(directory.path()).unwrap(),
            ClickHouseAnalyticsStore::open(client.clone(), None)
                .await
                .unwrap(),
        );
        let due = Utc::now();
        let worker = AnalyticsFlusher::new(Some(Arc::new(stores))).with_clock(move || due);
        assert_eq!(worker.tick(&ctx).await.unwrap(), 2);
        assert_eq!(counter(&mut conn, "poison_count"), 0);
        assert_eq!(
            PostgresOutboxSource::analytics()
                .pending_count(&mut conn)
                .unwrap(),
            0
        );
        drop(worker);

        scan_stores(directory.path(), &client, &device_hash, &user_hash).await;
        analytics_clickhouse::cleanup(admin, &database).await;
    }

    /// Scans stored columns and verifies the expected hashed events are visible.
    async fn scan_stores(
        directory: &std::path::Path,
        client: &clickhouse::Client,
        device_hash: &str,
        user_hash: &str,
    ) {
        let config = duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .unwrap();
        let duckdb =
            duckdb::Connection::open_with_flags(directory.join("events.duckdb"), config).unwrap();
        let duck_tables: Vec<String> = duckdb
            .prepare(
                "SELECT table_name FROM information_schema.tables
                 WHERE table_catalog = current_database() AND table_schema = 'main'",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(duck_tables.iter().any(|name| name == "events"));
        for table in duck_tables {
            let identifier = table.replace('"', "\"\"");
            let rows: Vec<String> = duckdb
                .prepare(&format!(
                    "SELECT to_json(row)::VARCHAR FROM \"{identifier}\" row"
                ))
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let serialized = rows.join("\n");
            assert_no_sentinel("DuckDB", &table, serialized.as_bytes());
            if table == "events" {
                assert_eq!(rows.len(), 2);
                assert!(serialized.contains(device_hash));
                assert!(serialized.contains(user_hash));
            }
        }

        let click_tables = client
            .query("SELECT name FROM system.tables WHERE database = currentDatabase()")
            .fetch_all::<String>()
            .await
            .unwrap();
        for required in ["mp_events", "mp_dau_mv", "mp_launch_mv", "mp_flush_log"] {
            assert!(click_tables.iter().any(|name| name == required));
        }
        for table in click_tables {
            let mut cursor = client
                .query("SELECT * FROM ?")
                .bind(clickhouse::sql::Identifier(&table))
                .fetch_bytes("JSONEachRow")
                .unwrap();
            let mut serialized = Vec::new();
            while let Some(bytes) = cursor.next().await.unwrap() {
                serialized.extend_from_slice(&bytes);
            }
            assert_no_sentinel("ClickHouse", &table, &serialized);
            if table == "mp_events" {
                let rows = std::str::from_utf8(&serialized).unwrap();
                assert_eq!(rows.lines().count(), 2);
                assert!(rows.contains(device_hash));
                assert!(rows.contains(user_hash));
            }
        }
    }

    /// Searches serialized table data, including values that span transport chunks.
    fn assert_no_sentinel(backend: &str, table: &str, data: &[u8]) {
        const PREFIX: &[u8] = b"MP_SENTINEL_";
        assert!(
            !data.windows(PREFIX.len()).any(|window| window == PREFIX),
            "found a raw identifier in {backend}.{table}"
        );
    }
}
