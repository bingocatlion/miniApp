//! PostgreSQL contracts for platform device identity (CT-18).
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Barrier;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection, sql_types::Bool, Connection, PgConnection, QueryableByName,
    RunQueryDsl,
};
use mp_server::repository::{
    diesel_impl::device_key::{DeviceKeyRepository, DeviceRegistration, DeviceScope},
    RepositoryError,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Verifies that only the authenticated scope can register a device and refresh its metadata.
#[test]
fn should_register_one_active_device_per_host_and_preserve_its_public_key() {
    let url = pg_test_db::fresh_database_url("platform_device_key");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    let host = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES
           ('{tenant}','First','device-key-first.example'), ('{other}','Second','device-key-second.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms) VALUES
           ('{host}','{tenant}','first-device-host','First',ARRAY['web']),
           ('{other_host}','{other}','second-device-host','Second',ARRAY['web']);"
    )).unwrap();
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let write = |conn: &mut PgConnection, tenant_id, host_app_id, hash, key, sdk_version, time| {
        DeviceKeyRepository::register(
            conn,
            DeviceScope {
                tenant_id,
                host_app_id,
            },
            DeviceRegistration {
                device_hash: hash,
                public_key: key,
                platform: "web",
                sdk_version,
            },
            time,
        )
    };
    let barrier = Barrier::new(4);
    let ids = std::thread::scope(|scope| {
        let attempts = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = PgConnection::establish(&url).unwrap();
                    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
                    barrier.wait();
                    write(&mut conn, tenant, host, &[1; 32], &[2; 32], "1.0", now).unwrap()
                })
            })
            .collect::<Vec<_>>();
        attempts
            .into_iter()
            .map(|attempt| attempt.join().unwrap())
            .collect::<Vec<_>>()
    });
    let id = ids[0];
    assert!(ids.iter().all(|registered| *registered == id));
    let refreshed_at = now + Duration::seconds(1);
    assert_eq!(
        write(
            &mut conn,
            tenant,
            host,
            &[1; 32],
            &[2; 32],
            "1.1",
            refreshed_at
        )
        .unwrap(),
        id
    );
    assert!(matches!(
        write(
            &mut conn,
            tenant,
            host,
            &[1; 32],
            &[3; 32],
            "2.0",
            refreshed_at
        ),
        Err(RepositoryError::AlreadyExists(_))
    ));
    assert!(matches!(
        write(&mut conn, tenant, other_host, &[4; 32], &[2; 32], "1.0", now),
        Err(RepositoryError::NotFound(_))
    ));
    let foreign_id = write(&mut conn, other, other_host, &[1; 32], &[2; 32], "1.0", now).unwrap();
    assert_ne!(id, foreign_id);
    assert_eq!(
        write(&mut conn, tenant, host, &[1; 32], &[2; 32], "older", now).unwrap(),
        id
    );
    let visible_without_scope =
        diesel::sql_query("SELECT count(*) = 0 AS ok FROM mp_auth.device_key")
            .get_result::<Check>(&mut conn)
            .unwrap();
    assert!(visible_without_scope.ok);
    let row_check = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.device_key) = 2 AND EXISTS (
           SELECT 1 FROM mp_auth.device_key WHERE id = '{id}' AND sdk_version = '1.1'
             AND last_seen_at = '{refreshed_at}'::timestamptz AND public_key = decode(repeat('02',32),'hex')
         ) AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(row_check.ok);
}
