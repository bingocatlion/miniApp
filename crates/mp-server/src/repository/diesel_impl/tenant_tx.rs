//! Tenant-scoped PostgreSQL transactions (`services/mp-server.md` §7, `tenant-isolation` spec「事务层设置租户会话变量」).
//!
//! Every business transaction (mp_* domains and the `ab_im` repositories) runs inside [`TenantTx`]: the first
//! statement of the transaction is
//! `SELECT set_config('ab.tenant_id', $1, true)` (the bindable form of `SET LOCAL ab.tenant_id`), so the RLS
//! policy `p_tenant_isolation` of every table with a NOT NULL `tenant_id` (db/rls.sql) sees the right tenant and the
//! setting disappears when the transaction ends (pooled connections never keep a tenant).
//!
//! IM repositories are keyed by the protocol `app_id`. Each `app_id` is bound to exactly one tenant by
//! `ab_im.tenant_app_id_mappings` (decision D2, `detailed-design/db/im-alignment.md`), so the repository-level
//! tenant predicate is the `app_id` predicate every upstream query already carries, and the transaction tenant is
//! resolved from the same `app_id` through the `SECURITY DEFINER` function `ab_im.app_tenant_id(bigint)`.
//! Writers that omit `tenant_id` get it from the trigger `ab_im.derive_tenant_id()`, which also rejects a row
//! whose tenant contradicts the app binding or the transaction tenant.

use diesel::connection::Connection;
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use diesel::RunQueryDsl;
use uuid::Uuid;

use crate::repository::RepositoryError;

/// Name of the transaction-local PostgreSQL setting read by the RLS policies (`rls.sql`).
pub const TENANT_SETTING: &str = "ab.tenant_id";

#[derive(diesel::QueryableByName)]
struct TenantRow {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    tenant_id: Option<Uuid>,
}

#[derive(diesel::QueryableByName)]
struct SettingRow {
    #[diesel(sql_type = Nullable<Text>)]
    value: Option<String>,
}

/// Tenant-scoped transaction runner (stateless; all methods take the connection explicitly).
pub struct TenantTx;

impl TenantTx {
    /// Runs `f` in one transaction whose first statement pins `ab.tenant_id` to `tenant_id`.
    ///
    /// The setting is transaction-local (`set_config(..., true)`), so it is discarded on commit and on rollback.
    /// Errors of `f` roll the transaction back and are returned unchanged.
    pub fn run<T, F>(conn: &mut PgConnection, tenant_id: Uuid, f: F) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    {
        tracing::debug!(target: "repository.tenant_tx", %tenant_id, "tenant transaction: begin");
        let result = conn.transaction::<T, RepositoryError, _>(|c| {
            diesel::sql_query("SELECT set_config($1, $2, true) AS value")
                .bind::<Text, _>(TENANT_SETTING)
                .bind::<Text, _>(tenant_id.to_string())
                .load::<SettingRow>(c)?;
            f(c)
        });
        tracing::debug!(target: "repository.tenant_tx", %tenant_id, ok = result.is_ok(), "tenant transaction: end");
        result
    }

    /// Resolves the tenant bound to `app_id` and runs `f` in that tenant's transaction.
    ///
    /// Fails with [`RepositoryError::Validation`] when the `app_id` has no `tenant_app_id_mappings` row: IM data is
    /// never written without a tenant (fail closed, ADR-0005).
    pub fn run_for_app<T, F>(
        conn: &mut PgConnection,
        app_id: i64,
        f: F,
    ) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut PgConnection, Uuid) -> Result<T, RepositoryError>,
    {
        let tenant_id = resolve_app_tenant(conn, app_id)?.ok_or_else(|| {
            RepositoryError::Validation(format!("app_id {app_id} is not bound to a tenant"))
        })?;
        Self::run(conn, tenant_id, |c| f(c, tenant_id))
    }
}

/// Tenant bound to a protocol `app_id` (`ab_im.app_tenant_id`), or `None` when the app is not registered.
pub fn resolve_app_tenant(
    conn: &mut PgConnection,
    app_id: i64,
) -> Result<Option<Uuid>, RepositoryError> {
    let rows = diesel::sql_query("SELECT ab_im.app_tenant_id($1) AS tenant_id")
        .bind::<BigInt, _>(app_id)
        .load::<TenantRow>(conn)?;
    let tenant = rows.into_iter().next().and_then(|row| row.tenant_id);
    tracing::debug!(target: "repository.tenant_tx", app_id, resolved = tenant.is_some(), "resolve app tenant");
    Ok(tenant)
}

/// Current transaction tenant (`current_setting('ab.tenant_id', true)`), `None` when unset or empty.
pub fn current_tenant(conn: &mut PgConnection) -> Result<Option<Uuid>, RepositoryError> {
    let rows = diesel::sql_query("SELECT nullif(current_setting($1, true), '') AS value")
        .bind::<Text, _>(TENANT_SETTING)
        .load::<SettingRow>(conn)?;
    match rows.into_iter().next().and_then(|row| row.value) {
        Some(raw) => Uuid::parse_str(&raw)
            .map(Some)
            .map_err(|e| RepositoryError::Internal(format!("invalid {TENANT_SETTING}: {e}"))),
        None => Ok(None),
    }
}
