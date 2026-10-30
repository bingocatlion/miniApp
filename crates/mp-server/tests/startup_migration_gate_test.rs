//! f2 task 6.14 / spec schema-migrations "启动迁移断言": with migrations pending, `mp-server serve` exits with code 3 and
//! never listens. Live part runs only on the throwaway PG of scripts/migrate/test-env.sh, whose `mp_platform` starts
//! without `db/migrations` applied:
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-server --test startup_migration_gate_test -- --ignored
#![cfg(feature = "diesel-backend")]

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::time::Duration;

#[test]
fn should_fail_with_exit_code_1_not_3_when_database_unreachable() {
    let f = mp_server::migration_gate::assert_no_pending(
        "postgres://mp:x@127.0.0.1:1/mp_platform?sslmode=disable",
    )
    .expect_err("unreachable database");
    assert_eq!(f.exit_code, 1, "{f:?}");
    assert_eq!(mp_server::migration_gate::EXIT_PENDING, 3);
}

#[test]
#[ignore = "slow: needs PG (scripts/migrate/test-env.sh)"]
fn should_exit_with_code_3_when_migrations_pending() {
    let url = std::env::var("DATABASE_URL").expect("run through scripts/migrate/test-env.sh");
    assert!(
        url.contains("@127.0.0.1:") || url.contains("@localhost:"),
        "throwaway loopback server only"
    );
    let gate = mp_server::migration_gate::assert_no_pending(&url).expect_err("pending");
    assert_eq!(gate.exit_code, 3, "{gate:?}");

    let port = TcpListener::bind("127.0.0.1:0")
        .expect("free port")
        .local_addr()
        .expect("addr")
        .port();
    let out = Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .env("DATABASE_URL", &url)
        .env("SERVER_HOST", "127.0.0.1")
        .env("SERVER_PORT", port.to_string())
        .env("LOG_FILE_ENABLED", "false")
        .output()
        .expect("run mp-server");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(3),
        "pending migrations -> exit code 3; stderr: {stderr}"
    );
    assert!(stderr.contains("pending="), "{stderr}");
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("addr");
    assert!(
        TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_err(),
        "port {port} must not be listening"
    );
}
