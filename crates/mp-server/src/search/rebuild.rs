//! Durable requests to rebuild a tenant's search index.

use diesel::{
    sql_query,
    sql_types::{BigInt, Text, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use crate::{
    repository::{diesel_impl::TenantTx, RepositoryError},
    search_index::IndexKind,
};

#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
mod builder;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub use builder::SearchRebuilder;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
mod publication;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
mod state;

#[derive(QueryableByName)]
struct RebuildGeneration {
    #[diesel(sql_type = BigInt)]
    rebuild_generation: i64,
}

/// Requests the next rebuild generation for one tenant and one logical index.
///
/// The transaction creates the state for a tenant with no prior index. An existing
/// index keeps its delivery watermark and last success timestamp.
pub fn request_rebuild(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    index: IndexKind,
) -> Result<i64, RepositoryError> {
    let result = TenantTx::run(conn, tenant_id, |db| {
        let row = sql_query(
            "INSERT INTO mp_search.index_state AS state (tenant_id, \"index\", rebuild_generation)
             SELECT id, $2, 1 FROM public.tenants WHERE id = $1
             ON CONFLICT (tenant_id, \"index\") DO UPDATE
             SET rebuild_generation = state.rebuild_generation + 1
             RETURNING rebuild_generation",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<Text, _>(index.as_str())
        .get_result::<RebuildGeneration>(db)?;
        Ok(row.rebuild_generation)
    });
    tracing::debug!(
        %tenant_id,
        index = index.as_str(),
        generation = result.as_ref().ok(),
        "requested search rebuild generation"
    );
    result
}
