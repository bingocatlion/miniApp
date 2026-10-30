#[test]
fn business_alert_live_script_covers_firing_recovery_and_cleanup() {
    let path = format!(
        "{}/scripts/observability-business-alert-live-test.sh",
        env!("CARGO_MANIFEST_DIR")
    );
    let script = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read business alert live script {path}: {error}"));

    for alert in [
        "RpcErrorRateHigh",
        "MessageDeliveryFailureHigh",
        "UpdatesGetDifferenceLatencyHigh",
        "PushTerminalFailureHigh",
        "FileUploadFailureHigh",
        "AuthorizationPolicyRepairFailures",
        "AuthorizationPolicyRepairStalled",
    ] {
        assert!(script.contains(alert), "script must verify {alert}");
    }
    for contract in [
        "trap cleanup EXIT",
        "docker rm -f",
        "docker network rm",
        "wait_for_alert_state firing",
        "wait_for_alert_state inactive",
        "/Volumes/CodeMain/tmp/uakweb-business-alert-acceptance.",
        "authorization_policy_repair_errors_total",
        "authorization_policy_repair_last_success_timestamp_seconds",
        "|| true",
    ] {
        assert!(
            script.contains(contract),
            "script must contain cleanup/state contract: {contract}"
        );
    }
}

#[test]
fn production_alert_live_script_preserves_rule_windows_and_cleans_up() {
    let path = format!(
        "{}/scripts/observability-production-alert-live-test.sh",
        env!("CARGO_MANIFEST_DIR")
    );
    let script = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read production alert live script {path}: {error}"));

    for alert in [
        "RpcLatencyHigh",
        "WebSocketDropSpike",
        "OfflineQueueBacklogHigh",
        "HighCPU",
        "HighMemory",
        "DbSlowQueryHigh",
        "FoundationDbProbeDown",
        "BackendUpdatesCleanupQueueBacklogHigh",
    ] {
        assert!(script.contains(alert), "script must verify {alert}");
    }
    for contract in [
        "alerts.backend.rules.yml",
        "alerts.updates.rules.yml",
        "honor_labels: true",
        "trap cleanup EXIT",
        "docker rm -f",
        "docker network rm",
        "wait_for_alert_state firing",
        "wait_for_alert_state inactive",
        "production_alert_residue=clean",
    ] {
        assert!(
            script.contains(contract),
            "script must contain production alert contract: {contract}"
        );
    }
    assert!(
        !script.contains("sed -i"),
        "production acceptance must not shorten the checked-in rule windows"
    );
}
