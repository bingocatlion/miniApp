//! Fenced delivery, engine generation checks, and durable delete tombstones.

use futures_util::{stream, StreamExt, TryStreamExt};
use redis::aio::MultiplexedConnection;
use serde_json::Value;
use uuid::Uuid;

use super::plan::{Plan, Work};
use crate::search::{
    client::SearchClient,
    document::DocumentChange,
    error::{SearchError, SearchResult},
    queue::{BatchDisposition, RowDisposition},
    schema::projection_schema,
};
use crate::search_index::IndexKind;

const SCOPE_CONCURRENCY: usize = 4;
const DOCUMENT_CONCURRENCY: usize = 16;
const TOMBSTONE_TTL_SECS: u32 = 24 * 60 * 60;

#[derive(Clone, Copy)]
enum Destination<'a> {
    Published(&'a str),
    Staged { alias: &'a str, physical: &'a str },
}

impl<'a> Destination<'a> {
    /// Returns the live or staged index to mutate.
    fn index(self) -> &'a str {
        match self {
            Self::Published(alias) => alias,
            Self::Staged { physical, .. } => physical,
        }
    }

    /// Selects the stable tombstone namespace shared by index generations.
    fn alias(self) -> &'a str {
        match self {
            Self::Published(alias) | Self::Staged { alias, .. } => alias,
        }
    }
}

/// Sends tenant/index groups concurrently with bounded downstream traffic.
pub(super) async fn deliver(
    engine: &SearchClient,
    redis: &redis::Client,
    prefix: &str,
    locales: &[String],
    plan: Plan,
) -> SearchResult<BatchDisposition> {
    if !engine.check_health().await?.healthy {
        return Ok(BatchDisposition::Unavailable);
    }
    let Plan {
        mut dispositions,
        groups,
    } = plan;
    if groups.is_empty() {
        return Ok(BatchDisposition::Resolved(dispositions));
    }
    let conn = redis
        .get_multiplexed_async_connection()
        .await
        .map_err(redis_unavailable)?;
    let resolved: Vec<Vec<usize>> = stream::iter(groups)
        .map(|((kind, tenant), jobs)| {
            apply_group(engine, conn.clone(), prefix, locales, kind, tenant, jobs)
        })
        .buffer_unordered(SCOPE_CONCURRENCY)
        .try_collect()
        .await?;
    for row in resolved.into_iter().flatten() {
        dispositions[row] = RowDisposition::Applied;
    }
    Ok(BatchDisposition::Resolved(dispositions))
}

/// Distinguishes infrastructure failures from a rejected document.
pub(super) fn unavailable(error: &SearchError) -> bool {
    matches!(
        error,
        SearchError::ConnectionError(_)
            | SearchError::TimeoutError { .. }
            | SearchError::AuthenticationError(_)
            | SearchError::EngineApiError {
                code: 408 | 429 | 500..=599,
                ..
            }
    )
}

/// Applies a complete replay batch to its unpublished physical index.
pub(super) async fn deliver_staged(
    engine: &SearchClient,
    connection: MultiplexedConnection,
    alias: &str,
    physical: &str,
    plan: Plan,
) -> SearchResult<()> {
    let Plan {
        mut dispositions,
        groups,
    } = plan;
    if groups.len() > 1 {
        return Err(SearchError::InvalidSchemaError(
            "rebuild batch contains more than one tenant index".into(),
        ));
    }
    for jobs in groups.into_values() {
        let destination = Destination::Staged { alias, physical };
        for row in apply_jobs(engine, connection.clone(), destination, jobs).await? {
            dispositions[row] = RowDisposition::Applied;
        }
    }
    if dispositions
        .iter()
        .any(|outcome| matches!(outcome, RowDisposition::Retry))
    {
        return Err(SearchError::EngineApiError {
            code: 422,
            message: "replacement search index rejected a projection batch".into(),
        });
    }
    Ok(())
}

/// Redacts Redis endpoint and credential information.
fn redis_unavailable(_: redis::RedisError) -> SearchError {
    SearchError::ConnectionError("search tombstone storage unavailable".into())
}

/// Creates and publishes generation zero for a new tenant index.
pub(super) async fn ensure_alias(
    engine: &SearchClient,
    alias: &str,
    prefix: &str,
    locales: &[String],
    kind: IndexKind,
    tenant: Uuid,
) -> SearchResult<()> {
    if let Some(target) = engine.get_alias(alias).await? {
        return alias_generation(alias, &target).map(|_| ());
    }

    let schema = projection_schema(kind, prefix, tenant, 0, locales)?;
    match engine.create_index(&schema).await {
        Ok(()) | Err(SearchError::IndexAlreadyExistsError(_)) => {}
        Err(error) => return Err(error),
    }
    engine.swap_alias(alias, &schema.name).await
}

/// Validates and reads the generation of a tenant alias target.
pub(super) fn alias_generation(alias: &str, target: &str) -> SearchResult<u64> {
    target
        .strip_prefix(alias)
        .and_then(|value| value.strip_prefix("_g"))
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| {
            SearchError::InvalidSchemaError(
                "search alias target disagrees with its tenant index".into(),
            )
        })
}

/// Checks eligible operations, sends each operation class in bulk, and collects confirmed rows.
async fn apply_group(
    engine: &SearchClient,
    conn: MultiplexedConnection,
    prefix: &str,
    locales: &[String],
    kind: IndexKind,
    tenant: Uuid,
    jobs: Vec<Work>,
) -> SearchResult<Vec<usize>> {
    let alias = kind.alias(prefix, tenant);
    if let Err(error) = ensure_alias(engine, &alias, prefix, locales, kind, tenant).await {
        if unavailable(&error) {
            return Err(error);
        }
        return Ok(Vec::new());
    }
    apply_jobs(engine, conn, Destination::Published(&alias), jobs).await
}

/// Sends a batch to either the current alias or a replacement physical index.
async fn apply_jobs(
    engine: &SearchClient,
    conn: MultiplexedConnection,
    destination: Destination<'_>,
    jobs: Vec<Work>,
) -> SearchResult<Vec<usize>> {
    let mut checked = stream::iter(jobs)
        .map(|work| {
            let connection = conn.clone();
            async move {
                let row = work.row;
                (row, prepare(engine, connection, destination, work).await)
            }
        })
        .buffer_unordered(DOCUMENT_CONCURRENCY);
    let mut applied = Vec::new();
    let mut upserts = Vec::new();
    let mut deletes = Vec::new();
    while let Some((row, result)) = checked.next().await {
        match result {
            Ok(None) => applied.push(row),
            Ok(Some(DocumentChange::Upsert { document, .. })) => upserts.push((row, document)),
            Ok(Some(DocumentChange::Delete { id })) => deletes.push((row, id.to_string())),
            Err(error) if unavailable(&error) => return Err(error),
            Err(_) => {}
        }
    }
    applied.extend(
        send_bulk(upserts, |docs| {
            engine.add_documents(destination.index(), docs)
        })
        .await?,
    );
    applied.extend(
        send_bulk(deletes, |ids| {
            engine.delete_documents(destination.index(), ids)
        })
        .await?,
    );
    Ok(applied)
}

/// Reads both generation guards before staging a native mutation.
async fn prepare(
    engine: &SearchClient,
    mut conn: MultiplexedConnection,
    destination: Destination<'_>,
    work: Work,
) -> SearchResult<Option<DocumentChange>> {
    let doc_id = work.id.to_string();
    let key = tombstone_key(destination.alias(), work.id);
    let staged = matches!(destination, Destination::Staged { .. });
    let marker: Option<i64> = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut conn)
        .await
        .map_err(redis_unavailable)?;
    if !staged && marker.is_some_and(|generation| generation > work.generation) {
        return Ok(None);
    }
    let existing =
        match engine.get_document(destination.index(), &doc_id).await {
            Ok(value) => Some(value.get("generation").and_then(Value::as_i64).ok_or_else(
                || {
                    SearchError::SerializationError(
                        "search document has no numeric generation".into(),
                    )
                },
            )?),
            Err(SearchError::DocumentNotFoundError { .. }) => None,
            Err(error) => return Err(error),
        };
    if let Some(marker) = marker.filter(|marker| staged && *marker >= work.generation) {
        return Ok(existing
            .is_some_and(|generation| generation <= marker)
            .then_some(DocumentChange::Delete { id: work.id }));
    }
    let staged_delete = staged && matches!(&work.change, Ok(DocumentChange::Delete { .. }));
    if existing.is_some_and(|generation| {
        generation > work.generation || (generation == work.generation && !staged_delete)
    }) {
        return Ok(None);
    }
    let change = work.change?;
    match change {
        DocumentChange::Upsert { .. } if marker == Some(work.generation) => return Ok(None),
        DocumentChange::Delete { .. } if !staged => {
            if existing.is_none() && marker == Some(work.generation) {
                return Ok(None);
            }
            if !record_tombstone(&mut conn, &key, work.generation).await? {
                return Ok(None);
            }
        }
        _ => {}
    }
    Ok(Some(change))
}

/// Uses the tenant-scoped alias as the index part of the Redis key.
fn tombstone_key(alias: &str, id: Uuid) -> String {
    format!("mp:search:tomb:{alias}:{id}")
}

/// Stores a monotonic marker before deletion, comparing decimal strings at full i64 precision.
async fn record_tombstone(
    conn: &mut MultiplexedConnection,
    key: &str,
    generation: i64,
) -> SearchResult<bool> {
    redis::cmd("EVAL")
        .arg(
            "local old = redis.call('GET', KEYS[1])
         local new = ARGV[1]
         if old and (#old > #new or (#old == #new and old > new)) then return 0 end
         redis.call('SET', KEYS[1], new, 'EX', ARGV[2])
         return 1",
        )
        .arg(1)
        .arg(key)
        .arg(generation)
        .arg(TOMBSTONE_TTL_SECS)
        .query_async(conn)
        .await
        .map_err(redis_unavailable)
}

/// Isolates rejected rows after a bulk failure. Already applied writes can be replayed safely.
async fn send_bulk<T, R, Fut>(
    items: Vec<(usize, T)>,
    send: impl Fn(Vec<T>) -> Fut,
) -> SearchResult<Vec<usize>>
where
    T: Clone,
    Fut: std::future::Future<Output = SearchResult<R>>,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }
    if items.len() > 1 {
        let payloads = items.iter().map(|(_, value)| value.clone()).collect();
        match send(payloads).await {
            Ok(_) => return Ok(items.into_iter().map(|(row, _)| row).collect()),
            Err(error) if unavailable(&error) => return Err(error),
            Err(_) => {}
        }
    }
    stream::iter(items)
        .map(|(row, payload)| {
            let sent = send(vec![payload]);
            async move {
                match sent.await {
                    Ok(_) => Ok(Some(row)),
                    Err(error) if unavailable(&error) => Err(error),
                    Err(_) => Ok(None),
                }
            }
        })
        .buffer_unordered(DOCUMENT_CONCURRENCY)
        .try_filter_map(|row| async move { Ok(row) })
        .try_collect()
        .await
}
