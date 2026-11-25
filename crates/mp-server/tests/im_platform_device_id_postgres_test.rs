//! PostgreSQL contract for deterministic platform device IDs in the existing IM registry.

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
    // Reference vectors for SHA-256("imdev\0" || UUID network bytes), high bit cleared.
    let expected = 1_217_413_624_639_483_776_i64;
    let legacy_id = 6_855_187_292_417_465_604_i64;
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Devices', 'device-id.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
         VALUES ('{host}', '{tenant}', 'hosts_devices', 'Device host', ARRAY['web']);
         INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key)
         VALUES ('{key}', '{tenant}', '{host}', decode(repeat('01', 32), 'hex'), decode(repeat('91', 32), 'hex')),
                ('{conflicting_key}', '{tenant}', '{host}', decode(repeat('02', 32), 'hex'), decode(repeat('92', 32), 'hex'));
         INSERT INTO ab_im.device_ids (device_id, created_at, updated_at) VALUES ({legacy_id}, 1, 1);
         SET ROLE ab_im_app;"
    ))
    .unwrap();

    assert_eq!(
        register_platform_device_id(&mut conn, key).unwrap(),
        expected
    );
    assert_eq!(
        register_platform_device_id(&mut conn, key).unwrap(),
        expected
    );
    assert_eq!(owner(&mut conn, expected), Some(key));
    assert!(matches!(
        register_platform_device_id(&mut conn, conflicting_key),
        Err(RepositoryError::AlreadyExists(_))
    ));
    assert_eq!(owner(&mut conn, legacy_id), None);
    assert!(matches!(
        register_platform_device_id(&mut conn, Uuid::nil()),
        Err(RepositoryError::Validation(_))
    ));
    assert!(register_platform_device_id(&mut conn, Uuid::from_u128(3)).is_err());

    conn.batch_execute(&format!(
        "RESET ROLE; DELETE FROM mp_auth.device_key WHERE id = '{key}'; SET ROLE ab_im_app;",
    ))
    .unwrap();
    assert_eq!(owner(&mut conn, expected), None);
}
