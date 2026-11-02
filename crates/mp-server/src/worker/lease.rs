//! `mp_platform.worker_lease` statements (`services/mp-server.md` §8 steps 1, 2, 3 and 5).
//!
//! The table has no `tenant_id` (not under RLS); statements run on the service login role, which must be a member
//! of `mp_platform_app` (DML on `mp_platform`). Every statement is marked `/* system */` for the tenant-predicate
//! audit.

use crate::repository::RepositoryError;
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Double, Text};
use diesel::{QueryableByName, RunQueryDsl};
use std::time::Duration;

#[derive(QueryableByName)]
struct FencingRow {
    #[diesel(sql_type = BigInt)]
    fencing: i64,
}

fn secs(ttl: Duration) -> f64 {
    ttl.as_secs_f64()
}

/// Takes the lease `name` for `holder` when it is free or expired; returns the new fencing number, `None` while
/// another holder's lease is live. Each change of holder increments the fencing number.
pub fn acquire(
    conn: &mut PgConnection,
    name: &str,
    holder: &str,
    ttl: Duration,
) -> Result<Option<i64>, RepositoryError> {
    let rows: Vec<FencingRow> = diesel::sql_query(
        "INSERT INTO mp_platform.worker_lease AS l (name, holder, expires_at, fencing) \
         VALUES ($1, $2, now() + make_interval(secs => $3), 1) \
         ON CONFLICT (name) DO UPDATE SET holder = EXCLUDED.holder, fencing = l.fencing + 1, \
           expires_at = now() + make_interval(secs => $3) \
         WHERE l.expires_at < now() \
         RETURNING fencing /* system */",
    )
    .bind::<Text, _>(name)
    .bind::<Text, _>(holder)
    .bind::<Double, _>(secs(ttl))
    .load(conn)?;
    let fencing = rows.into_iter().next().map(|r| r.fencing);
    tracing::debug!(name, holder, ?fencing, "worker lease acquire");
    Ok(fencing)
}

/// Extends the lease; `false` when it is no longer ours (another holder took it, or the fencing moved on).
pub fn heartbeat(
    conn: &mut PgConnection,
    name: &str,
    holder: &str,
    fencing: i64,
    ttl: Duration,
) -> Result<bool, RepositoryError> {
    let updated = diesel::sql_query(
        "UPDATE mp_platform.worker_lease SET expires_at = now() + make_interval(secs => $4) \
         WHERE name = $1 AND holder = $2 AND fencing = $3 /* system */",
    )
    .bind::<Text, _>(name)
    .bind::<Text, _>(holder)
    .bind::<BigInt, _>(fencing)
    .bind::<Double, _>(secs(ttl))
    .execute(conn)?;
    tracing::debug!(
        name,
        holder,
        fencing,
        held = updated == 1,
        "worker lease heartbeat"
    );
    Ok(updated == 1)
}

/// Fence of a worker write transaction: locks our live lease row `FOR SHARE` until the transaction ends, so the
/// lease cannot change holder mid-write; `false` when the lease is gone, expired or held under another fencing.
pub fn fence(
    conn: &mut PgConnection,
    name: &str,
    holder: &str,
    fencing: i64,
) -> Result<bool, RepositoryError> {
    let rows: Vec<FencingRow> = diesel::sql_query(
        "SELECT fencing FROM mp_platform.worker_lease \
         WHERE name = $1 AND holder = $2 AND fencing = $3 AND expires_at > now() FOR SHARE /* system */",
    )
    .bind::<Text, _>(name)
    .bind::<Text, _>(holder)
    .bind::<BigInt, _>(fencing)
    .load(conn)?;
    Ok(!rows.is_empty())
}

/// Gives the lease up (shutdown or lost lease); a no-op when it already changed hands.
pub fn release(
    conn: &mut PgConnection,
    name: &str,
    holder: &str,
    fencing: i64,
) -> Result<(), RepositoryError> {
    let deleted = diesel::sql_query(
        "DELETE FROM mp_platform.worker_lease WHERE name = $1 AND holder = $2 AND fencing = $3 /* system */",
    )
    .bind::<Text, _>(name)
    .bind::<Text, _>(holder)
    .bind::<BigInt, _>(fencing)
    .execute(conn)?;
    tracing::debug!(
        name,
        holder,
        fencing,
        released = deleted == 1,
        "worker lease release"
    );
    Ok(())
}
