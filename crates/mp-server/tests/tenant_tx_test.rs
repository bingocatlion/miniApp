//! f2 task 7.2: `TenantTx::run` pins `ab.tenant_id` for one transaction only; a reused pooled connection carries
//! no tenant, and RLS then shows 0 rows (`tenant-isolation` spec「事务层设置租户会话变量」).

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use mp_server::repository::diesel_impl::tenant_tx::{current_tenant, TenantTx};
use mp_server::repository::RepositoryError;
use uuid::Uuid;

const A: Uuid = Uuid::from_u128(0xA1);
const B: Uuid = Uuid::from_u128(0xB1);

#[derive(QueryableByName)]
struct N {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Rows of `mp_platform.async_job` visible to the application role `mp_platform_app` (RLS applies to it).
fn visible_jobs(conn: &mut PgConnection) -> i64 {
    conn.batch_execute("SET LOCAL ROLE mp_platform_app")
        .expect("switch to the application role");
    diesel::sql_query("SELECT count(*)::bigint AS n FROM mp_platform.async_job")
        .get_result::<N>(conn)
        .expect("count jobs")
        .n
}

fn pool() -> mp_server::db::DbPool {
    // max_size(1): every checkout returns the same physical connection.
    pg_test_db::fresh_pool_with_setup(
        "tenant_tx",
        1,
        &format!(
            "INSERT INTO mp_platform.async_job (tenant_id, kind, params) VALUES \
             ('{A}', 'export', '{{}}'), ('{B}', 'export', '{{}}');"
        ),
    )
}

#[test]
fn should_have_empty_tenant_setting_when_connection_reused_after_commit() {
    let pool = pool();
    {
        let mut conn = pool.get().unwrap();
        let seen = TenantTx::run(&mut conn, A, |c| {
            assert_eq!(current_tenant(c)?, Some(A));
            Ok(visible_jobs(c))
        })
        .unwrap();
        assert_eq!(seen, 1, "tenant A sees only its own job");
    }

    let mut conn = pool.get().unwrap();
    assert_eq!(
        current_tenant(&mut conn).unwrap(),
        None,
        "no tenant after commit"
    );
    let seen = conn
        .transaction::<_, diesel::result::Error, _>(|c| Ok(visible_jobs(c)))
        .unwrap();
    assert_eq!(seen, 0, "without a tenant RLS shows nothing");
}

#[test]
fn rollback_also_discards_the_tenant_setting() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let err = TenantTx::run(&mut conn, B, |_| {
        Err::<(), _>(RepositoryError::Validation("boom".into()))
    })
    .unwrap_err();
    assert!(matches!(err, RepositoryError::Validation(_)));
    assert_eq!(current_tenant(&mut conn).unwrap(), None);
}

#[test]
fn tenant_b_cannot_see_tenant_a_rows() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let seen = TenantTx::run(&mut conn, B, |c| conn_count_for(c, A)).unwrap();
    assert_eq!(seen, 0);
}

fn conn_count_for(c: &mut PgConnection, tenant: Uuid) -> Result<i64, RepositoryError> {
    c.batch_execute("SET LOCAL ROLE mp_platform_app")?;
    Ok(diesel::sql_query(format!(
        "SELECT count(*)::bigint AS n FROM mp_platform.async_job WHERE tenant_id = '{tenant}'"
    ))
    .get_result::<N>(c)?
    .n)
}
