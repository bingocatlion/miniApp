//! Tenant-scoped reads shared by the PostgreSQL Updates adapters.

use diesel::pg::PgConnection;
use diesel::result::{Error, QueryResult};
use diesel::sql_types::{Bool, Nullable, Text, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use uuid::Uuid;

use crate::tenancy;

#[derive(QueryableByName)]
struct JournalScope {
    #[diesel(sql_type = Bool)]
    migrated: bool,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    tenant_id: Option<Uuid>,
}

/// Pins the journal's application tenant for a migrated-table read.
///
/// Legacy standalone tables use the caller's existing connection scope.
pub(super) fn read_for_app<T>(
    conn: &mut PgConnection,
    table: &str,
    app_id: i64,
    read: impl FnOnce(&mut PgConnection) -> QueryResult<T>,
) -> QueryResult<T> {
    let scope: JournalScope = sql_query(
        "SELECT migrated,
                CASE WHEN migrated THEN NULLIF(current_setting('ab.tenant_id', true), '')::uuid
                END AS tenant_id
         FROM (
             SELECT COALESCE(to_regclass($1) = to_regclass('ab_im.' || $1), false) AS migrated
         ) AS journal",
    )
    .bind::<Text, _>(table)
    .get_result(conn)?;
    if !scope.migrated {
        return read(conn);
    }

    let tenant_id = tenancy::resolve_app_tenant(conn, app_id)?.ok_or(Error::NotFound)?;
    if scope.tenant_id.is_some_and(|pinned| pinned != tenant_id) {
        return Err(Error::NotFound);
    }
    tenancy::run_for_tenant(conn, tenant_id, read)
}
