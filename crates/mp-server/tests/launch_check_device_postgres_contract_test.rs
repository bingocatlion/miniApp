#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    sql_query,
    sql_types::{Bool, Text, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::diesel_impl::device_key::{DeviceKeyRepository, DeviceScope};
use uuid::Uuid;

#[derive(QueryableByName)]
struct PermissionCheck {
    #[diesel(sql_type = Bool)]
    allowed: bool,
}

/// Allows distribution to resolve one verified device without granting key-table reads.
#[test]
fn should_read_launch_device_hash_only_for_the_authenticated_tenant_and_host() {
    // given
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
    let mut dist = PgConnection::establish(dist_url.as_str()).unwrap();
    let scope = DeviceScope {
        tenant_id,
        host_app_id,
    };

    // when / then
    assert_eq!(
        DeviceKeyRepository::launch_device_hash(&mut dist, scope, device_key_id).unwrap(),
        Some([0xaa; 32])
    );
    let table_access =
        sql_query("SELECT has_any_column_privilege($1, 'mp_auth.device_key', 'SELECT') AS allowed")
            .bind::<Text, _>(&login)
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
