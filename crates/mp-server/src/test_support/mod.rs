//! Lib unit-test isolation (AB-H-26, user decision 2026-10-29).
//!
//! Unit tests in this crate must give the same result whether or not the developer's shell exports a database.
//! Several code paths read `DATABASE_URL` and related variables (default updates config, repository manager, CLI);
//! with a shared database exported, unit tests wrote into it and the results changed from run to run (86 vs 79
//! failures on one commit). [`DB_ENV_VARS`] are therefore removed when the lib test binary starts, unless the run
//! opts in with `MP_LIB_TESTS_USE_DB=1`. Integration tests under `tests/` are separate binaries and keep using
//! `tests/support/pg_test_db.rs` throwaway databases.
//!
//! The few unit tests that deliberately exercise a native PostgreSQL path read the removed URL through
//! [`database_url`] (it fails the test when no database was provided: no silent skip, AI-TDD strict mode) and
//! apply their schema under [`schema_lock`]. Unit tests that change process environment variables hold
//! [`env_lock`]. The module is compiled into both unit-test binaries (`lib.rs` and `main.rs`).

/// Environment variables that point unit tests at a database.
pub const DB_ENV_VARS: [&str; 5] = [
    "DATABASE_URL",
    "TEST_DATABASE_URL",
    "UPDATES_POSTGRES_URL",
    "PROTOCOL_STORAGE_POSTGRES_URL",
    "UAK_UPDATES_PG_DATABASE_URL",
];

/// Opt-in switch that keeps the database variables for a deliberate DB-backed lib test run.
pub const OPT_IN_VAR: &str = "MP_LIB_TESTS_USE_DB";

use std::sync::{Mutex, MutexGuard, OnceLock};

/// `DATABASE_URL` (or `TEST_DATABASE_URL`) as it was when the binary started, before isolation removed it.
static STARTUP_DATABASE_URL: OnceLock<Option<String>> = OnceLock::new();

/// Database URL for the unit tests that deliberately run against PostgreSQL (native SQL paths).
///
/// Panics when the run provided no database: such a test must fail rather than pass without running.
pub fn database_url(test: &str) -> String {
    STARTUP_DATABASE_URL
        .get_or_init(|| {
            std::env::var("DATABASE_URL")
                .or_else(|_| std::env::var("TEST_DATABASE_URL"))
                .ok()
        })
        .clone()
        .unwrap_or_else(|| {
            panic!(
                "{test} needs PostgreSQL: export DATABASE_URL (run under `scripts/migrate/test-env.sh run -- ...`)"
            )
        })
}

/// Serializes schema setup (`CREATE ... IF NOT EXISTS` races between concurrent sessions) of the DB-backed unit
/// tests that share [`database_url`].
pub fn schema_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Serializes unit tests that set or remove process environment variables (and the tests that read them).
pub fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Removes [`DB_ENV_VARS`] unless [`OPT_IN_VAR`] is `1`. Returns the names it removed.
pub fn isolate_from_database_env() -> Vec<&'static str> {
    // Remember the database for `database_url` before removing it.
    let _ = STARTUP_DATABASE_URL.set(
        std::env::var("DATABASE_URL")
            .or_else(|_| std::env::var("TEST_DATABASE_URL"))
            .ok(),
    );
    if std::env::var(OPT_IN_VAR).as_deref() == Ok("1") {
        return Vec::new();
    }
    // Runs from the binary constructor, before the test harness starts any thread, so mutating the environment
    // cannot race with a reader.
    DB_ENV_VARS
        .into_iter()
        .filter(|var| std::env::var_os(var).is_some())
        .inspect(|var| std::env::remove_var(var))
        .collect()
}

#[ctor::ctor]
fn isolate_lib_unit_tests() {
    let removed = isolate_from_database_env();
    if !removed.is_empty() {
        eprintln!(
            "lib unit tests: database variables removed ({}); set {OPT_IN_VAR}=1 to keep them",
            removed.join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_hide_database_variables_from_unit_tests_when_no_opt_in_is_set() {
        // given: the binary started (the constructor ran before any test)
        // when / then
        if std::env::var(OPT_IN_VAR).as_deref() == Ok("1") {
            return; // deliberate DB-backed run
        }
        // Tests that set a fake DATABASE_URL (cli) hold the same lock.
        let _env = env_lock();
        for var in DB_ENV_VARS {
            assert!(
                std::env::var_os(var).is_none(),
                "{var} must not be visible to lib unit tests"
            );
        }
    }
}
