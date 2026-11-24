//! CT-20: real PostgreSQL partition export through the configured object storage adapter.

#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, TimeZone, Utc};
use diesel::{
    sql_query,
    sql_types::{BigInt, Bool, Jsonb, Text},
    QueryableByName, RunQueryDsl,
};
use mp_server::{
    audit_archive::ParquetAuditArchiver,
    config::{BucketConfig, BucketPolicy, S3StorageConfig},
    db::DbPool,
    monitoring::SystemMetrics,
    partition_maintainer::{
        AuditArchiveRequest, AuditPartitionArchiver, AuditPartitionReader, Clock,
        PartitionMaintainer,
    },
    storage::{DirectS3StorageBackend, StorageBackend},
    worker::{lease, Worker, WorkerCtx},
};
use parquet::{
    file::reader::{FileReader, SerializedFileReader},
    record::RowAccessor,
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

const BUCKET: &str = "mp-exports";

struct FixedClock;

impl Clock for FixedClock {
    /// Places the audit window in October so the third future partition crosses the year.
    fn now(&self) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2032, 10, 1, 0, 0, 0).unwrap()
    }
}

#[derive(QueryableByName)]
struct Record {
    #[diesel(sql_type = Jsonb)]
    value: Value,
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

/// Reads the address of the disposable MinIO fixture.
fn minio_address() -> std::net::SocketAddr {
    let endpoint = std::env::var("MP_TEST_S3_ENDPOINT").expect("isolated MinIO fixture");
    let url = reqwest::Url::parse(&endpoint).unwrap();
    let addresses = url.socket_addrs(|| None).unwrap();
    assert!(addresses.iter().all(|address| address.ip().is_loopback()));
    addresses[0]
}

/// Uses the same Direct S3 client as the service against the isolated MinIO fixture.
async fn minio(address: std::net::SocketAddr) -> Arc<dyn StorageBackend> {
    let backend = DirectS3StorageBackend::new(S3StorageConfig {
        endpoint: format!("http://{address}"),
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
    });
    backend.init().await.unwrap();
    Arc::new(backend)
}

/// Acquires a real lease for the disposable database.
fn worker_context(pool: &DbPool, worker: &PartitionMaintainer) -> WorkerCtx {
    let holder = "audit-parquet-contract";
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

/// The worker closes the file, uploads all source rows, and then records the partition drop.
#[tokio::test]
async fn should_archive_the_whole_expired_month_and_create_three_future_partitions() {
    // given
    let storage = minio(minio_address()).await;
    let pool = pg_test_db::fresh_pool("audit_parquet_success", 2);
    let mut conn = pool.get().unwrap();
    sql_query(
        "CREATE TABLE mp_audit.audit_log_p201901 PARTITION OF mp_audit.audit_log
        FOR VALUES FROM ('2019-01-01 00:00+00') TO ('2019-02-01 00:00+00')",
    )
    .execute(&mut conn)
    .unwrap();
    sql_query("INSERT INTO mp_audit.audit_log (id, tenant_id, surface, actor_kind, actor_id, action, resource_ref, before, after, created_at)
        SELECT CASE WHEN i = 1 THEN -1 ELSE 1000000 END, '00000000-0000-0000-0000-000000000042', 'console', 'user', '42',
               'fixture.audit', 'role:editor', '{\"role\":\"viewer\"}', jsonb_build_object('row', i),
               '2019-01-01 00:00+00'::timestamptz + i * interval '1 microsecond'
        FROM generate_series(1, 1002) AS rows(i)")
        .execute(&mut conn).unwrap();
    let expected: Vec<_> = sql_query(
        "SELECT to_jsonb(a) AS value FROM mp_audit.audit_log_p201901 a ORDER BY id, created_at",
    )
    .load::<Record>(&mut conn)
    .unwrap()
    .into_iter()
    .map(|row| row.value)
    .collect();
    let worker = PartitionMaintainer::with_clock(
        Arc::new(ParquetAuditArchiver::new(storage.clone())),
        Arc::new(FixedClock),
    );
    drop(conn);
    let ctx = worker_context(&pool, &worker);

    // when
    worker.tick(&ctx).await.unwrap();

    // then
    let mut conn = pool.get().unwrap();
    let receipt: Record = sql_query(
        "SELECT to_jsonb(r) AS value FROM mp_platform.audit_partition_archive r
        WHERE partition_name='mp_audit.audit_log_p201901'",
    )
    .get_result(&mut conn)
    .unwrap();
    let archive_key = receipt.value["archive_key"].as_str().unwrap();
    assert!(archive_key.starts_with("archive/audit/audit_log_p201901-"));
    assert!(archive_key.ends_with(".parquet"));
    let bytes = storage.download(BUCKET, archive_key).await.unwrap();
    let reader = SerializedFileReader::new(bytes::Bytes::from(bytes)).unwrap();
    assert_eq!(reader.metadata().file_metadata().num_rows(), 1002);
    assert_eq!(reader.num_row_groups(), 2);
    let archived: Vec<Value> = reader
        .get_row_iter(None)
        .unwrap()
        .map(|row| {
            let row = row.unwrap();
            let record: Value = serde_json::from_str(row.get_string(3).unwrap()).unwrap();
            assert_eq!(row.get_long(0).unwrap(), record["id"].as_i64().unwrap());
            assert_eq!(
                row.get_string(1).unwrap(),
                record["tenant_id"].as_str().unwrap()
            );
            let timestamp = record["created_at"]
                .as_str()
                .unwrap()
                .parse::<DateTime<Utc>>()
                .unwrap();
            assert_eq!(
                row.get_timestamp_micros(2).unwrap(),
                timestamp.timestamp_micros()
            );
            record
        })
        .collect();
    assert_eq!(archived, expected);

    let old: Count = sql_query("SELECT count(*) AS value FROM pg_class WHERE oid=to_regclass('mp_audit.audit_log_p201901')")
        .get_result(&mut conn).unwrap();
    assert_eq!(old.value, 0);
    let upcoming: Count = sql_query(
        "SELECT count(*) AS value FROM pg_partition_tree('mp_audit.audit_log')
        WHERE relid::text IN ('mp_audit.audit_log_p203210','mp_audit.audit_log_p203211',
                              'mp_audit.audit_log_p203212','mp_audit.audit_log_p203301')",
    )
    .get_result(&mut conn)
    .unwrap();
    assert_eq!(
        upcoming.value, 4,
        "current month and three future audit partitions"
    );
}

#[derive(QueryableByName)]
struct Exists {
    #[diesel(sql_type = Bool)]
    value: bool,
}

/// Checks both the PostgreSQL child and its durable receipt.
fn archive_state(pool: &DbPool, partition: &str) -> (bool, i64) {
    let mut conn = pool.get().unwrap();
    let child = sql_query("SELECT to_regclass($1) IS NOT NULL AS value")
        .bind::<Text, _>(partition)
        .get_result::<Exists>(&mut conn)
        .unwrap()
        .value;
    let receipts = sql_query(
        "SELECT count(*) AS value FROM mp_platform.audit_partition_archive WHERE partition_name=$1",
    )
    .bind::<Text, _>(partition)
    .get_result::<Count>(&mut conn)
    .unwrap()
    .value;
    (child, receipts)
}

/// Reads the emitted Prometheus counter rather than the worker's internal state.
async fn archive_failures() -> u64 {
    let response = SystemMetrics::default().metrics_endpoint().await;
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .unwrap();
    std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("mp_audit_archive_failures_total "))
        .unwrap()
        .parse()
        .unwrap()
}

/// A real object-store disconnect keeps the child and the next successful tick can retire it.
#[tokio::test]
async fn should_retain_the_month_and_raise_a_metric_until_object_storage_recovers() {
    // given
    const PARTITION: &str = "mp_audit.audit_log_p201902";
    let upstream = minio_address();
    let proxy = fixture_proxy::FixtureProxy::start(upstream).await;
    let through_proxy = minio(proxy.address).await;
    let pool = pg_test_db::fresh_pool("audit_parquet_outage", 2);
    sql_query(
        "CREATE TABLE mp_audit.audit_log_p201902 PARTITION OF mp_audit.audit_log
        FOR VALUES FROM ('2019-02-01 00:00+00') TO ('2019-03-01 00:00+00')",
    )
    .execute(&mut pool.get().unwrap())
    .unwrap();
    let worker = PartitionMaintainer::with_clock(
        Arc::new(ParquetAuditArchiver::new(through_proxy)),
        Arc::new(FixedClock),
    );
    let ctx = worker_context(&pool, &worker);
    let failures = archive_failures().await;

    // when
    proxy.stop().await;
    let error = worker.tick(&ctx).await.unwrap_err();

    // then
    assert!(
        error.to_string().contains("initiate audit archive upload"),
        "{error}"
    );
    assert_eq!(archive_state(&pool, PARTITION), (true, 0));
    assert!(archive_failures().await > failures);

    let worker = PartitionMaintainer::with_clock(
        Arc::new(ParquetAuditArchiver::new(minio(upstream).await)),
        Arc::new(FixedClock),
    );
    worker.tick(&ctx).await.unwrap();
    assert_eq!(archive_state(&pool, PARTITION), (false, 1));
}

struct LateInsert(DbPool);

#[async_trait::async_trait]
impl AuditPartitionArchiver for LateInsert {
    /// Simulates a new audit row committed after the encoder's final page.
    async fn archive(
        &self,
        request: AuditArchiveRequest,
        reader: Arc<dyn AuditPartitionReader>,
    ) -> Result<u64, String> {
        let page = reader
            .read_page(&request.partition.qualified_name, None, 100)
            .await
            .map_err(|error| error.to_string())?;
        assert!(page.is_empty());
        sql_query(
            "INSERT INTO mp_audit.audit_log
            (tenant_id, surface, actor_kind, actor_id, action, resource_ref, created_at)
            VALUES ('00000000-0000-0000-0000-000000000042', 'console', 'user', '42',
                    'fixture.audit', 'role:editor', '2019-03-01 00:00+00')",
        )
        .execute(&mut self.0.get().unwrap())
        .unwrap();
        Ok(0)
    }
}

/// Verifies atomic finalization against a late insert and the worker role's direct-drop privilege.
#[tokio::test]
async fn should_retain_the_month_if_an_audit_row_arrives_after_the_final_page() {
    // given
    const PARTITION: &str = "mp_audit.audit_log_p201903";
    let pool = pg_test_db::fresh_pool("audit_parquet_late_row", 2);
    sql_query(
        "CREATE TABLE mp_audit.audit_log_p201903 PARTITION OF mp_audit.audit_log
        FOR VALUES FROM ('2019-03-01 00:00+00') TO ('2019-04-01 00:00+00')",
    )
    .execute(&mut pool.get().unwrap())
    .unwrap();
    let worker =
        PartitionMaintainer::with_clock(Arc::new(LateInsert(pool.clone())), Arc::new(FixedClock));
    let ctx = worker_context(&pool, &worker);

    // when
    let error = worker.tick(&ctx).await.unwrap_err();

    // then
    assert!(
        error
            .to_string()
            .contains("audit partition changed during export"),
        "{error}"
    );
    assert_eq!(archive_state(&pool, PARTITION), (true, 0));
    let count = sql_query("SELECT count(*) AS value FROM mp_audit.audit_log_p201903")
        .get_result::<Count>(&mut pool.get().unwrap())
        .unwrap();
    assert_eq!(count.value, 1);
    let direct_drop = ctx.tx_blocking(|connection| {
        sql_query("SELECT mp_platform.drop_managed_partition('mp_audit.audit_log', 'mp_audit.audit_log_p201903')")
            .execute(connection)?;
        Ok(())
    }).await;
    assert!(direct_drop
        .unwrap_err()
        .to_string()
        .contains("parent/child is not managed"));
}
