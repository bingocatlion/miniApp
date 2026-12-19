//! PostgreSQL contracts for fenced, batched OAuth revocation.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{BigInt, Bool},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::{
    db::DbPool,
    oauth_revocation::OAuthRevocationWorker,
    worker::{lease, Clock, Worker, WorkerCtx, WorkerError},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    /// Supplies the same completion time to each batch of the fixture.
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

#[derive(QueryableByName)]
struct Progress {
    #[diesel(sql_type = BigInt)]
    families: i64,
    #[diesel(sql_type = BigInt)]
    access_tokens: i64,
    #[diesel(sql_type = Bool)]
    done: bool,
}

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Lists the exact Redis addresses of fixture tokens in the worker's family order.
#[cfg(feature = "redis-cache")]
fn access_addresses(conn: &mut PgConnection, client_ids: &[&str]) -> Vec<String> {
    use diesel::sql_types::{Array, Text};

    #[derive(QueryableByName)]
    struct Address {
        #[diesel(sql_type = Text)]
        address: String,
    }

    diesel::sql_query(
        "SELECT 'mp:at:' || encode(token_hash, 'hex') AS address FROM mp_auth.access_token
         WHERE client_id = ANY($1) ORDER BY refresh_family_id, token_hash",
    )
    .bind::<Array<Text>, _>(client_ids)
    .load::<Address>(conn)
    .unwrap()
    .into_iter()
    .map(|row| row.address)
    .collect()
}

/// Creates a login that can take leases and enter the auth worker role.
fn worker_pool(owner: &mut PgConnection, url: &str) -> (DbPool, String) {
    let role = format!("oauth_revocation_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_platform_app, mp_auth_worker TO {role};",
        ))
        .unwrap();
    let mut restricted = reqwest::Url::parse(url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    (pool, restricted.to_string())
}

/// Acquires a real PostgreSQL lease for one holder of the revocation worker.
fn take_lease(worker: &OAuthRevocationWorker, pool: &DbPool, holder: &str) -> WorkerCtx {
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    WorkerCtx {
        pool: pool.clone(),
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.to_owned(),
        fencing,
        cancel: CancellationToken::new(),
    }
}

/// Restarts the worker after the first batch and verifies exact host and creation-time boundaries.
#[tokio::test]
async fn should_revoke_2500_host_families_in_three_fenced_batches() {
    let url = pg_test_db::fresh_database_url("oauth_revocation_worker");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let suspended = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let device = Uuid::now_v7();
    let sibling_device = Uuid::now_v7();
    let end = DateTime::from_timestamp_micros(Utc::now().timestamp_micros() + 30_000_000).unwrap();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','R8','revocation.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,state) VALUES
           ('{suspended}','{tenant}','revoked-host','Suspended',ARRAY['web'],'suspended'),
           ('{sibling}','{tenant}','sibling-host','Sibling',ARRAY['web'],'active');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device}','{tenant}','{suspended}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex')),
           ('{sibling_device}','{tenant}','{sibling}',decode(repeat('03',32),'hex'),decode(repeat('04',32),'hex'));
         INSERT INTO mp_auth.refresh_family(tenant_id,client_id,device_key_id,created_at,absolute_expires_at)
           SELECT '{tenant}', 'older', '{device}', now()-interval '10 seconds', now()+interval '90 days'
           FROM generate_series(1,2500);
         INSERT INTO mp_auth.refresh_family(tenant_id,client_id,device_key_id,created_at,absolute_expires_at)
         VALUES ('{tenant}','renewed','{device}',now()+interval '20 seconds',now()+interval '90 days'),
                ('{tenant}','sibling','{sibling_device}',now()-interval '10 seconds',now()+interval '90 days');
         INSERT INTO mp_auth.refresh_family(tenant_id,client_id,device_key_id,created_at,absolute_expires_at,state)
         VALUES ('{tenant}','retired','{device}',now()-interval '10 seconds',now()+interval '90 days','revoked');
         INSERT INTO mp_auth.access_token(token_hash,tenant_id,kind,client_id,scopes,refresh_family_id,created_at,expires_at)
           SELECT decode(md5(id::text)||md5(id::text),'hex'), tenant_id, 'user', client_id, ARRAY['profile'],
                  id, created_at, now()+interval '15 minutes'
           FROM mp_auth.refresh_family;
         INSERT INTO mp_auth.device_session(token_hash,tenant_id,device_key_id,created_at,expires_at) VALUES
           (decode(repeat('11',32),'hex'),'{tenant}','{device}',now()-interval '10 seconds',now()+interval '1 day'),
           (decode(repeat('12',32),'hex'),'{tenant}','{device}',now()+interval '20 seconds',now()+interval '1 day'),
           (decode(repeat('13',32),'hex'),'{tenant}','{sibling_device}',now()-interval '10 seconds',now()+interval '1 day');
         INSERT INTO mp_dist.manifest_token(token_hash,tenant_id,host_app_id,device_key_id,created_at,expires_at) VALUES
           (decode(repeat('11',32),'hex'),'{tenant}','{suspended}','{device}',now()-interval '10 seconds',now()+interval '30 days'),
           (decode(repeat('12',32),'hex'),'{tenant}','{suspended}','{device}',now()+interval '20 seconds',now()+interval '30 days'),
           (decode(repeat('13',32),'hex'),'{tenant}','{sibling}','{sibling_device}',now()-interval '10 seconds',now()+interval '30 days');
         INSERT INTO mp_auth.revocation_job(tenant_id,reason,scope) VALUES
           ('{tenant}','miniapp_suspended','{{}}'),
           ('{tenant}','host_app_suspended',jsonb_build_object('host_app_id','{suspended}'::uuid));"
    )).unwrap();
    let (pool, _worker_url) = worker_pool(&mut owner, &url);
    let worker = OAuthRevocationWorker::new(Arc::new(FixedClock(end)));
    #[cfg(feature = "redis-cache")]
    let (worker, mut redis, hints, device_hints, access, final_access, retained_access) = {
        use mp_infra::cache::{CacheClient, CacheKeyspace};

        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let namespace = format!("mp:r8-hints:{}:", Uuid::new_v4());
        let cache = CacheClient::open(
            &redis_url,
            CacheKeyspace::new("test", Some(&namespace)).unwrap(),
        )
        .unwrap();
        let mut redis = cache.connect().await.unwrap();
        let hashes = ["11", "12", "13"].map(|byte| byte.repeat(32));
        let hints = hashes.each_ref().map(|hash| format!("mp:mt:{hash}"));
        let device_hints = hashes.each_ref().map(|hash| format!("mp:dv:{hash}"));
        let access = access_addresses(&mut owner, &["older"]);
        let final_access = access_addresses(&mut owner, &["retired"]).pop().unwrap();
        let retained_access = [
            access_addresses(&mut owner, &["sibling"]).pop().unwrap(),
            access_addresses(&mut owner, &["renewed"]).pop().unwrap(),
        ];
        assert_eq!(access.len(), 2500);
        for address in hints
            .iter()
            .chain(&device_hints)
            .chain(&access)
            .chain(std::iter::once(&final_access))
            .chain(&retained_access)
        {
            redis
                .set(address, b"credential binding", Some(60))
                .await
                .unwrap();
        }
        (
            worker.with_notifications(_worker_url, cache),
            redis,
            hints,
            device_hints,
            access,
            final_access,
            retained_access,
        )
    };
    let acquire = |holder| take_lease(&worker, &pool, holder);
    let mut context = acquire("revocation-worker-first");
    let mut stale = context.clone();
    stale.fencing += 1;
    stale.cancel = CancellationToken::new();
    let stale_result = worker.tick(&stale).await;
    let progress = |conn: &mut PgConnection| {
        diesel::sql_query(
            "SELECT (SELECT count(*) FROM mp_auth.refresh_family WHERE state='revoked' AND revoked_reason='host_app_suspended') AS families,
                    (SELECT count(*) FROM mp_auth.access_token WHERE revoked_at IS NOT NULL) AS access_tokens,
                    (SELECT state='done' AND done_at IS NOT NULL FROM mp_auth.revocation_job WHERE reason='host_app_suspended') AS done",
        ).get_result::<Progress>(conn).unwrap()
    };
    assert_eq!(progress(&mut owner).families, 0);
    assert_eq!(worker.tick(&context).await.unwrap(), 1000);
    assert!(matches!(stale_result, Err(WorkerError::LeaseLost)));
    let first = progress(&mut owner);
    assert_eq!(
        (first.families, first.access_tokens, first.done),
        (1000, 1000, false)
    );
    #[cfg(feature = "redis-cache")]
    {
        for key in &access[..1000] {
            assert!(
                redis.get::<Option<String>>(key).await.unwrap().is_none(),
                "R8 must evict access-token hints when the first batch commits"
            );
        }
        assert!(redis
            .get::<Option<String>>(&access[1000])
            .await
            .unwrap()
            .is_some());
    }

    lease::release(
        &mut pool.get().unwrap(),
        context.name,
        &context.holder,
        context.fencing,
    )
    .unwrap();
    owner
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='active' WHERE id='{suspended}'",
        ))
        .unwrap();
    context = acquire("revocation-worker-second");
    assert_eq!(worker.tick(&context).await.unwrap(), 1000);
    let second = progress(&mut owner);
    assert_eq!(
        (second.families, second.access_tokens, second.done),
        (2000, 2000, false)
    );
    #[cfg(feature = "redis-cache")]
    {
        for address in &access[1000..2000] {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "R8 must also evict access-token hints when the second batch commits"
            );
        }
        assert!(redis
            .get::<Option<String>>(&access[2000])
            .await
            .unwrap()
            .is_some());
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job ADD CONSTRAINT reject_r8_cache_fixture
             CHECK (reason <> 'host_app_suspended' OR state <> 'done') NOT VALID",
            )
            .unwrap();
        assert!(worker.tick(&context).await.is_err());
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job DROP CONSTRAINT reject_r8_cache_fixture",
            )
            .unwrap();
        assert_eq!(progress(&mut owner).families, 2000);
        for address in hints
            .iter()
            .chain(&device_hints)
            .chain(&access[2000..])
            .chain(std::iter::once(&final_access))
        {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "a failed job commit must retain both kinds of credential hints"
            );
        }
    }
    assert_eq!(worker.tick(&context).await.unwrap(), 500);
    #[cfg(feature = "redis-cache")]
    {
        for address in access[1000..].iter().chain(std::iter::once(&final_access)) {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "R8 must evict remaining access-token hints and those found during completion"
            );
        }
        for address in &retained_access {
            assert!(redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some());
        }
        assert!(
            redis
                .get::<Option<String>>(&hints[0])
                .await
                .unwrap()
                .is_none(),
            "a committed R8 job must evict the revoked manifest hint"
        );
        assert!(
            redis
                .get::<Option<String>>(&device_hints[0])
                .await
                .unwrap()
                .is_none(),
            "a committed R8 job must evict the revoked device-session hint"
        );
        for address in hints[1..].iter().chain(&device_hints[1..]) {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "newer and sibling credential hints must remain"
            );
        }
    }
    let third = progress(&mut owner);
    assert_eq!(
        (third.families, third.access_tokens, third.done),
        (2500, 2501, true)
    );
    assert_eq!(worker.tick(&context).await.unwrap(), 0);

    let scope = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.refresh_family
                 WHERE state='active' AND client_id IN ('sibling','renewed')) = 2
            AND (SELECT count(*) FROM mp_auth.device_session
                 WHERE token_hash=decode(repeat('11',32),'hex') AND revoked_at IS NOT NULL) = 1
            AND (SELECT count(*) FROM mp_dist.manifest_token
                 WHERE token_hash=decode(repeat('11',32),'hex') AND revoked_at IS NOT NULL) = 1
            AND (SELECT count(*) FROM mp_auth.device_session WHERE revoked_at IS NULL) = 2
            AND (SELECT count(*) FROM mp_dist.manifest_token WHERE revoked_at IS NULL) = 2
            AND (SELECT count(*) FROM mp_auth.revocation_job
                 WHERE reason='miniapp_suspended' AND state='pending') = 1
            AND (SELECT done_at FROM mp_auth.revocation_job WHERE reason='host_app_suspended')
                 = '{end}'::timestamptz AS ok"
    ))
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(scope.ok);

    owner
        .batch_execute(&format!(
            "INSERT INTO mp_auth.revocation_job(tenant_id,reason,scope,created_at)
             VALUES ('{tenant}','host_app_suspended',jsonb_build_object('host_app_id','{sibling}'::uuid),
                     now()-interval '1 day')",
        ))
        .unwrap();
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    let empty_completed = diesel::sql_query(
        "SELECT (SELECT count(*) FROM mp_auth.revocation_job
                 WHERE reason = 'host_app_suspended' AND state = 'done') = 2 AS ok",
    )
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(empty_completed.ok);
}

/// Applies R7 across hosts and standalone access tokens while preserving manifest credentials.
#[tokio::test]
async fn should_revoke_tenant_credentials_without_revoking_manifest_tokens() {
    let url = pg_test_db::fresh_database_url("oauth_tenant_revocation");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    let host = Uuid::now_v7();
    let second_host = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let second_device = Uuid::now_v7();
    let other_device = Uuid::now_v7();
    let end = Utc::now() + chrono::Duration::seconds(30);
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain,state) VALUES
           ('{tenant}','R7','tenant-revocation.example','suspended'),
           ('{other}','Other','other-revocation.example','active');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
           ('{host}','{tenant}','r7-first','First',ARRAY['web']),
           ('{second_host}','{tenant}','r7-second','Second',ARRAY['web']),
           ('{other_host}','{other}','r7-other','Other',ARRAY['web']);
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device}','{tenant}','{host}',decode(repeat('21',32),'hex'),decode(repeat('22',32),'hex')),
           ('{second_device}','{tenant}','{second_host}',decode(repeat('23',32),'hex'),decode(repeat('24',32),'hex')),
           ('{other_device}','{other}','{other_host}',decode(repeat('25',32),'hex'),decode(repeat('26',32),'hex'));
         INSERT INTO mp_auth.refresh_family(tenant_id,client_id,device_key_id,created_at,absolute_expires_at)
           SELECT '{tenant}', 'older', '{device}', now()-interval '10 seconds', now()+interval '90 days'
           FROM generate_series(1,1000);
         INSERT INTO mp_auth.refresh_family(tenant_id,client_id,created_at,absolute_expires_at) VALUES
           ('{tenant}','no-device',now()-interval '10 seconds',now()+interval '90 days'),
           ('{tenant}','renewed',now()+interval '20 seconds',now()+interval '90 days'),
           ('{other}','other',now()-interval '10 seconds',now()+interval '90 days');
         INSERT INTO mp_auth.access_token(token_hash,tenant_id,kind,client_id,scopes,refresh_family_id,created_at,expires_at)
           SELECT decode(md5(id::text)||md5(id::text),'hex'), tenant_id, 'user', client_id, ARRAY['profile'],
                  id, created_at, now()+interval '15 minutes'
           FROM mp_auth.refresh_family;
         INSERT INTO mp_auth.access_token(token_hash,tenant_id,kind,client_id,scopes,created_at,expires_at) VALUES
           (decode(repeat('21',32),'hex'),'{tenant}','user','standalone',ARRAY['profile'],
             now()-interval '10 seconds',now()+interval '15 minutes'),
           (decode(repeat('22',32),'hex'),'{tenant}','client','standalone',ARRAY['profile'],
             now()-interval '10 seconds',now()+interval '15 minutes');
         INSERT INTO mp_auth.device_session(token_hash,tenant_id,device_key_id,created_at,expires_at) VALUES
           (decode(repeat('21',32),'hex'),'{tenant}','{device}',now()-interval '10 seconds',now()+interval '1 day'),
           (decode(repeat('22',32),'hex'),'{tenant}','{second_device}',now()-interval '10 seconds',now()+interval '1 day'),
           (decode(repeat('23',32),'hex'),'{tenant}','{device}',now()+interval '20 seconds',now()+interval '1 day'),
           (decode(repeat('24',32),'hex'),'{other}','{other_device}',now()-interval '10 seconds',now()+interval '1 day');
         INSERT INTO mp_dist.manifest_token(token_hash,tenant_id,host_app_id,device_key_id,created_at,expires_at) VALUES
           (decode(repeat('21',32),'hex'),'{tenant}','{host}','{device}',now()-interval '10 seconds',now()+interval '30 days'),
           (decode(repeat('22',32),'hex'),'{tenant}','{second_host}','{second_device}',now()-interval '10 seconds',now()+interval '30 days');
         INSERT INTO mp_auth.revocation_job(tenant_id,reason,scope) VALUES
           ('{tenant}','tenant_suspended',jsonb_build_object('tenant_id','{tenant}'::uuid));"
    )).unwrap();
    let (pool, _worker_url) = worker_pool(&mut owner, &url);
    let worker = OAuthRevocationWorker::new(Arc::new(FixedClock(end)));
    #[cfg(feature = "redis-cache")]
    let (
        worker,
        mut redis,
        revoked_hints,
        retained_hints,
        first_access,
        final_access,
        retained_access,
    ) = {
        use mp_infra::cache::{CacheClient, CacheKeyspace};

        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let namespace = format!("mp:r7-hints:{}:", Uuid::new_v4());
        let cache = CacheClient::open(
            &redis_url,
            CacheKeyspace::new("test", Some(&namespace)).unwrap(),
        )
        .unwrap();
        let mut redis = cache.connect().await.unwrap();
        let revoked = [
            format!("mp:dv:{}", "21".repeat(32)),
            format!("mp:dv:{}", "22".repeat(32)),
        ];
        let retained = [
            format!("mp:dv:{}", "23".repeat(32)),
            format!("mp:dv:{}", "24".repeat(32)),
            format!("mp:mt:{}", "21".repeat(32)),
            format!("mp:mt:{}", "22".repeat(32)),
        ];
        let mut first_access = access_addresses(&mut owner, &["older", "no-device"]);
        let mut final_access = first_access.split_off(1000);
        final_access.extend(access_addresses(&mut owner, &["standalone"]));
        let retained_access = [
            access_addresses(&mut owner, &["renewed"]).pop().unwrap(),
            access_addresses(&mut owner, &["other"]).pop().unwrap(),
        ];
        assert_eq!(first_access.len(), 1000);
        assert_eq!(final_access.len(), 3);
        for address in revoked
            .iter()
            .chain(&retained)
            .chain(&first_access)
            .chain(&final_access)
            .chain(&retained_access)
        {
            redis
                .set(address, b"credential binding", Some(60))
                .await
                .unwrap();
        }
        (
            worker.with_notifications(_worker_url, cache),
            redis,
            revoked,
            retained,
            first_access,
            final_access,
            retained_access,
        )
    };
    let context = take_lease(&worker, &pool, "tenant-revocation-worker");
    assert_eq!(worker.tick(&context).await.unwrap(), 1000);
    #[cfg(feature = "redis-cache")]
    {
        for address in &first_access {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "R7 must evict its first batch of access tokens before the job is done"
            );
        }
        for address in final_access.iter().chain(&retained_access) {
            assert!(redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some());
        }
    }
    owner
        .batch_execute(&format!(
            "UPDATE public.tenants SET state='active' WHERE id='{tenant}';"
        ))
        .unwrap();
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    #[cfg(feature = "redis-cache")]
    {
        for address in &revoked_hints {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "a committed R7 job must evict the tenant's revoked device-session hints"
            );
        }
        for address in &retained_hints {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "R7 must preserve manifest, newer and foreign-tenant hints"
            );
        }
        for address in &final_access {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "R7 must evict standalone and final-batch access tokens on completion"
            );
        }
        for address in &retained_access {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "R7 must keep newer and foreign-tenant access hints"
            );
        }
    }
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    let scope = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.refresh_family WHERE tenant_id='{tenant}'
                   AND state='revoked' AND revoked_reason='tenant_suspended') = 1001
             AND (SELECT count(*) FROM mp_auth.refresh_family WHERE state='active') = 2
             AND (SELECT count(*) FROM mp_auth.access_token WHERE revoked_at IS NOT NULL) = 1003
             AND (SELECT count(*) FROM mp_auth.access_token WHERE revoked_at IS NULL) = 2
             AND (SELECT count(*) FROM mp_auth.device_session WHERE revoked_at IS NOT NULL) = 2
             AND (SELECT count(*) FROM mp_auth.device_session WHERE revoked_at IS NULL) = 2
             AND (SELECT count(*) FROM mp_dist.manifest_token
                   WHERE revoked_at IS NULL AND expires_at - created_at = interval '30 days 10 seconds') = 2
             AND (SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id='{tenant}'
                   AND reason='tenant_suspended' AND state='done' AND done_at IS NOT NULL) = 1 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(scope.ok);
}

/// Verifies R4 cache eviction on one instance and rejection of a late cache write on another.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_not_serve_cached_session_after_revocation() {
    use std::collections::BTreeSet;

    use actix_web::{test, web, App};
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::{
        monitoring::SystemMetrics,
        oauth_revocation::IM_REVOCATION_CHANNEL,
        repository::diesel_impl::{
            device_key::DeviceScope,
            device_session::{DeviceSessionProof, DeviceSessionRepository},
            manifest_token::ManifestTokenRepository,
        },
        roles::Surface,
        services::device_revocation::DeviceRevocationService,
        surfaces::{self, device_session::DeviceSessionVerifier},
    };
    use serde_json::{json, Value};

    #[derive(QueryableByName)]
    struct JobId {
        #[diesel(sql_type = BigInt)]
        id: i64,
    }

    let url = pg_test_db::fresh_database_url("r4_revocation_cache");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let family = Uuid::now_v7();
    let role = format!("r4_cache_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants (id,name,domain)
           VALUES ('{tenant}','R4 cache','r4-cache.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','r4-cache-host','R4 cache',ARRAY['web']);
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key)
           VALUES ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'));
         INSERT INTO mp_auth.refresh_family (id,tenant_id,client_id,device_key_id,absolute_expires_at)
           VALUES ('{family}','{tenant}','r4-cache-client','{device}',now()+interval '30 days');
         INSERT INTO mp_auth.access_token (token_hash,tenant_id,kind,client_id,scopes,refresh_family_id,expires_at)
           VALUES (decode(repeat('03',32),'hex'),'{tenant}','user','r4-cache-client',ARRAY['im.session'],
                   '{family}',now()+interval '1 hour');"
    )).unwrap();
    let (workers, worker_url) = worker_pool(&mut owner, &url);
    let mut auth_url = reqwest::Url::parse(&url).unwrap();
    auth_url.set_username(&role).unwrap();
    auth_url.set_password(None).unwrap();
    let auth_pool = || {
        Pool::builder()
            .max_size(2)
            .build(ConnectionManager::new(auth_url.as_str()))
            .unwrap()
    };
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let issued_at = Utc::now();
    let reader_pool = auth_pool();
    let (session, manifest) = {
        let mut conn = reader_pool.get().unwrap();
        let session = DeviceSessionRepository::issue(
            &mut conn,
            scope,
            DeviceSessionProof {
                device_key_id: device,
                public_key: &[2; 32],
                host_session_id: None,
                host_key_environment: "production",
            },
            issued_at,
        )
        .unwrap();
        let manifest =
            ManifestTokenRepository::issue(&mut conn, tenant, host, device, issued_at).unwrap();
        (session.token, manifest.token)
    };
    let clock = Arc::new(FixedClock(issued_at + chrono::Duration::seconds(1)));
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let namespace = format!("r4-cache:{}:", Uuid::new_v4());
    let cache = CacheClient::open(
        &redis_url,
        CacheKeyspace::new("test", Some(&namespace)).unwrap(),
    )
    .unwrap();
    let mut redis = cache.connect().await.unwrap();
    let mut subscriber = cache.subscribe(IM_REVOCATION_CHANNEL).await.unwrap();
    let worker =
        OAuthRevocationWorker::new(clock.clone()).with_notifications(worker_url, cache.clone());
    let ctx = take_lease(&worker, &workers, "r4-cache-fixture");
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);

    let metrics = Arc::new(SystemMetrics::default());
    let writer_pool = auth_pool();
    let revocation = DeviceRevocationService::new(writer_pool.clone(), clock.clone())
        .with_redis(cache.clone(), metrics.clone());
    let init = |pool| {
        test::init_service(
            App::new()
                .app_data(web::Data::new(
                    DeviceSessionVerifier::new(pool, clock.clone())
                        .with_redis(cache.clone(), metrics.clone()),
                ))
                .configure(|cfg| {
                    surfaces::configure(
                        cfg,
                        &BTreeSet::from([Surface::OAuth]),
                        &surfaces::SurfaceChains::offline(),
                        surfaces::mount_all,
                    );
                }),
        )
    };
    let first = init(writer_pool).await;
    let peer = init(reader_pool).await;
    let request = || {
        test::TestRequest::get()
            .uri("/oauth2/session")
            .insert_header(("Authorization", format!("Device {}", session.expose())))
            .to_request()
    };
    assert_eq!(
        test::call_service(&first, request())
            .await
            .status()
            .as_u16(),
        200
    );
    let device_hint = format!("mp:dv:{}", hex::encode(session.hash()));
    let (observed, expires_at) = redis
        .get_expiring::<Vec<u8>>(&device_hint)
        .await
        .unwrap()
        .unwrap();
    assert!((1..=60_000).contains(&(expires_at - Utc::now().timestamp_millis())));
    assert_eq!(
        test::call_service(&peer, request()).await.status().as_u16(),
        200
    );
    let manifest_hint = format!("mp:mt:{}", hex::encode(manifest.hash()));
    let access_hint = format!("mp:at:{}", "03".repeat(32));
    let unaffected_hint = format!("mp:at:{}", "04".repeat(32));
    for address in [&manifest_hint, &access_hint, &unaffected_hint] {
        redis
            .set(address, b"fixture binding", Some(60))
            .await
            .unwrap();
    }

    owner
        .batch_execute(
            "ALTER TABLE mp_auth.revocation_job ADD CONSTRAINT reject_device_revocation_fixture
         CHECK (reason <> 'device_revoked') NOT VALID",
        )
        .unwrap();
    assert!(revocation.revoke(scope, device).await.is_err());
    owner
        .batch_execute(
            "ALTER TABLE mp_auth.revocation_job DROP CONSTRAINT reject_device_revocation_fixture",
        )
        .unwrap();
    for address in [&device_hint, &manifest_hint, &access_hint] {
        assert!(
            redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some(),
            "rollback must retain {address}"
        );
    }
    assert_eq!(
        test::call_service(&peer, request()).await.status().as_u16(),
        200
    );
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), subscriber.next_payload())
            .await
            .is_err()
    );

    assert!(!revocation
        .revoke(
            DeviceScope {
                host_app_id: Uuid::now_v7(),
                ..scope
            },
            device
        )
        .await
        .unwrap());
    assert!(revocation.revoke(scope, device).await.unwrap());
    for address in [&device_hint, &manifest_hint, &access_hint] {
        assert!(
            redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_none(),
            "committed R4 must evict {address} before returning"
        );
    }
    assert!(redis
        .get::<Option<String>>(&unaffected_hint)
        .await
        .unwrap()
        .is_some());
    redis.set(&device_hint, &observed, Some(60)).await.unwrap();
    let rejected =
        tokio::time::timeout(Duration::from_secs(5), test::call_service(&peer, request()))
            .await
            .unwrap();
    assert_eq!(rejected.status().as_u16(), 401);
    let rejected: Value = test::read_body_json(rejected).await;
    assert_eq!(rejected["code"], 3414);
    assert!(redis
        .get::<Option<String>>(&device_hint)
        .await
        .unwrap()
        .is_none());

    let job = diesel::sql_query(
        "SELECT id FROM mp_auth.revocation_job WHERE state = 'done' AND reason = 'device_revoked'",
    )
    .get_result::<JobId>(&mut owner)
    .unwrap();
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    let payload = tokio::time::timeout(Duration::from_secs(2), subscriber.next_payload())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&payload).unwrap(),
        json!({ "job_id": job.id, "reason": "device_revoked" })
    );
    assert!(!revocation.revoke(scope, device).await.unwrap());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), subscriber.next_payload())
            .await
            .is_err()
    );
}

/// Receives notifications for committed sync and worker completions, and none for rollback.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_publish_only_committed_revocation_receipts() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use serde_json::{json, Value};

    let database = pg_test_db::fresh_database_url("oauth_revocation_notifications");
    let mut owner = PgConnection::establish(&database).unwrap();
    let (pool, worker_url) = worker_pool(&mut owner, &database);
    let redis_url =
        std::env::var("MP_TEST_REDIS_URL").expect("MP_TEST_REDIS_URL points to an isolated Redis");
    let keys = CacheKeyspace::new(
        "test",
        Some(&format!("revocation_{}", Uuid::new_v4().simple())),
    )
    .unwrap();
    let cache = CacheClient::open(&redis_url, keys).unwrap();
    let mut subscriber = cache.subscribe("mp:revocation").await.unwrap();
    let worker = OAuthRevocationWorker::new(Arc::new(FixedClock(Utc::now())))
        .with_notifications(worker_url, cache);
    let context = take_lease(&worker, &pool, "revocation-notification-fixture");
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    let tenant_id = Uuid::new_v4();
    let host_id = Uuid::new_v4();
    owner
        .batch_execute(&format!(
            "INSERT INTO public.tenants(id,name,domain) VALUES
           ('{tenant_id}','Notifications','oauth-notifications.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,state) VALUES
           ('{host_id}','{tenant_id}','notification-host','Host',ARRAY['web'],'suspended');"
        ))
        .unwrap();
    let rolled_back = owner.transaction::<(), diesel::result::Error, _>(|conn| {
        conn.batch_execute(&format!(
            "INSERT INTO mp_auth.revocation_job(id,tenant_id,reason,scope,state,done_at)
             VALUES (901,'{tenant_id}','device_revoked','{{}}','done',now());",
        ))?;
        Err(diesel::result::Error::RollbackTransaction)
    });
    assert!(matches!(
        rolled_back,
        Err(diesel::result::Error::RollbackTransaction)
    ));
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_auth.revocation_job(id,tenant_id,reason,scope,state,done_at) VALUES
         (902,'{tenant_id}','host_session_revoked','{{}}','done',now()),
         (903,'{tenant_id}','host_app_suspended',
           jsonb_build_object('host_app_id','{host_id}'::uuid),'pending',NULL);",
        ))
        .unwrap();
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    owner
        .batch_execute("UPDATE mp_auth.revocation_job SET state='done' WHERE id=903")
        .unwrap();
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    for (job_id, reason) in [(902, "host_session_revoked"), (903, "host_app_suspended")] {
        let payload = tokio::time::timeout(Duration::from_secs(2), subscriber.next_payload())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let data: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(data, json!({ "job_id": job_id, "reason": reason }));
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(100), subscriber.next_payload())
            .await
            .is_err()
    );
}

/// Holds listener traffic until its next client command to reproduce a late PostgreSQL delivery.
#[cfg(feature = "redis-cache")]
async fn gate_listener_input(database_url: &str) -> (String, tokio::sync::watch::Sender<bool>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    let mut url = reqwest::Url::parse(database_url).unwrap();
    let host = url.host_str().unwrap().to_owned();
    let port = url.port().unwrap_or(5432);
    let proxy = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    url.set_host(Some("127.0.0.1")).unwrap();
    url.set_port(Some(proxy.local_addr().unwrap().port()))
        .unwrap();
    let (hold, mut held) = tokio::sync::watch::channel(false);
    let release = hold.clone();
    tokio::spawn(async move {
        let (client, _) = proxy.accept().await.unwrap();
        let postgres = TcpStream::connect((host.as_str(), port)).await.unwrap();
        let (mut read_client, mut write_client) = client.into_split();
        let (mut read_postgres, mut write_postgres) = postgres.into_split();
        let to_postgres = async move {
            let mut buffer = [0; 8192];
            loop {
                let length = read_client.read(&mut buffer).await.unwrap();
                if length == 0 {
                    break;
                }
                release.send_replace(false);
                write_postgres.write_all(&buffer[..length]).await.unwrap();
            }
        };
        let to_client = async move {
            let mut buffer = [0; 8192];
            loop {
                let length = read_postgres.read(&mut buffer).await.unwrap();
                if length == 0 || held.wait_for(|hold| !*hold).await.is_err() {
                    break;
                }
                write_client.write_all(&buffer[..length]).await.unwrap();
            }
        };
        tokio::select! {
            () = to_postgres => {}
            () = to_client => {}
        }
    });
    (url.to_string(), hold)
}

/// Forwards a committed receipt even when the listener's input is delayed past an idle socket read.
#[cfg(feature = "redis-cache")]
#[tokio::test]
async fn should_sync_listener_before_reading_a_delayed_revocation_receipt() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use serde_json::{json, Value};

    let database = pg_test_db::fresh_database_url("oauth_revocation_delayed_notification");
    let mut owner = PgConnection::establish(&database).unwrap();
    let (pool, worker_url) = worker_pool(&mut owner, &database);
    let (listener_url, hold) = gate_listener_input(&worker_url).await;
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("an isolated Redis is required");
    let namespace = Uuid::new_v4().simple().to_string();
    let cache = CacheClient::open(
        &redis_url,
        CacheKeyspace::new("test", Some(&namespace)).unwrap(),
    )
    .unwrap();
    let mut subscriber = cache
        .subscribe(mp_server::oauth_revocation::IM_REVOCATION_CHANNEL)
        .await
        .unwrap();
    let worker = OAuthRevocationWorker::new(Arc::new(FixedClock(Utc::now())))
        .with_notifications(listener_url, cache);
    let context = take_lease(&worker, &pool, "revocation-delayed-notification");
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    hold.send_replace(true);
    let tenant = Uuid::new_v4();
    owner
        .batch_execute(&format!(
            "INSERT INTO public.tenants(id,name,domain) VALUES
            ('{tenant}','Delayed notification','oauth-delayed-notification.example');
         INSERT INTO mp_auth.revocation_job(id,tenant_id,reason,scope,state,done_at)
         VALUES (904,'{tenant}','host_session_revoked','{{}}','done',now());"
        ))
        .unwrap();

    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    let payload = tokio::time::timeout(Duration::from_secs(2), subscriber.next_payload())
        .await
        .expect("a committed revocation is forwarded on this tick")
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&payload).unwrap(),
        json!({ "job_id": 904, "reason": "host_session_revoked" })
    );
}
