//! CT-23 for transactional search outbox writes through a real app role.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    sql_query,
    sql_types::{BigInt, Jsonb, Nullable, Text, Uuid as SqlUuid},
    QueryableByName, RunQueryDsl,
};
use mp_server::{
    outbox::{
        search::{IndexKind, SearchOp, SearchOutboxWriter},
        PostgresOutboxWriter,
    },
    repository::{diesel_impl::TenantTx, RepositoryError},
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Projection {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    index: String,
    #[diesel(sql_type = Text)]
    doc_id: String,
    #[diesel(sql_type = Text)]
    op: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Nullable<Jsonb>)]
    payload: Option<serde_json::Value>,
}

/// A constraint failure rolls back an intent, and committed writes use the global sequence.
#[test]
fn rollback_and_committed_generations_follow_the_search_projection_contract() {
    let pool = pg_test_db::fresh_pool("search_outbox", 1);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let doc = Uuid::new_v4();
    let version = Uuid::new_v4();
    let org = Uuid::new_v4();
    let rolled_back = Uuid::new_v4();
    conn.batch_execute(
        "SELECT setval('mp_search.generation_seq', 40);
         SET ROLE mp_miniapp_app;
         CREATE TEMP TABLE search_projection_business (id integer PRIMARY KEY);
         INSERT INTO search_projection_business VALUES (1);",
    )
    .unwrap();

    let failed = TenantTx::run(&mut conn, tenant, |conn| {
        TenantTx::run_outbox(conn, tenant, |tx| {
            PostgresOutboxWriter.enqueue(tx, IndexKind::MiniApps, rolled_back, SearchOp::Upsert)
        })?;
        sql_query("INSERT INTO search_projection_business VALUES (1)").execute(conn)?;
        Ok(())
    });
    assert!(matches!(failed, Err(RepositoryError::AlreadyExists(_))));

    for (tenant, index, id, op) in [
        (tenant, IndexKind::MiniApps, doc, SearchOp::Upsert),
        (other_tenant, IndexKind::Orgs, org, SearchOp::Upsert),
        (tenant, IndexKind::Versions, version, SearchOp::Upsert),
        (tenant, IndexKind::MiniApps, doc, SearchOp::Delete),
    ] {
        TenantTx::run_outbox(&mut conn, tenant, |tx| {
            PostgresOutboxWriter.enqueue(tx, index, id, op)
        })
        .unwrap();
    }
    conn.batch_execute("RESET ROLE").unwrap();

    let projections =
        sql_query("SELECT tenant_id, index, doc_id, op, generation, payload FROM mp_search.search_outbox ORDER BY id")
            .load::<Projection>(&mut conn)
            .unwrap();
    let persisted: Vec<_> = projections
        .iter()
        .map(|row| {
            (
                row.tenant_id,
                row.index.as_str(),
                row.doc_id.parse::<Uuid>().unwrap(),
                row.op.as_str(),
                row.generation,
            )
        })
        .collect();
    assert_eq!(
        persisted,
        [
            (tenant, "miniapps", doc, "upsert", 42),
            (other_tenant, "orgs", org, "upsert", 43),
            (tenant, "versions", version, "upsert", 44),
            (tenant, "miniapps", doc, "delete", 45),
        ]
    );
    assert!(projections.iter().all(|row| row.payload.is_none()));
}
