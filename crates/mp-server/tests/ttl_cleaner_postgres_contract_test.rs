//! PostgreSQL contract for bounded idempotency TTL cleanup.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::sql_types::BigInt;
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use mp_server::ttl_cleaner::{IdempotencyKeyCleaner, NativeOtpCleaner};
use mp_server::worker::{lease, Worker, WorkerCtx};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct RetentionClock(chrono::DateTime<chrono::Utc>);

impl mp_server::worker::Clock for RetentionClock {
    /// Returns the fixed instant used to check the retention boundary.
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0
    }
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// An Auth worker retains challenges used by the rolling quota and requires a current lease.
#[tokio::test]
async fn should_clean_expired_native_codes_after_retention_in_fenced_batches() {
    use chrono::{DateTime, TimeDelta, Utc};
    use diesel::{
        r2d2::{ConnectionManager, Pool},
        Connection, PgConnection,
    };
    use std::sync::Arc;

    let url = pg_test_db::fresh_database_url("native_otp_cleanup");
    let mut owner = PgConnection::establish(&url).unwrap();
    let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    let cutoff = now - TimeDelta::hours(24);
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let login = format!("otp_ttl_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_platform_app TO {login};
         GRANT mp_auth_worker TO {login} WITH INHERIT FALSE, SET TRUE;
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','OTP','otp-cleanup.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source)
           VALUES ('{host}','{tenant}','otp-cleanup-host','OTP',ARRAY['ios'],'native');
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key)
           VALUES ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    sql_query(
        "INSERT INTO mp_auth.native_otp_challenge
           (id, tenant_id, device_key_id, purpose, contact_hash, code_hash, created_at, expires_at)
         SELECT gen_random_uuid(), $1, $2, 'login', decode(repeat('01',32),'hex'),
                decode(repeat('02',32),'hex'), expiry - interval '10 minutes', expiry
         FROM (SELECT CASE i WHEN 1002 THEN $3 + interval '1 microsecond'
                             WHEN 1003 THEN $3 + interval '24 hours 1 minute'
                             ELSE $3 END AS expiry
               FROM generate_series(1, 1003) i) fixture",
    )
    .bind::<diesel::sql_types::Uuid, _>(tenant)
    .bind::<diesel::sql_types::Uuid, _>(device)
    .bind::<diesel::sql_types::Timestamptz, _>(cutoff)
    .execute(&mut owner)
    .unwrap();
    let mut worker_url = url::Url::parse(&url).unwrap();
    worker_url.set_username(&login).unwrap();
    worker_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(worker_url.to_string()))
        .unwrap();
    let cleaner = NativeOtpCleaner::new(Arc::new(RetentionClock(now)));
    let holder = "native-otp-cleanup-fixture";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        cleaner.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let ctx = WorkerCtx {
        pool,
        name: cleaner.name(),
        domain: cleaner.domain(),
        holder: holder.to_string(),
        fencing,
        cancel: CancellationToken::new(),
    };
    assert_eq!(cleaner.tick(&ctx).await.unwrap(), 1000);
    assert_eq!(cleaner.tick(&ctx).await.unwrap(), 1);
    assert_eq!(cleaner.tick(&ctx).await.unwrap(), 0);
    let remaining = sql_query("SELECT count(*) AS count FROM mp_auth.native_otp_challenge")
        .get_result::<Count>(&mut owner)
        .unwrap();
    assert_eq!(remaining.count, 2);
    let stale = WorkerCtx {
        fencing: fencing + 1,
        ..ctx
    };
    assert!(cleaner.tick(&stale).await.is_err());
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
