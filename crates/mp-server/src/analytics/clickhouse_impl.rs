use clickhouse::Client;

use super::AnalyticsError;

/// Schema and connectivity of a ClickHouse analytics database.
pub struct ClickHouseAnalyticsStore {
    client: Client,
}

impl ClickHouseAnalyticsStore {
    /// Opens a configured analytics database and ensures its schema exists.
    pub async fn open(client: Client, cluster: Option<&str>) -> Result<Self, AnalyticsError> {
        // The pinned HTTP client decodes ClickHouse LZ4 blocks. Server defaults can select ZSTD.
        let client = client.with_option("network_compression_method", "LZ4");
        for statement in schema(cluster)? {
            client.query(&statement).execute().await.map_err(|error| {
                AnalyticsError::Connection(format!(
                    "initialize ClickHouse analytics schema: {error}"
                ))
            })?;
        }
        tracing::debug!(
            replicated = cluster.is_some(),
            "ClickHouse analytics storage initialized"
        );
        Ok(Self { client })
    }

    /// Checks that the server is reachable and the analytics table resolves.
    pub async fn health(&self) -> Result<(), AnalyticsError> {
        self.client
            .query("SELECT count() FROM (SELECT tenant_id FROM mp_events LIMIT 0)")
            .fetch_one::<u64>()
            .await
            .map(|_| ())
            .map_err(|_| AnalyticsError::Connection("ClickHouse analytics probe failed".into()))
    }
}

/// Returns the four schema statements for a standalone or replicated installation.
fn schema(cluster: Option<&str>) -> Result<[String; 4], AnalyticsError> {
    let (on_cluster, engine_prefix) = match cluster {
        None => (String::new(), ""),
        Some(name)
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) =>
        {
            (format!(" ON CLUSTER `{name}`"), "Replicated")
        }
        Some(_) => {
            return Err(AnalyticsError::Configuration(
                "invalid CLICKHOUSE_CLUSTER name".into(),
            ))
        }
    };

    Ok([
        format!(
            "CREATE TABLE IF NOT EXISTS mp_events{on_cluster} (
                ts DateTime64(3, 'UTC'),
                tenant_id UUID,
                host_app_id UUID,
                app_id LowCardinality(String),
                event LowCardinality(String),
                version_code UInt64,
                target_version_code UInt64,
                device_hash FixedString(64),
                scene UInt16,
                locale LowCardinality(String),
                reason LowCardinality(String),
                payload String CODEC(ZSTD(3)),
                outbox_id UInt64,
                retention_days UInt16
            )
            ENGINE = {engine_prefix}MergeTree
            PARTITION BY toYYYYMM(ts)
            ORDER BY (tenant_id, app_id, event, ts)
            TTL toDateTime(ts) + toIntervalDay(retention_days)"
        ),
        format!(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS mp_dau_mv{on_cluster}
            ENGINE = {engine_prefix}AggregatingMergeTree
            PARTITION BY toYYYYMM(day)
            ORDER BY (tenant_id, app_id, host_app_id, day)
            AS SELECT tenant_id, app_id, host_app_id, toDate(ts) AS day,
                uniqExactState(device_hash) AS devices
            FROM mp_events WHERE event = 'MiniAppLaunch'
            GROUP BY tenant_id, app_id, host_app_id, day"
        ),
        format!(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS mp_launch_mv{on_cluster}
            ENGINE = {engine_prefix}SummingMergeTree
            PARTITION BY toYYYYMM(day)
            ORDER BY (tenant_id, app_id, host_app_id, version_code, day)
            AS SELECT tenant_id, app_id, host_app_id, version_code, toDate(ts) AS day,
                count() AS launches
            FROM mp_events WHERE event = 'MiniAppLaunch'
            GROUP BY tenant_id, app_id, host_app_id, version_code, day"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS mp_flush_log{on_cluster} (
                flushed_at DateTime, last_id UInt64
            )
            ENGINE = {engine_prefix}ReplacingMergeTree
            ORDER BY tuple()"
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replication changes the execution target and engine without changing data layouts.
    #[test]
    fn standalone_and_replicated_ddl_share_the_same_columns() {
        let standalone = schema(None).unwrap();
        let replicated = schema(Some("mp_cluster")).unwrap();
        for (single, cluster) in standalone.iter().zip(replicated.iter()) {
            let normalize = |sql: &str| {
                sql.replace(" ON CLUSTER `mp_cluster`", "")
                    .replace("ENGINE = Replicated", "ENGINE = ")
            };
            assert_eq!(*single, normalize(cluster));
            assert!(cluster.contains(" ON CLUSTER `mp_cluster`"));
            assert!(cluster.contains("ENGINE = Replicated"));
        }
        assert!(standalone[0].contains("PARTITION BY toYYYYMM(ts)"));
        assert!(standalone[0].contains("ORDER BY (tenant_id, app_id, event, ts)"));
        assert!(standalone[0].contains("TTL toDateTime(ts) + toIntervalDay(retention_days)"));
    }

    /// Invalid cluster identifiers fail before generating a DDL statement.
    #[test]
    fn rejects_invalid_cluster_identifiers() {
        for invalid in ["", "mp cluster", "mp`; SELECT 1"] {
            assert!(matches!(
                schema(Some(invalid)),
                Err(AnalyticsError::Configuration(_))
            ));
        }
    }
}
