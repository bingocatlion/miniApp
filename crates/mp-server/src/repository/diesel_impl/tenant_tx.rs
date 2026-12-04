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

use diesel::connection::{Connection, SimpleConnection};
use diesel::pg::PgConnection;
use diesel::sql_types::{Nullable, Text};
use diesel::RunQueryDsl;
use uuid::Uuid;

use crate::repository::RepositoryError;

/// Name of the transaction-local PostgreSQL setting read by the RLS policies (`rls.sql`).
pub const TENANT_SETTING: &str = "ab.tenant_id";

/// Tenant of system transactions (`TenantTx::run_system`).
pub const SYSTEM_TENANT: Uuid = Uuid::nil();

/// Tables a system transaction may write (`services/mp-server.md` §7, `db/schema.md` §12).
pub const SYSTEM_WRITE_WHITELIST: &[&str] = &[
    "public.tenants",
    "mp_saas.tenant_plan",
    "mp_audit.approval",
    "mp_audit.audit_log",
];

/// Domains of the `mp_<d>_worker` roles (`db/roles.sql`).
pub const WORKER_DOMAINS: &[&str] = &[
    "platform",
    "saas",
    "identity",
    "developer",
    "miniapp",
    "review",
    "release",
    "dist",
    "auth",
    "search",
    "analytics",
    "audit",
    "notify",
    "file",
];

/// Role a system transaction runs as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemScope {
    /// `mp_ops_readonly`: cross-tenant reads for operators.
    OpsReadonly,
    /// `mp_identity_app`: exact legacy identity resolution through restricted SQL functions.
    IdentityLookup,
    /// `mp_<domain>_worker`: background jobs of one domain (RLS `p_worker_all`).
    Worker(&'static str),
}

impl SystemScope {
    /// PostgreSQL role name; unknown worker domains are rejected (the name is interpolated into `SET ROLE`).
    pub fn role(self) -> Result<String, RepositoryError> {
        match self {
            SystemScope::OpsReadonly => Ok("mp_ops_readonly".to_string()),
            SystemScope::IdentityLookup => Ok("mp_identity_app".to_string()),
            #[cfg(feature = "im")]
            SystemScope::Worker("ab_im") => Ok("ab_im_worker".to_string()),
            SystemScope::Worker(d) if WORKER_DOMAINS.contains(&d) => Ok(format!("mp_{d}_worker")),
            SystemScope::Worker(d) => Err(RepositoryError::Configuration(format!(
                "unknown worker domain {d:?}"
            ))),
        }
    }
}

#[derive(diesel::QueryableByName)]
struct SettingRow {
    #[diesel(sql_type = Nullable<Text>)]
    value: Option<String>,
}

/// Tenant-scoped transaction runner (stateless; all methods take the connection explicitly).
pub struct TenantTx;

impl TenantTx {
    /// Runs a tenant transaction with an outbox writing capability bound to the same connection.
    pub fn run_outbox<T, F>(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        f: F,
    ) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut crate::outbox::TenantTxConn<'_>) -> Result<T, RepositoryError>,
    {
        tracing::debug!(target: "repository.tenant_tx", %tenant_id, "tenant outbox transaction: begin");
        let result = conn.transaction::<T, RepositoryError, _>(|c| {
            diesel::sql_query("SELECT set_config($1, $2, true) AS value")
                .bind::<Text, _>(TENANT_SETTING)
                .bind::<Text, _>(tenant_id.to_string())
                .load::<SettingRow>(c)?;
            let mut tx = crate::outbox::TenantTxConn::new(c, tenant_id);
            f(&mut tx)
        });
        tracing::debug!(target: "repository.tenant_tx", %tenant_id, ok = result.is_ok(), "tenant outbox transaction: end");
        result
    }

    /// Runs `f` in one transaction whose first statement pins `ab.tenant_id` to `tenant_id`.
    ///
    /// The setting is transaction-local (`set_config(..., true)`), so it is discarded on commit and on rollback.
    /// Errors of `f` roll the transaction back and are returned unchanged.
    pub fn run<T, F>(conn: &mut PgConnection, tenant_id: Uuid, f: F) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    {
        Self::run_with(conn, tenant_id, f)
    }

    /// [`TenantTx::run`] with the caller's error type, so a caller can roll back with an outcome that is not a
    /// [`RepositoryError`] (the idempotent write rolls back on a key conflict, `idempotency::tx`).
    pub fn run_with<T, E, F>(conn: &mut PgConnection, tenant_id: Uuid, f: F) -> Result<T, E>
    where
        E: From<diesel::result::Error>,
        F: FnOnce(&mut PgConnection) -> Result<T, E>,
    {
        tracing::debug!(target: "repository.tenant_tx", %tenant_id, "tenant transaction: begin");
        let result = conn.transaction::<T, E, _>(|c| {
            diesel::sql_query("SELECT set_config($1, $2, true) AS value")
                .bind::<Text, _>(TENANT_SETTING)
                .bind::<Text, _>(tenant_id.to_string())
                .load::<SettingRow>(c)?;
            f(c)
        });
        tracing::debug!(target: "repository.tenant_tx", %tenant_id, ok = result.is_ok(), "tenant transaction: end");
        result
    }

    /// Runs related writes in a second tenant scope on the same transaction and restores
    /// the caller's bound scope before committing the savepoint.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn in_nested_scope<T, F>(
        conn: &mut PgConnection,
        original: Uuid,
        tenant: Uuid,
        f: F,
    ) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    {
        Self::run(conn, tenant, |conn| {
            let value = f(conn)?;
            diesel::sql_query("SELECT set_config($1, $2, true) AS value")
                .bind::<Text, _>(TENANT_SETTING)
                .bind::<Text, _>(original.to_string())
                .load::<SettingRow>(conn)?;
            Ok(value)
        })
    }

    /// Switches the current transaction to `mp_<domain>_worker` without setting a tenant: the worker RLS policy
    /// `p_worker_all` then covers every tenant (`tenant-isolation` spec「worker 跨租户清理」). This is not system
    /// mode — the system write whitelist does not apply; workers write their own domain's tables. Must run inside a
    /// transaction (`SET LOCAL`); the worker framework calls it after the lease fence (`worker::WorkerCtx::tx`).
    pub fn enter_worker_role(
        conn: &mut PgConnection,
        domain: &'static str,
    ) -> Result<(), RepositoryError> {
        #[cfg(feature = "im")]
        if domain == "ab_im" {
            return Ok(mp_im::tenancy::enter_im_worker_role(conn)?);
        }
        let role = SystemScope::Worker(domain).role()?;
        conn.batch_execute(&format!("SET LOCAL ROLE {role}"))?;
        tracing::debug!(target: "repository.tenant_tx", %role, "worker role entered");
        Ok(())
    }

    /// Runs `f` as a system transaction: `ab.tenant_id` = [`SYSTEM_TENANT`], `SET LOCAL ROLE` from `scope`.
    ///
    /// Writes are limited to [`SYSTEM_WRITE_WHITELIST`]. With feature `tenant-audit` (tests, staging) every
    /// statement is captured and a write to any other table rolls the transaction back with
    /// [`RepositoryError::Validation`]; production relies on the service layer exposing only whitelisted writers.
    pub fn run_system<T, F>(
        conn: &mut PgConnection,
        scope: SystemScope,
        f: F,
    ) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    {
        let role = scope.role()?;
        tracing::debug!(target: "repository.tenant_tx", %role, "system transaction: begin");
        let result = conn.transaction::<T, RepositoryError, _>(|c| {
            if matches!(scope, SystemScope::IdentityLookup) {
                c.batch_execute("SET TRANSACTION READ ONLY")?;
            }
            diesel::sql_query("SELECT set_config($1, $2, true) AS value")
                .bind::<Text, _>(TENANT_SETTING)
                .bind::<Text, _>(SYSTEM_TENANT.to_string())
                .load::<SettingRow>(c)?;
            c.batch_execute(&format!("SET LOCAL ROLE {role}"))?;
            #[cfg(feature = "tenant-audit")]
            {
                let capture = super::sql_audit::SqlCapture::install(c);
                let out = f(c);
                let statements = capture.finish(c);
                let out = out?;
                if let Some((target, stmt)) =
                    super::sql_audit::first_write_outside(&statements, SYSTEM_WRITE_WHITELIST)
                {
                    tracing::error!(target: "repository.tenant_tx", %target, %stmt, "system write outside whitelist");
                    return Err(RepositoryError::Validation(format!(
                        "system transaction may not write {target}"
                    )));
                }
                Ok(out)
            }
            #[cfg(not(feature = "tenant-audit"))]
            f(c)
        });
        tracing::debug!(target: "repository.tenant_tx", %role, ok = result.is_ok(), "system transaction: end");
        result
    }

    /// Resolves the tenant bound to `app_id` and runs `f` in that tenant's transaction.
    ///
    /// Fails with [`RepositoryError::Validation`] when the `app_id` has no `tenant_app_id_mappings` row: IM data is
    /// never written without a tenant (fail closed, ADR-0005).
    #[cfg(feature = "im")]
    pub fn run_for_app<T, F>(
        conn: &mut PgConnection,
        app_id: i64,
        f: F,
    ) -> Result<T, RepositoryError>
    where
        F: FnOnce(&mut PgConnection, Uuid) -> Result<T, RepositoryError>,
    {
        mp_im::tenancy::run_for_app(
            conn,
            app_id,
            |app_id| {
                RepositoryError::Validation(format!("app_id {app_id} is not bound to a tenant"))
            },
            f,
        )
    }
}

/// Tenant bound to a protocol `app_id` (`ab_im.app_tenant_id`), or `None` when the app is not registered.
#[cfg(feature = "im")]
pub fn resolve_app_tenant(
    conn: &mut PgConnection,
    app_id: i64,
) -> Result<Option<Uuid>, RepositoryError> {
    Ok(mp_im::tenancy::resolve_app_tenant(conn, app_id)?)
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
