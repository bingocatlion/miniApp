//! CT-20: PostgreSQL enforces append-only audit writes and tenant-scoped reads.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_query,
    sql_types::{BigInt, Jsonb, Timestamptz},
};
use mp_server::{
    async_job::{AsyncJobWriter, NewAsyncJob},
    audit::{
        AuditAction, AuditDetails, AuditEntry, AuditLog, AuditLogger, AuditWriter,
        DatabaseAuditLogger,
    },
    outbox::TenantTxConn,
    repository::{diesel_impl::TenantTx, RepositoryError},
};
use serde_json::{json, Value};
use uuid::Uuid;

const TENANT_A: &str = "ad170000-0000-0000-0000-000000000001";
const TENANT_B: &str = "ad170000-0000-0000-0000-000000000002";

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[derive(QueryableByName)]
struct Stored {
    #[diesel(sql_type = Jsonb)]
    value: Value,
}

/// Read full audit rows in insertion order for verification as the fixture administrator.
fn audit_rows(conn: &mut PgConnection) -> Vec<Stored> {
    sql_query("SELECT to_jsonb(a) AS value FROM mp_audit.audit_log a ORDER BY id")
        .load(conn)
        .unwrap()
}

/// Select the tenant context on the same session as the application role.
fn select_tenant(conn: &mut PgConnection, tenant: &str) {
    sql_query("SELECT set_config('ab.tenant_id', $1, false)")
        .bind::<diesel::sql_types::Text, _>(tenant)
        .execute(conn)
        .unwrap();
}

/// Count rows as the current role, including its actual RLS policy.
fn count_rows(conn: &mut PgConnection) -> i64 {
    sql_query("SELECT count(*) AS n FROM mp_audit.audit_log")
        .get_result::<Count>(conn)
        .unwrap()
        .n
}

/// Use the exact database time so the fixture can route to its current monthly partition.
fn database_time(conn: &mut PgConnection) -> DateTime<Utc> {
    #[derive(QueryableByName)]
    struct CurrentTime {
        #[diesel(sql_type = Timestamptz)]
        ts: DateTime<Utc>,
    }
    sql_query("SELECT now() AS ts")
        .get_result::<CurrentTime>(conn)
        .unwrap()
        .ts
}

/// Build the common context of a business operation using fixture identifiers.
fn entry(created_at: DateTime<Utc>, details: AuditDetails) -> AuditEntry {
    AuditEntry {
        surface: "console".into(),
        actor_kind: "user".into(),
        actor_id: "1".into(),
        action: "role.grant".into(),
        resource_ref: "role:editor".into(),
        created_at,
        details,
    }
}

/// Insert real business data through the same transaction capability as the audit writer.
fn enqueue_business_job(tx: &mut TenantTxConn<'_>, kind: &str) -> Result<Uuid, RepositoryError> {
    AsyncJobWriter.enqueue(
        tx,
        NewAsyncJob {
            kind: kind.into(),
            params: json!({}),
            created_by: Some(1),
        },
    )
}

/// Return both durable writes visible to the test administrator.
fn assert_no_business_job_or_audit_row(conn: &mut PgConnection) {
    conn.batch_execute("RESET ROLE").unwrap();
    let jobs = sql_query("SELECT count(*) AS n FROM mp_platform.async_job")
        .get_result::<Count>(conn)
        .unwrap();
    assert_eq!(jobs.n, 0);
    assert_eq!(count_rows(conn), 0);
}

/// A database constraint failure leaves no audit row from the same business transaction.
#[test]
fn should_roll_back_the_audit_row_when_a_business_write_conflicts() {
    // given
    let pool = pg_test_db::fresh_pool("audit_business_rollback", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute(
        "ALTER TABLE mp_platform.async_job ADD CONSTRAINT audit_contract_business_conflict
         CHECK (kind <> 'fixture.conflict'); SET ROLE mp_platform_app;",
    )
    .unwrap();
    let log = entry(
        database_time(&mut conn),
        AuditDetails::Admin {
            request_id: Uuid::from_u128(42),
            before: json!({"role": "viewer"}),
            after: json!({"role": "editor"}),
        },
    );

    // when
    let result = TenantTx::run_outbox(&mut conn, TENANT_A.parse().unwrap(), |tx| {
        AuditWriter.write_in(tx, log)?;
        enqueue_business_job(tx, "fixture.conflict")
    });

    // then
    assert!(
        matches!(result, Err(RepositoryError::Query(ref e))
        if e.contains("audit_contract_business_conflict")),
        "{result:?}"
    );
    assert_no_business_job_or_audit_row(&mut conn);
}

/// Validation failure propagates through the enclosing transaction, including earlier business writes.
#[test]
fn should_reject_state_without_reason_and_roll_back_the_business_write() {
    // given
    let pool = pg_test_db::fresh_pool("audit_state_validation", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute("SET ROLE mp_platform_app").unwrap();
    let log = entry(
        database_time(&mut conn),
        AuditDetails::State {
            before: json!({"from": "draft"}),
            after: json!({"to": "published"}),
        },
    );

    // when
    let result = TenantTx::run_outbox(&mut conn, TENANT_A.parse().unwrap(), |tx| {
        enqueue_business_job(tx, "fixture.publish")?;
        AuditWriter.write_in(tx, log)
    });

    // then
    assert!(
        matches!(result, Err(RepositoryError::Validation(ref e))
        if e.contains("after.reason")),
        "{result:?}"
    );
    assert_no_business_job_or_audit_row(&mut conn);
}

/// A write rejected by the database also rolls back an earlier successful business statement.
#[test]
fn should_roll_back_the_business_write_when_audit_insert_is_denied() {
    // given
    let pool = pg_test_db::fresh_pool("audit_insert_denied", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute(
        "REVOKE INSERT ON mp_audit.audit_log FROM mp_platform_app; SET ROLE mp_platform_app;",
    )
    .unwrap();
    let log = entry(
        database_time(&mut conn),
        AuditDetails::Secret {
            key_id: "fixture-key".into(),
        },
    );

    // when
    let result = TenantTx::run_outbox(&mut conn, TENANT_A.parse().unwrap(), |tx| {
        enqueue_business_job(tx, "fixture.audit")?;
        AuditWriter.write_in(tx, log)
    });

    // then
    assert!(
        matches!(result, Err(RepositoryError::Query(ref e))
        if e.contains("permission denied for table audit_log")),
        "{result:?}"
    );
    assert_no_business_job_or_audit_row(&mut conn);
}

/// Every action class persists its required fields using the transaction tenant.
#[test]
fn should_store_required_data_when_audit_class_is_valid() {
    // given
    let pool = pg_test_db::fresh_pool("audit_class_fields", 1);
    let mut conn = pool.get().unwrap();
    let clock = database_time(&mut conn);
    let request_id = Uuid::from_u128(42);
    let admin_before = json!({"role": "viewer"});
    let admin_after = json!({"role": "editor"});
    let state_before = json!({"from": "draft"});
    let state_after = json!({"to": "published", "reason": "review approved"});
    conn.batch_execute("SET ROLE mp_platform_app").unwrap();

    // when
    for details in [
        AuditDetails::Admin {
            request_id,
            before: admin_before.clone(),
            after: admin_after.clone(),
        },
        AuditDetails::State {
            before: state_before.clone(),
            after: state_after.clone(),
        },
        AuditDetails::Auth {
            ip: "192.0.2.12".parse().unwrap(),
            user_agent: "audit test agent".into(),
            outcome: 1100,
        },
        AuditDetails::Secret {
            key_id: "signing-key-42".into(),
        },
    ] {
        TenantTx::run_outbox(&mut conn, TENANT_A.parse().unwrap(), |tx| {
            AuditWriter.write_in(tx, entry(clock, details))
        })
        .unwrap();
    }

    // then
    conn.batch_execute("RESET ROLE").unwrap();
    let rows = audit_rows(&mut conn);
    let [admin, state, auth, secret] = rows.as_slice() else {
        panic!("expected four committed audit rows");
    };
    for row in &rows {
        assert_eq!(row.value["tenant_id"], TENANT_A);
        assert_eq!(row.value["surface"], "console");
        assert_eq!(row.value["actor_kind"], "user");
        assert_eq!(row.value["actor_id"], "1");
        assert_eq!(row.value["action"], "role.grant");
        assert_eq!(row.value["resource_ref"], "role:editor");
        let stored_time: DateTime<Utc> =
            serde_json::from_value(row.value["created_at"].clone()).unwrap();
        assert_eq!(stored_time, clock);
    }
    assert_eq!(admin.value["request_id"], json!(request_id));
    assert_eq!(admin.value["before"], admin_before);
    assert_eq!(admin.value["after"], admin_after);
    assert_eq!(state.value["before"], state_before);
    assert_eq!(state.value["after"], state_after);
    assert_eq!(auth.value["ip"], "192.0.2.12");
    assert_eq!(auth.value["ua"], "audit test agent");
    assert_eq!(auth.value["after"], json!({"outcome": 1100}));
    assert!(secret.value["before"].is_null());
    assert_eq!(
        secret.value["after"],
        json!({"key_id": "signing-key-42", "mask": "[REDACTED]"})
    );
}

/// Both PostgreSQL writers persist only redacted payloads before any backend can read them.
#[tokio::test]
async fn should_store_redacted_payloads_when_audit_events_contain_credentials() {
    // given
    let pool = pg_test_db::fresh_pool("audit_db_redaction", 1);
    let mut conn = pool.get().unwrap();
    let clock = database_time(&mut conn);
    let tenant_id: Uuid = TENANT_A.parse().unwrap();
    let before = json!({"jwtSecret": "fixture-opaque-token", "setting": "draft"});
    let after =
        json!({"accessToken": "fixture-opaque-access", "note": "changed from mplt_fixture-ticket"});
    let legacy = AuditLog::new(tenant_id, 42, AuditAction::Update, "settings".into(), None)
        .with_details(json!({"before": before, "after": after}));

    // when
    conn.batch_execute("SET ROLE mp_platform_app").unwrap();
    TenantTx::run_outbox(&mut conn, tenant_id, |tx| {
        AuditWriter.write_in(
            tx,
            entry(
                clock,
                AuditDetails::Admin {
                    request_id: Uuid::from_u128(42),
                    before,
                    after,
                },
            ),
        )
    })
    .unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    drop(conn);
    DatabaseAuditLogger::new(pool.clone())
        .write(&legacy)
        .await
        .unwrap();

    // then
    let rows = audit_rows(&mut pool.get().unwrap());
    let [transactional, legacy] = rows.as_slice() else {
        panic!("expected both audit writers to persist one row");
    };
    let masked_before = json!({"jwtSecret": "[REDACTED]", "setting": "draft"});
    let masked_after = json!({"accessToken": "[REDACTED]", "note": "changed from [REDACTED]"});
    assert_eq!(transactional.value["before"], masked_before);
    assert_eq!(transactional.value["after"], masked_after);
    assert_eq!(legacy.value["after"]["details"]["before"], masked_before);
    assert_eq!(legacy.value["after"]["details"]["after"], masked_after);
}

/// An ordinary application session can append, read its own rows, and cannot mutate them.
#[test]
fn application_audit_access_is_tenant_scoped_and_append_only() {
    let pool = pg_test_db::fresh_pool("audit_repository", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute("SET ROLE mp_audit_app").unwrap();
    for tenant in [TENANT_A, TENANT_B] {
        select_tenant(&mut conn, tenant);
        sql_query(
            "INSERT INTO mp_audit.audit_log (tenant_id, surface, actor_kind, actor_id, action, resource_ref)
             VALUES ($1::uuid, 'console', 'user', '1', 'test.append', 'audit:1')",
        )
        .bind::<diesel::sql_types::Text, _>(tenant)
        .execute(&mut conn)
        .unwrap();
    }
    assert_eq!(count_rows(&mut conn), 1);
    select_tenant(&mut conn, TENANT_A);
    assert_eq!(count_rows(&mut conn), 1);
    for statement in [
        "UPDATE mp_audit.audit_log SET action = 'test.mutate'",
        "DELETE FROM mp_audit.audit_log",
    ] {
        let error = conn.batch_execute(statement).unwrap_err();
        assert!(error.to_string().contains("permission denied"), "{error}");
    }
    select_tenant(&mut conn, "");
    assert_eq!(count_rows(&mut conn), 0);
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(count_rows(&mut conn), 2);
}

/// New partitions inherit the parent access boundary before the next migrations run.
#[test]
fn audit_app_has_no_direct_access_to_managed_partitions() {
    let pool = pg_test_db::fresh_pool("audit_partition_grants", 1);
    let mut conn = pool.get().unwrap();

    // Simulate an upgrade from installations that granted these table defaults.
    conn.batch_execute(
        "ALTER DEFAULT PRIVILEGES IN SCHEMA mp_audit
             GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO mp_audit_app;
         ALTER DEFAULT PRIVILEGES IN SCHEMA mp_audit
             GRANT SELECT ON TABLES TO mp_audit_readonly, mp_ops_readonly;",
    )
    .unwrap();
    conn.batch_execute(include_str!("../../../db/roles.sql"))
        .unwrap();
    conn.batch_execute(
        "SET ROLE mp_platform_worker;
         SELECT mp_platform.ensure_managed_partition(
            'mp_audit.audit_log', (CURRENT_DATE + INTERVAL '1 year')::date, 'monthly'
         );
         RESET ROLE;",
    )
    .unwrap();

    let bypassable: Count = sql_query(
        "SELECT count(*) AS n
         FROM pg_partition_tree('mp_audit.audit_log')
         WHERE isleaf AND (
             has_table_privilege('mp_audit_app', relid, 'SELECT, INSERT, UPDATE, DELETE')
             OR has_table_privilege('mp_audit_readonly', relid, 'SELECT')
             OR has_table_privilege('mp_ops_readonly', relid, 'SELECT')
         )",
    )
    .get_result(&mut conn)
    .unwrap();
    assert_eq!(
        bypassable.n, 0,
        "app access must go through the parent RLS boundary"
    );
}
