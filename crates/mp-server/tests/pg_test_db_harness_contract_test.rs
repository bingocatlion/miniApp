//! Contract of the fresh-database harness `tests/support/pg_test_db.rs` (PG-PARITY, 2026-10-28).
//!
//! The storage parity suite (15 tests, one fresh migrated database each) failed in pass A with an opaque r2d2
//! `Error(None)` and "timed out waiting for connection" after all tests ran for 15-30 minutes. Every test created
//! its database and applied all migrations at the same time (one heavy DDL burst per test thread), and the pools
//! gave up after 5 s although libpq itself was allowed 10 s to connect. These tests pin the harness rules that
//! prevent it:
//! * fresh databases are created and migrated one at a time per test process;
//! * a pool waits longer for a connection than libpq's `connect_timeout`, so a slow server surfaces libpq's error;
//! * a pool the server cannot serve fails fast, naming the server limits instead of `Error(None)`;
//! * a checkout that times out reports pool and server state.
//!
//! Needs TEST_DATABASE_URL/DATABASE_URL (throwaway server from `scripts/migrate/test-env.sh`).
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::sql_types::BigInt;
use diesel::{sql_query, Connection, PgConnection, QueryableByName, RunQueryDsl};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Text of a caught panic payload.
fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// libpq `connect_timeout` (seconds) the harness puts on every test URL.
fn libpq_connect_timeout(url: &str) -> Duration {
    let secs = url
        .split(['?', '&'])
        .find_map(|kv| kv.strip_prefix("connect_timeout="))
        .expect("test URL carries connect_timeout")
        .parse::<u64>()
        .expect("numeric connect_timeout");
    Duration::from_secs(secs)
}

#[test]
fn fresh_databases_are_created_and_migrated_one_at_a_time_per_process() {
    let label = format!("harness_gate_{}", std::process::id());
    let pattern = format!("mp_t_{label}_%");
    let done = Arc::new(AtomicBool::new(false));
    let sampler = {
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let mut admin =
                PgConnection::establish(&pg_test_db::server_url()).expect("sampler connection");
            let mut max_busy = 0;
            while !done.load(Ordering::SeqCst) {
                let busy = sql_query(
                    // Client sessions only: a migration's catalog query may start parallel workers, which show up
                    // as extra active rows of the same database without being a second migration.
                    "SELECT count(*) AS n FROM pg_stat_activity \
                     WHERE datname LIKE $1 AND state <> 'idle' AND backend_type = 'client backend'",
                )
                .bind::<diesel::sql_types::Text, _>(&pattern)
                .get_result::<Count>(&mut admin)
                .expect("sample pg_stat_activity")
                .n;
                max_busy = max_busy.max(busy);
                std::thread::sleep(Duration::from_millis(10));
            }
            max_busy
        })
    };
    let creators: Vec<_> = (0..6)
        .map(|_| {
            let label = label.clone();
            std::thread::spawn(move || pg_test_db::fresh_database_url(&label))
        })
        .collect();
    for creator in creators {
        creator.join().expect("fresh database creator");
    }
    done.store(true, Ordering::SeqCst);
    let max_busy = sampler.join().expect("sampler");
    assert!(
        max_busy >= 1,
        "the sampler must observe the migrations it is checking"
    );
    assert_eq!(
        max_busy, 1,
        "fresh databases must be migrated one at a time, saw {max_busy} concurrent migrations"
    );
}

#[test]
fn pool_waits_longer_for_a_connection_than_libpq_connect_timeout() {
    let pool = pg_test_db::fresh_pool("harness_timeout", 1);
    let connect_timeout = libpq_connect_timeout(&pg_test_db::server_url());
    assert!(
        pool.connection_timeout() > connect_timeout,
        "pool checkout timeout {:?} must exceed libpq connect_timeout {:?}, or a slow connect ends as r2d2 Error(None)",
        pool.connection_timeout(),
        connect_timeout
    );
}

#[test]
fn fresh_pool_fails_fast_with_server_limits_when_the_server_cannot_serve_it() {
    let result = catch_unwind(AssertUnwindSafe(|| {
        pg_test_db::fresh_pool("harness_capacity", 100_000)
    }));
    let message =
        panic_text(result.expect_err("a pool larger than max_connections must be rejected"));
    assert!(
        message.contains("cannot serve"),
        "unexpected message: {message}"
    );
    assert!(
        message.contains("max_size=100000"),
        "unexpected message: {message}"
    );
    assert!(
        message.contains("max_connections="),
        "unexpected message: {message}"
    );
}

#[test]
fn checkout_timeout_reports_pool_and_server_state() {
    let pool = pg_test_db::fresh_pool("harness_checkout", 1);
    let _held = pg_test_db::checkout(&pool, "hold the only connection");
    let result = catch_unwind(AssertUnwindSafe(|| {
        pg_test_db::checkout_within(&pool, "second checkout", Duration::from_millis(200))
    }));
    let message = panic_text(
        result
            .err()
            .expect("a checkout from an exhausted pool must fail"),
    );
    assert!(
        message.contains("second checkout"),
        "unexpected message: {message}"
    );
    assert!(
        message.contains("max_size=1"),
        "unexpected message: {message}"
    );
    assert!(message.contains("open=1"), "unexpected message: {message}");
    assert!(
        message.contains("max_connections="),
        "unexpected message: {message}"
    );
    assert!(message.contains("in_use="), "unexpected message: {message}");
}

/// PID of a process that has already exited (a short-lived child that was waited for).
fn exited_pid() -> u32 {
    let mut child = std::process::Command::new("true")
        .spawn()
        .expect("spawn short-lived child");
    let pid = child.id();
    child.wait().expect("wait for short-lived child");
    pid
}

/// Whether a database with this exact name exists on the test server.
fn database_exists(admin: &mut PgConnection, name: &str) -> bool {
    sql_query("SELECT count(*) AS n FROM pg_database WHERE datname = $1")
        .bind::<diesel::sql_types::Text, _>(name)
        .get_result::<Count>(admin)
        .expect("query pg_database")
        .n
        == 1
}

/// Throwaway databases are never dropped by their own test (pools live until the process ends), so they piled up
/// (~60 per pass A, ~1.3 GB of tmpfs in the test VM). Each test process now reclaims the `mp_t_*` databases of test
/// processes that have exited; databases of live processes and anything without the prefix are left alone.
#[test]
fn reclaim_drops_only_databases_of_exited_test_processes() {
    let server = pg_test_db::server_url();
    let mut admin = PgConnection::establish(&server).expect("admin connection");
    let me = std::process::id();
    let orphan = format!("mp_t_reclaim_orphan_{}_1_0", exited_pid());
    let live = format!("mp_t_reclaim_live_{me}_2_0");
    let foreign = format!("reclaim_foreign_{me}");
    for name in [&orphan, &live, &foreign] {
        sql_query(format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
            .execute(&mut admin)
            .expect("reset reclaim fixture");
        sql_query(format!("CREATE DATABASE \"{name}\""))
            .execute(&mut admin)
            .expect("create reclaim fixture");
    }
    // An open session on the orphan must not block the drop (the dead process may have left one behind).
    let _lingering =
        PgConnection::establish(&pg_test_db::with_database_for_tests(&server, &orphan))
            .expect("connect to orphan database");

    let dropped = pg_test_db::reclaim_orphan_databases();

    assert!(
        dropped >= 1,
        "the orphan of an exited process must be counted, got {dropped}"
    );
    assert!(
        !database_exists(&mut admin, &orphan),
        "orphan database {orphan} must be dropped"
    );
    assert!(
        database_exists(&mut admin, &live),
        "database {live} of a live process must be kept"
    );
    assert!(
        database_exists(&mut admin, &foreign),
        "database {foreign} without the mp_t_ prefix must be kept"
    );
    for name in [&live, &foreign] {
        sql_query(format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
            .execute(&mut admin)
            .expect("drop reclaim fixture");
    }
}

/// The owner PID is the third-from-last `_` segment; labels may contain `_` themselves.
#[test]
fn owner_pid_is_parsed_from_the_database_name() {
    assert_eq!(
        pg_test_db::owner_pid("mp_t_storage_parity_pg_4242_123456789_7"),
        Some(4242)
    );
    assert_eq!(pg_test_db::owner_pid("mp_t_x_17_0_0"), Some(17));
    assert_eq!(pg_test_db::owner_pid("mp_t_nopid"), None);
    assert_eq!(pg_test_db::owner_pid("postgres"), None);
    assert_eq!(pg_test_db::owner_pid("mp_t_label_notanumber_1_2"), None);
}
