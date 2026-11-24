//! f2 task 6.11: `mp-migrate check` fails, with a reason, on an un-isolated table, a pending migration and a
//! connection as the owner; it passes on the migrated database.
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrations --test check_fixtures -- --ignored --test-threads=1
// Core-set contract for the default build: an im build also requires the im set in `check`, which the im
// suite covers (tests/im_baseline_live.rs, tools/mp-migrate/tests/exit_code.rs).
#![cfg(not(feature = "im"))]

mod common;

use common::*;
use mp_migrations::runner::{self, RunError};

fn reasons(r: Result<runner::Status, RunError>) -> (usize, Vec<String>, i32) {
    match r {
        Err(e @ RunError::NotReady { .. }) => {
            let code = e.exit_code();
            match e {
                RunError::NotReady { pending, reasons } => (pending, reasons, code),
                _ => unreachable!(),
            }
        }
        other => panic!("expected NotReady, got {other:?}"),
    }
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn check_should_pass_then_fail_on_each_fixture_with_a_reason() {
    fresh_up();
    runner::check(&service_url()).expect("migrated database is ready");

    // fixture 1: a new table without tenant_id, policy or registration
    exec("SET ROLE mp_migrator; CREATE TABLE mp_saas.foo (id int PRIMARY KEY); RESET ROLE");
    let (pending, why, code) = reasons(runner::check(&service_url()));
    assert_eq!((pending, code), (0, 1));
    assert!(
        why.iter()
            .any(|l| l.starts_with("mp_saas.foo: not isolated")),
        "{why:?}"
    );
    exec("DROP TABLE mp_saas.foo");
    runner::check(&service_url()).expect("ready again");

    // fixture 2: one locked migration not applied
    let expected = migration_names("core");
    let latest = expected.last().expect("core migrations");
    revert_to(expected.len() - 1);
    let (pending, why, code) = reasons(runner::check(&service_url()));
    assert_eq!((pending, code), (1, 3), "{why:?}");
    assert!(
        why[0].starts_with(&format!("pending=1: {latest}")),
        "{why:?}"
    );
    let e = runner::assert_no_pending(&service_url()).expect_err("startup refuses");
    assert_eq!(e.exit_code(), 3);
    runner::up(&migrator_url(), runner::MigrationSet::Core).expect("re-apply");

    // fixture 3: connecting as (a member of) the owner mp_migrator
    let (pending, why, code) = reasons(runner::check(&migrator_url()));
    assert_eq!((pending, code), (0, 1));
    assert!(
        why.iter()
            .any(|l| l.starts_with("connection role must not own tables: mp_migrate_local")),
        "{why:?}"
    );
    // and as a superuser
    let (_, why, _) = reasons(runner::check(&super_url()));
    assert!(why.iter().any(|l| l.contains("is a superuser")), "{why:?}");

    runner::check(&service_url()).expect("ready at the end");
}
