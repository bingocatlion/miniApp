use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

const HTTP_DURATION_BUCKETS_SECONDS: &[f64] =
    &[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0];

#[derive(Default)]
pub struct HttpMetrics {
    requests: RwLock<BTreeMap<RequestKey, RequestStats>>,
    platform_requests: RwLock<BTreeMap<PlatformRequestKey, RequestStats>>,
    in_flight: RwLock<BTreeMap<InFlightKey, u64>>,
    rate_limit_hits: RwLock<BTreeMap<RouteKey, u64>>,
    body_bytes: RwLock<BTreeMap<BodyBytesKey, u64>>,
}

/// Labels shared by the request metric and platform alerting rules.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct PlatformRequestKey {
    surface: &'static str,
    route: String,
    method: String,
    status: u16,
    code: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RequestKey {
    method: String,
    route: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct InFlightKey {
    route: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RouteKey {
    route: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BodyBytesKey {
    direction: String,
    route: String,
}

#[derive(Debug, Default, Clone)]
struct RequestStats {
    count: u64,
    duration_total_us: u64,
    duration_buckets: BTreeMap<u64, u64>,
}

impl RequestStats {
    /// Updates the count, sum, and cumulative bucket counts.
    fn observe(&mut self, duration_us: u64) {
        self.count = self.count.saturating_add(1);
        self.duration_total_us = self.duration_total_us.saturating_add(duration_us);
        for bucket in HTTP_DURATION_BUCKETS_SECONDS {
            let bucket_us = bucket_to_microseconds(*bucket);
            if duration_us <= bucket_us {
                let count = self.duration_buckets.entry(bucket_us).or_default();
                *count = count.saturating_add(1);
            }
        }
    }

    /// Aggregates status-specific histograms without exposing status in the latency metric.
    fn merge(&mut self, stats: &Self) {
        self.count = self.count.saturating_add(stats.count);
        self.duration_total_us = self
            .duration_total_us
            .saturating_add(stats.duration_total_us);
        for (bucket, count) in &stats.duration_buckets {
            let total = self.duration_buckets.entry(*bucket).or_default();
            *total = total.saturating_add(*count);
        }
    }

    /// Renders one Prometheus histogram.
    fn render(&self, output: &mut String, name: &str, labels: &str) {
        for bucket in HTTP_DURATION_BUCKETS_SECONDS {
            let le = format_bucket_label(*bucket);
            let count = self
                .duration_buckets
                .get(&bucket_to_microseconds(*bucket))
                .copied()
                .unwrap_or(0);
            let _ = writeln!(output, r#"{name}_bucket{{{labels},le="{le}"}} {count}"#);
        }
        let _ = writeln!(
            output,
            r#"{name}_bucket{{{labels},le="+Inf"}} {}"#,
            self.count
        );
        let _ = writeln!(output, "{name}_count{{{labels}}} {}", self.count);
        let _ = writeln!(
            output,
            "{name}_sum{{{labels}}} {:.6}",
            self.duration_total_us as f64 / 1_000_000.0
        );
    }
}

impl HttpMetrics {
    pub fn record_request(
        &self,
        method: &str,
        route: &str,
        status: u16,
        duration_us: u64,
        request_body_bytes: u64,
        response_body_bytes: u64,
    ) {
        let route = normalize_route(route);
        let key = RequestKey {
            method: normalize_method(method),
            route: route.clone(),
            status: normalize_status(status),
        };

        let mut requests = self.requests.write().expect("http metrics lock poisoned");
        requests.entry(key).or_default().observe(duration_us);
        drop(requests);

        if request_body_bytes > 0 {
            self.add_body_bytes("request", &route, request_body_bytes);
        }
        if response_body_bytes > 0 {
            self.add_body_bytes("response", &route, response_body_bytes);
        }
    }

    pub fn increment_in_flight(&self, route: &str) {
        let key = InFlightKey {
            route: normalize_route(route),
        };
        let mut in_flight = self.in_flight.write().expect("http metrics lock poisoned");
        *in_flight.entry(key).or_default() += 1;
    }

    pub fn decrement_in_flight(&self, route: &str) {
        let key = InFlightKey {
            route: normalize_route(route),
        };
        let mut in_flight = self.in_flight.write().expect("http metrics lock poisoned");
        if let Some(value) = in_flight.get_mut(&key) {
            *value = value.saturating_sub(1);
        }
    }

    pub fn record_rate_limit_hit(&self, route: &str) {
        let key = RouteKey {
            route: normalize_route(route),
        };
        let mut hits = self
            .rate_limit_hits
            .write()
            .expect("http metrics lock poisoned");
        *hits.entry(key).or_default() += 1;
    }

    /// Records the platform request outcome using a registered route pattern (or a fixed fallback).
    pub(crate) fn record_platform_request(
        &self,
        surface: &'static str,
        route: &str,
        method: &str,
        status: u16,
        code: i32,
        duration_us: u64,
    ) {
        let key = PlatformRequestKey {
            surface,
            route: normalize_route(route),
            method: normalize_method(method),
            status,
            code,
        };
        let mut requests = self
            .platform_requests
            .write()
            .expect("http metrics lock poisoned");
        requests.entry(key).or_default().observe(duration_us);
    }

    /// Renders platform counters with bounded method, route and surface labels.
    fn append_platform_requests(&self, output: &mut String) {
        write_help_type(
            output,
            "mp_http_requests_total",
            "Total HTTP requests by API surface, route and result",
            "counter",
        );
        let requests = self
            .platform_requests
            .read()
            .expect("http metrics lock poisoned");
        let mut latency = BTreeMap::<_, RequestStats>::new();
        for (key, stats) in requests.iter() {
            let _ = writeln!(
                output,
                "mp_http_requests_total{{surface=\"{}\",route=\"{}\",method=\"{}\",status=\"{}\",code=\"{}\"}} {}",
                key.surface,
                escape_label_value(&key.route),
                key.method,
                key.status,
                key.code,
                stats.count
            );
            latency
                .entry((key.surface, &key.route, &key.method))
                .or_default()
                .merge(stats);
        }
        let name = "mp_http_request_duration_seconds";
        write_help_type(
            output,
            name,
            "HTTP duration by surface and route",
            "histogram",
        );
        for ((surface, route, method), stats) in latency {
            let labels = format!(
                r#"surface="{surface}",route="{}",method="{method}""#,
                escape_label_value(route)
            );
            stats.render(output, name, &labels);
        }
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        self.append_platform_requests(output);
        let requests = self.requests.read().expect("http metrics lock poisoned");
        let in_flight = self.in_flight.read().expect("http metrics lock poisoned");
        let rate_limit_hits = self
            .rate_limit_hits
            .read()
            .expect("http metrics lock poisoned");
        let body_bytes = self.body_bytes.read().expect("http metrics lock poisoned");

        write_help_type(
            output,
            "backend_http_requests_total",
            "Total backend HTTP requests by method, route and status",
            "counter",
        );
        for (key, stats) in requests.iter() {
            let _ = writeln!(
                output,
                "backend_http_requests_total{{method=\"{}\",route=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.method),
                escape_label_value(&key.route),
                escape_label_value(&key.status),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_http_request_duration_seconds",
            "Backend HTTP request latency histogram summary",
            "histogram",
        );
        for (key, stats) in requests.iter() {
            let labels = format!(
                "method=\"{}\",route=\"{}\",status=\"{}\"",
                escape_label_value(&key.method),
                escape_label_value(&key.route),
                escape_label_value(&key.status)
            );
            stats.render(output, "backend_http_request_duration_seconds", &labels);
        }

        write_help_type(
            output,
            "backend_http_in_flight_requests",
            "Current in-flight backend HTTP requests by route",
            "gauge",
        );
        for (key, value) in in_flight.iter() {
            let _ = writeln!(
                output,
                "backend_http_in_flight_requests{{route=\"{}\"}} {}",
                escape_label_value(&key.route),
                value
            );
        }

        write_help_type(
            output,
            "backend_http_rate_limit_hits_total",
            "Total backend HTTP requests that passed through rate limit observation by route",
            "counter",
        );
        for (key, value) in rate_limit_hits.iter() {
            let _ = writeln!(
                output,
                "backend_http_rate_limit_hits_total{{route=\"{}\"}} {}",
                escape_label_value(&key.route),
                value
            );
        }

        write_help_type(
            output,
            "backend_http_body_bytes_total",
            "Total backend HTTP body bytes by direction and route",
            "counter",
        );
        for (key, value) in body_bytes.iter() {
            let _ = writeln!(
                output,
                "backend_http_body_bytes_total{{direction=\"{}\",route=\"{}\"}} {}",
                escape_label_value(&key.direction),
                escape_label_value(&key.route),
                value
            );
        }
    }

    fn add_body_bytes(&self, direction: &str, route: &str, bytes: u64) {
        let key = BodyBytesKey {
            direction: normalize_direction(direction),
            route: normalize_route(route),
        };
        let mut body_bytes = self.body_bytes.write().expect("http metrics lock poisoned");
        let total = body_bytes.entry(key).or_default();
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
    match value.trim().to_ascii_uppercase().as_str() {
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" => {
            value.trim().to_ascii_uppercase()
        }
        _ => "OTHER".to_string(),
    }
}

fn normalize_route(value: &str) -> String {
    let route = value.split('?').next().unwrap_or(value).trim();
    if route.is_empty() {
        return "/unknown".to_string();
    }
    if route.len() > 128 {
        return "/other".to_string();
    }
    if route.chars().all(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '/' | '_' | '-' | '.' | ':' | '{' | '}')
    }) {
        route.to_string()
    } else {
        "/other".to_string()
    }
}

fn normalize_status(status: u16) -> String {
    match status {
        100..=599 => status.to_string(),
        _ => "other".to_string(),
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
    fn http_metrics_exports_requests_latency_and_bytes() {
        let metrics = HttpMetrics::default();

        metrics.increment_in_flight("/api/v1/users");
        metrics.record_rate_limit_hit("/api/v1/users");
        metrics.record_request("GET", "/api/v1/users?token=secret", 200, 12_000, 0, 128);
        metrics.decrement_in_flight("/api/v1/users");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("# TYPE backend_http_requests_total counter"));
        assert!(output.contains(
            "backend_http_requests_total{method=\"GET\",route=\"/api/v1/users\",status=\"200\"} 1"
        ));
        assert!(output.contains(
            "backend_http_request_duration_seconds_count{method=\"GET\",route=\"/api/v1/users\",status=\"200\"} 1"
        ));
        assert!(output.contains(
            "backend_http_request_duration_seconds_bucket{method=\"GET\",route=\"/api/v1/users\",status=\"200\",le=\"0.005\"} 0"
        ));
        assert!(output.contains(
            "backend_http_request_duration_seconds_bucket{method=\"GET\",route=\"/api/v1/users\",status=\"200\",le=\"0.025\"} 1"
        ));
        assert!(output.contains(
            "backend_http_request_duration_seconds_bucket{method=\"GET\",route=\"/api/v1/users\",status=\"200\",le=\"+Inf\"} 1"
        ));
        assert!(output.contains(
            "backend_http_body_bytes_total{direction=\"response\",route=\"/api/v1/users\"} 128"
        ));
        assert!(output.contains("backend_http_in_flight_requests{route=\"/api/v1/users\"} 0"));
        assert!(output.contains("backend_http_rate_limit_hits_total{route=\"/api/v1/users\"} 1"));
        assert!(!output.contains("secret"));
    }

    #[test]
    fn http_metrics_bounds_untrusted_route_labels() {
        let metrics = HttpMetrics::default();

        metrics.record_request("TRACE", "/api/v1/users/测试", 404, 1, 0, 0);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("method=\"OTHER\""));
        assert!(output.contains("route=\"/other\""));
        assert!(output.contains("status=\"404\""));
        assert!(!output.contains("测试"));
    }
}
