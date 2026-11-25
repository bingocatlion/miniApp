//! Lease-protected selection and acknowledgement of search projection batches.

use chrono::{DateTime, TimeDelta, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{Array, BigInt, Bool, Integer, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, Connection, OptionalExtension, QueryableByName, RunQueryDsl};
use uuid::Uuid;

use crate::repository::RepositoryError;
use crate::search_index::IndexKind;
use crate::worker::{WorkerCtx, WorkerError};

/// Maximum number of rows a search tick may lock.
pub const MAX_SEARCH_BATCH: usize = crate::config::SEARCH_INDEXER_MAX_BATCH;
/// Attempts after which a row is marked processed and treated as a dead letter.
pub const SEARCH_MAX_ATTEMPTS: i32 = crate::config::SEARCH_INDEXER_DEFAULT_ATTEMPTS;
const OUTAGE_DELAY: TimeDelta = TimeDelta::seconds(30);

/// Holds a tenant/index lock until the surrounding fenced transaction finishes.
pub(super) fn try_scope(
    conn: &mut PgConnection,
    tenant: Uuid,
    kind: IndexKind,
) -> Result<bool, RepositoryError> {
    #[derive(QueryableByName)]
    struct ScopeLock {
        #[diesel(sql_type = Bool)]
        acquired: bool,
    }
    Ok(sql_query(
        "SELECT pg_try_advisory_xact_lock(hashtextextended('mp.search:' || $1::uuid::text || ':' || $2, 0)) AS acquired",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(kind.as_str())
    .get_result::<ScopeLock>(conn)?.acquired)
}

/// Prevents ordinary delivery from passing a durable switch or rollback between worker ticks.
pub(super) fn try_delivery_scope(
    conn: &mut PgConnection,
    tenant: Uuid,
    kind: IndexKind,
) -> Result<bool, RepositoryError> {
    if !try_scope(conn, tenant, kind)? {
        return Ok(false);
    }
    #[derive(QueryableByName)]
    struct Availability {
        #[diesel(sql_type = Bool)]
        available: bool,
    }
    Ok(sql_query(
        "SELECT NOT EXISTS (SELECT 1 FROM mp_search.index_state
         WHERE tenant_id = $1 AND index = $2 AND switch_generation IS NOT NULL) AS available",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(kind.as_str())
    .get_result::<Availability>(conn)?
    .available)
}

/// Reads the committed high ID after a scope is fenced from regular delivery.
///
/// A writer still in flight retains its pending row for delivery after the fence.
pub(super) fn visible_watermark(conn: &mut PgConnection) -> Result<i64, RepositoryError> {
    #[derive(QueryableByName)]
    struct Watermark {
        #[diesel(sql_type = BigInt)]
        id: i64,
    }
    sql_query(
        "SELECT COALESCE((SELECT max(id) FROM mp_search.search_outbox), 0) AS id
         WHERE current_setting('transaction_isolation') = 'read committed'",
    )
    .get_result::<Watermark>(conn)
    .optional()?
    .map(|watermark| watermark.id)
    .ok_or_else(|| RepositoryError::Validation("search checkpoint requires READ COMMITTED".into()))
}

/// A durable outbox intent selected for delivery or reconstruction.
#[derive(QueryableByName)]
pub struct PendingProjection {
    #[diesel(sql_type = BigInt)]
    pub id: i64,
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub index: String,
    #[diesel(sql_type = Text)]
    pub doc_id: String,
    #[diesel(sql_type = Text)]
    pub op: String,
    #[diesel(sql_type = BigInt)]
    pub generation: i64,
}

/// Captures a committed outbox checkpoint for a rebuild.
///
/// Use a short READ COMMITTED transaction. The lock is released at the end of the
/// outer transaction. An in-flight writer causes immediate failure so the caller
/// can retry without keeping the outbox locked.
pub fn rebuild_checkpoint(conn: &mut PgConnection) -> Result<i64, RepositoryError> {
    let checkpoint = conn.transaction::<_, RepositoryError, _>(|db| {
        // Sequence IDs can be allocated in one order and committed in another.
        sql_query("LOCK TABLE mp_search.search_outbox IN SHARE MODE NOWAIT").execute(db)?;
        visible_watermark(db)
    })?;
    tracing::debug!(checkpoint, "captured committed search outbox checkpoint");
    Ok(checkpoint)
}

/// Reads one ordered page in the exclusive-lower, inclusive-upper replay range.
pub fn rebuild_changes(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    kind: IndexKind,
    after: i64,
    through: i64,
) -> Result<Vec<PendingProjection>, RepositoryError> {
    let rows = sql_query(
        "SELECT id, tenant_id, index, doc_id, op, generation
         FROM mp_search.search_outbox
         WHERE tenant_id = $1 AND index = $2 AND id > $3 AND id <= $4
         ORDER BY id LIMIT $5",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Text, _>(kind.as_str())
    .bind::<BigInt, _>(after)
    .bind::<BigInt, _>(through)
    .bind::<BigInt, _>(MAX_SEARCH_BATCH as i64)
    .load::<PendingProjection>(conn)?;
    tracing::debug!(
        %tenant_id,
        index = kind.as_str(),
        after,
        through,
        returned = rows.len(),
        "loaded search rebuild replay page"
    );
    Ok(rows)
}

/// Delivery result of an individual outbox row.
#[derive(Clone, Copy)]
pub enum RowDisposition {
    Applied,
    Retry,
}

/// Classifies a delivery attempt for the whole selected batch.
pub enum BatchDisposition {
    /// Entries match the selected rows in ID order.
    Resolved(Vec<RowDisposition>),
    /// No rows should consume attempts when the backend is unavailable.
    Unavailable,
}

/// Reports the committed disposition of a tick.
#[derive(Default)]
pub struct BatchReport {
    pub selected: usize,
    pub applied: usize,
    pub deferred: usize,
    pub retried: usize,
    pub dead_lettered: usize,
}

/// Locks a due batch, lets the indexer dispatch, and commits the resulting queue state.
pub async fn process_due<F>(
    ctx: &WorkerCtx,
    clock: impl Fn() -> DateTime<Utc> + Send + 'static,
    dispatch: F,
) -> Result<BatchReport, WorkerError>
where
    F: FnOnce(&mut PgConnection, &[PendingProjection]) -> Result<BatchDisposition, RepositoryError>
        + Send
        + 'static,
{
    process_due_with_limits(ctx, clock, MAX_SEARCH_BATCH, SEARCH_MAX_ATTEMPTS, dispatch).await
}

/// Applies the process-configured limit to both selection and committed failed attempts.
pub(super) async fn process_due_with_limits<F>(
    ctx: &WorkerCtx,
    clock: impl Fn() -> DateTime<Utc> + Send + 'static,
    batch_limit: usize,
    max_attempts: i32,
    dispatch: F,
) -> Result<BatchReport, WorkerError>
where
    F: FnOnce(&mut PgConnection, &[PendingProjection]) -> Result<BatchDisposition, RepositoryError>
        + Send
        + 'static,
{
    let report = ctx
        .tx_blocking(move |conn| {
            let rows = lock_due(conn, clock(), batch_limit)?;
            let mut report = BatchReport {
                selected: rows.len(),
                ..BatchReport::default()
            };
            if rows.is_empty() {
                return Ok(report);
            }
            let disposition = dispatch(conn, &rows)?;
            let finished = clock();
            match disposition {
                BatchDisposition::Unavailable => {
                    let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
                    report.deferred = defer(conn, &ids, finished + OUTAGE_DELAY)?;
                }
                BatchDisposition::Resolved(dispositions) => {
                    if dispositions.len() != rows.len() {
                        return Err(RepositoryError::Validation(
                            "search dispatch must resolve each locked outbox row".into(),
                        ));
                    }
                    let mut applied = Vec::new();
                    let mut failed = Vec::new();
                    for (row, outcome) in rows.iter().zip(dispositions) {
                        match outcome {
                            RowDisposition::Applied => applied.push(row.id),
                            RowDisposition::Retry => failed.push(row.id),
                        }
                    }
                    if !applied.is_empty() {
                        report.applied = acknowledge(conn, &applied, finished)?;
                    }
                    if !failed.is_empty() {
                        (report.retried, report.dead_lettered) =
                            retry(conn, &failed, finished, max_attempts)?;
                    }
                }
            }
            Ok(report)
        })
        .await?;
    tracing::debug!(
        selected = report.selected,
        applied = report.applied,
        deferred = report.deferred,
        retried = report.retried,
        dead_lettered = report.dead_lettered,
        "search outbox batch committed"
    );
    Ok(report)
}

/// Selects the oldest eligible rows while letting concurrent locks finish independently.
fn lock_due(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<PendingProjection>, RepositoryError> {
    Ok(sql_query(
        "SELECT id, tenant_id, index, doc_id, op, generation
         FROM mp_search.search_outbox
         WHERE processed_at IS NULL AND next_attempt_at <= $1
         ORDER BY id LIMIT $2 FOR UPDATE SKIP LOCKED",
    )
    .bind::<Timestamptz, _>(now)
    .bind::<BigInt, _>(limit as i64)
    .load(conn)?)
}

/// Reschedules an unavailable batch without acknowledging rows or changing their attempts.
fn defer(
    conn: &mut PgConnection,
    ids: &[i64],
    due: DateTime<Utc>,
) -> Result<usize, RepositoryError> {
    Ok(sql_query(
        "UPDATE mp_search.search_outbox SET next_attempt_at = $2
         WHERE id = ANY($1) AND processed_at IS NULL",
    )
    .bind::<Array<BigInt>, _>(ids)
    .bind::<Timestamptz, _>(due)
    .execute(conn)?)
}

/// Marks delivered entries processed and advances each affected tenant index monotonically.
fn acknowledge(
    conn: &mut PgConnection,
    ids: &[i64],
    now: DateTime<Utc>,
) -> Result<usize, RepositoryError> {
    let applied = sql_query(
        "UPDATE mp_search.search_outbox SET processed_at = $2
         WHERE id = ANY($1) AND processed_at IS NULL",
    )
    .bind::<Array<BigInt>, _>(ids)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    sql_query(
        "INSERT INTO mp_search.index_state(tenant_id, index, watermark, last_ok_at)
         SELECT tenant_id, index, max(id), $2 FROM mp_search.search_outbox
         WHERE id = ANY($1) GROUP BY tenant_id, index
         ON CONFLICT (tenant_id, index) DO UPDATE SET
           watermark = greatest(index_state.watermark, excluded.watermark),
           last_ok_at = greatest(index_state.last_ok_at, excluded.last_ok_at)",
    )
    .bind::<Array<BigInt>, _>(ids)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(applied)
}

/// Persists per-row exponential delays and marks the final failures as dead letters.
fn retry(
    conn: &mut PgConnection,
    ids: &[i64],
    now: DateTime<Utc>,
    max_attempts: i32,
) -> Result<(usize, usize), RepositoryError> {
    #[derive(QueryableByName)]
    struct Counts {
        #[diesel(sql_type = BigInt)]
        retry_count: i64,
        #[diesel(sql_type = BigInt)]
        dead_count: i64,
    }

    let counts = sql_query(
        "WITH failed AS (
           UPDATE mp_search.search_outbox
           SET attempts = least(greatest(attempts::bigint, 0) + 1, 2147483647)::integer,
               next_attempt_at = $2 + make_interval(secs => least(60, 1 << least(6, greatest(attempts, 0)))),
               processed_at = CASE WHEN attempts >= $3 - 1 THEN $2 ELSE NULL END
           WHERE id = ANY($1) AND processed_at IS NULL
           RETURNING processed_at
         )
         SELECT count(*) FILTER (WHERE processed_at IS NULL) AS retry_count,
                count(*) FILTER (WHERE processed_at IS NOT NULL) AS dead_count
         FROM failed",
    )
    .bind::<Array<BigInt>, _>(ids)
    .bind::<Timestamptz, _>(now)
    .bind::<Integer, _>(max_attempts)
    .get_result::<Counts>(conn)?;
    Ok((counts.retry_count as usize, counts.dead_count as usize))
}
