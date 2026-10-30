//! Guard Scylla's native aggregate/outbox boundary after its durable contract
//! is proven.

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
fn scylla_logout_factory_and_recovery_use_the_native_aggregate_outbox() {
    let factory = source("src/repository/mod.rs");
    let server = source("src/messaging/protocol_server.rs");
    let refresh = source("src/repository/scylla_impl/auth_refresh_session.rs");
    let outbox = source("src/repository/scylla_impl/auth_session_outbox.rs");

    let outbox_factory = section(
        &factory,
        "pub fn auth_session_outbox_repository",
        // Section end: the next DatabaseManager factory (the device push-token factory that used to follow was
        // retired with its repository by P2-IM S4-C08, 2026-10-27).
        "/// Return the native device-profile repository",
    );
    assert!(
        outbox_factory.contains("DatabaseBackend::ScyllaDB =>"),
        "Scylla must use its native aggregate outbox after the real contract proves exact revoke and recovery"
    );
    assert!(
        outbox_factory.contains("ScyllaAuthSessionOutboxRepository::new"),
        "Scylla must not reuse the refresh-session repository or an unavailable fallback for outbox delivery"
    );
    let recovery = section(
        &server,
        "fn supports_auth_session_outbox_recovery",
        // D-SCY-01: upstream reworded the next helper's doc comment ("Only SQLite has ..." -> "Only backends
        // with ..."); the section end anchor follows it. Assertions unchanged.
        "/// Only backends with a native atomic report-and-intent transaction",
    );
    assert!(
        recovery.contains("| DatabaseBackend::ScyllaDB"),
        "ProtocolServer must recover the proven native Scylla outbox"
    );

    // Token-hash and scope rows remain rebuildable lookup projections. The
    // aggregate scope partition is the only logout authority.
    assert!(refresh.contains("auth_refresh_sessions WHERE token_hash = ?"));
    assert!(refresh.contains("auth_refresh_sessions_by_scope"));
    assert!(refresh.contains("auth_session_aggregate"));
    assert!(refresh.contains("row_kind, due_shard"));
    assert!(refresh.contains("auth_session_aggregate_due"));
    assert!(
        !refresh.contains("BEGIN BATCH"),
        "refresh projections must not reintroduce a cross-partition logout batch"
    );
    assert!(
        outbox.contains("BEGIN UNLOGGED BATCH"),
        "the dedicated outbox must use one same-partition conditional batch"
    );
    assert!(
        outbox.contains("IF active = true") && outbox.contains("IF NOT EXISTS"),
        "logout must require an authoritative active row and create both intents conditionally"
    );
    assert!(
        outbox.contains("auth_session_aggregate_due WHERE due_shard = ? AND due_at <= ?"),
        "recovery must use Scylla's native due locator"
    );
    assert!(
        !outbox.contains("ALLOW FILTERING") && !outbox.contains("BEGIN BATCH"),
        "logout recovery must use a bounded native due index, never a filtered scan"
    );
    assert!(
        !outbox.contains("SET status = ?, lease_owner = ?, lease_token = ?, lease_expires_at = ?, last_error = null, due_shard"),
        "event shard is a stable clustering key and must not move during leasing"
    );
}
