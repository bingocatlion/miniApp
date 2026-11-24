//! Real process contracts for the platform adapter feature checks.

use std::process::{Command, Output};

/// Runs startup without inheriting any developer service endpoint.
fn startup(key: &str, value: &str) -> Output {
    serve(&[(key, value)], &[])
}

/// Runs a real server command with an isolated environment and optional CLI flags.
fn serve(settings: &[(&str, &str)], flags: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(dir.path())
        .env("STORAGE_BACKEND", "local")
        .env("MP_ROLE", "all")
        .envs(settings.iter().copied())
        .args(flags)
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
    command.output().unwrap()
}

/// The local KMS is rejected before the file or any other dependency is accessed.
#[test]
fn should_fail_startup_when_local_kms_is_selected_outside_development() {
    // given
    let key_file = "unavailable-test-key";
    let scenarios: [(&str, &[&str]); 5] = [
        ("production", &[]),
        ("production", &["--env", "development"]),
        ("development", &["--env", "production"]),
        ("staging", &[]),
        ("test", &[]),
    ];
    for (mode, flags) in scenarios {
        // when
        let output = serve(
            &[
                ("RUN_MODE", mode),
                ("KMS_BACKEND", "local"),
                ("KMS_LOCAL_KEY_FILE", key_file),
            ],
            flags,
        );

        // then
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("local KMS requires RUN_MODE=development"),
            "{stderr}"
        );
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(!stderr.contains(key_file), "{stderr}");
    }
}

/// Rejects the shared adapter selectors before constructing any dependency.
#[test]
fn should_reject_unknown_backend_names_before_startup() {
    let arbitrary_value = "unexpected-backend-value";
    for (key, allowed) in [
        ("STORAGE_BACKEND", "local, proxy_s3, or direct_s3"),
        ("CACHE_BACKEND", "none or redis"),
        ("MQ_BACKEND", "basu or nats"),
        ("AUDIT_BACKEND", "db, file, quickwit, or none"),
    ] {
        let output = startup(key, arbitrary_value);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains(&format!("{key} must be {allowed}")),
            "{stderr}"
        );
        assert!(!stderr.contains(arbitrary_value), "{stderr}");
    }
}

/// Selecting Redis cache requires an address before any service dependency is opened.
#[cfg(feature = "redis-cache")]
#[test]
fn should_fail_startup_without_redis_url_when_redis_cache_is_selected() {
    // given / when
    let output = startup("CACHE_BACKEND", "redis");

    // then
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("REDIS_URL is required"), "{stderr}");
    assert_eq!(output.status.code(), Some(2), "{stderr}");
}

/// Invalid mode names stop startup before a client can fall back to standalone.
#[cfg(feature = "redis-cache")]
#[test]
fn should_reject_an_unknown_redis_mode_before_startup() {
    let output = serve(
        &[
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", "redis://127.0.0.1:1"),
            ("REDIS_MODE", "replicated"),
        ],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("REDIS_MODE must be standalone, sentinel, or cluster"),
        "{stderr}"
    );
}

/// A malformed seed is diagnosed by key without echoing credentials in process output.
#[cfg(feature = "redis-cache")]
#[test]
fn should_report_an_invalid_redis_url_without_logging_its_credentials() {
    let seed = "http://:redis-startup-redaction-fixture@127.0.0.1:1";
    let output = serve(&[("CACHE_BACKEND", "redis"), ("REDIS_URL", seed)], &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("REDIS_URL must be a valid Redis URL"),
        "{stderr}"
    );
    assert!(!stderr.contains("redis-startup-redaction-fixture"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("redis-startup-redaction-fixture"));
}

/// Building without S3 prevents an explicit selection from falling back to local storage.
#[cfg(not(feature = "s3-storage"))]
#[test]
fn should_fail_startup_when_backend_feature_missing() {
    for backend in ["direct_s3", "proxy_s3"] {
        let output = startup("STORAGE_BACKEND", backend);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("STORAGE_BACKEND requires the s3-storage Cargo feature"),
            "{stderr}"
        );
    }
}

/// The minimal cache and bus versions identify the unavailable features.
#[cfg(any(not(feature = "redis-cache"), not(feature = "mq-nats")))]
#[test]
fn should_name_missing_cache_and_bus_features() {
    let assert_missing = |key, backend, feature| {
        let output = startup(key, backend);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains(&format!("{key} requires the {feature} Cargo feature")),
            "{stderr}"
        );
    };
    #[cfg(not(feature = "redis-cache"))]
    assert_missing("CACHE_BACKEND", "redis", "redis-cache");
    #[cfg(not(feature = "mq-nats"))]
    assert_missing("MQ_BACKEND", "nats", "mq-nats");
}
