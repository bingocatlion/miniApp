#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[cfg(feature = "miniapp-distribution")]
use chrono::{DateTime, Utc};
#[cfg(feature = "miniapp-distribution")]
use diesel::connection::InstrumentationEvent;
use diesel::{
    connection::SimpleConnection,
    sql_query,
    sql_types::{Bool, Text, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::diesel_impl::device_key::{DeviceKeyRepository, DeviceScope};
#[cfg(feature = "miniapp-distribution")]
use mp_server::repository::diesel_impl::launch_ticket::{
    LaunchTicketIssuance, LaunchTicketRepository,
};
#[cfg(feature = "miniapp-distribution")]
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct PermissionCheck {
    #[diesel(sql_type = Bool)]
    allowed: bool,
}

/// Seeds an active host and device alongside a restricted distribution connection URL.
fn launch_device_fixture() -> (String, PgConnection, url::Url, DeviceScope, Uuid) {
    let database_url = pg_test_db::fresh_database_url("launch_device");
    let mut admin = PgConnection::establish(&database_url).unwrap();
    let login = format!("launch_device_{}", Uuid::now_v7().simple());
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    let device_key_id = Uuid::now_v7();
    admin
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_dist_app TO {login};
             INSERT INTO public.tenants (id, name, domain)
             VALUES ('{tenant_id}', 'Launch tenant', 'launch-device.example');
             INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
             VALUES ('{host_app_id}', '{tenant_id}', 'f3-launch-host', 'Launch host', ARRAY['ios']);
             INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key)
             VALUES ('{device_key_id}', '{tenant_id}', '{host_app_id}',
                     decode(repeat('aa',32),'hex'), decode(repeat('bb',32),'hex'));"
        ))
        .unwrap();
    let mut dist_url = url::Url::parse(&database_url).unwrap();
    dist_url.set_username(&login).unwrap();
    dist_url.set_password(None).unwrap();
    let scope = DeviceScope {
        tenant_id,
        host_app_id,
    };
    (database_url, admin, dist_url, scope, device_key_id)
}

/// Allows distribution to resolve one verified device without granting key-table reads.
#[test]
fn should_read_launch_device_hash_only_for_the_authenticated_tenant_and_host() {
    // given
    let (_, mut admin, dist_url, scope, device_key_id) = launch_device_fixture();
    let DeviceScope {
        tenant_id,
        host_app_id,
    } = scope;
    let mut dist = PgConnection::establish(dist_url.as_str()).unwrap();

    // when / then
    assert_eq!(
        DeviceKeyRepository::launch_device_hash(&mut dist, scope, device_key_id).unwrap(),
        Some([0xaa; 32])
    );
    let table_access =
        sql_query("SELECT has_any_column_privilege($1, 'mp_auth.device_key', 'SELECT') AS allowed")
            .bind::<Text, _>(dist_url.username())
            .get_result::<PermissionCheck>(&mut admin)
            .unwrap();
    assert!(!table_access.allowed);
    let unscoped =
        sql_query("SELECT mp_dist.read_launch_device_hash($1, $2, $3) IS NOT NULL AS allowed")
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .get_result::<PermissionCheck>(&mut dist)
            .unwrap();
    assert!(!unscoped.allowed);
    for wrong_scope in [
        DeviceScope {
            tenant_id: Uuid::now_v7(),
            ..scope
        },
        DeviceScope {
            host_app_id: Uuid::now_v7(),
            ..scope
        },
    ] {
        assert_eq!(
            DeviceKeyRepository::launch_device_hash(&mut dist, wrong_scope, device_key_id).unwrap(),
            None
        );
    }
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state='suspended' WHERE id='{tenant_id}'"
        ))
        .unwrap();
    assert_eq!(
        DeviceKeyRepository::launch_device_hash(&mut dist, scope, device_key_id).unwrap(),
        Some([0xaa; 32])
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{host_app_id}'"
        ))
        .unwrap();
    assert_eq!(
        DeviceKeyRepository::launch_device_hash(&mut dist, scope, device_key_id).unwrap(),
        None
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='active' WHERE id='{host_app_id}';
             UPDATE mp_auth.device_key SET state='revoked' WHERE id='{device_key_id}';"
        ))
        .unwrap();
    assert_eq!(
        DeviceKeyRepository::launch_device_hash(&mut dist, scope, device_key_id).unwrap(),
        None
    );
}

/// Observes the actual issuance query waiting on the row locked by device revocation.
#[cfg(feature = "miniapp-distribution")]
fn launch_waits_for_revocation(monitor: &mut PgConnection) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let observation = sql_query(
            "SELECT EXISTS (
                SELECT 1 FROM pg_stat_activity WHERE datname = current_database()
                AND wait_event_type = 'Lock' AND query LIKE '%mp_dist.lock_launch_device%'
              ) AS allowed",
        )
        .get_result::<PermissionCheck>(monitor)
        .unwrap();
        if observation.allowed {
            return true;
        }
        std::thread::yield_now();
    }
    false
}

/// Issuance locks authority and writes the ticket in one PostgreSQL statement and transaction.
#[cfg(feature = "miniapp-distribution")]
#[test]
fn should_issue_authorized_launch_ticket_in_one_tenant_transaction() {
    let (_, _, dist_url, scope, device_key_id) = launch_device_fixture();
    let mut dist = PgConnection::establish(dist_url.as_str()).unwrap();
    let depths = Arc::new(Mutex::new(Vec::new()));
    let sink = depths.clone();
    let statements = Arc::new(Mutex::new(Vec::new()));
    let statement_sink = statements.clone();
    dist.set_instrumentation(move |event: InstrumentationEvent<'_>| match event {
        InstrumentationEvent::BeginTransaction { depth, .. } => {
            sink.lock().unwrap().push(depth.get());
        }
        InstrumentationEvent::StartQuery { query, .. } => {
            let sql = query.to_string();
            let locks = sql.contains("mp_dist.lock_launch_device");
            let inserts = sql.contains("INSERT INTO mp_dist.launch_ticket");
            if locks || inserts {
                statement_sink.lock().unwrap().push((locks, inserts));
            }
        }
        _ => (),
    });
    let miniapp = Uuid::now_v7();
    let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();

    let issuance =
        LaunchTicketRepository::issue_for_device(&mut dist, scope, miniapp, device_key_id, now)
            .expect("authorized launch ticket");
    let LaunchTicketIssuance::Issued(ticket) = issuance else {
        panic!("expected an issued ticket");
    };
    assert_eq!(
        *depths.lock().unwrap(),
        [1],
        "launch ticket should need one tenant transaction"
    );
    assert_eq!(
        *statements.lock().unwrap(),
        [(true, true)],
        "one statement must both lock the authority and insert the ticket"
    );
    assert_eq!(
        LaunchTicketRepository::lookup(
            &mut dist,
            scope.tenant_id,
            device_key_id,
            ticket.token.expose(),
            now
        )
        .unwrap(),
        Some(ticket.binding)
    );
}

/// A failed insert rolls back the authorized transaction and releases its tenant scope.
#[cfg(feature = "miniapp-distribution")]
#[test]
fn should_roll_back_failed_launch_ticket_and_reuse_the_connection() {
    let (_, mut admin, dist_url, scope, device_key_id) = launch_device_fixture();
    let rejected = Uuid::now_v7();
    admin
        .batch_execute(&format!(
            "ALTER TABLE mp_dist.launch_ticket ADD CONSTRAINT launch_ticket_test_reject
         CHECK (miniapp_id <> '{rejected}')"
        ))
        .unwrap();
    let mut dist = PgConnection::establish(dist_url.as_str()).unwrap();
    let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();

    let error =
        LaunchTicketRepository::issue_for_device(&mut dist, scope, rejected, device_key_id, now)
            .expect_err("database constraint must reject issuance");
    assert!(
        error.to_string().contains("launch_ticket_test_reject"),
        "{error}"
    );
    let scope_is_clear =
        sql_query("SELECT nullif(current_setting('ab.tenant_id', true), '') IS NULL AS allowed")
            .get_result::<PermissionCheck>(&mut dist)
            .unwrap();
    assert!(scope_is_clear.allowed);
    let no_ticket = sql_query("SELECT count(*) = 0 AS allowed FROM mp_dist.launch_ticket")
        .get_result::<PermissionCheck>(&mut admin)
        .unwrap();
    assert!(no_ticket.allowed);
    assert!(matches!(
        LaunchTicketRepository::issue_for_device(
            &mut dist,
            scope,
            Uuid::now_v7(),
            device_key_id,
            now
        )
        .unwrap(),
        LaunchTicketIssuance::Issued(_)
    ));
}

/// An already verified device may lose authority before the ticket write.
#[cfg(feature = "miniapp-distribution")]
#[test]
fn should_recheck_tenant_and_device_authority_when_issuing_a_launch_ticket() {
    // given
    let (database_url, mut admin, dist_url, scope, device_key_id) = launch_device_fixture();
    let tenant_id = scope.tenant_id;
    let miniapp = Uuid::now_v7();
    let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    let issue = || {
        let mut conn = PgConnection::establish(dist_url.as_str()).unwrap();
        LaunchTicketRepository::issue_for_device(&mut conn, scope, miniapp, device_key_id, now)
            .unwrap()
    };

    // when / then
    assert!(matches!(issue(), LaunchTicketIssuance::Issued(_)));
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state='suspended' WHERE id='{tenant_id}'"
        ))
        .unwrap();
    assert!(matches!(issue(), LaunchTicketIssuance::TenantSuspended));
    let mut invalid_clock = PgConnection::establish(dist_url.as_str()).unwrap();
    assert!(matches!(
        LaunchTicketRepository::issue_for_device(
            &mut invalid_clock,
            scope,
            miniapp,
            device_key_id,
            DateTime::<Utc>::MAX_UTC,
        )
        .unwrap(),
        LaunchTicketIssuance::TenantSuspended
    ));
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state='active' WHERE id='{tenant_id}'"
        ))
        .unwrap();
    assert!(matches!(
        LaunchTicketRepository::issue_for_device(
            &mut invalid_clock,
            scope,
            miniapp,
            device_key_id,
            DateTime::<Utc>::MAX_UTC,
        ),
        Err(mp_server::repository::RepositoryError::Validation(_))
    ));

    let mut monitor = PgConnection::establish(&database_url).unwrap();
    let raced = std::thread::scope(|threads| {
        let (worker, blocked) = admin
            .transaction::<_, diesel::result::Error, _>(|conn| {
                conn.batch_execute(&format!(
                    "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{device_key_id}'"
                ))?;
                let worker = threads.spawn(issue);
                Ok((worker, launch_waits_for_revocation(&mut monitor)))
            })
            .unwrap();
        assert!(blocked, "issuance must wait for the device state");
        worker.join().unwrap()
    });
    assert!(matches!(raced, LaunchTicketIssuance::DeviceUnknown));
    let rows = sql_query("SELECT count(*) = 1 AS allowed FROM mp_dist.launch_ticket")
        .get_result::<PermissionCheck>(&mut admin)
        .unwrap();
    assert!(rows.allowed);
}
