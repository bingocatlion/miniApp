//! W3C trace context (`traceparent`) across services (observability.md §4).

use std::collections::HashMap;

use opentelemetry::propagation::TextMapPropagator;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// Headers carrying the current span's trace context (`traceparent`, and `tracestate` when present).
pub fn inject_current() -> HashMap<String, String> {
    let mut headers = HashMap::new();
    TraceContextPropagator::new().inject_context(&tracing::Span::current().context(), &mut headers);
    headers
}

/// Makes `span` a child of the remote context in `headers` (no-op when absent or invalid).
pub fn set_remote_parent(span: &tracing::Span, headers: &HashMap<String, String>) {
    if headers
        .get("traceparent")
        .and_then(|v| parse_traceparent(v))
        .is_none()
    {
        return;
    }
    span.set_parent(TraceContextPropagator::new().extract(headers));
}

/// Parses `traceparent` = `00-<32 hex trace>-<16 hex span>-<2 hex flags>`; `None` when malformed or all-zero ids.
pub fn parse_traceparent(v: &str) -> Option<(String, String, u8)> {
    let parts: Vec<&str> = v.split('-').collect();
    let hex_lower = |s: &str, n: usize| {
        s.len() == n
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let [version, trace, span, flags] = parts.as_slice() else {
        return None;
    };
    if !hex_lower(version, 2)
        || *version == "ff"
        || !hex_lower(trace, 32)
        || !hex_lower(span, 16)
        || !hex_lower(flags, 2)
    {
        return None;
    }
    if trace.bytes().all(|b| b == b'0') || span.bytes().all(|b| b == b'0') {
        return None;
    }
    Some((
        trace.to_string(),
        span.to_string(),
        u8::from_str_radix(flags, 16).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_parse_valid_traceparent_and_reject_malformed() {
        assert_eq!(
            parse_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
            Some((
                "4bf92f3577b34da6a3ce929d0e0e4736".into(),
                "00f067aa0ba902b7".into(),
                1
            ))
        );
        for bad in [
            "",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "zz-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
        ] {
            assert_eq!(parse_traceparent(bad), None, "{bad}");
        }
    }
}
