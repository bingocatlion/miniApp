#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Barrier;

use diesel::connection::SimpleConnection;
use diesel::{Connection, PgConnection};
use mp_server::repository::diesel_impl::envelope_sync::{
    begin_envelope_sync, has_sync_baseline, read_account_state, record_sync_baseline,
    AccountStateDifference, InitialSyncPositions,
};
use mp_server::repository::{AuthSessionScope, RepositoryError};
use mp_server::updates::types::UpdatePartitionKey;
use uuid::Uuid;

/// First sync reports the full-width device and account cursors in their authorized scopes.
#[test]
fn first_sync_returns_wide_positions_in_scope() {
    let url = pg_test_db::fresh_database_url("envelope_initial_positions");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign = Uuid::now_v7();
    let high = 1_i64 << 32;
    let [pts_key, other_user_pts, other_host_pts, foreign_pts] =
        [(7, 10), (7, 20), (9, 10), (8, 10)]
            .map(|(app_id, user_id)| UpdatePartitionKey::User { app_id, user_id }.to_db_key());
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'Inbox', 'inbox.example'), ('{foreign}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{foreign}', 8, mp_platform.uuid_v7(), 'sandbox');
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq)
         VALUES ('{tenant}', 7, 10, {high} + 28), ('{tenant}', 7, 20, 3),
                ('{tenant}', 9, 10, 5), ('{foreign}', 8, 10, 7);
         INSERT INTO ab_im.pts_counters (partition_key, counter_value)
         VALUES ('{pts_key}', {high} + 33), ('{other_user_pts}', 3),
                ('{other_host_pts}', 5), ('{foreign_pts}', 7);
         INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts, acked_qts)
         VALUES ('{tenant}', 7, 10, 11, {high} + 24, {high} + 17),
                ('{tenant}', 7, 20, 11, 3, 2),
                ('{tenant}', 9, 10, 11, 5, 4),
                ('{foreign}', 8, 10, 11, 7, 6);
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    let identity = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    assert_eq!(
        begin_envelope_sync(&mut conn, &identity).unwrap(),
        InitialSyncPositions {
            pts: high + 33,
            seq: high + 28,
            acked_qts: high + 17,
            established_baseline: true,
        },
    );

    let resumed = AuthSessionScope {
        protocol_session_id: 21,
        ..identity.clone()
    };
    assert!(has_sync_baseline(&mut conn, &resumed).unwrap());
    assert_eq!(
        begin_envelope_sync(&mut conn, &resumed).unwrap(),
        InitialSyncPositions {
            pts: high + 33,
            seq: high + 28,
            acked_qts: high + 17,
            established_baseline: false,
        },
    );

    let new_device = AuthSessionScope {
        device_id: 12,
        auth_session_id: Uuid::now_v7(),
        ..identity.clone()
    };
    assert_eq!(
        begin_envelope_sync(&mut conn, &new_device).unwrap(),
        InitialSyncPositions {
            pts: high + 33,
            seq: high + 28,
            acked_qts: 0,
            established_baseline: true,
        },
    );
    let new_user = AuthSessionScope {
        user_id: 21,
        auth_session_id: Uuid::now_v7(),
        ..identity.clone()
    };
    assert_eq!(
        begin_envelope_sync(&mut conn, &new_user).unwrap(),
        InitialSyncPositions {
            pts: 0,
            seq: 0,
            acked_qts: 0,
            established_baseline: true,
        },
    );
    let wrong_tenant = AuthSessionScope {
        tenant_id: foreign,
        ..identity
    };
    assert!(matches!(
        begin_envelope_sync(&mut conn, &wrong_tenant),
        Err(RepositoryError::Validation(_))
    ));
}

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

/// Checks the retained floor, account/device boundaries and covered position of each page.
#[test]
fn account_state_difference_checks_floor_and_positions() {
    let url = pg_test_db::fresh_database_url("envelope_seq_page");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign_tenant = Uuid::now_v7();
    let high = 1_i64 << 32;
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'State', 'state.example'), ('{foreign_tenant}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{foreign_tenant}', 8, mp_platform.uuid_v7(), 'sandbox');
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq, seq_floor, entries)
         VALUES ('{tenant}', 7, 10, {high} + 9, {high} + 1, 2),
                ('{tenant}', 7, 20, {high} + 9, {high} + 1, 1),
                ('{tenant}', 9, 10, {high} + 9, {high} + 1, 1),
                ('{foreign_tenant}', 8, 10, {high} + 9, {high} + 1, 1);
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, removed, data, rev)
         VALUES ('{tenant}', 7, 10, 'dialog:pinned', {high} + 3, false, decode('1234', 'hex'), 2),
                ('{tenant}', 7, 10, 'dialog:unread', {high} + 6, true, NULL, 3),
                ('{tenant}', 7, 20, 'other-user', {high} + 5, false, NULL, 1),
                ('{tenant}', 9, 10, 'other-host', {high} + 7, false, NULL, 1),
                ('{foreign_tenant}', 8, 10, 'other-tenant', {high} + 8, false, NULL, 1);
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    let account = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    assert!(matches!(
        read_account_state(&mut conn, &account, high, None),
        Ok(AccountStateDifference::TooLong { head_seq }) if head_seq == high + 9
    ));
    let AccountStateDifference::Page {
        entries,
        covered_seq,
        head_seq,
        has_more,
    } = read_account_state(&mut conn, &account, high + 1, Some(1)).unwrap()
    else {
        panic!("expected first state page");
    };
    assert_eq!(
        (covered_seq, head_seq, has_more),
        (high + 3, high + 9, true)
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (
            &*entries[0].entity_key,
            entries[0].seq,
            entries[0].data.as_deref(),
            entries[0].rev
        ),
        ("dialog:pinned", high + 3, Some([0x12, 0x34].as_slice()), 2)
    );

    let other_device = AuthSessionScope {
        device_id: 12,
        auth_session_id: Uuid::now_v7(),
        ..account.clone()
    };
    let AccountStateDifference::Page {
        entries,
        covered_seq,
        head_seq,
        has_more,
    } = read_account_state(&mut conn, &other_device, covered_seq, Some(0)).unwrap()
    else {
        panic!("expected the last account state page on another device");
    };
    assert_eq!(
        (covered_seq, head_seq, has_more),
        (high + 9, high + 9, false)
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (&*entries[0].entity_key, entries[0].seq, entries[0].rev),
        ("dialog:unread", high + 6, 3)
    );
    assert!(entries[0].removed && entries[0].data.is_none());

    for (after, limit, error) in [
        (-1, None, "PERSISTENT_TIMESTAMP_INVALID"),
        (high, Some(-1), "LIMIT_INVALID"),
        (high + 10, Some(1), "SYNC_POSITION_AHEAD"),
    ] {
        assert!(matches!(
            read_account_state(&mut conn, &account, after, limit),
            Err(RepositoryError::Validation(message)) if message == error
        ));
    }
    let empty = AuthSessionScope {
        user_id: 77,
        ..account
    };
    assert!(matches!(
        read_account_state(&mut conn, &empty, 0, None),
        Ok(AccountStateDifference::Page { entries, covered_seq: 0, head_seq: 0, has_more: false })
            if entries.is_empty()
    ));

    conn.batch_execute(&format!(
        "RESET ROLE;
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq, entries)
         VALUES ('{tenant}', 7, 77, 1001, 1001);
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, rev)
         SELECT '{tenant}', 7, 77, 'page:' || seq, seq, 1 FROM generate_series(1, 1001) AS seq;
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    for (limit, bound) in [(None, 500), (Some(i32::MAX), 1000)] {
        assert!(matches!(
            read_account_state(&mut conn, &empty, 0, limit),
            Ok(AccountStateDifference::Page { entries, covered_seq, head_seq: 1001, has_more: true })
                if covered_seq == bound && entries.len() == bound as usize
        ));
    }
}
