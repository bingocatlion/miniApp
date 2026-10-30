//! Prevent auth-session outbox regressions to fallback storage or unbounded scans.
//! Migration S2: PostgreSQL-only — MySQL/SQLite/Mongo/Scylla/FDB branch assertions removed with those backends.

use std::fs;
use std::path::PathBuf;

fn backend_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn source(relative_path: &str) -> String {
    fs::read_to_string(backend_root().join(relative_path))
        .unwrap_or_else(|error| panic!("read {relative_path}: {error}"))
}

fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let tail = &source[source.find(start).expect("section start")..];
    &tail[..tail.find(end).expect("section end")]
}

#[test]
fn auth_session_outbox_factories_select_only_native_implementations() {
    let factory = source("src/repository/mod.rs");
    let outbox_factory = section(
        &factory,
        "pub fn auth_session_outbox_repository",
        // Next factory: the device-profile factory that used to follow is IM-only (backend-copy-plan §2.4).
        "pub fn menu_repository",
    );

    for required in [
        "DatabaseBackend::Diesel =>",
        "DieselAuthRefreshSessionRepository::new(",
    ] {
        assert!(
            outbox_factory.contains(required),
            "auth-session outbox factory must contain native backend selection: {required}"
        );
    }
    assert!(
        !outbox_factory.contains("StateBacked"),
        "auth-session outbox factory must not fall back to StateBacked storage"
    );
}

#[test]
fn native_outbox_queries_remain_bounded_and_indexed() {
    let sql = source("src/repository/diesel_impl/auth_refresh_session.rs");

    assert!(
        sql.contains("ORDER BY created_at_ms LIMIT {limit} FOR UPDATE SKIP LOCKED"),
        "SQL claim_due must bound locked rows before leasing"
    );
}
