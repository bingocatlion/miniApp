use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

#[derive(Default)]
pub struct WsMetrics {
    connections: RwLock<BTreeMap<ConnectionKey, u64>>,
    connection_opens: RwLock<BTreeMap<ConnectionOpenKey, u64>>,
    connection_closes: RwLock<BTreeMap<ConnectionCloseKey, u64>>,
    frames: RwLock<BTreeMap<FrameKey, FrameStats>>,
    send_errors: RwLock<BTreeMap<SendErrorKey, u64>>,
    auth_failures: RwLock<BTreeMap<AuthFailureKey, u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ConnectionKey {
    auth_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ConnectionOpenKey {
    auth_state: String,
    result: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ConnectionCloseKey {
    reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FrameKey {
    direction: String,
    frame_type: String,
}

#[derive(Debug, Default, Clone)]
struct FrameStats {
    count: u64,
    bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SendErrorKey {
    error_class: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AuthFailureKey {
    reason: String,
}

impl WsMetrics {
    pub fn connection_delta(&self, auth_state: &str, delta: isize) {
        let key = ConnectionKey {
            auth_state: normalize_auth_state(auth_state),
        };
        let mut connections = self.connections.write().expect("ws metrics lock poisoned");
        let value = connections.entry(key).or_default();
        if delta >= 0 {
            *value = value.saturating_add(delta as u64);
        } else {
            *value = value.saturating_sub((-delta) as u64);
        }
    }

    pub fn record_connection_open(&self, auth_state: &str, result: &str) {
        self.connection_delta(auth_state, 1);
        let key = ConnectionOpenKey {
            auth_state: normalize_auth_state(auth_state),
            result: normalize_result(result),
        };
        let mut opens = self
            .connection_opens
            .write()
            .expect("ws metrics lock poisoned");
        *opens.entry(key).or_default() += 1;
    }

    pub fn record_connection_close(&self, reason: &str) {
        self.connection_delta("authenticated", -1);
        let key = ConnectionCloseKey {
            reason: normalize_close_reason(reason),
        };
        let mut closes = self
            .connection_closes
            .write()
            .expect("ws metrics lock poisoned");
        *closes.entry(key).or_default() += 1;
    }

    pub fn record_frame(&self, direction: &str, frame_type: &str, bytes: u64) {
        let key = FrameKey {
            direction: normalize_direction(direction),
            frame_type: normalize_frame_type(frame_type),
        };
        let mut frames = self.frames.write().expect("ws metrics lock poisoned");
        let stats = frames.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.bytes = stats.bytes.saturating_add(bytes);
    }

    pub fn record_send_error(&self, error: &str) {
        let key = SendErrorKey {
            error_class: normalize_error_class(error),
        };
        let mut send_errors = self.send_errors.write().expect("ws metrics lock poisoned");
        *send_errors.entry(key).or_default() += 1;
    }

    pub fn record_auth_failure(&self, reason: &str) {
        let key = AuthFailureKey {
            reason: normalize_auth_failure_reason(reason),
        };
        let mut auth_failures = self
            .auth_failures
            .write()
            .expect("ws metrics lock poisoned");
        *auth_failures.entry(key).or_default() += 1;
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        let connections = self.connections.read().expect("ws metrics lock poisoned");
        let opens = self
            .connection_opens
            .read()
            .expect("ws metrics lock poisoned");
        let closes = self
            .connection_closes
            .read()
            .expect("ws metrics lock poisoned");
        let frames = self.frames.read().expect("ws metrics lock poisoned");
        let send_errors = self.send_errors.read().expect("ws metrics lock poisoned");
        let auth_failures = self.auth_failures.read().expect("ws metrics lock poisoned");

        write_help_type(
            output,
            "backend_ws_connections",
            "Current backend WebSocket connections by normalized auth state",
            "gauge",
        );
        for (key, value) in connections.iter() {
            let _ = writeln!(
                output,
                "backend_ws_connections{{auth_state=\"{}\"}} {}",
                escape_label_value(&key.auth_state),
                value
            );
        }

        write_help_type(
            output,
            "backend_ws_connection_open_total",
            "Total backend WebSocket connection open events by auth state and result",
            "counter",
        );
        for (key, value) in opens.iter() {
            let _ = writeln!(
                output,
                "backend_ws_connection_open_total{{auth_state=\"{}\",result=\"{}\"}} {}",
                escape_label_value(&key.auth_state),
                escape_label_value(&key.result),
                value
            );
        }

        write_help_type(
            output,
            "backend_ws_connection_close_total",
            "Total backend WebSocket connection close events by normalized reason",
            "counter",
        );
        for (key, value) in closes.iter() {
            let _ = writeln!(
                output,
                "backend_ws_connection_close_total{{reason=\"{}\"}} {}",
                escape_label_value(&key.reason),
                value
            );
        }

        write_help_type(
            output,
            "backend_ws_frames_total",
            "Total backend WebSocket frames by direction and frame type",
            "counter",
        );
        for (key, stats) in frames.iter() {
            let _ = writeln!(
                output,
                "backend_ws_frames_total{{direction=\"{}\",frame_type=\"{}\"}} {}",
                escape_label_value(&key.direction),
                escape_label_value(&key.frame_type),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_ws_frame_bytes_total",
            "Total backend WebSocket frame bytes by direction and frame type",
            "counter",
        );
        for (key, stats) in frames.iter() {
            let _ = writeln!(
                output,
                "backend_ws_frame_bytes_total{{direction=\"{}\",frame_type=\"{}\"}} {}",
                escape_label_value(&key.direction),
                escape_label_value(&key.frame_type),
                stats.bytes
            );
        }

        write_help_type(
            output,
            "backend_ws_send_errors_total",
            "Total backend WebSocket send errors by normalized error class",
            "counter",
        );
        for (key, value) in send_errors.iter() {
            let _ = writeln!(
                output,
                "backend_ws_send_errors_total{{error_class=\"{}\"}} {}",
                escape_label_value(&key.error_class),
                value
            );
        }

        write_help_type(
            output,
            "backend_ws_auth_failures_total",
            "Total backend WebSocket authentication failures by normalized reason",
            "counter",
        );
        for (key, value) in auth_failures.iter() {
            let _ = writeln!(
                output,
                "backend_ws_auth_failures_total{{reason=\"{}\"}} {}",
                escape_label_value(&key.reason),
                value
            );
        }
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_auth_state(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "authenticated" | "anonymous" | "failed" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_result(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "ok" | "error" => value.trim().to_ascii_lowercase(),
        _ => "other".to_string(),
    }
}

fn normalize_direction(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "in" | "out" => value.trim().to_ascii_lowercase(),
        _ => "other".to_string(),
    }
}

fn normalize_frame_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "text" | "binary" | "ping" | "pong" | "close" => value.trim().to_ascii_lowercase(),
        _ => "other".to_string(),
    }
}

fn normalize_close_reason(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.contains("normal") {
        "normal".to_string()
    } else if normalized.contains("client") || normalized.contains("close") {
        "client_close".to_string()
    } else if normalized.contains("protocol") {
        "protocol_error".to_string()
    } else if normalized.contains("transport") || normalized.contains("timeout") {
        "transport_error".to_string()
    } else if normalized.contains("auth") {
        "auth_failed".to_string()
    } else {
        "unknown".to_string()
    }
}

fn normalize_error_class(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.contains("transport") || normalized.contains("timeout") {
        "transport_error".to_string()
    } else if normalized.contains("protocol") {
        "protocol_error".to_string()
    } else if normalized.contains("closed") || normalized.contains("disconnect") {
        "connection_closed".to_string()
    } else {
        "unknown".to_string()
    }
}

fn normalize_auth_failure_reason(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.contains("missing") {
        "missing_credentials".to_string()
    } else if normalized.contains("expired") {
        "expired".to_string()
    } else {
        "auth_failed".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_websocket_lifecycle_frames_and_sanitized_labels() {
        let metrics = WsMetrics::default();

        metrics.record_connection_open("authenticated", "ok");
        metrics.record_frame("in", "text", 23);
        metrics.record_frame("out", "binary", 7);
        metrics.record_send_error("transport timeout with user_id=42");
        metrics.record_auth_failure("Bearer secret-token");
        metrics.record_connection_close("normal closure with message_id=abc");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("# TYPE backend_ws_connections gauge"));
        assert!(output.contains("backend_ws_connections{auth_state=\"authenticated\"} 0"));
        assert!(output.contains(
            "backend_ws_connection_open_total{auth_state=\"authenticated\",result=\"ok\"} 1"
        ));
        assert!(output.contains("backend_ws_connection_close_total{reason=\"normal\"} 1"));
        assert!(output.contains("backend_ws_frames_total{direction=\"in\",frame_type=\"text\"} 1"));
        assert!(output
            .contains("backend_ws_frame_bytes_total{direction=\"in\",frame_type=\"text\"} 23"));
        assert!(output.contains("backend_ws_send_errors_total{error_class=\"transport_error\"} 1"));
        assert!(output.contains("backend_ws_auth_failures_total{reason=\"auth_failed\"} 1"));
        assert!(!output.contains("secret-token"));
        assert!(!output.contains("user_id"));
        assert!(!output.contains("message_id"));
        assert!(!output.contains("abc"));
    }
}
