use std::collections::{BTreeSet, HashSet};

use chrono::Datelike;
use clickhouse::{Client, Row};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    events::outbox_batch_bounds, AnalyticsError, AnalyticsOutboxEvent, NormalizedAnalyticsEvent,
};

mod metrics;
mod traits;

const DEDUP_BLOCKS: &str = "1024";

/// Schema and connectivity of a ClickHouse analytics database.
pub struct ClickHouseAnalyticsStore {
    client: Client,
    writer: Mutex<()>,
}

/// RowBinary representation of typed `mp_events` columns.
#[derive(Row, Serialize)]
struct ClickHouseEvent {
    ts: i64,
    #[serde(with = "clickhouse::serde::uuid")]
    tenant_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    host_app_id: Uuid,
    app_id: String,
    event: &'static str,
    version_code: u64,
    target_version_code: u64,
    // A tuple has no length prefix, so these two fixed arrays encode FixedString(64).
    device_hash: ([u8; 32], [u8; 32]),
    scene: u16,
    locale: String,
    reason: &'static str,
    payload: String,
    outbox_id: u64,
    retention_days: u16,
}

impl ClickHouseEvent {
    /// Converts an event to the ClickHouse types without exposing input data in errors.
    fn from_outbox(event: &NormalizedAnalyticsEvent) -> Result<Self, AnalyticsError> {
        let fields = &event.fields;
        let invalid_version = |_| AnalyticsError::Write("invalid analytics version code".into());
        let mut device_hash = ([0; 32], [0; 32]);
        if let Some(hash) = &fields.device_hash {
            let (high, low) = hash.split_at(16);
            hex::encode_to_slice(high, &mut device_hash.0).expect("fixed hex output size");
            hex::encode_to_slice(low, &mut device_hash.1).expect("fixed hex output size");
        }
        Ok(Self {
            ts: event.timestamp.timestamp_millis(),
            tenant_id: event.tenant_id,
            host_app_id: fields.host_app_id.unwrap_or_default(),
            app_id: fields.app_id.map(|app| app.to_string()).unwrap_or_default(),
            event: fields.name,
            version_code: fields
                .version_code
                .unwrap_or_default()
                .try_into()
                .map_err(invalid_version)?,
            target_version_code: fields
                .target_version_code
                .unwrap_or_default()
                .try_into()
                .map_err(invalid_version)?,
            device_hash,
            scene: fields.scene.unwrap_or_default(),
            locale: fields.locale.clone().unwrap_or_default(),
            reason: fields.reason.unwrap_or_default(),
            payload: fields.payload.clone().unwrap_or_default(),
            outbox_id: event.outbox_id as u64,
            retention_days: event.retention_days.get(),
        })
    }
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
        if cluster.is_none() {
            // CREATE IF NOT EXISTS cannot update the standalone table created by 12.1.
            client.query(&format!(
                "ALTER TABLE mp_events MODIFY SETTING non_replicated_deduplication_window = {DEDUP_BLOCKS}"
            )).execute().await.map_err(|_| {
                AnalyticsError::Connection("enable ClickHouse standalone insert deduplication".into())
            })?;
        }
        tracing::debug!(
            replicated = cluster.is_some(),
            "ClickHouse analytics storage initialized"
        );
        Ok(Self {
            client,
            writer: Mutex::new(()),
        })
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

    /// Persists a batch from the typed mini-app compatibility entry point.
    pub async fn write_batch_idempotent(
        &self,
        events: &[AnalyticsOutboxEvent],
    ) -> Result<(), AnalyticsError> {
        outbox_batch_bounds(events.iter().map(|event| event.outbox_id))?;
        let normalized: Vec<_> = events.iter().map(NormalizedAnalyticsEvent::from).collect();
        self.write_normalized_batch(&normalized).await
    }

    /// Persists catalog events and records the outbox watermark.
    async fn write_normalized_batch(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        let Some((first_id, last_id)) =
            outbox_batch_bounds(events.iter().map(|event| event.outbox_id))?
        else {
            return Ok(());
        };
        let mut months = BTreeSet::new();
        let mut tenants = BTreeSet::new();
        let mut ids = Vec::with_capacity(events.len());
        for event in events {
            let year = event.timestamp.year();
            if !(1900..=2299).contains(&year) {
                return Err(AnalyticsError::Write(
                    "analytics timestamp outside ClickHouse DateTime64 range".into(),
                ));
            }
            months.insert(year as u32 * 100 + event.timestamp.month());
            tenants.insert(event.tenant_id.to_string());
            ids.push(event.outbox_id as u64);
        }
        let rows = events
            .iter()
            .map(ClickHouseEvent::from_outbox)
            .collect::<Result<Vec<_>, _>>()?;
        tracing::debug!(
            first_id,
            last_id,
            event_count = events.len(),
            "write ClickHouse analytics batch"
        );
        let _writer = self.writer.lock().await;
        let write_error =
            |stage: &str| AnalyticsError::Write(format!("ClickHouse analytics: {stage}"));
        let watermark = self
            .client
            .query("SELECT max(last_id) FROM mp_flush_log")
            .fetch_one::<u64>()
            .await
            .map_err(|_| write_error("read watermark"))?;

        // Data may have reached ClickHouse ahead of its watermark. This check also
        // keeps late IDs below the watermark eligible for insertion.
        let saved_ids: HashSet<_> = self
            .client
            .query(
                "SELECT outbox_id FROM mp_events
             WHERE toYYYYMM(ts) IN ? AND tenant_id IN ? AND outbox_id IN ?",
            )
            .bind(months)
            .bind(tenants)
            .bind(ids)
            .fetch_all::<u64>()
            .await
            .map_err(|_| write_error("read previously inserted IDs"))?
            .into_iter()
            .collect();
        let missing = rows
            .iter()
            .filter(|row| !saved_ids.contains(&row.outbox_id))
            .collect::<Vec<_>>();
        if let (Some(first), Some(last)) = (missing.first(), missing.last()) {
            // Late visibility can produce a different set with the same ID bounds.
            let mut digest = Sha256::new();
            for row in &missing {
                digest.update(row.outbox_id.to_be_bytes());
            }
            let token = format!(
                "{}-{}-{:x}",
                first.outbox_id,
                last.outbox_id,
                digest.finalize()
            );
            let mut insert = self
                .client
                .insert::<ClickHouseEvent>("mp_events")
                .map_err(|_| write_error("prepare event insert"))?
                .with_option("async_insert", "0")
                .with_option("insert_deduplicate", "1")
                .with_option("deduplicate_blocks_in_dependent_materialized_views", "1")
                .with_option("insert_deduplication_token", token);
            for row in &missing {
                insert
                    .write(row)
                    .await
                    .map_err(|_| write_error("send events"))?;
            }
            insert
                .end()
                .await
                .map_err(|_| write_error("commit event insert"))?;
        }
        if last_id as u64 > watermark {
            self.client
                .query("INSERT INTO mp_flush_log SELECT now(), ?")
                .bind(last_id as u64)
                .with_option("async_insert", "0")
                .execute()
                .await
                .map_err(|_| write_error("write watermark"))?;
        }
        tracing::debug!(
            first_id,
            last_id,
            appended = missing.len(),
            replayed = saved_ids.len(),
            "committed ClickHouse analytics batch"
        );
        Ok(())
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
