use std::{collections::BTreeMap, num::NonZeroU16};

use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{
    Array, BigInt, Integer, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid,
};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use serde_json::Value;
use uuid::Uuid;

use crate::analytics::events::MAX_OUTBOX_BATCH;
use crate::repository::RepositoryError;

/// One PostgreSQL outbox row locked by the current tick.
#[derive(QueryableByName)]
pub(super) struct OutboxRow {
    #[diesel(sql_type = BigInt)]
    pub id: i64,
    #[diesel(sql_type = Timestamptz)]
    pub created_at: DateTime<Utc>,
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    pub ts: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    pub event: String,
    #[diesel(sql_type = Jsonb)]
    pub payload: Value,
}

/// Matching arrays for the composite `(id, created_at)` partitioned key.
#[derive(Default)]
pub(super) struct BatchKeys {
    ids: Vec<i64>,
    created: Vec<DateTime<Utc>>,
}

impl BatchKeys {
    /// Appends a row's complete partitioned primary key.
    pub fn push(&mut self, id: i64, created_at: DateTime<Utc>) {
        self.ids.push(id);
        self.created.push(created_at);
    }

    /// Returns the high end of the selected ID order.
    pub fn last_id(&self) -> Option<i64> {
        self.ids.last().copied()
    }
}

/// Locks due rows in ID order, skipping rows held by another transaction.
pub(super) fn select_due(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<OutboxRow>, RepositoryError> {
    Ok(sql_query(
        "SELECT id, created_at, tenant_id, ts, event, payload
        FROM mp_analytics.analytics_outbox WHERE flushed_at IS NULL AND next_attempt_at <= $1
        ORDER BY id, created_at LIMIT $2 FOR UPDATE SKIP LOCKED",
    )
    .bind::<Timestamptz, _>(now)
    .bind::<BigInt, _>(limit as i64)
    .load(conn)?)
}

/// Retrieves assigned retention limits through the worker-only capability.
pub(super) fn load_plans(
    conn: &mut PgConnection,
    ids: Option<&[Uuid]>,
) -> Result<BTreeMap<Uuid, NonZeroU16>, RepositoryError> {
    #[derive(QueryableByName)]
    struct Plan {
        #[diesel(sql_type = SqlUuid)]
        tenant_id: Uuid,
        #[diesel(sql_type = Integer)]
        retention_days: i32,
    }
    sql_query("SELECT tenant_id, retention_days FROM mp_analytics.retention_plans($1)")
        .bind::<Nullable<Array<SqlUuid>>, _>(ids)
        .load::<Plan>(conn)?
        .into_iter()
        .map(|plan| {
            let days = u16::try_from(plan.retention_days)
                .ok()
                .and_then(NonZeroU16::new)
                .ok_or_else(|| {
                    RepositoryError::Configuration(
                        "invalid configured analytics retention days".into(),
                    )
                })?;
            Ok((plan.tenant_id, days))
        })
        .collect()
}

/// Acknowledges only the exact locked outbox keys, including poison dispositions.
pub(super) fn acknowledge(
    conn: &mut PgConnection,
    keys: &BatchKeys,
    now: DateTime<Utc>,
) -> Result<usize, RepositoryError> {
    Ok(sql_query(
        "UPDATE mp_analytics.analytics_outbox AS o SET flushed_at = $3
        FROM unnest($1::bigint[], $2::timestamptz[]) AS b(id, created_at)
        WHERE o.id = b.id AND o.created_at = b.created_at AND o.flushed_at IS NULL",
    )
    .bind::<Array<BigInt>, _>(&keys.ids)
    .bind::<Array<Timestamptz>, _>(&keys.created)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?)
}

/// Advances the observed flush ID monotonically after successful delivery.
pub(super) fn advance_watermark(conn: &mut PgConnection, id: i64) -> Result<(), RepositoryError> {
    sql_query("INSERT INTO mp_analytics.backend_state(key,value) VALUES ('last_flush_id', to_jsonb($1::bigint))
        ON CONFLICT (key) DO UPDATE SET value = to_jsonb(greatest(backend_state.value::bigint, $1))")
        .bind::<BigInt,_>(id).execute(conn)?;
    Ok(())
}

/// Adds the committed poison rows to the durable count.
pub(super) fn count_poison(conn: &mut PgConnection, count: i64) -> Result<(), RepositoryError> {
    sql_query("INSERT INTO mp_analytics.backend_state(key,value) VALUES ('poison_count', to_jsonb($1::bigint))
        ON CONFLICT (key) DO UPDATE SET value = to_jsonb(backend_state.value::bigint + $1)")
        .bind::<BigInt,_>(count).execute(conn)?;
    Ok(())
}

/// Persists an exponential delay per row, from one second up to sixty seconds.
pub(super) fn retry(
    conn: &mut PgConnection,
    keys: &BatchKeys,
    now: DateTime<Utc>,
) -> Result<usize, RepositoryError> {
    Ok(sql_query("UPDATE mp_analytics.analytics_outbox AS o SET
              attempts = least(o.attempts::bigint + 1, 2147483647)::integer,
              next_attempt_at = $3 + make_interval(secs => least(60, 1 << least(greatest(o.attempts, 0), 6)))
        FROM unnest($1::bigint[], $2::timestamptz[]) AS b(id, created_at)
        WHERE o.id = b.id AND o.created_at = b.created_at AND o.flushed_at IS NULL")
        .bind::<Array<BigInt>,_>(&keys.ids).bind::<Array<Timestamptz>,_>(&keys.created)
        .bind::<Timestamptz,_>(now).execute(conn)?)
}

/// Deletes bounded old acknowledged rows and then releases their unused dedup keys.
pub(super) fn cleanup(
    conn: &mut PgConnection,
    cutoff: DateTime<Utc>,
) -> Result<(usize, usize), RepositoryError> {
    let expired = sql_query(
        "WITH expired AS (
          SELECT id, created_at FROM mp_analytics.analytics_outbox
          WHERE created_at < $1 AND flushed_at < $1
          ORDER BY flushed_at, id LIMIT $2 FOR UPDATE SKIP LOCKED
        ) DELETE FROM mp_analytics.analytics_outbox o USING expired e
          WHERE o.id = e.id AND o.created_at = e.created_at",
    )
    .bind::<Timestamptz, _>(cutoff)
    .bind::<BigInt, _>(MAX_OUTBOX_BATCH as i64)
    .execute(conn)?;
    let orphan_keys = sql_query("WITH unused AS (
          SELECT k.tenant_id, k.dedup_key FROM mp_analytics.analytics_outbox_key k
          WHERE k.created_at < $1 AND NOT EXISTS (
              SELECT 1 FROM mp_analytics.analytics_outbox o WHERE o.tenant_id = k.tenant_id AND o.dedup_key = k.dedup_key
          ) ORDER BY k.created_at, k.tenant_id, k.dedup_key LIMIT $2 FOR UPDATE SKIP LOCKED
        ) DELETE FROM mp_analytics.analytics_outbox_key k USING unused u
          WHERE k.tenant_id = u.tenant_id AND k.dedup_key = u.dedup_key")
        .bind::<Timestamptz,_>(cutoff).bind::<BigInt,_>(MAX_OUTBOX_BATCH as i64).execute(conn)?;
    Ok((expired, orphan_keys))
}
