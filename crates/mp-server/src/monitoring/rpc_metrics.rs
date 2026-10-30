use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

const RPC_DURATION_BUCKETS_SECONDS: &[f64] =
    &[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0];

#[derive(Default)]
pub struct RpcMetrics {
    requests: RwLock<BTreeMap<RequestKey, RequestStats>>,
    decode_errors: RwLock<BTreeMap<DecodeErrorKey, u64>>,
    auth_failures: RwLock<BTreeMap<AuthFailureKey, u64>>,
    unimplemented: RwLock<BTreeMap<UnimplementedKey, u64>>,
    payload_bytes: RwLock<BTreeMap<PayloadBytesKey, u64>>,
    in_flight: RwLock<BTreeMap<InFlightKey, u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RequestKey {
    method: String,
    method_id: String,
    status: String,
    error_class: String,
}

#[derive(Debug, Default, Clone)]
struct RequestStats {
    count: u64,
    duration_total_us: u64,
    duration_buckets: BTreeMap<u64, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DecodeErrorKey {
    method: String,
    method_id: String,
    error_class: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AuthFailureKey {
    method: String,
    method_id: String,
    reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct UnimplementedKey {
    method: String,
    method_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PayloadBytesKey {
    method: String,
    method_id: String,
    direction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct InFlightKey {
    method: String,
    method_id: String,
}

impl RpcMetrics {
    pub fn increment_in_flight(&self, method: &str, method_id: i32) {
        let key = InFlightKey {
            method: normalize_method(method),
            method_id: normalize_method_id(method_id),
        };
        let mut in_flight = self.in_flight.write().expect("rpc metrics lock poisoned");
        *in_flight.entry(key).or_default() += 1;
    }

    pub fn decrement_in_flight(&self, method: &str, method_id: i32) {
        let key = InFlightKey {
            method: normalize_method(method),
            method_id: normalize_method_id(method_id),
        };
        let mut in_flight = self.in_flight.write().expect("rpc metrics lock poisoned");
        if let Some(value) = in_flight.get_mut(&key) {
            *value = value.saturating_sub(1);
        }
    }

    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn record_request(
        &self,
        method: &str,
        method_id: i32,
        status: &str,
        error_class: &str,
        duration_us: u64,
        request_bytes: u64,
        response_bytes: u64,
    ) {
        let method = normalize_method(method);
        let method_id = normalize_method_id(method_id);
        let key = RequestKey {
            method: method.clone(),
            method_id: method_id.clone(),
            status: normalize_status(status),
            error_class: normalize_error_class(error_class),
        };

        let mut requests = self.requests.write().expect("rpc metrics lock poisoned");
        let stats = requests.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.duration_total_us = stats.duration_total_us.saturating_add(duration_us);
        for bucket in RPC_DURATION_BUCKETS_SECONDS {
            let bucket_us = bucket_to_microseconds(*bucket);
            if duration_us <= bucket_us {
                *stats.duration_buckets.entry(bucket_us).or_default() += 1;
            }
        }
        drop(requests);

        if request_bytes > 0 {
            self.add_payload_bytes(&method, &method_id, "request", request_bytes);
        }
        if response_bytes > 0 {
            self.add_payload_bytes(&method, &method_id, "response", response_bytes);
        }
    }

    pub fn record_decode_error(&self, method: &str, method_id: i32, error_class: &str) {
        let key = DecodeErrorKey {
            method: normalize_method(method),
            method_id: normalize_method_id(method_id),
            error_class: normalize_error_class(error_class),
        };
        let mut decode_errors = self
            .decode_errors
            .write()
            .expect("rpc metrics lock poisoned");
        *decode_errors.entry(key).or_default() += 1;
    }

    pub fn record_auth_failure(&self, method: &str, method_id: i32, reason: &str) {
        let key = AuthFailureKey {
            method: normalize_method(method),
            method_id: normalize_method_id(method_id),
            reason: normalize_auth_failure_reason(reason),
        };
        let mut auth_failures = self
            .auth_failures
            .write()
            .expect("rpc metrics lock poisoned");
        *auth_failures.entry(key).or_default() += 1;
    }

    pub fn record_unimplemented(&self, method: &str, method_id: i32) {
        let key = UnimplementedKey {
            method: normalize_method(method),
            method_id: normalize_method_id(method_id),
        };
        let mut unimplemented = self
            .unimplemented
            .write()
            .expect("rpc metrics lock poisoned");
        *unimplemented.entry(key).or_default() += 1;
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        let requests = self.requests.read().expect("rpc metrics lock poisoned");
        let decode_errors = self
            .decode_errors
            .read()
            .expect("rpc metrics lock poisoned");
        let auth_failures = self
            .auth_failures
            .read()
            .expect("rpc metrics lock poisoned");
        let unimplemented = self
            .unimplemented
            .read()
            .expect("rpc metrics lock poisoned");
        let payload_bytes = self
            .payload_bytes
            .read()
            .expect("rpc metrics lock poisoned");
        let in_flight = self.in_flight.read().expect("rpc metrics lock poisoned");

        write_help_type(
            output,
            "backend_rpc_requests_total",
            "Total backend RPC requests by method, method id, status and normalized error class",
            "counter",
        );
        for (key, stats) in requests.iter() {
            let _ = writeln!(
                output,
                "backend_rpc_requests_total{{rpc_method=\"{}\",rpc_method_id=\"{}\",status=\"{}\",error_class=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                escape_label_value(&key.status),
                escape_label_value(&key.error_class),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_rpc_request_duration_seconds",
            "Backend RPC request latency histogram summary",
            "histogram",
        );
        for (key, stats) in requests.iter() {
            let labels = format!(
                "rpc_method=\"{}\",rpc_method_id=\"{}\",status=\"{}\",error_class=\"{}\"",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                escape_label_value(&key.status),
                escape_label_value(&key.error_class)
            );
            for bucket in RPC_DURATION_BUCKETS_SECONDS {
                let bucket_us = bucket_to_microseconds(*bucket);
                let bucket_count = stats.duration_buckets.get(&bucket_us).copied().unwrap_or(0);
                let _ = writeln!(
                    output,
                    "backend_rpc_request_duration_seconds_bucket{{{},le=\"{}\"}} {}",
                    labels,
                    format_bucket_label(*bucket),
                    bucket_count
                );
            }
            let _ = writeln!(
                output,
                "backend_rpc_request_duration_seconds_bucket{{{},le=\"+Inf\"}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_rpc_request_duration_seconds_count{{{}}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_rpc_request_duration_seconds_sum{{{}}} {:.6}",
                labels,
                stats.duration_total_us as f64 / 1_000_000.0
            );
        }

        write_help_type(
            output,
            "backend_rpc_decode_errors_total",
            "Total backend RPC decode errors by method and normalized error class",
            "counter",
        );
        for (key, value) in decode_errors.iter() {
            let _ = writeln!(
                output,
                "backend_rpc_decode_errors_total{{rpc_method=\"{}\",rpc_method_id=\"{}\",error_class=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                escape_label_value(&key.error_class),
                value
            );
        }

        write_help_type(
            output,
            "backend_rpc_auth_failures_total",
            "Total backend RPC authentication failures by method and normalized reason",
            "counter",
        );
        for (key, value) in auth_failures.iter() {
            let _ = writeln!(
                output,
                "backend_rpc_auth_failures_total{{rpc_method=\"{}\",rpc_method_id=\"{}\",reason=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                escape_label_value(&key.reason),
                value
            );
        }

        write_help_type(
            output,
            "backend_rpc_unimplemented_total",
            "Total backend RPC requests rejected because the capability is not implemented",
            "counter",
        );
        for (key, value) in unimplemented.iter() {
            let _ = writeln!(
                output,
                "backend_rpc_unimplemented_total{{rpc_method=\"{}\",rpc_method_id=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                value
            );
        }

        write_help_type(
            output,
            "backend_rpc_payload_bytes_total",
            "Total backend RPC payload bytes by method and direction",
            "counter",
        );
        for (key, value) in payload_bytes.iter() {
            let _ = writeln!(
                output,
                "backend_rpc_payload_bytes_total{{rpc_method=\"{}\",rpc_method_id=\"{}\",direction=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                escape_label_value(&key.direction),
                value
            );
        }

        write_help_type(
            output,
            "backend_rpc_in_flight",
            "Current in-flight backend RPC requests by method",
            "gauge",
        );
        for (key, value) in in_flight.iter() {
            let _ = writeln!(
                output,
                "backend_rpc_in_flight{{rpc_method=\"{}\",rpc_method_id=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.method_id),
                value
            );
        }
    }

    fn add_payload_bytes(&self, method: &str, method_id: &str, direction: &str, bytes: u64) {
        let key = PayloadBytesKey {
            method: method.to_string(),
            method_id: method_id.to_string(),
            direction: normalize_direction(direction),
        };
        let mut payload_bytes = self
            .payload_bytes
            .write()
            .expect("rpc metrics lock poisoned");
        let total = payload_bytes.entry(key).or_default();
        *total = total.saturating_add(bytes);
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn bucket_to_microseconds(bucket_seconds: f64) -> u64 {
    (bucket_seconds * 1_000_000.0).round() as u64
}

fn format_bucket_label(bucket_seconds: f64) -> String {
    if bucket_seconds.fract() == 0.0 {
        format!("{:.0}", bucket_seconds)
    } else {
        let mut value = format!("{:.3}", bucket_seconds);
        while value.ends_with('0') {
            value.pop();
        }
        value
    }
}

fn normalize_method(value: &str) -> String {
    let method = value.trim();
    if method.is_empty() {
        return "unknown".to_string();
    }
    if method.len() > 96 {
        return "other".to_string();
    }
    if method
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | ':'))
    {
        method.to_string()
    } else {
        "other".to_string()
    }
}

fn normalize_method_id(value: i32) -> String {
    value.to_string()
}

fn normalize_status(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "ok" | "error" | "rate_limited" | "auth_failed" | "decode_error" | "unknown_method" => {
            value.trim().to_ascii_lowercase()
        }
        _ => "error".to_string(),
    }
}

pub fn normalize_error_class(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "ok" => "none".to_string(),
        "decode_error" | "decoding_error" => "decode_error".to_string(),
        "auth_failed" | "authentication_failed" | "session_expired" => "auth_failed".to_string(),
        "rate_limited" | "flood_wait" => "rate_limited".to_string(),
        "timeout" | "rpc_timeout" => "timeout".to_string(),
        "unknown_method" | "invalid_constructor_id" => "unknown_method".to_string(),
        "internal_error" => "internal_error".to_string(),
        _ => "rpc_error".to_string(),
    }
}

fn normalize_auth_failure_reason(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "missing_credentials" | "authentication_required" | "auth_required" => {
            "missing_credentials".to_string()
        }
        "session_expired" | "expired" => "expired".to_string(),
        _ => "auth_failed".to_string(),
    }
}

fn normalize_direction(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "request" | "response" => value.trim().to_ascii_lowercase(),
        _ => "other".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_metrics_exports_request_latency_payloads_and_sanitized_labels() {
        let metrics = RpcMetrics::default();

        metrics.increment_in_flight("messages.sendMessage", 1001);
        metrics.record_request("messages.sendMessage", 1001, "ok", "none", 25_000, 64, 128);
        metrics.decrement_in_flight("messages.sendMessage", 1001);
        metrics.record_decode_error("messages.sendMessage", 1001, "secret-token");
        metrics.record_auth_failure("auth.importLoginToken", 2001, "Bearer secret-token");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("# TYPE backend_rpc_requests_total counter"));
        assert!(output.contains("backend_rpc_requests_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\"} 1"));
        assert!(output.contains("backend_rpc_request_duration_seconds_bucket{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\",le=\"0.01\"} 0"));
        assert!(output.contains("backend_rpc_request_duration_seconds_bucket{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\",le=\"0.025\"} 1"));
        assert!(output.contains("backend_rpc_request_duration_seconds_bucket{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\",le=\"+Inf\"} 1"));
        assert!(output.contains("backend_rpc_request_duration_seconds_count{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\"} 1"));
        assert!(output.contains("backend_rpc_request_duration_seconds_sum{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\"} 0.025000"));
        assert!(output.contains("backend_rpc_payload_bytes_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",direction=\"request\"} 64"));
        assert!(output.contains("backend_rpc_payload_bytes_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",direction=\"response\"} 128"));
        assert!(output.contains(
            "backend_rpc_in_flight{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\"} 0"
        ));
        assert!(output.contains("backend_rpc_decode_errors_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",error_class=\"rpc_error\"} 1"));
        assert!(output.contains("backend_rpc_auth_failures_total{rpc_method=\"auth.importLoginToken\",rpc_method_id=\"2001\",reason=\"auth_failed\"} 1"));
        assert!(!output.contains("secret-token"));
        assert!(!output.contains("Bearer"));
        assert!(!output.contains("user_id"));
        assert!(!output.contains("message_id"));
    }

    #[test]
    fn rpc_metrics_bounds_untrusted_method_labels() {
        let metrics = RpcMetrics::default();

        metrics.record_request(
            "messages.sendMessage?token=secret",
            1001,
            "ok",
            "none",
            1,
            0,
            0,
        );

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("rpc_method=\"other\""));
        assert!(!output.contains("secret"));
    }
}
