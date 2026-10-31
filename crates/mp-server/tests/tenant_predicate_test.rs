//! f2 task 7.4: `assert_tenant_predicate!` fails on a repository query without a tenant predicate and prints the
//! SQL; `/* system */` queries and properly scoped queries pass.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Uuid as SqlUuid};
use mp_server::assert_tenant_predicate;
use mp_server::db::DbPool;
use mp_server::repository::diesel_impl::DieselTenantRepository;
use mp_server::repository::TenantRepository;
use uuid::Uuid;

const A: Uuid = Uuid::from_u128(0xA7);

#[derive(QueryableByName)]
struct N {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Fixture repository over `mp_platform.async_job`.
struct JobRepo {
    pool: DbPool,
}

impl JobRepo {
    fn count(&self, sql: &str, tenant: Option<Uuid>) -> i64 {
        let mut conn = self.pool.get().unwrap();
        let q = diesel::sql_query(sql);
        match tenant {
            Some(t) => q.bind::<SqlUuid, _>(t).get_result::<N>(&mut conn),
            None => q.get_result::<N>(&mut conn),
        }
        .unwrap()
        .n
    }

    /// Deliberately forgets the tenant predicate.
    fn count_all_jobs(&self) -> i64 {
        self.count(
            "SELECT count(*)::bigint AS n FROM mp_platform.async_job",
            None,
        )
    }

    fn count_jobs_of(&self, tenant: Uuid) -> i64 {
        self.count(
            "SELECT count(*)::bigint AS n FROM mp_platform.async_job WHERE tenant_id = $1",
            Some(tenant),
        )
    }

    /// Cross-tenant on purpose (operator report).
    fn count_jobs_system(&self) -> i64 {
        self.count(
            "/* system */ SELECT count(*)::bigint AS n FROM mp_platform.async_job",
            None,
        )
    }
}

fn pool() -> DbPool {
    pg_test_db::fresh_pool_with_setup(
        "tenant_predicate",
        1,
        &format!(
            "INSERT INTO public.tenants (id, name, domain) VALUES ('{A}', 'a', 'predicate.test'); \
             INSERT INTO mp_platform.async_job (tenant_id, kind, params) VALUES ('{A}', 'export', '{{}}');"
        ),
    )
}

#[test]
fn missing_predicate_fails_and_prints_the_sql() {
    let pool = pool();
    let repo = JobRepo { pool: pool.clone() };
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_tenant_predicate!(pool, repo.count_all_jobs())
    }))
    .expect_err("a query without tenant predicate must fail the assertion");
    let msg = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        msg.contains("no tenant_id predicate on mp_platform.async_job"),
        "{msg}"
    );
    assert!(
        msg.contains("SELECT count(*)::bigint AS n FROM mp_platform.async_job"),
        "{msg}"
    );
}

#[test]
fn scoped_and_system_queries_pass() {
    let pool = pool();
    let repo = JobRepo { pool: pool.clone() };
    let (scoped, system) =
        assert_tenant_predicate!(pool, (repo.count_jobs_of(A), repo.count_jobs_system()));
    assert_eq!((scoped, system), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn tenant_repository_find_by_id_is_keyed_by_tenant() {
    let pool = pool();
    let repo = DieselTenantRepository::new(pool.clone());
    let found = assert_tenant_predicate!(pool, repo.find_by_id(A).await.unwrap());
    assert_eq!(found.map(|t| t.id), Some(A));
}
