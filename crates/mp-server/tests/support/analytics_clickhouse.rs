use clickhouse::Client;

/// Builds a client for the loopback test server with optional fixture credentials.
pub fn client() -> Client {
    let endpoint = std::env::var("MP_TEST_CLICKHOUSE_URL")
        .expect("MP_TEST_CLICKHOUSE_URL must point to a throwaway ClickHouse server");
    let url = reqwest::Url::parse(&endpoint).expect("valid ClickHouse test URL");
    assert_eq!(
        url.host_str(),
        Some("127.0.0.1"),
        "loopback test server only"
    );
    Client::default()
        .with_url(url.as_str())
        .with_user(std::env::var("MP_TEST_CLICKHOUSE_USER").unwrap_or_else(|_| "default".into()))
        .with_password(std::env::var("MP_TEST_CLICKHOUSE_PASSWORD").unwrap_or_default())
}

/// Creates a fresh database on the throwaway loopback test server.
pub async fn fixture() -> (Client, Client, String) {
    let admin = client().with_option("network_compression_method", "LZ4");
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
pub async fn cleanup(admin: Client, database: &str) {
    admin
        .query("DROP DATABASE ?")
        .bind(clickhouse::sql::Identifier(database))
        .execute()
        .await
        .unwrap();
}
