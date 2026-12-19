//! PostgreSQL contracts for host session binding and device quotas.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Barrier;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Bool, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::diesel_impl::{
    device_binding::{DeviceBindingError, DeviceBindingRepository},
    device_key::DeviceScope,
    device_session::DeviceSessionRepository,
    host_session::{HostSessionError, HostSessionRepository, HostSessionRequest},
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Races two scoped requests for the tenth device slot and renews the winning device.
#[test]
fn should_bind_only_one_last_device_slot_and_renew_a_bound_host_session() {
    let url = pg_test_db::fresh_database_url("device_binding");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let sibling_host = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Binding','device-binding.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
           ('{host}','{tenant}','binding-host','Binding',ARRAY['web']),
           ('{sibling_host}','{tenant}','binding-sibling','Sibling',ARRAY['web']);"
    )).unwrap();
    let auth_connection = || {
        let mut conn = PgConnection::establish(&url).unwrap();
        conn.batch_execute("SET ROLE mp_auth_app").unwrap();
        conn
    };
    let mut conn = auth_connection();
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let host_token = HostSessionRepository::issue(
        &mut conn,
        scope,
        HostSessionRequest {
            host_user_id: "binding-user",
            profile: None,
            ttl_secs: None,
        },
        now,
    )
    .unwrap();
    let hash = host_token.token.hash();

    let left = Uuid::now_v7();
    let right = Uuid::now_v7();
    let sibling_device = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key(tenant_id,host_app_id,user_id,device_hash,public_key)
         SELECT '{tenant}', '{host}', u.id, decode(repeat(lpad(to_hex(n),2,'0'),32),'hex'),
                decode(repeat('02',32),'hex')
         FROM mp_auth.mp_user u CROSS JOIN generate_series(1,9) AS n
         WHERE u.tenant_id = '{tenant}' AND u.host_app_id = '{host}';
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{left}','{tenant}','{host}',decode(repeat('f1',32),'hex'),decode(repeat('02',32),'hex')),
           ('{right}','{tenant}','{host}',decode(repeat('f2',32),'hex'),decode(repeat('02',32),'hex')),
           ('{sibling_device}','{tenant}','{sibling_host}',decode(repeat('f3',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    assert!(matches!(
        DeviceBindingRepository::issue(
            &mut conn,
            DeviceScope {
                host_app_id: sibling_host,
                ..scope
            },
            sibling_device,
            &[2; 32],
            Some(&hash),
            "production",
            now,
        ),
        Err(DeviceBindingError::InvalidBinding)
    ));
    let connections = [(auth_connection(), left), (auth_connection(), right)];
    let barrier = Barrier::new(2);
    let outcomes = std::thread::scope(|threads| {
        let tasks: Vec<_> = connections
            .into_iter()
            .map(|(mut conn, device)| {
                let barrier = &barrier;
                let hash = &hash;
                threads.spawn(move || {
                    barrier.wait();
                    (
                        device,
                        DeviceBindingRepository::issue(
                            &mut conn,
                            scope,
                            device,
                            &[2; 32],
                            Some(hash),
                            "production",
                            now,
                        ),
                    )
                })
            })
            .collect();
        tasks
            .into_iter()
            .map(|task| task.join().unwrap())
            .collect::<Vec<_>>()
    });
    let [(left, left_result), (right, right_result)] = outcomes.try_into().ok().unwrap();
    let (winner, loser, issued) = match (left_result, right_result) {
        (Ok(issued), Err(DeviceBindingError::DeviceLimit)) => (left, right, issued),
        (Err(DeviceBindingError::DeviceLimit), Ok(issued)) => (right, left, issued),
        (left, right) => panic!(
            "unexpected slot outcomes: {:?}, {:?}",
            left.err(),
            right.err()
        ),
    };
    let user = issued.user_id.unwrap();
    assert!(
        DeviceSessionRepository::lookup(&mut conn, issued.token.expose(), now)
            .unwrap()
            .is_some_and(
                |binding| binding.user_id == Some(user) && binding.host_session_id.is_some()
            )
    );
    let unbound =
        diesel::sql_query("SELECT user_id IS NULL AS ok FROM mp_auth.device_key WHERE id = $1")
            .bind::<SqlUuid, _>(loser)
            .get_result::<Check>(&mut owner)
            .unwrap();
    assert!(unbound.ok);
    assert!(matches!(
        DeviceBindingRepository::issue(
            &mut conn,
            scope,
            winner,
            &[2; 32],
            Some(&[0x31; 32]),
            "production",
            now
        ),
        Err(DeviceBindingError::InvalidBinding)
    ));
    let renewal = DeviceBindingRepository::issue(
        &mut conn,
        scope,
        winner,
        &[2; 32],
        None,
        "production",
        now + Duration::hours(25),
    )
    .unwrap();
    assert_eq!(renewal.user_id, Some(user));
    assert!(matches!(
        DeviceBindingRepository::issue(
            &mut conn,
            scope,
            winner,
            &[2; 32],
            Some(&hash),
            "production",
            now + Duration::days(8)
        ),
        Err(DeviceBindingError::InvalidBinding)
    ));

    let revoke_at = now + Duration::hours(25);
    let rolled_back = conn.transaction::<(), HostSessionError, _>(|conn| {
        assert!(HostSessionRepository::revoke(
            conn,
            scope,
            "binding-user",
            revoke_at
        )?);
        Err(HostSessionError::Invalid("fixture rollback"))
    });
    assert!(matches!(
        rolled_back,
        Err(HostSessionError::Invalid("fixture rollback"))
    ));
    assert!(
        DeviceSessionRepository::lookup(&mut conn, renewal.token.expose(), revoke_at)
            .unwrap()
            .is_some()
    );

    let sibling_scope = DeviceScope {
        host_app_id: sibling_host,
        ..scope
    };
    let sibling = HostSessionRepository::issue(
        &mut conn,
        sibling_scope,
        HostSessionRequest {
            host_user_id: "binding-user",
            profile: None,
            ttl_secs: None,
        },
        revoke_at,
    )
    .unwrap();
    let sibling_device_session = DeviceBindingRepository::issue(
        &mut conn,
        sibling_scope,
        sibling_device,
        &[2; 32],
        Some(&sibling.token.hash()),
        "production",
        revoke_at,
    )
    .unwrap();
    let mut revoke_connection = auth_connection();
    let mut bind_connection = auth_connection();
    let barrier = Barrier::new(2);
    let (revoked, raced_binding) = std::thread::scope(|threads| {
        let revoke = threads.spawn(|| {
            barrier.wait();
            HostSessionRepository::revoke(&mut revoke_connection, scope, "binding-user", revoke_at)
        });
        let bind = threads.spawn(|| {
            barrier.wait();
            DeviceBindingRepository::issue(
                &mut bind_connection,
                scope,
                winner,
                &[2; 32],
                Some(&hash),
                "production",
                revoke_at,
            )
        });
        (revoke.join().unwrap(), bind.join().unwrap())
    });
    assert!(revoked.unwrap());
    if let Ok(issued) = raced_binding {
        assert!(
            DeviceSessionRepository::lookup(&mut conn, issued.token.expose(), revoke_at)
                .unwrap()
                .is_none()
        );
    } else {
        assert!(matches!(
            raced_binding,
            Err(DeviceBindingError::InvalidBinding)
        ));
    }
    assert!(DeviceSessionRepository::lookup(
        &mut conn,
        sibling_device_session.token.expose(),
        revoke_at
    )
    .unwrap()
    .is_some());
    assert!(!HostSessionRepository::revoke(&mut conn, scope, "binding-user", revoke_at).unwrap());
    let detached = diesel::sql_query(
        "SELECT user_id IS NULL AND bound_host_session_id IS NULL AS ok FROM mp_auth.device_key WHERE id = $1",
    )
    .bind::<SqlUuid, _>(winner)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(detached.ok);
    assert!(DeviceSessionRepository::lookup(
        &mut conn,
        renewal.token.expose(),
        now + Duration::hours(25)
    )
    .unwrap()
    .is_none());
    let guest = DeviceBindingRepository::issue(
        &mut conn,
        scope,
        winner,
        &[2; 32],
        None,
        "production",
        revoke_at,
    )
    .unwrap();
    assert!(guest.user_id.is_none());
}
