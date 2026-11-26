//! Live PostgreSQL contract for the envelope v2 session and cursor tables.
#![cfg(feature = "im")]

mod common;

use common::*;
use diesel::connection::SimpleConnection;
use mp_migrations::runner::{self, MigrationSet};

/// Exercises real roles, BIGINT cursors and the isolation of two authorizations on one device.
#[test]
#[ignore = "uses the throwaway loopback PG17 database of scripts/migrate/test-env.sh"]
fn envelope_storage_is_tenant_scoped_and_cursors_are_monotonic() {
    fresh();
    runner::up(&migrator_url(), MigrationSet::CoreIm).expect("apply core and IM migrations");
    assert_all(&[
        &exists("ab_im.im_device_qts"),
        &exists("ab_im.im_state_counters"),
        &exists("ab_im.im_sync_sessions"),
        &policy("ab_im.im_device_qts", "p_tenant_isolation"),
        &policy("ab_im.im_state_counters", "p_tenant_isolation"),
        &policy("ab_im.im_sync_sessions", "p_tenant_isolation"),
        "NOT has_table_privilege('ab_im_app', 'mp_platform.async_job', 'INSERT,UPDATE')",
        "has_function_privilege('ab_im_app', 'ab_im.enqueue_device_ready(bigint,bigint,bigint,uuid)', 'EXECUTE')",
        "has_function_privilege('ab_im_app', 'ab_im.release_device_ready(bigint,bigint,bigint,uuid)', 'EXECUTE')",
        "NOT has_function_privilege('ab_im_readonly', 'ab_im.enqueue_device_ready(bigint,bigint,bigint,uuid)', 'EXECUTE')",
    ]);
    for table in [
        "ab_im.im_qts_payloads",
        "ab_im.im_qts_entries",
        "ab_im.im_state_entries",
    ] {
        assert_all(&[&exists(table), &policy(table, "p_tenant_isolation")]);
    }

    let tenant = "11111111-1111-1111-1111-111111111111";
    let other_tenant = "22222222-2222-2222-2222-222222222222";
    let session_one = "33333333-3333-3333-3333-333333333333";
    let session_two = "44444444-4444-4444-4444-444444444444";
    exec(&format!(
        "INSERT INTO public.tenants (id, name, domain)
         VALUES ('{tenant}', 'one', 'one.example'), ('{other_tenant}', 'two', 'two.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{other_tenant}', 8, mp_platform.uuid_v7(), 'sandbox');"
    ));

    let mut c = runner::connect(&super_url()).expect("fixture admin connection");
    c.batch_execute(&format!(
        "BEGIN; SET LOCAL ROLE ab_im_app;
         SELECT set_config('ab.tenant_id', '{tenant}', true);
         INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts)
         VALUES ('{tenant}', 7, 10, 11, 4294967296);
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq)
         VALUES ('{tenant}', 7, 10, 4294967297);
         WITH payload AS (
           INSERT INTO ab_im.im_qts_payloads
             (tenant_id, app_id, kind, sender_user_id, txn_id, event_type, body, date_ms, expires_at)
           VALUES ('{tenant}', 7, 2, 12, 'request-1', 'opaque-event', decode('1234', 'hex'), 1, now() + interval '1 day')
           RETURNING payload_id
         )
         INSERT INTO ab_im.im_qts_entries
           (tenant_id, app_id, user_id, device_id, qts, kind, payload_id, date_ms, expires_at)
         SELECT '{tenant}', 7, 10, 11, 4294967296, 2, payload_id, 1, now() + interval '1 day' FROM payload;
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, removed, rev)
         VALUES ('{tenant}', 7, 10, 'dialogs:0:pinned_order', 4294967297, true, 1);
         INSERT INTO ab_im.im_sync_sessions (tenant_id, app_id, user_id, device_id, auth_session_id)
         VALUES ('{tenant}', 7, 10, 11, '{session_one}'), ('{tenant}', 7, 10, 11, '{session_two}');
         UPDATE ab_im.im_sync_sessions SET first_state_at = now()
          WHERE app_id = 7 AND user_id = 10 AND device_id = 11 AND auth_session_id = '{session_one}';
         COMMIT;"
    ))
    .expect("tenant creates device and account positions");

    for condition in [
        "(SELECT last_qts FROM ab_im.im_device_qts WHERE app_id = 7) = 4294967296",
        "(SELECT seq FROM ab_im.im_state_counters WHERE app_id = 7) = 4294967297",
        "(SELECT encode(p.body, 'hex') FROM ab_im.im_qts_entries e JOIN ab_im.im_qts_payloads p USING (tenant_id, app_id, payload_id) WHERE e.qts = 4294967296) = '1234'",
        "(SELECT removed FROM ab_im.im_state_entries WHERE seq = 4294967297)",
        "(SELECT count(*) FROM ab_im.im_sync_sessions WHERE app_id = 7 AND first_state_at IS NOT NULL) = 1",
    ] {
        assert!(yes(&mut c, condition), "{condition}");
    }

    for scope in ["", other_tenant] {
        c.batch_execute(&format!(
            "BEGIN; SET LOCAL ROLE ab_im_app; SELECT set_config('ab.tenant_id', '{scope}', true);"
        ))
        .expect("apply alternate tenant scope");
        assert!(yes(
            &mut c,
            "(SELECT count(*) FROM ab_im.im_device_qts) = 0"
        ));
        assert!(yes(
            &mut c,
            "(SELECT count(*) FROM ab_im.im_state_counters) = 0"
        ));
        assert!(yes(
            &mut c,
            "(SELECT count(*) FROM ab_im.im_sync_sessions) = 0"
        ));
        for table in [
            "ab_im.im_qts_payloads",
            "ab_im.im_qts_entries",
            "ab_im.im_state_entries",
        ] {
            assert!(yes(&mut c, &format!("(SELECT count(*) FROM {table}) = 0")));
        }
        c.batch_execute("ROLLBACK").unwrap();
    }

    c.batch_execute(&format!(
        "BEGIN; SET LOCAL ROLE ab_im_app;
         SELECT set_config('ab.tenant_id', '{tenant}', true);
         SAVEPOINT invalid_scope;"
    ))
    .unwrap();
    assert!(c
        .batch_execute(&format!(
            "INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id)
             VALUES ('{tenant}', 8, 10, 11)"
        ))
        .is_err());
    c.batch_execute("ROLLBACK TO invalid_scope; SAVEPOINT invalid_cursor;")
        .unwrap();
    assert!(c
        .batch_execute("UPDATE ab_im.im_device_qts SET last_qts = 1")
        .is_err());
    c.batch_execute("ROLLBACK TO invalid_cursor;").unwrap();
    assert!(c
        .batch_execute("UPDATE ab_im.im_device_qts SET acked_qts = last_qts + 1")
        .is_err());
    c.batch_execute("ROLLBACK TO invalid_cursor;").unwrap();
    assert!(c
        .batch_execute("UPDATE ab_im.im_state_counters SET seq = 1")
        .is_err());
    c.batch_execute("ROLLBACK TO invalid_cursor;").unwrap();
    assert!(c
        .batch_execute("UPDATE ab_im.im_sync_sessions SET first_state_at = NULL WHERE first_state_at IS NOT NULL")
        .is_err());
    c.batch_execute("ROLLBACK").unwrap();
}
