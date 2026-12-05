//! PostgreSQL reads for tenant-scoped search projection batches.

use diesel::pg::{Pg, PgConnection};
use diesel::sql_types::{Array, BigInt, Bool, Integer, Jsonb, Nullable, Text, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use serde_json::Value;
use uuid::Uuid;

use super::document::{MiniAppRow, MiniAppTranslationRow, OrgRow, VersionRow};
use crate::{repository::RepositoryError, search_index::IndexKind};

/// A document key scoped by its owning tenant.
#[derive(Clone, Copy)]
pub struct ProjectionKey {
    pub tenant_id: Uuid,
    pub doc_id: Uuid,
}

/// A source key and its latest committed projection intent.
#[derive(QueryableByName)]
pub struct RebuildSourceKey {
    #[diesel(sql_type = SqlUuid)]
    pub doc_id: Uuid,
    #[diesel(sql_type = BigInt)]
    pub generation: i64,
    #[diesel(sql_type = Bool)]
    pub deleted: bool,
}

/// Lists the next tenant-scoped page of source keys for rebuild.
pub fn rebuild_keys(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    kind: IndexKind,
    after: Option<Uuid>,
    limit: i32,
) -> Result<Vec<RebuildSourceKey>, RepositoryError> {
    let rows = sql_query(
        "WITH keys AS MATERIALIZED (
            SELECT doc_id FROM mp_search.scan_rebuild_keys($1, $2, $3, $4)
         ), history AS (
            SELECT CASE WHEN pg_input_is_valid(doc_id, 'uuid') THEN doc_id::uuid END AS doc_id,
                   generation, op = 'delete' AS deleted
            FROM mp_search.search_outbox
            WHERE tenant_id = $1 AND index = $2 AND generation >= 0
         ), newest AS (
            SELECT DISTINCT ON (h.doc_id) h.doc_id, h.generation, h.deleted
            FROM history h JOIN keys k USING (doc_id)
            ORDER BY h.doc_id, h.generation DESC, h.deleted DESC
         )
         SELECT k.doc_id, COALESCE(n.generation, 0) AS generation,
                COALESCE(n.deleted, false) AS deleted
         FROM keys k LEFT JOIN newest n USING (doc_id)
         ORDER BY k.doc_id",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Text, _>(kind.as_str())
    .bind::<Nullable<SqlUuid>, _>(after)
    .bind::<Integer, _>(limit)
    .load::<RebuildSourceKey>(conn)?;
    tracing::debug!(
        %tenant_id,
        index = kind.as_str(),
        limit,
        returned = rows.len(),
        "scanned search rebuild source keys"
    );
    Ok(rows)
}

/// A mini-app and its translation rows returned in the same database snapshot.
pub struct MiniAppSource {
    pub row: MiniAppRow,
    pub translations: Vec<MiniAppTranslationRow>,
}

#[derive(QueryableByName)]
struct MiniAppRecord {
    #[diesel(embed)]
    miniapp: MiniAppRow,
    #[diesel(sql_type = Jsonb)]
    translations: Value,
}

/// Reads the requested mini-apps through the worker-only database routine.
pub fn miniapps(
    conn: &mut PgConnection,
    keys: &[ProjectionKey],
) -> Result<Vec<MiniAppSource>, RepositoryError> {
    read_rows::<MiniAppRecord>(conn, keys, "SELECT * FROM mp_search.read_miniapps($1, $2)")?
        .into_iter()
        .map(|record| {
            let translations = serde_json::from_value(record.translations).map_err(|_| {
                RepositoryError::Serialization("invalid search projection translations".into())
            })?;
            Ok(MiniAppSource {
                row: record.miniapp,
                translations,
            })
        })
        .collect()
}

/// Reads the requested versions and their parent-app state.
pub fn versions(
    conn: &mut PgConnection,
    keys: &[ProjectionKey],
) -> Result<Vec<VersionRow>, RepositoryError> {
    read_rows(
        conn,
        keys,
        "SELECT * FROM mp_search.read_versions_with_scope($1, $2)",
    )
}

/// Reads the requested organizations with their public projection fields.
pub fn orgs(
    conn: &mut PgConnection,
    keys: &[ProjectionKey],
) -> Result<Vec<OrgRow>, RepositoryError> {
    read_rows(conn, keys, "SELECT * FROM mp_search.read_orgs($1, $2)")
}

/// Binds aligned tenant and document arrays and decodes only the selected projection columns.
fn read_rows<Row: QueryableByName<Pg> + 'static>(
    conn: &mut PgConnection,
    keys: &[ProjectionKey],
    query: &'static str,
) -> Result<Vec<Row>, RepositoryError> {
    let (tenant_ids, doc_ids): (Vec<_>, Vec<_>) =
        keys.iter().map(|key| (key.tenant_id, key.doc_id)).unzip();
    let rows = sql_query(query)
        .bind::<Array<SqlUuid>, _>(tenant_ids)
        .bind::<Array<SqlUuid>, _>(doc_ids)
        .load(conn)?;
    tracing::debug!(
        requested = keys.len(),
        returned = rows.len(),
        "loaded search projection rows"
    );
    Ok(rows)
}
