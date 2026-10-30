use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

#[derive(Default)]
pub struct E2eeMetrics {
    secret_chat_sessions: RwLock<BTreeMap<SecretChatSessionKey, u64>>,
    encrypted_messages: RwLock<BTreeMap<EncryptedMessageKey, u64>>,
    session_state: RwLock<BTreeMap<SessionStateKey, u64>>,
    member_check_failures: RwLock<BTreeMap<MemberCheckFailureKey, u64>>,
    target_offline: RwLock<BTreeMap<TargetOfflineKey, u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SecretChatSessionKey {
    operation: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct EncryptedMessageKey {
    chat_type: String,
    direction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SessionStateKey {
    state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct MemberCheckFailureKey {
    reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TargetOfflineKey {
    chat_type: String,
}

impl E2eeMetrics {
    pub fn record_secret_chat_session(&self, operation: &str, status: &str) {
        let key = SecretChatSessionKey {
            operation: normalize_session_operation(operation),
            status: normalize_status(status),
        };
        let mut sessions = self
            .secret_chat_sessions
            .write()
            .expect("e2ee metrics lock poisoned");
        *sessions.entry(key).or_default() += 1;
    }

    pub fn record_encrypted_message(&self, chat_type: &str, direction: &str) {
        let key = EncryptedMessageKey {
            chat_type: normalize_chat_type(chat_type),
            direction: normalize_direction(direction),
        };
        let mut messages = self
            .encrypted_messages
            .write()
            .expect("e2ee metrics lock poisoned");
        *messages.entry(key).or_default() += 1;
    }

    pub fn set_session_state(&self, state: &str, value: u64) {
        let key = SessionStateKey {
            state: normalize_session_state(state),
        };
        let mut states = self
            .session_state
            .write()
            .expect("e2ee metrics lock poisoned");
        states.insert(key, value);
    }

    pub fn record_member_check_failure(&self, reason: &str) {
        let key = MemberCheckFailureKey {
            reason: normalize_member_check_failure_reason(reason),
        };
        let mut failures = self
            .member_check_failures
            .write()
            .expect("e2ee metrics lock poisoned");
        *failures.entry(key).or_default() += 1;
    }

    pub fn record_target_offline(&self, chat_type: &str) {
        let key = TargetOfflineKey {
            chat_type: normalize_chat_type(chat_type),
        };
        let mut offline = self
            .target_offline
            .write()
            .expect("e2ee metrics lock poisoned");
        *offline.entry(key).or_default() += 1;
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        let secret_chat_sessions = self
            .secret_chat_sessions
            .read()
            .expect("e2ee metrics lock poisoned");
        let encrypted_messages = self
            .encrypted_messages
            .read()
            .expect("e2ee metrics lock poisoned");
        let session_state = self
            .session_state
            .read()
            .expect("e2ee metrics lock poisoned");
        let member_check_failures = self
            .member_check_failures
            .read()
            .expect("e2ee metrics lock poisoned");
        let target_offline = self
            .target_offline
            .read()
            .expect("e2ee metrics lock poisoned");

        write_help_type(
            output,
            "backend_e2ee_secret_chat_sessions_total",
            "Total backend E2EE secret chat session operations by normalized operation and status",
            "counter",
        );
        for (key, value) in secret_chat_sessions.iter() {
            let _ = writeln!(
                output,
                "backend_e2ee_secret_chat_sessions_total{{operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                value
            );
        }

        write_help_type(
            output,
            "backend_e2ee_encrypted_messages_total",
            "Total backend E2EE encrypted messages by normalized chat type and direction",
            "counter",
        );
        for (key, value) in encrypted_messages.iter() {
            let _ = writeln!(
                output,
                "backend_e2ee_encrypted_messages_total{{chat_type=\"{}\",direction=\"{}\"}} {}",
                escape_label_value(&key.chat_type),
                escape_label_value(&key.direction),
                value
            );
        }

        write_help_type(
            output,
            "backend_e2ee_session_state",
            "Current backend E2EE session count by normalized state",
            "gauge",
        );
        for (key, value) in session_state.iter() {
            let _ = writeln!(
                output,
                "backend_e2ee_session_state{{state=\"{}\"}} {}",
                escape_label_value(&key.state),
                value
            );
        }

        write_help_type(
            output,
            "backend_e2ee_member_check_failures_total",
            "Total backend E2EE member check failures by normalized reason",
            "counter",
        );
        for (key, value) in member_check_failures.iter() {
            let _ = writeln!(
                output,
                "backend_e2ee_member_check_failures_total{{reason=\"{}\"}} {}",
                escape_label_value(&key.reason),
                value
            );
        }

        write_help_type(
            output,
            "backend_e2ee_target_offline_total",
            "Total backend E2EE target offline outcomes by normalized chat type",
            "counter",
        );
        for (key, value) in target_offline.iter() {
            let _ = writeln!(
                output,
                "backend_e2ee_target_offline_total{{chat_type=\"{}\"}} {}",
                escape_label_value(&key.chat_type),
                value
            );
        }
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_session_operation(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "create" | "created" | "init" | "start" => "created".to_string(),
        "accept" | "accepted" => "accepted".to_string(),
        "rotate" | "rotated" => "rotated".to_string(),
        "close" | "closed" => "closed".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_status(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "ok" | "success" => "ok".to_string(),
        "error" | "failed" | "failure" => "error".to_string(),
        "rejected" | "denied" => "rejected".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_chat_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "private" | "group" | "channel" | "secret" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_direction(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "sent" | "send" | "out" | "outbound" => "sent".to_string(),
        "received" | "receive" | "in" | "inbound" => "received".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_session_state(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "pending" | "active" | "closed" | "failed" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_member_check_failure_reason(value: &str) -> String {
    let value = value.trim().to_ascii_lowercase();
    if value.contains("not_member") || value.contains("not member") {
        "not_member".to_string()
    } else if value.contains("permission") || value.contains("denied") {
        "permission_denied".to_string()
    } else if value.contains("missing") {
        "missing_member".to_string()
    } else {
        "unknown".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::E2eeMetrics;

    #[test]
    fn e2ee_metrics_prometheus_output_uses_low_cardinality_labels() {
        let metrics = E2eeMetrics::default();
        metrics.record_secret_chat_session("create", "success");
        metrics.record_encrypted_message("private", "outbound");
        metrics.set_session_state("active", 4);
        metrics.record_member_check_failure("permission denied for user_id=42");
        metrics.record_target_offline("secret");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_e2ee_secret_chat_sessions_total{operation=\"created\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_e2ee_encrypted_messages_total{chat_type=\"private\",direction=\"sent\"} 1"
        ));
        assert!(output.contains("backend_e2ee_session_state{state=\"active\"} 4"));
        assert!(output
            .contains("backend_e2ee_member_check_failures_total{reason=\"permission_denied\"} 1"));
        assert!(output.contains("backend_e2ee_target_offline_total{chat_type=\"secret\"} 1"));
        assert!(!output.contains("user_id"));
        assert!(!output.contains("g_a"));
        assert!(!output.contains("g_b"));
        assert!(!output.contains("fingerprint"));
        assert!(!output.contains("key_id"));
    }
}
