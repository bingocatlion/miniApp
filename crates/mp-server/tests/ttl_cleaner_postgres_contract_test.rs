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

/// The restricted Audit worker expires pending rows in fenced, lock-aware batches.
#[tokio::test]
async fn should_expire_due_approvals_across_tenants_without_touching_final_decisions() {
    use diesel::{
        r2d2::{ConnectionManager, Pool},
        sql_types::{Jsonb, Timestamptz, Uuid as SqlUuid},
        Connection, PgConnection,
    };
    use mp_server::ttl_cleaner::ApprovalExpiryCleaner;
    use serde_json::{json, Value};
    use std::sync::Arc;

    let url = pg_test_db::fresh_database_url("approval_expiry");
    let mut owner = PgConnection::establish(&url).unwrap();
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    let held = Uuid::now_v7();
    let future = Uuid::now_v7();
    let decided = Uuid::now_v7();
    let login = format!("approval_ttl_{}", Uuid::new_v4().simple());
    let now = chrono::Utc::now();
    owner
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_platform_app TO {login};
         GRANT mp_audit_worker TO {login} WITH INHERIT FALSE, SET TRUE;
         INSERT INTO public.tenants (id,name,domain) VALUES
           ('{first}','First','approval-expiry-first.invalid'),
           ('{second}','Second','approval-expiry-second.invalid');"
        ))
        .unwrap();
    sql_query(
        "INSERT INTO mp_audit.approval (tenant_id,action,resource_ref,payload,requested_by,expires_at)
         SELECT CASE WHEN n % 2 = 0 THEN $1 ELSE $2 END,
                'tenant.suspend','fixture','{}',82,$3
         FROM generate_series(1,1000) n"
    )
    .bind::<SqlUuid, _>(first)
    .bind::<SqlUuid, _>(second)
    .bind::<Timestamptz, _>(now)
    .execute(&mut owner)
    .unwrap();
    sql_query(
        "INSERT INTO mp_audit.approval (id,tenant_id,action,resource_ref,payload,requested_by,state,expires_at)
         VALUES ($1,$4,'tenant.suspend','held','{}',82,'pending',$5 - interval '1 hour'),
                ($2,$4,'tenant.suspend','future','{}',82,'pending',$5 + interval '1 hour'),
                ($3,$4,'tenant.suspend','decided','{}',82,'rejected',$5 - interval '1 hour')"
    )
    .bind::<SqlUuid, _>(held)
    .bind::<SqlUuid, _>(future)
    .bind::<SqlUuid, _>(decided)
    .bind::<SqlUuid, _>(first)
    .bind::<Timestamptz, _>(now)
    .execute(&mut owner)
    .unwrap();
    owner
        .batch_execute(&format!(
            "BEGIN; SELECT 1 FROM mp_audit.approval WHERE id='{held}' FOR UPDATE;"
        ))
        .unwrap();

    let mut worker_url = url::Url::parse(&url).unwrap();
    worker_url.set_username(&login).unwrap();
    worker_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(worker_url.to_string()))
        .unwrap();
    let cleaner = ApprovalExpiryCleaner::new(Arc::new(RetentionClock(now)));
    let holder = "approval-expiry-fixture";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        cleaner.name(),
        holder,
        Duration::from_secs(60),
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
    assert_eq!(cleaner.tick(&ctx).await.unwrap(), 0);
    owner.batch_execute("COMMIT").unwrap();
    assert_eq!(cleaner.tick(&ctx).await.unwrap(), 1);
    assert_eq!(cleaner.tick(&ctx).await.unwrap(), 0);

    #[derive(QueryableByName)]
    struct Evidence {
        #[diesel(sql_type = Jsonb)]
        result: Value,
    }
    let proof = sql_query(
        "SELECT jsonb_build_object(
             'expired',(SELECT count(*) FROM mp_audit.approval WHERE state='expired'),
             'held',(SELECT state FROM mp_audit.approval WHERE id=$1),
             'future',(SELECT state FROM mp_audit.approval WHERE id=$2),
             'decided',(SELECT state FROM mp_audit.approval WHERE id=$3),
             'audit',(SELECT count(*) FROM mp_audit.audit_log WHERE action='approval.expired'),
             'tenants',(SELECT count(DISTINCT tenant_id) FROM mp_audit.audit_log WHERE action='approval.expired'),
             'tenant_states',(SELECT count(*) FROM public.tenants WHERE id IN ($4,$5) AND state='active')
         ) AS result",
    )
    .bind::<SqlUuid, _>(held)
    .bind::<SqlUuid, _>(future)
    .bind::<SqlUuid, _>(decided)
    .bind::<SqlUuid, _>(first)
    .bind::<SqlUuid, _>(second)
    .get_result::<Evidence>(&mut owner).unwrap().result;
    assert_eq!(
        proof,
        json!({
            "expired":1001,"held":"expired","future":"pending","decided":"rejected","audit":1001,
            "tenants":2,"tenant_states":2
        })
    );
    let stale = WorkerCtx {
        fencing: fencing + 1,
        ..ctx
    };
    assert!(matches!(
        cleaner.tick(&stale).await,
        Err(mp_server::worker::WorkerError::LeaseLost)
    ));
}
