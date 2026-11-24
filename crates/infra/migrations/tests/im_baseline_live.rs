//! f2 task 6.7 / ADR-0007: the im set (0100_ab_im_baseline) runs after the core set on an empty database, keeps the
//! core tables in public, leaves out the P2P tables of ADR-0001, isolates ab_im by tenant and reverts cleanly.
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrations --features im --test im_baseline_live -- --ignored --test-threads=1
#![cfg(feature = "im")]

mod common;

use common::*;
use diesel::connection::SimpleConnection;
use diesel::{migration::MigrationSource, pg::Pg};
use diesel_migrations::MigrationHarness;
use mp_migrations::runner::{self, MigrationSet};

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn should_run_core_then_im_and_keep_core_tables_out_of_ab_im() {
    fresh();
    let core = runner::up(&migrator_url(), MigrationSet::Core).expect("up core");
    let core_versions = migration_versions("core");
    assert_eq!(core.applied, core_versions);
    assert_all(&["to_regnamespace('ab_im') IS NULL"]);
    let e = runner::assert_no_pending(&service_url()).expect_err("im build: baseline pending");
    assert_eq!(e.exit_code(), 3);

    let im = runner::up(&migrator_url(), MigrationSet::CoreIm).expect("up core,im");
    let im_versions = migration_versions("im");
    assert_eq!(
        im.applied, im_versions,
        "only IM migrations should be added"
    );
    assert!(runner::up(&migrator_url(), MigrationSet::CoreIm)
        .expect("second up")
        .applied
        .is_empty());
    let s = runner::check(&service_url()).expect("ready with ab_im");
    assert_eq!(
        (s.applied, s.pending.len()),
        (core_versions.len() + im_versions.len(), 0)
    );
    runner::assert_no_pending(&service_url()).expect("startup assertion passes");

    assert_all(&[
        // core tables stay in public, never in ab_im (ADR-0002, ADR-0007)
        &exists("public.users"),
        &exists("public.auth_refresh_sessions"),
        &exists("public.auth_session_outbox"),
        "to_regclass('ab_im.users') IS NULL",
        "to_regclass('ab_im.auth_refresh_sessions') IS NULL",
        "to_regclass('ab_im.auth_session_outbox') IS NULL",
        "NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid = 'public.auth_refresh_sessions'::regclass AND NOT tgisinternal \
           AND tgname = 'authorization_policy_expiry_after_session_write')",
        // ADR-0001: the P2P tables come with ab_im_p2p (f5), the call state table is part of the baseline
        "to_regclass('ab_im.p2p_peers') IS NULL",
        "to_regclass('ab_im.p2p_mailbox_items') IS NULL",
        &exists("ab_im.p2p_call_states"),
        // ADR-0002 im group and the IM tables upstream left in public
        &exists("ab_im.admin_logs"),
        &exists("ab_im.documents"),
        &exists("ab_im.moderation_reports"),
        "to_regclass('public.documents') IS NULL AND to_regclass('public.admin_logs') IS NULL",
        "to_regclass('public.audit_logs') IS NULL AND to_regclass('public.matchmaking') IS NULL",
        "to_regnamespace('ab_platform') IS NULL",
        // references to core tables
        "EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'ab_im.documents'::regclass AND contype = 'f' \
           AND confrelid = 'public.users'::regclass)",
        "EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'ab_im.documents'::regclass AND contype = 'f' \
           AND confrelid = 'public.files'::regclass)",
        // RLS: upstream ab_im_rls template plus rls.sql worker / ops policies
        &policy("ab_im.protocol_messages", "p_tenant_isolation"),
        &policy("ab_im.protocol_messages", "p_worker_all"),
        &policy("ab_im.moderation_reports", "p_ops_read"),
        "(SELECT r.rolname FROM pg_namespace n JOIN pg_roles r ON r.oid = n.nspowner WHERE n.nspname = 'ab_im') = 'mp_migrator'",
        "EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'ab_im_worker')",
    ]);

    // fail closed: a service role without tenant sees no rows of a tenant table
    exec(
        "SET ROLE mp_migrator; \
         INSERT INTO public.tenants (id, name, domain) VALUES ('11111111-1111-1111-1111-111111111111', 't', 't.example'); \
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment) \
         VALUES ('11111111-1111-1111-1111-111111111111', 7, mp_platform.uuid_v7(), 'sandbox'); \
         RESET ROLE",
    );
    exec("GRANT ab_im_app TO mp_service_local");
    let mut c = runner::connect(&service_url()).expect("service");
    assert!(yes(
        &mut c,
        "(SELECT count(*) FROM ab_im.tenant_app_id_mappings) = 0"
    ));
    c.batch_execute(
        "BEGIN; SELECT set_config('ab.tenant_id', '11111111-1111-1111-1111-111111111111', true)",
    )
    .expect("tenant tx");
    assert!(yes(
        &mut c,
        "(SELECT count(*) FROM ab_im.tenant_app_id_mappings) = 1"
    ));
    c.batch_execute("ROLLBACK").expect("rollback");
    drop(c);
    exec("REVOKE ab_im_app FROM mp_service_local");

    // Revert the IM set by version rather than the highest timestamp across both sets.
    // Some core migrations were added after the IM baseline.
    let mut m = as_migrator();
    let mut migrations = MigrationSource::<Pg>::migrations(&runner::IM).expect("IM migrations");
    migrations.sort_by_key(|migration| migration.name().version().to_string());
    for migration in migrations.iter().rev() {
        m.revert_migration(migration.as_ref()).expect("IM down.sql");
    }
    drop(m);
    assert_all(&[
        "to_regnamespace('ab_im') IS NULL",
        &exists("public.users"),
        "(SELECT count(*) FROM public.tenants) = 1",
    ]);
    runner::up(&migrator_url(), MigrationSet::CoreIm).expect("re-apply");
    runner::check(&service_url()).expect("ready again");
}
