//! SA-05 schema prerequisite on a task-owned ClickHouse instance.

use clickhouse::Client;
use mp_server::analytics::ClickHouseAnalyticsStore;

/// Creates the full standalone schema twice and probes the actual ClickHouse catalog.
#[tokio::test]
async fn standalone_schema_is_idempotent() {
    let endpoint = std::env::var("MP_TEST_CLICKHOUSE_URL")
        .expect("MP_TEST_CLICKHOUSE_URL must point to a throwaway ClickHouse server");
    let url = reqwest::Url::parse(&endpoint).expect("valid ClickHouse test URL");
    assert_eq!(
        url.host_str(),
        Some("127.0.0.1"),
        "loopback test server only"
    );
    let admin = Client::default()
        .with_url(endpoint)
        .with_option("network_compression_method", "LZ4");
    let database = format!("mp_analytics_test_{}", uuid::Uuid::new_v4().simple());
    admin
        .query("CREATE DATABASE ?")
        .bind(clickhouse::sql::Identifier(&database))
        .execute()
        .await
        .unwrap();
    let client = admin.clone().with_database(&database);

    for _ in 0..2 {
        ClickHouseAnalyticsStore::open(
            Client::default()
                .with_url(url.as_str())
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

    admin
        .query("DROP DATABASE ?")
        .bind(clickhouse::sql::Identifier(&database))
        .execute()
        .await
        .unwrap();
}
