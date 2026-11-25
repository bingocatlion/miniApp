//! Durable alias publication receipts and retirement records.

use diesel::{
    sql_query,
    sql_types::{BigInt, Bool, Integer, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use crate::{repository::RepositoryError, search_index::IndexKind};

#[derive(Clone, QueryableByName)]
pub(super) struct Generation {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub index: String,
    #[diesel(sql_type = BigInt)]
    pub generation: i64,
}

impl Generation {
    /// Reads and validates the stored logical index family.
    pub fn kind(&self) -> Result<IndexKind, RepositoryError> {
        IndexKind::from_name(&self.index)
            .ok_or_else(|| RepositoryError::Validation("unsupported search rebuild index".into()))
    }
}

#[derive(QueryableByName)]
pub(super) struct Request {
    #[diesel(embed)]
    pub target: Generation,
    #[diesel(sql_type = Nullable<BigInt>)]
    pub previous: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    pub checkpoint: Option<i64>,
    #[diesel(sql_type = Bool)]
    pub rollback: bool,
}

/// Prioritizes a half-published generation before scheduling a fresh build.
pub(super) fn next_request(conn: &mut PgConnection) -> Result<Option<Request>, RepositoryError> {
    Ok(sql_query(
        "SELECT tenant_id, index, COALESCE(switch_generation, rebuild_generation) AS generation,
                switch_previous AS previous, switch_checkpoint AS checkpoint, switch_rollback AS rollback
         FROM mp_search.index_state
         WHERE index IN ('miniapps', 'versions', 'orgs')
           AND (switch_generation IS NOT NULL OR rebuild_generation > applied_generation)
         ORDER BY (switch_generation IS NOT NULL) DESC, updated_at, tenant_id, index
         LIMIT 1",
    )
    .get_result(conn)
    .optional()?)
}

/// Records a recoverable intent before the external alias is changed.
pub(super) fn save_switch(
    conn: &mut PgConnection,
    target: &Generation,
    previous: i64,
    checkpoint: i64,
) -> Result<(), RepositoryError> {
    require_one(
        sql_query(
            "UPDATE mp_search.index_state
         SET switch_generation = $3, switch_previous = $4, switch_checkpoint = $5
         WHERE tenant_id = $1 AND index = $2 AND switch_generation IS NULL
           AND $3 > applied_generation AND $3 <= rebuild_generation",
        )
        .bind::<SqlUuid, _>(target.tenant_id)
        .bind::<Text, _>(&target.index)
        .bind::<BigInt, _>(target.generation)
        .bind::<BigInt, _>(previous)
        .bind::<BigInt, _>(checkpoint)
        .execute(conn)?,
    )
}

/// Confirms publication and schedules the formerly active physical index for retirement.
pub(super) fn finish(
    conn: &mut PgConnection,
    target: &Generation,
    previous: i64,
    watermark: i64,
    retirement_hours: i32,
) -> Result<(), RepositoryError> {
    require_one(sql_query(
        "UPDATE mp_search.index_state
         SET applied_generation = $3, watermark = GREATEST(watermark, $4), last_ok_at = clock_timestamp(),
             switch_generation = NULL, switch_previous = NULL, switch_checkpoint = NULL,
             last_rebuild_error = NULL
         WHERE tenant_id = $1 AND index = $2 AND switch_generation = $3 AND NOT switch_rollback",
    )
    .bind::<SqlUuid, _>(target.tenant_id)
    .bind::<Text, _>(&target.index)
    .bind::<BigInt, _>(target.generation)
    .bind::<BigInt, _>(watermark)
    .execute(conn)?)?;
    sql_query(
        "INSERT INTO mp_search.retired_index(tenant_id, index, generation, delete_after)
         VALUES ($1, $2, $3, clock_timestamp() + make_interval(hours => $4))
         ON CONFLICT (tenant_id, index, generation) DO UPDATE
         SET delete_after = GREATEST(retired_index.delete_after, EXCLUDED.delete_after)",
    )
    .bind::<SqlUuid, _>(target.tenant_id)
    .bind::<Text, _>(&target.index)
    .bind::<BigInt, _>(previous)
    .bind::<Integer, _>(retirement_hours)
    .execute(conn)?;
    Ok(())
}

/// Persists the rollback decision before sending a compensating alias update.
pub(super) fn start_rollback(
    conn: &mut PgConnection,
    target: &Generation,
) -> Result<(), RepositoryError> {
    require_one(sql_query(
        "UPDATE mp_search.index_state SET switch_rollback = true, last_rebuild_error = 'publication_failed'
         WHERE tenant_id = $1 AND index = $2 AND switch_generation = $3",
    )
    .bind::<SqlUuid, _>(target.tenant_id)
    .bind::<Text, _>(&target.index)
    .bind::<BigInt, _>(target.generation)
    .execute(conn)?)
}

/// Clears a publication intent only after rollback is confirmed.
pub(super) fn rollback(
    conn: &mut PgConnection,
    target: &Generation,
) -> Result<(), RepositoryError> {
    require_one(
        sql_query(
            "UPDATE mp_search.index_state SET switch_generation = NULL, switch_previous = NULL,
                switch_checkpoint = NULL, switch_rollback = false
         WHERE tenant_id = $1 AND index = $2 AND switch_generation = $3 AND switch_rollback",
        )
        .bind::<SqlUuid, _>(target.tenant_id)
        .bind::<Text, _>(&target.index)
        .bind::<BigInt, _>(target.generation)
        .execute(conn)?,
    )
}

/// Saves only a bounded failure reason for operators after a failed attempt.
pub(super) fn record_error(
    conn: &mut PgConnection,
    target: &Generation,
    reason: &str,
) -> Result<(), RepositoryError> {
    sql_query(
        "UPDATE mp_search.index_state SET last_rebuild_error = COALESCE(last_rebuild_error, $3)
         WHERE tenant_id = $1 AND index = $2",
    )
    .bind::<SqlUuid, _>(target.tenant_id)
    .bind::<Text, _>(&target.index)
    .bind::<Text, _>(reason)
    .execute(conn)?;
    Ok(())
}

/// Fetches one due retirement in expiry order.
pub(super) fn next_retirement(
    conn: &mut PgConnection,
) -> Result<Option<Generation>, RepositoryError> {
    Ok(sql_query(
        "SELECT tenant_id, index, generation FROM mp_search.retired_index
         WHERE delete_after <= now() ORDER BY delete_after, tenant_id, index, generation LIMIT 1",
    )
    .get_result(conn)
    .optional()?)
}

/// Clears a retirement record after the engine confirms deletion.
pub(super) fn finish_retirement(
    conn: &mut PgConnection,
    target: &Generation,
) -> Result<(), RepositoryError> {
    require_one(sql_query(
        "DELETE FROM mp_search.retired_index WHERE tenant_id = $1 AND index = $2 AND generation = $3",
    )
    .bind::<SqlUuid, _>(target.tenant_id)
    .bind::<Text, _>(&target.index)
    .bind::<BigInt, _>(target.generation)
    .execute(conn)?)
}

/// Rejects a stale state transition.
fn require_one(rows: usize) -> Result<(), RepositoryError> {
    if rows != 1 {
        return Err(RepositoryError::Validation(
            "search rebuild state changed".into(),
        ));
    }
    Ok(())
}
