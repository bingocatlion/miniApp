//! Helpers of the live tests: a throwaway PG17 from scripts/migrate/test-env.sh (never a developer or shared
//! server). `DATABASE_URL` there is the superuser on the throwaway `mp_platform`; every test starts from
//! `reset-local` + `bootstrap-local`, so tests are independent (run with --test-threads=1: roles are cluster-wide).
#![allow(dead_code)]

use diesel::connection::SimpleConnection;
use diesel::sql_types::Bool;
use diesel::{QueryableByName, RunQueryDsl};
use diesel_migrations::MigrationHarness;
use mp_migrations::runner::{self, Conn, MigrationSet};
use mp_migrations::{embedded, guard, LOCAL_DATABASE};

pub const PASSWORD: &str = "test_only";

pub fn admin_url() -> String {
    let url = std::env::var("DATABASE_URL").expect("run through scripts/migrate/test-env.sh");
    guard::local_target(&url, LOCAL_DATABASE).expect("throwaway loopback mp_platform database");
    guard::with_database(&url, "postgres").expect("admin url")
}

fn login(role: &str) -> String {
    let admin = url::Url::parse(&admin_url()).expect("url");
    format!(
        "postgres://{role}:{PASSWORD}@{}:{}/{LOCAL_DATABASE}?sslmode=disable",
        admin.host_str().unwrap_or_default(),
        admin.port().unwrap_or(5432)
    )
}

/// Login of `mp_migrate_local` (member of the owner `mp_migrator`).
pub fn migrator_url() -> String {
    login("mp_migrate_local")
}

/// Login of `mp_service_local` (never the owner).
pub fn service_url() -> String {
    login("mp_service_local")
}

/// Superuser on mp_platform.
pub fn super_url() -> String {
    guard::with_database(&admin_url(), LOCAL_DATABASE).expect("url")
}

/// Drops and re-bootstraps mp_platform (empty database, roles present).
pub fn fresh() {
    runner::reset_local(&admin_url()).expect("reset");
    runner::bootstrap_local(&admin_url(), PASSWORD).expect("bootstrap");
}

/// Stable migration names from the independently embedded lock-checked file inventory.
pub fn migration_names(set: &str) -> Vec<&'static str> {
    let prefix = format!("{set}/");
    let mut names: Vec<_> = embedded::EMBEDDED_FILES
        .iter()
        .filter_map(|(path, _)| path.strip_prefix(&prefix)?.strip_suffix("/up.sql"))
        .collect();
    names.sort_unstable();
    names
}

/// Numeric migration versions as recorded by Diesel in PostgreSQL.
pub fn migration_versions(set: &str) -> Vec<String> {
    migration_names(set)
        .iter()
        .map(|name| {
            name.split_once('_')
                .expect("migration name contains sequence")
                .0
                .replace('-', "")
        })
        .collect()
}

/// Fresh database with every core migration, roles.sql and rls.sql.
pub fn fresh_up() {
    fresh();
    let r = runner::up(&migrator_url(), MigrationSet::Core).expect("up");
    assert_eq!(r.applied, migration_versions("core"));
}

/// Connection of the migrator login acting as `mp_migrator`.
pub fn as_migrator() -> Conn {
    let mut c = runner::connect(&migrator_url()).expect("connect");
    c.batch_execute("SET ROLE mp_migrator").expect("set role");
    c
}

/// Reverts core migrations until only `keep` remain applied.
pub fn revert_to(keep: usize) {
    let mut c = as_migrator();
    while c.applied_migrations().expect("applied").len() > keep {
        c.revert_last_migration(MigrationSet::Core.source().expect("core"))
            .expect("down.sql");
    }
}

#[derive(QueryableByName)]
struct B {
    #[diesel(sql_type = Bool)]
    b: bool,
}

/// Evaluates `SELECT <expr> AS b`.
pub fn yes(conn: &mut Conn, expr: &str) -> bool {
    let rows: Vec<B> = diesel::sql_query(format!("SELECT ({expr}) AS b"))
        .load(conn)
        .unwrap_or_else(|e| panic!("{expr}: {e}"));
    rows.first().is_some_and(|r| r.b)
}

/// Asserts each probe holds (superuser connection, catalog reads).
pub fn assert_all(probes: &[&str]) {
    let mut c = runner::connect(&super_url()).expect("connect");
    for p in probes {
        assert!(yes(&mut c, p), "probe failed: {p}");
    }
}

/// Runs `sql` in a rolled-back transaction as superuser and returns the error text (panics when it succeeds).
pub fn rejected(sql: &str) -> String {
    let mut c = runner::connect(&super_url()).expect("connect");
    let r = c.batch_execute(&format!("BEGIN; {sql}; ROLLBACK"));
    let _ = c.batch_execute("ROLLBACK");
    match r {
        Ok(()) => panic!("expected rejection: {sql}"),
        Err(e) => e.to_string(),
    }
}

/// Runs `sql` as superuser.
pub fn exec(sql: &str) {
    let mut c = runner::connect(&super_url()).expect("connect");
    c.batch_execute(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// `to_regclass(name) IS NOT NULL`.
pub fn exists(name: &str) -> String {
    format!("to_regclass('{name}') IS NOT NULL")
}

/// Number of partitions of `parent` equals `n`.
pub fn partitions(parent: &str, n: usize) -> String {
    format!("(SELECT count(*) FROM pg_inherits WHERE inhparent = '{parent}'::regclass) = {n}")
}

/// RLS enabled and the policy present.
pub fn policy(table: &str, name: &str) -> String {
    format!(
        "(SELECT relrowsecurity FROM pg_class WHERE oid = '{table}'::regclass) AND EXISTS (SELECT 1 FROM pg_policy WHERE polrelid = '{table}'::regclass AND polname = '{name}')"
    )
}
