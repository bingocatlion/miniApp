//! f2 tasks 10.4–10.5: worker scheduling on a paused tokio clock — full batches run back to back, an empty or
//! partial batch sleeps `interval`, errors back off 1 s → 30 s and count `mp_worker_tick_errors_total`, cancel
//! waits for the running tick at most 30 s; and `MP_ROLE` selects which workers start.

use async_trait::async_trait;
use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::roles::{RoleSet, BACKGROUND_WORKERS, IM_PUSH_WORKER};
use mp_server::worker::{
    metrics, select_for_roles, tick_loop, Worker, WorkerCtx, WorkerError, DRAIN_TIMEOUT,
};
use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const INTERVAL: Duration = Duration::from_secs(60);

/// Pool that never connects (the scheduler under test does not touch the database).
fn lazy_pool() -> mp_server::db::DbPool {
    Pool::builder()
        .max_size(1)
        .build_unchecked(ConnectionManager::new(
            "postgres://unused@127.0.0.1:1/unused",
        ))
}

fn ctx(name: &'static str) -> WorkerCtx {
    WorkerCtx {
        pool: lazy_pool(),
        name,
        domain: "platform",
        holder: "h".into(),
        fencing: 1,
        cancel: CancellationToken::new(),
    }
}

/// Worker answering scripted results and recording when each tick started.
struct Scripted {
    name: &'static str,
    results: Mutex<Vec<Result<usize, String>>>,
    at: Mutex<Vec<Instant>>,
    cancel: CancellationToken,
}

impl Scripted {
    fn new(
        name: &'static str,
        results: Vec<Result<usize, String>>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            name,
            results: Mutex::new(results.into_iter().rev().collect()),
            at: Mutex::new(Vec::new()),
            cancel,
        }
    }

    /// Seconds from the first tick to each tick.
    fn offsets(&self) -> Vec<u64> {
        let at = self.at.lock();
        at.iter().map(|t| (*t - at[0]).as_secs()).collect()
    }
}

#[async_trait]
impl Worker for Scripted {
    fn name(&self) -> &'static str {
        self.name
    }
    fn interval(&self) -> Duration {
        INTERVAL
    }
    async fn tick(&self, _ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        self.at.lock().push(Instant::now());
        match self.results.lock().pop() {
            Some(Ok(n)) => Ok(n),
            Some(Err(e)) => Err(WorkerError::Other(e)),
            None => {
                self.cancel.cancel();
                Ok(0)
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn should_run_full_batches_back_to_back_and_sleep_after_a_partial_one() {
    // 2500 pending rows, batch 1000: three rounds at once, then the idle interval.
    let c = ctx("sched_batches");
    let w = Scripted::new(
        "sched_batches",
        vec![Ok(1000), Ok(1000), Ok(500), Ok(0)],
        c.cancel.clone(),
    );
    tick_loop(&w, &c).await;
    assert_eq!(w.offsets(), vec![0, 0, 0, 60, 120]);
}

#[tokio::test(start_paused = true)]
async fn should_back_off_one_to_thirty_seconds_after_six_failures() {
    let c = ctx("sched_backoff");
    let fail = || Err("db down".to_string());
    let w = Scripted::new(
        "sched_backoff",
        vec![fail(), fail(), fail(), fail(), fail(), fail(), Ok(0)],
        c.cancel.clone(),
    );
    tick_loop(&w, &c).await;
    // Delays 1, 2, 4, 8, 16, 30 s between the failures, then the idle interval after the success.
    assert_eq!(w.offsets(), vec![0, 1, 3, 7, 15, 31, 61, 121]);
    assert_eq!(metrics::tick_errors_total("sched_backoff"), 6);
}

#[tokio::test(start_paused = true)]
async fn success_resets_the_back_off() {
    let c = ctx("sched_reset");
    let fail = || Err("x".to_string());
    let w = Scripted::new(
        "sched_reset",
        vec![fail(), fail(), Ok(1000), fail()],
        c.cancel.clone(),
    );
    tick_loop(&w, &c).await;
    assert_eq!(w.offsets(), vec![0, 1, 3, 3, 4]);
}

#[tokio::test(start_paused = true)]
async fn lease_lost_stops_the_loop_and_cancels() {
    struct Lost;
    #[async_trait]
    impl Worker for Lost {
        fn name(&self) -> &'static str {
            "sched_lost"
        }
        fn interval(&self) -> Duration {
            INTERVAL
        }
        async fn tick(&self, _ctx: &WorkerCtx) -> Result<usize, WorkerError> {
            Err(WorkerError::LeaseLost)
        }
    }
    let c = ctx("sched_lost");
    tick_loop(&Lost, &c).await;
    assert!(c.cancel.is_cancelled());
    assert_eq!(
        metrics::tick_errors_total("sched_lost"),
        0,
        "a lost lease is not a tick error"
    );
}

#[tokio::test(start_paused = true)]
async fn cancel_waits_for_the_running_tick_at_most_thirty_seconds() {
    struct Stuck;
    #[async_trait]
    impl Worker for Stuck {
        fn name(&self) -> &'static str {
            "sched_stuck"
        }
        fn interval(&self) -> Duration {
            INTERVAL
        }
        async fn tick(&self, _ctx: &WorkerCtx) -> Result<usize, WorkerError> {
            std::future::pending().await
        }
    }
    let c = ctx("sched_stuck");
    let cancel = c.cancel.clone();
    let start = Instant::now();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cancel.cancel();
    });
    tick_loop(&Stuck, &c).await;
    assert_eq!(start.elapsed(), Duration::from_secs(5) + DRAIN_TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn cancel_during_idle_sleep_returns_at_once() {
    let c = ctx("sched_idle");
    let w = Scripted::new("sched_idle", vec![Ok(0), Ok(0)], CancellationToken::new());
    let cancel = c.cancel.clone();
    let start = Instant::now();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        cancel.cancel();
    });
    tick_loop(&w, &c).await;
    assert_eq!(start.elapsed(), Duration::from_secs(10));
    assert_eq!(w.offsets(), vec![0]);
}

/// Worker that only has a name.
struct Named(&'static str);

#[async_trait]
impl Worker for Named {
    fn name(&self) -> &'static str {
        self.0
    }
    fn interval(&self) -> Duration {
        INTERVAL
    }
    async fn tick(&self, _ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        Ok(0)
    }
}

fn all_workers() -> Vec<Arc<dyn Worker>> {
    BACKGROUND_WORKERS
        .iter()
        .chain([IM_PUSH_WORKER].iter())
        .map(|n| Arc::new(Named(n)) as Arc<dyn Worker>)
        .collect()
}

fn selected(role: &str) -> BTreeSet<&'static str> {
    let roles = RoleSet::parse(role).unwrap();
    select_for_roles(&roles, &all_workers())
        .iter()
        .map(|w| w.name())
        .collect()
}

#[test]
fn should_start_no_worker_when_role_is_api() {
    assert!(selected("api").is_empty());
}

#[test]
fn should_start_all_platform_workers_when_role_is_worker() {
    let expected: BTreeSet<&str> = BACKGROUND_WORKERS.iter().copied().collect();
    assert_eq!(selected("worker"), expected);
    let mut all = expected.clone();
    all.insert(IM_PUSH_WORKER);
    assert_eq!(selected("all"), all, "all also runs the IM push worker");
}

#[test]
fn auth_role_runs_only_signing_key_rotation() {
    assert_eq!(selected("auth"), BTreeSet::from(["signing_key_rotation"]));
    assert_eq!(
        selected("api,auth"),
        BTreeSet::from(["signing_key_rotation"])
    );
}
