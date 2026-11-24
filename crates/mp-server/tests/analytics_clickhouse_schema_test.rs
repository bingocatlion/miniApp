//! SA-05 schema prerequisite on a task-owned ClickHouse instance.

use clickhouse::Client;
use mp_server::analytics::{
    AnalyticsError, AnalyticsOutboxEvent, ClickHouseAnalyticsStore, MiniAppAnalyticsKind,
};
use uuid::Uuid;

/// Creates a fresh database on the throwaway loopback test server.
async fn fixture() -> (Client, Client, String) {
    let endpoint = std::env::var("MP_TEST_CLICKHOUSE_URL")
        .expect("MP_TEST_CLICKHOUSE_URL must point to a throwaway ClickHouse server");
    let url = reqwest::Url::parse(&endpoint).expect("valid ClickHouse test URL");
    assert_eq!(
        url.host_str(),
        Some("127.0.0.1"),
        "loopback test server only"
    );
    let admin = Client::default()
        .with_url(url.as_str())
        .with_option("network_compression_method", "LZ4");
    let database = format!("mp_analytics_test_{}", uuid::Uuid::new_v4().simple());
    admin
        .query("CREATE DATABASE ?")
        .bind(clickhouse::sql::Identifier(&database))
        .execute()
        .await
        .unwrap();
    let client = admin.clone().with_database(&database);
    (admin, client, database)
}

/// Drops the fixture database after successful assertions.
async fn cleanup(admin: Client, database: &str) {
    admin
        .query("DROP DATABASE ?")
        .bind(clickhouse::sql::Identifier(database))
        .execute()
        .await
        .unwrap();
}

/// Creates the full standalone schema twice and probes the actual ClickHouse catalog.
#[tokio::test]
async fn standalone_schema_is_idempotent() {
    let (admin, client, database) = fixture().await;

    for _ in 0..2 {
        ClickHouseAnalyticsStore::open(
            Client::default()
                .with_url(std::env::var("MP_TEST_CLICKHOUSE_URL").unwrap())
                .with_database(&database),
            None,
        )
        .await
        .unwrap()
        .health()
        .await
        .unwrap();
    }

    let tables: Vec<(String, String)> = client
        .query("SELECT name, engine FROM system.tables WHERE database = currentDatabase() AND startsWith(name, 'mp_') ORDER BY name")
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(
        tables
            .iter()
            .map(|(name, engine)| (name.as_str(), engine.as_str()))
            .collect::<Vec<_>>(),
        [
            ("mp_dau_mv", "MaterializedView"),
            ("mp_events", "MergeTree"),
            ("mp_flush_log", "ReplacingMergeTree"),
            ("mp_launch_mv", "MaterializedView"),
        ],
    );
    let (partition, order, ddl): (String, String, String) = client
        .query("SELECT partition_key, sorting_key, create_table_query FROM system.tables WHERE database = currentDatabase() AND name = 'mp_events'")
        .fetch_one()
        .await
        .unwrap();
    assert_eq!(partition, "toYYYYMM(ts)");
    assert_eq!(order, "tenant_id, app_id, event, ts");
    assert!(ddl.contains("toIntervalDay(retention_days)"));
    assert!(ddl.contains("non_replicated_deduplication_window = 1024"));

    client
        .query(
            "INSERT INTO mp_events
                (ts, tenant_id, host_app_id, app_id, event, version_code, device_hash, outbox_id, retention_days)
             SELECT now64(3), toUUID('11111111-1111-1111-1111-111111111111'),
                toUUID('22222222-2222-2222-2222-222222222222'), 'app_test',
                if(number < 2, 'MiniAppLaunch', 'UpdateCheck'),
                1, repeat('a', 64), number + 1, 7
             FROM numbers(3)",
        )
        .execute()
        .await
        .unwrap();
    assert_eq!(
        client
            .query("SELECT uniqExactMerge(devices) FROM mp_dau_mv")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        client
            .query("SELECT sum(launches) FROM mp_launch_mv")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        2
    );

    cleanup(admin, &database).await;
}

/// Exercises exact replay, late IDs, and a failed watermark write on real ClickHouse.
#[tokio::test]
async fn launch_replay_does_not_inflate_events_or_materialized_views() {
    let (admin, client, database) = fixture().await;
    let store = ClickHouseAnalyticsStore::open(client.clone(), None)
        .await
        .unwrap();
    let time = chrono::Utc::now();
    let row = |outbox_id| AnalyticsOutboxEvent {
        outbox_id,
        tenant_id: Uuid::from_u128(1),
        timestamp: time,
        host_app_id: Uuid::from_u128(2),
        app_id: Uuid::from_u128(3),
        version_code: 7,
        device_hash: [0xAB; 32],
        retention_days: 7.try_into().unwrap(),
        kind: MiniAppAnalyticsKind::Launch { scene: Some(1001) },
    };
    store
        .write_batch_idempotent(&[row(3), row(7)])
        .await
        .unwrap();
    store
        .write_batch_idempotent(&[row(3), row(7)])
        .await
        .unwrap();
    store
        .write_batch_idempotent(&[row(3), row(4), row(7)])
        .await
        .unwrap();
    store
        .write_batch_idempotent(&[row(7), row(9)])
        .await
        .unwrap();
    client
        .query("ALTER TABLE mp_flush_log ADD CONSTRAINT force_failure CHECK last_id < 20")
        .execute()
        .await
        .unwrap();
    assert!(matches!(
        store.write_batch_idempotent(&[row(20), row(22)]).await,
        Err(AnalyticsError::Write(_))
    ));
    assert_eq!(
        client
            .query("SELECT max(last_id) FROM mp_flush_log")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        9
    );
    assert_eq!(
        client
            .query("SELECT count() FROM mp_events")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        6
    );
    client
        .query("ALTER TABLE mp_flush_log DROP CONSTRAINT force_failure")
        .execute()
        .await
        .unwrap();

    drop(store);
    let store = ClickHouseAnalyticsStore::open(client.clone(), None)
        .await
        .unwrap();
    store
        .write_batch_idempotent(&[row(20), row(22), row(30)])
        .await
        .unwrap();
    let invalid = AnalyticsOutboxEvent {
        version_code: -1,
        ..row(32)
    };
    assert!(matches!(
        store.write_batch_idempotent(&[row(31), invalid]).await,
        Err(AnalyticsError::Write(_))
    ));
    let ids = client
        .query("SELECT outbox_id FROM mp_events ORDER BY outbox_id")
        .fetch_all::<u64>()
        .await
        .unwrap();
    assert_eq!(ids, [3, 4, 7, 9, 20, 22, 30]);
    let (tenant, host, app, millis, hash, scene, retention): (
        String,
        String,
        String,
        i64,
        String,
        u16,
        u16,
    ) = client
        .query(
            "SELECT toString(tenant_id), toString(host_app_id), app_id, toUnixTimestamp64Milli(ts),
                toString(device_hash), scene, retention_days FROM mp_events WHERE outbox_id = 3",
        )
        .fetch_one()
        .await
        .unwrap();
    assert_eq!(tenant, row(3).tenant_id.to_string());
    assert_eq!(host, row(3).host_app_id.to_string());
    assert_eq!(app, row(3).app_id.to_string());
    assert_eq!(millis, time.timestamp_millis());
    assert_eq!(hash, "ab".repeat(32));
    assert_eq!((scene, retention), (1001, 7));
    assert_eq!(
        client
            .query("SELECT max(last_id) FROM mp_flush_log")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        30
    );
    assert_eq!(
        client
            .query("SELECT sum(launches) FROM mp_launch_mv")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        7
    );
    assert_eq!(
        client
            .query("SELECT uniqExactMerge(devices) FROM mp_dau_mv")
            .fetch_one::<u64>()
            .await
            .unwrap(),
        1
    );
    cleanup(admin, &database).await;
}
