#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, TimeDelta, Utc};
#[cfg(feature = "miniapp-distribution")]
use diesel::sql_types::Binary;
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_query,
    sql_types::{BigInt, Timestamptz, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
#[cfg(feature = "miniapp-distribution")]
use mp_server::repository::diesel_impl::{
    launch_ticket::{LaunchTicketBinding, LaunchTicketRepository},
    TenantTx,
};
use mp_server::roles::RoleSet;
use mp_server::ttl_cleaner::DistributionCredentialCleaner;
use mp_server::worker::{lease, Clock, Worker, WorkerCtx, DEFAULT_LEASE_TTL};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[cfg(feature = "miniapp-distribution")]
#[derive(QueryableByName)]
struct TicketDigest {
    #[diesel(sql_type = Binary)]
    ticket_hash: Vec<u8>,
}

struct RetentionClock(DateTime<Utc>);

impl Clock for RetentionClock {
    /// Returns the fixed cutoff reference for the expiry contract.
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

#[derive(QueryableByName)]
struct RetainedCredentials {
    #[diesel(sql_type = BigInt)]
    tickets: i64,
    #[diesel(sql_type = BigInt)]
    manifests: i64,
}

/// Verifies retention and the aggregate batch limit under a real PostgreSQL lease.
#[tokio::test]
async fn should_clean_both_credential_families_in_bounded_batches_after_a_day() {
    // given
    let database_url = pg_test_db::fresh_database_url("dist_credential_cleanup");
    let mut owner = PgConnection::establish(&database_url).unwrap();
    let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    let cutoff = now - TimeDelta::hours(24);
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    sql_query(
        "INSERT INTO mp_dist.launch_ticket
             (ticket_hash, tenant_id, miniapp_id, device_key_id, expires_at)
         SELECT sha256(convert_to('ct32-ticket-' || id, 'UTF8')),
                $1, mp_platform.uuid_v7(), mp_platform.uuid_v7(),
                CASE id WHEN 501 THEN $2
                        WHEN 502 THEN $2 + interval '1 microsecond'
                        WHEN 503 THEN $2 + interval '2 days'
                        ELSE $2 - interval '1 hour' END
           FROM generate_series(1,503) AS id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Timestamptz, _>(cutoff)
    .execute(&mut owner)
    .unwrap();
    sql_query(
        "INSERT INTO mp_dist.manifest_token
             (token_hash, tenant_id, host_app_id, device_key_id, expires_at)
         SELECT sha256(convert_to('ct32-manifest-' || id, 'UTF8')),
                $1, mp_platform.uuid_v7(), mp_platform.uuid_v7(),
                CASE id WHEN 501 THEN $2 + interval '1 microsecond'
                        WHEN 502 THEN $2 + interval '2 days'
                        ELSE $2 - interval '1 hour' END
           FROM generate_series(1,502) AS id",
    )
    .bind::<SqlUuid, _>(other_tenant)
    .bind::<Timestamptz, _>(cutoff)
    .execute(&mut owner)
    .unwrap();
    let login = format!("dist_ttl_{}", Uuid::now_v7().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_platform_app TO {login};
             GRANT mp_dist_worker TO {login} WITH INHERIT FALSE, SET TRUE;"
        ))
        .unwrap();
    let mut worker_url = url::Url::parse(&database_url).unwrap();
    worker_url.set_username(&login).unwrap();
    worker_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(worker_url.to_string()))
        .unwrap();
    let worker = DistributionCredentialCleaner::new(Arc::new(RetentionClock(now)));
    let holder = "ct32";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        holder,
        DEFAULT_LEASE_TTL,
    )
    .unwrap()
    .unwrap();
    let context = WorkerCtx {
        pool,
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    };

    // when / then
    assert_eq!(worker.tick(&context).await.unwrap(), 1_000);
    let remaining = sql_query(
        "SELECT (SELECT count(*) FROM mp_dist.launch_ticket) AS tickets,
                (SELECT count(*) FROM mp_dist.manifest_token) AS manifests",
    )
    .get_result::<RetainedCredentials>(&mut owner)
    .unwrap();
    assert_eq!((remaining.tickets, remaining.manifests), (3, 2));
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    let preserved = sql_query(
        "SELECT (SELECT count(*) FROM mp_dist.launch_ticket WHERE expires_at > $1) AS tickets,
                (SELECT count(*) FROM mp_dist.manifest_token WHERE expires_at > $1) AS manifests",
    )
    .bind::<Timestamptz, _>(cutoff)
    .get_result::<RetainedCredentials>(&mut owner)
    .unwrap();
    assert_eq!((preserved.tickets, preserved.manifests), (2, 2));
    assert!(RoleSet::parse("all")
        .unwrap()
        .workers()
        .contains(worker.name()));
    assert!(RoleSet::parse("worker")
        .unwrap()
        .workers()
        .contains(worker.name()));
    assert!(!RoleSet::parse("api")
        .unwrap()
        .workers()
        .contains(worker.name()));
}

/// Issues and reads a launch ticket through a real RLS-enforced distribution login.
#[cfg(feature = "miniapp-distribution")]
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
