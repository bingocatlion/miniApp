#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
use diesel::{sql_query, RunQueryDsl};
use mp_server::db::DbConnection;
use mp_server::outbox::{NewSearchOutbox, OutboxWriter, PostgresOutboxWriter};
use mp_server::repository::diesel_impl::TenantTx;
use uuid::Uuid;

/// A failed business transaction leaves no search outbox row behind.
#[test]
fn should_leave_no_outbox_row_when_business_tx_rolls_back() {
    // given
    let database_url = pg_test_db::fresh_database_url("outbox_writer_rollback");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL contract pool");
    let tenant_id = Uuid::new_v4();
    let doc_id = format!("rollback-{}", Uuid::new_v4());
    let mut connection = pool.get().expect("get PostgreSQL connection");

    // when
    let result = TenantTx::run_outbox(&mut connection, tenant_id, |tx| {
        PostgresOutboxWriter.write_search(
            tx,
            NewSearchOutbox {
                index: "miniapp".to_owned(),
                doc_id: doc_id.clone(),
                op: "upsert".to_owned(),
                generation: 1,
                payload: None,
            },
        )?;
        Err::<(), _>(mp_server::repository::RepositoryError::Internal(
            "force business rollback".to_owned(),
        ))
    });

    // then
    assert!(result.is_err());
    let count = sql_query(
        "SELECT COUNT(*) AS count FROM mp_search.search_outbox WHERE tenant_id = $1 AND doc_id = $2",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Text, _>(doc_id)
    .get_result::<CountRow>(&mut connection)
    .expect("count rolled-back outbox rows")
    .count;
    assert_eq!(count, 0);
}

#[derive(diesel::QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}
