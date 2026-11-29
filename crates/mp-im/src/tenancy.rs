//! Tenant-scoped PostgreSQL transactions for protocol applications.

use diesel::connection::{Connection, SimpleConnection};
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use diesel::RunQueryDsl;
use uuid::Uuid;

#[derive(diesel::QueryableByName)]
struct TenantRow {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    tenant_id: Option<Uuid>,
}

/// Enters the IM worker role for a previously opened PostgreSQL transaction.
pub fn enter_im_worker_role(conn: &mut PgConnection) -> Result<(), diesel::result::Error> {
    conn.batch_execute("SET LOCAL ROLE ab_im_worker")?;
    tracing::debug!(target: "repository.tenant_tx", role = "ab_im_worker", "worker role entered");
    Ok(())
}

/// Resolves a protocol application through the database's tenant binding.
pub fn resolve_app_tenant(
    conn: &mut PgConnection,
    app_id: i64,
) -> Result<Option<Uuid>, diesel::result::Error> {
    let row = diesel::sql_query("SELECT ab_im.app_tenant_id($1) AS tenant_id")
        .bind::<BigInt, _>(app_id)
        .get_result::<TenantRow>(conn)?;
    tracing::debug!(target: "repository.tenant_tx", app_id, resolved = row.tenant_id.is_some(), "resolve app tenant");
    Ok(row.tenant_id)
}

/// Pins the bound tenant for a transaction and rejects an unbound app before calling `operation`.
///
/// The caller supplies the domain error for an unbound app. Database and operation errors
/// retain their normal conversion and rollback behavior.
pub fn run_for_app<T, E>(
    conn: &mut PgConnection,
    app_id: i64,
    unbound: impl FnOnce(i64) -> E,
    operation: impl FnOnce(&mut PgConnection, Uuid) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<diesel::result::Error>,
{
    let tenant_id = resolve_app_tenant(conn, app_id)?.ok_or_else(|| unbound(app_id))?;
    run_for_tenant(conn, tenant_id, |conn| operation(conn, tenant_id))
}

/// Pins an already authenticated tenant for one PostgreSQL transaction.
pub fn run_for_tenant<T, E>(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<diesel::result::Error>,
{
    tracing::debug!(target: "repository.tenant_tx", %tenant_id, "tenant transaction: begin");
    let result = conn.transaction::<T, E, _>(|conn| {
        diesel::sql_query("SELECT set_config($1, $2, true) AS value")
            .bind::<Text, _>("ab.tenant_id")
            .bind::<Text, _>(tenant_id.to_string())
            .execute(conn)?;
        operation(conn)
    });
    tracing::debug!(target: "repository.tenant_tx", %tenant_id, ok = result.is_ok(), "tenant transaction: end");
    result
}
