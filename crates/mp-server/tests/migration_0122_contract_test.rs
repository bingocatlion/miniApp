//! IM conversation references on existing data and under the scoped PostgreSQL role.
#![cfg(all(feature = "im", feature = "diesel-backend"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    sql_types::{BigInt, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::diesel_impl::TenantTx;
use uuid::Uuid;

const UP: &str =
    include_str!("../../../db/migrations/im/2026-11-27-000122_0122_im_plain_dm_push_ref/up.sql");
const DOWN: &str =
    include_str!("../../../db/migrations/im/2026-11-27-000122_0122_im_plain_dm_push_ref/down.sql");

#[derive(QueryableByName, Debug, PartialEq, Eq)]
struct Conversation {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = SqlUuid)]
    push_ref: Uuid,
}

/// Migrates existing conversations, verifies tenant visibility, then rolls back and reapplies.
#[test]
fn should_backfill_distinct_opaque_refs_when_migrating_existing_plain_dm_data() {
    // given
    let url = pg_test_db::fresh_database_url("im_conversation_push_ref");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant_a = Uuid::now_v7();
    let tenant_b = Uuid::now_v7();
    conn.batch_execute(DOWN).unwrap();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain)
           VALUES ('{tenant_a}','A','push-ref-a.example'), ('{tenant_b}','B','push-ref-b.example');
         INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
           VALUES ('{tenant_a}',18550,mp_platform.uuid_v7(),'sandbox'),
                  ('{tenant_b}',18551,mp_platform.uuid_v7(),'sandbox');
         INSERT INTO ab_im.im_conversations(tenant_id,app_id,conversation_id,kind,user_lo,user_hi)
           VALUES ('{tenant_a}',18550,'dm:10:20',1,10,20),
                  ('{tenant_b}',18551,'dm:10:20',1,10,20);"
    ))
    .unwrap();

    // when
    conn.batch_execute(UP).unwrap();

    // then
    let rows = |db: &mut PgConnection| {
        diesel::sql_query("SELECT app_id,push_ref FROM ab_im.im_conversations ORDER BY app_id")
            .load::<Conversation>(db)
    };
    let backfilled = rows(&mut conn).unwrap();
    assert_eq!(backfilled.len(), 2);
    assert_ne!(backfilled[0].push_ref, backfilled[1].push_ref);
    assert_eq!(rows(&mut conn).unwrap(), backfilled);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    assert!(rows(&mut conn).unwrap().is_empty());
    let visible = TenantTx::run(&mut conn, tenant_a, |tx| Ok(rows(tx)?)).unwrap();
    assert_eq!(visible, backfilled[..1]);
    assert!(rows(&mut conn).unwrap().is_empty());
    conn.batch_execute("RESET ROLE").unwrap();

    conn.batch_execute(DOWN).unwrap();
    let app_ids = diesel::sql_query("SELECT app_id FROM ab_im.im_conversations ORDER BY app_id")
        .load::<AppId>(&mut conn)
        .unwrap();
    assert_eq!(
        app_ids
            .into_iter()
            .map(|row| row.app_id)
            .collect::<Vec<_>>(),
        [18550, 18551]
    );
    conn.batch_execute(UP).unwrap();
    assert_eq!(rows(&mut conn).unwrap().len(), 2);
}

#[derive(QueryableByName)]
struct AppId {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
}
