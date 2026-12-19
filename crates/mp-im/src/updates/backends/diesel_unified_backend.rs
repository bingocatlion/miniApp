//! PostgreSQL storage for the production Updates backend.

use std::sync::Arc;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::r2d2::{ConnectionManager, Pool, PooledConnection};
use diesel::sql_types::{Array, BigInt, Bool, Int4, Nullable, Text, Uuid as SqlUuid};
use diesel::{sql_query, Connection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::UkUpdate;
use prost::Message as ProstMessage;
use uuid::Uuid;

use diesel::connection::SimpleConnection;

use diesel::pg::PgConnection as DbConnection;

use super::journal_pg;
use crate::push::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStatus, ExternalPushFailureStore,
    ExternalPushRetryOutcome, CANONICAL_DM_RETRY_PREFIX,
};
use crate::tenancy;
use crate::updates::config::UpdatesPoolConfig;
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use crate::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapStore, DeliveryMsgIdMapping, DeliveryMsgIdReceipt,
};
use crate::updates::traits::event_dedup::{event_dedup_expiry, EventDedupStore};
use crate::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use crate::updates::traits::push_progress::DevicePushProgress;
use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, PushNotification, PushType, TaskStatus, UpdateMessage,
    UpdatePartitionKey, UpdatesEvent, UpdatesStorageError, WritePtsResult,
};
use crate::updates::write::build_account_pts_message;
use crate::updates::write::seq_deliverer::{
    delivery_seq_start, device_seq_batch_len, prepare_device_seq, SeqDeliverOutput,
};

// ─── 连接池类型别名 ──────────────────────────────────────────

type UnifiedPool = Pool<ConnectionManager<DbConnection>>;
type UnifiedPooledConn = PooledConnection<ConnectionManager<DbConnection>>;

type PayloadSqlType = diesel::sql_types::Bytea;

const LEGACY_SEQ_COUNTERS_TABLE: &str = "seq_counters";
/// Table of per-account delivery order counters.
pub const ACCOUNT_SEQ_COUNTERS_TABLE: &str = "account_seq_counters";
/// Table of the per-partition pts counters.
pub const PTS_COUNTERS_TABLE: &str = "pts_counters";
const DELIVERY_SEQ_COUNTERS_TABLE: &str = "delivery_seq_counters";
const ENSURE_SCHEMA_ADVISORY_LOCK_ID: i64 = 7_202_606_300_001;

#[derive(Debug, thiserror::Error)]
enum ScopedUpdatesWriteError {
    #[error("app_id {0} is not bound to a tenant")]
    UnboundApp(i64),
    #[error(transparent)]
    Database(#[from] diesel::result::Error),
}

// ─── Row 映射 ─────────────────────────────────────────────────

#[derive(Debug, QueryableByName)]
struct CounterValueRow {
    #[diesel(sql_type = BigInt)]
    counter_value: i64,
}

#[derive(QueryableByName)]
pub(crate) struct PendingDeviceSeqNotification {
    #[diesel(sql_type = Text)]
    pub(crate) event_id: String,
    #[diesel(sql_type = Text)]
    pub(crate) device_seq_partition: String,
}

#[derive(QueryableByName)]
struct DeviceSeqNotificationRange {
    #[diesel(sql_type = BigInt)]
    device_seq_first: i64,
    #[diesel(sql_type = BigInt)]
    device_seq_last: i64,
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
    #[diesel(sql_type = PayloadSqlType)]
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
    #[diesel(sql_type = PayloadSqlType)]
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
    #[diesel(sql_type = Nullable<Text>)]
    event_id: Option<String>,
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
    #[diesel(sql_type = PayloadSqlType)]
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
    #[diesel(sql_type = Nullable<Text>)]
    event_id: Option<String>,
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
    #[diesel(sql_type = PayloadSqlType)]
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
    #[diesel(sql_type = Nullable<Text>)]
    event_id: Option<String>,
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
    #[diesel(sql_type = Int4)]
    shard_id: i32,
    #[diesel(sql_type = Text)]
    parameters: String,
    #[diesel(sql_type = Int4)]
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

#[derive(Debug, QueryableByName)]
struct ExternalPushFailureRow {
    #[diesel(sql_type = Text)]
    failure_id: String,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    device_id: Option<i64>,
    #[diesel(sql_type = Text)]
    device_ids: String,
    #[diesel(sql_type = Text)]
    push_type: String,
    #[diesel(sql_type = Text)]
    provider: String,
    #[diesel(sql_type = Text)]
    provider_error: String,
    #[diesel(sql_type = Nullable<Text>)]
    event_id_or_msg_id: Option<String>,
    #[diesel(sql_type = Int4)]
    attempt_count: i32,
    #[diesel(sql_type = BigInt)]
    first_failed_at: i64,
    #[diesel(sql_type = BigInt)]
    last_failed_at: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    next_retry_at: Option<i64>,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Nullable<Text>)]
    last_error: Option<String>,
    #[diesel(sql_type = Text)]
    next_retry_at_or_status: String,
    #[diesel(sql_type = Nullable<Text>)]
    endpoint_identity: Option<String>,
}

// ─── DDL（按后端方言）────────────────────────────────────────

const COUNTER_TABLE_DDL_TEMPLATE: &str = "CREATE TABLE IF NOT EXISTS {TABLE} (\
    partition_key TEXT PRIMARY KEY, \
    shard_id INT NOT NULL DEFAULT 0, \
    counter_value BIGINT NOT NULL DEFAULT 0, \
    deleted_value BIGINT NOT NULL DEFAULT 0, \
    confirmed_value BIGINT NOT NULL DEFAULT 0, \
    last_update_time BIGINT NOT NULL DEFAULT 0\
)";

fn counter_ddl(table: &str) -> String {
    COUNTER_TABLE_DDL_TEMPLATE.replace("{TABLE}", table)
}

fn message_table_ddl(table: &str, counter_col: &str) -> String {
    let blob = "BYTEA";

    let pk_text = "TEXT";

    // For channel messages, the second-column name might be user_id or channel_id.
    // We always use the same column set; the channel_id column is handled at query time.
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\
            partition_key {pk_text} NOT NULL, \
            {counter_col} BIGINT NOT NULL, \
            app_id BIGINT NOT NULL, \
            user_id BIGINT NOT NULL DEFAULT 0, \
            channel_id BIGINT NOT NULL DEFAULT 0, \
            device_id BIGINT NOT NULL DEFAULT 0, \
            seq BIGINT NOT NULL DEFAULT 0, \
            message_data {blob} NOT NULL, \
            pts_count INT NULL, \
            qts_count INT NULL, \
            target_device_id BIGINT NULL, \
            account_seq BIGINT NULL, \
            delivery_seq BIGINT NULL, \
            event_id {pk_text} NULL, \
            created_at BIGINT NOT NULL, \
            PRIMARY KEY (partition_key, {counter_col})\
        )"
    )
}

fn seq_queue_ddl() -> String {
    let auto_id = "BIGSERIAL PRIMARY KEY";

    let blob = "BYTEA";

    let pk_text = "TEXT";

    format!(
        "CREATE TABLE IF NOT EXISTS seq_queue (\
            id {auto_id}, \
            partition_key {pk_text} NOT NULL, \
            seq BIGINT NOT NULL, \
            app_id BIGINT NOT NULL, \
            user_id BIGINT NOT NULL, \
            device_id BIGINT NOT NULL DEFAULT 0, \
            message_data {blob} NOT NULL, \
            pts_count INT NULL, \
            qts_count INT NULL, \
            target_device_id BIGINT NULL, \
            account_seq BIGINT NULL, \
            delivery_seq BIGINT NULL, \
            event_id {pk_text} NULL, \
            expires_at BIGINT NOT NULL, \
            created_at BIGINT NOT NULL\
        )"
    )
}

fn event_id_column_ddl(table: &str) -> String {
    format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS event_id TEXT NULL")
}

fn cleanup_tasks_ddl() -> String {
    let pk_text = "TEXT";

    format!(
        "CREATE TABLE IF NOT EXISTS cleanup_tasks (\
            id {pk_text} PRIMARY KEY, \
            partition_key {pk_text} NOT NULL, \
            task_type {pk_text} NOT NULL, \
            status {pk_text} NOT NULL, \
            shard_id INT NOT NULL DEFAULT 0, \
            parameters {pk_text} NOT NULL DEFAULT '', \
            retry_count INT NOT NULL DEFAULT 0, \
            created_at BIGINT NOT NULL, \
            scheduled_at BIGINT NULL, \
            started_at BIGINT NULL, \
            completed_at BIGINT NULL, \
            error_message {pk_text} NULL\
        )"
    )
}

fn push_progress_ddl() -> String {
    let pk_text = "TEXT";

    format!(
        "CREATE TABLE IF NOT EXISTS push_progress (\
            partition_key {pk_text} PRIMARY KEY, \
            last_seq BIGINT NOT NULL DEFAULT 0, \
            updated_at BIGINT NOT NULL\
        )"
    )
}

fn delivery_msg_id_map_ddl() -> String {
    "CREATE TABLE IF NOT EXISTS delivery_msg_id_map (\
        app_id BIGINT NOT NULL, \
        user_id BIGINT NOT NULL, \
        device_id BIGINT NOT NULL, \
        msg_id BIGINT NOT NULL, \
        delivery_seq BIGINT NOT NULL, \
        created_at BIGINT NOT NULL, \
        expires_at BIGINT NOT NULL, \
        PRIMARY KEY (app_id, user_id, device_id, msg_id)\
    )"
    .to_string()
}

fn event_dedup_ddl() -> String {
    "CREATE TABLE IF NOT EXISTS event_dedup (\
        event_id TEXT PRIMARY KEY, \
        expires_at BIGINT NOT NULL, \
        created_at BIGINT NOT NULL\
    )"
    .to_string()
}

fn event_dedup_expires_at_index_ddl() -> String {
    "CREATE INDEX IF NOT EXISTS idx_event_dedup_expires_at ON event_dedup (expires_at)".to_string()
}

fn external_push_failures_ddl() -> String {
    let device_ids_type = "JSONB";

    let status_type = "TEXT";

    let due_index = "";

    let failure_id_column = "failure_id TEXT PRIMARY KEY,";

    format!(
        "CREATE TABLE IF NOT EXISTS external_push_failures ({} app_id BIGINT NOT NULL, \
        user_id BIGINT NOT NULL, \
        device_id BIGINT NULL, \
        device_ids {} NOT NULL, \
        push_type TEXT NOT NULL, \
        provider TEXT NOT NULL, \
        provider_error TEXT NOT NULL, \
        event_id_or_msg_id TEXT NULL, \
        attempt_count INT NOT NULL DEFAULT 0, \
        first_failed_at BIGINT NOT NULL, \
        last_failed_at BIGINT NOT NULL, \
        next_retry_at BIGINT NULL, \
        status {} NOT NULL, \
        last_error TEXT NULL, \
        next_retry_at_or_status TEXT NOT NULL, \
        endpoint_identity TEXT NULL{} )",
        failure_id_column, device_ids_type, status_type, due_index
    )
}

fn external_push_failures_due_index_ddl() -> String {
    {
        "CREATE INDEX IF NOT EXISTS idx_external_push_failures_due \
            ON external_push_failures(status, next_retry_at) \
            WHERE status IN ('pending', 'retrying')"
            .to_string()
    }
}

fn external_push_failures_scope_index_ddl() -> String {
    {
        "CREATE UNIQUE INDEX IF NOT EXISTS uq_external_push_failures_scope \
            ON external_push_failures(\
                app_id, \
                user_id, \
                COALESCE(device_id, 0), \
                push_type, \
                COALESCE(event_id_or_msg_id, 'none'), \
                provider\
            )"
        .to_string()
    }
}

// ─── 核心结构 ─────────────────────────────────────────────────

/// PostgreSQL Updates storage with one connection pool for the IM repositories.
#[derive(Debug, Clone)]
pub struct DieselUpdatesBackend {
    pool: UnifiedPool,
    seq_queue_ttl: Duration,
}

impl DieselUpdatesBackend {
    /// 从已有的连接池创建后端。
    pub fn new(pool: UnifiedPool, seq_queue_ttl: Duration) -> Self {
        Self {
            pool,
            seq_queue_ttl,
        }
    }

    /// 通过数据库 URL 和配置创建后端。
    pub fn from_url_with_config(
        database_url: &str,
        seq_queue_ttl: Duration,
        pool_config: &UpdatesPoolConfig,
    ) -> Result<Self, String> {
        let manager = ConnectionManager::<DbConnection>::new(database_url);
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
            .map_err(|err| format!("build unified pool failed: {err}"))?;
        let backend = Self {
            pool,
            seq_queue_ttl,
        };
        backend.ensure_schema()?;
        Ok(backend)
    }

    /// 快捷构建（使用默认配置）。
    pub fn from_url(database_url: &str) -> Result<Self, String> {
        Self::from_url_with_config(
            database_url,
            Duration::from_secs(300),
            &UpdatesPoolConfig::default(),
        )
    }

    /// Validates the migrated IM schema or initializes a legacy standalone schema.
    fn ensure_schema(&self) -> Result<(), String> {
        let mut conn = self
            .pool
            .get()
            .map_err(|e| format!("ensure_schema connection: {e}"))?;
        if Self::validate_migrated_schema(&mut conn)? {
            return Ok(());
        }
        {
            conn.batch_execute("BEGIN")
                .map_err(|e| format!("ensure_schema transaction begin failed: {e}"))?;
            if let Err(e) = sql_query("SELECT pg_advisory_xact_lock($1)")
                .bind::<BigInt, _>(ENSURE_SCHEMA_ADVISORY_LOCK_ID)
                .execute(&mut conn)
            {
                let _ = conn.batch_execute("ROLLBACK");
                return Err(format!("ensure_schema advisory lock failed: {e}"));
            }
        }

        let ddls = vec![
            counter_ddl("pts_counters"),
            counter_ddl(LEGACY_SEQ_COUNTERS_TABLE),
            counter_ddl(ACCOUNT_SEQ_COUNTERS_TABLE),
            counter_ddl(DELIVERY_SEQ_COUNTERS_TABLE),
            counter_ddl("qts_counters"),
            message_table_ddl("pts_messages", "pts"),
            message_table_ddl("qts_messages", "qts"),
            message_table_ddl("channel_pts_messages", "pts"),
            seq_queue_ddl(),
            event_id_column_ddl("pts_messages"),
            event_id_column_ddl("qts_messages"),
            event_id_column_ddl("channel_pts_messages"),
            event_id_column_ddl("seq_queue"),
            cleanup_tasks_ddl(),
            push_progress_ddl(),
            delivery_msg_id_map_ddl(),
            "ALTER TABLE delivery_msg_id_map ADD COLUMN IF NOT EXISTS delivery_seq_start BIGINT"
                .to_string(),
            event_dedup_ddl(),
            event_dedup_expires_at_index_ddl(),
            "ALTER TABLE event_dedup ADD COLUMN IF NOT EXISTS device_seq_partition TEXT, \
                ADD COLUMN IF NOT EXISTS device_seq_first BIGINT, \
                ADD COLUMN IF NOT EXISTS device_seq_last BIGINT, \
                ADD COLUMN IF NOT EXISTS device_seq_next_attempt BIGINT"
                .to_string(),
            "CREATE INDEX IF NOT EXISTS idx_event_dedup_device_seq_pending \
                ON event_dedup (device_seq_next_attempt, event_id) WHERE device_seq_partition IS NOT NULL"
                .to_string(),
            external_push_failures_ddl(),
            external_push_failures_due_index_ddl(),
            external_push_failures_scope_index_ddl(),
        ];
        for ddl in &ddls {
            if let Err(e) = conn.batch_execute(ddl) {
                let _ = conn.batch_execute("ROLLBACK");
                return Err(format!("ensure_schema DDL failed: {e}"));
            }
        }
        {
            conn.batch_execute("COMMIT")
                .map_err(|e| format!("ensure_schema transaction commit failed: {e}"))?;
        }
        Ok(())
    }

    /// Validates that every unqualified Updates relation resolves to its migrated IM table.
    fn validate_migrated_schema(conn: &mut DbConnection) -> Result<bool, String> {
        #[derive(QueryableByName)]
        struct MigrationCheck {
            #[diesel(sql_type = Nullable<Array<Text>>)]
            unavailable_tables: Option<Vec<String>>,
        }

        let tables = vec![
            "pts_counters",
            LEGACY_SEQ_COUNTERS_TABLE,
            ACCOUNT_SEQ_COUNTERS_TABLE,
            DELIVERY_SEQ_COUNTERS_TABLE,
            "qts_counters",
            "pts_messages",
            "qts_messages",
            "channel_pts_messages",
            "seq_queue",
            "cleanup_tasks",
            "push_progress",
            "delivery_msg_id_map",
            "event_dedup",
            "external_push_failures",
        ];
        let check: MigrationCheck = sql_query(
            "SELECT CASE WHEN to_regnamespace('ab_im') IS NOT NULL THEN ARRAY(
                SELECT name FROM unnest($1::text[]) AS names(name)
                WHERE to_regclass(format('ab_im.%I', name)) IS NULL
                   OR to_regclass(name) IS DISTINCT FROM to_regclass(format('ab_im.%I', name))
             ) END AS unavailable_tables",
        )
        .bind::<Array<Text>, _>(&tables)
        .get_result(conn)
        .map_err(|error| format!("check migrated Updates schema: {error}"))?;
        match check.unavailable_tables {
            None => Ok(false),
            Some(names) if names.is_empty() => Ok(true),
            Some(names) => Err(format!(
                "Updates requires the migrated ab_im tables in search_path; unavailable: {}",
                names.join(", ")
            )),
        }
    }

    fn connection(&self) -> Result<UnifiedPooledConn, UpdatesStorageError> {
        let mut conn = self
            .pool
            .get()
            .map_err(|e| UpdatesStorageError::ConnectionPool(format!("unified pool: {e}")))?;
        let _ = &mut conn;
        Ok(conn)
    }

    /// Runs an operation on a pooled PostgreSQL connection.
    fn with_conn<T, F>(&self, op: &str, mut f: F) -> Result<T, UpdatesStorageError>
    where
        F: FnMut(&mut DbConnection) -> Result<T, diesel::result::Error>,
    {
        {
            let mut conn = self.connection()?;
            f(&mut conn).map_err(|e| UpdatesStorageError::QueryFailed(format!("{op}: {e}")))
        }
    }

    /// Limits cross-tenant push queue access to transactions that scan or update retry jobs.
    fn with_push_retry_conn<T, F>(&self, op: &str, f: F) -> Result<T, UpdatesStorageError>
    where
        F: FnOnce(&mut DbConnection) -> Result<T, diesel::result::Error>,
    {
        #[derive(QueryableByName)]
        struct RetryTableScope {
            #[diesel(sql_type = Bool)]
            platform: bool,
        }

        let mut conn = self.connection()?;
        conn.transaction::<_, diesel::result::Error, _>(|conn| {
            let scope: RetryTableScope = sql_query(
                "SELECT coalesce(to_regclass('external_push_failures')
                    = to_regclass('ab_im.external_push_failures'), false) AS platform",
            )
            .get_result(conn)?;
            if scope.platform {
                tenancy::enter_im_worker_role(conn)?;
            }
            f(conn)
        })
        .map_err(|error| UpdatesStorageError::QueryFailed(format!("{op}: {error}")))
    }

    fn update_external_push_failure_terminal_state(
        &self,
        failure_key: &str,
        status: ExternalPushFailureStatus,
        last_error: Option<&str>,
        next_retry_at_or_status: &str,
    ) -> Result<(), UpdatesStorageError> {
        let status_text = external_push_status_to_store(status);
        let sql = "UPDATE external_push_failures \
            SET status = $1, next_retry_at = NULL, last_error = $2, next_retry_at_or_status = $3 \
            WHERE failure_id = $4";

        self.with_push_retry_conn("update_external_push_failure_terminal_state", |conn| {
            sql_query(sql)
                .bind::<Text, _>(status_text)
                .bind::<Nullable<Text>, _>(last_error)
                .bind::<Text, _>(next_retry_at_or_status)
                .bind::<Text, _>(failure_key)
                .execute(conn)?;
            Ok(())
        })
    }

    /// Lists due canonical private-message jobs for this gateway's configured tenant and app pairs.
    pub fn list_due_plain_dm_retries(
        &self,
        now: i64,
        limit: usize,
        hosts: &[(Uuid, i64)],
        allow_browser: bool,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        self.list_due_push_retries(now, limit, Some(hosts), allow_browser)
    }

    /// Shares ordering and lease eligibility across the compatible and standalone consumers.
    fn list_due_push_retries(
        &self,
        now: i64,
        limit: usize,
        hosts: Option<&[(Uuid, i64)]>,
        allow_browser: bool,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut sql = sql_query(
            "SELECT failure_id, app_id, user_id, device_id, device_ids::text AS device_ids, \
                push_type, provider, provider_error, event_id_or_msg_id, attempt_count, \
                first_failed_at, last_failed_at, next_retry_at, status, last_error, \
                next_retry_at_or_status, endpoint_identity FROM external_push_failures \
             WHERE ((status = 'pending' AND (next_retry_at IS NULL OR next_retry_at <= $1)) \
                 OR (status = 'retrying' AND next_retry_at <= $1))",
        )
        .into_boxed::<diesel::pg::Pg>()
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(limit);
        if let Some(hosts) = hosts {
            let (tenants, apps): (Vec<_>, Vec<_>) = hosts.iter().copied().unzip();
            sql = sql
                .sql(
                    " AND starts_with(event_id_or_msg_id, $5) AND EXISTS ( \
                          SELECT 1 FROM unnest($3::uuid[], $4::bigint[]) AS host(tenant_id, app_id) \
                          WHERE host.tenant_id = external_push_failures.tenant_id \
                            AND host.app_id = external_push_failures.app_id)",
                )
                .bind::<Array<SqlUuid>, _>(tenants)
                .bind::<Array<BigInt>, _>(apps)
                .bind::<Text, _>(CANONICAL_DM_RETRY_PREFIX);
        }
        if !allow_browser {
            sql = sql.sql(" AND provider <> 'web-push'");
        }
        let rows = self.with_push_retry_conn("list_due_external_push_failures", |conn| {
            sql.sql(" ORDER BY COALESCE(next_retry_at, first_failed_at), failure_id LIMIT $2")
                .load(conn)
        })?;
        rows.into_iter().map(external_push_row_to_record).collect()
    }

    // ─── Counter Internals ────────────────────────────────────

    fn next_counter(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        self.with_conn(&format!("next_counter({table})"), |conn| {
            next_counter_on(conn, table, key)
        })
    }

    fn current_counter(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let query = format!("SELECT counter_value FROM {table} WHERE partition_key = $1");

        self.with_conn(&format!("current_counter({table})"), |conn| {
            let rows: Vec<CounterValueRow> = sql_query(&query).bind::<Text, _>(&pk).load(conn)?;
            Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
        })
    }

    fn advance_counter(
        &self,
        table: &str,
        key: UpdatePartitionKey,
        delta: i64,
    ) -> Result<i64, UpdatesStorageError> {
        if delta <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "counter delta must be positive, got {delta}"
            )));
        }

        self.with_conn(&format!("advance_counter({table})"), |conn| {
            advance_counter_by_on(conn, table, key, delta)
        })
    }

    /// Advances a counter outside an existing transaction using the common SQL primitive.
    fn advance_counter_to(
        &self,
        table: &str,
        key: UpdatePartitionKey,
        target_value: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.with_conn(&format!("advance_counter_to({table})"), |conn| {
            advance_counter_to_on(conn, table, key, target_value)
        })
    }

    /// Allocates or advances account positions and appends their update before committing.
    pub(crate) fn persist_account_update(
        &self,
        position: WritePtsResult,
        count: i32,
        update: &UkUpdate,
    ) -> Result<UpdateMessage, UpdatesStorageError> {
        let WritePtsResult {
            app_id,
            user_id,
            device_id,
            pts,
            seq,
        } = position;
        let key = UpdatePartitionKey::User { app_id, user_id };
        self.with_conn("persist account Updates journal event", |conn| {
            journal_pg::in_app_transaction(conn, "pts_messages", app_id, |conn| {
                let pts = if pts > 0 {
                    advance_counter_to_on(conn, PTS_COUNTERS_TABLE, key, pts)?;
                    pts
                } else {
                    advance_counter_by_on(conn, PTS_COUNTERS_TABLE, key, i64::from(count))?
                };
                let seq = if seq > 0 {
                    seq
                } else {
                    next_counter_on(conn, ACCOUNT_SEQ_COUNTERS_TABLE, key)?
                };
                let message =
                    build_account_pts_message(app_id, user_id, device_id, pts, seq, update.clone());
                append_pts_message_on(conn, key, &message)?;
                Ok(message)
            })
        })
    }

    /// Commits a fixed-position journal event with its watermark and an optional dedup claim.
    pub(crate) fn apply_fixed_update(
        &self,
        key: UpdatePartitionKey,
        message: &UpdateMessage,
        expires_at: Option<i64>,
    ) -> Result<bool, UpdatesStorageError> {
        let table = match key {
            UpdatePartitionKey::User { .. } => "pts_messages",
            UpdatePartitionKey::Device { .. } => "qts_messages",
            UpdatePartitionKey::Channel { .. } | UpdatePartitionKey::Supergroup { .. } => {
                "channel_pts_messages"
            }
        };
        self.with_conn("apply fixed Updates journal event", |conn| {
            journal_pg::write_for_app(conn, table, key.app_id(), message.app_id, |conn| {
                if let (Some(event_id), Some(expires_at)) =
                    (message.event_id.as_deref(), expires_at)
                {
                    if !claim_event_on(conn, event_id, expires_at)? {
                        return Ok(false);
                    }
                }
                match key {
                    UpdatePartitionKey::User { .. } => {
                        advance_counter_to_on(conn, PTS_COUNTERS_TABLE, key, message.pts)?;
                        append_pts_message_on(conn, key, message)?;
                    }
                    UpdatePartitionKey::Device { .. } => {
                        advance_counter_to_on(conn, "qts_counters", key, message.qts)?;
                        append_qts_message_on(conn, key, message)?;
                    }
                    UpdatePartitionKey::Channel { .. } | UpdatePartitionKey::Supergroup { .. } => {
                        advance_counter_to_on(conn, PTS_COUNTERS_TABLE, key, message.pts)?;
                        append_channel_message_on(conn, key, message)?;
                    }
                }
                Ok(true)
            })
        })
    }

    // ─── PTS Message Store ────────────────────────────────────

    fn append_pts_message_internal(
        &self,
        key: UpdatePartitionKey,
        msg: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.with_conn("append_pts_message", |conn| {
            journal_pg::write_for_app(conn, "pts_messages", key.app_id(), msg.app_id, |conn| {
                append_pts_message_on(conn, key, &msg)
            })
        })
    }

    fn list_pts_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "SELECT pts, app_id, user_id, device_id, seq, message_data, \
                   pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
            FROM pts_messages WHERE partition_key = $1 AND app_id = $2 AND pts > $3 ORDER BY pts ASC";

        self.with_conn("list_pts_messages", |conn| {
            journal_pg::in_app_transaction(conn, "pts_messages", key.app_id(), |conn| {
                let rows: Vec<PtsMessageRow> = sql_query(sql)
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(key.app_id())
                    .bind::<BigInt, _>(from_pts)
                    .load(conn)?;
                Ok(rows.into_iter().map(pts_row_to_message).collect())
            })
        })
    }

    // ─── QTS Message Store ────────────────────────────────────

    fn append_qts_message_internal(
        &self,
        key: UpdatePartitionKey,
        msg: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.with_conn("append_qts_message", |conn| {
            journal_pg::write_for_app(conn, "qts_messages", key.app_id(), msg.app_id, |conn| {
                append_qts_message_on(conn, key, &msg)
            })
        })
    }

    fn list_qts_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "SELECT qts, app_id, user_id, device_id, seq, message_data, \
                   pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
            FROM qts_messages WHERE partition_key = $1 AND app_id = $2 AND qts > $3 ORDER BY qts ASC";

        self.with_conn("list_qts_messages", |conn| {
            journal_pg::in_app_transaction(conn, "qts_messages", key.app_id(), |conn| {
                let rows: Vec<QtsMessageRow> = sql_query(sql)
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(key.app_id())
                    .bind::<BigInt, _>(from_qts)
                    .load(conn)?;
                Ok(rows.into_iter().map(qts_row_to_message).collect())
            })
        })
    }

    // ─── Channel Message Store ────────────────────────────────

    fn append_channel_message_internal(
        &self,
        key: UpdatePartitionKey,
        msg: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.with_conn("append_channel_message", |conn| {
            journal_pg::write_for_app(
                conn,
                "channel_pts_messages",
                key.app_id(),
                msg.app_id,
                |conn| append_channel_message_on(conn, key, &msg),
            )
        })
    }

    fn list_channel_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "SELECT pts, app_id, channel_id, device_id, seq, message_data, \
                   pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
            FROM channel_pts_messages WHERE partition_key = $1 AND app_id = $2 AND pts > $3 ORDER BY pts ASC";

        self.with_conn("list_channel_messages", |conn| {
            journal_pg::in_app_transaction(conn, "channel_pts_messages", key.app_id(), |conn| {
                let rows: Vec<ChannelMessageRow> = sql_query(sql)
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(key.app_id())
                    .bind::<BigInt, _>(from_pts)
                    .load(conn)?;
                Ok(rows.into_iter().map(channel_row_to_message).collect())
            })
        })
    }

    // ─── Seq Queue ────────────────────────────────────────────

    /// Binds all partition-specific queue operations to the application's tenant.
    fn with_seq_queue_conn<T>(
        &self,
        op: &str,
        key: UpdatePartitionKey,
        mut operation: impl FnMut(&mut DbConnection) -> diesel::QueryResult<T>,
    ) -> Result<T, UpdatesStorageError> {
        self.with_conn(op, |conn| {
            journal_pg::in_app_transaction(conn, "seq_queue", key.app_id(), &mut operation)
        })
    }

    /// Claims the source event and reserves and stores an entire device batch in one transaction.
    pub(crate) fn persist_device_seq(
        &self,
        key: UpdatePartitionKey,
        date: i64,
        event_id: Option<&str>,
        updates: &[UkUpdate],
    ) -> Result<Option<SeqDeliverOutput>, UpdatesStorageError> {
        let UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } = key
        else {
            return Err(UpdatesStorageError::QueryFailed(
                "device sequence requires a device partition".into(),
            ));
        };
        let count = device_seq_batch_len(updates)?;
        self.with_seq_queue_conn("commit device sequence batch", key, |conn| {
            if let Some(id) = event_id {
                if !claim_event_on(conn, id, event_dedup_expiry())? {
                    return Ok(None);
                }
            }
            let seq = advance_counter_by_on(conn, DELIVERY_SEQ_COUNTERS_TABLE, key, count)?;
            let seq_start =
                delivery_seq_start(seq, count).ok_or(diesel::result::Error::RollbackTransaction)?;
            let output = prepare_device_seq(
                app_id,
                user_id,
                device_id,
                date,
                updates.to_vec(),
                seq_start,
                seq,
            );
            let now = unix_ts();
            let expires_at = now.saturating_add(self.seq_queue_ttl.as_secs() as i64);
            for message in &output.enqueued_messages {
                enqueue_seq_on(conn, key, message, now, expires_at)?;
            }
            if let Some(id) = event_id {
                sql_query(
                    "UPDATE event_dedup SET device_seq_partition = $2, device_seq_first = $3, \
                     device_seq_last = $4, device_seq_next_attempt = $5 WHERE event_id = $1",
                )
                .bind::<Text, _>(id)
                .bind::<Text, _>(key.to_db_key())
                .bind::<BigInt, _>(seq_start)
                .bind::<BigInt, _>(seq)
                .bind::<BigInt, _>(now)
                .execute(conn)?;
            }
            Ok(Some(output))
        })
    }

    /// Lists only source IDs and scopes, leaving queue payload reads tenant-scoped.
    pub(crate) fn pending_device_seq_notifications(
        &self,
        limit: i64,
    ) -> Result<Vec<PendingDeviceSeqNotification>, UpdatesStorageError> {
        self.with_conn("list pending device notifications", |conn| {
            sql_query(
                "SELECT event_id, device_seq_partition FROM event_dedup \
                 WHERE device_seq_partition IS NOT NULL AND expires_at > $1 \
                 AND device_seq_next_attempt <= $1 ORDER BY device_seq_next_attempt, event_id LIMIT $2",
            )
            .bind::<BigInt, _>(unix_ts())
            .bind::<BigInt, _>(limit)
            .load(conn)
        })
    }

    /// Delays a failed scope without blocking publication of other devices' notices.
    pub(crate) fn defer_device_seq_notification(
        &self,
        receipt: &PendingDeviceSeqNotification,
    ) -> Result<(), UpdatesStorageError> {
        self.with_conn("defer committed device notification", |conn| {
            let now = unix_ts();
            sql_query(
                "UPDATE event_dedup SET device_seq_next_attempt = $3 + 2 \
                 WHERE event_id = $1 AND device_seq_partition = $2 AND device_seq_next_attempt <= $3",
            )
            .bind::<Text, _>(&receipt.event_id)
            .bind::<Text, _>(&receipt.device_seq_partition)
            .bind::<BigInt, _>(now)
            .execute(conn)?;
            Ok(())
        })
    }

    /// Publishes the remaining rows of the original batch and clears its receipt only on success.
    pub(crate) fn notify_device_seq(
        &self,
        key: UpdatePartitionKey,
        event_id: &str,
        mut publish: impl FnMut(UpdatesEvent) -> Result<(), UpdatesStorageError>,
    ) -> Result<bool, UpdatesStorageError> {
        use diesel::OptionalExtension;

        let UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } = key
        else {
            return Err(UpdatesStorageError::QueryFailed(
                "device sequence requires a device partition".into(),
            ));
        };
        let partition = key.to_db_key();
        self.with_seq_queue_conn("publish device sequence notification", key, |conn| {
            let now = unix_ts();
            let range: Option<DeviceSeqNotificationRange> = sql_query(
                "SELECT device_seq_first, device_seq_last FROM event_dedup \
                 WHERE event_id = $1 AND device_seq_partition = $2 AND expires_at > $3 FOR UPDATE",
            )
            .bind::<Text, _>(event_id)
            .bind::<Text, _>(&partition)
            .bind::<BigInt, _>(now)
            .get_result(conn)
            .optional()?;
            let Some(range) = range else {
                return Ok(Ok(false));
            };
            let rows: Vec<SeqQueueRow> = sql_query(
                "SELECT id, seq, app_id, user_id, device_id, message_data, pts_count, qts_count, \
                        target_device_id, account_seq, delivery_seq, event_id FROM seq_queue \
                 WHERE partition_key = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4 \
                 AND delivery_seq BETWEEN $5 AND $6 AND expires_at > $7 \
                 ORDER BY delivery_seq, id LIMIT 1",
            )
            .bind::<Text, _>(&partition)
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(user_id)
            .bind::<BigInt, _>(device_id)
            .bind::<BigInt, _>(range.device_seq_first)
            .bind::<BigInt, _>(range.device_seq_last)
            .bind::<BigInt, _>(now)
            .load(conn)?;
            let message = seq_rows_to_messages(rows).into_iter().next();
            let published = message.is_some();
            if let Some(message) = message {
                let event = UpdatesEvent::PushNotification(PushNotification {
                    app_id,
                    user_id,
                    device_ids: vec![device_id],
                    push_type: PushType::DeviceSeqUpdate,
                    update_message: Some(message),
                    seq: Some(range.device_seq_last),
                });
                if let Err(error) = publish(event) {
                    return Ok(Err(error));
                }
            }
            sql_query(
                "UPDATE event_dedup SET device_seq_partition = NULL, device_seq_first = NULL, \
                 device_seq_last = NULL, device_seq_next_attempt = NULL WHERE event_id = $1",
            )
            .bind::<Text, _>(event_id)
            .execute(conn)?;
            Ok(Ok(published))
        })?
    }

    /// Writes already-positioned rows atomically within a single device partition.
    fn enqueue_batch_internal(
        &self,
        key: UpdatePartitionKey,
        messages: &[UpdateMessage],
    ) -> Result<(), UpdatesStorageError> {
        if messages.is_empty() {
            return Ok(());
        }
        let now = unix_ts();
        let expires_at = now.saturating_add(self.seq_queue_ttl.as_secs() as i64);
        self.with_seq_queue_conn("enqueue device rows", key, |conn| {
            for message in messages {
                if key.app_id() != message.app_id {
                    return Err(diesel::result::Error::NotFound);
                }
                enqueue_seq_on(conn, key, message, now, expires_at)?;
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

        {
            // PG: prune expired → CTE + FOR UPDATE SKIP LOCKED → DELETE + RETURNING
            self.with_seq_queue_conn("dequeue_batch", key, |conn| {
                sql_query("DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $3 AND expires_at <= $2")
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(now)
                    .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;

                let rows: Vec<SeqQueueRow> = sql_query(
                    "WITH dequeued AS ( \
                         SELECT id, seq, app_id, user_id, device_id, message_data, \
                                pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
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
                               seq_queue.account_seq, seq_queue.delivery_seq, seq_queue.event_id",
                )
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(limit)
                .bind::<BigInt, _>(key.app_id())
                .load(conn)?;

                Ok(seq_rows_to_messages(rows))
            })
        }
    }

    /// 全局 seq_queue 过期扫描清理。
    pub fn prune_expired_seq_queue_once(&self) -> Result<usize, UpdatesStorageError> {
        let now = unix_ts();
        let sql = "DELETE FROM seq_queue WHERE expires_at <= $1";

        self.with_conn("prune_seq_queue", |conn| {
            sql_query(sql).bind::<BigInt, _>(now).execute(conn)
        })
    }

    // ─── Cleanup Task Store ───────────────────────────────────

    fn save_task_internal(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        let pk = task.partition.to_db_key();

        let sql = "INSERT INTO cleanup_tasks \
            (id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message) \
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
            ON CONFLICT (id) DO NOTHING";

        self.with_conn("save_task", |conn| {
            sql_query(sql)
                .bind::<Text, _>(&task.id)
                .bind::<Text, _>(&pk)
                .bind::<Text, _>(task_type_to_str(task.task_type))
                .bind::<Text, _>(status_to_str(task.status))
                .bind::<Int4, _>(task.shard_id)
                .bind::<Text, _>(&task.parameters)
                .bind::<Int4, _>(task.retry_count)
                .bind::<BigInt, _>(task.created_at)
                .bind::<BigInt, _>(task.scheduled_at)
                .bind::<Nullable<BigInt>, _>(task.started_at)
                .bind::<Nullable<BigInt>, _>(task.completed_at)
                .bind::<Nullable<Text>, _>(&task.error_message)
                .execute(conn)?;
            Ok(())
        })
    }

    fn pending_tasks_internal(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let limit = limit.max(1) as i64;
        let sql = "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
            FROM cleanup_tasks WHERE status = $1 AND shard_id = $2 ORDER BY created_at ASC, id ASC LIMIT $3";

        self.with_conn("pending_tasks", |conn| {
            let rows: Vec<CleanupTaskRow> = sql_query(sql)
                .bind::<Text, _>(status_to_str(TaskStatus::Pending))
                .bind::<Int4, _>(shard_id)
                .bind::<BigInt, _>(limit)
                .load(conn)?;
            Ok(rows.into_iter().filter_map(cleanup_task_from_row).collect())
        })
    }

    // ─── Push Progress ────────────────────────────────────────

    fn get_last_pushed_seq_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "SELECT last_seq AS counter_value FROM push_progress WHERE partition_key = $1";

        self.with_conn("get_last_pushed_seq", |conn| {
            let rows: Vec<CounterValueRow> = sql_query(sql).bind::<Text, _>(&pk).load(conn)?;
            Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
        })
    }

    fn set_last_pushed_seq_internal(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();

        let sql = "INSERT INTO push_progress (partition_key, last_seq, updated_at) \
            VALUES ($1, $2, $3) \
            ON CONFLICT (partition_key) DO UPDATE SET \
            last_seq = GREATEST(push_progress.last_seq, excluded.last_seq), \
            updated_at = excluded.updated_at";

        self.with_conn("set_last_pushed_seq", |conn| {
            sql_query(sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(seq)
                .bind::<BigInt, _>(now)
                .execute(conn)?;
            Ok(())
        })
    }

    // ─── Counter Extended ─────────────────────────────────────

    fn reset_counter(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let sql = format!(
            "UPDATE {table} SET counter_value = 0, last_update_time = $1 WHERE partition_key = $2"
        );
        self.with_conn(&format!("reset_counter({table})"), |conn| {
            sql_query(&sql)
                .bind::<BigInt, _>(now)
                .bind::<Text, _>(&pk)
                .execute(conn)?;
            Ok(())
        })
    }

    fn get_deleted_value(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql =
            format!("SELECT deleted_value AS counter_value FROM {table} WHERE partition_key = $1");
        self.with_conn(&format!("get_deleted({table})"), |conn| {
            let rows: Vec<CounterValueRow> = sql_query(&sql).bind::<Text, _>(&pk).load(conn)?;
            Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
        })
    }

    fn set_deleted_value(
        &self,
        table: &str,
        key: UpdatePartitionKey,
        val: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let sql = format!(
            "INSERT INTO {table} (partition_key, shard_id, counter_value, deleted_value, confirmed_value, last_update_time) \
             VALUES ($1, 0, 0, $2, 0, $3) \
             ON CONFLICT (partition_key) DO UPDATE SET deleted_value = $2, last_update_time = $3"
        );
        self.with_conn(&format!("set_deleted({table})"), |conn| {
            sql_query(&sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(val)
                .bind::<BigInt, _>(now)
                .execute(conn)?;
            Ok(())
        })
    }

    fn get_confirmed_value(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = format!(
            "SELECT confirmed_value AS counter_value FROM {table} WHERE partition_key = $1"
        );
        self.with_conn(&format!("get_confirmed({table})"), |conn| {
            let rows: Vec<CounterValueRow> = sql_query(&sql).bind::<Text, _>(&pk).load(conn)?;
            Ok(rows.first().map(|r| r.counter_value).unwrap_or(0))
        })
    }

    fn set_confirmed_value(
        &self,
        table: &str,
        key: UpdatePartitionKey,
        val: i64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let sql = format!(
            "INSERT INTO {table} (partition_key, shard_id, counter_value, deleted_value, confirmed_value, last_update_time) \
             VALUES ($1, 0, 0, 0, $2, $3) \
             ON CONFLICT (partition_key) DO UPDATE SET confirmed_value = $2, last_update_time = $3"
        );
        self.with_conn(&format!("set_confirmed({table})"), |conn| {
            sql_query(&sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(val)
                .bind::<BigInt, _>(now)
                .execute(conn)?;
            Ok(())
        })
    }

    // ─── Message Store Extended ───────────────────────────────

    fn get_message_range_internal(
        &self,
        table: &str,
        col: &str,
        key: UpdatePartitionKey,
        min_val: i64,
        max_val: i64,
    ) -> Result<Vec<PtsMessageRow>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = format!(
            "SELECT {col} AS pts, app_id, user_id, device_id, seq, message_data, \
                    pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
             FROM {table} WHERE partition_key = $1 AND app_id = $2
               AND {col} >= $3 AND {col} <= $4 ORDER BY {col} ASC"
        );
        self.with_conn(&format!("get_range({table})"), |conn| {
            journal_pg::in_app_transaction(conn, table, key.app_id(), |conn| {
                sql_query(&sql)
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(key.app_id())
                    .bind::<BigInt, _>(min_val)
                    .bind::<BigInt, _>(max_val)
                    .load(conn)
            })
        })
    }

    fn delete_messages_before_internal(
        &self,
        table: &str,
        col: &str,
        key: UpdatePartitionKey,
        before: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = format!("DELETE FROM {table} WHERE partition_key = $1 AND {col} < $2");
        self.with_conn(&format!("delete_before({table})"), |conn| {
            let count = sql_query(&sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(before)
                .execute(conn)?;
            Ok(count as u64)
        })
    }

    fn scan_expired_pts_partitions_internal(
        &self,
        cutoff_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<UpdatePartitionKey>, UpdatesStorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let sql = "SELECT partition_key FROM pts_messages \
            WHERE created_at < $1 GROUP BY partition_key ORDER BY MIN(created_at) ASC LIMIT $2";

        self.with_conn("scan_expired_pts_partitions", |conn| {
            let rows: Vec<PartitionKeyRow> = sql_query(sql)
                .bind::<BigInt, _>(cutoff_unix_seconds)
                .bind::<BigInt, _>(limit as i64)
                .load(conn)?;
            Ok(rows
                .into_iter()
                .filter_map(|row| UpdatePartitionKey::from_db_key(&row.partition_key))
                .filter(|partition| matches!(partition, UpdatePartitionKey::User { .. }))
                .collect())
        })
    }

    fn delete_pts_created_before_internal(
        &self,
        key: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "DELETE FROM pts_messages WHERE partition_key = $1 AND created_at < $2";
        self.with_conn("delete_pts_created_before", |conn| {
            let count = sql_query(sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(cutoff_unix_seconds)
                .execute(conn)?;
            Ok(count as u64)
        })
    }

    fn delete_all_messages_internal(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = format!("DELETE FROM {table} WHERE partition_key = $1");
        self.with_conn(&format!("delete_all({table})"), |conn| {
            let count = sql_query(&sql).bind::<Text, _>(&pk).execute(conn)?;
            Ok(count as u64)
        })
    }

    fn count_messages_internal(
        &self,
        table: &str,
        key: UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = format!(
            "SELECT COUNT(*)::BIGINT AS counter_value
             FROM {table} WHERE partition_key = $1 AND app_id = $2"
        );
        self.with_conn(&format!("count({table})"), |conn| {
            journal_pg::in_app_transaction(conn, table, key.app_id(), |conn| {
                let row: CounterValueRow = sql_query(&sql)
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(key.app_id())
                    .get_result(conn)?;
                Ok(row.counter_value as u64)
            })
        })
    }

    // ─── Channel Message Range (uses channel_id instead of user_id) ─

    fn get_channel_range_internal(
        &self,
        key: UpdatePartitionKey,
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "SELECT pts, app_id, channel_id, device_id, seq, message_data, \
                   pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
             FROM channel_pts_messages WHERE partition_key = $1 AND app_id = $2 AND pts >= $3 AND pts <= $4 ORDER BY pts ASC";
        self.with_conn("get_channel_range", |conn| {
            journal_pg::in_app_transaction(conn, "channel_pts_messages", key.app_id(), |conn| {
                let rows: Vec<ChannelMessageRow> = sql_query(sql)
                    .bind::<Text, _>(&pk)
                    .bind::<BigInt, _>(key.app_id())
                    .bind::<BigInt, _>(min_pts)
                    .bind::<BigInt, _>(max_pts)
                    .load(conn)?;
                Ok(rows.into_iter().map(channel_row_to_message).collect())
            })
        })
    }

    // ─── Seq Queue Extended ───────────────────────────────────

    fn get_after_internal(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let limit = limit.max(1) as i64;
        let sql = "SELECT id, seq, app_id, user_id, device_id, message_data, \
                   pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id \
            FROM seq_queue WHERE partition_key = $1 AND app_id = $5 AND delivery_seq IS NOT NULL AND delivery_seq > $2 AND expires_at > $3 ORDER BY delivery_seq ASC, id ASC LIMIT $4";
        self.with_seq_queue_conn("get_after", key, |conn| {
            let rows: Vec<SeqQueueRow> = sql_query(sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(after_seq)
                .bind::<BigInt, _>(now)
                .bind::<BigInt, _>(limit)
                .bind::<BigInt, _>(key.app_id())
                .load(conn)?;
            Ok(seq_rows_to_messages(rows))
        })
    }

    fn count_seq_queue_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let now = unix_ts();
        let sql = "SELECT COUNT(*)::BIGINT AS counter_value FROM seq_queue WHERE partition_key = $1 AND app_id = $3 AND expires_at > $2";
        self.with_seq_queue_conn("count_seq_queue", key, |conn| {
            let rows: Vec<CounterValueRow> = sql_query(sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(now)
                .bind::<BigInt, _>(key.app_id())
                .load(conn)?;
            Ok(rows.first().map(|r| r.counter_value as u64).unwrap_or(0))
        })
    }

    fn delete_seq_before_internal(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $3 AND delivery_seq IS NOT NULL AND delivery_seq < $2";
        self.with_seq_queue_conn("delete_seq_before", key, |conn| {
            let count = sql_query(sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(before_seq)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;
            Ok(count as u64)
        })
    }

    fn delete_all_seq_internal(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $2";
        self.with_seq_queue_conn("delete_all_seq", key, |conn| {
            let count = sql_query(sql)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;
            Ok(count as u64)
        })
    }

    fn set_seq_ttl_internal(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let expires_at = unix_ts().saturating_add(ttl_seconds as i64);
        let sql = "UPDATE seq_queue SET expires_at = $1 WHERE partition_key = $2 AND app_id = $3";
        self.with_seq_queue_conn("set_seq_ttl", key, |conn| {
            sql_query(sql)
                .bind::<BigInt, _>(expires_at)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;
            Ok(())
        })
    }

    fn persist_seq_internal(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let far_future = i64::MAX / 2;
        let sql = "UPDATE seq_queue SET expires_at = $1 WHERE partition_key = $2 AND app_id = $3";
        self.with_seq_queue_conn("persist_seq", key, |conn| {
            sql_query(sql)
                .bind::<BigInt, _>(far_future)
                .bind::<Text, _>(&pk)
                .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;
            Ok(())
        })
    }

    fn exists_seq_internal(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.count_seq_queue_internal(key).map(|c| c > 0)
    }

    // ─── Cleanup Task Extended ────────────────────────────────

    fn update_status_internal(
        &self,
        task_id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        let now = unix_ts();
        let status_str = status_to_str(status);
        let completed_at: Option<i64> = if status == TaskStatus::Completed {
            Some(now)
        } else {
            None
        };
        let started_at: Option<i64> = if status == TaskStatus::Running {
            Some(now)
        } else {
            None
        };

        let sql = "UPDATE cleanup_tasks SET status = $1, error_message = $2, started_at = COALESCE($3, started_at), completed_at = COALESCE($4, completed_at) WHERE id = $5";
        self.with_conn("update_status", |conn| {
            sql_query(sql)
                .bind::<Text, _>(status_str)
                .bind::<Nullable<Text>, _>(&error)
                .bind::<Nullable<BigInt>, _>(started_at)
                .bind::<Nullable<BigInt>, _>(completed_at)
                .bind::<Text, _>(task_id)
                .execute(conn)?;
            Ok(())
        })
    }

    fn delete_task_internal(&self, task_id: &str) -> Result<(), UpdatesStorageError> {
        let sql = "DELETE FROM cleanup_tasks WHERE id = $1";
        self.with_conn("delete_task", |conn| {
            sql_query(sql).bind::<Text, _>(task_id).execute(conn)?;
            Ok(())
        })
    }

    fn get_by_id_internal(
        &self,
        task_id: &str,
    ) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        let sql = "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
            FROM cleanup_tasks WHERE id = $1";
        self.with_conn("get_by_id", |conn| {
            let rows: Vec<CleanupTaskRow> = sql_query(sql).bind::<Text, _>(task_id).load(conn)?;
            Ok(rows.into_iter().next().and_then(cleanup_task_from_row))
        })
    }

    fn count_by_status_internal(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError> {
        let sql = "SELECT COUNT(*)::BIGINT AS counter_value FROM cleanup_tasks WHERE shard_id = $1 AND status = $2";
        self.with_conn("count_by_status", |conn| {
            let rows: Vec<CounterValueRow> = sql_query(sql)
                .bind::<Int4, _>(shard_id)
                .bind::<Text, _>(status_to_str(status))
                .load(conn)?;
            Ok(rows.first().map(|r| r.counter_value as u64).unwrap_or(0))
        })
    }

    fn get_failed_tasks_internal(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let limit = limit.max(1) as i64;
        let sql = "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
            FROM cleanup_tasks WHERE shard_id = $1 AND status = $2 ORDER BY created_at ASC LIMIT $3";
        self.with_conn("get_failed_tasks", |conn| {
            let rows: Vec<CleanupTaskRow> = sql_query(sql)
                .bind::<Int4, _>(shard_id)
                .bind::<Text, _>(status_to_str(TaskStatus::Failed))
                .bind::<BigInt, _>(limit)
                .load(conn)?;
            Ok(rows.into_iter().filter_map(cleanup_task_from_row).collect())
        })
    }

    fn delete_completed_before_internal(&self, before: i64) -> Result<u64, UpdatesStorageError> {
        let sql = "DELETE FROM cleanup_tasks WHERE status = $1 AND completed_at < $2";
        self.with_conn("delete_completed_before", |conn| {
            let count = sql_query(sql)
                .bind::<Text, _>(status_to_str(TaskStatus::Completed))
                .bind::<BigInt, _>(before)
                .execute(conn)?;
            Ok(count as u64)
        })
    }

    fn update_shard_id_internal(
        &self,
        task_id: &str,
        new_shard_id: i32,
    ) -> Result<(), UpdatesStorageError> {
        let sql = "UPDATE cleanup_tasks SET shard_id = $1 WHERE id = $2";
        self.with_conn("update_shard_id", |conn| {
            sql_query(sql)
                .bind::<Int4, _>(new_shard_id)
                .bind::<Text, _>(task_id)
                .execute(conn)?;
            Ok(())
        })
    }

    // ─── Push Progress Extended ───────────────────────────────

    fn delete_progress_internal(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let pk = key.to_db_key();
        let sql = "DELETE FROM push_progress WHERE partition_key = $1";
        self.with_conn("delete_progress", |conn| {
            sql_query(sql).bind::<Text, _>(&pk).execute(conn)?;
            Ok(())
        })
    }
}

// ─── Trait Implementations ────────────────────────────────────

/// 统一计数器门面（实现 PtsCounter / SeqCounter / QtsCounter）。
#[derive(Debug, Clone)]
pub struct DieselCountersFacade {
    backend: Arc<DieselUpdatesBackend>,
}

impl DieselCountersFacade {
    /// 从共享后端创建计数器门面。
    pub fn new(backend: Arc<DieselUpdatesBackend>) -> Self {
        Self { backend }
    }
}

impl PtsCounter for DieselCountersFacade {
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_counter(PTS_COUNTERS_TABLE, key)
    }
    fn advance_pts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        self.backend
            .advance_counter("pts_counters", key, count as i64)
    }
    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.current_counter("pts_counters", key)
    }
    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend
            .advance_counter_to("pts_counters", key, target_pts)
    }
    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter("pts_counters", key)
    }
    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.get_deleted_value("pts_counters", key)
    }
    fn set_deleted_pts(
        &self,
        key: UpdatePartitionKey,
        pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend.set_deleted_value("pts_counters", key, pts)
    }
}

impl SeqCounter for DieselCountersFacade {
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_counter(LEGACY_SEQ_COUNTERS_TABLE, key)
    }
    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.current_counter(LEGACY_SEQ_COUNTERS_TABLE, key)
    }
    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter(LEGACY_SEQ_COUNTERS_TABLE, key)
    }
}

/// Diesel 账户级协议 seq 计数器门面。
#[derive(Debug, Clone)]
pub struct DieselAccountSeqCounterFacade {
    backend: Arc<DieselUpdatesBackend>,
}

impl DieselAccountSeqCounterFacade {
    pub fn new(backend: Arc<DieselUpdatesBackend>) -> Self {
        Self { backend }
    }
}

impl AccountSeqCounter for DieselAccountSeqCounterFacade {
    fn next_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_counter(ACCOUNT_SEQ_COUNTERS_TABLE, key)
    }

    fn current_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend
            .current_counter(ACCOUNT_SEQ_COUNTERS_TABLE, key)
    }

    fn reset_account_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter(ACCOUNT_SEQ_COUNTERS_TABLE, key)
    }
}

/// Diesel L1 设备投递 seq 计数器门面。
#[derive(Debug, Clone)]
pub struct DieselDeliverySeqCounterFacade {
    backend: Arc<DieselUpdatesBackend>,
}

impl DieselDeliverySeqCounterFacade {
    pub fn new(backend: Arc<DieselUpdatesBackend>) -> Self {
        Self { backend }
    }
}

impl DeliverySeqCounter for DieselDeliverySeqCounterFacade {
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_counter(DELIVERY_SEQ_COUNTERS_TABLE, key)
    }

    fn advance_delivery_seq(
        &self,
        key: UpdatePartitionKey,
        count: i64,
    ) -> Result<i64, UpdatesStorageError> {
        self.backend
            .advance_counter(DELIVERY_SEQ_COUNTERS_TABLE, key, count)
    }

    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend
            .current_counter(DELIVERY_SEQ_COUNTERS_TABLE, key)
    }

    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter(DELIVERY_SEQ_COUNTERS_TABLE, key)
    }
}

impl QtsCounter for DieselCountersFacade {
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.next_counter("qts_counters", key)
    }
    fn advance_qts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        self.backend
            .advance_counter("qts_counters", key, count as i64)
    }
    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.current_counter("qts_counters", key)
    }
    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend
            .advance_counter_to("qts_counters", key, target_qts)
    }
    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.backend.reset_counter("qts_counters", key)
    }
    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend.set_confirmed_value("qts_counters", key, qts)
    }
    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.get_confirmed_value("qts_counters", key)
    }
    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.backend.get_deleted_value("qts_counters", key)
    }
    fn set_deleted_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.backend.set_deleted_value("qts_counters", key, qts)
    }
}

impl PtsMessageStore for DieselUpdatesBackend {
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
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let rows = self.get_message_range_internal("pts_messages", "pts", key, min_pts, max_pts)?;
        Ok(rows.into_iter().map(pts_row_to_message).collect())
    }
    fn delete_pts_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_messages_before_internal("pts_messages", "pts", key, before_pts)
    }
    fn scan_expired_pts_partitions(
        &self,
        cutoff_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<UpdatePartitionKey>, UpdatesStorageError> {
        self.scan_expired_pts_partitions_internal(cutoff_unix_seconds, limit)
    }
    fn delete_pts_created_before(
        &self,
        key: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_pts_created_before_internal(key, cutoff_unix_seconds)
    }
    fn delete_all_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_messages_internal("pts_messages", key)
    }
    fn count_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_messages_internal("pts_messages", key)
    }
}

impl QtsMessageStore for DieselUpdatesBackend {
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
        min_qts: i64,
        max_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let rows = self.get_message_range_internal("qts_messages", "qts", key, min_qts, max_qts)?;
        Ok(rows.into_iter().map(qts_range_row_to_message).collect())
    }
    fn delete_qts_before(
        &self,
        key: UpdatePartitionKey,
        before_qts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_messages_before_internal("qts_messages", "qts", key, before_qts)
    }
    fn delete_all_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_messages_internal("qts_messages", key)
    }
    fn count_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_messages_internal("qts_messages", key)
    }
}

impl ChannelMessageStore for DieselUpdatesBackend {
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
        min_pts: i64,
        max_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.get_channel_range_internal(key, min_pts, max_pts)
    }
    fn delete_channel_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_messages_before_internal("channel_pts_messages", "pts", key, before_pts)
    }
    fn delete_all_channel(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_messages_internal("channel_pts_messages", key)
    }
}

impl SeqQueueStore for DieselUpdatesBackend {
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.enqueue_batch_internal(key, &[message])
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
        self.get_after_internal(key, after_seq, limit)
    }
    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.dequeue_batch_internal(key, limit)
    }
    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_seq_queue_internal(key)
    }
    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_seq_before_internal(key, before_seq)
    }

    fn delete_delivery_range(
        &self,
        key: UpdatePartitionKey,
        range: std::ops::RangeInclusive<i64>,
    ) -> Result<u64, UpdatesStorageError> {
        self.with_seq_queue_conn("delete_delivery_range", key, |conn| {
            let count = sql_query(
                "DELETE FROM seq_queue WHERE partition_key = $1 AND app_id = $4 AND delivery_seq BETWEEN $2 AND $3",
            )
            .bind::<Text, _>(key.to_db_key())
            .bind::<BigInt, _>(*range.start())
            .bind::<BigInt, _>(*range.end())
            .bind::<BigInt, _>(key.app_id())
                .execute(conn)?;
            Ok(count as u64)
        })
    }
    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_seq_internal(key)
    }
    fn set_ttl(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        self.set_seq_ttl_internal(key, ttl_seconds)
    }
    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.persist_seq_internal(key)
    }
    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.exists_seq_internal(key)
    }
}

impl CleanupTaskStore for DieselUpdatesBackend {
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
        self.with_conn("claim_pending", |conn| {
            super::cleanup_pg::claim_pending(conn, task, unix_ts())
        })
    }
    fn requeue_failed(
        &self,
        task: &CleanupTask,
        max_retries: i32,
    ) -> Result<bool, UpdatesStorageError> {
        self.with_conn("requeue_failed", |conn| {
            super::cleanup_pg::requeue_failed(conn, task, max_retries)
        })
    }
    fn update_status(
        &self,
        task_id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        self.update_status_internal(task_id, status, error)
    }
    fn delete_task(&self, task_id: &str) -> Result<(), UpdatesStorageError> {
        self.delete_task_internal(task_id)
    }
    fn get_by_id(&self, task_id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        self.get_by_id_internal(task_id)
    }
    fn count_by_status(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError> {
        self.count_by_status_internal(shard_id, status)
    }
    fn get_failed_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.get_failed_tasks_internal(shard_id, limit)
    }
    fn delete_completed_before(&self, before: i64) -> Result<u64, UpdatesStorageError> {
        self.delete_completed_before_internal(before)
    }
    fn update_shard_id(&self, task_id: &str, new_shard_id: i32) -> Result<(), UpdatesStorageError> {
        self.update_shard_id_internal(task_id, new_shard_id)
    }
}

impl DevicePushProgress for DieselUpdatesBackend {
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
        self.delete_progress_internal(key)
    }
}

impl DeliveryMsgIdMapStore for DieselUpdatesBackend {
    fn put_mapping(&self, mapping: DeliveryMsgIdMapping) -> Result<(), UpdatesStorageError> {
        self.put_receipt(mapping.into())
    }

    fn put_receipt(&self, receipt: DeliveryMsgIdReceipt) -> Result<(), UpdatesStorageError> {
        let mapping = receipt.mapping;
        let sql = "INSERT INTO delivery_msg_id_map \
            (app_id, user_id, device_id, msg_id, delivery_seq, delivery_seq_start, created_at, expires_at) \
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
            ON CONFLICT (app_id, user_id, device_id, msg_id) DO UPDATE SET \
            delivery_seq = excluded.delivery_seq, \
            delivery_seq_start = excluded.delivery_seq_start, \
            created_at = excluded.created_at, \
            expires_at = excluded.expires_at";

        self.with_conn("put_delivery_msg_id_mapping", |conn| {
            sql_query(sql)
                .bind::<BigInt, _>(mapping.app_id)
                .bind::<BigInt, _>(mapping.user_id)
                .bind::<BigInt, _>(mapping.device_id)
                .bind::<BigInt, _>(mapping.msg_id)
                .bind::<BigInt, _>(mapping.delivery_seq)
                .bind::<Nullable<BigInt>, _>(receipt.delivery_seq_start)
                .bind::<BigInt, _>(mapping.created_at)
                .bind::<BigInt, _>(mapping.expires_at)
                .execute(conn)?;
            Ok(())
        })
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
        let sql =
            "SELECT app_id, user_id, device_id, msg_id, delivery_seq, delivery_seq_start, created_at, expires_at \
            FROM delivery_msg_id_map \
            WHERE app_id = $1 AND user_id = $2 AND device_id = $3 AND msg_id = $4";

        let mapping = self.with_conn("get_delivery_msg_id_mapping", |conn| {
            let rows: Vec<DeliveryMsgIdMappingRow> = sql_query(sql)
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(user_id)
                .bind::<BigInt, _>(device_id)
                .bind::<BigInt, _>(msg_id)
                .load(conn)?;
            Ok(rows
                .into_iter()
                .next()
                .map(delivery_msg_id_mapping_from_row))
        })?;

        let Some(mapping) = mapping else {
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
        let sql = "DELETE FROM delivery_msg_id_map \
            WHERE app_id = $1 AND user_id = $2 AND device_id = $3 AND msg_id = $4";

        self.with_conn("delete_delivery_msg_id_mapping", |conn| {
            sql_query(sql)
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(user_id)
                .bind::<BigInt, _>(device_id)
                .bind::<BigInt, _>(msg_id)
                .execute(conn)?;
            Ok(())
        })
    }

    fn delete_expired_mappings(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let sql = "DELETE FROM delivery_msg_id_map WHERE expires_at <= $1";

        self.with_conn("gc_delivery_msg_id_mapping", |conn| {
            let affected = sql_query(sql)
                .bind::<BigInt, _>(now_unix_seconds)
                .execute(conn)?;
            Ok(affected as u64)
        })
    }
}

impl EventDedupStore for DieselUpdatesBackend {
    fn claim_event(&self, event_id: &str, expires_at: i64) -> Result<bool, UpdatesStorageError> {
        self.with_conn("claim_event_dedup", |conn| {
            claim_event_on(conn, event_id, expires_at)
        })
    }

    fn delete_expired_events(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let sql = "DELETE FROM event_dedup WHERE expires_at <= $1";

        self.with_conn("gc_event_dedup", |conn| {
            let affected = sql_query(sql)
                .bind::<BigInt, _>(now_unix_seconds)
                .execute(conn)?;
            Ok(affected as u64)
        })
    }
}

impl DieselUpdatesBackend {
    /// Persists failures in the protocol app's tenant scope, optionally retaining an existing job.
    fn write_external_push_failure(
        &self,
        record: ExternalPushFailureRecord,
        insert_only: bool,
    ) -> Result<(), UpdatesStorageError> {
        let failure_id = record.failure_key();
        let device_ids = encode_external_push_device_ids(&record.device_ids);
        let endpoint_identity = record
            .endpoint_identity
            .as_ref()
            .and_then(|identity| serde_json::to_string(identity).ok());
        let push_type = push_type_to_store(record.push_type);
        let status = external_push_status_to_store(record.status);
        let attempt_count = i32::try_from(record.attempt_count).unwrap_or(i32::MAX);

        let sql = "INSERT INTO external_push_failures (\
                failure_id, app_id, user_id, device_id, device_ids, push_type, provider, \
                provider_error, event_id_or_msg_id, attempt_count, first_failed_at, \
                last_failed_at, next_retry_at, status, last_error, next_retry_at_or_status, endpoint_identity\
            ) VALUES (\
                $1, $2, $3, $4, CAST($5 AS JSONB), $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17\
            ) ON CONFLICT (failure_id) DO UPDATE SET \
                device_ids = EXCLUDED.device_ids, \
                provider_error = EXCLUDED.provider_error, \
                event_id_or_msg_id = EXCLUDED.event_id_or_msg_id, \
                attempt_count = EXCLUDED.attempt_count, \
                last_failed_at = EXCLUDED.last_failed_at, \
                next_retry_at = EXCLUDED.next_retry_at, \
                status = EXCLUDED.status, \
                last_error = EXCLUDED.last_error, \
                next_retry_at_or_status = EXCLUDED.next_retry_at_or_status, \
                endpoint_identity = EXCLUDED.endpoint_identity WHERE NOT $18";

        let mut conn = self.connection()?;
        tenancy::run_for_app(
            &mut conn,
            record.app_id,
            ScopedUpdatesWriteError::UnboundApp,
            |conn, _| {
                // Contending inserts must serialize across the primary key and scope unique index.
                sql_query(
                    "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended(
                        'ab_im.external_push_failures:' || $1, 0))",
                )
                .bind::<Text, _>(&failure_id)
                .execute(conn)?;
                sql_query(sql)
                    .bind::<Text, _>(&failure_id)
                    .bind::<BigInt, _>(record.app_id)
                    .bind::<BigInt, _>(record.user_id)
                    .bind::<Nullable<BigInt>, _>(record.device_id)
                    .bind::<Text, _>(&device_ids)
                    .bind::<Text, _>(push_type)
                    .bind::<Text, _>(&record.provider)
                    .bind::<Text, _>(&record.provider_error)
                    .bind::<Nullable<Text>, _>(record.event_id_or_msg_id.as_deref())
                    .bind::<Int4, _>(attempt_count)
                    .bind::<BigInt, _>(record.first_failed_at)
                    .bind::<BigInt, _>(record.last_failed_at)
                    .bind::<Nullable<BigInt>, _>(record.next_retry_at)
                    .bind::<Text, _>(status)
                    .bind::<Nullable<Text>, _>(record.last_error.as_deref())
                    .bind::<Text, _>(&record.next_retry_at_or_status)
                    .bind::<Nullable<Text>, _>(endpoint_identity.as_deref())
                    .bind::<diesel::sql_types::Bool, _>(insert_only)
                    .execute(conn)?;
                Ok(())
            },
        )
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("save_external_push_failure: {error}"))
        })
    }
}

impl ExternalPushFailureStore for DieselUpdatesBackend {
    fn supports_retry_worker_claim_cas(&self) -> bool {
        true
    }

    fn save_failure(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        self.write_external_push_failure(record, false)
    }

    /// Atomically enqueues one job per delivery and preserves an existing retry outcome.
    fn enqueue_retry(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        self.write_external_push_failure(record, true)
    }

    fn list_failures(
        &self,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        let limit = limit.max(1) as i64;
        let sql = "SELECT failure_id, app_id, user_id, device_id, device_ids::text AS device_ids, \
            push_type, provider, provider_error, event_id_or_msg_id, attempt_count, \
            first_failed_at, last_failed_at, next_retry_at, status, last_error, next_retry_at_or_status, endpoint_identity \
            FROM external_push_failures ORDER BY last_failed_at DESC LIMIT $1";

        let rows = self.with_conn("list_external_push_failures", |conn| {
            sql_query(sql).bind::<BigInt, _>(limit).load(conn)
        })?;
        rows.into_iter().map(external_push_row_to_record).collect()
    }

    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        self.list_due_push_retries(now_unix_seconds, limit, None, false)
    }

    fn mark_retrying(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        let attempt = i32::try_from(attempt).unwrap_or(i32::MAX);
        let status_text = external_push_status_to_store(ExternalPushFailureStatus::Retrying);
        let status_line = format!("retrying:{attempt}:{next_retry_at}");
        let sql = "UPDATE external_push_failures \
            SET status = $1, attempt_count = $2, next_retry_at = $3, next_retry_at_or_status = $4 \
            WHERE failure_id = $5";

        self.with_push_retry_conn("mark_external_push_failure_retrying", |conn| {
            sql_query(sql)
                .bind::<Text, _>(status_text)
                .bind::<Int4, _>(attempt)
                .bind::<BigInt, _>(next_retry_at)
                .bind::<Text, _>(&status_line)
                .bind::<Text, _>(failure_key)
                .execute(conn)?;
            Ok(())
        })
    }

    fn claim_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<bool, UpdatesStorageError> {
        let expected_attempt = i32::try_from(expected_attempt).unwrap_or(i32::MAX);
        let attempt = i32::try_from(attempt).unwrap_or(i32::MAX);
        let status_text = external_push_status_to_store(ExternalPushFailureStatus::Retrying);
        let pending_text = external_push_status_to_store(ExternalPushFailureStatus::Pending);
        let status_line = format!("retrying:{attempt}:{next_retry_at}");
        let sql = "UPDATE external_push_failures \
            SET status = $1, attempt_count = $2, next_retry_at = $3, next_retry_at_or_status = $4 \
            WHERE failure_id = $5 AND status = $6 AND attempt_count = $7";

        self.with_push_retry_conn("claim_external_push_failure_retrying", |conn| {
            let affected = sql_query(sql)
                .bind::<Text, _>(status_text)
                .bind::<Int4, _>(attempt)
                .bind::<BigInt, _>(next_retry_at)
                .bind::<Text, _>(&status_line)
                .bind::<Text, _>(failure_key)
                .bind::<Text, _>(pending_text)
                .bind::<Int4, _>(expected_attempt)
                .execute(conn)?;
            Ok(affected > 0)
        })
    }

    fn recover_expired_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        now_unix_seconds: i64,
    ) -> Result<bool, UpdatesStorageError> {
        let expected_attempt = i32::try_from(expected_attempt).unwrap_or(i32::MAX);
        let pending_text = external_push_status_to_store(ExternalPushFailureStatus::Pending);
        let retrying_text = external_push_status_to_store(ExternalPushFailureStatus::Retrying);
        let status_line = format!("pending:{now_unix_seconds}");
        let sql = "UPDATE external_push_failures \
            SET status = $1, next_retry_at = $2, next_retry_at_or_status = $3 \
            WHERE failure_id = $4 AND status = $5 AND attempt_count = $6 AND next_retry_at <= $7";

        self.with_push_retry_conn("recover_expired_external_push_failure_retry", |conn| {
            let affected = sql_query(sql)
                .bind::<Text, _>(pending_text)
                .bind::<BigInt, _>(now_unix_seconds)
                .bind::<Text, _>(&status_line)
                .bind::<Text, _>(failure_key)
                .bind::<Text, _>(retrying_text)
                .bind::<Int4, _>(expected_attempt)
                .bind::<BigInt, _>(now_unix_seconds)
                .execute(conn)?;
            Ok(affected > 0)
        })
    }

    fn reschedule_pending(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
        last_error: &str,
    ) -> Result<(), UpdatesStorageError> {
        let attempt = i32::try_from(attempt).unwrap_or(i32::MAX);
        let status_text = external_push_status_to_store(ExternalPushFailureStatus::Pending);
        let status_line = format!("pending:{next_retry_at}");
        let sql = "UPDATE external_push_failures \
            SET status = $1, attempt_count = $2, last_failed_at = $3, next_retry_at = $4, \
                last_error = $5, provider_error = $6, next_retry_at_or_status = $7 \
            WHERE failure_id = $8";

        self.with_push_retry_conn("reschedule_external_push_failure_pending", |conn| {
            sql_query(sql)
                .bind::<Text, _>(status_text)
                .bind::<Int4, _>(attempt)
                .bind::<BigInt, _>(next_retry_at)
                .bind::<BigInt, _>(next_retry_at)
                .bind::<Text, _>(last_error)
                .bind::<Text, _>(last_error)
                .bind::<Text, _>(&status_line)
                .bind::<Text, _>(failure_key)
                .execute(conn)?;
            Ok(())
        })
    }

    fn mark_succeeded(&self, failure_key: &str) -> Result<(), UpdatesStorageError> {
        self.update_external_push_failure_terminal_state(
            failure_key,
            ExternalPushFailureStatus::Succeeded,
            None,
            "succeeded",
        )
    }

    fn mark_terminal(&self, failure_key: &str, reason: &str) -> Result<(), UpdatesStorageError> {
        self.update_external_push_failure_terminal_state(
            failure_key,
            ExternalPushFailureStatus::Terminal,
            Some(reason),
            &format!("terminal:{reason}"),
        )
    }

    /// Only the owner of the current lease can settle its result, even after a process stall.
    fn settle_attempt(
        &self,
        key: &str,
        attempt: u32,
        outcome: ExternalPushRetryOutcome<'_>,
    ) -> Result<bool, UpdatesStorageError> {
        use ExternalPushRetryOutcome::{Pending, Succeeded, Terminal};

        let (status, due, error, status_line) = match outcome {
            Succeeded => (
                ExternalPushFailureStatus::Succeeded,
                None,
                None,
                "succeeded".to_owned(),
            ),
            Terminal(reason) => (
                ExternalPushFailureStatus::Terminal,
                None,
                Some(reason),
                format!("terminal:{reason}"),
            ),
            Pending { due, error } => (
                ExternalPushFailureStatus::Pending,
                Some(due),
                Some(error),
                format!("pending:{due}"),
            ),
        };
        self.with_push_retry_conn("settle_external_push_failure_attempt", |conn| {
            let affected = sql_query(
                "UPDATE external_push_failures \
                 SET status = $1, next_retry_at = $2, last_error = $3, next_retry_at_or_status = $4, \
                     last_failed_at = COALESCE($2, last_failed_at), \
                     provider_error = CASE WHEN $2 IS NULL THEN provider_error ELSE $3 END \
                 WHERE failure_id = $5 AND status = 'retrying' AND attempt_count = $6",
            )
            .bind::<Text, _>(status.as_str())
            .bind::<Nullable<BigInt>, _>(due)
            .bind::<Nullable<Text>, _>(error)
            .bind::<Text, _>(status_line)
            .bind::<Text, _>(key)
            .bind::<Int4, _>(i32::try_from(attempt).unwrap_or(i32::MAX))
            .execute(conn)?;
            Ok(affected != 0)
        })
    }

    fn len(&self) -> Result<usize, UpdatesStorageError> {
        self.with_conn("count_external_push_failures", |conn| {
            let row: CounterValueRow =
                sql_query("SELECT COUNT(*) AS counter_value FROM external_push_failures")
                    .get_result(conn)?;
            Ok(row.counter_value.max(0) as usize)
        })
    }
}

// ─── 辅助函数 ─────────────────────────────────────────────────

fn encode_external_push_device_ids(device_ids: &[i64]) -> String {
    serde_json::to_string(device_ids).unwrap_or_else(|_| "[]".to_string())
}

fn decode_external_push_device_ids(value: &str) -> Vec<i64> {
    serde_json::from_str::<Vec<i64>>(value).unwrap_or_else(|_| {
        value
            .split(',')
            .filter(|part| !part.trim().is_empty())
            .filter_map(|part| part.trim().parse::<i64>().ok())
            .collect()
    })
}

fn push_type_to_store(push_type: PushType) -> &'static str {
    match push_type {
        PushType::PtsUpdate => "pts_update",
        PushType::QtsUpdate => "qts_update",
        PushType::ChannelUpdate => "channel_update",
        PushType::SupergroupUpdate => "supergroup_update",
        PushType::Realtime | PushType::RealtimeAccount { .. } => "realtime",
        PushType::DeviceSeqUpdate => "device_seq_update",
    }
}

fn push_type_from_store(value: &str) -> Result<PushType, UpdatesStorageError> {
    match value {
        "pts_update" => Ok(PushType::PtsUpdate),
        "qts_update" => Ok(PushType::QtsUpdate),
        "channel_update" => Ok(PushType::ChannelUpdate),
        "supergroup_update" => Ok(PushType::SupergroupUpdate),
        "realtime" => Ok(PushType::Realtime),
        "device_seq_update" => Ok(PushType::DeviceSeqUpdate),
        other => Err(UpdatesStorageError::Codec(format!(
            "unknown external push failure push_type: {other}"
        ))),
    }
}

fn external_push_status_to_store(status: ExternalPushFailureStatus) -> &'static str {
    status.as_str()
}

fn external_push_status_from_store(
    value: &str,
) -> Result<ExternalPushFailureStatus, UpdatesStorageError> {
    match value {
        "pending" => Ok(ExternalPushFailureStatus::Pending),
        "retrying" => Ok(ExternalPushFailureStatus::Retrying),
        "succeeded" => Ok(ExternalPushFailureStatus::Succeeded),
        // `failed` since S4-C08; `terminal` is the pre-alignment spelling of the same state.
        "failed" | "terminal" => Ok(ExternalPushFailureStatus::Terminal),
        other => Err(UpdatesStorageError::Codec(format!(
            "unknown external push failure status: {other}"
        ))),
    }
}

fn external_push_row_to_record(
    row: ExternalPushFailureRow,
) -> Result<ExternalPushFailureRecord, UpdatesStorageError> {
    Ok(ExternalPushFailureRecord {
        failure_id: row.failure_id,
        app_id: row.app_id,
        user_id: row.user_id,
        device_ids: decode_external_push_device_ids(&row.device_ids),
        device_id: row.device_id,
        push_type: push_type_from_store(&row.push_type)?,
        provider: row.provider,
        endpoint_identity: row
            .endpoint_identity
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok()),
        provider_error: row.provider_error,
        event_id_or_msg_id: row.event_id_or_msg_id,
        attempt_count: row.attempt_count.max(0) as u32,
        first_failed_at: row.first_failed_at,
        last_failed_at: row.last_failed_at,
        next_retry_at: row.next_retry_at,
        status: external_push_status_from_store(&row.status)?,
        last_error: row.last_error,
        next_retry_at_or_status: row.next_retry_at_or_status,
    })
}

fn pts_row_to_message(row: PtsMessageRow) -> UpdateMessage {
    UpdateMessage {
        app_id: row.app_id,
        channel_id: None,
        user_id: row.user_id,
        device_id: row.device_id,
        pts: row.pts,
        qts: 0,
        seq: row.seq,
        event_id: row.event_id,
        update: decode_uk_update(&row.message_data),
        pts_count: row.pts_count.unwrap_or(if row.pts > 0 { 1 } else { 0 }),
        qts_count: row.qts_count.unwrap_or(0),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    }
}

fn qts_row_to_message(row: QtsMessageRow) -> UpdateMessage {
    UpdateMessage {
        app_id: row.app_id,
        channel_id: None,
        user_id: row.user_id,
        device_id: row.device_id,
        pts: 0,
        qts: row.qts,
        seq: row.seq,
        event_id: row.event_id,
        update: decode_uk_update(&row.message_data),
        pts_count: row.pts_count.unwrap_or(0),
        qts_count: row.qts_count.unwrap_or(if row.qts > 0 { 1 } else { 0 }),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    }
}

fn qts_range_row_to_message(mut row: PtsMessageRow) -> UpdateMessage {
    let qts = row.pts;
    row.pts = 0;
    UpdateMessage {
        app_id: row.app_id,
        channel_id: None,
        user_id: row.user_id,
        device_id: row.device_id,
        pts: 0,
        qts,
        seq: row.seq,
        event_id: row.event_id,
        update: decode_uk_update(&row.message_data),
        pts_count: row.pts_count.unwrap_or(0),
        qts_count: row.qts_count.unwrap_or(if qts > 0 { 1 } else { 0 }),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    }
}

fn channel_row_to_message(row: ChannelMessageRow) -> UpdateMessage {
    UpdateMessage {
        app_id: row.app_id,
        channel_id: Some(row.channel_id),
        user_id: 0,
        device_id: row.device_id,
        pts: row.pts,
        qts: 0,
        seq: row.seq,
        event_id: row.event_id,
        update: decode_uk_update(&row.message_data),
        pts_count: row.pts_count.unwrap_or(if row.pts > 0 { 1 } else { 0 }),
        qts_count: row.qts_count.unwrap_or(0),
        target_device_id: row.target_device_id,
        account_seq: row.account_seq,
        delivery_seq: row.delivery_seq,
    }
}

fn seq_rows_to_messages(rows: Vec<SeqQueueRow>) -> Vec<UpdateMessage> {
    rows.into_iter()
        .map(|r| UpdateMessage {
            app_id: r.app_id,
            channel_id: None,
            user_id: r.user_id,
            device_id: r.device_id,
            pts: 0,
            qts: 0,
            seq: r.seq,
            event_id: r.event_id,
            update: decode_uk_update(&r.message_data),
            pts_count: r.pts_count.unwrap_or(0),
            qts_count: r.qts_count.unwrap_or(0),
            target_device_id: r.target_device_id,
            account_seq: r.account_seq,
            delivery_seq: r.delivery_seq,
        })
        .collect()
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

/// Inserts a prepared row in the caller's device-queue transaction.
fn enqueue_seq_on(
    conn: &mut DbConnection,
    key: UpdatePartitionKey,
    message: &UpdateMessage,
    now: i64,
    expires_at: i64,
) -> diesel::QueryResult<()> {
    let pk = key.to_db_key();
    let payload = encode_uk_update(&message.update);
    let sql = "INSERT INTO seq_queue \
        (partition_key, seq, app_id, user_id, device_id, message_data, \
         pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id, expires_at, created_at) \
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)";
    sql_query(sql)
        .bind::<Text, _>(&pk)
        .bind::<BigInt, _>(message.seq)
        .bind::<BigInt, _>(message.app_id)
        .bind::<BigInt, _>(message.user_id)
        .bind::<BigInt, _>(message.device_id)
        .bind::<PayloadSqlType, _>(&payload)
        .bind::<Nullable<Int4>, _>(Some(message.pts_count))
        .bind::<Nullable<Int4>, _>(Some(message.qts_count))
        .bind::<Nullable<BigInt>, _>(message.target_device_id)
        .bind::<Nullable<BigInt>, _>(message.account_seq)
        .bind::<Nullable<BigInt>, _>(message.delivery_seq)
        .bind::<Nullable<Text>, _>(message.event_id.as_deref())
        .bind::<BigInt, _>(expires_at)
        .bind::<BigInt, _>(now)
        .execute(conn)?;
    Ok(())
}

/// Adds a positive delta to a counter on the caller's connection.
fn advance_counter_by_on(
    conn: &mut DbConnection,
    table: &str,
    key: UpdatePartitionKey,
    delta: i64,
) -> Result<i64, diesel::result::Error> {
    let sql = format!(
        "INSERT INTO {table} (partition_key, shard_id, counter_value, last_update_time)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (partition_key) DO UPDATE
         SET counter_value = {table}.counter_value + $3, last_update_time = $4
         RETURNING counter_value"
    );
    let row: CounterValueRow = sql_query(&sql)
        .bind::<Text, _>(key.to_db_key())
        .bind::<Int4, _>(0)
        .bind::<BigInt, _>(delta)
        .bind::<BigInt, _>(unix_ts())
        .get_result(conn)?;
    Ok(row.counter_value)
}

/// Moves a watermark monotonically on the caller's connection.
fn advance_counter_to_on(
    conn: &mut DbConnection,
    table: &str,
    key: UpdatePartitionKey,
    target_value: i64,
) -> Result<(), diesel::result::Error> {
    let sql = format!(
        "INSERT INTO {table} (partition_key, shard_id, counter_value, last_update_time) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (partition_key) DO UPDATE \
         SET counter_value = GREATEST({table}.counter_value, $3), last_update_time = $4"
    );
    sql_query(&sql)
        .bind::<Text, _>(key.to_db_key())
        .bind::<Int4, _>(0i32)
        .bind::<BigInt, _>(target_value)
        .bind::<BigInt, _>(unix_ts())
        .execute(conn)?;
    Ok(())
}

/// Claims the event ID on the same connection as its caller's transaction.
fn claim_event_on(
    conn: &mut DbConnection,
    event_id: &str,
    expires_at: i64,
) -> Result<bool, diesel::result::Error> {
    let affected = sql_query(
        "INSERT INTO event_dedup (event_id, expires_at, created_at) \
         VALUES ($1, $2, $3) ON CONFLICT (event_id) DO NOTHING",
    )
    .bind::<Text, _>(event_id)
    .bind::<BigInt, _>(expires_at)
    .bind::<BigInt, _>(unix_ts())
    .execute(conn)?;
    Ok(affected > 0)
}

/// Upserts a device QTS row on the caller's connection.
fn append_qts_message_on(
    conn: &mut DbConnection,
    key: UpdatePartitionKey,
    msg: &UpdateMessage,
) -> Result<(), diesel::result::Error> {
    let pk = key.to_db_key();
    let payload = encode_uk_update(&msg.update);
    let now = unix_ts();

    let sql = "INSERT INTO qts_messages \
        (partition_key, qts, app_id, user_id, channel_id, device_id, seq, message_data, \
         pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id, created_at) \
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
        ON CONFLICT (partition_key, qts) DO UPDATE SET \
        app_id = excluded.app_id, user_id = excluded.user_id, \
        channel_id = excluded.channel_id, device_id = excluded.device_id, \
        seq = excluded.seq, message_data = excluded.message_data, \
        pts_count = excluded.pts_count, qts_count = excluded.qts_count, \
        target_device_id = excluded.target_device_id, account_seq = excluded.account_seq, \
        delivery_seq = excluded.delivery_seq, event_id = excluded.event_id";

    sql_query(sql)
        .bind::<Text, _>(&pk)
        .bind::<BigInt, _>(msg.qts)
        .bind::<BigInt, _>(msg.app_id)
        .bind::<BigInt, _>(msg.user_id)
        .bind::<BigInt, _>(msg.channel_id.unwrap_or(0))
        .bind::<BigInt, _>(msg.device_id)
        .bind::<BigInt, _>(msg.seq)
        .bind::<PayloadSqlType, _>(&payload)
        .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
        .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
        .bind::<Nullable<BigInt>, _>(msg.target_device_id)
        .bind::<Nullable<BigInt>, _>(msg.account_seq)
        .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
        .bind::<Nullable<Text>, _>(msg.event_id.as_deref())
        .bind::<BigInt, _>(now)
        .execute(conn)?;
    Ok(())
}

/// Increments the counter of `key` in `table` (`pts_counters`, `account_seq_counters`, …) on the caller's
/// connection and returns the new value. Inside a transaction the counter row stays locked until commit, and a
/// rollback returns the value (AB-H-23: allocation commits with the message it numbers).
pub fn next_counter_on(
    conn: &mut DbConnection,
    table: &str,
    key: UpdatePartitionKey,
) -> Result<i64, diesel::result::Error> {
    let query = format!(
        "INSERT INTO {table} (partition_key, shard_id, counter_value, last_update_time) \
         VALUES ($1, $2, 1, $3) \
         ON CONFLICT (partition_key) DO UPDATE \
         SET counter_value = {table}.counter_value + 1, last_update_time = $3 \
         RETURNING counter_value"
    );
    let row: CounterValueRow = sql_query(&query)
        .bind::<Text, _>(key.to_db_key())
        .bind::<Int4, _>(0i32)
        .bind::<BigInt, _>(unix_ts())
        .get_result(conn)?;
    log::debug!("next_counter_on table={table} value={}", row.counter_value);
    Ok(row.counter_value)
}

/// Writes one `channel_pts_messages` row on the caller's connection (upsert on `(partition_key, pts)`).
pub fn append_channel_message_on(
    conn: &mut DbConnection,
    key: UpdatePartitionKey,
    msg: &UpdateMessage,
) -> Result<(), diesel::result::Error> {
    let sql = "INSERT INTO channel_pts_messages \
        (partition_key, pts, app_id, channel_id, device_id, seq, message_data, \
         pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id, created_at) \
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
        ON CONFLICT (partition_key, pts) DO UPDATE SET \
        app_id = excluded.app_id, channel_id = excluded.channel_id, \
        device_id = excluded.device_id, seq = excluded.seq, \
        message_data = excluded.message_data, \
        pts_count = excluded.pts_count, qts_count = excluded.qts_count, \
        target_device_id = excluded.target_device_id, account_seq = excluded.account_seq, \
        delivery_seq = excluded.delivery_seq, event_id = excluded.event_id";
    let payload = encode_uk_update(&msg.update);
    sql_query(sql)
        .bind::<Text, _>(key.to_db_key())
        .bind::<BigInt, _>(msg.pts)
        .bind::<BigInt, _>(msg.app_id)
        .bind::<BigInt, _>(msg.channel_id.unwrap_or(0))
        .bind::<BigInt, _>(msg.device_id)
        .bind::<BigInt, _>(msg.seq)
        .bind::<PayloadSqlType, _>(&payload)
        .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
        .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
        .bind::<Nullable<BigInt>, _>(msg.target_device_id)
        .bind::<Nullable<BigInt>, _>(msg.account_seq)
        .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
        .bind::<Nullable<Text>, _>(msg.event_id.as_deref())
        .bind::<BigInt, _>(unix_ts())
        .execute(conn)?;
    log::debug!(
        "append_channel_message_on app_id={} channel_id={:?} pts={}",
        msg.app_id,
        msg.channel_id,
        msg.pts
    );
    Ok(())
}

/// Writes one `pts_messages` row on the caller's connection (upsert on `(partition_key, pts)`).
pub fn append_pts_message_on(
    conn: &mut DbConnection,
    key: UpdatePartitionKey,
    msg: &UpdateMessage,
) -> Result<(), diesel::result::Error> {
    let sql = "INSERT INTO pts_messages \
        (partition_key, pts, app_id, user_id, channel_id, device_id, seq, message_data, \
         pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id, created_at) \
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
        ON CONFLICT (partition_key, pts) DO UPDATE SET \
        app_id = excluded.app_id, user_id = excluded.user_id, \
        channel_id = excluded.channel_id, device_id = excluded.device_id, \
        seq = excluded.seq, message_data = excluded.message_data, \
        pts_count = excluded.pts_count, qts_count = excluded.qts_count, \
        target_device_id = excluded.target_device_id, account_seq = excluded.account_seq, \
        delivery_seq = excluded.delivery_seq, event_id = excluded.event_id";
    let payload = encode_uk_update(&msg.update);
    sql_query(sql)
        .bind::<Text, _>(key.to_db_key())
        .bind::<BigInt, _>(msg.pts)
        .bind::<BigInt, _>(msg.app_id)
        .bind::<BigInt, _>(msg.user_id)
        .bind::<BigInt, _>(msg.channel_id.unwrap_or(0))
        .bind::<BigInt, _>(msg.device_id)
        .bind::<BigInt, _>(msg.seq)
        .bind::<PayloadSqlType, _>(&payload)
        .bind::<Nullable<Int4>, _>(Some(msg.pts_count))
        .bind::<Nullable<Int4>, _>(Some(msg.qts_count))
        .bind::<Nullable<BigInt>, _>(msg.target_device_id)
        .bind::<Nullable<BigInt>, _>(msg.account_seq)
        .bind::<Nullable<BigInt>, _>(msg.delivery_seq)
        .bind::<Nullable<Text>, _>(msg.event_id.as_deref())
        .bind::<BigInt, _>(unix_ts())
        .execute(conn)?;
    log::debug!(
        "append_pts_message_on app_id={} user_id={} pts={}",
        msg.app_id,
        msg.user_id,
        msg.pts
    );
    Ok(())
}

fn unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn encode_uk_update(update: &UkUpdate) -> Vec<u8> {
    update.encode_to_vec()
}

fn decode_uk_update(raw: &[u8]) -> UkUpdate {
    match UkUpdate::decode(raw) {
        Ok(update) => update,
        Err(err) => {
            log::warn!("decode UkUpdate payload failed: {err}");
            UkUpdate { kind: None }
        }
    }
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

/// 将 CleanupTaskRow 转换为 CleanupTask 领域对象
fn cleanup_task_from_row(r: CleanupTaskRow) -> Option<CleanupTask> {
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
}
