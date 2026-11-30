//! Stores each cleanup attempt under a stable Scylla task ID.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use scylla::client::session::Session;
use scylla::SerializeRow;

use super::{
    cleanup_task_type_from_db_value, cleanup_task_type_to_db_value, current_unix_timestamp_seconds,
    parse_lwt_applied, task_status_from_db_value, task_status_to_db_value, ScyllaUpdatesBackend,
    CLEANUP_TABLE,
};
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::types::{CleanupTask, TaskStatus, UpdatePartitionKey, UpdatesStorageError};

const TABLE: &str = "cleanup_tasks_by_id";
const MIGRATION_TABLE: &str = "cleanup_tasks_migration";
const COLUMNS: &str = "id, partition_key, task_type, status, shard_id, parameters, retry_count, created_at, scheduled_at, started_at, completed_at, error_message";

type TaskRow<Created> = (
    String,
    String,
    String,
    String,
    i32,
    String,
    i32,
    Created,
    i64,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

/// Defines the canonical task table, polling index and migration marker.
pub(super) fn schema_cql(keyspace: &str) -> [String; 3] {
    [
        format!(
            "CREATE TABLE IF NOT EXISTS {keyspace}.{TABLE} (
                id text PRIMARY KEY, partition_key text, task_type text, status text, shard_id int,
                parameters text, retry_count int, created_at bigint, scheduled_at bigint,
                started_at bigint, completed_at bigint, error_message text, legacy_imported boolean)"
        ),
        format!("CREATE INDEX IF NOT EXISTS cleanup_tasks_by_id_status ON {keyspace}.{TABLE} (status)"),
        format!("CREATE TABLE IF NOT EXISTS {keyspace}.{MIGRATION_TABLE} (version int PRIMARY KEY, copied boolean)"),
    ]
}

/// Reports whether all legacy rows have been copied.
async fn migration_finished(session: &Session, keyspace: &str) -> Result<bool, String> {
    let result = session
        .query_unpaged(
            format!("SELECT copied FROM {keyspace}.{MIGRATION_TABLE} WHERE version = 1"),
            (),
        )
        .await
        .map_err(|error| format!("read cleanup migration marker: {error}"))?;
    let rows = result
        .into_rows_result()
        .map_err(|error| error.to_string())?;
    Ok(rows
        .maybe_first_row::<(bool,)>()
        .map_err(|error| error.to_string())?
        == Some((true,)))
}

/// Backfills existing rows before marking the canonical store ready.
pub(super) async fn migrate_legacy_tasks(session: &Session, keyspace: &str) -> Result<(), String> {
    if migration_finished(session, keyspace).await? {
        return Ok(());
    }
    let table = format!("{keyspace}.{TABLE}");
    let mut copied = 0_u64;
    // If an old interrupted status move left two rows, preserve evidence that work
    // already started or ended before considering its earlier pending entry.
    for status in [
        TaskStatus::Completed,
        TaskStatus::Failed,
        TaskStatus::Running,
        TaskStatus::Pending,
    ] {
        let mut rows = session
            .query_iter(
                format!("SELECT {COLUMNS} FROM {keyspace}.{CLEANUP_TABLE} WHERE status = ?"),
                (task_status_to_db_value(status),),
            )
            .await
            .map_err(|error| format!("read legacy cleanup tasks: {error}"))?
            .rows_stream::<TaskRow<DateTime<Utc>>>()
            .map_err(|error| error.to_string())?;
        while let Some(row) = rows.try_next().await.map_err(|error| error.to_string())? {
            if let Some(task) = decode(row, |created| created.timestamp())? {
                if insert_task(session, &table, &task, true).await? {
                    copied += 1;
                }
            }
        }
    }

    session
        .query_unpaged(
            format!("INSERT INTO {keyspace}.{MIGRATION_TABLE} (version, copied) VALUES (1, true)"),
            (),
        )
        .await
        .map_err(|error| format!("mark cleanup migration complete: {error}"))?;
    tracing::info!(keyspace, copied, "Scylla cleanup migration completed");
    Ok(())
}

/// Converts a legacy or canonical row into an active or completed task.
fn decode<Created>(
    row: TaskRow<Created>,
    timestamp: impl FnOnce(Created) -> i64,
) -> Result<Option<CleanupTask>, String> {
    let (
        id,
        partition_key,
        task_type,
        status,
        shard_id,
        parameters,
        retry_count,
        created_at,
        scheduled_at,
        started_at,
        completed_at,
        error_message,
    ) = row;
    if status == "archived" {
        return Ok(None);
    }
    let partition = UpdatePartitionKey::from_db_key(&partition_key)
        .ok_or_else(|| format!("invalid partition for cleanup task {id}"))?;
    Ok(Some(CleanupTask {
        id,
        partition,
        task_type: cleanup_task_type_from_db_value(&task_type),
        status: task_status_from_db_value(&status),
        shard_id,
        parameters,
        retry_count,
        created_at: timestamp(created_at),
        scheduled_at,
        started_at,
        completed_at,
        error_message,
    }))
}

/// Reads a task directly by its immutable ID.
async fn read_task(
    session: &Session,
    table: &str,
    id: &str,
) -> Result<Option<CleanupTask>, String> {
    let result = session
        .query_unpaged(format!("SELECT {COLUMNS} FROM {table} WHERE id = ?"), (id,))
        .await
        .map_err(|error| error.to_string())?;
    let rows = result
        .into_rows_result()
        .map_err(|error| error.to_string())?;
    match rows
        .maybe_first_row::<TaskRow<i64>>()
        .map_err(|error| error.to_string())?
    {
        Some(row) => decode(row, |value| value),
        None => Ok(None),
    }
}

#[derive(SerializeRow)]
struct TaskValues<'a> {
    id: &'a str,
    partition_key: String,
    task_type: &'static str,
    status: &'static str,
    shard_id: i32,
    parameters: &'a str,
    retry_count: i32,
    created_at: i64,
    scheduled_at: i64,
    started_at: Option<i64>,
    completed_at: Option<i64>,
    error_message: Option<&'a str>,
    legacy_imported: bool,
}

impl<'a> TaskValues<'a> {
    /// Uses the same persisted task fields for creation and reactivation.
    fn new(task: &'a CleanupTask, legacy_imported: bool) -> Self {
        Self {
            id: &task.id,
            partition_key: task.partition.to_db_key(),
            task_type: cleanup_task_type_to_db_value(task.task_type),
            status: task_status_to_db_value(task.status),
            shard_id: task.shard_id,
            parameters: &task.parameters,
            retry_count: task.retry_count,
            created_at: task.created_at,
            scheduled_at: task.scheduled_at,
            started_at: task.started_at,
            completed_at: task.completed_at,
            error_message: task.error_message.as_deref(),
            legacy_imported,
        }
    }
}

/// Inserts one task without replacing any existing state.
async fn insert_task(
    session: &Session,
    table: &str,
    task: &CleanupTask,
    legacy: bool,
) -> Result<bool, String> {
    let query = format!(
        "INSERT INTO {table} ({COLUMNS}, legacy_imported)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS"
    );
    let result = session
        .query_unpaged(query, TaskValues::new(task, legacy))
        .await
        .map_err(|error| error.to_string())?;
    parse_lwt_applied(result)
}

/// Permits a fresh enqueue after retention archived an imported task.
async fn reactivate_archived(
    session: &Session,
    table: &str,
    task: &CleanupTask,
) -> Result<(), String> {
    let query = format!(
        "UPDATE {table} SET partition_key = ?, task_type = ?, status = ?,
        shard_id = ?, parameters = ?, retry_count = ?, created_at = ?, scheduled_at = ?,
        started_at = ?, completed_at = ?, error_message = ?, legacy_imported = ?
        WHERE id = ? IF status = 'archived'"
    );
    let result = session
        .query_unpaged(query, TaskValues::new(task, true))
        .await
        .map_err(|error| error.to_string())?;
    parse_lwt_applied(result).map(|_| ())
}

/// Qualifies a write against the exact task attempt already read by the worker.
fn attempt_condition() -> &'static str {
    "WHERE id = ? IF status = ? AND shard_id = ? AND retry_count = ? AND created_at = ?"
}

/// Loads the oldest tasks in a shard using a paged query and a bounded in-memory ordering.
async fn list_status(
    session: &Session,
    table: &str,
    shard: i32,
    status: TaskStatus,
    limit: usize,
) -> Result<Vec<CleanupTask>, String> {
    let query =
        format!("SELECT {COLUMNS} FROM {table} WHERE status = ? AND shard_id = ? ALLOW FILTERING");
    let mut rows = session
        .query_iter(query, (task_status_to_db_value(status), shard))
        .await
        .map_err(|error| error.to_string())?
        .rows_stream::<TaskRow<i64>>()
        .map_err(|error| error.to_string())?;
    let mut tasks = BTreeMap::new();
    while let Some(row) = rows.try_next().await.map_err(|error| error.to_string())? {
        if let Some(task) = decode(row, |value| value)? {
            tasks.insert((task.created_at, task.id.clone()), task);
            if tasks.len() > limit.max(1) {
                tasks.pop_last();
            }
        }
    }
    Ok(tasks.into_values().collect())
}

type Removal = (String, String, i32, i32, i64, Option<i64>, bool);
const REMOVAL_COLUMNS: &str =
    "id, status, shard_id, retry_count, created_at, completed_at, legacy_imported";

/// Removes a matching row, keeping an ID marker for imported records during a retried migration.
async fn remove(session: &Session, table: &str, row: Removal) -> Result<bool, String> {
    let (id, status, shard, retries, created, completed, imported) = row;
    if status == "archived" {
        return Ok(false);
    }
    let operation = if imported {
        format!("UPDATE {table} SET status = 'archived', partition_key = '', parameters = '', error_message = NULL")
    } else {
        format!("DELETE FROM {table}")
    };
    let query = format!("{operation} {} AND completed_at = ?", attempt_condition());
    let result = session
        .query_unpaged(query, (id, status, shard, retries, created, completed))
        .await
        .map_err(|error| error.to_string())?;
    parse_lwt_applied(result)
}

impl ScyllaUpdatesBackend {
    /// Runs a cleanup operation only after the schema initializer completed the legacy copy.
    fn with_cleanup<F, T>(
        &self,
        operation: &'static str,
        query: impl FnOnce(Arc<Session>, String) -> F + Send + 'static,
    ) -> Result<T, UpdatesStorageError>
    where
        F: Future<Output = Result<T, String>> + Send + 'static,
        T: Send + 'static,
    {
        let session = Arc::clone(&self.session);
        let keyspace = self.keyspace.clone();
        let table = self.table_name(TABLE);
        let migrated = Arc::clone(&self.cleanup_migrated);
        tracing::debug!(operation, keyspace, "Scylla cleanup operation started");
        let result = self
            .run_async(async move {
                if !migrated.load(Ordering::Acquire) {
                    if !migration_finished(&session, &keyspace).await? {
                        return Err("cleanup legacy copy has not completed".into());
                    }
                    migrated.store(true, Ordering::Release);
                }
                query(session, table).await
            })
            .map_err(|error| UpdatesStorageError::QueryFailed(format!("{operation}: {error}")));
        tracing::debug!(
            operation,
            succeeded = result.is_ok(),
            "Scylla cleanup operation completed"
        );
        result
    }
}

impl CleanupTaskStore for ScyllaUpdatesBackend {
    fn save_task(&self, task: CleanupTask) -> Result<(), UpdatesStorageError> {
        self.with_cleanup("save cleanup task", move |session, table| async move {
            if !insert_task(&session, &table, &task, false).await? {
                reactivate_archived(&session, &table, &task).await?;
            }
            Ok(())
        })
    }

    fn pending_tasks(
        &self,
        shard: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.with_cleanup(
            "list pending cleanup tasks",
            move |session, table| async move {
                list_status(&session, &table, shard, TaskStatus::Pending, limit).await
            },
        )
    }

    fn claim_pending(&self, task: &CleanupTask) -> Result<bool, UpdatesStorageError> {
        let task = task.clone();
        self.with_cleanup("claim cleanup task", move |session, table| async move {
            let query = format!("UPDATE {table} SET status = 'running', started_at = ?, completed_at = NULL, error_message = NULL {}", attempt_condition());
            let result = session.query_unpaged(query, (
                current_unix_timestamp_seconds(), task.id, "pending", task.shard_id, task.retry_count, task.created_at,
            )).await.map_err(|error| error.to_string())?;
            parse_lwt_applied(result)
        })
    }

    fn requeue_failed(
        &self,
        task: &CleanupTask,
        max_retries: i32,
    ) -> Result<bool, UpdatesStorageError> {
        if task.retry_count >= max_retries {
            return Ok(false);
        }
        let task = task.clone();
        self.with_cleanup("requeue cleanup task", move |session, table| async move {
            let query = format!("UPDATE {table} SET status = 'pending', retry_count = ?, started_at = NULL, completed_at = NULL, error_message = NULL {}", attempt_condition());
            let result = session.query_unpaged(query, (
                task.retry_count + 1, task.id, "failed", task.shard_id, task.retry_count, task.created_at,
            )).await.map_err(|error| error.to_string())?;
            parse_lwt_applied(result)
        })
    }

    fn update_status(
        &self,
        id: &str,
        status: TaskStatus,
        error: Option<String>,
    ) -> Result<(), UpdatesStorageError> {
        let id = id.to_owned();
        self.with_cleanup("update cleanup status", move |session, table| async move {
            let task = read_task(&session, &table, &id).await?.ok_or_else(|| format!("cleanup task not found: {id}"))?;
            let now = current_unix_timestamp_seconds();
            let started = if status == TaskStatus::Running { Some(now) } else { task.started_at };
            let completed = if matches!(status, TaskStatus::Completed | TaskStatus::Failed) { Some(now) } else { task.completed_at };
            let query = format!("UPDATE {table} SET status = ?, error_message = ?, started_at = ?, completed_at = ? {}", attempt_condition());
            let result = session.query_unpaged(query, (
                task_status_to_db_value(status), error, started, completed, &id,
                task_status_to_db_value(task.status), task.shard_id, task.retry_count, task.created_at,
            )).await.map_err(|error| error.to_string())?;
            if !parse_lwt_applied(result)? {
                return Err(format!("cleanup task changed while updating {id}"));
            }
            Ok(())
        })
    }

    fn delete_task(&self, id: &str) -> Result<(), UpdatesStorageError> {
        let id = id.to_owned();
        self.with_cleanup("delete cleanup task", move |session, table| async move {
            let result = session
                .query_unpaged(
                    format!("SELECT {REMOVAL_COLUMNS} FROM {table} WHERE id = ?"),
                    (&id,),
                )
                .await
                .map_err(|error| error.to_string())?;
            let rows = result
                .into_rows_result()
                .map_err(|error| error.to_string())?;
            if let Some(row) = rows
                .maybe_first_row::<Removal>()
                .map_err(|error| error.to_string())?
            {
                if row.1 != "archived" && !remove(&session, &table, row).await? {
                    return Err(format!("cleanup task changed while deleting {id}"));
                }
            }
            Ok(())
        })
    }

    fn get_by_id(&self, id: &str) -> Result<Option<CleanupTask>, UpdatesStorageError> {
        let id = id.to_owned();
        self.with_cleanup("read cleanup task", move |session, table| async move {
            read_task(&session, &table, &id).await
        })
    }

    fn count_by_status(&self, shard: i32, status: TaskStatus) -> Result<u64, UpdatesStorageError> {
        self.with_cleanup("count cleanup tasks", move |session, table| async move {
            let result = session.query_unpaged(
                format!("SELECT COUNT(*) FROM {table} WHERE status = ? AND shard_id = ? ALLOW FILTERING"),
                (task_status_to_db_value(status), shard),
            ).await.map_err(|error| error.to_string())?;
            let rows = result.into_rows_result().map_err(|error| error.to_string())?;
            let (count,) = rows.single_row::<(i64,)>().map_err(|error| error.to_string())?;
            Ok(count as u64)
        })
    }

    fn get_failed_tasks(
        &self,
        shard: i32,
        limit: usize,
    ) -> Result<Vec<CleanupTask>, UpdatesStorageError> {
        self.with_cleanup(
            "list failed cleanup tasks",
            move |session, table| async move {
                list_status(&session, &table, shard, TaskStatus::Failed, limit).await
            },
        )
    }

    fn delete_completed_before(&self, before: i64) -> Result<u64, UpdatesStorageError> {
        self.with_cleanup("prune completed cleanup tasks", move |session, table| async move {
            let mut rows = session.query_iter(
                format!("SELECT {REMOVAL_COLUMNS} FROM {table} WHERE status = 'completed' AND completed_at < ? ALLOW FILTERING"),
                (before,),
            ).await.map_err(|error| error.to_string())?.rows_stream::<Removal>().map_err(|error| error.to_string())?;
            let mut deleted = 0;
            while let Some(row) = rows.try_next().await.map_err(|error| error.to_string())? {
                if remove(&session, &table, row).await? {
                    deleted += 1;
                }
            }
            Ok(deleted)
        })
    }

    fn update_shard_id(&self, id: &str, shard: i32) -> Result<(), UpdatesStorageError> {
        let id = id.to_owned();
        self.with_cleanup("update cleanup shard", move |session, table| async move {
            let task = read_task(&session, &table, &id)
                .await?
                .ok_or_else(|| format!("cleanup task not found: {id}"))?;
            let query = format!("UPDATE {table} SET shard_id = ? {}", attempt_condition());
            let result = session
                .query_unpaged(
                    query,
                    (
                        shard,
                        &id,
                        task_status_to_db_value(task.status),
                        task.shard_id,
                        task.retry_count,
                        task.created_at,
                    ),
                )
                .await
                .map_err(|error| error.to_string())?;
            if !parse_lwt_applied(result)? {
                return Err(format!("cleanup task changed while moving shard for {id}"));
            }
            Ok(())
        })
    }
}
