//! L2 journey against a throwaway PG17 (never a developer or shared server):
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrations --test live_pg -- --ignored --test-threads=1
// Core-set contract for the default build: an im build also requires the im set in `check`, which the im
// suite covers (tests/im_baseline_live.rs, tools/mp-migrate/tests/exit_code.rs).
#![cfg(not(feature = "im"))]

mod common;

use common::*;
use mp_migrations::runner::{self, MigrationSet};

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn should_bootstrap_migrate_check_and_reset_without_touching_the_neighbour_database() {
    fresh();
    exec("DROP DATABASE IF EXISTS mp_neighbour");
    exec("CREATE DATABASE mp_neighbour");
    runner::bootstrap_local(&admin_url(), PASSWORD).expect("bootstrap is idempotent");

    let first = runner::up(&migrator_url(), MigrationSet::Core).expect("up");
    let expected = migration_versions("core");
    assert_eq!(first.applied, expected, "whole locked core chain applied");
    let again = runner::up(&migrator_url(), MigrationSet::Core).expect("second up");
    assert!(again.applied.is_empty(), "second up applies nothing");

    let s = runner::check(&service_url()).expect("ready");
    assert_eq!((s.applied, s.pending.len()), (expected.len(), 0));
    assert!(
        s.foreign_owned_schemas.is_empty(),
        "{:?}",
        s.foreign_owned_schemas
    );
    assert!(
        s.roles >= 44,
        "14 domains x app/readonly/worker + migrator + ops: {}",
        s.roles
    );
    assert!(s.rls_tables >= 70, "RLS on tenant tables: {}", s.rls_tables);
    assert_all(&[
        "(SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'mp\\_%') = 14",
        "to_regnamespace('ab_im') IS NULL",
    ]);
    runner::assert_no_pending(&service_url()).expect("startup assertion passes");

    runner::reset_local(&admin_url()).expect("reset");
    assert!(
        matches!(
            runner::status(&migrator_url()),
            Err(runner::RunError::Db(_))
        ),
        "mp_platform is gone"
    );
    let mut c = runner::connect(
        &mp_migrations::guard::with_database(&admin_url(), "mp_neighbour").expect("url"),
    )
    .expect("neighbour database untouched");
    assert!(common::yes(&mut c, "true"));
    drop(c);
    fresh();
    exec("DROP DATABASE IF EXISTS mp_neighbour");
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn should_refuse_local_commands_against_a_non_loopback_or_wrong_database_target() {
    assert!(matches!(
        runner::bootstrap_local("postgres://u:p@10.0.0.9:5432/postgres", "x"),
        Err(runner::RunError::Guard(_))
    ));
    assert!(matches!(
        runner::reset_local("postgres://u:p@127.0.0.1:5432/mp_other"),
        Err(runner::RunError::Guard(_))
    ));
}
