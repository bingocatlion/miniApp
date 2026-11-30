//! ScyllaDB Updates 后端实现（P5-3-1 / P5-3-2）。

use std::future::Future;
use std::sync::{mpsc, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use im_protocol::protocol::UkUpdate;
use prost::Message as ProstMessage;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use scylla::value::{CqlValue, Row};
use scylla::{DeserializeRow, SerializeRow};
use tokio::runtime::{Handle, Runtime, RuntimeFlavor};

use crate::push::external_push_failure_store::{
    ExternalPushEndpointIdentity, ExternalPushFailureRecord, ExternalPushFailureStatus,
    ExternalPushFailureStore,
};
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use crate::updates::traits::delivery_msg_id_map::{DeliveryMsgIdMapStore, DeliveryMsgIdMapping};
use crate::updates::traits::event_dedup::EventDedupStore;
use crate::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use crate::updates::traits::push_progress::DevicePushProgress;
use crate::updates::traits::seq_queue::SeqQueueStore;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, PushType, TaskStatus, UpdateMessage, UpdatePartitionKey,
    UpdatesStorageError,
};

const COUNTERS_TABLE: &str = "updates_counters";
const PTS_TABLE: &str = "pts_messages";
const QTS_TABLE: &str = "qts_messages";
const CHANNEL_TABLE: &str = "channel_messages";
const SEQ_QUEUE_TABLE: &str = "seq_queue";
const CLEANUP_TABLE: &str = "cleanup_tasks";
const PUSH_PROGRESS_TABLE: &str = "push_progress";
const DELIVERY_MSG_ID_MAP_TABLE: &str = "delivery_msg_id_map";
const EVENT_DEDUP_TABLE: &str = "event_dedup";
const EXTERNAL_PUSH_FAILURES_TABLE: &str = "external_push_failures";
const EXTERNAL_PUSH_FAILURE_SHARD_COUNT: i8 = 16;

/// Updates Scylla keyspace 默认值。
pub const DEFAULT_UPDATES_SCYLLA_KEYSPACE: &str = "uak_updates";

/// Owns the reactor on which a factory-created Scylla session runs its driver tasks.
struct ScyllaDriverRuntime(Option<Runtime>);

impl ScyllaDriverRuntime {
    /// Starts a worker independent of the runtime that constructs the protocol server.
    fn new() -> Result<Self, String> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("im-scylla-updates")
            .enable_all()
            .build()
            .map(|runtime| Self(Some(runtime)))
            .map_err(|error| format!("build Scylla Updates runtime failed: {error}"))
    }

    /// Runs a driver future for a synchronous storage trait caller.
    fn run<F, T>(&self, future: F) -> Result<T, String>
    where
        F: Future<Output = Result<T, String>> + Send + 'static,
        T: Send + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.0
            .as_ref()
            .expect("Scylla driver runtime is present until drop")
            .spawn(async move {
                let _ = sender.send(future.await);
            });
        let receive = || {
            receiver.recv().map_err(|_| {
                "Scylla Updates worker stopped before returning a result".to_string()
            })?
        };
        if Handle::try_current()
            .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread)
        {
            tokio::task::block_in_place(receive)
        } else {
            receive()
        }
    }
}

impl Drop for ScyllaDriverRuntime {
    /// Allows the last backend handle to be dropped from inside Tokio.
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// Scylla Updates 后端。
#[derive(Clone)]
pub struct ScyllaUpdatesBackend {
    session: Arc<Session>,
    driver_runtime: Option<Arc<ScyllaDriverRuntime>>,
    keyspace: String,
    seq_queue_ttl: Duration,
    lwt_max_retries: usize,
}

impl std::fmt::Debug for ScyllaUpdatesBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScyllaUpdatesBackend")
            .field("keyspace", &self.keyspace)
            .field("seq_queue_ttl", &self.seq_queue_ttl)
            .field("lwt_max_retries", &self.lwt_max_retries)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CounterState {
    pts: i64,
    seq: i64,
    account_seq: i64,
    delivery_seq: i64,
    qts: i64,
    confirmed_qts: i64,
    deleted_pts: i64,
    deleted_qts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CounterColumn {
    Pts,
    Seq,
    AccountSeq,
    DeliverySeq,
    Qts,
    ConfirmedQts,
    DeletedPts,
    DeletedQts,
}

type MessageRow = (
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    Vec<u8>,
    Option<i32>,
    Option<i32>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

type SeqQueueRow = (
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    Vec<u8>,
    DateTime<Utc>,
    Option<i32>,
    Option<i32>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct ExternalPushFailureRow {
    failure_id: String,
    app_id: i64,
    user_id: i64,
    device_ids: Vec<i64>,
    device_id: Option<i64>,
    push_type: String,
    provider: String,
    endpoint_identity: Option<String>,
    provider_error: String,
    event_id_or_msg_id: Option<String>,
    attempt_count: i32,
    first_failed_at: i64,
    last_failed_at: i64,
    next_retry_at: Option<i64>,
    status: String,
    last_error: Option<String>,
    next_retry_at_or_status: String,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct ExternalPushFailureValues {
    failure_shard: i8,
    failure_id: String,
    app_id: i64,
    user_id: i64,
    device_ids: Vec<i64>,
    device_id: Option<i64>,
    push_type: String,
    provider: String,
    endpoint_identity: Option<String>,
    provider_error: String,
    event_id_or_msg_id: Option<String>,
    attempt_count: i32,
    first_failed_at: i64,
    last_failed_at: i64,
    next_retry_at: Option<i64>,
    status: String,
    last_error: Option<String>,
    next_retry_at_or_status: String,
    due_at: Option<i64>,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct ExternalPushFailureUpdateValues {
    app_id: i64,
    user_id: i64,
    device_ids: Vec<i64>,
    device_id: Option<i64>,
    push_type: String,
    provider: String,
    endpoint_identity: Option<String>,
    provider_error: String,
    event_id_or_msg_id: Option<String>,
    attempt_count: i32,
    last_failed_at: i64,
    next_retry_at: Option<i64>,
    status: String,
    last_error: Option<String>,
    next_retry_at_or_status: String,
    due_at: Option<i64>,
    failure_shard: i8,
    failure_id: String,
}

#[derive(Debug, Clone, Copy)]
enum MessageCountFallback {
    Pts,
    Qts,
    Channel,
}

impl CounterColumn {
    fn as_cql(self) -> &'static str {
        match self {
            Self::Pts => "pts",
            Self::Seq => "seq",
            Self::AccountSeq => "account_seq",
            Self::DeliverySeq => "delivery_seq",
            Self::Qts => "qts",
            Self::ConfirmedQts => "confirmed_qts",
            Self::DeletedPts => "deleted_pts",
            Self::DeletedQts => "deleted_qts",
        }
    }
}

impl ScyllaUpdatesBackend {
    /// Opens and retains a factory-owned driver for the synchronous storage API.
    pub fn connect(
        contact_points: String,
        keyspace: String,
        init_schema: bool,
    ) -> Result<Self, String> {
        let runtime = Arc::new(ScyllaDriverRuntime::new()?);
        let mut backend = runtime.run(async move {
            let nodes: Vec<&str> = contact_points
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .collect();
            if nodes.is_empty() {
                return Err("UPDATES_SCYLLA_CONTACT_POINTS is empty".to_string());
            }
            let session = Arc::new(
                SessionBuilder::new()
                    .known_nodes(&nodes)
                    .build()
                    .await
                    .map_err(|error| format!("create scylla session failed: {error}"))?,
            );
            if init_schema {
                Self::new_with_schema(session, keyspace).await
            } else {
                Self::new(session, keyspace)
            }
        })?;
        backend.driver_runtime = Some(runtime);
        tracing::debug!(keyspace = %backend.keyspace, "Scylla Updates driver initialized");
        Ok(backend)
    }

    /// 创建后端实例（默认 TTL=300s，LWT 重试 32 次）。
    pub fn new(session: Arc<Session>, keyspace: impl Into<String>) -> Result<Self, String> {
        Self::new_with_options(session, keyspace, Duration::from_secs(300), 32)
    }

    /// 创建后端实例（可配置 seq_queue TTL 与 LWT 重试次数）。
    pub fn new_with_options(
        session: Arc<Session>,
        keyspace: impl Into<String>,
        seq_queue_ttl: Duration,
        lwt_max_retries: usize,
    ) -> Result<Self, String> {
        let keyspace = keyspace.into();
        if !validate_keyspace_name(&keyspace) {
            return Err(format!("invalid scylla keyspace name: {keyspace}"));
        }
        Ok(Self {
            session,
            driver_runtime: None,
            keyspace,
            seq_queue_ttl,
            lwt_max_retries: lwt_max_retries.max(1),
        })
    }

    /// 创建后端实例并初始化 schema。
    pub async fn new_with_schema(
        session: Arc<Session>,
        keyspace: impl Into<String>,
    ) -> Result<Self, String> {
        let keyspace = keyspace.into();
        ensure_updates_schema(&session, &keyspace).await?;
        Self::new(session, keyspace)
    }

    pub fn current_confirmed_qts(&self, key: UpdatePartitionKey) -> i64 {
        self.current_counter(key, CounterColumn::ConfirmedQts)
            .unwrap_or(0)
    }

    pub fn update_confirmed_qts(&self, key: UpdatePartitionKey, confirmed_qts: i64) {
        let _ = self.update_monotonic_counter(key, CounterColumn::ConfirmedQts, confirmed_qts);
    }

    pub fn current_deleted_pts(&self, key: UpdatePartitionKey) -> i64 {
        self.current_counter(key, CounterColumn::DeletedPts)
            .unwrap_or(0)
    }

    pub fn update_deleted_pts(&self, key: UpdatePartitionKey, deleted_pts: i64) {
        let _ = self.update_monotonic_counter(key, CounterColumn::DeletedPts, deleted_pts);
    }

    pub fn current_deleted_qts(&self, key: UpdatePartitionKey) -> i64 {
        self.current_counter(key, CounterColumn::DeletedQts)
            .unwrap_or(0)
    }

    pub fn update_deleted_qts(&self, key: UpdatePartitionKey, deleted_qts: i64) {
        let _ = self.update_monotonic_counter(key, CounterColumn::DeletedQts, deleted_qts);
    }

    fn table_name(&self, table: &str) -> String {
        format!("{}.{}", self.keyspace, table)
    }

    fn find_external_push_failure(
        &self,
        failure_key: &str,
    ) -> Result<Option<ExternalPushFailureRecord>, UpdatesStorageError> {
        let failure_shard = external_push_failure_shard(failure_key);
        let failure_key = failure_key.to_owned();
        let session = Arc::clone(&self.session);
        let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT failure_id, app_id, user_id, device_ids, device_id, push_type, provider, endpoint_identity, provider_error, event_id_or_msg_id, attempt_count, first_failed_at, last_failed_at, next_retry_at, status, last_error, next_retry_at_or_status \
                         FROM {table} WHERE failure_shard = ? AND failure_id = ?"
                    ),
                    (failure_shard, failure_key),
                )
                .await
                .map_err(|error| format!("read external push failure failed: {error}"))?;
            let rows = external_push_failure_rows(result)?;
            Ok(rows.into_iter().next())
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("read external push failure failed: {error}"))
        })
    }

    fn update_external_push_failure_state(
        &self,
        failure_key: &str,
        status: ExternalPushFailureStatus,
        attempt: Option<u32>,
        next_retry_at: Option<i64>,
        last_error: Option<&str>,
        next_retry_at_or_status: String,
    ) -> Result<(), UpdatesStorageError> {
        let Some(current) = self.find_external_push_failure(failure_key)? else {
            return Ok(());
        };
        let attempt = attempt.unwrap_or(current.attempt_count);
        let last_failed_at = if status == ExternalPushFailureStatus::Pending {
            next_retry_at.unwrap_or(current.last_failed_at)
        } else {
            current.last_failed_at
        };
        let provider_error = if status == ExternalPushFailureStatus::Pending {
            last_error.unwrap_or(&current.provider_error).to_owned()
        } else {
            current.provider_error.clone()
        };
        let last_error = match status {
            ExternalPushFailureStatus::Succeeded => None,
            _ => last_error.map(str::to_owned).or(current.last_error),
        };
        let due_at = external_push_failure_due_at(status, next_retry_at, current.first_failed_at);
        let failure_shard = external_push_failure_shard(failure_key);
        let failure_key = failure_key.to_owned();
        let session = Arc::clone(&self.session);
        let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!(
                        "UPDATE {table} SET status = ?, attempt_count = ?, last_failed_at = ?, next_retry_at = ?, provider_error = ?, last_error = ?, next_retry_at_or_status = ?, due_at = ? \
                         WHERE failure_shard = ? AND failure_id = ?"
                    ),
                    (
                        status.as_str(),
                        saturating_external_push_attempt(attempt),
                        last_failed_at,
                        next_retry_at,
                        provider_error,
                        last_error,
                        next_retry_at_or_status,
                        due_at,
                        failure_shard,
                        failure_key,
                    ),
                )
                .await
                .map_err(|error| format!("update external push failure state failed: {error}"))?;
            Ok(())
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!(
                "update external push failure state failed: {error}"
            ))
        })
    }

    fn run_async<F, T>(&self, future: F) -> Result<T, String>
    where
        F: Future<Output = Result<T, String>> + Send + 'static,
        T: Send + 'static,
    {
        if let Some(runtime) = &self.driver_runtime {
            return runtime.run(future);
        }
        if let Ok(handle) = Handle::try_current() {
            tokio::task::block_in_place(|| handle.block_on(future))
        } else {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| format!("build tokio runtime failed: {err}"))?;
            runtime.block_on(future)
        }
    }

    fn ensure_counter_row(&self, partition_key: String) -> Result<(), UpdatesStorageError> {
        let session = Arc::clone(&self.session);
        let table = self.table_name(COUNTERS_TABLE);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!(
                        "INSERT INTO {table} \
                        (partition_key, pts, seq, account_seq, delivery_seq, qts, confirmed_qts, deleted_pts, deleted_qts, updated_at) \
                        VALUES (?, 0, 0, 0, 0, 0, 0, 0, 0, ?) IF NOT EXISTS"
                    ),
                    (partition_key, Utc::now()),
                )
                .await
                .map_err(|err| format!("ensure counters row failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("ensure counters row failed: {err}")))
    }

    fn read_counter_state(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<CounterState, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        self.ensure_counter_row(partition_key.clone())?;

        let session = Arc::clone(&self.session);
        let table = self.table_name(COUNTERS_TABLE);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT pts, seq, account_seq, delivery_seq, qts, confirmed_qts, deleted_pts, deleted_qts \
                        FROM {table} WHERE partition_key = ?"
                    ),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("read counters failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("read counters rows decode failed: {err}"))?;
            let row = rows
                .maybe_first_row::<(i64, i64, i64, i64, i64, i64, i64, i64)>()
                .map_err(|err| format!("read counters first row decode failed: {err}"))?;
            Ok(match row {
                Some((
                    pts,
                    seq,
                    account_seq,
                    delivery_seq,
                    qts,
                    confirmed_qts,
                    deleted_pts,
                    deleted_qts,
                )) => CounterState {
                    pts,
                    seq,
                    account_seq,
                    delivery_seq,
                    qts,
                    confirmed_qts,
                    deleted_pts,
                    deleted_qts,
                },
                None => CounterState::default(),
            })
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("read counters failed: {err}")))
    }

    fn current_counter(
        &self,
        key: UpdatePartitionKey,
        column: CounterColumn,
    ) -> Result<i64, UpdatesStorageError> {
        let state = self.read_counter_state(key)?;
        Ok(match column {
            CounterColumn::Pts => state.pts,
            CounterColumn::Seq => state.seq,
            CounterColumn::AccountSeq => state.account_seq,
            CounterColumn::DeliverySeq => state.delivery_seq,
            CounterColumn::Qts => state.qts,
            CounterColumn::ConfirmedQts => state.confirmed_qts,
            CounterColumn::DeletedPts => state.deleted_pts,
            CounterColumn::DeletedQts => state.deleted_qts,
        })
    }

    fn increment_counter_lwt(
        &self,
        key: UpdatePartitionKey,
        column: CounterColumn,
    ) -> Result<i64, UpdatesStorageError> {
        self.advance_counter_lwt(key, column, 1)
    }

    fn advance_counter_lwt(
        &self,
        key: UpdatePartitionKey,
        column: CounterColumn,
        count: i32,
    ) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "{}_count must be positive, got {count}",
                column.as_cql()
            )));
        }

        let partition_key = key.to_db_key();
        self.ensure_counter_row(partition_key.clone())?;

        for _ in 0..self.lwt_max_retries {
            let current = self.current_counter(key, column)?;
            let next = current.saturating_add(count as i64);

            let session = Arc::clone(&self.session);
            let table = self.table_name(COUNTERS_TABLE);
            let query = scylla_counter_lwt_update_cql(&table, column);
            let partition_key_owned = partition_key.clone();
            let applied = self
                .run_async(async move {
                    let result = session
                        .query_unpaged(query, (next, Utc::now(), partition_key_owned, current))
                        .await
                        .map_err(|err| format!("lwt advance counter query failed: {err}"))?;
                    parse_lwt_applied(result)
                })
                .map_err(|err| {
                    UpdatesStorageError::QueryFailed(format!(
                        "lwt advance counter execution failed: {err}"
                    ))
                })?;

            if applied {
                return Ok(next);
            }
        }

        Err(UpdatesStorageError::QueryFailed(
            "scylla lwt counter advance exhausted retries".to_string(),
        ))
    }

    fn update_monotonic_counter(
        &self,
        key: UpdatePartitionKey,
        column: CounterColumn,
        value: i64,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        self.ensure_counter_row(partition_key.clone())?;

        let session = Arc::clone(&self.session);
        let table = self.table_name(COUNTERS_TABLE);
        let column_name = column.as_cql().to_string();
        self.run_async(async move {
            let query = format!(
                "UPDATE {table} \
                 SET {column_name} = ?, updated_at = ? \
                 WHERE partition_key = ? IF {column_name} < ?"
            );
            let result = session
                .query_unpaged(query, (value, Utc::now(), partition_key, value))
                .await
                .map_err(|err| format!("lwt monotonic update failed: {err}"))?;
            let _ = parse_lwt_applied(result)?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("lwt monotonic update failed: {err}"))
        })
    }

    fn append_message_internal(
        &self,
        key: UpdatePartitionKey,
        table_name: &str,
        sort_column: &str,
        sort_value: i64,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(table_name);
        let payload = encode_uk_update(&message.update);
        let channel_id = message.channel_id.unwrap_or(0);
        let query = format!(
            "INSERT INTO {table} \
            (partition_key, app_id, user_id, device_id, channel_id, pts, qts, seq, \
             pts_count, qts_count, target_device_id, account_seq, delivery_seq, payload, created_at) \
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        );
        let event_id = message.event_id.clone();
        let event_id_update_query = format!(
            "UPDATE {table} SET event_id = ? WHERE partition_key = ? AND {sort_column} = ?"
        );
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            session
                .query_unpaged(
                    query,
                    (
                        partition_key.clone(),
                        message.app_id,
                        message.user_id,
                        message.device_id,
                        channel_id,
                        message.pts,
                        message.qts,
                        message.seq,
                        message.pts_count,
                        message.qts_count,
                        message.target_device_id,
                        message.account_seq,
                        message.delivery_seq,
                        payload,
                        Utc::now(),
                    ),
                )
                .await
                .map_err(|err| format!("append message failed: {err}"))?;
            if let Some(event_id) = event_id {
                session
                    .query_unpaged(event_id_update_query, (event_id, partition_key, sort_value))
                    .await
                    .map_err(|err| format!("append message event_id update failed: {err}"))?;
            }
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("append message failed: {err}")))
    }

    fn list_pts_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(PTS_TABLE);
        let projection = scylla_message_projection();
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT {projection} \
                         FROM {table} WHERE partition_key = ? AND pts > ? ORDER BY pts ASC"
                    ),
                    (partition_key, from_pts),
                )
                .await
                .map_err(|err| format!("list pts messages failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("list pts rows decode failed: {err}"))?;
            let iter = rows
                .rows::<MessageRow>()
                .map_err(|err| format!("list pts rows typed decode failed: {err}"))?;

            let mut messages = Vec::new();
            for row in iter {
                let row = row.map_err(|err| format!("list pts row decode failed: {err}"))?;
                messages.push(message_row_to_update_message(
                    row,
                    false,
                    MessageCountFallback::Pts,
                ));
            }
            Ok(messages)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("list pts messages failed: {err}")))
    }

    fn list_qts_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_qts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(QTS_TABLE);
        let projection = scylla_message_projection();
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT {projection} \
                         FROM {table} WHERE partition_key = ? AND qts > ? ORDER BY qts ASC"
                    ),
                    (partition_key, from_qts),
                )
                .await
                .map_err(|err| format!("list qts messages failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("list qts rows decode failed: {err}"))?;
            let iter = rows
                .rows::<MessageRow>()
                .map_err(|err| format!("list qts rows typed decode failed: {err}"))?;

            let mut messages = Vec::new();
            for row in iter {
                let row = row.map_err(|err| format!("list qts row decode failed: {err}"))?;
                messages.push(message_row_to_update_message(
                    row,
                    false,
                    MessageCountFallback::Qts,
                ));
            }
            Ok(messages)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("list qts messages failed: {err}")))
    }

    fn list_channel_messages_since_internal(
        &self,
        key: UpdatePartitionKey,
        from_pts: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(CHANNEL_TABLE);
        let projection = scylla_message_projection();
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT {projection} \
                         FROM {table} WHERE partition_key = ? AND pts > ? ORDER BY pts ASC"
                    ),
                    (partition_key, from_pts),
                )
                .await
                .map_err(|err| format!("list channel messages failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("list channel rows decode failed: {err}"))?;
            let iter = rows
                .rows::<MessageRow>()
                .map_err(|err| format!("list channel rows typed decode failed: {err}"))?;

            let mut messages = Vec::new();
            for row in iter {
                let row = row.map_err(|err| format!("list channel row decode failed: {err}"))?;
                messages.push(message_row_to_update_message(
                    row,
                    true,
                    MessageCountFallback::Channel,
                ));
            }
            Ok(messages)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("list channel messages failed: {err}"))
        })
    }

    fn enqueue_seq_queue_internal(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let ttl_secs = self.seq_queue_ttl.as_secs().max(1) as i32;
        let expires_at = Utc::now() + chrono::Duration::seconds(ttl_secs as i64);
        let nonce = current_unix_timestamp_nanos();
        let channel_id = message.channel_id.unwrap_or(0);
        let payload = encode_uk_update(&message.update);
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let query = format!(
                "INSERT INTO {table} \
                (partition_key, seq, nonce, app_id, user_id, device_id, channel_id, pts, qts, payload, expires_at, created_at) \
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) USING TTL ?"
            );
            session
                .query_unpaged(
                    query,
                    (
                        partition_key.clone(),
                        message.seq,
                        nonce,
                        message.app_id,
                        message.user_id,
                        message.device_id,
                        channel_id,
                        message.pts,
                        message.qts,
                        payload,
                        expires_at,
                        Utc::now(),
                        ttl_secs,
                    ),
                )
                .await
                .map_err(|err| format!("enqueue seq queue failed: {err}"))?;
            let update_query = format!(
                "UPDATE {table} USING TTL ? \
                 SET pts_count = ?, qts_count = ?, target_device_id = ?, account_seq = ?, delivery_seq = ?, event_id = ? \
                 WHERE partition_key = ? AND seq = ? AND nonce = ?"
            );
            session
                .query_unpaged(
                    update_query,
                    (
                        ttl_secs,
                        message.pts_count,
                        message.qts_count,
                        message.target_device_id,
                        message.account_seq,
                        message.delivery_seq,
                        message.event_id,
                        partition_key,
                        message.seq,
                        nonce,
                    ),
                )
                .await
                .map_err(|err| format!("enqueue seq queue fields update failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("enqueue seq queue failed: {err}")))
    }

    fn dequeue_seq_queue_batch_internal(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let fetch_limit = (limit.max(1) * 4) as i32;
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let projection = scylla_seq_queue_projection();
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT {projection} \
                         FROM {table} WHERE partition_key = ? LIMIT ?"
                    ),
                    (partition_key.clone(), fetch_limit),
                )
                .await
                .map_err(|err| format!("dequeue seq queue select failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("dequeue seq queue rows decode failed: {err}"))?;
            let iter = rows
                .rows::<SeqQueueRow>()
                .map_err(|err| format!("dequeue seq queue typed rows decode failed: {err}"))?;

            let mut selected = Vec::new();
            for row in iter {
                let row =
                    row.map_err(|err| format!("dequeue seq queue row decode failed: {err}"))?;
                selected.push(seq_queue_row_to_update_message(row));
            }

            selected.sort_by(|lhs, rhs| lhs.0.cmp(&rhs.0).then(lhs.1.cmp(&rhs.1)));

            let now = Utc::now();
            let mut batch = Vec::with_capacity(limit.max(1));
            for (seq, nonce, expires_at, message) in selected {
                let delete_query = format!(
                    "DELETE FROM {table} WHERE partition_key = ? AND seq = ? AND nonce = ?"
                );
                session
                    .query_unpaged(delete_query, (partition_key.clone(), seq, nonce))
                    .await
                    .map_err(|err| format!("dequeue seq queue delete failed: {err}"))?;

                if expires_at <= now {
                    continue;
                }
                batch.push(message);
                if batch.len() >= limit.max(1) {
                    break;
                }
            }

            Ok(batch)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("dequeue seq queue failed: {err}")))
    }

    fn save_cleanup_task_internal(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let statuses = [
                task_status_to_db_value(TaskStatus::Pending),
                task_status_to_db_value(TaskStatus::Running),
                task_status_to_db_value(TaskStatus::Completed),
                task_status_to_db_value(TaskStatus::Failed),
            ];

            let mut created_at = None::<DateTime<Utc>>;
            for status in statuses {
                let select_result = session
                    .query_unpaged(
                        format!(
                            "SELECT created_at FROM {table} WHERE status = ? AND id = ? ALLOW FILTERING"
                        ),
                        (status, task.id.as_str()),
                    )
                    .await
                    .map_err(|err| format!("select existing cleanup task failed: {err}"))?;
                let rows = select_result
                    .into_rows_result()
                    .map_err(|err| format!("decode existing cleanup task rows failed: {err}"))?;
                let iter = rows
                    .rows::<(DateTime<Utc>,)>()
                    .map_err(|err| format!("typed decode existing cleanup task rows failed: {err}"))?;
                for row in iter {
                    let (existing_created_at,) =
                        row.map_err(|err| format!("decode existing cleanup task row failed: {err}"))?;
                    created_at = Some(match created_at {
                        Some(prev) => prev.min(existing_created_at),
                        None => existing_created_at,
                    });
                    session
                        .query_unpaged(
                            format!(
                                "DELETE FROM {table} WHERE status = ? AND created_at = ? AND id = ?"
                            ),
                            (status, existing_created_at, task.id.as_str()),
                        )
                        .await
                        .map_err(|err| format!("delete existing cleanup task failed: {err}"))?;
                }
            }

            let now = Utc::now();
            let created_at = created_at.unwrap_or(now);
            session
                .query_unpaged(
                    format!(
                        "INSERT INTO {table} \
                         (status, created_at, id, partition_key, task_type, shard_id, parameters, retry_count, scheduled_at, started_at, completed_at, error_message, updated_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                    ),
                    (
                        task_status_to_db_value(task.status),
                        created_at,
                        task.id,
                        task.partition.to_db_key(),
                        cleanup_task_type_to_db_value(task.task_type),
                        task.shard_id,
                        task.parameters,
                        task.retry_count,
                        task.scheduled_at,
                        task.started_at,
                        task.completed_at,
                        task.error_message,
                        now,
                    ),
                )
                .await
                .map_err(|err| format!("insert cleanup task failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("save cleanup task failed: {err}")))
    }

    fn pending_cleanup_tasks_internal(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let fetch_limit = limit.max(1) as i32;
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
                         FROM {table} WHERE status = ? AND shard_id = ? LIMIT ? ALLOW FILTERING"
                    ),
                    (
                        task_status_to_db_value(TaskStatus::Pending),
                        shard_id,
                        fetch_limit,
                    ),
                )
                .await
                .map_err(|err| format!("select pending cleanup tasks failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("decode pending cleanup rows failed: {err}"))?;
            let iter = rows
                .rows::<(
                    String,
                    String,
                    String,
                    String,
                    i32,
                    String,
                    i32,
                    DateTime<Utc>,
                    i64,
                    Option<i64>,
                    Option<i64>,
                    Option<String>,
                )>()
                .map_err(|err| format!("typed decode pending cleanup rows failed: {err}"))?;

            let mut tasks = Vec::new();
            for row in iter {
                let (
                    id,
                    partition_key,
                    task_type,
                    status,
                    row_shard_id,
                    parameters,
                    retry_count,
                    created_at,
                    scheduled_at,
                    started_at,
                    completed_at,
                    error_message,
                ) =
                    row.map_err(|err| format!("decode pending cleanup row failed: {err}"))?;
                if let Some(partition) = UpdatePartitionKey::from_db_key(&partition_key) {
                    tasks.push((
                        created_at,
                        CleanupTask {
                            id,
                            partition,
                            task_type: cleanup_task_type_from_db_value(&task_type),
                            status: task_status_from_db_value(&status),
                            shard_id: row_shard_id,
                            parameters,
                            retry_count,
                            created_at: created_at.timestamp(),
                            scheduled_at,
                            started_at,
                            completed_at,
                            error_message,
                        },
                    ));
                }
            }
            tasks.sort_by(|lhs, rhs| lhs.0.cmp(&rhs.0).then(lhs.1.id.cmp(&rhs.1.id)));
            Ok(tasks
                .into_iter()
                .take(limit.max(1))
                .map(|(_, task)| task)
                .collect())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("list pending cleanup tasks failed: {err}")))
    }

    fn get_last_pushed_seq_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(PUSH_PROGRESS_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!("SELECT last_seq FROM {table} WHERE partition_key = ?"),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("select push progress failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("decode push progress rows failed: {err}"))?;
            let row = rows
                .maybe_first_row::<(i64,)>()
                .map_err(|err| format!("decode push progress first row failed: {err}"))?;
            Ok(row.map(|(last_seq,)| last_seq).unwrap_or(0))
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("read push progress failed: {err}"))
        })
    }

    fn ensure_push_progress_row(&self, partition_key: String) -> Result<(), UpdatesStorageError> {
        let table = self.table_name(PUSH_PROGRESS_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "INSERT INTO {table} (partition_key, last_seq, updated_at) \
                         VALUES (?, ?, ?) IF NOT EXISTS"
                    ),
                    (partition_key, 0_i64, Utc::now()),
                )
                .await
                .map_err(|err| format!("ensure push progress row failed: {err}"))?;
            let _ = parse_lwt_applied(result)?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("ensure push progress row failed: {err}"))
        })
    }

    fn set_last_pushed_seq_internal(
        &self,
        key: UpdatePartitionKey,
        seq: i64,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        self.ensure_push_progress_row(partition_key.clone())?;

        for _ in 0..self.lwt_max_retries {
            let current = self.get_last_pushed_seq_internal(key)?;
            if seq <= current {
                return Ok(());
            }

            let table = self.table_name(PUSH_PROGRESS_TABLE);
            let session = Arc::clone(&self.session);
            let partition_key_owned = partition_key.clone();
            let applied = self
                .run_async(async move {
                    let result = session
                        .query_unpaged(
                            scylla_push_progress_monotonic_update_cql(&table),
                            (seq, Utc::now(), partition_key_owned, current),
                        )
                        .await
                        .map_err(|err| format!("write push progress failed: {err}"))?;
                    parse_lwt_applied(result)
                })
                .map_err(|err| {
                    UpdatesStorageError::QueryFailed(format!("write push progress failed: {err}"))
                })?;

            if applied {
                return Ok(());
            }
        }

        Err(UpdatesStorageError::QueryFailed(
            "scylla push progress monotonic update exhausted retries".to_string(),
        ))
    }

    fn reset_counter(
        &self,
        key: UpdatePartitionKey,
        column: CounterColumn,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        self.ensure_counter_row(partition_key.clone())?;
        let table = self.table_name(COUNTERS_TABLE);
        let session = Arc::clone(&self.session);
        let column_name = column.as_cql().to_string();
        self.run_async(async move {
            let query = format!(
                "UPDATE {table} SET {column_name} = ?, updated_at = ? WHERE partition_key = ?"
            );
            session
                .query_unpaged(query, (0_i64, Utc::now(), partition_key))
                .await
                .map_err(|err| format!("reset counter failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("reset counter failed: {err}")))
    }

    fn list_messages_range_internal(
        &self,
        key: UpdatePartitionKey,
        table_name: &str,
        sort_column: &str,
        min_value: i64,
        max_value: i64,
        preserve_channel: bool,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(table_name);
        let session = Arc::clone(&self.session);
        let projection = scylla_message_projection();
        let fallback = match table_name {
            PTS_TABLE => MessageCountFallback::Pts,
            QTS_TABLE => MessageCountFallback::Qts,
            CHANNEL_TABLE => MessageCountFallback::Channel,
            _ => MessageCountFallback::Pts,
        };
        let query = format!(
            "SELECT {projection} \
             FROM {table} WHERE partition_key = ? AND {sort_column} >= ? AND {sort_column} <= ? ORDER BY {sort_column} ASC"
        );
        self.run_async(async move {
            let result = session
                .query_unpaged(query, (partition_key, min_value, max_value))
                .await
                .map_err(|err| format!("list messages range failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("list messages range rows decode failed: {err}"))?;
            let iter = rows
                .rows::<MessageRow>()
                .map_err(|err| format!("list messages range typed rows decode failed: {err}"))?;

            let mut messages = Vec::new();
            for row in iter {
                let row =
                    row.map_err(|err| format!("list messages range row decode failed: {err}"))?;
                messages.push(message_row_to_update_message(
                    row,
                    preserve_channel,
                    fallback,
                ));
            }
            Ok(messages)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("list messages range failed: {err}"))
        })
    }

    fn delete_messages_before_internal(
        &self,
        key: UpdatePartitionKey,
        table_name: &str,
        sort_column: &str,
        before_value: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(table_name);
        let session = Arc::clone(&self.session);
        let select_query = format!(
            "SELECT {sort_column} FROM {table} WHERE partition_key = ? AND {sort_column} < ?"
        );
        let delete_query =
            format!("DELETE FROM {table} WHERE partition_key = ? AND {sort_column} = ?");
        self.run_async(async move {
            let result = session
                .query_unpaged(select_query, (partition_key.clone(), before_value))
                .await
                .map_err(|err| format!("select messages before failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("decode messages before rows failed: {err}"))?;
            let iter = rows
                .rows::<(i64,)>()
                .map_err(|err| format!("typed decode messages before rows failed: {err}"))?;

            let mut deleted = 0_u64;
            for row in iter {
                let (value,) =
                    row.map_err(|err| format!("decode messages before row failed: {err}"))?;
                session
                    .query_unpaged(delete_query.clone(), (partition_key.clone(), value))
                    .await
                    .map_err(|err| format!("delete message before failed: {err}"))?;
                deleted = deleted.saturating_add(1);
            }
            Ok(deleted)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("delete messages before failed: {err}"))
        })
    }

    fn delete_all_messages_internal(
        &self,
        key: UpdatePartitionKey,
        table_name: &str,
    ) -> Result<u64, UpdatesStorageError> {
        let count = self.count_messages_internal(key, table_name)?;
        let partition_key = key.to_db_key();
        let table = self.table_name(table_name);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!("DELETE FROM {table} WHERE partition_key = ?"),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("delete all messages failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("delete all messages failed: {err}"))
        })?;
        Ok(count)
    }

    fn count_messages_internal(
        &self,
        key: UpdatePartitionKey,
        table_name: &str,
    ) -> Result<u64, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(table_name);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!("SELECT COUNT(*) FROM {table} WHERE partition_key = ?"),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("count messages failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("count messages rows decode failed: {err}"))?;
            let row = rows
                .maybe_first_row::<(i64,)>()
                .map_err(|err| format!("count messages first row decode failed: {err}"))?;
            Ok(row.map(|(count,)| count.max(0) as u64).unwrap_or(0))
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("count messages failed: {err}")))
    }

    fn get_seq_queue_after_internal(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let fetch_limit = limit.max(1) as i32;
        let projection = scylla_seq_queue_projection();
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT {projection} \
                         FROM {table} WHERE partition_key = ? LIMIT ?"
                    ),
                    (partition_key, fetch_limit),
                )
                .await
                .map_err(|err| format!("get seq_queue after failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("get seq_queue after rows decode failed: {err}"))?;
            let iter = rows
                .rows::<SeqQueueRow>()
                .map_err(|err| format!("get seq_queue after typed rows decode failed: {err}"))?;
            let now = Utc::now();
            let mut out = Vec::new();
            for row in iter {
                let row =
                    row.map_err(|err| format!("get seq_queue after row decode failed: {err}"))?;
                let (_seq, _nonce, expires_at, message) = seq_queue_row_to_update_message(row);
                if expires_at <= now || message.delivery_seq.is_none_or(|seq| seq <= after_seq) {
                    continue;
                }
                out.push(message);
            }
            out.sort_by_key(|message| message.delivery_seq.unwrap_or(i64::MAX));
            Ok(out)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("get seq_queue after failed: {err}"))
        })
    }

    fn count_seq_queue_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!("SELECT expires_at FROM {table} WHERE partition_key = ?"),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("count seq_queue select failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("count seq_queue rows decode failed: {err}"))?;
            let iter = rows
                .rows::<(DateTime<Utc>,)>()
                .map_err(|err| format!("count seq_queue typed rows decode failed: {err}"))?;
            let now = Utc::now();
            let mut count = 0_u64;
            for row in iter {
                let (expires_at,) =
                    row.map_err(|err| format!("count seq_queue row decode failed: {err}"))?;
                if expires_at > now {
                    count = count.saturating_add(1);
                }
            }
            Ok(count)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("count seq_queue failed: {err}")))
    }

    fn delete_seq_queue_before_internal(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!("SELECT seq, nonce, delivery_seq FROM {table} WHERE partition_key = ?"),
                    (partition_key.clone(),),
                )
                .await
                .map_err(|err| format!("select seq_queue before failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("decode seq_queue before rows failed: {err}"))?;
            let iter = rows
                .rows::<(i64, i64, Option<i64>)>()
                .map_err(|err| format!("typed decode seq_queue before rows failed: {err}"))?;
            let delete_query =
                format!("DELETE FROM {table} WHERE partition_key = ? AND seq = ? AND nonce = ?");

            let mut deleted = 0_u64;
            for row in iter {
                let (seq, nonce, delivery_seq) =
                    row.map_err(|err| format!("decode seq_queue before row failed: {err}"))?;
                if delivery_seq.is_none_or(|seq| seq >= before_seq) {
                    continue;
                }
                session
                    .query_unpaged(delete_query.clone(), (partition_key.clone(), seq, nonce))
                    .await
                    .map_err(|err| format!("delete seq_queue before failed: {err}"))?;
                deleted = deleted.saturating_add(1);
            }
            Ok(deleted)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("delete seq_queue before failed: {err}"))
        })
    }

    fn delete_all_seq_queue_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<u64, UpdatesStorageError> {
        let count = self.count_seq_queue_internal(key)?;
        let partition_key = key.to_db_key();
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!("DELETE FROM {table} WHERE partition_key = ?"),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("delete all seq_queue failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("delete all seq_queue failed: {err}"))
        })?;
        Ok(count)
    }

    fn set_seq_queue_ttl_internal(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let session = Arc::clone(&self.session);
        let ttl = ttl_seconds.max(1) as i32;
        let expires_at = Utc::now() + chrono::Duration::seconds(ttl_seconds.max(1) as i64);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT seq, nonce FROM {table} WHERE partition_key = ?"
                    ),
                    (partition_key.clone(),),
                )
                .await
                .map_err(|err| format!("set seq_queue ttl select failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("set seq_queue ttl rows decode failed: {err}"))?;
            let iter = rows
                .rows::<(i64, i64)>()
                .map_err(|err| format!("set seq_queue ttl typed rows decode failed: {err}"))?;
            let update_query = format!(
                "UPDATE {table} USING TTL ? SET expires_at = ? WHERE partition_key = ? AND seq = ? AND nonce = ?"
            );
            for row in iter {
                let (seq, nonce) =
                    row.map_err(|err| format!("set seq_queue ttl row decode failed: {err}"))?;
                session
                    .query_unpaged(
                        update_query.clone(),
                        (ttl, expires_at, partition_key.clone(), seq, nonce),
                    )
                    .await
                    .map_err(|err| format!("set seq_queue ttl update failed: {err}"))?;
            }
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("set seq_queue ttl failed: {err}")))
    }

    fn persist_seq_queue_internal(
        &self,
        key: UpdatePartitionKey,
    ) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(SEQ_QUEUE_TABLE);
        let session = Arc::clone(&self.session);
        let far_future = Utc::now() + chrono::Duration::days(365 * 100);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT seq, nonce FROM {table} WHERE partition_key = ?"
                    ),
                    (partition_key.clone(),),
                )
                .await
                .map_err(|err| format!("persist seq_queue select failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("persist seq_queue rows decode failed: {err}"))?;
            let iter = rows
                .rows::<(i64, i64)>()
                .map_err(|err| format!("persist seq_queue typed rows decode failed: {err}"))?;
            let update_query = format!(
                "UPDATE {table} USING TTL 0 SET expires_at = ? WHERE partition_key = ? AND seq = ? AND nonce = ?"
            );
            for row in iter {
                let (seq, nonce) =
                    row.map_err(|err| format!("persist seq_queue row decode failed: {err}"))?;
                session
                    .query_unpaged(update_query.clone(), (far_future, partition_key.clone(), seq, nonce))
                    .await
                    .map_err(|err| format!("persist seq_queue update failed: {err}"))?;
            }
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("persist seq_queue failed: {err}")))
    }

    fn get_cleanup_by_id_internal(
        &self,
        task_id: &str,
    ) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let session = Arc::clone(&self.session);
        let task_id = task_id.to_string();
        self.run_async(async move {
            let statuses = [
                task_status_to_db_value(TaskStatus::Pending),
                task_status_to_db_value(TaskStatus::Running),
                task_status_to_db_value(TaskStatus::Completed),
                task_status_to_db_value(TaskStatus::Failed),
            ];

            for status in statuses {
                let result = session
                    .query_unpaged(
                        format!(
                            "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
                             FROM {table} WHERE status = ? AND id = ? ALLOW FILTERING"
                        ),
                        (status, task_id.as_str()),
                    )
                    .await
                    .map_err(|err| format!("select cleanup by id failed: {err}"))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|err| format!("decode cleanup by id rows failed: {err}"))?;
                let row = rows
                    .maybe_first_row::<(
                        String,
                        String,
                        String,
                        String,
                        i32,
                        String,
                        i32,
                        DateTime<Utc>,
                        i64,
                        Option<i64>,
                        Option<i64>,
                        Option<String>,
                    )>()
                    .map_err(|err| format!("decode cleanup by id first row failed: {err}"))?;

                if let Some((id, partition_key, task_type, row_status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message)) = row {
                    if let Some(partition) = UpdatePartitionKey::from_db_key(&partition_key) {
                        return Ok(Some(CleanupTask {
                            id,
                            partition,
                            task_type: cleanup_task_type_from_db_value(&task_type),
                            status: task_status_from_db_value(&row_status),
                            shard_id,
                            parameters,
                            retry_count,
                            created_at: created_at.timestamp(),
                            scheduled_at,
                            started_at,
                            completed_at,
                            error_message,
                        }));
                    }
                }
            }

            Ok(None)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("get cleanup by id failed: {err}")))
    }

    fn update_cleanup_status_internal(
        &self,
        task_id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        let mut task = self.get_cleanup_by_id_internal(task_id)?.ok_or_else(|| {
            UpdatesStorageError::QueryFailed(format!("cleanup task not found: {task_id}"))
        })?;
        task.status = status;
        task.error_message = error;
        let now = current_unix_timestamp_seconds();
        if status == TaskStatus::Running {
            task.started_at = Some(now);
        }
        if matches!(status, TaskStatus::Completed | TaskStatus::Failed) {
            task.completed_at = Some(now);
        }
        self.save_cleanup_task_internal(task)
    }

    fn delete_cleanup_task_internal(&self, task_id: &str) -> Result<(), UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let session = Arc::clone(&self.session);
        let task_id = task_id.to_string();
        self.run_async(async move {
            let statuses = [
                task_status_to_db_value(TaskStatus::Pending),
                task_status_to_db_value(TaskStatus::Running),
                task_status_to_db_value(TaskStatus::Completed),
                task_status_to_db_value(TaskStatus::Failed),
            ];

            for status in statuses {
                let result = session
                    .query_unpaged(
                        format!(
                            "SELECT created_at FROM {table} WHERE status = ? AND id = ? ALLOW FILTERING"
                        ),
                        (status, task_id.as_str()),
                    )
                    .await
                    .map_err(|err| format!("select cleanup task for delete failed: {err}"))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|err| format!("decode cleanup delete rows failed: {err}"))?;
                let iter = rows
                    .rows::<(DateTime<Utc>,)>()
                    .map_err(|err| format!("typed decode cleanup delete rows failed: {err}"))?;
                for row in iter {
                    let (created_at,) =
                        row.map_err(|err| format!("decode cleanup delete row failed: {err}"))?;
                    session
                        .query_unpaged(
                            format!(
                                "DELETE FROM {table} WHERE status = ? AND created_at = ? AND id = ?"
                            ),
                            (status, created_at, task_id.as_str()),
                        )
                        .await
                        .map_err(|err| format!("delete cleanup task row failed: {err}"))?;
                }
            }
            Ok(())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("delete cleanup task failed: {err}")))
    }

    fn count_cleanup_by_status_internal(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT COUNT(*) FROM {table} WHERE status = ? AND shard_id = ? ALLOW FILTERING"
                    ),
                    (task_status_to_db_value(status), shard_id),
                )
                .await
                .map_err(|err| format!("count cleanup by status failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("count cleanup by status rows decode failed: {err}"))?;
            let row = rows
                .maybe_first_row::<(i64,)>()
                .map_err(|err| format!("count cleanup by status first row decode failed: {err}"))?;
            Ok(row.map(|(count,)| count.max(0) as u64).unwrap_or(0))
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("count cleanup by status failed: {err}")))
    }

    fn get_failed_cleanup_tasks_internal(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let fetch_limit = limit.max(1) as i32;
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message \
                         FROM {table} WHERE status = ? AND shard_id = ? LIMIT ? ALLOW FILTERING"
                    ),
                    (
                        task_status_to_db_value(TaskStatus::Failed),
                        shard_id,
                        fetch_limit,
                    ),
                )
                .await
                .map_err(|err| format!("select failed cleanup tasks failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("decode failed cleanup rows failed: {err}"))?;
            let iter = rows
                .rows::<(
                    String,
                    String,
                    String,
                    String,
                    i32,
                    String,
                    i32,
                    DateTime<Utc>,
                    i64,
                    Option<i64>,
                    Option<i64>,
                    Option<String>,
                )>()
                .map_err(|err| format!("typed decode failed cleanup rows failed: {err}"))?;

            let mut tasks = Vec::new();
            for row in iter {
                let (id, partition_key, task_type, status, row_shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message) =
                    row.map_err(|err| format!("decode failed cleanup row failed: {err}"))?;
                if let Some(partition) = UpdatePartitionKey::from_db_key(&partition_key) {
                    tasks.push((
                        created_at,
                        CleanupTask {
                            id,
                            partition,
                            task_type: cleanup_task_type_from_db_value(&task_type),
                            status: task_status_from_db_value(&status),
                            shard_id: row_shard_id,
                            parameters,
                            retry_count,
                            created_at: created_at.timestamp(),
                            scheduled_at,
                            started_at,
                            completed_at,
                            error_message,
                        },
                    ));
                }
            }
            tasks.sort_by(|lhs, rhs| lhs.0.cmp(&rhs.0).then(lhs.1.id.cmp(&rhs.1.id)));
            Ok(tasks
                .into_iter()
                .take(limit.max(1))
                .map(|(_, task)| task)
                .collect())
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("get failed cleanup tasks failed: {err}")))
    }

    fn delete_completed_before_internal(&self, before: i64) -> Result<u64, UpdatesStorageError> {
        let table = self.table_name(CLEANUP_TABLE);
        let session = Arc::clone(&self.session);
        let before_dt = DateTime::<Utc>::from_timestamp(before, 0).ok_or_else(|| {
            UpdatesStorageError::QueryFailed(format!("invalid before timestamp: {before}"))
        })?;
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT created_at, id FROM {table} WHERE status = ? AND created_at < ?"
                    ),
                    (task_status_to_db_value(TaskStatus::Completed), before_dt),
                )
                .await
                .map_err(|err| format!("select completed cleanup tasks failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("decode completed cleanup rows failed: {err}"))?;
            let iter = rows
                .rows::<(DateTime<Utc>, String)>()
                .map_err(|err| format!("typed decode completed cleanup rows failed: {err}"))?;

            let mut deleted = 0_u64;
            for row in iter {
                let (created_at, id) =
                    row.map_err(|err| format!("decode completed cleanup row failed: {err}"))?;
                session
                    .query_unpaged(
                        format!(
                            "DELETE FROM {table} WHERE status = ? AND created_at = ? AND id = ?"
                        ),
                        (
                            task_status_to_db_value(TaskStatus::Completed),
                            created_at,
                            id,
                        ),
                    )
                    .await
                    .map_err(|err| format!("delete completed cleanup row failed: {err}"))?;
                deleted = deleted.saturating_add(1);
            }
            Ok(deleted)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!(
                "delete completed cleanup tasks failed: {err}"
            ))
        })
    }

    fn update_cleanup_shard_id_internal(
        &self,
        task_id: &str,
        new_shard_id: i32,
    ) -> Result<(), UpdatesStorageError> {
        let mut task = self.get_cleanup_by_id_internal(task_id)?.ok_or_else(|| {
            UpdatesStorageError::QueryFailed(format!("cleanup task not found: {task_id}"))
        })?;
        task.shard_id = new_shard_id;
        self.save_cleanup_task_internal(task)
    }

    fn delete_progress_internal(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let partition_key = key.to_db_key();
        let table = self.table_name(PUSH_PROGRESS_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!("DELETE FROM {table} WHERE partition_key = ?"),
                    (partition_key,),
                )
                .await
                .map_err(|err| format!("delete push progress failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!("delete push progress failed: {err}"))
        })
    }
}

impl PtsCounter for ScyllaUpdatesBackend {
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.increment_counter_lwt(key, CounterColumn::Pts)
    }

    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::Pts)
    }

    fn advance_pts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        self.advance_counter_lwt(key, CounterColumn::Pts, count)
    }

    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_monotonic_counter(key, CounterColumn::Pts, target_pts)
    }

    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.reset_counter(key, CounterColumn::Pts)
    }

    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::DeletedPts)
    }

    fn set_deleted_pts(
        &self,
        key: UpdatePartitionKey,
        pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_monotonic_counter(key, CounterColumn::DeletedPts, pts)
    }
}

impl SeqCounter for ScyllaUpdatesBackend {
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.increment_counter_lwt(key, CounterColumn::Seq)
    }

    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::Seq)
    }

    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.reset_counter(key, CounterColumn::Seq)
    }
}

impl AccountSeqCounter for ScyllaUpdatesBackend {
    fn next_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.increment_counter_lwt(key, CounterColumn::AccountSeq)
    }

    fn current_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::AccountSeq)
    }

    fn reset_account_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.reset_counter(key, CounterColumn::AccountSeq)
    }
}

impl DeliverySeqCounter for ScyllaUpdatesBackend {
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.increment_counter_lwt(key, CounterColumn::DeliverySeq)
    }

    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::DeliverySeq)
    }

    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.reset_counter(key, CounterColumn::DeliverySeq)
    }
}

impl QtsCounter for ScyllaUpdatesBackend {
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.increment_counter_lwt(key, CounterColumn::Qts)
    }

    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::Qts)
    }

    fn advance_qts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        self.advance_counter_lwt(key, CounterColumn::Qts, count)
    }

    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_monotonic_counter(key, CounterColumn::Qts, target_qts)
    }

    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.reset_counter(key, CounterColumn::Qts)
    }

    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_monotonic_counter(key, CounterColumn::ConfirmedQts, qts)
    }

    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::ConfirmedQts)
    }

    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, CounterColumn::DeletedQts)
    }

    fn set_deleted_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_monotonic_counter(key, CounterColumn::DeletedQts, qts)
    }
}

impl PtsMessageStore for ScyllaUpdatesBackend {
    fn append_pts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.append_message_internal(key, PTS_TABLE, "pts", message.pts, message)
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
        self.list_messages_range_internal(key, PTS_TABLE, "pts", min_pts, max_pts, false)
    }

    fn delete_pts_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_messages_before_internal(key, PTS_TABLE, "pts", before_pts)
    }

    fn delete_all_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_messages_internal(key, PTS_TABLE)
    }

    fn count_pts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_messages_internal(key, PTS_TABLE)
    }
}

impl QtsMessageStore for ScyllaUpdatesBackend {
    fn append_qts_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.append_message_internal(key, QTS_TABLE, "qts", message.qts, message)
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
        self.list_messages_range_internal(key, QTS_TABLE, "qts", min_qts, max_qts, false)
    }

    fn delete_qts_before(
        &self,
        key: UpdatePartitionKey,
        before_qts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_messages_before_internal(key, QTS_TABLE, "qts", before_qts)
    }

    fn delete_all_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_messages_internal(key, QTS_TABLE)
    }

    fn count_qts(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_messages_internal(key, QTS_TABLE)
    }
}

impl ChannelMessageStore for ScyllaUpdatesBackend {
    fn append_channel_message(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.append_message_internal(key, CHANNEL_TABLE, "pts", message.pts, message)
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
        self.list_messages_range_internal(key, CHANNEL_TABLE, "pts", min_pts, max_pts, true)
    }

    fn delete_channel_before(
        &self,
        key: UpdatePartitionKey,
        before_pts: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_messages_before_internal(key, CHANNEL_TABLE, "pts", before_pts)
    }

    fn delete_all_channel(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_messages_internal(key, CHANNEL_TABLE)
    }
}

impl SeqQueueStore for ScyllaUpdatesBackend {
    fn enqueue(
        &self,
        key: UpdatePartitionKey,
        message: UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        self.enqueue_seq_queue_internal(key, message)
    }

    fn enqueue_batch(
        &self,
        key: UpdatePartitionKey,
        messages: Vec<UpdateMessage>,
    ) -> Result<(), UpdatesStorageError> {
        for msg in messages {
            self.enqueue_seq_queue_internal(key, msg)?;
        }
        Ok(())
    }

    fn get_after(
        &self,
        key: UpdatePartitionKey,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.get_seq_queue_after_internal(key, after_seq, limit)
    }

    fn dequeue_batch(
        &self,
        key: UpdatePartitionKey,
        limit: usize,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        self.dequeue_seq_queue_batch_internal(key, limit)
    }

    fn count(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.count_seq_queue_internal(key)
    }

    fn delete_before(
        &self,
        key: UpdatePartitionKey,
        before_seq: i64,
    ) -> Result<u64, UpdatesStorageError> {
        self.delete_seq_queue_before_internal(key, before_seq)
    }

    fn delete_all(&self, key: UpdatePartitionKey) -> Result<u64, UpdatesStorageError> {
        self.delete_all_seq_queue_internal(key)
    }

    fn set_ttl(
        &self,
        key: UpdatePartitionKey,
        ttl_seconds: u64,
    ) -> Result<(), UpdatesStorageError> {
        self.set_seq_queue_ttl_internal(key, ttl_seconds)
    }

    fn persist(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.persist_seq_queue_internal(key)
    }

    fn exists(&self, key: UpdatePartitionKey) -> Result<bool, UpdatesStorageError> {
        self.count_seq_queue_internal(key).map(|count| count > 0)
    }
}

impl CleanupTaskStore for ScyllaUpdatesBackend {
    fn save_task(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        self.save_cleanup_task_internal(task)
    }

    fn pending_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.pending_cleanup_tasks_internal(shard_id, limit)
    }

    fn claim_pending(&self, task: &CleanupTask) -> Result<bool, UpdatesStorageError> {
        // The legacy schema moves rows across status partitions. Recheck the
        // snapshot before the existing move while the atomic format is pending.
        let Some(current) = self.get_cleanup_by_id_internal(&task.id)? else {
            return Ok(false);
        };
        if !current.matches_attempt(task, TaskStatus::Pending) {
            return Ok(false);
        }
        self.update_cleanup_status_internal(&task.id, TaskStatus::Running, None)?;
        Ok(true)
    }

    fn requeue_failed(
        &self,
        task: &CleanupTask,
        max_retries: i32,
    ) -> Result<bool, UpdatesStorageError> {
        let Some(mut current) = self.get_cleanup_by_id_internal(&task.id)? else {
            return Ok(false);
        };
        if !current.matches_attempt(task, TaskStatus::Failed) || !current.prepare_retry(max_retries)
        {
            return Ok(false);
        }
        self.save_cleanup_task_internal(current)?;
        Ok(true)
    }

    fn update_status(
        &self,
        task_id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        self.update_cleanup_status_internal(task_id, status, error)
    }

    fn delete_task(&self, task_id: &str) -> Result<(), UpdatesStorageError> {
        self.delete_cleanup_task_internal(task_id)
    }

    fn get_by_id(&self, task_id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        self.get_cleanup_by_id_internal(task_id)
    }

    fn count_by_status(
        &self,
        shard_id: i32,
        status: TaskStatus,
    ) -> Result<u64, UpdatesStorageError> {
        self.count_cleanup_by_status_internal(shard_id, status)
    }

    fn get_failed_tasks(
        &self,
        shard_id: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.get_failed_cleanup_tasks_internal(shard_id, limit)
    }

    fn delete_completed_before(&self, before: i64) -> Result<u64, UpdatesStorageError> {
        self.delete_completed_before_internal(before)
    }

    fn update_shard_id(&self, task_id: &str, new_shard_id: i32) -> Result<(), UpdatesStorageError> {
        self.update_cleanup_shard_id_internal(task_id, new_shard_id)
    }
}

impl DevicePushProgress for ScyllaUpdatesBackend {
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

impl DeliveryMsgIdMapStore for ScyllaUpdatesBackend {
    fn put_mapping(&self, mapping: DeliveryMsgIdMapping) -> Result<(), UpdatesStorageError> {
        let table = self.table_name(DELIVERY_MSG_ID_MAP_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!(
                        "INSERT INTO {table} \
                         (app_id, user_id, device_id, msg_id, delivery_seq, created_at, expires_at, updated_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
                    ),
                    (
                        mapping.app_id,
                        mapping.user_id,
                        mapping.device_id,
                        mapping.msg_id,
                        mapping.delivery_seq,
                        mapping.created_at,
                        mapping.expires_at,
                        Utc::now(),
                    ),
                )
                .await
                .map_err(|err| format!("put delivery msg_id mapping failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!(
                "put delivery msg_id mapping failed: {err}"
            ))
        })
    }

    fn get_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<Option<DeliveryMsgIdMapping>, UpdatesStorageError> {
        let table = self.table_name(DELIVERY_MSG_ID_MAP_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT app_id, user_id, device_id, msg_id, delivery_seq, created_at, expires_at \
                         FROM {table} WHERE app_id = ? AND user_id = ? AND device_id = ? AND msg_id = ?"
                    ),
                    (app_id, user_id, device_id, msg_id),
                )
                .await
                .map_err(|err| format!("get delivery msg_id mapping failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("get delivery msg_id mapping rows decode failed: {err}"))?;
            let Some(row) = rows
                .maybe_first_row::<(i64, i64, i64, i64, i64, i64, i64)>()
                .map_err(|err| {
                    format!("get delivery msg_id mapping typed row decode failed: {err}")
                })?
            else {
                return Ok(None);
            };
            let mapping = delivery_msg_id_mapping_from_tuple(row);
            if mapping.is_expired_at(current_unix_timestamp_seconds()) {
                session
                    .query_unpaged(
                        format!(
                            "DELETE FROM {table} WHERE app_id = ? AND user_id = ? AND device_id = ? AND msg_id = ?"
                        ),
                        (app_id, user_id, device_id, msg_id),
                    )
                    .await
                    .map_err(|err| format!("delete expired delivery msg_id mapping failed: {err}"))?;
                return Ok(None);
            }
            Ok(Some(mapping))
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!(
                "get delivery msg_id mapping failed: {err}"
            ))
        })
    }

    fn delete_mapping(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<(), UpdatesStorageError> {
        let table = self.table_name(DELIVERY_MSG_ID_MAP_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            session
                .query_unpaged(
                    format!(
                        "DELETE FROM {table} WHERE app_id = ? AND user_id = ? AND device_id = ? AND msg_id = ?"
                    ),
                    (app_id, user_id, device_id, msg_id),
                )
                .await
                .map_err(|err| format!("delete delivery msg_id mapping failed: {err}"))?;
            Ok(())
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!(
                "delete delivery msg_id mapping failed: {err}"
            ))
        })
    }

    fn delete_expired_mappings(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let table = self.table_name(DELIVERY_MSG_ID_MAP_TABLE);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "SELECT app_id, user_id, device_id, msg_id FROM {table} \
                         WHERE expires_at <= ? ALLOW FILTERING"
                    ),
                    (now_unix_seconds,),
                )
                .await
                .map_err(|err| format!("select expired delivery msg_id mappings failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("expired delivery msg_id mapping rows decode failed: {err}"))?;
            let iter = rows
                .rows::<(i64, i64, i64, i64)>()
                .map_err(|err| format!("expired delivery msg_id mapping typed rows decode failed: {err}"))?;
            let mut deleted = 0_u64;
            for row in iter {
                let (app_id, user_id, device_id, msg_id) =
                    row.map_err(|err| format!("expired delivery msg_id mapping row decode failed: {err}"))?;
                session
                    .query_unpaged(
                        format!(
                            "DELETE FROM {table} WHERE app_id = ? AND user_id = ? AND device_id = ? AND msg_id = ?"
                        ),
                        (app_id, user_id, device_id, msg_id),
                    )
                    .await
                    .map_err(|err| format!("delete expired delivery msg_id mapping failed: {err}"))?;
                deleted = deleted.saturating_add(1);
            }
            Ok(deleted)
        })
        .map_err(|err| {
            UpdatesStorageError::QueryFailed(format!(
                "gc delivery msg_id mapping failed: {err}"
            ))
        })
    }
}

impl EventDedupStore for ScyllaUpdatesBackend {
    fn claim_event(&self, event_id: &str, expires_at: i64) -> Result<bool, UpdatesStorageError> {
        let table = self.table_name(EVENT_DEDUP_TABLE);
        let cql = scylla_event_dedup_claim_cql(&table);
        let session = Arc::clone(&self.session);
        let event_id = event_id.to_string();
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    cql,
                    (event_id, expires_at, current_unix_timestamp_seconds()),
                )
                .await
                .map_err(|err| format!("claim event dedup failed: {err}"))?;
            parse_lwt_applied(result)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("claim event dedup failed: {err}")))
    }

    fn delete_expired_events(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError> {
        let table = self.table_name(EVENT_DEDUP_TABLE);
        let select_cql = scylla_event_dedup_select_expired_cql(&table);
        let delete_cql = scylla_event_dedup_delete_cql(&table);
        let session = Arc::clone(&self.session);
        self.run_async(async move {
            let result = session
                .query_unpaged(select_cql, (now_unix_seconds,))
                .await
                .map_err(|err| format!("select expired event dedup rows failed: {err}"))?;
            let rows = result
                .into_rows_result()
                .map_err(|err| format!("expired event dedup rows decode failed: {err}"))?;
            let iter = rows
                .rows::<(String,)>()
                .map_err(|err| format!("expired event dedup typed rows decode failed: {err}"))?;
            let mut deleted = 0_u64;
            for row in iter {
                let (event_id,) =
                    row.map_err(|err| format!("expired event dedup row decode failed: {err}"))?;
                session
                    .query_unpaged(delete_cql.clone(), (event_id,))
                    .await
                    .map_err(|err| format!("delete expired event dedup row failed: {err}"))?;
                deleted = deleted.saturating_add(1);
            }
            Ok(deleted)
        })
        .map_err(|err| UpdatesStorageError::QueryFailed(format!("gc event dedup failed: {err}")))
    }
}

impl ExternalPushFailureStore for ScyllaUpdatesBackend {
    fn supports_retry_worker_claim_cas(&self) -> bool {
        true
    }

    /// Uses the existing conditional insert without overwriting a claimed or terminal job.
    fn enqueue_retry(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        let (insert_values, _) = external_push_failure_values(&record);
        let session = Arc::clone(&self.session);
        let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
        self.run_async(async move {
            session
                .query_unpaged(
                    scylla_external_push_failure_insert_cql(&table),
                    insert_values,
                )
                .await
                .map_err(|error| error.to_string())?;
            Ok(())
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("enqueue external push retry failed: {error}"))
        })
    }

    fn save_failure(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        let (insert_values, update_values) = external_push_failure_values(&record);
        let session = Arc::clone(&self.session);
        let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    scylla_external_push_failure_insert_cql(&table),
                    insert_values,
                )
                .await
                .map_err(|error| format!("insert external push failure failed: {error}"))?;
            if !parse_lwt_applied(result)? {
                session
                    .query_unpaged(
                        format!(
                            "UPDATE {table} SET app_id = ?, user_id = ?, device_ids = ?, device_id = ?, push_type = ?, provider = ?, endpoint_identity = ?, provider_error = ?, event_id_or_msg_id = ?, attempt_count = ?, last_failed_at = ?, next_retry_at = ?, status = ?, last_error = ?, next_retry_at_or_status = ?, due_at = ? \
                             WHERE failure_shard = ? AND failure_id = ?"
                        ),
                        update_values,
                    )
                    .await
                    .map_err(|error| format!("update external push failure failed: {error}"))?;
            }
            Ok(())
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("save external push failure failed: {error}"))
        })
    }

    fn list_failures(
        &self,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        let limit = bounded_external_push_limit(limit);
        let mut records = Vec::new();
        for shard in 0..EXTERNAL_PUSH_FAILURE_SHARD_COUNT {
            let session = Arc::clone(&self.session);
            let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
            let mut shard_records = self
                .run_async(async move {
                    let result = session
                        .query_unpaged(
                            format!(
                                "SELECT failure_id, app_id, user_id, device_ids, device_id, push_type, provider, endpoint_identity, provider_error, event_id_or_msg_id, attempt_count, first_failed_at, last_failed_at, next_retry_at, status, last_error, next_retry_at_or_status \
                                 FROM {table}_by_last_failed WHERE failure_shard = ? LIMIT ?"
                            ),
                            (shard, limit),
                        )
                        .await
                        .map_err(|error| format!("list external push failures failed: {error}"))?;
                    external_push_failure_rows(result)
                })
                .map_err(|error| {
                    UpdatesStorageError::QueryFailed(format!(
                        "list external push failures failed: {error}"
                    ))
                })?;
            records.append(&mut shard_records);
        }
        records.sort_by(|left, right| {
            right
                .last_failed_at
                .cmp(&left.last_failed_at)
                .then_with(|| left.failure_id.cmp(&right.failure_id))
        });
        records.truncate(limit as usize);
        Ok(records)
    }

    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        let limit = bounded_external_push_limit(limit);
        let mut records = Vec::new();
        for shard in 0..EXTERNAL_PUSH_FAILURE_SHARD_COUNT {
            let session = Arc::clone(&self.session);
            let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
            let mut shard_records = self
                .run_async(async move {
                    let result = session
                        .query_unpaged(
                            format!(
                                "SELECT failure_id, app_id, user_id, device_ids, device_id, push_type, provider, endpoint_identity, provider_error, event_id_or_msg_id, attempt_count, first_failed_at, last_failed_at, next_retry_at, status, last_error, next_retry_at_or_status \
                                 FROM {table}_due WHERE failure_shard = ? AND due_at <= ? LIMIT ?"
                            ),
                            (shard, now_unix_seconds, limit),
                        )
                        .await
                        .map_err(|error| format!("list due external push failures failed: {error}"))?;
                    external_push_failure_rows(result)
                })
                .map_err(|error| {
                    UpdatesStorageError::QueryFailed(format!(
                        "list due external push failures failed: {error}"
                    ))
                })?;
            records.append(&mut shard_records);
        }
        records.sort_by(|left, right| {
            left.next_retry_at
                .unwrap_or(left.first_failed_at)
                .cmp(&right.next_retry_at.unwrap_or(right.first_failed_at))
                .then_with(|| left.failure_id.cmp(&right.failure_id))
        });
        records.truncate(limit as usize);
        Ok(records)
    }

    fn mark_retrying(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_external_push_failure_state(
            failure_key,
            ExternalPushFailureStatus::Retrying,
            Some(attempt),
            Some(next_retry_at),
            None,
            format!("retrying:{attempt}:{next_retry_at}"),
        )
    }

    fn claim_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<bool, UpdatesStorageError> {
        let failure_shard = external_push_failure_shard(failure_key);
        let session = Arc::clone(&self.session);
        let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
        let failure_key = failure_key.to_owned();
        let status_line = format!("retrying:{attempt}:{next_retry_at}");
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "UPDATE {table} SET status = ?, attempt_count = ?, next_retry_at = ?, next_retry_at_or_status = ?, due_at = ? \
                         WHERE failure_shard = ? AND failure_id = ? IF status = ? AND attempt_count = ?"
                    ),
                    (
                        ExternalPushFailureStatus::Retrying.as_str(),
                        saturating_external_push_attempt(attempt),
                        next_retry_at,
                        status_line,
                        Some(next_retry_at),
                        failure_shard,
                        failure_key,
                        ExternalPushFailureStatus::Pending.as_str(),
                        saturating_external_push_attempt(expected_attempt),
                    ),
                )
                .await
                .map_err(|error| format!("claim external push failure failed: {error}"))?;
            parse_lwt_applied(result)
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("claim external push failure failed: {error}"))
        })
    }

    fn recover_expired_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        now_unix_seconds: i64,
    ) -> Result<bool, UpdatesStorageError> {
        let failure_shard = external_push_failure_shard(failure_key);
        let session = Arc::clone(&self.session);
        let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
        let failure_key = failure_key.to_owned();
        let status_line = format!("pending:{now_unix_seconds}");
        self.run_async(async move {
            let result = session
                .query_unpaged(
                    format!(
                        "UPDATE {table} SET status = ?, next_retry_at = ?, next_retry_at_or_status = ?, due_at = ? \
                         WHERE failure_shard = ? AND failure_id = ? IF status = ? AND attempt_count = ?"
                    ),
                    (
                        ExternalPushFailureStatus::Pending.as_str(),
                        now_unix_seconds,
                        status_line,
                        now_unix_seconds,
                        failure_shard,
                        failure_key,
                        ExternalPushFailureStatus::Retrying.as_str(),
                        saturating_external_push_attempt(expected_attempt),
                    ),
                )
                .await
                .map_err(|error| format!("recover external push retry failed: {error}"))?;
            parse_lwt_applied(result)
        })
        .map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("recover external push retry failed: {error}"))
        })
    }

    fn reschedule_pending(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
        last_error: &str,
    ) -> Result<(), UpdatesStorageError> {
        self.update_external_push_failure_state(
            failure_key,
            ExternalPushFailureStatus::Pending,
            Some(attempt),
            Some(next_retry_at),
            Some(last_error),
            format!("pending:{next_retry_at}"),
        )
    }

    fn mark_succeeded(&self, failure_key: &str) -> Result<(), UpdatesStorageError> {
        self.update_external_push_failure_state(
            failure_key,
            ExternalPushFailureStatus::Succeeded,
            None,
            None,
            None,
            "succeeded".to_string(),
        )
    }

    fn mark_terminal(&self, failure_key: &str, reason: &str) -> Result<(), UpdatesStorageError> {
        self.update_external_push_failure_state(
            failure_key,
            ExternalPushFailureStatus::Terminal,
            None,
            None,
            Some(reason),
            format!("terminal:{reason}"),
        )
    }

    fn len(&self) -> Result<usize, UpdatesStorageError> {
        let mut count = 0_usize;
        for shard in 0..EXTERNAL_PUSH_FAILURE_SHARD_COUNT {
            let session = Arc::clone(&self.session);
            let table = self.table_name(EXTERNAL_PUSH_FAILURES_TABLE);
            let shard_count = self
                .run_async(async move {
                    let result = session
                        .query_unpaged(
                            format!("SELECT COUNT(*) FROM {table} WHERE failure_shard = ?"),
                            (shard,),
                        )
                        .await
                        .map_err(|error| format!("count external push failures failed: {error}"))?;
                    let rows = result.into_rows_result().map_err(|error| {
                        format!("decode external push failure count failed: {error}")
                    })?;
                    rows.maybe_first_row::<(i64,)>()
                        .map_err(|error| {
                            format!("decode external push failure count row failed: {error}")
                        })?
                        .map(|(count,)| usize::try_from(count).unwrap_or(usize::MAX))
                        .ok_or_else(|| "external push failure count returned no row".to_string())
                })
                .map_err(|error| {
                    UpdatesStorageError::QueryFailed(format!(
                        "count external push failures failed: {error}"
                    ))
                })?;
            count = count.saturating_add(shard_count);
        }
        Ok(count)
    }
}

/// 返回核心表和外部 Push 索引 CQL（含 keyspace）。
pub fn updates_schema_cql_statements(keyspace: &str) -> Result<Vec<String>, String> {
    if !validate_keyspace_name(keyspace) {
        return Err(format!("invalid scylla keyspace name: {keyspace}"));
    }
    Ok(vec![
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{COUNTERS_TABLE} (\
             partition_key text PRIMARY KEY,\
             pts bigint,\
             seq bigint,\
             account_seq bigint,\
             delivery_seq bigint,\
             qts bigint,\
             confirmed_qts bigint,\
             deleted_pts bigint,\
             deleted_qts bigint,\
             updated_at timestamp\
             )"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{PTS_TABLE} (\
             partition_key text,\
             pts bigint,\
             app_id bigint,\
             user_id bigint,\
             device_id bigint,\
             channel_id bigint,\
             qts bigint,\
             seq bigint,\
             pts_count int,\
             qts_count int,\
             target_device_id bigint,\
             account_seq bigint,\
             delivery_seq bigint,\
             event_id text,\
             payload blob,\
             created_at timestamp,\
             PRIMARY KEY ((partition_key), pts)\
             ) WITH CLUSTERING ORDER BY (pts ASC)"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{QTS_TABLE} (\
             partition_key text,\
             qts bigint,\
             app_id bigint,\
             user_id bigint,\
             device_id bigint,\
             channel_id bigint,\
             pts bigint,\
             seq bigint,\
             pts_count int,\
             qts_count int,\
             target_device_id bigint,\
             account_seq bigint,\
             delivery_seq bigint,\
             event_id text,\
             payload blob,\
             created_at timestamp,\
             PRIMARY KEY ((partition_key), qts)\
             ) WITH CLUSTERING ORDER BY (qts ASC)"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{CHANNEL_TABLE} (\
             partition_key text,\
             pts bigint,\
             app_id bigint,\
             channel_id bigint,\
             user_id bigint,\
             device_id bigint,\
             qts bigint,\
             seq bigint,\
             pts_count int,\
             qts_count int,\
             target_device_id bigint,\
             account_seq bigint,\
             delivery_seq bigint,\
             event_id text,\
             payload blob,\
             created_at timestamp,\
             PRIMARY KEY ((partition_key), pts)\
             ) WITH CLUSTERING ORDER BY (pts ASC)"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{SEQ_QUEUE_TABLE} (\
             partition_key text,\
             seq bigint,\
             nonce bigint,\
             app_id bigint,\
             user_id bigint,\
             device_id bigint,\
             channel_id bigint,\
             pts bigint,\
             qts bigint,\
             pts_count int,\
             qts_count int,\
             target_device_id bigint,\
             account_seq bigint,\
             delivery_seq bigint,\
             event_id text,\
             payload blob,\
             expires_at timestamp,\
             created_at timestamp,\
             PRIMARY KEY ((partition_key), seq, nonce)\
             ) WITH CLUSTERING ORDER BY (seq ASC, nonce ASC)"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{CLEANUP_TABLE} (\
             status text,\
             created_at timestamp,\
             id text,\
             partition_key text,\
             task_type text,\
               shard_id int,\
               parameters text,\
               retry_count int,\
               scheduled_at bigint,\
               started_at bigint,\
               completed_at bigint,\
               error_message text,\
             updated_at timestamp,\
             PRIMARY KEY ((status), created_at, id)\
             ) WITH CLUSTERING ORDER BY (created_at ASC, id ASC)"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{PUSH_PROGRESS_TABLE} (\
             partition_key text PRIMARY KEY,\
             last_seq bigint,\
             updated_at timestamp\
             )"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{DELIVERY_MSG_ID_MAP_TABLE} (\
             app_id bigint,\
             user_id bigint,\
             device_id bigint,\
             msg_id bigint,\
             delivery_seq bigint,\
             created_at bigint,\
             expires_at bigint,\
             updated_at timestamp,\
             PRIMARY KEY ((app_id, user_id, device_id), msg_id)\
             ) WITH CLUSTERING ORDER BY (msg_id ASC)"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{EVENT_DEDUP_TABLE} (\
             event_id text PRIMARY KEY,\
             expires_at bigint,\
             created_at bigint\
             )"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{EXTERNAL_PUSH_FAILURES_TABLE} (\
             failure_shard tinyint,\
             failure_id text,\
             app_id bigint,\
             user_id bigint,\
             device_ids list<bigint>,\
             device_id bigint,\
             push_type text,\
             provider text,\
             endpoint_identity text,\
             provider_error text,\
             event_id_or_msg_id text,\
             attempt_count int,\
             first_failed_at bigint,\
             last_failed_at bigint,\
             next_retry_at bigint,\
             status text,\
             last_error text,\
             next_retry_at_or_status text,\
             due_at bigint,\
             PRIMARY KEY ((failure_shard), failure_id)\
             )"
        ),
        format!(
             "CREATE MATERIALIZED VIEW IF NOT EXISTS {keyspace}.{EXTERNAL_PUSH_FAILURES_TABLE}_due AS \
             SELECT * FROM {keyspace}.{EXTERNAL_PUSH_FAILURES_TABLE} \
             WHERE failure_shard IS NOT NULL AND failure_id IS NOT NULL AND due_at IS NOT NULL \
             PRIMARY KEY ((failure_shard), due_at, failure_id)"
        ),
        format!(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS {keyspace}.{EXTERNAL_PUSH_FAILURES_TABLE}_by_last_failed AS \
             SELECT * FROM {keyspace}.{EXTERNAL_PUSH_FAILURES_TABLE} \
             WHERE failure_shard IS NOT NULL AND failure_id IS NOT NULL AND last_failed_at IS NOT NULL \
             PRIMARY KEY ((failure_shard), last_failed_at, failure_id) \
             WITH CLUSTERING ORDER BY (last_failed_at DESC, failure_id ASC)"
        ),
    ])
}

/// Scylla 分区键策略：直接复用 `UpdatePartitionKey` 稳定编码。
pub fn partition_key_for(key: UpdatePartitionKey) -> String {
    key.to_db_key()
}

/// 仅允许字母、数字、下划线组成 keyspace 名，避免拼接 CQL 注入风险。
pub fn validate_keyspace_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn create_updates_keyspace_cql(keyspace: &str) -> Result<String, String> {
    if !validate_keyspace_name(keyspace) {
        return Err(format!("invalid scylla keyspace name: {keyspace}"));
    }

    Ok(format!(
        "CREATE KEYSPACE IF NOT EXISTS {keyspace} \
         WITH REPLICATION = {{'class': 'SimpleStrategy', 'replication_factor': 1}} \
         AND tablets = {{'enabled': false}}"
    ))
}

/// Detect the legacy Scylla error for an unsupported tablets keyspace option.
fn should_retry_without_tablets(error: &str) -> bool {
    let normalized = error.to_ascii_lowercase();
    normalized.contains("unknown property") && normalized.contains("tablets")
}

/// Build the keyspace CQL used by Scylla versions without tablets support.
fn create_updates_keyspace_without_tablets_cql(keyspace: &str) -> Result<String, String> {
    if !validate_keyspace_name(keyspace) {
        return Err(format!("invalid scylla keyspace name: {keyspace}"));
    }

    Ok(format!(
        "CREATE KEYSPACE IF NOT EXISTS {keyspace} \
         WITH REPLICATION = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
    ))
}

pub async fn ensure_updates_schema(session: &Session, keyspace: &str) -> Result<(), String> {
    if let Err(err) = session
        .query_unpaged(create_updates_keyspace_cql(keyspace)?, &[])
        .await
    {
        let error = err.to_string();
        if !should_retry_without_tablets(&error) {
            return Err(format!("create updates keyspace failed: {error}"));
        }

        session
            .query_unpaged(create_updates_keyspace_without_tablets_cql(keyspace)?, &[])
            .await
            .map_err(|fallback_error| {
                format!("create updates keyspace failed after tablets fallback: {fallback_error}")
            })?;
    }

    for cql in updates_schema_cql_statements(keyspace)? {
        session
            .query_unpaged(cql, &[])
            .await
            .map_err(|err| format!("create updates schema table failed: {err}"))?;
    }
    Ok(())
}

fn parse_lwt_applied(result: scylla::response::query_result::QueryResult) -> Result<bool, String> {
    let rows = result
        .into_rows_result()
        .map_err(|err| format!("decode lwt rows failed: {err}"))?;

    let row = rows
        .maybe_first_row::<Row>()
        .map_err(|err| format!("decode lwt applied row failed: {err}"))?
        .ok_or_else(|| "lwt result returned no row".to_string())?;
    match row.columns.first() {
        Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
        _ => Err("lwt result did not contain an [applied] boolean".to_string()),
    }
}

fn external_push_failure_values(
    record: &ExternalPushFailureRecord,
) -> (ExternalPushFailureValues, ExternalPushFailureUpdateValues) {
    let failure_id = record.failure_key();
    let failure_shard = external_push_failure_shard(&failure_id);
    let endpoint_identity = record
        .endpoint_identity
        .as_ref()
        .and_then(|identity| serde_json::to_string(identity).ok());
    let push_type = external_push_failure_push_type_to_store(record.push_type).to_owned();
    let status = record.status.as_str().to_owned();
    let due_at =
        external_push_failure_due_at(record.status, record.next_retry_at, record.first_failed_at);
    let insert = ExternalPushFailureValues {
        failure_shard,
        failure_id: failure_id.clone(),
        app_id: record.app_id,
        user_id: record.user_id,
        device_ids: record.device_ids.clone(),
        device_id: record.device_id,
        push_type: push_type.clone(),
        provider: record.provider.clone(),
        endpoint_identity: endpoint_identity.clone(),
        provider_error: record.provider_error.clone(),
        event_id_or_msg_id: record.event_id_or_msg_id.clone(),
        attempt_count: saturating_external_push_attempt(record.attempt_count),
        first_failed_at: record.first_failed_at,
        last_failed_at: record.last_failed_at,
        next_retry_at: record.next_retry_at,
        status: status.clone(),
        last_error: record.last_error.clone(),
        next_retry_at_or_status: record.next_retry_at_or_status.clone(),
        due_at,
    };
    let update = ExternalPushFailureUpdateValues {
        app_id: record.app_id,
        user_id: record.user_id,
        device_ids: record.device_ids.clone(),
        device_id: record.device_id,
        push_type,
        provider: record.provider.clone(),
        endpoint_identity,
        provider_error: record.provider_error.clone(),
        event_id_or_msg_id: record.event_id_or_msg_id.clone(),
        attempt_count: saturating_external_push_attempt(record.attempt_count),
        last_failed_at: record.last_failed_at,
        next_retry_at: record.next_retry_at,
        status,
        last_error: record.last_error.clone(),
        next_retry_at_or_status: record.next_retry_at_or_status.clone(),
        due_at,
        failure_shard,
        failure_id,
    };
    (insert, update)
}

fn external_push_failure_rows(
    result: scylla::response::query_result::QueryResult,
) -> Result<Vec<ExternalPushFailureRecord>, String> {
    let rows = result
        .into_rows_result()
        .map_err(|error| format!("decode external push failure rows failed: {error}"))?;
    rows.rows::<ExternalPushFailureRow>()
        .map_err(|error| format!("decode external push failure typed rows failed: {error}"))?
        .map(|row| {
            row.map_err(|error| format!("decode external push failure row failed: {error}"))
                .and_then(external_push_failure_row_to_record)
        })
        .collect()
}

fn external_push_failure_row_to_record(
    row: ExternalPushFailureRow,
) -> Result<ExternalPushFailureRecord, String> {
    Ok(ExternalPushFailureRecord {
        failure_id: row.failure_id,
        app_id: row.app_id,
        user_id: row.user_id,
        device_ids: row.device_ids,
        device_id: row.device_id,
        push_type: external_push_failure_push_type_from_store(&row.push_type)?,
        provider: row.provider,
        endpoint_identity: row.endpoint_identity.as_deref().and_then(|identity| {
            serde_json::from_str::<ExternalPushEndpointIdentity>(identity).ok()
        }),
        provider_error: row.provider_error,
        event_id_or_msg_id: row.event_id_or_msg_id,
        attempt_count: u32::try_from(row.attempt_count)
            .map_err(|_| "external push failure attempt count is negative".to_string())?,
        first_failed_at: row.first_failed_at,
        last_failed_at: row.last_failed_at,
        next_retry_at: row.next_retry_at,
        status: external_push_failure_status_from_store(&row.status)?,
        last_error: row.last_error,
        next_retry_at_or_status: row.next_retry_at_or_status,
    })
}

fn external_push_failure_push_type_to_store(push_type: PushType) -> &'static str {
    match push_type {
        PushType::PtsUpdate => "pts_update",
        PushType::QtsUpdate => "qts_update",
        PushType::ChannelUpdate => "channel_update",
        PushType::SupergroupUpdate => "supergroup_update",
        PushType::Realtime => "realtime",
        PushType::DeviceSeqUpdate => "device_seq_update",
    }
}

fn external_push_failure_push_type_from_store(value: &str) -> Result<PushType, String> {
    match value {
        "pts_update" => Ok(PushType::PtsUpdate),
        "qts_update" => Ok(PushType::QtsUpdate),
        "channel_update" => Ok(PushType::ChannelUpdate),
        "supergroup_update" => Ok(PushType::SupergroupUpdate),
        "realtime" => Ok(PushType::Realtime),
        "device_seq_update" => Ok(PushType::DeviceSeqUpdate),
        _ => Err(format!("unknown external push failure push type: {value}")),
    }
}

fn external_push_failure_status_from_store(
    value: &str,
) -> Result<ExternalPushFailureStatus, String> {
    match value {
        "pending" => Ok(ExternalPushFailureStatus::Pending),
        "retrying" => Ok(ExternalPushFailureStatus::Retrying),
        "succeeded" => Ok(ExternalPushFailureStatus::Succeeded),
        "failed" | "terminal" => Ok(ExternalPushFailureStatus::Terminal), // `failed` since S4-C08 (P2-IM)
        _ => Err(format!("unknown external push failure status: {value}")),
    }
}

fn external_push_failure_due_at(
    status: ExternalPushFailureStatus,
    next_retry_at: Option<i64>,
    first_failed_at: i64,
) -> Option<i64> {
    match status {
        ExternalPushFailureStatus::Pending | ExternalPushFailureStatus::Retrying => {
            Some(next_retry_at.unwrap_or(first_failed_at))
        }
        ExternalPushFailureStatus::Succeeded | ExternalPushFailureStatus::Terminal => None,
    }
}

fn external_push_failure_shard(failure_id: &str) -> i8 {
    let hash = failure_id
        .bytes()
        .fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
    (hash & (EXTERNAL_PUSH_FAILURE_SHARD_COUNT as u64 - 1)) as i8
}

fn saturating_external_push_attempt(attempt: u32) -> i32 {
    i32::try_from(attempt).unwrap_or(i32::MAX)
}

fn bounded_external_push_limit(limit: usize) -> i32 {
    i32::try_from(limit.max(1)).unwrap_or(i32::MAX)
}

fn cleanup_task_type_to_db_value(task_type: CleanupTaskType) -> &'static str {
    match task_type {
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

fn cleanup_task_type_from_db_value(raw: &str) -> CleanupTaskType {
    match raw {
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

fn task_status_to_db_value(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::Running => "running",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
    }
}

fn task_status_from_db_value(raw: &str) -> TaskStatus {
    match raw {
        "pending" => TaskStatus::Pending,
        "running" => TaskStatus::Running,
        "completed" => TaskStatus::Completed,
        "failed" => TaskStatus::Failed,
        _ => TaskStatus::Pending,
    }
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

fn scylla_message_projection() -> &'static str {
    "app_id, user_id, device_id, channel_id, pts, qts, seq, payload, \
     pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id"
}

fn scylla_seq_queue_projection() -> &'static str {
    "seq, nonce, app_id, user_id, device_id, channel_id, pts, qts, payload, expires_at, \
     pts_count, qts_count, target_device_id, account_seq, delivery_seq, event_id"
}

fn scylla_event_dedup_claim_cql(table: &str) -> String {
    format!(
        "INSERT INTO {table} (event_id, expires_at, created_at) \
         VALUES (?, ?, ?) IF NOT EXISTS"
    )
}

fn scylla_external_push_failure_insert_cql(table: &str) -> String {
    format!(
        "INSERT INTO {table} \
         (failure_shard, failure_id, app_id, user_id, device_ids, device_id, push_type, provider, endpoint_identity, provider_error, event_id_or_msg_id, attempt_count, first_failed_at, last_failed_at, next_retry_at, status, last_error, next_retry_at_or_status, due_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS"
    )
}

fn scylla_event_dedup_select_expired_cql(table: &str) -> String {
    format!("SELECT event_id FROM {table} WHERE expires_at <= ? ALLOW FILTERING")
}

fn scylla_event_dedup_delete_cql(table: &str) -> String {
    format!("DELETE FROM {table} WHERE event_id = ?")
}

fn scylla_counter_lwt_update_cql(table: &str, column: CounterColumn) -> String {
    let column_name = column.as_cql();
    format!(
        "UPDATE {table} \
         SET {column_name} = ?, updated_at = ? \
         WHERE partition_key = ? IF {column_name} = ?"
    )
}

fn scylla_push_progress_monotonic_update_cql(table: &str) -> String {
    format!(
        "UPDATE {table} \
         SET last_seq = ?, updated_at = ? \
         WHERE partition_key = ? IF last_seq = ?"
    )
}

fn message_row_to_update_message(
    row: MessageRow,
    preserve_channel: bool,
    fallback: MessageCountFallback,
) -> UpdateMessage {
    let (
        app_id,
        user_id,
        device_id,
        channel_id,
        pts,
        qts,
        seq,
        payload,
        pts_count,
        qts_count,
        target_device_id,
        account_seq,
        delivery_seq,
        event_id,
    ) = row;
    let default_pts_count = match fallback {
        MessageCountFallback::Pts | MessageCountFallback::Channel => {
            if pts > 0 {
                1
            } else {
                0
            }
        }
        MessageCountFallback::Qts => 0,
    };
    let default_qts_count = match fallback {
        MessageCountFallback::Qts => {
            if qts > 0 {
                1
            } else {
                0
            }
        }
        MessageCountFallback::Pts | MessageCountFallback::Channel => 0,
    };

    UpdateMessage {
        app_id,
        channel_id: if preserve_channel && channel_id != 0 {
            Some(channel_id)
        } else {
            None
        },
        user_id,
        device_id,
        pts,
        qts,
        seq,
        event_id,
        update: decode_uk_update(&payload),
        pts_count: pts_count.unwrap_or(default_pts_count),
        qts_count: qts_count.unwrap_or(default_qts_count),
        target_device_id,
        account_seq,
        delivery_seq,
    }
}

fn seq_queue_row_to_update_message(row: SeqQueueRow) -> (i64, i64, DateTime<Utc>, UpdateMessage) {
    let (
        seq,
        nonce,
        app_id,
        user_id,
        device_id,
        channel_id,
        pts,
        qts,
        payload,
        expires_at,
        pts_count,
        qts_count,
        target_device_id,
        account_seq,
        delivery_seq,
        event_id,
    ) = row;
    (
        seq,
        nonce,
        expires_at,
        UpdateMessage {
            app_id,
            channel_id: if channel_id == 0 {
                None
            } else {
                Some(channel_id)
            },
            user_id,
            device_id,
            pts,
            qts,
            seq,
            pts_count: pts_count.unwrap_or(if pts > 0 { 1 } else { 0 }),
            qts_count: qts_count.unwrap_or(if qts > 0 { 1 } else { 0 }),
            target_device_id: target_device_id.or(Some(device_id)),
            account_seq,
            delivery_seq,
            event_id,
            update: decode_uk_update(&payload),
        },
    )
}

fn current_unix_timestamp_nanos() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or(0)
}

fn current_unix_timestamp_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn delivery_msg_id_mapping_from_tuple(
    row: (i64, i64, i64, i64, i64, i64, i64),
) -> DeliveryMsgIdMapping {
    let (app_id, user_id, device_id, msg_id, delivery_seq, created_at, expires_at) = row;
    DeliveryMsgIdMapping {
        app_id,
        user_id,
        device_id,
        msg_id,
        delivery_seq,
        created_at,
        expires_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_key_strategy_uses_update_partition_key_encoding() {
        let user = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let channel = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 777,
        };

        assert_eq!(partition_key_for(user), user.to_db_key());
        assert_eq!(partition_key_for(channel), channel.to_db_key());
    }

    #[test]
    fn updates_schema_contains_expected_table_count_and_primary_keys() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        assert_eq!(statements.len(), 12);
        assert!(statements[0].contains("updates_counters"));
        assert!(statements[0].contains("partition_key text PRIMARY KEY"));
        assert!(statements[1].contains("PRIMARY KEY ((partition_key), pts)"));
        assert!(statements[2].contains("PRIMARY KEY ((partition_key), qts)"));
        assert!(statements[4].contains("PRIMARY KEY ((partition_key), seq, nonce)"));
        assert!(statements[6].contains("push_progress"));
    }

    #[test]
    fn create_updates_keyspace_disables_tablets_for_lwt_tables() {
        let cql = create_updates_keyspace_cql("uak_updates").expect("keyspace cql must be valid");

        assert!(cql.contains("CREATE KEYSPACE IF NOT EXISTS uak_updates"));
        assert!(cql.contains("'class': 'SimpleStrategy'"));
        assert!(cql.contains("'replication_factor': 1"));
        assert!(cql.contains("AND tablets = {'enabled': false}"));
    }

    #[test]
    fn should_retry_without_tablets_only_for_unknown_tablets_property() {
        assert!(should_retry_without_tablets("Unknown property 'tablets'"));
        assert!(!should_retry_without_tablets(
            "Invalid replication strategy"
        ));
    }

    #[test]
    fn scylla_schema_contains_event_dedup_table() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        let cql = statements
            .iter()
            .find(|statement| statement.contains("event_dedup"))
            .expect("event_dedup table must exist");

        assert!(cql.contains("event_id text PRIMARY KEY"));
        assert!(cql.contains("expires_at bigint"));
        assert!(cql.contains("created_at bigint"));
    }

    #[test]
    fn scylla_schema_claims_external_push_failure_store_with_bounded_due_shards() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        let cql = statements
            .iter()
            .find(|statement| statement.contains("external_push_failures"))
            .expect("Scylla must expose the durable external push failure table");
        assert!(cql.contains("failure_shard tinyint"));
        assert!(cql.contains("PRIMARY KEY ((failure_shard), failure_id)"));
        assert!(!cql.contains("ALLOW FILTERING"));

        let due_view = statements
            .iter()
            .find(|statement| statement.contains("external_push_failures_due"))
            .expect("Scylla must expose a due lookup view");
        assert!(due_view.contains("PRIMARY KEY ((failure_shard), due_at, failure_id)"));
        assert!(
            !due_view.contains("failure_shard, status"),
            "due_at is populated only for pending records and retry leases, so status must not be a second MV key column"
        );
        assert!(
            !due_view.contains("status IS NOT NULL"),
            "Scylla permits IS NOT NULL only on MV primary-key columns"
        );
    }

    #[test]
    fn scylla_event_dedup_claim_uses_lwt_if_not_exists() {
        let cql = scylla_event_dedup_claim_cql("uak_updates.event_dedup");

        assert!(cql.contains("INSERT INTO uak_updates.event_dedup"));
        assert!(cql.contains("(event_id, expires_at, created_at)"));
        assert!(cql.contains("IF NOT EXISTS"));
    }

    #[test]
    fn scylla_external_push_failure_insert_cql_has_no_literal_line_continuation() {
        let cql = scylla_external_push_failure_insert_cql("uak_updates.external_push_failures");

        assert!(cql.contains("INSERT INTO uak_updates.external_push_failures"));
        assert!(cql.contains("VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"));
        assert!(cql.contains("IF NOT EXISTS"));
        assert!(!cql.contains('\\'));
    }

    #[test]
    fn external_push_failure_due_at_keeps_retrying_leases_queryable() {
        assert_eq!(
            external_push_failure_due_at(ExternalPushFailureStatus::Pending, Some(123), 456),
            Some(123)
        );
        assert_eq!(
            external_push_failure_due_at(ExternalPushFailureStatus::Retrying, Some(123), 456),
            Some(123)
        );
    }

    #[test]
    fn scylla_event_dedup_gc_query_filters_expires_at() {
        let select_cql = scylla_event_dedup_select_expired_cql("uak_updates.event_dedup");
        let delete_cql = scylla_event_dedup_delete_cql("uak_updates.event_dedup");

        assert!(select_cql.contains("WHERE expires_at <= ?"));
        assert!(select_cql.contains("ALLOW FILTERING"));
        assert!(delete_cql.contains("DELETE FROM uak_updates.event_dedup WHERE event_id = ?"));
    }

    #[test]
    fn updates_schema_contains_delivery_msg_id_map_table() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        let cql = statements
            .iter()
            .find(|statement| statement.contains("delivery_msg_id_map"))
            .expect("delivery_msg_id_map table must exist");
        assert!(cql.contains("PRIMARY KEY ((app_id, user_id, device_id), msg_id)"));
        assert!(cql.contains("expires_at bigint"));
    }

    #[test]
    fn scylla_schema_contains_four_layer_message_fields() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        for table_name in [PTS_TABLE, QTS_TABLE, CHANNEL_TABLE, SEQ_QUEUE_TABLE] {
            let cql = statements
                .iter()
                .find(|statement| statement.contains(table_name))
                .unwrap_or_else(|| panic!("{table_name} cql must exist"));
            assert!(cql.contains("pts_count int"));
            assert!(cql.contains("qts_count int"));
            assert!(cql.contains("target_device_id bigint"));
            assert!(cql.contains("account_seq bigint"));
            assert!(cql.contains("delivery_seq bigint"));
        }
    }

    #[test]
    fn scylla_message_queries_select_four_layer_fields() {
        let projection = scylla_message_projection();
        assert!(projection.contains("pts_count"));
        assert!(projection.contains("qts_count"));
        assert!(projection.contains("target_device_id"));
        assert!(projection.contains("account_seq"));
        assert!(projection.contains("delivery_seq"));

        let queue_projection = scylla_seq_queue_projection();
        assert!(queue_projection.contains("pts_count"));
        assert!(queue_projection.contains("qts_count"));
        assert!(queue_projection.contains("target_device_id"));
        assert!(queue_projection.contains("account_seq"));
        assert!(queue_projection.contains("delivery_seq"));
    }

    #[test]
    fn scylla_message_row_to_update_message_preserves_four_layer_fields() {
        let row = (
            9,
            42,
            7,
            0,
            100,
            0,
            100,
            encode_uk_update(&UkUpdate { kind: None }),
            Some(3),
            Some(0),
            Some(7),
            Some(11),
            Some(13),
            Some("scylla-event-pts".to_string()),
        );

        let message = message_row_to_update_message(row, false, MessageCountFallback::Pts);

        assert_eq!(message.pts_count, 3);
        assert_eq!(message.qts_count, 0);
        assert_eq!(message.target_device_id, Some(7));
        assert_eq!(message.account_seq, Some(11));
        assert_eq!(message.delivery_seq, Some(13));
        assert_eq!(message.event_id.as_deref(), Some("scylla-event-pts"));
    }

    #[test]
    fn scylla_seq_queue_row_to_update_message_preserves_four_layer_fields() {
        let expires_at = Utc::now() + chrono::Duration::seconds(30);
        let row = (
            400,
            1,
            9,
            42,
            7,
            0,
            0,
            0,
            encode_uk_update(&UkUpdate { kind: None }),
            expires_at,
            Some(0),
            Some(0),
            Some(7),
            Some(14),
            Some(400),
            Some("scylla-event-l1".to_string()),
        );

        let (seq, _nonce, returned_expires_at, message) = seq_queue_row_to_update_message(row);

        assert_eq!(seq, 400);
        assert_eq!(returned_expires_at, expires_at);
        assert_eq!(message.channel_id, None);
        assert_eq!(message.pts_count, 0);
        assert_eq!(message.qts_count, 0);
        assert_eq!(message.target_device_id, Some(7));
        assert_eq!(message.account_seq, Some(14));
        assert_eq!(message.delivery_seq, Some(400));
        assert_eq!(message.event_id.as_deref(), Some("scylla-event-l1"));
    }

    #[test]
    fn scylla_backend_implements_delivery_msg_id_map_store_trait() {
        fn assert_delivery_msg_id_map_store<
            T: crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore,
        >() {
        }

        assert_delivery_msg_id_map_store::<ScyllaUpdatesBackend>();
    }

    #[test]
    fn scylla_backend_implements_event_dedup_store_trait() {
        fn assert_event_dedup_store<T: crate::updates::traits::event_dedup::EventDedupStore>() {}

        assert_event_dedup_store::<ScyllaUpdatesBackend>();
    }

    #[test]
    fn validate_keyspace_name_rejects_invalid_chars() {
        assert!(validate_keyspace_name("uak_updates"));
        assert!(validate_keyspace_name("uak_updates_2026"));
        assert!(!validate_keyspace_name(""));
        assert!(!validate_keyspace_name("uak-updates"));
        assert!(!validate_keyspace_name("uak updates"));
        assert!(!validate_keyspace_name("uak;drop"));
    }

    #[test]
    fn seq_queue_insert_uses_ttl_requirement() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        assert!(statements[4].contains("expires_at timestamp"));
        assert!(statements[4].contains("seq_queue"));
    }

    #[test]
    fn counters_schema_contains_independent_account_and_delivery_seq_columns() {
        let statements =
            updates_schema_cql_statements("uak_updates").expect("schema must be valid");
        assert!(statements[0].contains("account_seq bigint"));
        assert!(statements[0].contains("delivery_seq bigint"));
        assert!(statements[0].contains("seq bigint"));
    }

    #[test]
    fn lwt_counter_query_shape_is_present_in_builder() {
        let cql = scylla_counter_lwt_update_cql("ks.tbl", CounterColumn::Pts);
        assert!(cql.contains(" IF "));
        assert!(cql.contains("updated_at = ?"));
        assert!(cql.contains("SET pts = ?"));
        assert!(cql.contains("IF pts = ?"));
    }

    #[test]
    fn scylla_qts_count_update_uses_lwt_compare_and_set_query_shape() {
        let cql = scylla_counter_lwt_update_cql("ks.tbl", CounterColumn::Qts);
        assert!(cql.contains("SET qts = ?"));
        assert!(cql.contains("WHERE partition_key = ?"));
        assert!(cql.contains("IF qts = ?"));
    }

    #[test]
    fn scylla_account_seq_update_uses_independent_lwt_query_shape() {
        let cql = scylla_counter_lwt_update_cql("ks.tbl", CounterColumn::AccountSeq);
        assert!(cql.contains("SET account_seq = ?"));
        assert!(cql.contains("WHERE partition_key = ?"));
        assert!(cql.contains("IF account_seq = ?"));
        assert!(!cql.contains("SET seq = ?"));
    }

    #[test]
    fn scylla_delivery_seq_update_uses_independent_lwt_query_shape() {
        let cql = scylla_counter_lwt_update_cql("ks.tbl", CounterColumn::DeliverySeq);
        assert!(cql.contains("SET delivery_seq = ?"));
        assert!(cql.contains("WHERE partition_key = ?"));
        assert!(cql.contains("IF delivery_seq = ?"));
        assert!(!cql.contains("SET seq = ?"));
    }

    #[test]
    fn scylla_push_progress_update_uses_lwt_compare_and_set_query_shape() {
        let cql = scylla_push_progress_monotonic_update_cql("ks.push_progress");
        assert!(cql.contains("UPDATE ks.push_progress"));
        assert!(cql.contains("SET last_seq = ?"));
        assert!(cql.contains("WHERE partition_key = ?"));
        assert!(cql.contains("IF last_seq = ?"));
    }

    #[test]
    fn scylla_backend_implements_counter_and_push_progress_traits() {
        fn assert_account_seq_counter<T: crate::updates::traits::counters::AccountSeqCounter>() {}
        fn assert_delivery_seq_counter<T: crate::updates::traits::counters::DeliverySeqCounter>() {}
        fn assert_pts_counter<T: crate::updates::traits::counters::PtsCounter>() {}
        fn assert_qts_counter<T: crate::updates::traits::counters::QtsCounter>() {}
        fn assert_push_progress<T: crate::updates::traits::push_progress::DevicePushProgress>() {}

        assert_account_seq_counter::<ScyllaUpdatesBackend>();
        assert_delivery_seq_counter::<ScyllaUpdatesBackend>();
        assert_pts_counter::<ScyllaUpdatesBackend>();
        assert_qts_counter::<ScyllaUpdatesBackend>();
        assert_push_progress::<ScyllaUpdatesBackend>();
    }
}
