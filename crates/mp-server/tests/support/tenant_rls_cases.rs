//! `tenant_rls_shared_cases!` (f2 task 7.5, `tenant-isolation` spec「RLS 失败关闭」): the three RLS cases every
//! tenant table must pass, run as the table's application role so policies apply (the test connection is a
//! superuser, which bypasses RLS):
//!
//! 1. no `ab.tenant_id` set → reading the table returns 0 rows;
//! 2. no `ab.tenant_id` set → writing a row is rejected;
//! 3. tenant B set → tenant A's rows are invisible (and tenant A sees them).
//!
//! Requires `mod pg_test_db;` in the including test crate. Usage:
//!
//! ```ignore
//! tenant_rls_shared_cases! {
//!     users_rls,
//!     table: "public.users",
//!     role: "mp_identity_app",
//!     key: "tenant_id",
//!     seed: |t: uuid::Uuid, n: i64| format!("INSERT INTO public.users ... VALUES ({n}, '{t}', ...)"),
//! }
//! ```
//! `seed(tenant, n)` returns SQL inserting one row owned by `tenant`; `n` makes keys unique. An optional
//! `prereq: |t, n| …` returns rows the seed depends on (e.g. the uploader of a file), written during setup.

#[allow(unused_macros)]
macro_rules! tenant_rls_shared_cases {
    ($name:ident, table: $table:expr, role: $role:expr, key: $key:expr, seed: $seed:expr $(,)?) => {
        tenant_rls_shared_cases!($name, table: $table, role: $role, key: $key, seed: $seed,
            prereq: |_t: uuid::Uuid, _n: i64| String::new());
    };
    ($name:ident, table: $table:expr, role: $role:expr, key: $key:expr, seed: $seed:expr,
     prereq: $prereq:expr $(,)?) => {
        mod $name {
            use super::pg_test_db;
            use diesel::connection::SimpleConnection;
            use diesel::prelude::*;

            pub const TENANT_A: uuid::Uuid = uuid::Uuid::from_u128(0x7e5_a);
            pub const TENANT_B: uuid::Uuid = uuid::Uuid::from_u128(0x7e5_b);

            #[derive(diesel::QueryableByName)]
            struct N {
                #[diesel(sql_type = diesel::sql_types::BigInt)]
                n: i64,
            }

            fn seed(tenant: uuid::Uuid, n: i64) -> String {
                let f: fn(uuid::Uuid, i64) -> String = $seed;
                f(tenant, n)
            }

            /// Rows the seed row depends on (written by the superuser during setup).
            fn prereq(tenant: uuid::Uuid, n: i64) -> String {
                let f: fn(uuid::Uuid, i64) -> String = $prereq;
                f(tenant, n)
            }

            /// Throwaway database with tenants A and B and one row of `$table` for tenant A.
            fn pool() -> mp_server::db::DbPool {
                pg_test_db::fresh_pool_with_setup(
                    concat!("rls_", stringify!($name)),
                    1,
                    &format!(
                        "INSERT INTO public.tenants (id, name, domain) VALUES \
                         ('{TENANT_A}', 'rls a', 'rls-a.test'), ('{TENANT_B}', 'rls b', 'rls-b.test') \
                         ON CONFLICT DO NOTHING; {} {} {}",
                        prereq(TENANT_A, 1),
                        prereq(TENANT_B, 2),
                        if $table == "public.tenants" { String::new() } else { seed(TENANT_A, 1) }
                    ),
                )
            }

            /// Rows of `$table` owned by `owner`, seen by `$role` with `ab.tenant_id` = `current`.
            fn visible(conn: &mut PgConnection, current: Option<uuid::Uuid>, owner: uuid::Uuid) -> i64 {
                conn.transaction::<_, diesel::result::Error, _>(|c| {
                    if let Some(t) = current {
                        c.batch_execute(&format!("SELECT set_config('ab.tenant_id', '{t}', true)"))?;
                    }
                    c.batch_execute(&format!("SET LOCAL ROLE {}", $role))?;
                    Ok(diesel::sql_query(format!(
                        "SELECT count(*)::bigint AS n FROM {} WHERE {} = '{owner}'",
                        $table, $key
                    ))
                    .get_result::<N>(c)?
                    .n)
                })
                .expect("count as application role")
            }

            #[test]
            fn rls_unset_tenant_reads_zero_rows() {
                let pool = pool();
                let mut conn = pool.get().unwrap();
                let n = conn
                    .transaction::<_, diesel::result::Error, _>(|c| {
                        c.batch_execute(&format!("SET LOCAL ROLE {}", $role))?;
                        Ok(diesel::sql_query(format!("SELECT count(*)::bigint AS n FROM {}", $table))
                            .get_result::<N>(c)?
                            .n)
                    })
                    .unwrap();
                assert_eq!(n, 0, "{} without a tenant must read nothing", $table);
            }

            #[test]
            fn rls_unset_tenant_write_is_rejected() {
                let pool = pool();
                let mut conn = pool.get().unwrap();
                let err = conn
                    .transaction::<(), diesel::result::Error, _>(|c| {
                        c.batch_execute(&format!("SET LOCAL ROLE {}", $role))?;
                        c.batch_execute(&seed(TENANT_B, 2))
                    })
                    .expect_err("write without a tenant must fail");
                assert!(
                    err.to_string().contains("row-level security"),
                    "{}: unexpected error {err}",
                    $table
                );
            }

            #[test]
            fn rls_tenant_b_cannot_see_tenant_a() {
                let pool = pool();
                let mut conn = pool.get().unwrap();
                assert_eq!(visible(&mut conn, Some(TENANT_B), TENANT_A), 0, "{}", $table);
                assert!(visible(&mut conn, Some(TENANT_A), TENANT_A) >= 1, "{}", $table);
            }
        }
    };
}
