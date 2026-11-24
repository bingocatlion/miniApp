//! PostgreSQL contract for transactional audit mirroring.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_types::{BigInt, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
};
use mp_server::{
    async_job::{AsyncJob, AsyncJobHandler, AsyncJobRunner},
    audit::{AuditDetails, AuditEntry, AuditMirrorTarget, AuditWriter},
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
