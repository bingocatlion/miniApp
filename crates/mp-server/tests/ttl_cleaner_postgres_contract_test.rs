//! PostgreSQL contract for bounded idempotency TTL cleanup.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::sql_types::BigInt;
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use mp_server::ttl_cleaner::IdempotencyKeyCleaner;
use mp_server::worker::{lease, Worker, WorkerCtx};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[tokio::test]
async fn should_delete_5000_expired_keys_in_5_batches() {
    // given
    let pool = pg_test_db::fresh_pool_with_setup("ttl_cleaner_batches", 2, "");
    let tenant = Uuid::new_v4();
    let mut conn = pool.get().unwrap();
    conn.batch_execute(&format!(
        "INSERT INTO mp_platform.idempotency_key
            (tenant_id, surface, principal, request_id, request_hash, status_code, response, expires_at)
         SELECT '{tenant}', 'miniapp', 'ttl-cleaner-test', gen_random_uuid(),
                decode(repeat('00', 32), 'hex'), 200, '{{}}'::jsonb,
                CASE WHEN n <= 5000 THEN now() - interval '1 second' ELSE now() + interval '1 hour' END
           FROM generate_series(1, 5001) AS n"
    )).unwrap();
    let fencing = lease::acquire(
        &mut conn,
        "ttl_cleaner",
        "contract-test",
        Duration::from_secs(30),
    )
    .unwrap()
    .expect("test obtains TTL cleaner lease");
    drop(conn);
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: "ttl_cleaner",
        domain: "platform",
        holder: "contract-test".to_string(),
        fencing,
        cancel: CancellationToken::new(),
    };
    let cleaner = IdempotencyKeyCleaner;

    // when
    let mut batch_sizes = Vec::new();
    for _ in 0..5 {
        batch_sizes.push(cleaner.tick(&ctx).await.unwrap());
    }

    // then
    assert_eq!(batch_sizes, vec![1000; 5]);
    let mut conn = pool.get().unwrap();
    let remaining =
        sql_query("SELECT count(*) AS count FROM mp_platform.idempotency_key WHERE tenant_id = $1")
            .bind::<diesel::sql_types::Uuid, _>(tenant)
            .get_result::<Count>(&mut conn)
            .unwrap()
            .count;
    assert_eq!(remaining, 1, "future key must remain untouched");
    let expired = sql_query(
        "SELECT count(*) AS count FROM mp_platform.idempotency_key WHERE tenant_id = $1 AND expires_at <= now()",
    )
    .bind::<diesel::sql_types::Uuid, _>(tenant)
    .get_result::<Count>(&mut conn)
    .unwrap()
    .count;
    assert_eq!(expired, 0);
}
