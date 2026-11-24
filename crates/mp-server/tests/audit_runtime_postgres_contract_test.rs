//! Server audit configuration keeps PostgreSQL authoritative while Quickwit is offline.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{connection::SimpleConnection, prelude::*, sql_types::Jsonb};
use mp_server::{
    audit::{
        AuditAction, AuditDetails, AuditEntry, AuditLog, AuditLogManager, AuditLogQuery,
        AuditMirrorWorker,
    },
    config::{get_config, init_config, AppConfig},
    db::DbPool,
    monitoring::SystemMetrics,
    repository::diesel_impl::TenantTx,
    worker::{lease, Worker, WorkerCtx},
};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(QueryableByName)]
struct StoredAudit {
    #[diesel(sql_type = Jsonb)]
    value: Value,
}

/// Provides distinct login roles for the API, mirror worker and fixture inspector.
fn runtime_fixture() -> (PgConnection, DbPool, DbPool) {
    let url = pg_test_db::fresh_database_url("audit_runtime_authority");
    let mut admin = PgConnection::establish(&url).unwrap();
    admin
        .batch_execute(
            "DO $$ BEGIN CREATE ROLE mp_audit_runtime_contract LOGIN;
         EXCEPTION WHEN duplicate_object THEN NULL; END $$;
         DO $$ BEGIN CREATE ROLE mp_audit_worker_runtime_contract LOGIN;
         EXCEPTION WHEN duplicate_object THEN NULL; END $$;
         GRANT mp_audit_app TO mp_audit_runtime_contract;
         GRANT mp_platform_worker, mp_audit_worker TO mp_audit_worker_runtime_contract;",
        )
        .unwrap();
    let pool_for = |role| {
        let mut runtime = reqwest::Url::parse(&url).unwrap();
        runtime.set_username(role).unwrap();
        runtime.set_password(None).unwrap();
        DbPool::builder()
            .max_size(2)
            .build(diesel::r2d2::ConnectionManager::new(runtime.as_str()))
            .unwrap()
    };
    (
        admin,
        pool_for("mp_audit_runtime_contract"),
        pool_for("mp_audit_worker_runtime_contract"),
    )
}

/// Reads the public mirror failure counter for this test process.
async fn quickwit_failures() -> u64 {
    let response = SystemMetrics::default().metrics_endpoint().await;
    let metrics = actix_web::body::to_bytes(response.into_body())
        .await
        .unwrap();
    String::from_utf8_lossy(&metrics)
        .lines()
        .find_map(|line| line.strip_prefix("mp_audit_mirror_failures_total{backend=\"quickwit\"} "))
        .map_or(0, |value| value.parse().unwrap())
}

/// The production startup entry point keeps writing and reporting ready with a failed mirror.
#[tokio::test]
async fn should_keep_postgres_authoritative_when_the_configured_mirror_is_down() {
    // given
    let directory = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        directory.path(),
        &HashMap::from([
            ("AUDIT_BACKEND".into(), "quickwit".into()),
            (
                "APP__AUDIT__QUICKWIT__URL".into(),
                "http://127.0.0.1:1".into(),
            ),
            ("APP__AUDIT__QUICKWIT__BATCH_SIZE".into(), "1".into()),
        ]),
    )
    .unwrap();
    assert!(init_config(config));
    let (mut admin, pool, worker_pool) = runtime_fixture();

    // when
    let audit = AuditLogManager::new(Some(pool.clone()))
        .await
        .expect("secondary is not required at startup");
    assert!(
        audit.is_enabled(),
        "AUDIT_BACKEND must enable database-backed audit"
    );
    audit.health_check().await.expect("PostgreSQL is healthy");
    let tenant = Uuid::from_u128(32);
    audit
        .log(
            AuditLog::new(tenant, 42, AuditAction::Update, "settings".into(), None)
                .with_details(json!({"secret": "fixture-sensitive"})),
        )
        .await;

    // then
    let record = tokio::time::timeout(Duration::from_secs(3), async {
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        loop {
            tick.tick().await;
            let row = diesel::sql_query(
                "SELECT jsonb_build_object('audit', to_jsonb(a), 'job', to_jsonb(j)) AS value
                 FROM mp_audit.audit_log a JOIN mp_platform.async_job j
                   ON j.tenant_id = a.tenant_id AND (j.params->>'audit_id')::bigint = a.id
                 WHERE j.kind='audit.mirror'",
            )
            .get_result::<StoredAudit>(&mut admin)
            .optional()
            .unwrap();
            if let Some(row) = row {
                break row.value;
            }
        }
    })
    .await
    .expect("audit and its pending mirror must commit to PostgreSQL");
    assert_eq!(record["audit"]["tenant_id"], json!(tenant));
    assert_eq!(record["audit"]["after"]["details"]["secret"], "[REDACTED]");
    assert_eq!(record["job"]["params"]["backend"], "quickwit");
    assert_eq!(record["job"]["params"]["audit_id"], record["audit"]["id"]);

    let query = AuditLogQuery {
        tenant_id: Some(tenant),
        ..Default::default()
    };
    assert_eq!(audit.count(&query).await.unwrap(), 1);
    assert_eq!(audit.query(&query).await.unwrap().len(), 1);
    assert_eq!(audit.count(&AuditLogQuery::default()).await.unwrap(), 0);

    TenantTx::run_outbox(&mut pool.get().unwrap(), tenant, |tx| {
        audit.write_in(
            tx,
            AuditEntry {
                surface: "console".into(),
                actor_kind: "user".into(),
                actor_id: "42".into(),
                action: "profile.update".into(),
                resource_ref: "user:42".into(),
                created_at: chrono::Utc::now(),
                details: AuditDetails::Admin {
                    request_id: Uuid::from_u128(43),
                    before: json!({"profile": "draft"}),
                    after: json!({"profile": "published"}),
                },
            },
        )
    })
    .unwrap();
    let typed_job: StoredAudit = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j JOIN mp_audit.audit_log a
          ON j.tenant_id = a.tenant_id AND (j.params->>'audit_id')::bigint = a.id
         WHERE j.kind='audit.mirror' AND a.action='profile.update'",
    )
    .get_result(&mut admin)
    .unwrap();
    assert_eq!(typed_job.value["params"]["backend"], "quickwit");

    let worker = AuditMirrorWorker::from_config(&get_config().audit)
        .unwrap()
        .unwrap();
    let holder = "audit-runtime-test";
    let fencing = lease::acquire(
        &mut worker_pool.get().unwrap(),
        worker.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let ctx = WorkerCtx {
        pool: worker_pool,
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    };
    let before_failures = quickwit_failures().await;
    assert_eq!(worker.tick(&ctx).await.unwrap(), 2);
    assert_eq!(quickwit_failures().await, before_failures + 2);
    assert_eq!(audit.count(&query).await.unwrap(), 2);
    let jobs: Vec<StoredAudit> = diesel::sql_query(
        "SELECT to_jsonb(j) AS value FROM mp_platform.async_job j WHERE kind='audit.mirror'",
    )
    .load(&mut admin)
    .unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs
        .iter()
        .all(|job| job.value["attempts"] == 1 && job.value["state"] == "pending"));
}
