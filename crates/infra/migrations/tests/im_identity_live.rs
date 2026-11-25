//! Live migration contract for platform IM identity mappings and reserved session tables.
#![cfg(feature = "im")]

mod common;

use common::*;
use diesel::connection::SimpleConnection;
use mp_migrations::runner::{self, MigrationSet};

/// Checks conditional migration, writer privileges and row isolation for the platform IM schema.
#[test]
#[ignore = "uses the throwaway loopback PG17 database of scripts/migrate/test-env.sh"]
fn platform_im_mappings_are_im_only_and_tenant_scoped() {
    fresh_up();
    assert_all(&["to_regnamespace('mp_im') IS NULL"]);
    runner::up(&migrator_url(), MigrationSet::CoreIm).expect("apply IM migrations");
    runner::assert_no_pending(&service_url()).expect("IM migration check passes");

    let tables = ["mp_im.user_map", "mp_im.miniapp_bot", "mp_im.session"];
    for table in tables {
        assert_all(&[&exists(table), &policy(table, "p_tenant_isolation")]);
    }
    assert_all(&[
        "has_table_privilege('mp_im_app', 'mp_im.user_map', 'INSERT')",
        "has_table_privilege('mp_im_readonly', 'mp_im.user_map', 'SELECT')",
        "NOT has_table_privilege('mp_im_readonly', 'mp_im.user_map', 'INSERT')",
        "NOT has_table_privilege('mp_auth_app', 'mp_im.user_map', 'INSERT')",
    ]);

    let owner = "11111111-1111-1111-1111-111111111111";
    let foreign = "22222222-2222-2222-2222-222222222222";
    let user = "33333333-3333-3333-3333-333333333333";
    let miniapp = "44444444-4444-4444-4444-444444444444";
    exec(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
         ('{owner}', 'Owner', 'im-owner.example'), ('{foreign}', 'Foreign', 'im-foreign.example');"
    ));
    let mut conn = runner::connect(&super_url()).expect("fixture connection");
    conn.batch_execute(&format!(
        "BEGIN; SET LOCAL ROLE mp_im_app; SELECT set_config('ab.tenant_id', '{owner}', true);
         INSERT INTO mp_im.user_map (tenant_id, mp_user_id, im_user_id)
         VALUES ('{owner}', '{user}', 701);
         INSERT INTO mp_im.miniapp_bot (tenant_id, miniapp_id, im_app_id, im_user_id)
         VALUES ('{owner}', '{miniapp}', 91, 702);
         INSERT INTO mp_im.session (tenant_id, miniapp_id, user_id, kind, im_chat_id)
         VALUES ('{owner}', '{miniapp}', '{user}', 'support', 801);
         COMMIT;"
    ))
    .expect("tenant writer creates its mappings and reserved session row");

    for (tenant, expected) in [("", 0), (foreign, 0), (owner, 1)] {
        conn.batch_execute(&format!(
            "BEGIN; SET LOCAL ROLE mp_im_app; SELECT set_config('ab.tenant_id', '{tenant}', true);"
        ))
        .unwrap();
        for table in tables {
            let count = format!("(SELECT count(*) FROM {table}) = {expected}");
            assert!(yes(&mut conn, &count));
        }
        conn.batch_execute("ROLLBACK").unwrap();
    }
}
