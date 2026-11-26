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

/// Runs the actual worker lifecycle with idempotent hooks and unrelated queued work.
#[cfg(feature = "im")]
#[tokio::test]
async fn platform_worker_dispatches_device_ready_in_order_and_retries_only_its_kind() {
    use diesel::sql_types::BigInt;
    use mp_server::messaging::device_ready::{DeviceReady, DeviceReadyHook, DeviceReadyHooks};
    use mp_server::roles::RoleSet;
    use mp_server::worker::start_for_roles;
    use serde_json::json;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;
    use std::time::Duration;

    struct Hook {
        name: &'static str,
        calls: Arc<Mutex<Vec<(&'static str, Uuid)>>>,
        pool: mp_server::db::DbPool,
        fail_once: AtomicBool,
    }

    #[async_trait]
    impl DeviceReadyHook for Hook {
        /// Returns the stable name used by the registration order.
        fn name(&self) -> &'static str {
            self.name
        }

        /// Stores a durable idempotent effect and simulates one retry on the second hook.
        async fn on_device_ready(&self, event: &DeviceReady) -> Result<(), String> {
            assert_eq!(
                (event.app_id, event.user_id, event.device_id, event.at_ms),
                (7, 1001, 2002, 1_800_000_000_000)
            );
            self.calls
                .lock()
                .unwrap()
                .push((self.name, event.auth_session_id));
            if self.fail_once.swap(false, Ordering::SeqCst) {
                return Err("retry fixture".into());
            }
            let key = event.welcome_random_id();
            if event.auth_session_id
                == "3f2a1c9e-8b4d-4e6f-9a0b-1c2d3e4f5a6b"
                    .parse::<Uuid>()
                    .unwrap()
            {
                assert_eq!(key, 7677139582161939134);
            }
            sql_query(
                "INSERT INTO public.ready_hook_probe (tenant_id, auth_session_id, hook, random_id)
                 VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
            )
            .bind::<SqlUuid, _>(event.tenant_id)
            .bind::<SqlUuid, _>(event.auth_session_id)
            .bind::<Text, _>(self.name)
            .bind::<BigInt, _>(key)
            .execute(&mut self.pool.get().unwrap())
            .unwrap();
            Ok(())
        }
    }

    let pool = pg_test_db::fresh_pool_with_setup(
        "async_job_device_ready_hooks",
        3,
        "CREATE TABLE public.ready_hook_probe(
             tenant_id uuid NOT NULL, auth_session_id uuid NOT NULL, hook text NOT NULL,
             random_id bigint NOT NULL, PRIMARY KEY (tenant_id, auth_session_id, hook)
        )",
    );
    let tenant = Uuid::new_v4();
    let reference_login = "3f2a1c9e-8b4d-4e6f-9a0b-1c2d3e4f5a6b"
        .parse::<Uuid>()
        .unwrap();
    let second_auth = Uuid::new_v4();
    let enqueue_ready = |login: Uuid, released| {
        let mut conn = pool.get().unwrap();
        TenantTx::run_outbox(&mut conn, tenant, |tx| {
            AsyncJobWriter.enqueue(
                tx,
                NewAsyncJob {
                    kind: "im.device_ready".into(),
                    params: json!({
                        "app_id": 7, "user_id": 1001, "device_id": 2002, "at_ms": 1_800_000_000_000_i64,
                        "auth_session_id": login, "response_enqueued": released,
                        "dedup_key": format!("device_ready:7:1001:2002:{login}"),
                    }),
                    created_by: None,
                },
            )
        }).unwrap()
    };
    let held = enqueue_ready(Uuid::new_v4(), false);
    let ready = enqueue_ready(reference_login, true);
    sql_query("UPDATE mp_platform.async_job SET state='running', attempts=1 WHERE id=$1")
        .bind::<SqlUuid, _>(ready)
        .execute(&mut pool.get().unwrap())
        .unwrap();
    let other_pending = enqueue(&pool);
    let other_running = enqueue(&pool);
    sql_query("UPDATE mp_platform.async_job SET state='running', attempts=2 WHERE id=$1")
        .bind::<SqlUuid, _>(other_running)
        .execute(&mut pool.get().unwrap())
        .unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = DeviceReadyHooks::default();
    for (name, fails) in [("welcome", false), ("follow-up", true)] {
        let hook: Arc<dyn DeviceReadyHook> = Arc::new(Hook {
            name,
            calls: calls.clone(),
            pool: pool.clone(),
            fail_once: AtomicBool::new(fails),
        });
        hooks.register_device_ready_hook(hook.clone()).unwrap();
        assert!(hooks.register_device_ready_hook(hook).is_err());
    }
    let selected: Vec<Arc<dyn Worker>> = vec![Arc::new(hooks.into_worker())];
    let shutdown = CancellationToken::new();
    assert!(start_for_roles(
        &RoleSet::parse("im").unwrap(),
        &selected,
        pool.clone(),
        shutdown.clone()
    )
    .is_empty());
    let handles = start_for_roles(
        &RoleSet::parse("worker").unwrap(),
        &selected,
        pool.clone(),
        shutdown.clone(),
    );
    assert_eq!(handles.len(), 1);
    let wait_done = |id| {
        let pool = pool.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                while row(&pool, id).state != "done" {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the worker must finish the released authorization");
        }
    };
    wait_done(ready).await;
    assert_eq!(row(&pool, ready).attempts, 3);
    assert_eq!(
        *calls.lock().unwrap(),
        [
            ("welcome", reference_login),
            ("follow-up", reference_login),
            ("welcome", reference_login),
            ("follow-up", reference_login)
        ]
    );
    let another = enqueue_ready(second_auth, true);
    wait_done(another).await;
    assert_eq!(row(&pool, another).attempts, 1);
    assert_eq!(
        &calls.lock().unwrap()[4..],
        [("welcome", second_auth), ("follow-up", second_auth)]
    );
    assert_eq!(row(&pool, held).attempts, 0);
    assert_eq!(row(&pool, other_pending).attempts, 0);
    let unrelated = row(&pool, other_running);
    assert_eq!(
        (unrelated.state.as_str(), unrelated.attempts),
        ("running", 2)
    );
    shutdown.cancel();
    for handle in handles {
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .unwrap()
            .unwrap();
    }

    #[derive(QueryableByName)]
    struct Effects {
        #[diesel(sql_type = BigInt)]
        count: i64,
        #[diesel(sql_type = BigInt)]
        welcome_keys: i64,
    }
    let effects = sql_query(
        "SELECT count(*) AS count, count(DISTINCT random_id) FILTER (WHERE hook = 'welcome') AS welcome_keys
         FROM public.ready_hook_probe WHERE tenant_id = $1",
    ).bind::<SqlUuid, _>(tenant).get_result::<Effects>(&mut pool.get().unwrap()).unwrap();
    assert_eq!((effects.count, effects.welcome_keys), (4, 2));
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
