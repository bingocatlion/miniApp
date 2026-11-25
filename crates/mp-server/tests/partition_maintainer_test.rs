use chrono::{NaiveDate, TimeZone, Utc};
use diesel::sql_types::{BigInt, Text};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use mp_server::partition_maintainer::{
    plan_partition_window, AuditArchiveCursor, AuditArchiveRequest, AuditPartitionArchiver,
    AuditPartitionReader, Clock, PartitionCadence, PartitionMaintainer,
};
use mp_server::worker::{lease, Worker, WorkerCtx};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

struct FixedClock(chrono::DateTime<Utc>);

impl Clock for FixedClock {
    fn now(&self) -> chrono::DateTime<Utc> {
        self.0
    }
}

struct FailingArchive(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl AuditPartitionArchiver for FailingArchive {
    async fn archive(
        &self,
        request: AuditArchiveRequest,
        _reader: Arc<dyn AuditPartitionReader>,
    ) -> Result<u64, String> {
        self.0
            .lock()
            .unwrap()
            .push(request.partition.qualified_name);
        Err("synthetic archive failure".into())
    }
}

struct SuccessfulArchive(Mutex<usize>);

#[async_trait::async_trait]
impl AuditPartitionArchiver for SuccessfulArchive {
    async fn archive(
        &self,
        request: AuditArchiveRequest,
        reader: Arc<dyn AuditPartitionReader>,
    ) -> Result<u64, String> {
        let mut after = None;
        let mut total = 0;
        loop {
            let page = reader
                .read_page(&request.partition.qualified_name, after, 100)
                .await
                .map_err(|error| error.to_string())?;
            if page.is_empty() {
                break;
            }
            after = page.last().map(AuditArchiveCursor::from_row).transpose()?;
            total += page.len();
        }
        *self.0.lock().unwrap() += total;
        Ok(total as u64)
    }
}

#[test]
fn should_plan_daily_and_monthly_windows_when_clock_crosses_month_boundary() {
    // given
    let now = Utc.with_ymd_and_hms(2026, 10, 31, 23, 30, 0).unwrap();

    // when
    let daily = plan_partition_window(now, PartitionCadence::Daily, 7, 8);
    let monthly = plan_partition_window(now, PartitionCadence::Monthly, 3, 0);

    // then
    assert_eq!(
        daily.create_starts,
        vec![
            NaiveDate::from_ymd_opt(2026, 10, 31).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 3).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 4).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 5).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 6).unwrap(),
        ]
    );
    assert_eq!(
        daily.drop_before,
        Some(NaiveDate::from_ymd_opt(2026, 10, 23).unwrap())
    );
    assert_eq!(
        monthly.create_starts,
        vec![
            NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        ]
    );
    assert_eq!(monthly.drop_before, None);
}

#[derive(QueryableByName)]
struct TextResult {
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    value: Option<String>,
}

#[derive(QueryableByName)]
struct CountResult {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct FunctionPrivileges {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    worker_can_execute: bool,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    app_cannot_execute: bool,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    saas_cannot_execute: bool,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    public_cannot_execute: bool,
}

#[tokio::test]
async fn should_roll_daily_and_monthly_partitions_and_keep_audit_when_archive_fails() {
    // given
    let pool = pg_test_db::fresh_pool_with_setup("partition_maintainer", 1, "");
    let grants = sql_query(
        "SELECT has_function_privilege('mp_platform_worker', \
           'mp_platform.drop_managed_partition(regclass,regclass)', 'EXECUTE') AS worker_can_execute, \
         NOT has_function_privilege('mp_platform_app', \
           'mp_platform.drop_managed_partition(regclass,regclass)', 'EXECUTE') AS app_cannot_execute, \
         NOT has_function_privilege('mp_saas_app', \
           'mp_platform.drop_managed_partition(regclass,regclass)', 'EXECUTE') AS saas_cannot_execute, \
         NOT EXISTS (SELECT 1 FROM pg_catalog.pg_proc p, \
           LATERAL aclexplode(COALESCE(p.proacl, acldefault('f', p.proowner))) a \
           WHERE p.oid='mp_platform.drop_managed_partition(regclass,regclass)'::regprocedure \
             AND a.grantee=0 AND a.privilege_type='EXECUTE') AS public_cannot_execute",
    )
    .get_result::<FunctionPrivileges>(&mut pool.get().unwrap())
    .unwrap();
    assert!(grants.worker_can_execute);
    assert!(grants.app_cannot_execute);
    assert!(grants.saas_cannot_execute);
    assert!(grants.public_cannot_execute);
    let now = Utc.with_ymd_and_hms(2026, 11, 4, 12, 0, 0).unwrap();
    let archive = Arc::new(FailingArchive(Mutex::new(Vec::new())));
    let worker = PartitionMaintainer::with_clock(archive.clone(), Arc::new(FixedClock(now)));
    let mut conn = pool.get().unwrap();
    let fencing = lease::acquire(
        &mut conn,
        "partition_maintainer",
        "partition-test-holder",
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: "partition_maintainer",
        domain: "platform",
        holder: "partition-test-holder".into(),
        fencing,
        cancel: CancellationToken::new(),
    };
    sql_query("CREATE TABLE mp_audit.audit_log_p202401 PARTITION OF mp_audit.audit_log FOR VALUES FROM ('2024-01-01 00:00:00+00') TO ('2024-02-01 00:00:00+00')")
        .execute(&mut conn)
        .unwrap();
    drop(conn);

    // when
    assert!(worker.tick(&ctx).await.is_err());

    // then
    let day_count = sql_query(
        "SELECT count(*)::bigint AS count FROM pg_catalog.pg_class WHERE relname IN \
         ('access_token_p20261104','access_token_p20261110','device_session_p20261104','device_session_p20261110')",
    )
    .get_result::<CountResult>(&mut pool.get().unwrap())
    .unwrap()
    .count;
    assert_eq!(
        day_count, 4,
        "daily partitions include today through day six"
    );
    let month_count = sql_query(
        "SELECT count(*)::bigint AS count FROM pg_catalog.pg_class WHERE relname IN \
         ('audit_log_p202611','audit_log_p202612','audit_log_p202701','analytics_outbox_p202611',\
          'webhook_delivery_p202611','release_event_p202611')",
    )
    .get_result::<CountResult>(&mut pool.get().unwrap())
    .unwrap()
    .count;
    assert_eq!(
        month_count, 6,
        "monthly partitions roll across the year boundary"
    );
    let attempted = archive.0.lock().unwrap();
    assert!(
        !attempted.is_empty(),
        "expired audit partition is sent to the archive adapter"
    );
    let retained = sql_query("SELECT to_regclass($1)::text AS value")
        .bind::<Text, _>(attempted[0].clone())
        .get_result::<TextResult>(&mut pool.get().unwrap())
        .unwrap()
        .value;
    assert_eq!(retained.as_deref(), Some(attempted[0].as_str()));
    let receipt_count =
        sql_query("SELECT count(*)::bigint AS count FROM mp_platform.audit_partition_archive")
            .get_result::<CountResult>(&mut pool.get().unwrap())
            .unwrap()
            .count;
    assert_eq!(
        receipt_count, 0,
        "failed archive has no receipt and cannot authorize drop"
    );
}

#[tokio::test]
async fn should_archive_audit_partition_before_dropping_it() {
    // given
    let pool = pg_test_db::fresh_pool_with_setup("partition_archive_success", 1, "");
    let now = Utc.with_ymd_and_hms(2026, 11, 4, 12, 0, 0).unwrap();
    let archive = Arc::new(SuccessfulArchive(Mutex::new(0)));
    let worker = PartitionMaintainer::with_clock(archive.clone(), Arc::new(FixedClock(now)));
    let mut conn = pool.get().unwrap();
    let fencing = lease::acquire(
        &mut conn,
        "partition_maintainer",
        "partition-archive-holder",
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    sql_query("CREATE TABLE mp_audit.audit_log_p202401 PARTITION OF mp_audit.audit_log FOR VALUES FROM ('2024-01-01 00:00:00+00') TO ('2024-02-01 00:00:00+00')")
        .execute(&mut conn)
        .unwrap();
    sql_query("CREATE TABLE mp_analytics.analytics_outbox_p202401 PARTITION OF mp_analytics.analytics_outbox FOR VALUES FROM ('2024-01-01 00:00:00+00') TO ('2024-02-01 00:00:00+00')")
        .execute(&mut conn)
        .unwrap();
    sql_query("INSERT INTO mp_analytics.analytics_outbox (tenant_id, event, ts, payload, created_at) VALUES ($1, 'pending.old', '2024-01-15 12:00:00+00', '{}', '2024-01-15 12:00:00+00')")
        .bind::<diesel::sql_types::Uuid, _>(Uuid::new_v4())
        .execute(&mut conn)
        .unwrap();
    sql_query("CREATE TABLE mp_notify.webhook_delivery_p202401 PARTITION OF mp_notify.webhook_delivery FOR VALUES FROM ('2024-01-01 00:00:00+00') TO ('2024-02-01 00:00:00+00')")
        .execute(&mut conn)
        .unwrap();
    sql_query("CREATE TABLE mp_release.release_event_p202401 PARTITION OF mp_release.release_event FOR VALUES FROM ('2024-01-01 00:00:00+00') TO ('2024-02-01 00:00:00+00')")
        .execute(&mut conn)
        .unwrap();
    sql_query("INSERT INTO mp_audit.audit_log (tenant_id, surface, actor_kind, actor_id, action, resource_ref, created_at) VALUES ($1, 'admin', 'user', '42', 'test.action', 'test:1', '2024-01-15 12:00:00+00')")
        .bind::<diesel::sql_types::Uuid, _>(Uuid::new_v4())
        .execute(&mut conn)
        .unwrap();
    drop(conn);
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: "partition_maintainer",
        domain: "platform",
        holder: "partition-archive-holder".into(),
        fencing,
        cancel: CancellationToken::new(),
    };

    // when
    worker.tick(&ctx).await.unwrap();

    // then
    assert_eq!(
        *archive.0.lock().unwrap(),
        1,
        "archive reader streamed the audit row"
    );
    let partition = sql_query("SELECT to_regclass('mp_audit.audit_log_p202401')::text AS value")
        .get_result::<TextResult>(&mut pool.get().unwrap())
        .unwrap()
        .value;
    assert_eq!(
        partition, None,
        "drop follows successful archive completion"
    );
    let receipt_count =
        sql_query("SELECT count(*)::bigint AS count FROM mp_platform.audit_partition_archive")
            .get_result::<CountResult>(&mut pool.get().unwrap())
            .unwrap()
            .count;
    assert_eq!(
        receipt_count, 1,
        "successful archive receipt remains as durable evidence"
    );
    let retained_analytics =
        sql_query("SELECT to_regclass('mp_analytics.analytics_outbox_p202401')::text AS value")
            .get_result::<TextResult>(&mut pool.get().unwrap())
            .unwrap()
            .value;
    assert!(
        retained_analytics.is_some(),
        "unflushed analytics data prevents dropping its partition"
    );
    let removed_webhook =
        sql_query("SELECT to_regclass('mp_notify.webhook_delivery_p202401')::text AS value")
            .get_result::<TextResult>(&mut pool.get().unwrap())
            .unwrap()
            .value;
    assert_eq!(
        removed_webhook, None,
        "expired webhook partition is dropped"
    );
    let retained_release =
        sql_query("SELECT to_regclass('mp_release.release_event_p202401')::text AS value")
            .get_result::<TextResult>(&mut pool.get().unwrap())
            .unwrap()
            .value;
    assert!(
        retained_release.is_some(),
        "release_event is retained permanently"
    );
    let removed_token_day =
        sql_query("SELECT to_regclass('mp_auth.access_token_p20240101')::text AS value")
            .get_result::<TextResult>(&mut pool.get().unwrap())
            .unwrap()
            .value;
    assert_eq!(
        removed_token_day, None,
        "daily partition older than retention is dropped"
    );
}

/// A whole partition remains present through the configured flush-retention window.
#[tokio::test]
async fn should_retain_analytics_partition_until_configured_outbox_expiry() {
    let pool = pg_test_db::fresh_pool_with_setup("partition_analytics_policy", 1, "");
    let mut conn = pool.get().unwrap();
    let fencing = lease::acquire(
        &mut conn,
        "partition_maintainer",
        "partition-policy-holder",
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    sql_query("CREATE TABLE mp_analytics.analytics_outbox_p202401 PARTITION OF mp_analytics.analytics_outbox FOR VALUES FROM ('2024-01-01 00:00:00+00') TO ('2024-02-01 00:00:00+00')")
        .execute(&mut conn)
        .unwrap();
    sql_query(
        "INSERT INTO mp_analytics.analytics_outbox(tenant_id,event,ts,payload,created_at,flushed_at)
         VALUES ($1,'retained.old','2024-01-15 12:00:00+00','{}','2024-01-15 12:00:00+00','2026-10-25 12:00:00+00')",
    )
    .bind::<diesel::sql_types::Uuid, _>(Uuid::new_v4())
    .execute(&mut conn)
    .unwrap();
    drop(conn);

    let ctx = WorkerCtx {
        pool,
        name: "partition_maintainer",
        domain: "platform",
        holder: "partition-policy-holder".into(),
        fencing,
        cancel: CancellationToken::new(),
    };
    let config_dir = tempfile::tempdir().unwrap();
    let settings = [("ANALYTICS_OUTBOX_RETENTION_DAYS".into(), "14".into())]
        .into_iter()
        .collect();
    let config = mp_server::config::AppConfig::load_from(config_dir.path(), &settings).unwrap();
    let exists = || {
        sql_query("SELECT to_regclass('mp_analytics.analytics_outbox_p202401')::text AS value")
            .get_result::<TextResult>(&mut ctx.pool.get().unwrap())
            .unwrap()
            .value
            .is_some()
    };

    for (day, retained) in [(4, true), (8, true), (9, false)] {
        let clock = Arc::new(FixedClock(
            Utc.with_ymd_and_hms(2026, 11, day, 12, 0, 0).unwrap(),
        ));
        let archiver = Arc::new(SuccessfulArchive(Mutex::new(0)));
        PartitionMaintainer::with_clock(archiver, clock)
            .with_analytics_outbox_policy(config.analytics.outbox)
            .tick(&ctx)
            .await
            .unwrap();
        assert_eq!(exists(), retained, "analytics partition on November {day}");
    }
}
