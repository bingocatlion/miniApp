//! f4 10.6: invalid analytics backend selections fail at the server entry point.

use std::process::{Command, Output};

/// Launches server startup with isolated configuration and no reachable database.
fn startup(backend: &str, role: &str) -> Output {
    let directory = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(directory.path())
        .env("ANALYTICS_BACKEND", backend)
        .env("MP_ROLE", role)
        .env(
            "DATABASE_URL",
            "postgres://test@127.0.0.1:1/startup_contract?connect_timeout=1",
        )
        .args(["serve", "--host", "127.0.0.1", "--port", "0"]);
    for key in [
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "LD_LIBRARY_PATH",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.output().expect("run isolated mp-server startup")
}

/// The DuckDB role restriction is reported before startup reaches other dependencies.
#[test]
fn api_role_cannot_start_with_duckdb() {
    for role in ["api", "api,worker", "all,api"] {
        let output = startup("duckdb", role);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("ANALYTICS_BACKEND=duckdb requires MP_ROLE=all"),
            "{stderr}"
        );
    }
}

/// Unknown backend values fail validation independently of backend features.
#[test]
fn unknown_analytics_backend_is_rejected() {
    let output = startup("unknown", "all");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("ANALYTICS_BACKEND must be none, duckdb, or clickhouse"),
        "{stderr}"
    );
}

/// Selecting a disabled build feature fails with the specific feature name.
#[cfg(not(feature = "analytics-clickhouse"))]
#[test]
fn missing_clickhouse_feature_is_reported() {
    let output = startup("clickhouse", "api");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("requires the analytics-clickhouse Cargo feature"),
        "{stderr}"
    );
}

/// A valid DuckDB deployment role still requires the matching compiled adapter.
#[cfg(not(feature = "analytics-duckdb"))]
#[test]
fn missing_duckdb_feature_is_reported() {
    let output = startup("duckdb", "all");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("requires the analytics-duckdb Cargo feature"),
        "{stderr}"
    );
}
