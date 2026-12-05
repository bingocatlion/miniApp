//! Runs actual SDK and service contracts from the comprehensive test entry point.

use std::{env, net::IpAddr, path::Path, process::Command};

const SERVER_FEATURES: &str = "im,miniapp-distribution,miniapp-sdk-oauth";

/// Runs each selected platform contract using the current checkout and isolated test database.
#[test]
fn should_verify_sdk_auth_files_and_im_against_local_mp() {
    require_local_database();
    run_contracts(
        "mp-server",
        "sdk_authorize_postgres_contract_test",
        Some(SERVER_FEATURES),
        &[
            "should_issue_hash_only_sdk_code_for_a_consented_device",
            "should_enforce_single_use_and_revoke_origin_tokens_on_sdk_code_replay",
            "should_rotate_the_sdk_refresh_token_and_keep_one_current_generation",
        ],
    );
    run_contracts(
        "mp-server",
        "open_file_presign_postgres_contract_test",
        Some(SERVER_FEATURES),
        &["should_publish_once_for_a_live_file_write_grant_within_the_plan"],
    );
    // Compile the gate client before the server fixture starts its runtime timeout.
    let build = workspace_cargo()
        .args([
            "build",
            "--locked",
            "-p",
            "mp-sdk-core",
            "--features",
            "im",
            "--example",
            "g4_im",
        ])
        .output()
        .expect("build the local IM gate client");
    assert!(
        build.status.success(),
        "G4 client build failed\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    run_contracts(
        "mp-server",
        "im_platform_device_id_postgres_test",
        Some(SERVER_FEATURES),
        &["should_complete_g4_im_gate_for_two_bound_hosts"],
    );
}

/// Runs the SDK's actual loopback file and native binding contracts.
#[test]
fn should_verify_sdk_file_and_native_binding_behavior() {
    run_contracts(
        "mp-sdk-core",
        "open_files_http_test",
        None,
        &[
            "uploads_parts_and_completes_without_sending_the_bearer_to_storage",
            "reopens_checkpoint_to_renew_missing_parts_and_replay_completion",
        ],
    );
    run_contracts(
        "mp-sdk-core",
        "open_file_download_test",
        None,
        &[
            "publishes_download_without_forwarding_platform_credentials",
            "cancels_in_progress_download_when_the_app_unbinds",
        ],
    );
    run_contracts(
        "mp-sdk-core",
        "platform_device_session",
        None,
        &[
            "should_cancel_only_the_closed_foundations_requests_on_a_host_runtime",
            "should_bind_one_device_session_for_five_identical_app_calls",
        ],
    );
    run_contracts(
        "mp-sdk-ffi",
        "host_foundation_test",
        Some("host,rustls-tls"),
        &[
            "should_generate_native_host_bindings_offline_from_filtered_udl",
            "should_preserve_structured_native_bridge_rejections",
            "should_validate_the_native_store_backend_and_keep_it_fixed_after_build",
        ],
    );
}

/// Checks the recorded main-thread budget against real mobile measurements.
#[test]
fn should_keep_the_recorded_mobile_sdk_runs_within_the_main_thread_budget() {
    let baseline: serde_json::Value =
        serde_json::from_str(include_str!("../../../perf-baseline.json")).unwrap();
    let limit_ns = baseline["sdkMainThreadLimitNs"].as_u64().unwrap();
    assert_eq!(limit_ns, 16_000_000);
    for platform in ["android", "ios"] {
        let runs = baseline["platforms"][platform]["runs"].as_array().unwrap();
        assert!(!runs.is_empty(), "missing {platform} measurements");
        for run in runs {
            let cold_ns = run["coldMainMaxNs"].as_u64().unwrap();
            let work_ns = run["workMainMaxNs"].as_u64().unwrap();
            assert!(
                cold_ns <= limit_ns && work_ns <= limit_ns,
                "{platform}: {run}"
            );
            assert_eq!(run["bindStoreRounds"].as_u64().unwrap(), 20, "{platform}");
        }
    }
}

/// A Cargo filter selecting zero tests must never count as a passed contract.
#[test]
fn should_reject_a_missing_selected_contract() {
    assert!(!passed(
        "running 0 tests\ntest result: ok. 0 passed; 0 failed",
        "expected_contract"
    ));
    assert!(passed("test expected_contract ... ok", "expected_contract"));
}

/// PostgreSQL URLs with an explicit loopback host stay inside the local fixture.
#[test]
fn should_accept_local_postgres_and_reject_host_redirection() {
    for (value, expected) in [
        ("postgresql://postgres@127.0.0.1:5432/postgres", true),
        ("postgres://postgres@[::1]:5432/postgres", true),
        ("postgres://postgres@localhost:5432/postgres", true),
        ("postgres://postgres@192.0.2.1:5432/postgres", false),
        (
            "postgres://postgres@127.0.0.1/postgres?hostaddr=192.0.2.1",
            false,
        ),
    ] {
        assert_eq!(
            is_loopback_postgres(&url::Url::parse(value).unwrap()),
            expected
        );
    }
}

/// Requires an explicitly supplied loopback PostgreSQL fixture before running service cases.
fn require_local_database() {
    let value = env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL must point at a disposable local PostgreSQL instance");
    let database = url::Url::parse(&value).expect("TEST_DATABASE_URL must be a PostgreSQL URL");
    assert!(
        is_loopback_postgres(&database),
        "TEST_DATABASE_URL must use loopback PostgreSQL"
    );
}

/// Checks the authority and excludes libpq options that can replace the effective host.
fn is_loopback_postgres(database: &url::Url) -> bool {
    let is_local = match database.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(host)) => {
            host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        }
        _ => false,
    };
    matches!(database.scheme(), "postgres" | "postgresql")
        && is_local
        && !database
            .query_pairs()
            .any(|(key, _)| matches!(key.as_ref(), "host" | "hostaddr" | "service"))
}

/// Runs named contracts in their source packages so fixture paths and feature gates remain intact.
fn run_contracts(package: &str, target: &str, features: Option<&str>, cases: &[&str]) {
    let mut cargo = workspace_cargo();
    cargo.args(["test", "--locked", "-p", package, "--test", target]);
    if let Some(features) = features {
        cargo.args(["--no-default-features", "--features", features]);
    }
    let result = cargo
        .args(["--", "--format=pretty", "--exact"])
        .args(cases)
        .output()
        .expect("run the original Cargo contract target");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && cases.iter().all(|name| passed(&stdout, name)),
        "{package}/{target} did not pass all selected contracts {cases:?}\n{stdout}\n{stderr}"
    );
}

/// Keeps Cargo's source paths and receipts consistent for all delegated commands.
fn workspace_cargo() -> Command {
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .env("CARGO_TERM_COLOR", "never")
        .env_remove("RUST_TEST_NOCAPTURE");
    cargo
}

/// Checks whether the named Rust test actually ran and passed.
fn passed(output: &str, name: &str) -> bool {
    let expected = format!("test {name} ... ok");
    output.lines().any(|line| line == expected)
}
