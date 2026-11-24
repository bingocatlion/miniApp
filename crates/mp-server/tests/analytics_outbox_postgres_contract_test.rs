//! CT-24 transactional analytics outbox contract.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::Utc;
use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Uuid as SqlUuid};
use diesel::{sql_query, PgConnection, QueryableByName, RunQueryDsl};
use mp_server::outbox::{NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn};
use mp_server::repository::{diesel_impl::TenantTx, RepositoryError};
use serde_json::json;
use std::sync::Barrier;
use uuid::Uuid;

/// Writes one event under the session's tenant transaction.
fn enqueue(tx: &mut TenantTxConn<'_>, key: Option<&str>) -> Result<(), RepositoryError> {
    PostgresOutboxWriter.write_analytics(
        tx,
        NewAnalyticsOutbox {
            event: "UpdateCheck".into(),
            ts: Utc::now(),
            payload: json!({}),
            dedup_key: key.map(str::to_owned),
        },
    )
}

/// Counts the retained outbox rows for one tenant.
fn count(conn: &mut PgConnection, tenant: Uuid) -> i64 {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }
    sql_query("SELECT count(*) AS count FROM mp_analytics.analytics_outbox WHERE tenant_id = $1")
        .bind::<SqlUuid, _>(tenant)
        .get_result::<Count>(conn)
        .unwrap()
        .count
}

/// Independent transactions may retry a key without duplicating the original event.
#[test]
fn deduplicates_committed_replays_per_tenant_and_releases_a_rolled_back_key() {
    let pool = pg_test_db::fresh_pool("analytics_outbox_dedup", 1);
    let mut connection = pool.get().unwrap();
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    connection.batch_execute("SET ROLE mp_dist_app").unwrap();
    let rolled_back = TenantTx::run_outbox(&mut connection, tenant, |tx| {
        enqueue(tx, Some("client-event"))?;
        Err::<(), _>(RepositoryError::Validation("intentional rollback".into()))
    });
    assert!(matches!(rolled_back, Err(RepositoryError::Validation(_))));
    for _ in 0..2 {
        TenantTx::run_outbox(&mut connection, tenant, |tx| {
            enqueue(tx, Some("client-event"))
        })
        .unwrap();
    }
    TenantTx::run_outbox(&mut connection, other_tenant, |tx| {
        enqueue(tx, Some("client-event"))
    })
    .unwrap();
    TenantTx::run_outbox(&mut connection, other_tenant, |tx| {
        enqueue(tx, None)?;
        enqueue(tx, None)
    })
    .unwrap();

    connection.batch_execute("RESET ROLE").unwrap();
    assert_eq!(count(&mut connection, tenant), 1);
    assert_eq!(count(&mut connection, other_tenant), 3);
}

/// Two simultaneous writers contend on one tenant dedup key and both return success.
#[test]
fn concurrent_tenant_transactions_emit_one_event() {
    let pool = pg_test_db::fresh_pool("analytics_outbox_concurrent", 2);
    let tenant = Uuid::now_v7();
    let pending = Barrier::new(2);
    std::thread::scope(|threads| {
        for _ in 0..2 {
            threads.spawn(|| {
                let mut connection = pool.get().unwrap();
                connection.batch_execute("SET ROLE mp_dist_app").unwrap();
                TenantTx::run_outbox(&mut connection, tenant, |tx| {
                    pending.wait();
                    enqueue(tx, Some("concurrent-event"))
                })
                .unwrap();
                connection.batch_execute("RESET ROLE").unwrap();
            });
        }
    });
    assert_eq!(count(&mut pool.get().unwrap(), tenant), 1);
}

/// Applying 0021 over existing rows deduplicates their next replay, with reversible DDL.
#[test]
fn migration_claims_prior_rows_lazily_and_down_preserves_events() {
    const UP: &str = include_str!(
        "../../../db/migrations/core/2026-11-24-000021_0021_analytics_outbox_dedup/up.sql"
    );
    const DOWN: &str = include_str!(
        "../../../db/migrations/core/2026-11-24-000021_0021_analytics_outbox_dedup/down.sql"
    );
    let pool = pg_test_db::fresh_pool("analytics_outbox_upgrade", 1);
    let mut connection = pool.get().unwrap();
    let tenant = Uuid::now_v7();
    connection.batch_execute(DOWN).unwrap();
    connection.batch_execute("SET ROLE mp_dist_app").unwrap();
    TenantTx::run_outbox(&mut connection, tenant, |tx| {
        enqueue(tx, Some("previous-event"))
    })
    .unwrap();
    connection.batch_execute("RESET ROLE").unwrap();

    connection.batch_execute(UP).unwrap();
    connection
        .batch_execute(include_str!("../../../db/roles.sql"))
        .unwrap();
    connection
        .batch_execute(include_str!("../../../db/rls.sql"))
        .unwrap();
    connection.batch_execute("SET ROLE mp_dist_app").unwrap();
    TenantTx::run_outbox(&mut connection, tenant, |tx| {
        enqueue(tx, Some("previous-event"))
    })
    .unwrap();
    connection.batch_execute("RESET ROLE").unwrap();
    assert_eq!(count(&mut connection, tenant), 1);

    connection.batch_execute(DOWN).unwrap();
    assert_eq!(count(&mut connection, tenant), 1);
    connection.batch_execute(UP).unwrap();
}
