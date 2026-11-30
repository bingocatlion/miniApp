//! Conditional cleanup task updates shared by the two PostgreSQL adapters.

use diesel::pg::PgConnection;
use diesel::result::QueryResult;
use diesel::sql_types::{BigInt, Int4, Text};
use diesel::{sql_query, RunQueryDsl};

use crate::updates::types::CleanupTask;

/// Marks a single matching pending attempt as running.
pub(super) fn claim_pending(
    conn: &mut PgConnection,
    task: &CleanupTask,
    now: i64,
) -> QueryResult<bool> {
    sql_query(
        "UPDATE cleanup_tasks SET status = 'running', started_at = $1,
            completed_at = NULL, error_message = NULL
         WHERE id = $2 AND shard_id = $3 AND retry_count = $4 AND created_at = $5
           AND status = 'pending'",
    )
    .bind::<BigInt, _>(now)
    .bind::<Text, _>(&task.id)
    .bind::<Int4, _>(task.shard_id)
    .bind::<Int4, _>(task.retry_count)
    .bind::<BigInt, _>(task.created_at)
    .execute(conn)
    .map(|updated| updated == 1)
}

/// Clears the failed attempt's timestamps and advances its retry count in one write.
pub(super) fn requeue_failed(
    conn: &mut PgConnection,
    task: &CleanupTask,
    max_retries: i32,
) -> QueryResult<bool> {
    sql_query(
        "UPDATE cleanup_tasks SET status = 'pending', retry_count = retry_count + 1,
            started_at = NULL, completed_at = NULL, error_message = NULL
         WHERE id = $1 AND shard_id = $2 AND retry_count = $3 AND created_at = $4
           AND status = 'failed' AND retry_count < $5",
    )
    .bind::<Text, _>(&task.id)
    .bind::<Int4, _>(task.shard_id)
    .bind::<Int4, _>(task.retry_count)
    .bind::<BigInt, _>(task.created_at)
    .bind::<Int4, _>(max_retries)
    .execute(conn)
    .map(|updated| updated == 1)
}
