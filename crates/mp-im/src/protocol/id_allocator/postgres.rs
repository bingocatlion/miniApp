//! PostgreSQL per-application protocol range allocation.

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};

use super::{
    PgPool, ProtocolIdAllocationError, ALLOCATOR_RANGES, MAX_ALLOCATE_RETRIES, PEER_TYPE_USER,
    USER_MAX_ID, USER_MIN_ID,
};

#[derive(QueryableByName)]
struct AllocatorRow {
    #[diesel(sql_type = Text)]
    pub peer_type: String,
    #[diesel(sql_type = BigInt)]
    pub next_id: i64,
    #[diesel(sql_type = BigInt)]
    pub min_id: i64,
    #[diesel(sql_type = BigInt)]
    pub max_id: i64,
}

/// Runs PostgreSQL allocation setup outside the async executor.
pub(super) async fn ensure_schema(
    pool: &PgPool,
    app_id: i64,
) -> Result<(), ProtocolIdAllocationError> {
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        ensure_schema_with_conn(&mut conn, app_id).map(|_| ())
    })
    .await
    .map_err(|error| ProtocolIdAllocationError::Internal(error.to_string()))?
}

/// Conditionally advances the persisted counter before returning the reserved ID.
pub(super) async fn allocate_user_id(
    pool: &PgPool,
    app_id: i64,
) -> Result<i64, ProtocolIdAllocationError> {
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        let table = ensure_schema_with_conn(&mut conn, app_id)?;

        for _ in 0..MAX_ALLOCATE_RETRIES {
            let (candidate, _min_id, _max_id) =
                select_allocator_with_conn(&mut conn, table, app_id, PEER_TYPE_USER)?;
            if !(USER_MIN_ID..=USER_MAX_ID).contains(&candidate) {
                return Err(ProtocolIdAllocationError::Validation(format!(
                    "user id allocator exhausted: next_id={} range=[{}, {}]",
                    candidate, USER_MIN_ID, USER_MAX_ID
                )));
            }
            let bumped = bump_allocator_with_conn(
                &mut conn,
                table,
                app_id,
                PEER_TYPE_USER,
                candidate,
                candidate + 1,
            )?;
            if bumped > 0 {
                return Ok(candidate);
            }
        }

        Err(ProtocolIdAllocationError::Internal(
            "failed to allocate protocol user id after retries".to_string(),
        ))
    })
    .await
    .map_err(|error| ProtocolIdAllocationError::Internal(error.to_string()))?
}

/// Seeds missing allocation ranges in the authoritative table without changing existing counters.
fn ensure_schema_with_conn(
    conn: &mut PgConnection,
    app_id: i64,
) -> Result<&'static str, ProtocolIdAllocationError> {
    let table = allocator_table(conn)?;
    if table == "protocol_id_allocators" {
        diesel::sql_query(create_allocator_table_sql()).execute(conn)?;
    }

    for (peer_type, min_id, max_id) in ALLOCATOR_RANGES {
        seed_allocator_row(conn, table, app_id, peer_type, min_id, max_id)?;
    }
    tracing::debug!(table, app_id, "protocol ID allocator ranges ready");
    Ok(table)
}

/// Selects one of two fixed identifiers and keeps shared connection search paths intact.
fn allocator_table(conn: &mut PgConnection) -> Result<&'static str, ProtocolIdAllocationError> {
    Ok(if crate::protocol::storage::im_schema_installed(conn)? {
        "ab_im.protocol_id_allocators"
    } else {
        "protocol_id_allocators"
    })
}

fn select_allocator_with_conn(
    conn: &mut PgConnection,
    table: &'static str,
    app_id: i64,
    peer_type: &str,
) -> Result<(i64, i64, i64), ProtocolIdAllocationError> {
    let row = diesel::sql_query(select_allocator_sql(table))
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(peer_type)
        .get_result::<AllocatorRow>(conn)?;
    if row.peer_type != peer_type {
        return Err(ProtocolIdAllocationError::Internal(format!(
            "allocator row mismatch: expected {}, got {}",
            peer_type, row.peer_type
        )));
    }
    if row.min_id > row.max_id {
        return Err(ProtocolIdAllocationError::Validation(format!(
            "allocator {} has invalid range [{}..{}]",
            peer_type, row.min_id, row.max_id
        )));
    }
    Ok((row.next_id, row.min_id, row.max_id))
}

fn bump_allocator_with_conn(
    conn: &mut PgConnection,
    table: &'static str,
    app_id: i64,
    peer_type: &str,
    current_next: i64,
    new_next: i64,
) -> Result<usize, ProtocolIdAllocationError> {
    let affected = diesel::sql_query(update_allocator_next_sql(table))
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(peer_type)
        .bind::<BigInt, _>(current_next)
        .bind::<BigInt, _>(new_next)
        .execute(conn)?;

    Ok(affected)
}

fn seed_allocator_row(
    conn: &mut PgConnection,
    table: &'static str,
    app_id: i64,
    peer_type: &str,
    min_id: i64,
    max_id: i64,
) -> Result<(), ProtocolIdAllocationError> {
    diesel::sql_query(insert_allocator_seed_sql(table))
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(peer_type)
        .bind::<BigInt, _>(min_id)
        .bind::<BigInt, _>(min_id)
        .bind::<BigInt, _>(max_id)
        .execute(conn)?;
    Ok(())
}

// ── CREATE TABLE (allocator) ────────────────────────────────────

fn create_allocator_table_sql() -> &'static str {
    "CREATE TABLE IF NOT EXISTS protocol_id_allocators (\
        app_id BIGINT NOT NULL DEFAULT 0,\
        peer_type VARCHAR(32) NOT NULL,\
        next_id BIGINT NOT NULL,\
        min_id BIGINT NOT NULL,\
        max_id BIGINT NOT NULL,\
        updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
        PRIMARY KEY (app_id, peer_type),\
        CONSTRAINT chk_protocol_id_allocator_bounds CHECK (min_id <= next_id AND next_id <= max_id + 1)\
    )"
}

// ── INSERT seed row ─────────────────────────────────────────────

fn insert_allocator_seed_sql(table: &'static str) -> String {
    format!(
        "INSERT INTO {table} (app_id, peer_type, next_id, min_id, max_id, updated_at) \
     VALUES ($1, $2, $3, $4, $5, NOW()) \
     ON CONFLICT (app_id, peer_type) DO NOTHING"
    )
}

// ── SELECT allocator ────────────────────────────────────────────

fn select_allocator_sql(table: &'static str) -> String {
    format!(
        "SELECT peer_type, next_id, min_id, max_id \
     FROM {table} \
     WHERE app_id = $1 AND peer_type = $2"
    )
}

// ── UPDATE allocator next_id (CAS bump) ────────────────────────

fn update_allocator_next_sql(table: &'static str) -> String {
    format!(
        "UPDATE {table} \
     SET next_id = $4, updated_at = NOW() \
     WHERE app_id = $1 AND peer_type = $2 AND next_id = $3"
    )
}
