//! Observability configuration loaded from environment variables.

use std::collections::BTreeMap;

/// Runtime configuration for metrics, traces and log correlation.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservabilityConfig {
    pub otel_enabled: bool,
    pub service_name: String,
    pub otlp_endpoint: String,
    pub resource_attributes: BTreeMap<String, String>,
    pub slow_request_ms: u64,
    pub trace_sample_ratio: f64,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        let mut resource_attributes = BTreeMap::new();
        resource_attributes.insert("service.namespace".to_string(), "mp-platform".to_string());
        resource_attributes.insert("deployment.environment".to_string(), "dev".to_string());

        Self {
            otel_enabled: false,
            service_name: "mp-server".to_string(),
            otlp_endpoint: "http://localhost:4317".to_string(),
            resource_attributes,
            slow_request_ms: 500,
            trace_sample_ratio: 1.0,
        }
    }
}

impl ObservabilityConfig {
    /// Load observability configuration from environment variables.
    pub fn from_env() -> Self {
        let defaults = Self::default();
        let resource_attributes = std::env::var("OTEL_RESOURCE_ATTRIBUTES")
            .ok()
            .map(|value| parse_resource_attributes(&value))
            .filter(|attrs| !attrs.is_empty())
            .unwrap_or(defaults.resource_attributes);

        Self {
            otel_enabled: parse_bool_env("LOG_OTEL_ENABLED")
                .or_else(|| parse_bool_env("OTEL_ENABLED"))
                .unwrap_or(defaults.otel_enabled),
            service_name: std::env::var("LOG_OTEL_SERVICE_NAME")
                .or_else(|_| std::env::var("OTEL_SERVICE_NAME"))
                .unwrap_or(defaults.service_name),
            otlp_endpoint: std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
                .unwrap_or(defaults.otlp_endpoint),
            resource_attributes,
            slow_request_ms: std::env::var("OBSERVABILITY_SLOW_REQUEST_MS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(defaults.slow_request_ms),
            trace_sample_ratio: std::env::var("OBSERVABILITY_TRACE_SAMPLE_RATIO")
                .ok()
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value.clamp(0.0, 1.0))
                .unwrap_or(defaults.trace_sample_ratio),
        }
    }
}

fn parse_bool_env(name: &str) -> Option<bool> {
    std::env::var(name)
        .ok()
        .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
}

fn parse_resource_attributes(input: &str) -> BTreeMap<String, String> {
    input
        .split(',')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                return None;
            }
            Some((key.to_string(), value.to_string()))
        })
        .collect()
}
