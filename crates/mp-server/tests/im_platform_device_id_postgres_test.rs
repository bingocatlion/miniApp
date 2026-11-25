//! PostgreSQL contract for deterministic platform device IDs in the existing IM registry.

use std::sync::Barrier;

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Nullable, Uuid as SqlUuid};
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};
use mp_server::messaging::protocol_storage::register_platform_device_id;
use mp_server::repository::RepositoryError;
use uuid::Uuid;

#[derive(QueryableByName)]
struct DeviceOwner {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    device_key_id: Option<Uuid>,
}

/// Reads the registered platform owner of one protocol device ID.
fn owner(conn: &mut PgConnection, device_id: i64) -> Option<Uuid> {
    diesel::sql_query("SELECT device_key_id FROM ab_im.device_ids WHERE device_id = $1")
        .bind::<BigInt, _>(device_id)
        .get_result::<DeviceOwner>(conn)
        .unwrap()
        .device_key_id
}

/// Confirms stable key bindings and preserves a prior legacy reservation at a colliding ID.
#[test]
fn should_derive_same_device_id_when_same_device_key() {
    let url = pg_test_db::fresh_database_url("platform_im_device_id");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let key = Uuid::from_u128(1);
    let conflicting_key = Uuid::from_u128(2);
    let previously_registered_key = Uuid::from_u128(4);
    let concurrent_key = Uuid::from_u128(5);
    let tenant_key = [0x31; 32];
    // Reference vectors for HMAC-SHA256(tenant_key, "imdev\0" || UUID network bytes).
    let expected = 2_331_334_919_312_116_945_i64;
    let legacy_id = 5_313_939_497_136_047_234_i64;
    let previously_registered_id = 4_555_844_490_131_984_577_i64;
    let concurrent_device_id = 8_905_300_139_260_306_481_i64;
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Devices', 'device-id.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
         VALUES ('{host}', '{tenant}', 'hosts_devices', 'Device host', ARRAY['web']);
         INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key)
         VALUES ('{key}', '{tenant}', '{host}', decode(repeat('01', 32), 'hex'), decode(repeat('91', 32), 'hex')),
                ('{conflicting_key}', '{tenant}', '{host}', decode(repeat('02', 32), 'hex'), decode(repeat('92', 32), 'hex')),
                ('{previously_registered_key}', '{tenant}', '{host}', decode(repeat('04', 32), 'hex'), decode(repeat('94', 32), 'hex')),
                ('{concurrent_key}', '{tenant}', '{host}', decode(repeat('05', 32), 'hex'), decode(repeat('95', 32), 'hex'));
         INSERT INTO ab_im.device_ids (device_id, created_at, updated_at) VALUES ({legacy_id}, 1, 1);
         INSERT INTO ab_im.device_ids (device_id, created_at, updated_at, device_key_id)
         VALUES ({previously_registered_id}, 1, 1, '{previously_registered_key}');
         SET ROLE ab_im_app;"
    ))
    .unwrap();

    assert_eq!(
        register_platform_device_id(&mut conn, key, &tenant_key).unwrap(),
        expected
    );
    assert_eq!(
        register_platform_device_id(&mut conn, key, &tenant_key).unwrap(),
        expected
    );
    assert_eq!(
        register_platform_device_id(&mut conn, previously_registered_key, &tenant_key).unwrap(),
        previously_registered_id
    );
    assert_eq!(owner(&mut conn, expected), Some(key));
    assert!(matches!(
        register_platform_device_id(&mut conn, conflicting_key, &tenant_key),
        Err(RepositoryError::AlreadyExists(_))
    ));
    assert_eq!(owner(&mut conn, legacy_id), None);
    assert!(matches!(
        register_platform_device_id(&mut conn, Uuid::nil(), &tenant_key),
        Err(RepositoryError::Validation(_))
    ));
    assert!(register_platform_device_id(&mut conn, Uuid::from_u128(3), &tenant_key).is_err());

    let barrier = Barrier::new(4);
    std::thread::scope(|scope| {
        let requests = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = PgConnection::establish(&url).unwrap();
                    conn.batch_execute("SET ROLE ab_im_app").unwrap();
                    barrier.wait();
                    register_platform_device_id(&mut conn, concurrent_key, &tenant_key).unwrap()
                })
            })
            .collect::<Vec<_>>();
        for request in requests {
            assert_eq!(request.join().unwrap(), concurrent_device_id);
        }
    });
    assert_eq!(owner(&mut conn, concurrent_device_id), Some(concurrent_key));

    conn.batch_execute(&format!(
        "RESET ROLE; DELETE FROM mp_auth.device_key WHERE id = '{key}'; SET ROLE ab_im_app;",
    ))
    .unwrap();
    assert_eq!(owner(&mut conn, expected), None);
}
