pub const BACKEND_ALERT_RULES_YAML: &str =
    include_str!("../../config/prometheus/alerts.backend.rules.yml");

pub const UPDATES_ALERT_RULES_YAML: &str =
    include_str!("../../config/monitoring/alerts.updates.rules.yml");

pub fn backend_alert_rules_yaml() -> &'static str {
    BACKEND_ALERT_RULES_YAML
}

pub fn updates_alert_rules_yaml() -> &'static str {
    UPDATES_ALERT_RULES_YAML
}

#[cfg(test)]
mod tests {
    use super::{backend_alert_rules_yaml, updates_alert_rules_yaml};

    #[test]
    fn updates_alert_rules_cover_p12_6_thresholds() {
        let rules = updates_alert_rules_yaml();

        assert!(rules.contains("BackendUpdatesGetDifferenceLatencyHigh"));
        assert!(rules.contains("updates_get_difference_latency_ms > 5000"));

        assert!(rules.contains("BackendUpdatesCleanupQueueBacklogHigh"));
        assert!(rules.contains("updates_cleanup_queue_size > 1000"));
    }

    #[test]
    fn authorization_policy_repair_alerts_cover_failure_and_stalled_progress() {
        let rules = backend_alert_rules_yaml();

        for expected in [
            "AuthorizationPolicyRepairFailures",
            "increase(authorization_policy_repair_errors_total[10m]) > 0",
            "AuthorizationPolicyRepairStalled",
            "authorization_policy_repair_runs_total > 0",
            "time() - authorization_policy_repair_last_success_timestamp_seconds > 900",
            "for: 5m",
            "component: authorization-policy-repair",
            "runbook: backend/docs/P1-2_AccountSecurityState_设计_2026-08-04.md",
        ] {
            assert!(
                rules.contains(expected),
                "missing repair alert contract: {expected}"
            );
        }
    }

    #[test]
    fn authorization_policy_event_outbox_alerts_cover_failures_and_stalled_delivery() {
        let rules = backend_alert_rules_yaml();

        for expected in [
            "AuthorizationPolicyEventOutboxFailures",
            "increase(authorization_policy_event_outbox_failures_total[10m]) > 0",
            "AuthorizationPolicyEventOutboxDeliveryStalled",
            "authorization_policy_event_outbox_delivered_total > 0",
            "time() - authorization_policy_event_outbox_last_success_timestamp_seconds > 900",
            "component: authorization-policy-event-outbox",
            "runbook: backend/docs/P1-2_AccountSecurityState_设计_2026-08-04.md",
        ] {
            assert!(
                rules.contains(expected),
                "missing policy-event outbox alert contract: {expected}"
            );
        }
    }

    #[test]
    fn auth_session_outbox_alerts_cover_failures_and_stalled_delivery() {
        let rules = backend_alert_rules_yaml();

        for expected in [
            "AuthSessionOutboxFailures",
            "increase(auth_session_outbox_failures_total[10m]) > 0",
            "AuthSessionOutboxDeliveryStalled",
            "auth_session_outbox_delivered_total > 0",
            "time() - auth_session_outbox_last_success_timestamp_seconds > 900",
            "component: auth-session-outbox",
            "runbook: backend/docs/Backend_RPC_Stub清理测试验收文档_2026-07-14.md",
        ] {
            assert!(
                rules.contains(expected),
                "missing auth-session outbox alert contract: {expected}"
            );
        }
    }
}
