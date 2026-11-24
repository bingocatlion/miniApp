//! PostgreSQL reads for tenant-scoped search projection batches.

use diesel::pg::{Pg, PgConnection};
use diesel::sql_types::{Array, Jsonb, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use serde_json::Value;
use uuid::Uuid;

use super::document::{MiniAppRow, MiniAppTranslationRow, OrgRow, VersionRow};
use crate::repository::RepositoryError;

/// A document key scoped by its owning tenant.
#[derive(Clone, Copy)]
pub struct ProjectionKey {
    pub tenant_id: Uuid,
    pub doc_id: Uuid,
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
    read_rows(conn, keys, "SELECT * FROM mp_search.read_versions($1, $2)")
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
