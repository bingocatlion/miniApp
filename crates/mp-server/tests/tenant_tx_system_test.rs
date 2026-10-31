//! f2 task 7.3: `TenantTx::run_system` pins the system tenant, switches to the scope role and only commits writes
//! to the whitelist (`tenants`, `tenant_plan`, `approval`, `audit_log`).

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use mp_server::repository::diesel_impl::tenant_tx::{current_tenant, SYSTEM_TENANT};
use mp_server::repository::diesel_impl::{SystemScope, TenantTx};
use mp_server::repository::RepositoryError;

#[derive(QueryableByName)]
struct N {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[derive(QueryableByName)]
struct Who {
    #[diesel(sql_type = Text)]
    role: String,
}

fn count(conn: &mut PgConnection, sql: &str) -> i64 {
    diesel::sql_query(sql).get_result::<N>(conn).unwrap().n
}

fn pool() -> mp_server::db::DbPool {
    pg_test_db::fresh_pool_with_setup("tenant_tx_system", 1, "")
}

#[test]
fn should_reject_system_write_when_table_not_whitelisted() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let err = TenantTx::run_system(&mut conn, SystemScope::Worker("platform"), |c| {
        c.batch_execute(
            "INSERT INTO mp_platform.async_job (tenant_id, kind, params) \
             VALUES ('00000000-0000-0000-0000-000000000000', 'export', '{}')",
        )?;
        Ok(())
    })
    .unwrap_err();
    match err {
        RepositoryError::Validation(msg) => assert!(msg.contains("mp_platform.async_job"), "{msg}"),
        other => panic!("expected Validation, got {other:?}"),
    }
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*)::bigint AS n FROM mp_platform.async_job"
        ),
        0,
        "the write was rolled back"
    );
}

#[test]
fn should_commit_system_write_to_whitelisted_table() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let role = TenantTx::run_system(&mut conn, SystemScope::Worker("audit"), |c| {
        assert_eq!(current_tenant(c)?, Some(SYSTEM_TENANT));
        c.batch_execute(
            "INSERT INTO mp_audit.approval (tenant_id, action, resource_ref, payload, requested_by, expires_at) \
             VALUES ('00000000-0000-0000-0000-000000000000', 'tenant.suspend', 'tenant:1', '{}', 7, now() + interval '1 day')",
        )?;
        Ok(diesel::sql_query("SELECT current_user::text AS role").get_result::<Who>(c)?.role)
    })
    .unwrap();
    assert_eq!(role, "mp_audit_worker");
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*)::bigint AS n FROM mp_audit.approval"
        ),
        1
    );
    assert_eq!(
        current_tenant(&mut conn).unwrap(),
        None,
        "system tenant does not leak"
    );
}

#[test]
fn ops_readonly_cannot_write_at_all() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let err = TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, |c| {
        c.batch_execute(
            "INSERT INTO mp_audit.approval (tenant_id, action, resource_ref, payload, requested_by, expires_at) \
             VALUES ('00000000-0000-0000-0000-000000000000', 'x', 'y', '{}', 1, now())",
        )?;
        Ok(())
    })
    .unwrap_err();
    assert!(err.to_string().contains("permission denied"), "{err}");
}

#[test]
fn unknown_worker_domain_is_rejected_before_any_sql() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let err = TenantTx::run_system(
        &mut conn,
        SystemScope::Worker("x; DROP TABLE users"),
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(err, RepositoryError::Configuration(_)));
}
