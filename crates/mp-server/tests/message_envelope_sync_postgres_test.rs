#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Barrier;

use diesel::connection::SimpleConnection;
use diesel::{Connection, PgConnection};
use mp_server::repository::diesel_impl::envelope_sync::{has_sync_baseline, record_sync_baseline};
use mp_server::repository::{AuthSessionScope, RepositoryError};
use uuid::Uuid;

/// Verifies one persisted baseline per authorization, including concurrent first sync and resume.
#[test]
fn first_sync_is_atomic_and_isolated_by_authorization() {
    let url = pg_test_db::fresh_database_url("envelope_sync_baseline");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign_tenant = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'Inbox', 'inbox.example'), ('{foreign_tenant}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{foreign_tenant}', 8, mp_platform.uuid_v7(), 'sandbox');
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    let first = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    let fresh_login = AuthSessionScope {
        auth_session_id: Uuid::now_v7(),
        ..first.clone()
    };
    let resumed = AuthSessionScope {
        protocol_session_id: 21,
        ..first.clone()
    };
    let other_device = AuthSessionScope {
        device_id: 12,
        ..first.clone()
    };
    let other_host = AuthSessionScope {
        app_id: 9,
        ..first.clone()
    };
    let foreign = AuthSessionScope {
        tenant_id: foreign_tenant,
        app_id: 8,
        ..first.clone()
    };
    let mismatch = AuthSessionScope {
        tenant_id: foreign_tenant,
        ..first.clone()
    };
    let invalid = AuthSessionScope {
        auth_session_id: Uuid::nil(),
        ..first.clone()
    };

    assert!(!has_sync_baseline(&mut conn, &first).unwrap());
    assert!(record_sync_baseline(&mut conn, &first).unwrap());
    assert!(has_sync_baseline(&mut conn, &resumed).unwrap());
    assert!(!record_sync_baseline(&mut conn, &resumed).unwrap());
    for independent in [&fresh_login, &other_device, &other_host, &foreign] {
        assert!(!has_sync_baseline(&mut conn, independent).unwrap());
    }
    for rejected in [&mismatch, &invalid] {
        assert!(matches!(
            has_sync_baseline(&mut conn, rejected),
            Err(RepositoryError::Validation(_))
        ));
        assert!(matches!(
            record_sync_baseline(&mut conn, rejected),
            Err(RepositoryError::Validation(_))
        ));
    }

    let auth_session = fresh_login.auth_session_id;
    conn.batch_execute(&format!(
        "BEGIN;
         SELECT set_config('ab.tenant_id', '{tenant}', true);
         INSERT INTO ab_im.im_sync_sessions
           (tenant_id, app_id, user_id, device_id, auth_session_id, created_at)
         VALUES ('{tenant}', 7, 10, 11, '{auth_session}', now() - interval '1 day');
         COMMIT;"
    ))
    .unwrap();
    assert!(!has_sync_baseline(&mut conn, &fresh_login).unwrap());
    let [mut left, mut right] = [(); 2].map(|()| {
        let mut peer = PgConnection::establish(&url).unwrap();
        peer.batch_execute("SET ROLE ab_im_app").unwrap();
        peer
    });
    let barrier = Barrier::new(2);
    let record = |peer: &mut PgConnection| {
        barrier.wait();
        record_sync_baseline(peer, &fresh_login).unwrap()
    };
    std::thread::scope(|scope| {
        let one = scope.spawn(|| record(&mut left));
        let two = scope.spawn(|| record(&mut right));
        assert_ne!(one.join().unwrap(), two.join().unwrap());
    });
    assert!(has_sync_baseline(&mut conn, &fresh_login).unwrap());
    assert!(has_sync_baseline(&mut conn, &first).unwrap());
}
