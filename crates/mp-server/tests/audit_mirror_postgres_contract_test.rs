//! PostgreSQL contract for transactional audit mirroring.

#[path = "support/fixture_proxy.rs"]
mod fixture_proxy;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_types::{BigInt, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
};
use mp_server::{
    async_job::{AsyncJob, AsyncJobHandler, AsyncJobRunner},
    audit::{AuditDetails, AuditEntry, AuditMirrorTarget, AuditMirrorWorker, AuditWriter},
    config::AuditConfig,
    monitoring::SystemMetrics,
    repository::{diesel_impl::TenantTx, RepositoryError},
    worker::{lease, Worker, WorkerCtx},
};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Builds the same kind of entry an identity domain would append with a role change.
fn audit_entry() -> AuditEntry {
    AuditEntry {
        surface: "console".into(),
        actor_kind: "user".into(),
        actor_id: "42".into(),
        action: "role.grant".into(),
        resource_ref: "role:editor".into(),
        created_at: chrono::Utc::now(),
        details: AuditDetails::Admin {
            request_id: Uuid::from_u128(42),
            before: json!({"role": "viewer"}),
            after: json!({"role": "editor", "access_token": "fixture-sensitive"}),
        },
    }
}

/// Acquires the same leased context the application uses for an audit mirror worker.
fn mirror_context(pool: mp_server::db::DbPool, worker: &impl Worker) -> WorkerCtx {
    let holder = "audit-mirror-fixture";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    WorkerCtx {
        pool,
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    }
}

/// Reads the externally exposed Quickwit mirror failure counter.
async fn quickwit_failures() -> u64 {
    let metrics = SystemMetrics::default().metrics_endpoint().await;
    let bytes = actix_web::body::to_bytes(metrics.into_body())
        .await
        .unwrap();
    String::from_utf8_lossy(&bytes)
        .lines()
        .find_map(|line| line.strip_prefix("mp_audit_mirror_failures_total{backend=\"quickwit\"} "))
        .map_or(0, |value| value.parse().unwrap())
}

/// An out-of-service or rejecting Quickwit instance does not undo business writes.
#[actix_web::test]
async fn should_retry_the_same_committed_audit_when_quickwit_recovers() {
    use actix_web::{web, App, HttpResponse, HttpServer};
    use std::{
        net::TcpListener,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Mutex,
        },
    };

    // given
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let state = web::Data::new((AtomicUsize::new(0), Mutex::new(Vec::<Value>::new())));
    let handler_state = state.clone();
    let server = HttpServer::new(move || {
        App::new().app_data(handler_state.clone()).route(
            "/api/v1/audit-logs/ingest",
            web::post().to(|state: web::Data<(AtomicUsize, Mutex<Vec<Value>>)>, body: String| async move {
                let mode = state.get_ref().0.load(Ordering::Relaxed);
                if mode == 0 {
                    return HttpResponse::ServiceUnavailable().finish();
                }
                if mode == 1 {
                    return HttpResponse::Ok().json(json!({"num_docs_for_processing": 1, "num_ingested_docs": 0, "num_rejected_docs": 1}));
                }
                state.get_ref().1.lock().unwrap().push(serde_json::from_str(&body).unwrap());
                HttpResponse::Ok().json(json!({"num_docs_for_processing": 1, "num_ingested_docs": 1, "num_rejected_docs": 0}))
            }),
        )
    })
    .workers(1)
    .listen(listener).unwrap().run();
    let handle = server.handle();
    let task = actix_web::rt::spawn(server);
    let mut config = AuditConfig {
        enabled: true,
        backend: "quickwit".into(),
        ..Default::default()
    };
    config.quickwit.url = format!("http://{address}");
    config.quickwit.index = "audit-logs".into();
    let worker = AuditMirrorWorker::from_config(&config).unwrap().unwrap();
    let pool = pg_test_db::fresh_pool("audit_mirror_quickwit", 2);
    let tenant = Uuid::from_u128(29);
    let mut conn = pool.get().unwrap();
    conn.batch_execute("SET ROLE mp_identity_app").unwrap();
    TenantTx::run_outbox(&mut conn, tenant, |tx| {
        AuditWriter.write_in_with_mirror(tx, audit_entry(), AuditMirrorTarget::Quickwit)
    })
    .unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    drop(conn);
    let ctx = mirror_context(pool.clone(), &worker);
    let initial = quickwit_failures().await;

    // when
    for mode in [0, 1] {
        state.get_ref().0.store(mode, Ordering::Relaxed);
        worker.tick(&ctx).await.unwrap();
        let job: JsonRow = diesel::sql_query(
            "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind='audit.mirror'",
        )
        .get_result(&mut pool.get().unwrap())
        .unwrap();
        assert_eq!(job.value["state"], "pending");
        assert_eq!(job.value["attempts"], mode + 1);
        assert!(job.value["params"]["next_attempt_at"].is_string());
        assert_eq!(quickwit_failures().await, initial + mode as u64 + 1);
        assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
        // Move just this isolated fixture's retry timestamp into the past.
        diesel::sql_query("UPDATE mp_platform.async_job SET params=params-'next_attempt_at' WHERE kind='audit.mirror'")
            .execute(&mut pool.get().unwrap()).unwrap();
    }
    state.get_ref().0.store(2, Ordering::Relaxed);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);

    // then
    handle.stop(false).await;
    task.await.unwrap().unwrap();
    let source: JsonRow =
        diesel::sql_query("SELECT to_jsonb(a) AS value FROM mp_audit.audit_log a")
            .get_result(&mut pool.get().unwrap())
            .unwrap();
    let rows = state.get_ref().1.lock().unwrap();
    let [mirrored] = rows.as_slice() else {
        panic!("expected one acknowledged mirror")
    };
    assert_eq!(mirrored["tenant_id"], json!(tenant));
    assert_eq!(mirrored["details"], source.value);
    let queue = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind='audit.mirror'",
    )
    .load::<JsonRow>(&mut pool.get().unwrap())
    .unwrap();
    assert!(queue.is_empty());
}

/// Persists the canonical PostgreSQL row to JSONL before clearing the file job.
#[tokio::test]
async fn should_write_the_canonical_row_when_a_file_mirror_is_configured() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("audit.jsonl");
    let mut config = AuditConfig {
        enabled: true,
        backend: "file".into(),
        ..Default::default()
    };
    config.file.path = path.to_str().unwrap().into();
    let worker = AuditMirrorWorker::from_config(&config).unwrap().unwrap();
    let pool = pg_test_db::fresh_pool("audit_file_mirror", 1);
    let mut conn = pool.get().unwrap();
    TenantTx::run_outbox(&mut conn, Uuid::from_u128(30), |tx| {
        AuditWriter.write_in_with_mirror(tx, audit_entry(), AuditMirrorTarget::File)
    })
    .unwrap();
    drop(conn);

    let ctx = mirror_context(pool.clone(), &worker);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    let source: JsonRow =
        diesel::sql_query("SELECT to_jsonb(a) AS value FROM mp_audit.audit_log a")
            .get_result(&mut pool.get().unwrap())
            .unwrap();
    let line: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(line, source.value);
}

/// Confirms a committed audit survives a real Quickwit transport outage and is indexed after repair.
#[tokio::test]
#[ignore = "requires a disposable Quickwit node at MP_TEST_QUICKWIT_URL"]
async fn should_find_the_canonical_row_in_the_native_quickwit_index() {
    let endpoint = std::env::var("MP_TEST_QUICKWIT_URL").expect("isolated Quickwit fixture");
    let url = reqwest::Url::parse(&endpoint).unwrap();
    let upstream = url.socket_addrs(|| None).unwrap()[0];
    assert!(upstream.ip().is_loopback());
    let proxy = fixture_proxy::FixtureProxy::start(upstream).await;
    let address = proxy.address;
    let mirror_url = format!("http://{address}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    client
        .get(format!("{mirror_url}/health/readyz"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    proxy.stop().await;

    let tenant = Uuid::from_u128(31);
    let pool = pg_test_db::fresh_pool("audit_native_quickwit", 1);
    let mut connection = pool.get().unwrap();
    connection
        .batch_execute("SET ROLE mp_identity_app")
        .unwrap();
    TenantTx::run_outbox(&mut connection, tenant, |tx| {
        AuditWriter.write_in_with_mirror(tx, audit_entry(), AuditMirrorTarget::Quickwit)
    })
    .unwrap();
    connection.batch_execute("RESET ROLE").unwrap();
    drop(connection);
    let mut config = AuditConfig {
        enabled: true,
        backend: "quickwit".into(),
        ..Default::default()
    };
    config.quickwit.url = mirror_url;
    config.quickwit.index = format!("audit-{}", std::process::id());
    let worker = AuditMirrorWorker::from_config(&config).unwrap().unwrap();
    let ctx = mirror_context(pool.clone(), &worker);
    let before = quickwit_failures().await;
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    let after = quickwit_failures().await;
    assert!(after > before);
    let retry: JsonRow = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind='audit.mirror'",
    )
    .get_result(&mut pool.get().unwrap())
    .unwrap();
    assert_eq!(retry.value["state"], "pending");
    assert_eq!(retry.value["attempts"], 1);
    assert!(retry.value["params"]["next_attempt_at"].is_string());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    eprintln!("mp_audit_mirror_failures_total{{backend=\"quickwit\"}}: {before} -> {after}");

    let proxy = fixture_proxy::FixtureProxy::start_at(address, upstream).await;
    let search = format!(
        "{}/api/v1/{}/search",
        config.quickwit.url, config.quickwit.index
    );
    let result = tokio::time::timeout(Duration::from_secs(25), async {
        let mut interval = tokio::time::interval(Duration::from_millis(400));
        loop {
            interval.tick().await;
            worker.tick(&ctx).await.unwrap();
            let result = client
                .get(&search)
                .query(&[("query", "*")])
                .send()
                .await
                .unwrap();
            if result.status().is_success() {
                let result: Value = result.json().await.unwrap();
                if let Some(row) = result["hits"].as_array().and_then(|hits| hits.first()) {
                    break row.clone();
                }
            }
        }
    })
    .await
    .expect("native Quickwit indexed the committed audit mirror");
    let source: JsonRow =
        diesel::sql_query("SELECT to_jsonb(a) AS value FROM mp_audit.audit_log a")
            .get_result(&mut pool.get().unwrap())
            .unwrap();
    let mut mirrored = result["details"].clone();
    let mut canonical = source.value;
    // Quickwit renders UTC offsets as Z, so compare the instant and the remaining fields separately.
    let timestamp = |record: &mut Value| {
        let value = record
            .as_object_mut()
            .unwrap()
            .remove("created_at")
            .unwrap();
        serde_json::from_value::<chrono::DateTime<chrono::Utc>>(value).unwrap()
    };
    assert_eq!(timestamp(&mut mirrored), timestamp(&mut canonical));
    assert_eq!(mirrored, canonical);
    assert_eq!(result["tenant_id"], json!(tenant));
    let queue = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind='audit.mirror'",
    )
    .load::<JsonRow>(&mut pool.get().unwrap())
    .unwrap();
    assert!(queue.is_empty());
    proxy.stop().await;
}

#[derive(QueryableByName)]
struct JsonRow {
    #[diesel(sql_type = Jsonb)]
    value: Value,
}

/// Mirror work is atomic with the authoritative row and stores only its identity.
#[test]
fn should_enqueue_only_committed_audit_rows_for_the_configured_mirror() {
    // given
    let pool = pg_test_db::fresh_pool("audit_mirror_atomic", 1);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(27);
    conn.batch_execute("SET ROLE mp_identity_app").unwrap();

    // when
    let rollback = TenantTx::run_outbox(&mut conn, tenant, |tx| {
        AuditWriter.write_in_with_mirror(tx, audit_entry(), AuditMirrorTarget::File)?;
        Err::<(), _>(RepositoryError::Validation("fixture rollback".into()))
    });
    assert!(
        matches!(rollback, Err(RepositoryError::Validation(ref why)) if why == "fixture rollback")
    );
    TenantTx::run_outbox(&mut conn, tenant, |tx| {
        AuditWriter.write_in_with_mirror(tx, audit_entry(), AuditMirrorTarget::Quickwit)
    })
    .unwrap();

    // then
    conn.batch_execute("RESET ROLE").unwrap();
    let audit = diesel::sql_query("SELECT to_jsonb(a) AS value FROM mp_audit.audit_log a")
        .load::<JsonRow>(&mut conn)
        .unwrap();
    let jobs = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind = 'audit.mirror'",
    )
    .load::<JsonRow>(&mut conn)
    .unwrap();
    let [audit] = audit.as_slice() else {
        panic!("expected one committed audit row")
    };
    let [job] = jobs.as_slice() else {
        panic!("expected one committed mirror job")
    };
    assert_eq!(audit.value["tenant_id"], json!(tenant));
    assert_eq!(audit.value["after"]["access_token"], "[REDACTED]");
    assert_eq!(job.value["tenant_id"], json!(tenant));
    assert_eq!(job.value["state"], "pending");
    assert_eq!(job.value["params"]["backend"], "quickwit");
    assert_eq!(job.value["params"]["audit_id"], audit.value["id"]);
    assert_eq!(
        job.value["params"]["audit_created_at"],
        audit.value["created_at"]
    );
    assert!(job.value["params"].get("record").is_none());
}

/// Writers can queue only an existing row of the tenant pinned to the transaction.
#[test]
fn should_reject_audit_mirror_admission_outside_the_source_tenant() {
    // given
    let pool = pg_test_db::fresh_pool("audit_mirror_tenant", 1);
    let mut conn = pool.get().unwrap();
    let source_tenant = Uuid::from_u128(13);
    let other_tenant = Uuid::from_u128(14);
    conn.batch_execute("SET ROLE mp_identity_app").unwrap();
    TenantTx::run_outbox(&mut conn, source_tenant, |tx| {
        AuditWriter.write_in(tx, audit_entry())
    })
    .unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    let row: JsonRow = diesel::sql_query("SELECT to_jsonb(a) AS value FROM mp_audit.audit_log a")
        .get_result(&mut conn)
        .unwrap();
    let audit_id = row.value["id"].as_i64().unwrap();
    let created_at: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(row.value["created_at"].clone()).unwrap();

    // when
    conn.batch_execute("SET ROLE mp_identity_app").unwrap();
    for (scope, requested, backend, expected) in [
        (other_tenant, source_tenant, "file", "current tenant"),
        (other_tenant, other_tenant, "file", "current tenant"),
        (
            source_tenant,
            source_tenant,
            "invalid",
            "invalid audit mirror backend",
        ),
    ] {
        let result = TenantTx::run(&mut conn, scope, |conn| {
            diesel::sql_query("SELECT mp_audit.enqueue_mirror($1, $2, $3, $4)")
                .bind::<SqlUuid, _>(requested)
                .bind::<BigInt, _>(audit_id)
                .bind::<Timestamptz, _>(created_at)
                .bind::<Text, _>(backend)
                .execute(conn)?;
            Ok(())
        });
        assert!(
            matches!(result, Err(RepositoryError::Query(ref e)) if e.contains(expected)),
            "{result:?}"
        );
    }

    // then
    conn.batch_execute("RESET ROLE").unwrap();
    let jobs = diesel::sql_query("SELECT to_jsonb(j) AS value FROM mp_platform.async_job j")
        .load::<JsonRow>(&mut conn)
        .unwrap();
    assert!(jobs.is_empty());
}

struct UnexpectedJob;

#[async_trait::async_trait]
impl AsyncJobHandler for UnexpectedJob {
    /// Ordinary async handlers should never receive an audit mirror intent.
    async fn execute(&self, job: AsyncJob) -> Result<Option<String>, String> {
        panic!("ordinary handler received {}", job.kind);
    }
}

/// A queued mirror survives polling by the ordinary job runner.
#[tokio::test]
async fn should_leave_audit_mirror_jobs_untouched_when_the_ordinary_runner_ticks() {
    // given
    let pool = pg_test_db::fresh_pool("audit_mirror_runner_ownership", 1);
    let mut conn = pool.get().unwrap();
    TenantTx::run_outbox(&mut conn, Uuid::from_u128(11), |tx| {
        AuditWriter.write_in_with_mirror(tx, audit_entry(), AuditMirrorTarget::File)
    })
    .unwrap();
    let worker = AsyncJobRunner::new(Arc::new(UnexpectedJob));
    let holder = "audit-mirror-ordinary-runner";
    let fencing = lease::acquire(&mut conn, worker.name(), holder, Duration::from_secs(30))
        .unwrap()
        .unwrap();
    drop(conn);
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    };

    // when
    let handled = worker.tick(&ctx).await.unwrap();

    // then
    assert_eq!(handled, 0);
    let job: JsonRow = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind = 'audit.mirror'",
    )
    .get_result(&mut pool.get().unwrap())
    .unwrap();
    assert_eq!(job.value["state"], "pending");
    assert_eq!(job.value["attempts"], 0);
}
