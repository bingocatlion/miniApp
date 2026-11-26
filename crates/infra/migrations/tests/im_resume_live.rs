//! Live PostgreSQL privileges and expiration contract for shared v2 resume.
#![cfg(feature = "im")]

mod common;

use common::*;
use diesel::connection::SimpleConnection;
use mp_migrations::runner::{self, MigrationSet};

/// Applies the production runner and verifies that only exact claims can read the cache.
#[test]
#[ignore = "uses the throwaway loopback PG17 database of scripts/migrate/test-env.sh"]
fn wire2_resume_requires_an_exact_claim_and_purges_only_expired_rows() {
    fresh();
    runner::up(&migrator_url(), MigrationSet::CoreIm).expect("apply core and IM migrations");
    let function = "ab_im.take_wire2_resume(bytea,text,bytea)";
    assert_all(&[
        &policy("ab_im.wire2_resume_sessions", "p_tenant_isolation"),
        "has_table_privilege('ab_im_app', 'ab_im.wire2_resume_sessions', 'INSERT')",
        "NOT has_table_privilege('ab_im_app', 'ab_im.wire2_resume_sessions', 'SELECT,UPDATE,DELETE')",
        "NOT has_table_privilege('ab_im_readonly', 'ab_im.wire2_resume_sessions', 'SELECT')",
        "NOT has_table_privilege('mp_ops_readonly', 'ab_im.wire2_resume_sessions', 'SELECT')",
        &format!("has_function_privilege('ab_im_app', '{function}', 'EXECUTE')"),
        &format!("NOT has_function_privilege('ab_im_readonly', '{function}', 'EXECUTE')"),
    ]);

    let tenant = "11111111-1111-1111-1111-111111111111";
    exec(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Resume', 'resume.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox');"
    ));
    let mut conn = runner::connect(&super_url()).unwrap();
    conn.batch_execute(&format!(
        "BEGIN; SET LOCAL ROLE ab_im_app;
         SELECT set_config('ab.tenant_id', '{tenant}', true);
         INSERT INTO ab_im.wire2_resume_sessions (
             token_hash, app_ref, static_key_hash, tenant_id, app_id, user_id, device_id, protocol_session_id,
             auth_session_id, account_ref, session_expires_at_us, gate, push_state, expires_at
         )
         SELECT decode(lpad(to_hex(n), 64, '0'), 'hex'), 'app_bound', decode(repeat('23', 32), 'hex'),
                '{tenant}', 7, 10, 11, 12, '33333333-3333-3333-3333-333333333333',
                'acct_10', 0, 1, decode('0801', 'hex'),
                CASE WHEN n < 502 THEN now() - interval '1 minute' ELSE now() + interval '5 minutes' END
         FROM generate_series(0, 503) AS n;
         COMMIT;"
    )).expect("the app can insert only within its tenant transaction");

    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let claim_hash = "decode(lpad(to_hex(502), 64, '0'), 'hex')";
    let device_hash = "decode(repeat('23', 32), 'hex')";
    for (app, device_key) in [
        ("app_other", device_hash),
        ("app_bound", "decode(repeat('24', 32), 'hex')"),
    ] {
        assert!(yes(
            &mut conn,
            &format!("(SELECT count(*) FROM ab_im.take_wire2_resume({claim_hash}, '{app}', {device_key})) = 0"),
        ));
    }
    let claim = format!("ab_im.take_wire2_resume({claim_hash}, 'app_bound', {device_hash})");
    assert!(yes(&mut conn, &format!(
        "(SELECT NOT expired AND gate = 1 AND auth_session_id = '33333333-3333-3333-3333-333333333333'
          FROM {claim})",
    )));
    assert!(yes(
        &mut conn,
        &format!("(SELECT count(*) FROM {claim}) = 0")
    ));
    assert!(yes(&mut conn, "ab_im.purge_expired_wire2_resumes()"));
    conn.batch_execute("RESET ROLE").unwrap();
    assert!(yes(
        &mut conn,
        "(SELECT count(*) FROM ab_im.wire2_resume_sessions) = 3",
    ));
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    assert!(yes(&mut conn, "NOT ab_im.purge_expired_wire2_resumes()"));
    conn.batch_execute("RESET ROLE").unwrap();
    assert!(yes(
        &mut conn,
        "(SELECT count(*) FROM ab_im.wire2_resume_sessions WHERE expires_at > now()) = 1
         AND (SELECT count(*) FROM ab_im.wire2_resume_sessions) = 1",
    ));
}
