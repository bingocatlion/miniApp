#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use async_trait::async_trait;
use diesel::sql_types::{Integer, Text, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use mp_server::async_job::{
    AsyncJob, AsyncJobHandler, AsyncJobRunner, AsyncJobWriter, NewAsyncJob,
};
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::worker::{lease, Worker, WorkerCtx};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(QueryableByName)]
struct JobRow {
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Integer)]
    attempts: i32,
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    result_ref: Option<String>,
}

struct TestHandler {
    failures: usize,
    calls: AtomicUsize,
}

#[async_trait]
impl AsyncJobHandler for TestHandler {
    async fn execute(&self, _job: AsyncJob) -> Result<Option<String>, String> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call < self.failures {
            Err("synthetic failure".to_owned())
        } else {
            Ok(Some("result://done".to_owned()))
        }
    }
}

fn setup(
    label: &str,
    handler: Arc<TestHandler>,
) -> (mp_server::db::DbPool, WorkerCtx, AsyncJobRunner) {
    let pool = pg_test_db::fresh_pool_with_setup(label, 1, "");
    let mut conn = pool.get().unwrap();
    let fencing = lease::acquire(
        &mut conn,
        "async_job_runner",
        "test-holder",
        std::time::Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: "async_job_runner",
        domain: "platform",
        holder: "test-holder".into(),
        fencing,
        cancel: CancellationToken::new(),
    };
    (pool, ctx, AsyncJobRunner::new(handler))
}

fn enqueue(pool: &mp_server::db::DbPool) -> Uuid {
    let tenant = Uuid::new_v4();
    let mut conn = pool.get().unwrap();
    TenantTx::run_outbox(&mut conn, tenant, |tx| {
        AsyncJobWriter.enqueue(
            tx,
            NewAsyncJob {
                kind: "test.job".into(),
                params: serde_json::json!({"key":"value"}),
                created_by: None,
            },
        )
    })
    .unwrap()
}

fn row(pool: &mp_server::db::DbPool, id: Uuid) -> JobRow {
    sql_query("SELECT state, attempts, result_ref FROM mp_platform.async_job WHERE id=$1")
        .bind::<SqlUuid, _>(id)
        .get_result(&mut pool.get().unwrap())
        .unwrap()
}

/// Keeps a DeviceReady job held while a sync response is outstanding, then prioritizes it when released.
#[tokio::test]
async fn async_job_runner_waits_for_the_device_ready_response() {
    let handler = Arc::new(TestHandler {
        failures: 0,
        calls: AtomicUsize::new(0),
    });
    let (pool, ctx, runner) = setup("async_job_im_device_ready", handler.clone());
    let runner = runner.with_batch_limit(1);
    let held = {
        let tenant = Uuid::new_v4();
        let mut conn = pool.get().unwrap();
        TenantTx::run_outbox(&mut conn, tenant, |tx| {
            AsyncJobWriter.enqueue(
                tx,
                NewAsyncJob {
                    kind: "im.device_ready".into(),
                    params: serde_json::json!({"response_enqueued": false}),
                    created_by: None,
                },
            )
        })
        .unwrap()
    };
    assert_eq!(runner.tick(&ctx).await.unwrap(), 0);
    assert_eq!(row(&pool, held).attempts, 0);
    assert_eq!(handler.calls.load(Ordering::SeqCst), 0);
    let ordinary = enqueue(&pool);
    sql_query(
        "UPDATE mp_platform.async_job SET created_at = now() - interval '1 minute' WHERE id = $1",
    )
    .bind::<SqlUuid, _>(ordinary)
    .execute(&mut pool.get().unwrap())
    .unwrap();
    sql_query(
        "UPDATE mp_platform.async_job SET params = jsonb_set(params, '{response_enqueued}', 'true'::jsonb)
         WHERE id = $1",
    )
    .bind::<SqlUuid, _>(held)
    .execute(&mut pool.get().unwrap())
    .unwrap();
    assert_eq!(runner.tick(&ctx).await.unwrap(), 1);
    assert_eq!(row(&pool, held).state, "done");
    assert_eq!(row(&pool, ordinary).state, "pending");
}

#[tokio::test]
async fn async_job_runner_marks_successful_job_done_with_result_reference() {
    let handler = Arc::new(TestHandler {
        failures: 0,
        calls: AtomicUsize::new(0),
    });
    let (pool, ctx, runner) = setup("async_job_success", handler);
    let id = enqueue(&pool);
    runner.tick(&ctx).await.unwrap();
    let job = row(&pool, id);
    assert_eq!(job.state, "done");
    assert_eq!(job.attempts, 1);
    assert_eq!(job.result_ref.as_deref(), Some("result://done"));
}

#[tokio::test]
async fn async_job_runner_fails_after_three_handler_failures() {
    let handler = Arc::new(TestHandler {
        failures: 3,
        calls: AtomicUsize::new(0),
    });
    let (pool, ctx, runner) = setup("async_job_failure", handler.clone());
    let id = enqueue(&pool);
    for _ in 0..3 {
        runner.tick(&ctx).await.unwrap();
    }
    let job = row(&pool, id);
    assert_eq!(job.state, "failed");
    assert_eq!(job.attempts, 3);
    assert_eq!(handler.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn async_job_runner_recovers_running_job_after_worker_restarts() {
    let first = Arc::new(TestHandler {
        failures: 0,
        calls: AtomicUsize::new(0),
    });
    let (pool, ctx, runner) = setup("async_job_recovery", first);
    let id = enqueue(&pool);
    sql_query("UPDATE mp_platform.async_job SET state='running', attempts=1 WHERE id=$1")
        .bind::<SqlUuid, _>(id)
        .execute(&mut pool.get().unwrap())
        .unwrap();
    let replacement = AsyncJobRunner::new(Arc::new(TestHandler {
        failures: 0,
        calls: AtomicUsize::new(0),
    }));
    replacement.tick(&ctx).await.unwrap();
    let job = row(&pool, id);
    assert_eq!(job.state, "done");
    assert_eq!(job.attempts, 2);
    assert_eq!(runner.name(), "async_job_runner");
}
