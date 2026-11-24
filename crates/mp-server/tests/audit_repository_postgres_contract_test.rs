//! CT-20: PostgreSQL enforces append-only audit writes and tenant-scoped reads.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{connection::SimpleConnection, prelude::*, sql_query, sql_types::BigInt};

const TENANT_A: &str = "ad170000-0000-0000-0000-000000000001";
const TENANT_B: &str = "ad170000-0000-0000-0000-000000000002";

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Select the tenant context on the same session as the application role.
fn select_tenant(conn: &mut PgConnection, tenant: &str) {
    sql_query("SELECT set_config('ab.tenant_id', $1, false)")
        .bind::<diesel::sql_types::Text, _>(tenant)
        .execute(conn)
        .unwrap();
}

/// Count rows as the current role, including its actual RLS policy.
fn count_rows(conn: &mut PgConnection) -> i64 {
    sql_query("SELECT count(*) AS n FROM mp_audit.audit_log")
        .get_result::<Count>(conn)
        .unwrap()
        .n
}

/// An ordinary application session can append, read its own rows, and cannot mutate them.
#[test]
fn application_audit_access_is_tenant_scoped_and_append_only() {
    let pool = pg_test_db::fresh_pool("audit_repository", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute("SET ROLE mp_audit_app").unwrap();
    for tenant in [TENANT_A, TENANT_B] {
        select_tenant(&mut conn, tenant);
        sql_query(
            "INSERT INTO mp_audit.audit_log (tenant_id, surface, actor_kind, actor_id, action, resource_ref)
             VALUES ($1::uuid, 'console', 'user', '1', 'test.append', 'audit:1')",
        )
        .bind::<diesel::sql_types::Text, _>(tenant)
        .execute(&mut conn)
        .unwrap();
    }
    assert_eq!(count_rows(&mut conn), 1);
    select_tenant(&mut conn, TENANT_A);
    assert_eq!(count_rows(&mut conn), 1);
    for statement in [
        "UPDATE mp_audit.audit_log SET action = 'test.mutate'",
        "DELETE FROM mp_audit.audit_log",
    ] {
        let error = conn.batch_execute(statement).unwrap_err();
        assert!(error.to_string().contains("permission denied"), "{error}");
    }
    select_tenant(&mut conn, "");
    assert_eq!(count_rows(&mut conn), 0);
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(count_rows(&mut conn), 2);
}

/// New partitions inherit the parent access boundary before the next migrations run.
#[test]
fn audit_app_has_no_direct_access_to_managed_partitions() {
    let pool = pg_test_db::fresh_pool("audit_partition_grants", 1);
    let mut conn = pool.get().unwrap();

    // Simulate an upgrade from installations that granted these table defaults.
    conn.batch_execute(
        "ALTER DEFAULT PRIVILEGES IN SCHEMA mp_audit
             GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO mp_audit_app;
         ALTER DEFAULT PRIVILEGES IN SCHEMA mp_audit
             GRANT SELECT ON TABLES TO mp_audit_readonly, mp_ops_readonly;",
    )
    .unwrap();
    conn.batch_execute(include_str!("../../../db/roles.sql"))
        .unwrap();
    conn.batch_execute(
        "SET ROLE mp_platform_worker;
         SELECT mp_platform.ensure_managed_partition(
            'mp_audit.audit_log', (CURRENT_DATE + INTERVAL '1 year')::date, 'monthly'
         );
         RESET ROLE;",
    )
    .unwrap();

    let bypassable: Count = sql_query(
        "SELECT count(*) AS n
         FROM pg_partition_tree('mp_audit.audit_log')
         WHERE isleaf AND (
             has_table_privilege('mp_audit_app', relid, 'SELECT, INSERT, UPDATE, DELETE')
             OR has_table_privilege('mp_audit_readonly', relid, 'SELECT')
             OR has_table_privilege('mp_ops_readonly', relid, 'SELECT')
         )",
    )
    .get_result(&mut conn)
    .unwrap();
    assert_eq!(
        bypassable.n, 0,
        "app access must go through the parent RLS boundary"
    );
}
