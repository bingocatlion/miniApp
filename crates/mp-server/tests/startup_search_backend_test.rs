//! Server startup rejects an invalid search selector before connecting to dependencies.

use std::process::{Command, Output};

/// Runs the real serve command with isolated environment and configuration files.
fn startup(engine: &str, options: &[(&str, &str)]) -> Output {
    let directory = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(directory.path())
        .env("SEARCH_ENGINE", engine)
        .env("MP_ROLE", "all")
        .envs(options.iter().copied())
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

/// Unknown search selectors are rejected at the startup configuration boundary.
#[test]
fn unknown_search_engine_fails_startup_before_dependencies() {
    let output = startup("unsupported-search-engine", &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("SEARCH_ENGINE must be none, typesense, or meilisearch"),
        "{stderr}"
    );
}

/// Startup names the missing feature or reports invalid connection settings without disclosing them.
#[test]
fn selected_engine_checks_build_availability_and_connection_settings() {
    for (engine, feature, compiled) in [
        (
            "typesense",
            "search-typesense",
            cfg!(feature = "search-typesense"),
        ),
        (
            "meilisearch",
            "search-meilisearch",
            cfg!(feature = "search-meilisearch"),
        ),
    ] {
        let url = "http://user:fixture-url-password@127.0.0.1:1";
        let output = startup(
            engine,
            &[("SEARCH_URL", url), ("SEARCH_API_KEY", "fixture-api-key")],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        if compiled {
            assert!(
                stderr.contains("SEARCH_URL must be an HTTP(S) base URL"),
                "{stderr}"
            );
        } else {
            assert!(
                stderr.contains(&format!("requires the {feature} Cargo feature")),
                "{stderr}"
            );
        }
        assert!(!stderr.contains("fixture-url-password"), "{stderr}");
        assert!(!stderr.contains("fixture-api-key"), "{stderr}");
    }
}
