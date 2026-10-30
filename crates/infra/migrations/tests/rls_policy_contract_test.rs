//! f2 task 6.10: rls.sql classes A / B / C, one table each, plus fail-closed behaviour and idempotency.
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrations --test rls_policy_contract_test -- --ignored --test-threads=1

mod common;

use common::*;
use diesel::connection::SimpleConnection;
use mp_migrations::runner;

const T_A: &str = "11111111-1111-1111-1111-111111111111";
const T_B: &str = "22222222-2222-2222-2222-222222222222";

fn count_as(role: &str, tenant: Option<&str>, table: &str) -> i64 {
    #[derive(diesel::QueryableByName)]
    struct N {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        n: i64,
    }
    use diesel::RunQueryDsl;
    let mut c = runner::connect(&super_url()).expect("connect");
    let set = tenant.map_or(String::new(), |t| {
        format!("SELECT set_config('ab.tenant_id', '{t}', true);")
    });
    c.batch_execute(&format!("BEGIN; SET LOCAL ROLE {role}; {set}"))
        .expect("begin");
    let n: Vec<N> = diesel::sql_query(format!("SELECT count(*) AS n FROM {table}"))
        .load(&mut c)
        .expect("count");
    c.batch_execute("ROLLBACK").expect("rollback");
    n[0].n
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn rls_policy_contract_test() {
    fresh_up();
    // class A: tenant_id NOT NULL; class B: parent EXISTS; class C: exempt (no policy)
    assert_all(&[
        &policy("mp_saas.tenant_domain", "p_tenant_isolation"),
        &policy("mp_saas.tenant_domain", "p_worker_all"),
        &policy("mp_saas.tenant_domain", "p_ops_read"),
        &policy("mp_developer.developer_member", "p_tenant_isolation"),
        &policy("mp_developer.developer_member", "p_worker_all"),
        &policy("public.tenants", "p_shared_read"),
        &policy("mp_auth.access_token", "p_tenant_isolation"),
        "(SELECT count(*) FROM pg_inherits i JOIN pg_policy p ON p.polrelid = i.inhrelid WHERE i.inhparent = 'mp_auth.access_token'::regclass AND p.polname = 'p_tenant_isolation') = 8",
        "NOT (SELECT relrowsecurity FROM pg_class WHERE oid = 'mp_platform.platform_settings'::regclass)",
        "NOT EXISTS (SELECT 1 FROM pg_policy WHERE polrelid = 'mp_platform.platform_settings'::regclass)",
        "NOT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relforcerowsecurity AND n.nspname LIKE 'mp\\_%')",
    ]);

    exec(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{T_A}', 'a', 'a.example'), ('{T_B}', 'b', 'b.example');
         INSERT INTO public.users (id, tenant_id, username, email, password_hash) VALUES (1, '{T_A}', 'u', 'u@a', 'x');
         INSERT INTO mp_saas.tenant_domain (tenant_id, kind, domain, verify_token) VALUES ('{T_A}', 'console', 'c.a.example', 't');
         INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id) VALUES ('33333333-3333-3333-3333-333333333333', '{T_A}', 'mp_org_1', 'o', 1);
         INSERT INTO mp_developer.developer_member (org_id, user_id, role) VALUES ('33333333-3333-3333-3333-333333333333', 1, 'owner');"
    ));
    for (table, role) in [
        ("mp_saas.tenant_domain", "mp_saas_app"),
        ("mp_developer.developer_member", "mp_developer_app"),
    ] {
        assert_eq!(
            count_as(role, None, table),
            0,
            "{table}: unset tenant sees nothing"
        );
        assert_eq!(
            count_as(role, Some(T_B), table),
            0,
            "{table}: tenant B sees nothing of A"
        );
        assert_eq!(
            count_as(role, Some(T_A), table),
            1,
            "{table}: tenant A sees its row"
        );
        assert_eq!(
            count_as("mp_ops_readonly", None, table),
            1,
            "{table}: ops reads across tenants"
        );
    }
    assert_eq!(
        count_as("mp_saas_worker", None, "mp_saas.tenant_domain"),
        1,
        "worker reads all tenants"
    );
    assert_eq!(
        count_as("mp_saas_app", Some(T_A), "public.tenants"),
        1,
        "tenants: own row only"
    );
    assert_eq!(
        count_as(
            "mp_saas_app",
            Some("00000000-0000-0000-0000-000000000000"),
            "public.tenants"
        ),
        2,
        "tenants: system tenant reads all"
    );
    let err = rejected(&format!(
        "SET LOCAL ROLE mp_saas_app; INSERT INTO mp_saas.tenant_domain (tenant_id, kind, domain, verify_token) VALUES ('{T_A}', 'console', 'x.example', 't')"
    ));
    assert!(
        err.contains("row-level security"),
        "unset tenant: write rejected: {err}"
    );

    // idempotent: a second roles.sql + rls.sql run changes no policy
    let snapshot = || {
        #[derive(diesel::QueryableByName)]
        struct P {
            #[diesel(sql_type = diesel::sql_types::Text)]
            p: String,
        }
        use diesel::RunQueryDsl;
        let mut c = runner::connect(&super_url()).expect("connect");
        let rows: Vec<P> = diesel::sql_query(
            "SELECT string_agg(concat_ws('|', schemaname, tablename, policyname, roles::text, cmd, qual, with_check), E'\\n' ORDER BY schemaname, tablename, policyname) AS p FROM pg_policies",
        )
        .load(&mut c)
        .expect("policies");
        rows[0].p.clone()
    };
    let before = snapshot();
    let mut m = as_migrator();
    runner::apply_roles_and_rls(&mut m).expect("second run");
    assert_eq!(before, snapshot());
}
