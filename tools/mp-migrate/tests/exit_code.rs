//! f2 task 6.14: the readiness check exits with code 3 while migrations are pending (services refuse to start).
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrate --test exit_code -- --ignored --test-threads=1

use std::process::Command;

fn urls() -> (String, String, String, String) {
    let su = std::env::var("DATABASE_URL").expect("run through scripts/migrate/test-env.sh");
    let u = url::Url::parse(&su).expect("url");
    let host = u.host_str().unwrap_or_default().to_string();
    assert!(
        host == "127.0.0.1" || host == "localhost",
        "throwaway loopback server only"
    );
    let port = u.port().unwrap_or(5432);
    let admin = format!(
        "postgres://{}:{}@{host}:{port}/postgres?sslmode=disable",
        u.username(),
        u.password().unwrap_or_default()
    );
    let login =
        |r: &str| format!("postgres://{r}:test_only@{host}:{port}/mp_platform?sslmode=disable");
    (
        su,
        admin,
        login("mp_migrate_local"),
        login("mp_service_local"),
    )
}

fn mp_migrate(args: &[&str]) -> i32 {
    let out = Command::new(env!("CARGO_BIN_EXE_mp-migrate"))
        .args(args)
        .env("MP_MIGRATE_PASSWORD", "test_only")
        .output()
        .expect("run mp-migrate");
    eprintln!(
        "mp-migrate {}: {}{}",
        args[0],
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out.status.code().unwrap_or(-1)
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn should_exit_with_code_3_when_migrations_pending() {
    let (su, admin, migrator, service) = urls();
    assert_eq!(mp_migrate(&["reset-local", "--admin-url", &admin]), 0);
    assert_eq!(mp_migrate(&["bootstrap-local", "--admin-url", &admin]), 0);
    // An im build checks the im set too, so it migrates both (a core-only up leaves im pending: exit 3).
    let set = if cfg!(feature = "im") {
        "core,im"
    } else {
        "core"
    };
    assert_eq!(mp_migrate(&["up", "--url", &migrator, "--set", set]), 0);
    assert_eq!(
        mp_migrate(&["check", "--url", &service]),
        0,
        "ready after up"
    );

    // revert the last core migration: one locked migration is pending
    let st = Command::new("psql")
        .args([
            su.as_str(),
            "-qv",
            "ON_ERROR_STOP=1",
            "-c",
            "SET ROLE mp_migrator; DROP SCHEMA mp_file CASCADE; DELETE FROM __diesel_schema_migrations WHERE version = '20261030000014'",
        ])
        .status()
        .expect("psql (test-env wrapper)");
    assert!(st.success());
    assert_eq!(
        mp_migrate(&["check", "--url", &service]),
        3,
        "pending migration → exit code 3"
    );

    assert_eq!(
        mp_migrate(&["up", "--url", &migrator]),
        0,
        "up applies the pending one"
    );
    assert_eq!(mp_migrate(&["check", "--url", &service]), 0);
}
