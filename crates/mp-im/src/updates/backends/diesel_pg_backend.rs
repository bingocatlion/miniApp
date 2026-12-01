//! PostgreSQL Diesel 后端实现（使用迁移创建的表）。
//!
//! **DEPRECATED**: 请使用 `diesel_unified_backend::DieselUpdatesBackend` 替代。
//! 本文件保留作为参考，将在后续版本中删除。

use std::sync::Arc;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::r2d2::{ConnectionManager, Pool, PooledConnection};
use diesel::sql_types::{BigInt, Bytea, Int4, Nullable, Text};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use im_protocol::protocol::UkUpdate;
use prost::Message as ProstMessage;

use super::journal_pg;
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::{PtsCounter, QtsCounter, SeqCounter};
use crate::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapStore, DeliveryMsgIdMapping, DeliveryMsgIdReceipt,
};
use crate::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use crate::updates::traits::push_progress::DevicePushProgress;
use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, TaskStatus, UpdateMessage, UpdatePartitionKey,
    UpdatesStorageError,
};

// ─── PG Connection 类型 ───────────────────────────────────────

type PgPool = Pool<ConnectionManager<diesel::pg::PgConnection>>;
type PgPooledConn = PooledConnection<ConnectionManager<diesel::pg::PgConnection>>;

// ─── Row 映射 ─────────────────────────────────────────────────

#[derive(Debug, QueryableByName)]
struct CounterValueRow {
    #[diesel(sql_type = BigInt)]
    counter_value: i64,
}

#[derive(Debug, QueryableByName)]
struct PtsMessageRow {
    #[diesel(sql_type = BigInt)]
    pts: i64,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Bytea)]
    message_data: Vec<u8>,
    #[diesel(sql_type = Nullable<Int4>)]
    pts_count: Option<i32>,
    #[diesel(sql_type = Nullable<Int4>)]
    qts_count: Option<i32>,
    #[diesel(sql_type = Nullable<BigInt>)]
    target_device_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    account_seq: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivery_seq: Option<i64>,
    /// Producer event id (D-SCY-06: persisted like the Scylla backend for idempotent replay).
    #[diesel(sql_type = Nullable<Text>)]
    event_id: Option<String>,
}

#[derive(Debug, QueryableByName)]
struct QtsMessageRow {
    #[diesel(sql_type = BigInt)]
    qts: i64,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Bytea)]
    message_data: Vec<u8>,
    #[diesel(sql_type = Nullable<Int4>)]
    pts_count: Option<i32>,
    #[diesel(sql_type = Nullable<Int4>)]
    qts_count: Option<i32>,
    #[diesel(sql_type = Nullable<BigInt>)]
    target_device_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    account_seq: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivery_seq: Option<i64>,
}

#[derive(Debug, QueryableByName)]
struct ChannelMessageRow {
    #[diesel(sql_type = BigInt)]
    pts: i64,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    channel_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Bytea)]
    message_data: Vec<u8>,
    #[diesel(sql_type = Nullable<Int4>)]
    pts_count: Option<i32>,
    #[diesel(sql_type = Nullable<Int4>)]
    qts_count: Option<i32>,
    #[diesel(sql_type = Nullable<BigInt>)]
    target_device_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    account_seq: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivery_seq: Option<i64>,
}

#[derive(Debug, QueryableByName)]
struct SeqQueueRow {
    #[diesel(sql_type = BigInt, column_name = id)]
    _id: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = Bytea)]
    message_data: Vec<u8>,
    #[diesel(sql_type = Nullable<Int4>)]
    pts_count: Option<i32>,
    #[diesel(sql_type = Nullable<Int4>)]
    qts_count: Option<i32>,
    #[diesel(sql_type = Nullable<BigInt>)]
    target_device_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    account_seq: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivery_seq: Option<i64>,
}

#[derive(Debug, QueryableByName)]
struct CleanupTaskRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    partition_key: String,
    #[diesel(sql_type = Text)]
    task_type: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = diesel::sql_types::Int4)]
    shard_id: i32,
    #[diesel(sql_type = Text)]
    parameters: String,
    #[diesel(sql_type = diesel::sql_types::Int4)]
    retry_count: i32,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    scheduled_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    started_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    completed_at: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    error_message: Option<String>,
}

#[derive(Debug, QueryableByName)]
struct PartitionKeyRow {
    #[diesel(sql_type = Text)]
    partition_key: String,
}

#[derive(Debug, QueryableByName)]
struct DeliveryMsgIdMappingRow {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = BigInt)]
    msg_id: i64,
    #[diesel(sql_type = BigInt)]
    delivery_seq: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivery_seq_start: Option<i64>,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = BigInt)]
    expires_at: i64,
}

// ─── 核心结构 ─────────────────────────────────────────────────

/// PostgreSQL Diesel 后端（使用迁移创建的 updates_* 表）。
#[derive(Debug, Clone)]
pub struct DieselPgUpdatesBackend {
    pool: PgPool,
    seq_queue_ttl: Duration,
}

impl DieselPgUpdatesBackend {
    /// 从已有的 PG 连接池创建后端实例。
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            seq_queue_ttl: Duration::from_secs(300),
        }
    }

    /// 从已有的 PG 连接池创建后端实例（可配置 seq_queue TTL）。
    pub fn new_with_seq_ttl(pool: PgPool, seq_queue_ttl: Duration) -> Self {
        Self {
            pool,
            seq_queue_ttl,
        }
    }

    /// 通过数据库 URL 创建后端实例。
    pub fn from_url(database_url: &str) -> Result<Self, String> {
        Self::from_url_with_seq_ttl(database_url, Duration::from_secs(300))
    }

    /// 通过数据库 URL 创建后端实例（可配置 seq_queue TTL）。
    pub fn from_url_with_seq_ttl(
        database_url: &str,
        seq_queue_ttl: Duration,
    ) -> Result<Self, String> {
        Self::from_url_with_config(
            database_url,
            seq_queue_ttl,
            &crate::updates::config::UpdatesPoolConfig::default(),
        )
    }

    /// 通过数据库 URL 和连接池配置创建后端实例。
    pub fn from_url_with_config(
        database_url: &str,
        seq_queue_ttl: Duration,
        pool_config: &crate::updates::config::UpdatesPoolConfig,
    ) -> Result<Self, String> {
        let manager = ConnectionManager::<diesel::pg::PgConnection>::new(database_url);
        let mut builder = Pool::builder()
            .max_size(pool_config.max_size)
            .connection_timeout(Duration::from_millis(pool_config.connection_timeout_ms));
        if let Some(min_idle) = pool_config.min_idle {
            builder = builder.min_idle(Some(min_idle));
        }
        if let Some(idle_secs) = pool_config.idle_timeout_secs {
            builder = builder.idle_timeout(Some(Duration::from_secs(idle_secs)));
        }
        let pool = builder
            .build(manager)
            .map_err(|err| format!("build pg pool failed: {err}"))?;
        Ok(Self {
            pool,
            seq_queue_ttl,
        })
    }

    fn connection(&self) -> Result<PgPooledConn, UpdatesStorageError> {
        self.pool
            .get()
            .map_err(|err| UpdatesStorageError::ConnectionPool(format!("pg pool: {}", err)))
    }

    // ─── PTS Counter ──────────────────────────────────────────

    fn next_pts_internal(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        // UPSERT + RETURNING ensures atomic increment
        let row: CounterValueRow = sql_query(
            "INSERT INTO pts_counters (partition_key, shard_id, counter_value, last_update_time) \
             VALUES ($1, $2, 1, $3) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET counter_value = pts_counters.counter_value + 1, last_update_time = $3 \
             RETURNING counter_value",
        )
        .bind::<Text, _>(&pk)
        .bind::<diesel::sql_types::Int4, _>(0i32)
        .bind::<BigInt, _>(now)
        .get_result(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg next_pts: {}", e)))?;
        Ok(row.counter_value)
    }

    fn current_pts_internal(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.read_counter_value(&key.to_db_key(), "pts_counters")
    }

    // ─── SEQ Counter ──────────────────────────────────────────

    fn next_seq_internal(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        let row: CounterValueRow = sql_query(
            "INSERT INTO seq_counters (partition_key, shard_id, counter_value, last_update_time) \
             VALUES ($1, $2, 1, $3) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET counter_value = seq_counters.counter_value + 1, last_update_time = $3 \
             RETURNING counter_value",
        )
        .bind::<Text, _>(&pk)
        .bind::<diesel::sql_types::Int4, _>(0i32)
        .bind::<BigInt, _>(now)
        .get_result(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg next_seq: {}", e)))?;
        Ok(row.counter_value)
    }

    fn current_seq_internal(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.read_counter_value(&key.to_db_key(), "seq_counters")
    }

    // ─── QTS Counter ──────────────────────────────────────────

    fn next_qts_internal(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        let row: CounterValueRow = sql_query(
            "INSERT INTO qts_counters (partition_key, shard_id, counter_value, last_update_time) \
             VALUES ($1, $2, 1, $3) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET counter_value = qts_counters.counter_value + 1, last_update_time = $3 \
             RETURNING counter_value",
        )
        .bind::<Text, _>(&pk)
        .bind::<diesel::sql_types::Int4, _>(0i32)
        .bind::<BigInt, _>(now)
        .get_result(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg next_qts: {}", e)))?;
        Ok(row.counter_value)
    }

    fn current_qts_internal(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.read_counter_value(&key.to_db_key(), "qts_counters")
    }

    fn advance_counter_to(
        &self,
        key: UpdatePartitionKey,
        table: &str,
        target_value: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        let query = format!(
            "INSERT INTO {table} (partition_key, shard_id, counter_value, last_update_time) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET counter_value = GREATEST({table}.counter_value, $3), last_update_time = $4"
        );
        sql_query(&query)
            .bind::<Text, _>(&pk)
            .bind::<diesel::sql_types::Int4, _>(0i32)
            .bind::<BigInt, _>(target_value)
            .bind::<BigInt, _>(now)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg advance_counter_to: {}", e))
            })?;
        Ok(())
    }

    /// 通用读取计数器值（不存在返回 0）。
    fn read_counter_value(
        &self,
        partition_key: &str,
        table: &str,
    ) -> Result<i64, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let query = format!(
            "SELECT counter_value FROM {} WHERE partition_key = $1",
            table
        );
        let rows: Vec<CounterValueRow> = sql_query(&query)
            .bind::<Text, _>(partition_key)
            .load(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg read_counter_value: {}", e))
            })?;
        Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
    }

    fn reset_counter_value(
        &self,
        key: UpdatePartitionKey,
        table: &str,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        let query = format!(
            "INSERT INTO {table} (partition_key, shard_id, counter_value, deleted_value, confirmed_value, last_update_time) \
             VALUES ($1, $2, 0, 0, 0, $3) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET counter_value = 0, last_update_time = $3"
        );
        sql_query(&query)
            .bind::<Text, _>(&pk)
            .bind::<diesel::sql_types::Int4, _>(0i32)
            .bind::<BigInt, _>(now)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg reset_counter_value: {}", e))
            })?;
        Ok(())
    }

    fn get_deleted_value(
        &self,
        key: UpdatePartitionKey,
        table: &str,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let query =
            format!("SELECT deleted_value AS counter_value FROM {table} WHERE partition_key = $1");
        let rows: Vec<CounterValueRow> = sql_query(&query)
            .bind::<Text, _>(&pk)
            .load(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg get_deleted_value: {}", e))
            })?;
        Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
    }

    fn set_deleted_value(
        &self,
        key: UpdatePartitionKey,
        table: &str,
        value: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        let query = format!(
            "INSERT INTO {table} (partition_key, shard_id, counter_value, deleted_value, confirmed_value, last_update_time) \
             VALUES ($1, $2, 0, $3, 0, $4) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET deleted_value = GREATEST({table}.deleted_value, $3), last_update_time = $4"
        );
        sql_query(&query)
            .bind::<Text, _>(&pk)
            .bind::<diesel::sql_types::Int4, _>(0i32)
            .bind::<BigInt, _>(value)
            .bind::<BigInt, _>(now)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg set_deleted_value: {}", e))
            })?;
        Ok(())
    }

    fn get_confirmed_value(
        &self,
        key: UpdatePartitionKey,
        table: &str,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let query = format!(
            "SELECT confirmed_value AS counter_value FROM {table} WHERE partition_key = $1"
        );
        let rows: Vec<CounterValueRow> = sql_query(&query)
            .bind::<Text, _>(&pk)
            .load(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg get_confirmed_value: {}", e))
            })?;
        Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
    }

    fn set_confirmed_value(
        &self,
        key: UpdatePartitionKey,
        table: &str,
        value: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        let query = format!(
            "INSERT INTO {table} (partition_key, shard_id, counter_value, deleted_value, confirmed_value, last_update_time) \
             VALUES ($1, $2, 0, 0, $3, $4) \
             ON CONFLICT (partition_key) DO UPDATE \
             SET confirmed_value = GREATEST({table}.confirmed_value, $3), last_update_time = $4"
        );
        sql_query(&query)
            .bind::<Text, _>(&pk)
            .bind::<diesel::sql_types::Int4, _>(0i32)
            .bind::<BigInt, _>(value)
            .bind::<BigInt, _>(now)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg set_confirmed_value: {}", e))
            })?;
        Ok(())
    }

    // ─── PTS Message Store ────────────────────────────────────

    fn append_pts_message_internal(
        &self,
        key: UpdatePartitionKey,
        msg: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let payload = encode_uk_update(&msg.update);
        let now = unix_ts();
        let mut conn = self.connection()?;
        journal_pg::write_for_app(&mut conn, "pts_messages", key.app_id(), msg.app_id, |conn| {
            sql_query(
                "INSERT INTO pts_messages \
                 (partition_key, pts, app_id, user_id, device_id, seq, message_data, \
                  pts_count, qts_count, target_device_id, account_seq, delivery_seq, created_at, event_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
                 ON CONFLICT (partition_key, pts) DO UPDATE SET \
                 app_id = EXCLUDED.app_id, \
                 user_id = EXCLUDED.user_id, \
                 device_id = EXCLUDED.device_id, \
                 seq = EXCLUDED.seq, \
                 message_data = EXCLUDED.message_data, \
                 pts_count = EXCLUDED.pts_count, \
                 qts_count = EXCLUDED.qts_count, \
                 target_device_id = EXCLUDED.target_device_id, \
                 account_seq = EXCLUDED.account_seq, \
                 delivery_seq = EXCLUDED.delivery_seq, \
                 event_id = EXCLUDED.event_id",
            )
            .bind::<Text, _>(&pk)
            .bind::<BigInt, _>(msg.pts)
            .bind::<BigInt, _>(msg.app_id)
            .bind::<BigInt, _>(msg.user_id)
            .bind::<BigInt, _>(msg.device_id)
            .bind::<BigInt, _>(msg.seq)
            .bind::<Bytea, _>(&payload)
            .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
            .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
            .bind::<Nullable<BigInt>, _>(msg.target_device_id)
            .bind::<Nullable<BigInt>, _>(msg.account_seq)
            .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
            .bind::<BigInt, _>(now)
            .bind::<Nullable<Text>, _>(msg.event_id.as_deref())
            .execute(conn)
        })
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg append_pts_message: {}", e)))?;
        Ok(())
    }

    fn list_pts_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let rows: Vec<PtsMessageRow> = journal_pg::in_app_transaction(&mut conn, "pts_messages", key.app_id(), |conn| {
            sql_query(
                "SELECT pts, app_id, user_id, device_id, seq, message_data, \
                        pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
                 FROM pts_messages \
                 WHERE partition_key = $1 AND app_id = $2 AND pts > $3 \
                 ORDER BY pts ASC",
            )
            .bind::<Text, _>(&pk)
            .bind::<BigInt, _>(key.app_id())
            .bind::<BigInt, _>(from_pts)
            .load(conn)
        })
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg list_pts_messages: {}", e)))?;
        rows.into_iter().map(pts_row_to_message).collect()
    }

    // ─── QTS Message Store ────────────────────────────────────

    fn append_qts_message_internal(
        &self,
        key: UpdatePartitionKey,
        msg: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let payload = encode_uk_update(&msg.update);
        let now = unix_ts();
        let mut conn = self.connection()?;
        journal_pg::write_for_app(
            &mut conn,
            "qts_messages",
            key.app_id(),
            msg.app_id,
            |conn| {
                sql_query(
                    "INSERT INTO qts_messages \
                 (partition_key, qts, app_id, user_id, device_id, seq, message_data, \
                  pts_count, qts_count, target_device_id, account_seq, delivery_seq, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
                 ON CONFLICT (partition_key, qts) DO UPDATE SET \
                 app_id = EXCLUDED.app_id, \
                 user_id = EXCLUDED.user_id, \
                 device_id = EXCLUDED.device_id, \
                 seq = EXCLUDED.seq, \
                 message_data = EXCLUDED.message_data, \
                 pts_count = EXCLUDED.pts_count, \
                 qts_count = EXCLUDED.qts_count, \
                 target_device_id = EXCLUDED.target_device_id, \
                 account_seq = EXCLUDED.account_seq, \
                 delivery_seq = EXCLUDED.delivery_seq",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(msg.qts)
                .bind::<BigInt, _>(msg.app_id)
                .bind::<BigInt, _>(msg.user_id)
                .bind::<BigInt, _>(msg.device_id)
                .bind::<BigInt, _>(msg.seq)
                .bind::<Bytea, _>(&payload)
                .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
                .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
                .bind::<Nullable<BigInt>, _>(msg.target_device_id)
                .bind::<Nullable<BigInt>, _>(msg.account_seq)
                .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
                .bind::<BigInt, _>(now)
                .execute(conn)
            },
        )
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg append_qts_message: {}", e)))?;
        Ok(())
    }

    fn list_qts_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let rows: Vec<QtsMessageRow> =
            journal_pg::in_app_transaction(&mut conn, "qts_messages", key.app_id(), |conn| {
                sql_query(
                    "SELECT qts, app_id, user_id, device_id, seq, message_data, \
                        pts_count, qts_count, target_device_id, account_seq, delivery_seq \
                 FROM qts_messages \
                 WHERE partition_key = $1 AND app_id = $2 AND qts > $3 \
                 ORDER BY qts ASC",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .bind::<BigInt, _>(from_qts)
                .load(conn)
            })
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg list_qts_messages: {}", e))
            })?;
        rows.into_iter().map(qts_row_to_message).collect()
    }

    // ─── Channel Message Store ────────────────────────────────

    fn append_channel_message_internal(
        &self,
        key: UpdatePartitionKey,
        msg: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let channel_id = msg.channel_id.unwrap_or(0);
        let pk = key.to_db_key();
        let payload = encode_uk_update(&msg.update);
        let now = unix_ts();
        let mut conn = self.connection()?;
        journal_pg::write_for_app(
            &mut conn,
            "channel_pts_messages",
            key.app_id(),
            msg.app_id,
            |conn| {
                sql_query(
                    "INSERT INTO channel_pts_messages \
                 (partition_key, pts, app_id, channel_id, device_id, seq, message_data, \
                  pts_count, qts_count, target_device_id, account_seq, delivery_seq, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
                 ON CONFLICT (partition_key, pts) DO UPDATE SET \
                 app_id = EXCLUDED.app_id, \
                 channel_id = EXCLUDED.channel_id, \
                 device_id = EXCLUDED.device_id, \
                 seq = EXCLUDED.seq, \
                 message_data = EXCLUDED.message_data, \
                 pts_count = EXCLUDED.pts_count, \
                 qts_count = EXCLUDED.qts_count, \
                 target_device_id = EXCLUDED.target_device_id, \
                 account_seq = EXCLUDED.account_seq, \
                 delivery_seq = EXCLUDED.delivery_seq",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(msg.pts)
                .bind::<BigInt, _>(msg.app_id)
                .bind::<BigInt, _>(channel_id)
                .bind::<BigInt, _>(msg.device_id)
                .bind::<BigInt, _>(msg.seq)
                .bind::<Bytea, _>(&payload)
                .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
                .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
                .bind::<Nullable<BigInt>, _>(msg.target_device_id)
                .bind::<Nullable<BigInt>, _>(msg.account_seq)
                .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
                .bind::<BigInt, _>(now)
                .execute(conn)
            },
        )
        .map_err(|e| {
            UpdatesStorageError::QueryFailed(format!("pg append_channel_message: {}", e))
        })?;
        Ok(())
    }

    fn list_channel_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let rows: Vec<ChannelMessageRow> = journal_pg::in_app_transaction(
            &mut conn,
            "channel_pts_messages",
            key.app_id(),
            |conn| {
                sql_query(
                    "SELECT pts, app_id, channel_id, device_id, seq, message_data, \
                        pts_count, qts_count, target_device_id, account_seq, delivery_seq \
                 FROM channel_pts_messages \
                 WHERE partition_key = $1 AND app_id = $2 AND pts > $3 \
                 ORDER BY pts ASC",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .bind::<BigInt, _>(from_pts)
                .load(conn)
            },
        )
        .map_err(|e| {
            UpdatesStorageError::QueryFailed(format!("pg list_channel_messages: {}", e))
        })?;
        rows.into_iter().map(channel_row_to_message).collect()
    }

    // ─── Seq Queue Store ──────────────────────────────────────

    /// Runs a legacy-adapter device operation under the same tenant policy as native storage.
    fn with_seq_queue_conn<T>(
        &self,
        op: &str,
        key: UpdatePartitionKey,
        operation: impl FnOnce(&mut diesel::pg::PgConnection) -> diesel::QueryResult<T>,
    ) -> Result<T, UpdatesStorageError> {
        let mut conn = self.connection()?;
        journal_pg::in_app_transaction(&mut conn, "seq_queue", key.app_id(), operation)
            .map_err(|error| UpdatesStorageError::QueryFailed(format!("pg {op}: {error}")))
    }

    /// Writes all rows of an existing reservation together.
    fn enqueue_batch_internal(
        &self,
        key: UpdatePartitionKey,
        messages: &[UpdateMessage],
    ) -> Result<(), UpdatesStorageError> {
        if messages.is_empty() {
            return Ok(());
        }
        let pk = key.to_db_key();
        let now = unix_ts();
        let expires_at = now.saturating_add(self.seq_queue_ttl.as_secs() as i64);
        self.with_seq_queue_conn("enqueue", key, |conn| {
            for msg in messages {
                if key.app_id() != msg.app_id {
                    return Err(diesel::result::Error::NotFound);
                }
                let payload = encode_uk_update(&msg.update);
                sql_query(
                    "INSERT INTO seq_queue \
                     (partition_key, seq, app_id, user_id, device_id, message_data, \
                      pts_count, qts_count, target_device_id, account_seq, delivery_seq, expires_at, created_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(msg.seq)
                .bind::<BigInt, _>(msg.app_id)
                .bind::<BigInt, _>(msg.user_id)
                .bind::<BigInt, _>(msg.device_id)
                .bind::<Bytea, _>(&payload)
                .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
                .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
                .bind::<Nullable<BigInt>, _>(msg.target_device_id)
                .bind::<Nullable<BigInt>, _>(msg.account_seq)
                .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
                .bind::<BigInt, _>(expires_at)
                .bind::<BigInt, _>(now)
                .execute(conn)?;
            }
            Ok(())
        })
    }

    fn dequeue_batch_internal(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let limit = limit.max(1) as i64;
        let rows: Vec<SeqQueueRow> = self.with_seq_queue_conn("dequeue", key, |conn| {
            sql_query("DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $3 AND expires_at <= $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(now)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;
            sql_query(
                "WITH dequeued AS ( \
                 SELECT id, seq, app_id, user_id, device_id, message_data, \
                        pts_count, qts_count, target_device_id, account_seq, delivery_seq \
                 FROM seq_queue \
                 WHERE partition_key = $1 AND app_id = $3 \
                 ORDER BY seq ASC, id ASC \
                 LIMIT $2 \
                 FOR UPDATE SKIP LOCKED \
             ) \
             DELETE FROM seq_queue \
             USING dequeued \
             WHERE seq_queue.id = dequeued.id \
             RETURNING seq_queue.id, seq_queue.seq, seq_queue.app_id, \
                       seq_queue.user_id, seq_queue.device_id, seq_queue.message_data, \
                       seq_queue.pts_count, seq_queue.qts_count, seq_queue.target_device_id, \
                       seq_queue.account_seq, seq_queue.delivery_seq",
            )
            .bind::<Text, _>(&pk)
            .bind::<BigInt, _>(limit)
            .bind::<BigInt, _>(key.app_id())
                .load(conn)
        })?;
        rows.into_iter().map(seq_row_to_message).collect()
    }

    /// 执行一次全局 seq_queue 过期扫描清理（供定时任务调度）。
    pub fn prune_expired_seq_queue_once(&self) -> Result<usize, UpdatesStorageError> {
        let now = unix_ts();
        let mut conn = self.connection()?;
        sql_query("DELETE FROM seq_queue WHERE expires_at <= $1")
            .bind::<BigInt, _>(now)
            .execute(&mut conn)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg prune_seq_queue: {}", e)))
    }

    // ─── Cleanup Task Store ───────────────────────────────────

    fn save_task_internal(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        let pk = task.partition.to_db_key();
        let mut conn = self.connection()?;
        sql_query(
            "INSERT INTO cleanup_tasks \
             (id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind::<Text, _>(&task.id)
        .bind::<Text, _>(&pk)
        .bind::<Text, _>(task_type_to_str(task.task_type))
        .bind::<Text, _>(status_to_str(task.status))
        .bind::<diesel::sql_types::Int4, _>(task.shard_id)
        .bind::<Text, _>(&task.parameters)
        .bind::<diesel::sql_types::Int4, _>(task.retry_count)
        .bind::<BigInt, _>(task.created_at)
        .bind::<BigInt, _>(task.scheduled_at)
        .bind::<Nullable<BigInt>, _>(task.started_at)
        .bind::<Nullable<BigInt>, _>(task.completed_at)
        .bind::<Nullable<Text>, _>(&task.error_message)
        .execute(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg save_task: {}", e)))?;
        Ok(())
    }

    fn pending_tasks_internal(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let limit = limit.max(1) as i64;
        let mut conn = self.connection()?;
        let rows: Vec<CleanupTaskRow> = sql_query(
            "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
             FROM cleanup_tasks \
             WHERE status = $1 AND shard_id = $2 \
             ORDER BY created_at ASC, id ASC \
             LIMIT $3",
        )
        .bind::<Text, _>(status_to_str(TaskStatus::Pending))
        .bind::<diesel::sql_types::Int4, _>(shard_id)
        .bind::<BigInt, _>(limit)
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg pending_tasks: {}", e)))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let partition = UpdatePartitionKey::from_db_key(&r.partition_key)?;
                Some(CleanupTask {
                    id: r.id,
                    partition,
                    task_type: task_type_from_str(&r.task_type),
                    status: status_from_str(&r.status),
                    shard_id: r.shard_id,
                    parameters: r.parameters,
                    retry_count: r.retry_count,
                    created_at: r.created_at,
                    scheduled_at: r.scheduled_at.unwrap_or(0),
                    started_at: r.started_at,
                    completed_at: r.completed_at,
                    error_message: r.error_message,
                })
            })
            .collect())
    }

    // ─── Push Progress ────────────────────────────────────────

    fn get_last_pushed_seq_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let rows: Vec<CounterValueRow> = sql_query(
            "SELECT last_seq AS counter_value FROM push_progress WHERE partition_key = $1",
        )
        .bind::<Text, _>(&pk)
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg get_last_pushed_seq: {}", e)))?;
        Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
    }

    fn set_last_pushed_seq_internal(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let mut conn = self.connection()?;
        sql_query(
            "INSERT INTO push_progress (partition_key, last_seq, updated_at) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (partition_key) DO UPDATE SET \
             last_seq = EXCLUDED.last_seq, \
             updated_at = EXCLUDED.updated_at",
        )
        .bind::<Text, _>(&pk)
        .bind::<BigInt, _>(seq)
        .bind::<BigInt, _>(now)
        .execute(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg set_last_pushed_seq: {}", e)))?;
        Ok(())
    }
}

// ─── Trait Implementations ────────────────────────────────────

/// PostgreSQL 计数器门面（实现 Pts/Seq/Qts trait）。
#[derive(Debug, Clone)]
pub struct DieselPgCounters {
    backend: Arc<DieselPgUpdatesBackend>,
}

impl DieselPgCounters {
    /// 从共享后端创建计数器。
    pub fn new(backend: Arc<DieselPgUpdatesBackend>) -> Self {
        Self { backend }
    }
}

impl PtsCounter for DieselPgCounters {
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_pts_internal(key)
    }

    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.current_pts_internal(key)
    }

    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend
            .advance_counter_to(key, "pts_counters", target_pts)
    }

    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter_value(key, "pts_counters")
    }

    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.get_deleted_value(key, "pts_counters")
    }

    fn set_deleted_pts(
        &self,
        key: UpdatePartitionKey,
        pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend.set_deleted_value(key, "pts_counters", pts)
    }
}

impl SeqCounter for DieselPgCounters {
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_seq_internal(key)
    }

    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.current_seq_internal(key)
    }

    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter_value(key, "seq_counters")
    }
}

impl QtsCounter for DieselPgCounters {
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_qts_internal(key)
    }

    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.current_qts_internal(key)
    }

    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend
            .advance_counter_to(key, "qts_counters", target_qts)
    }

    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter_value(key, "qts_counters")
    }

    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend.set_confirmed_value(key, "qts_counters", qts)
    }

    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.get_confirmed_value(key, "qts_counters")
    }

    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.get_deleted_value(key, "qts_counters")
    }

    fn set_deleted_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend.set_deleted_value(key, "qts_counters", qts)
    }
}

impl PtsMessageStore for DieselPgUpdatesBackend {
    fn append_pts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.append_pts_message_internal(key, message)
    }
    fn list_pts_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.list_pts_messages_since_internal(key, from_pts)
    }
    fn get_pts_range(
        &self,
        key: UpdatePartitionKey,
        min: i64,
        max: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if min > max {
            return Ok(Vec::new());
        }
        let from_pts = min.saturating_sub(1);
        self.list_pts_messages_since_internal(key, from_pts)
            .map(|messages| {
                messages
                    .into_iter()
                    .filter(|message| message.pts <= max)
                    .collect()
            })
    }

    fn delete_pts_before(
        &self,
        key: UpdatePartitionKey,
        before: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows =
            sql_query("DELETE FROM pts_messages WHERE partition_key = $1 AND pts < $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(before)
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("pg delete_pts_before: {}", e))
                })?;
        Ok(affected_rows as u64)
    }

    fn scan_expired_pts_partitions(
        &self,
        cutoff_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<UpdatePartitionKey>, UpdatesStorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut conn = self.connection()?;
        let rows: Vec<PartitionKeyRow> = sql_query(
            "SELECT partition_key FROM pts_messages \
             WHERE created_at < $1 GROUP BY partition_key ORDER BY MIN(created_at) ASC LIMIT $2",
        )
        .bind::<BigInt, _>(cutoff_unix_seconds)
        .bind::<BigInt, _>(limit as i64)
        .load(&mut conn)
        .map_err(|e| {
            UpdatesStorageError::QueryFailed(format!("pg scan_expired_pts_partitions: {}", e))
        })?;
        Ok(rows
            .into_iter()
            .filter_map(|row| UpdatePartitionKey::from_db_key(&row.partition_key))
            .filter(|partition| matches!(partition, UpdatePartitionKey::User { .. }))
            .collect())
    }

    fn delete_pts_created_before(
        &self,
        key: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows =
            sql_query("DELETE FROM pts_messages WHERE partition_key = $1 AND created_at < $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(cutoff_unix_seconds)
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("pg delete_pts_created_before: {}", e))
                })?;
        Ok(affected_rows as u64)
    }

    fn delete_all_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows = sql_query("DELETE FROM pts_messages WHERE partition_key = $1")
            .bind::<Text, _>(&pk)
            .execute(&mut conn)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg delete_all_pts: {}", e)))?;
        Ok(affected_rows as u64)
    }

    fn count_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let row: CounterValueRow =
            journal_pg::in_app_transaction(&mut conn, "pts_messages", key.app_id(), |conn| {
                sql_query(
                    "SELECT COUNT(*)::BIGINT AS counter_value
                 FROM pts_messages WHERE partition_key = $1 AND app_id = $2",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .get_result(conn)
            })
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg count_pts: {}", e)))?;
        Ok(row.counter_value as u64)
    }
}

impl QtsMessageStore for DieselPgUpdatesBackend {
    fn append_qts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.append_qts_message_internal(key, message)
    }
    fn list_qts_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.list_qts_messages_since_internal(key, from_qts)
    }
    fn get_qts_range(
        &self,
        key: UpdatePartitionKey,
        min: i64,
        max: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if min > max {
            return Ok(Vec::new());
        }
        let from_qts = min.saturating_sub(1);
        self.list_qts_messages_since_internal(key, from_qts)
            .map(|messages| {
                messages
                    .into_iter()
                    .filter(|message| message.qts <= max)
                    .collect()
            })
    }

    fn delete_qts_before(
        &self,
        key: UpdatePartitionKey,
        before: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows =
            sql_query("DELETE FROM qts_messages WHERE partition_key = $1 AND qts < $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(before)
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("pg delete_qts_before: {}", e))
                })?;
        Ok(affected_rows as u64)
    }

    fn delete_all_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows = sql_query("DELETE FROM qts_messages WHERE partition_key = $1")
            .bind::<Text, _>(&pk)
            .execute(&mut conn)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg delete_all_qts: {}", e)))?;
        Ok(affected_rows as u64)
    }

    fn count_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let row: CounterValueRow =
            journal_pg::in_app_transaction(&mut conn, "qts_messages", key.app_id(), |conn| {
                sql_query(
                    "SELECT COUNT(*)::BIGINT AS counter_value
                 FROM qts_messages WHERE partition_key = $1 AND app_id = $2",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .get_result(conn)
            })
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg count_qts: {}", e)))?;
        Ok(row.counter_value as u64)
    }
}

impl ChannelMessageStore for DieselPgUpdatesBackend {
    fn append_channel_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.append_channel_message_internal(key, message)
    }
    fn list_channel_messages_since(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.list_channel_messages_since_internal(key, from_pts)
    }
    fn get_channel_range(
        &self,
        key: UpdatePartitionKey,
        min: i64,
        max: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if min > max {
            return Ok(Vec::new());
        }
        let from_pts = min.saturating_sub(1);
        self.list_channel_messages_since_internal(key, from_pts)
            .map(|messages| {
                messages
                    .into_iter()
                    .filter(|message| message.pts <= max)
                    .collect()
            })
    }

    fn delete_channel_before(
        &self,
        key: UpdatePartitionKey,
        before: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows =
            sql_query("DELETE FROM channel_pts_messages WHERE partition_key = $1 AND pts < $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(before)
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("pg delete_channel_before: {}", e))
                })?;
        Ok(affected_rows as u64)
    }

    fn delete_all_channel(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        let affected_rows = sql_query("DELETE FROM channel_pts_messages WHERE partition_key = $1")
            .bind::<Text, _>(&pk)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg delete_all_channel: {}", e))
            })?;
        Ok(affected_rows as u64)
    }
}

impl SeqQueueStore for DieselPgUpdatesBackend {
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.enqueue_batch_internal(key, &[message])
    }
    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.dequeue_batch_internal(key, limit)
    }
    fn enqueue_batch(
        &self,
        key: UpdatePartitionKey,
        messages: Vec<UpdateMessage>,
    ) -> Result<(), UpdatesStorageError> {
        self.enqueue_batch_internal(key, &messages)
    }

    fn get_after(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let limit = limit.max(1) as i64;
        let rows: Vec<SeqQueueRow> = self.with_seq_queue_conn("get_after", key, |conn| {
            sql_query(
            "SELECT id, seq, app_id, user_id, device_id, message_data, \
                    pts_count, qts_count, target_device_id, account_seq, delivery_seq \
             FROM seq_queue \
             WHERE partition_key = $1 AND app_id = $5 AND delivery_seq IS NOT NULL AND delivery_seq > $2 AND expires_at > $3 \
             ORDER BY delivery_seq ASC, id ASC \
             LIMIT $4",
        )
        .bind::<Text, _>(&pk)
        .bind::<BigInt, _>(after_seq)
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(limit)
        .bind::<BigInt, _>(key.app_id())
                .load(conn)
        })?;
        rows.into_iter().map(seq_row_to_message).collect()
    }

    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let rows: Vec<CounterValueRow> = self.with_seq_queue_conn("count", key, |conn| {
            sql_query(
                "SELECT COUNT(*)::BIGINT AS counter_value \
             FROM seq_queue \
             WHERE partition_key = $1 AND app_id = $3 AND expires_at > $2",
            )
            .bind::<Text, _>(&pk)
            .bind::<BigInt, _>(now)
            .bind::<BigInt, _>(key.app_id())
            .load(conn)
        })?;
        Ok(rows
            .first()
            .map(|row| row.counter_value as u64)
            .unwrap_or(0))
    }

    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let affected_rows = self.with_seq_queue_conn("delete_before", key, |conn| {
            sql_query("DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $3 AND delivery_seq IS NOT NULL AND delivery_seq < $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(before_seq)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)
        })?;
        Ok(affected_rows as u64)
    }

    fn delete_delivery_range(
        &self,
        key: UpdatePartitionKey,
        range: std::ops::RangeInclusive<i64>,
    ) -> Result<u64, UpdatesStorageError> {
        let affected_rows = self.with_seq_queue_conn("delete_delivery_range", key, |conn| {
            sql_query(
                "DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $4 AND delivery_seq BETWEEN $2 AND $3",
            )
            .bind::<Text, _>(key.to_db_key())
            .bind::<BigInt, _>(*range.start())
            .bind::<BigInt, _>(*range.end())
            .bind::<BigInt, _>(key.app_id())
                .execute(conn)
        })?;
        Ok(affected_rows as u64)
    }

    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let affected_rows = self.with_seq_queue_conn("delete_all", key, |conn| {
            sql_query("DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $2")
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)
        })?;
        Ok(affected_rows as u64)
    }

    fn set_ttl(&self, key: UpdatePartitionKey, ttl: u64) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let expires_at = unix_ts().saturating_add(ttl as i64);
        self.with_seq_queue_conn("set_ttl", key, |conn| {
            sql_query(
                "UPDATE seq_queue SET expires_at = $1 WHERE partition_key = $2 AND app_id = $3",
            )
            .bind::<BigInt, _>(expires_at)
            .bind::<Text, _>(&pk)
            .bind::<BigInt, _>(key.app_id())
            .execute(conn)
        })?;
        Ok(())
    }

    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let far_future = i64::MAX / 2;
        self.with_seq_queue_conn("persist", key, |conn| {
            sql_query(
                "UPDATE seq_queue SET expires_at = $1 WHERE partition_key = $2 AND app_id = $3",
            )
            .bind::<BigInt, _>(far_future)
            .bind::<Text, _>(&pk)
            .bind::<BigInt, _>(key.app_id())
            .execute(conn)
        })?;
        Ok(())
    }

    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.count(key).map(|count| count > 0)
    }
}

impl CleanupTaskStore for DieselPgUpdatesBackend {
    fn save_task(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        self.save_task_internal(task)
    }
    fn pending_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.pending_tasks_internal(shard_id, limit)
    }
    fn claim_pending(&self, task: &CleanupTask) -> Result<bool, UpdatesStorageError> {
        let mut conn = self.connection()?;
        super::cleanup_pg::claim_pending(&mut conn, task, unix_ts())
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg claim_pending: {e}")))
    }
    fn requeue_failed(
        &self,
        task: &CleanupTask,
        max_retries: i32,
    ) -> Result<bool, UpdatesStorageError> {
        let mut conn = self.connection()?;
        super::cleanup_pg::requeue_failed(&mut conn, task, max_retries)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg requeue_failed: {e}")))
    }
    fn update_status(
        &self,
        id: &str,
        status: TaskStatus,
        error_message: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        let now = unix_ts();
        let started_at: Option<i64> = if status == TaskStatus::Running {
            Some(now)
        } else {
            None
        };
        let completed_at: Option<i64> = if status == TaskStatus::Completed {
            Some(now)
        } else {
            None
        };
        let mut conn = self.connection()?;
        sql_query(
            "UPDATE cleanup_tasks \
             SET status = $1, \
                 error_message = $2, \
                 started_at = COALESCE($3, started_at), \
                 completed_at = COALESCE($4, completed_at) \
             WHERE id = $5",
        )
        .bind::<Text, _>(status_to_str(status))
        .bind::<Nullable<Text>, _>(&error_message)
        .bind::<Nullable<BigInt>, _>(started_at)
        .bind::<Nullable<BigInt>, _>(completed_at)
        .bind::<Text, _>(id)
        .execute(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg update_status: {}", e)))?;
        Ok(())
    }

    fn delete_task(&self, id: &str) -> Result<(), UpdatesStorageError> {
        let mut conn = self.connection()?;
        sql_query("DELETE FROM cleanup_tasks WHERE id = $1")
            .bind::<Text, _>(id)
            .execute(&mut conn)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg delete_task: {}", e)))?;
        Ok(())
    }

    fn get_by_id(&self, id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let rows: Vec<CleanupTaskRow> = sql_query(
            "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
             FROM cleanup_tasks \
             WHERE id = $1",
        )
        .bind::<Text, _>(id)
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg get_by_id: {}", e)))?;
        Ok(rows.into_iter().next().and_then(|row| {
            let partition = UpdatePartitionKey::from_db_key(&row.partition_key)?;
            Some(CleanupTask {
                id: row.id,
                partition,
                task_type: task_type_from_str(&row.task_type),
                status: status_from_str(&row.status),
                shard_id: row.shard_id,
                parameters: row.parameters,
                retry_count: row.retry_count,
                created_at: row.created_at,
                scheduled_at: row.scheduled_at.unwrap_or(0),
                started_at: row.started_at,
                completed_at: row.completed_at,
                error_message: row.error_message,
            })
        }))
    }

    fn count_by_status(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let rows: Vec<CounterValueRow> = sql_query(
            "SELECT COUNT(*)::BIGINT AS counter_value \
             FROM cleanup_tasks \
             WHERE shard_id = $1 AND status = $2",
        )
        .bind::<diesel::sql_types::Int4, _>(shard_id)
        .bind::<Text, _>(status_to_str(status))
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg count_by_status: {}", e)))?;
        Ok(rows
            .first()
            .map(|row| row.counter_value as u64)
            .unwrap_or(0))
    }

    fn get_failed_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let rows: Vec<CleanupTaskRow> = sql_query(
            "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
             FROM cleanup_tasks \
             WHERE shard_id = $1 AND status = $2 \
             ORDER BY created_at ASC, id ASC \
             LIMIT $3",
        )
        .bind::<diesel::sql_types::Int4, _>(shard_id)
        .bind::<Text, _>(status_to_str(TaskStatus::Failed))
        .bind::<BigInt, _>(limit.max(1) as i64)
        .load(&mut conn)
        .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg get_failed_tasks: {}", e)))?;
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let partition = UpdatePartitionKey::from_db_key(&row.partition_key)?;
                Some(CleanupTask {
                    id: row.id,
                    partition,
                    task_type: task_type_from_str(&row.task_type),
                    status: status_from_str(&row.status),
                    shard_id: row.shard_id,
                    parameters: row.parameters,
                    retry_count: row.retry_count,
                    created_at: row.created_at,
                    scheduled_at: row.scheduled_at.unwrap_or(0),
                    started_at: row.started_at,
                    completed_at: row.completed_at,
                    error_message: row.error_message,
                })
            })
            .collect())
    }

    fn delete_completed_before(&self, before_ts: i64) -> Result<u64, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let affected_rows =
            sql_query("DELETE FROM cleanup_tasks WHERE status = $1 AND completed_at < $2")
                .bind::<Text, _>(status_to_str(TaskStatus::Completed))
                .bind::<BigInt, _>(before_ts)
                .execute(&mut conn)
                .map_err(|e| {
                    UpdatesStorageError::QueryFailed(format!("pg delete_completed_before: {}", e))
                })?;
        Ok(affected_rows as u64)
    }

    fn update_shard_id(&self, id: &str, shard_id: i32) -> Result<(), UpdatesStorageError> {
        let mut conn = self.connection()?;
        sql_query("UPDATE cleanup_tasks SET shard_id = $1 WHERE id = $2")
            .bind::<diesel::sql_types::Int4, _>(shard_id)
            .bind::<Text, _>(id)
            .execute(&mut conn)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg update_shard_id: {}", e)))?;
        Ok(())
    }
}

impl DevicePushProgress for DieselPgUpdatesBackend {
    fn get_last_pushed_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.get_last_pushed_seq_internal(key)
    }
    fn set_last_pushed_seq(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.set_last_pushed_seq_internal(key, seq)
    }
    fn delete_progress(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let mut conn = self.connection()?;
        sql_query("DELETE FROM push_progress WHERE partition_key = $1")
            .bind::<Text, _>(&pk)
            .execute(&mut conn)
            .map_err(|e| UpdatesStorageError::QueryFailed(format!("pg delete_progress: {}", e)))?;
        Ok(())
    }
}

impl DeliveryMsgIdMapStore for DieselPgUpdatesBackend {
    fn put_mapping(&self, mapping: DeliveryMsgIdMapping) -> Result<(), UpdatesStorageError> {
        self.put_receipt(mapping.into())
    }

    fn put_receipt(&self, receipt: DeliveryMsgIdReceipt) -> Result<(), UpdatesStorageError> {
        let mapping = receipt.mapping;
        let mut conn = self.connection()?;
        sql_query(
            "INSERT INTO delivery_msg_id_map \
            (app_id, user_id, device_id, msg_id, delivery_seq, delivery_seq_start, created_at, expires_at) \
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
            ON CONFLICT (app_id, user_id, device_id, msg_id) DO UPDATE SET \
            delivery_seq = excluded.delivery_seq, \
            delivery_seq_start = excluded.delivery_seq_start, \
            created_at = excluded.created_at, \
            expires_at = excluded.expires_at",
        )
        .bind::<BigInt, _>(mapping.app_id)
        .bind::<BigInt, _>(mapping.user_id)
        .bind::<BigInt, _>(mapping.device_id)
        .bind::<BigInt, _>(mapping.msg_id)
        .bind::<BigInt, _>(mapping.delivery_seq)
        .bind::<Nullable<BigInt>, _>(receipt.delivery_seq_start)
        .bind::<BigInt, _>(mapping.created_at)
        .bind::<BigInt, _>(mapping.expires_at)
        .execute(&mut conn)
        .map_err(|e| {
            UpdatesStorageError::QueryFailed(format!("pg put delivery msg_id mapping: {e}"))
        })?;
        Ok(())
    }

    fn get_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<Option<DeliveryMsgIdMapping>, UpdatesStorageError> {
        self.get_receipt(app_id, user_id, device_id, msg_id)
            .map(|receipt| receipt.map(|row| row.mapping))
    }

    fn get_receipt(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<Option<DeliveryMsgIdReceipt>, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let rows: Vec<DeliveryMsgIdMappingRow> = sql_query(
            "SELECT app_id, user_id, device_id, msg_id, delivery_seq, delivery_seq_start, created_at, expires_at \
            FROM delivery_msg_id_map \
            WHERE app_id = $1 AND user_id = $2 AND device_id = $3 AND msg_id = $4",
        )
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<BigInt, _>(device_id)
        .bind::<BigInt, _>(msg_id)
        .load(&mut conn)
        .map_err(|e| {
            UpdatesStorageError::QueryFailed(format!("pg get delivery msg_id mapping: {e}"))
        })?;

        let Some(mapping) = rows
            .into_iter()
            .next()
            .map(delivery_msg_id_mapping_from_row)
        else {
            return Ok(None);
        };
        if mapping.mapping.is_expired_at(unix_ts()) {
            self.delete_mapping(app_id, user_id, device_id, msg_id)?;
            return Ok(None);
        }
        Ok(Some(mapping))
    }

    fn delete_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<(), UpdatesStorageError> {
        let mut conn = self.connection()?;
        sql_query(
            "DELETE FROM delivery_msg_id_map \
            WHERE app_id = $1 AND user_id = $2 AND device_id = $3 AND msg_id = $4",
        )
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<BigInt, _>(device_id)
        .bind::<BigInt, _>(msg_id)
        .execute(&mut conn)
        .map_err(|e| {
            UpdatesStorageError::QueryFailed(format!("pg delete delivery msg_id mapping: {e}"))
        })?;
        Ok(())
    }

    fn delete_expired_mappings(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let mut conn = self.connection()?;
        let affected = sql_query("DELETE FROM delivery_msg_id_map WHERE expires_at <= $1")
            .bind::<BigInt, _>(now_unix_seconds)
            .execute(&mut conn)
            .map_err(|e| {
                UpdatesStorageError::QueryFailed(format!("pg gc delivery msg_id mapping: {e}"))
            })?;
        Ok(affected as u64)
    }
}

// ─── 辅助函数 ─────────────────────────────────────────────────

fn unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn delivery_msg_id_mapping_from_row(row: DeliveryMsgIdMappingRow) -> DeliveryMsgIdReceipt {
    DeliveryMsgIdReceipt {
        delivery_seq_start: row.delivery_seq_start,
        mapping: DeliveryMsgIdMapping {
            app_id: row.app_id,
            user_id: row.user_id,
            device_id: row.device_id,
            msg_id: row.msg_id,
            delivery_seq: row.delivery_seq,
            created_at: row.created_at,
            expires_at: row.expires_at,
        },
    }
}

fn pts_row_to_message(row: PtsMessageRow) -> Result<UpdateMessage, UpdatesStorageError> {
    decode_uk_update(&row.message_data).map(|update| UpdateMessage {
        app_id: row.app_id,
        channel_id: None,
        user_id: row.user_id,
        device_id: row.device_id,
        pts: row.pts,
        qts: 0,
        seq: row.seq,
        event_id: row.event_id,
        update,
        pts_count: row.pts_count.unwrap_or(if row.pts > 0 { 1 } else { 0 }),
        qts_count: row.qts_count.unwrap_or(0),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    })
}

fn qts_row_to_message(row: QtsMessageRow) -> Result<UpdateMessage, UpdatesStorageError> {
    decode_uk_update(&row.message_data).map(|update| UpdateMessage {
        app_id: row.app_id,
        channel_id: None,
        user_id: row.user_id,
        device_id: row.device_id,
        pts: 0,
        qts: row.qts,
        seq: row.seq,
        event_id: None,
        update,
        pts_count: row.pts_count.unwrap_or(0),
        qts_count: row.qts_count.unwrap_or(if row.qts > 0 { 1 } else { 0 }),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    })
}

fn channel_row_to_message(row: ChannelMessageRow) -> Result<UpdateMessage, UpdatesStorageError> {
    decode_uk_update(&row.message_data).map(|update| UpdateMessage {
        app_id: row.app_id,
        channel_id: Some(row.channel_id),
        user_id: 0,
        device_id: row.device_id,
        pts: row.pts,
        qts: 0,
        seq: row.seq,
        event_id: None,
        update,
        pts_count: row.pts_count.unwrap_or(if row.pts > 0 { 1 } else { 0 }),
        qts_count: row.qts_count.unwrap_or(0),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    })
}

fn seq_row_to_message(row: SeqQueueRow) -> Result<UpdateMessage, UpdatesStorageError> {
    decode_uk_update(&row.message_data).map(|update| UpdateMessage {
        app_id: row.app_id,
        channel_id: None,
        user_id: row.user_id,
        device_id: row.device_id,
        pts: 0,
        qts: 0,
        seq: row.seq,
        event_id: None,
        update,
        pts_count: row.pts_count.unwrap_or(0),
        qts_count: row.qts_count.unwrap_or(0),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    })
}

fn encode_uk_update(update: &UkUpdate) -> Vec<u8> {
    update.encode_to_vec()
}

fn decode_uk_update(raw: &[u8]) -> Result<UkUpdate, UpdatesStorageError> {
    UkUpdate::decode(raw)
        .map_err(|err| UpdatesStorageError::Codec(format!("decode UkUpdate payload failed: {err}")))
}

fn task_type_to_str(t: CleanupTaskType) -> &'static str {
    match t {
        CleanupTaskType::PtsTimeCleanup => "pts_time",
        CleanupTaskType::PtsCountCleanup => "pts_count",
        CleanupTaskType::QtsConfirmedCleanup => "qts_confirmed",
        CleanupTaskType::QtsDeviceLogout => "qts_device_logout",
        CleanupTaskType::ChannelActiveCleanup => "channel_active",
        CleanupTaskType::ChannelInactiveCleanup => "channel_inactive",
        CleanupTaskType::SeqOverflowCleanup => "seq_overflow",
        CleanupTaskType::UserDeletedCleanup => "user_deleted",
        CleanupTaskType::ChannelDeletedCleanup => "channel_deleted",
        CleanupTaskType::EventDedupExpiredCleanup => "event_dedup_expired",
    }
}

fn task_type_from_str(s: &str) -> CleanupTaskType {
    match s {
        "pts_time" => CleanupTaskType::PtsTimeCleanup,
        "pts_count" => CleanupTaskType::PtsCountCleanup,
        "qts_confirmed" => CleanupTaskType::QtsConfirmedCleanup,
        "qts_device_logout" => CleanupTaskType::QtsDeviceLogout,
        "channel_active" => CleanupTaskType::ChannelActiveCleanup,
        "channel_inactive" => CleanupTaskType::ChannelInactiveCleanup,
        "seq_overflow" => CleanupTaskType::SeqOverflowCleanup,
        "user_deleted" => CleanupTaskType::UserDeletedCleanup,
        "channel_deleted" => CleanupTaskType::ChannelDeletedCleanup,
        "event_dedup_expired" => CleanupTaskType::EventDedupExpiredCleanup,
        _ => CleanupTaskType::PtsTimeCleanup,
    }
}

fn status_to_str(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Pending => "pending",
        TaskStatus::Running => "running",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
    }
}

fn status_from_str(s: &str) -> TaskStatus {
    match s {
        "pending" => TaskStatus::Pending,
        "running" => TaskStatus::Running,
        "completed" => TaskStatus::Completed,
        "failed" => TaskStatus::Failed,
        _ => TaskStatus::Pending,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_type_roundtrip() {
        for t in [
            CleanupTaskType::PtsTimeCleanup,
            CleanupTaskType::PtsCountCleanup,
            CleanupTaskType::QtsConfirmedCleanup,
            CleanupTaskType::QtsDeviceLogout,
            CleanupTaskType::ChannelActiveCleanup,
            CleanupTaskType::ChannelInactiveCleanup,
            CleanupTaskType::SeqOverflowCleanup,
            CleanupTaskType::UserDeletedCleanup,
            CleanupTaskType::EventDedupExpiredCleanup,
        ] {
            assert_eq!(task_type_from_str(task_type_to_str(t)), t);
        }
    }

    #[test]
    fn task_status_roundtrip() {
        for s in [
            TaskStatus::Pending,
            TaskStatus::Running,
            TaskStatus::Completed,
            TaskStatus::Failed,
        ] {
            assert_eq!(status_from_str(status_to_str(s)), s);
        }
    }

    #[test]
    fn diesel_pg_backend_implements_delivery_msg_id_map_store_trait() {
        fn assert_delivery_msg_id_map_store<
            T: crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore,
        >() {
        }

        assert_delivery_msg_id_map_store::<DieselPgUpdatesBackend>();
    }

    #[test]
    fn diesel_pg_message_rows_restore_four_layer_fields() {
        let pts_row = PtsMessageRow {
            pts: 100,
            app_id: 9,
            user_id: 42,
            device_id: 7,
            seq: 100,
            message_data: encode_uk_update(&UkUpdate { kind: None }),
            pts_count: Some(3),
            qts_count: Some(0),
            target_device_id: Some(7),
            account_seq: Some(11),
            delivery_seq: Some(13),
            event_id: Some("evt-100".to_string()),
        };
        let qts_row = QtsMessageRow {
            qts: 200,
            app_id: 9,
            user_id: 42,
            device_id: 7,
            seq: 200,
            message_data: encode_uk_update(&UkUpdate { kind: None }),
            pts_count: Some(0),
            qts_count: Some(4),
            target_device_id: Some(7),
            account_seq: Some(12),
            delivery_seq: Some(14),
        };
        let channel_row = ChannelMessageRow {
            pts: 300,
            app_id: 9,
            channel_id: 99,
            device_id: 7,
            seq: 300,
            message_data: encode_uk_update(&UkUpdate { kind: None }),
            pts_count: Some(5),
            qts_count: Some(0),
            target_device_id: Some(7),
            account_seq: Some(13),
            delivery_seq: Some(15),
        };
        let seq_row = SeqQueueRow {
            _id: 1,
            seq: 400,
            app_id: 9,
            user_id: 42,
            device_id: 7,
            message_data: encode_uk_update(&UkUpdate { kind: None }),
            pts_count: Some(0),
            qts_count: Some(0),
            target_device_id: Some(7),
            account_seq: Some(14),
            delivery_seq: Some(400),
        };

        let pts = pts_row_to_message(pts_row).unwrap();
        assert_eq!(pts.pts_count, 3);
        assert_eq!(pts.qts_count, 0);
        assert_eq!(pts.target_device_id, Some(7));
        assert_eq!(pts.account_seq, Some(11));
        assert_eq!(pts.delivery_seq, Some(13));
        assert_eq!(pts.event_id.as_deref(), Some("evt-100"));

        let qts = qts_row_to_message(qts_row).unwrap();
        assert_eq!(qts.pts_count, 0);
        assert_eq!(qts.qts_count, 4);
        assert_eq!(qts.target_device_id, Some(7));
        assert_eq!(qts.account_seq, Some(12));
        assert_eq!(qts.delivery_seq, Some(14));

        let channel = channel_row_to_message(channel_row).unwrap();
        assert_eq!(channel.pts_count, 5);
        assert_eq!(channel.qts_count, 0);
        assert_eq!(channel.target_device_id, Some(7));
        assert_eq!(channel.account_seq, Some(13));
        assert_eq!(channel.delivery_seq, Some(15));

        let seq = seq_row_to_message(seq_row).unwrap();
        assert_eq!(seq.pts_count, 0);
        assert_eq!(seq.qts_count, 0);
        assert_eq!(seq.target_device_id, Some(7));
        assert_eq!(seq.account_seq, Some(14));
        assert_eq!(seq.delivery_seq, Some(400));
    }
}
