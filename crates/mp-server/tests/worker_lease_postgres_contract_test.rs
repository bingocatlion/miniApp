//! f2 tasks 10.1–10.3: worker lease on `mp_platform.worker_lease` — one holder wins a race, an expired lease
//! changes holder and bumps the fencing number, a lost heartbeat cancels the worker, and a stale holder's write
//! is rolled back by the fence while the new holder writes across tenants as `mp_platform_worker`.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use async_trait::async_trait;
use chrono::Utc;
use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Text};
use diesel::{QueryableByName, RunQueryDsl};
use mp_server::idempotency::store;
use mp_server::idempotency::IdempotencyKey;
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::worker::{
    lease, metrics, run_with_lease, LeaseConfig, Worker, WorkerCtx, WorkerError,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const TTL: Duration = Duration::from_secs(30);

fn pool(label: &str, size: u32) -> mp_server::db::DbPool {
    pg_test_db::fresh_pool_with_setup(label, size, "")
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

fn expire(pool: &mp_server::db::DbPool, name: &str) {
    pool.get()
        .unwrap()
        .batch_execute(&format!(
            "UPDATE mp_platform.worker_lease SET expires_at = now() - interval '1 second' WHERE name = '{name}'"
        ))
        .unwrap();
}

#[test]
fn should_grant_lease_to_one_holder_when_two_compete() {
    let pool = pool("worker_lease_race", 4);
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|holder| {
            let pool = pool.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut conn = pool.get().unwrap();
                barrier.wait();
                lease::acquire(&mut conn, "race_worker", holder, TTL).unwrap()
            })
        })
        .collect();
    let results: Vec<Option<i64>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        results.iter().filter(|r| r.is_some()).count(),
        1,
        "{results:?}"
    );
    assert!(results.contains(&Some(1)));
}

#[test]
fn expired_lease_changes_holder_and_bumps_fencing() {
    let pool = pool("worker_lease_expiry", 2);
    let mut conn = pool.get().unwrap();
    assert_eq!(
        lease::acquire(&mut conn, "exp_worker", "a", TTL).unwrap(),
        Some(1)
    );
    assert_eq!(
        lease::acquire(&mut conn, "exp_worker", "b", TTL).unwrap(),
        None,
        "live lease"
    );
    expire(&pool, "exp_worker");
    assert_eq!(
        lease::acquire(&mut conn, "exp_worker", "b", TTL).unwrap(),
        Some(2)
    );
    assert!(
        !lease::heartbeat(&mut conn, "exp_worker", "a", 1, TTL).unwrap(),
        "old holder lost it"
    );
    assert!(lease::heartbeat(&mut conn, "exp_worker", "b", 2, TTL).unwrap());
    lease::release(&mut conn, "exp_worker", "a", 1).unwrap();
    assert_eq!(
        lease::acquire(&mut conn, "exp_worker", "c", TTL).unwrap(),
        None,
        "stale release is a no-op"
    );
    lease::release(&mut conn, "exp_worker", "b", 2).unwrap();
    assert_eq!(
        lease::acquire(&mut conn, "exp_worker", "c", TTL).unwrap(),
        Some(1),
        "released row is gone"
    );
}

/// Idle worker that counts its ticks.
struct Idle {
    name: &'static str,
    ticks: Arc<AtomicUsize>,
}

#[async_trait]
impl Worker for Idle {
    fn name(&self) -> &'static str {
        self.name
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(50)
    }
    async fn tick(&self, _ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        self.ticks.fetch_add(1, Ordering::SeqCst);
        Ok(0)
    }
}

async fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..100 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_cancel_when_heartbeat_updates_zero_rows() {
    let name = "hb_loss_worker";
    let pool = pool("worker_lease_heartbeat", 4);
    let ticks = Arc::new(AtomicUsize::new(0));
    let worker = Arc::new(Idle {
        name,
        ticks: ticks.clone(),
    });
    let shutdown = CancellationToken::new();
    let config = LeaseConfig {
        ttl: Duration::from_millis(900),
        holder: "me".into(),
    };
    let task = tokio::spawn(run_with_lease(
        worker,
        pool.clone(),
        config,
        shutdown.clone(),
    ));
    wait_until("lease held", || metrics::lease_held(name) == 1).await;
    wait_until("ticking", || ticks.load(Ordering::SeqCst) > 0).await;
    // Another instance takes the lease over (e.g. after a pause longer than the TTL).
    pool.get()
        .unwrap()
        .batch_execute(&format!(
            "UPDATE mp_platform.worker_lease SET holder = 'intruder', fencing = fencing + 1, \
             expires_at = now() + interval '1 hour' WHERE name = '{name}'"
        ))
        .unwrap();
    wait_until("lease released after a failed heartbeat", || {
        metrics::lease_held(name) == 0
    })
    .await;
    let after = ticks.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        ticks.load(Ordering::SeqCst),
        after,
        "no ticks without the lease"
    );
    shutdown.cancel();
    task.await.unwrap();
    #[derive(QueryableByName)]
    struct Holder {
        #[diesel(sql_type = Text)]
        holder: String,
    }
    let h: Holder =
        diesel::sql_query("SELECT holder FROM mp_platform.worker_lease WHERE name = $1")
            .bind::<Text, _>(name)
            .get_result(&mut pool.get().unwrap())
            .unwrap();
    assert_eq!(
        h.holder, "intruder",
        "the loser does not delete the new holder's row"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_releases_the_lease() {
    let name = "shutdown_worker";
    let pool = pool("worker_lease_shutdown", 4);
    let worker = Arc::new(Idle {
        name,
        ticks: Arc::default(),
    });
    let shutdown = CancellationToken::new();
    let task = tokio::spawn(run_with_lease(
        worker,
        pool.clone(),
        LeaseConfig {
            ttl: TTL,
            holder: "me".into(),
        },
        shutdown.clone(),
    ));
    wait_until("lease held", || metrics::lease_held(name) == 1).await;
    shutdown.cancel();
    task.await.unwrap();
    assert_eq!(metrics::lease_held(name), 0);
    let mut conn = pool.get().unwrap();
    assert_eq!(
        lease::acquire(&mut conn, name, "next", TTL).unwrap(),
        Some(1),
        "row deleted on shutdown"
    );
}

fn seed_expired(pool: &mp_server::db::DbPool, tenants: &[Uuid]) {
    let mut conn = pool.get().unwrap();
    for (i, t) in tenants.iter().enumerate() {
        let key = IdempotencyKey {
            tenant_id: *t,
            surface: "tenant".into(),
            principal: format!("u:{i}"),
            request_id: Uuid::now_v7(),
        };
        TenantTx::run(&mut conn, *t, |c| {
            store::insert(
                c,
                &key,
                &[0u8; 32],
                200,
                &serde_json::json!({}),
                Utc::now() - chrono::Duration::hours(25),
            )
        })
        .unwrap();
    }
}

fn delete_expired(
    c: &mut diesel::pg::PgConnection,
) -> Result<usize, mp_server::repository::RepositoryError> {
    Ok(diesel::sql_query(
        "DELETE FROM mp_platform.idempotency_key WHERE expires_at < now() /* system */",
    )
    .execute(c)?)
}

fn idempotency_rows(pool: &mp_server::db::DbPool) -> i64 {
    diesel::sql_query("SELECT count(*) AS n FROM mp_platform.idempotency_key")
        .get_result::<Count>(&mut pool.get().unwrap())
        .unwrap()
        .n
}

fn ctx(pool: &mp_server::db::DbPool, holder: &str, fencing: i64) -> WorkerCtx {
    WorkerCtx {
        pool: pool.clone(),
        name: "fence_worker",
        domain: "platform",
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    }
}

#[test]
fn should_rollback_stale_holder_write_when_fencing_advanced() {
    let pool = pool("worker_lease_fence", 2);
    let tenants = [Uuid::from_u128(0xa1), Uuid::from_u128(0xa2)];
    seed_expired(&pool, &tenants);
    let mut conn = pool.get().unwrap();
    let a = lease::acquire(&mut conn, "fence_worker", "a", TTL)
        .unwrap()
        .unwrap();
    expire(&pool, "fence_worker");
    let b = lease::acquire(&mut conn, "fence_worker", "b", TTL)
        .unwrap()
        .unwrap();
    assert_eq!((a, b), (1, 2));

    let stale = ctx(&pool, "a", a);
    let err = stale.tx(&mut conn, delete_expired).unwrap_err();
    assert!(matches!(err, WorkerError::LeaseLost), "{err:?}");
    assert!(stale.cancel.is_cancelled(), "the stale holder stops");
    assert_eq!(idempotency_rows(&pool), 2, "stale write rolled back");

    let current = ctx(&pool, "b", b);
    let deleted = current.tx(&mut conn, delete_expired).unwrap();
    assert_eq!(
        deleted, 2,
        "mp_platform_worker deletes across tenants (p_worker_all)"
    );
    assert_eq!(idempotency_rows(&pool), 0);
    assert!(!current.cancel.is_cancelled());
}

#[test]
fn worker_transaction_runs_as_the_domain_worker_role() {
    let pool = pool("worker_lease_role", 2);
    let mut conn = pool.get().unwrap();
    let f = lease::acquire(&mut conn, "fence_worker", "w", TTL)
        .unwrap()
        .unwrap();
    #[derive(QueryableByName)]
    struct Role {
        #[diesel(sql_type = Text)]
        r: String,
    }
    let role = ctx(&pool, "w", f)
        .tx(&mut conn, |c| {
            Ok(diesel::sql_query("SELECT current_user::text AS r")
                .get_result::<Role>(c)?
                .r)
        })
        .unwrap();
    assert_eq!(role, "mp_platform_worker");
}
