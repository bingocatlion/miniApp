use std::fs;
use std::path::PathBuf;

fn backend_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn nats_logout_outbox_runner_owns_and_cleans_its_default_temp_target() {
    let script = fs::read_to_string(
        backend_root().join("scripts/auth-session-outbox-postgres-nats-docker-test.sh"),
    )
    .expect("read auth-session outbox PostgreSQL+NATS runner");

    for required in [
        "TARGET_DIR=\"${CARGO_TARGET_DIR:-}\"",
        // Migration S2: the SQLite runner was removed; the contract now binds the PostgreSQL+NATS runner.
        "mktemp -d /tmp/uakweb-auth-session-outbox-postgres-nats-target.XXXXXX",
        "OWN_TARGET_DIR=1",
        "if [[ \"${OWN_TARGET_DIR}\" == \"1\" ]]; then",
        "rm -rf -- \"${TARGET_DIR}\"",
        "CARGO_TARGET_DIR=\"${TARGET_DIR}\"",
        "trap cleanup EXIT",
        "docker rm -f \"${POSTGRES_CONTAINER}\" \"${NATS_CONTAINER}\"",
    ] {
        assert!(
            script.contains(required),
            "runner must retain task-owned temporary-resource contract: {required}"
        );
    }
}
