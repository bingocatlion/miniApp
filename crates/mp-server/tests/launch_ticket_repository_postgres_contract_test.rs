#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{TimeDelta, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_query,
    sql_types::{Binary, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::diesel_impl::{
    launch_ticket::{LaunchTicketBinding, LaunchTicketRepository},
    TenantTx,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct TicketDigest {
    #[diesel(sql_type = Binary)]
    ticket_hash: Vec<u8>,
}

/// Issues and reads a launch ticket through a real RLS-enforced distribution login.
#[test]
fn should_store_only_a_digest_and_resolve_the_active_device_ticket() {
    // given
    let database_url = pg_test_db::fresh_database_url("launch_ticket");
    let role = format!("dist_ticket_{}", Uuid::now_v7().simple());
    PgConnection::establish(&database_url)
        .unwrap()
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_dist_app TO {role};"
        ))
        .unwrap();
    let mut app_url = url::Url::parse(&database_url).unwrap();
    app_url.set_username(&role).unwrap();
    app_url.set_password(None).unwrap();
    let mut conn = PgConnection::establish(app_url.as_str()).unwrap();
    let tenant_id = Uuid::now_v7();
    let miniapp_id = Uuid::now_v7();
    let device_key_id = Uuid::now_v7();
    let now = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();

    // when
    let receipt =
        LaunchTicketRepository::issue(&mut conn, tenant_id, miniapp_id, device_key_id, now)
            .unwrap();

    // then
    let ticket = receipt.token.expose();
    assert!(ticket.starts_with("mplt_"));
    assert_eq!(
        receipt.binding,
        LaunchTicketBinding {
            tenant_id,
            miniapp_id,
            device_key_id,
            expires_at: now + TimeDelta::hours(24),
        },
    );
    let stored = TenantTx::run(&mut conn, tenant_id, |conn| {
        Ok(
            sql_query("SELECT ticket_hash FROM mp_dist.launch_ticket WHERE tenant_id = $1")
                .bind::<SqlUuid, _>(tenant_id)
                .get_result::<TicketDigest>(conn)?,
        )
    })
    .unwrap();
    assert_eq!(stored.ticket_hash, receipt.token.hash());
    assert_eq!(
        LaunchTicketRepository::lookup(&mut conn, tenant_id, device_key_id, ticket, now).unwrap(),
        Some(receipt.binding),
    );
    for (tenant, device, presented, at) in [
        (Uuid::now_v7(), device_key_id, ticket, now),
        (tenant_id, Uuid::now_v7(), ticket, now),
        (tenant_id, device_key_id, "mplt_bad", now),
        (tenant_id, device_key_id, ticket, receipt.binding.expires_at),
    ] {
        assert_eq!(
            LaunchTicketRepository::lookup(&mut conn, tenant, device, presented, at).unwrap(),
            None,
        );
    }
    assert!(sql_query("SELECT ticket_hash FROM mp_dist.launch_ticket")
        .load::<TicketDigest>(&mut conn)
        .unwrap()
        .is_empty());
}
