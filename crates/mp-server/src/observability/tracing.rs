//! Trace helper functions with feature-gated OpenTelemetry boundaries.

use super::scrubber::scrub_sensitive;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceAttribute {
    pub key: String,
    pub value: String,
}

impl TraceAttribute {
    pub fn sanitized(key: impl Into<String>, value: impl AsRef<str>) -> Self {
        Self {
            key: key.into(),
            value: scrub_sensitive(value.as_ref()),
        }
    }
}

pub fn rpc_span_name(method_name: &str) -> String {
    format!("rpc {}", method_name.trim())
}

pub const AUTH_CHECK_SPAN: &str = "auth.check";
pub const MESSAGE_PERSIST_SPAN: &str = "message.persist";
pub const MESSAGE_ROUTE_SPAN: &str = "message.route";
pub const OFFLINE_QUEUE_SPAN: &str = "offline.queue";
pub const PUSH_ENQUEUE_SPAN: &str = "push.enqueue";
pub const PUSH_TERMINAL_FAILURE_SPAN: &str = "push.terminal_failure";
pub const UPDATES_WRITE_SPAN: &str = "updates.write";
pub const WEBSOCKET_DELIVER_SPAN: &str = "websocket.deliver";

/// Serializes the active OpenTelemetry span as a W3C `traceparent` value.
#[cfg(feature = "otel")]
pub fn current_traceparent() -> Option<String> {
    use tracing_opentelemetry::OpenTelemetrySpanExt;

    let context = tracing::Span::current().context();
    let span = opentelemetry::trace::TraceContextExt::span(&context);
    let span_context = span.span_context();
    span_context.is_valid().then(|| {
        format!(
            "00-{}-{}-{:02x}",
            span_context.trace_id(),
            span_context.span_id(),
            span_context.trace_flags().to_u8()
        )
    })
}

/// Returns no propagation data when OpenTelemetry support is not compiled in.
#[cfg(not(feature = "otel"))]
pub fn current_traceparent() -> Option<String> {
    None
}

/// Parses a W3C `traceparent` into a remote OpenTelemetry parent context.
#[cfg(feature = "otel")]
pub fn remote_parent_context(traceparent: &str) -> Option<opentelemetry::Context> {
    use opentelemetry::trace::{
        SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState,
    };

    let mut parts = traceparent.split('-');
    let version = parts.next()?;
    let trace_id_hex = parts.next()?;
    let span_id_hex = parts.next()?;
    let flags_hex = parts.next()?;
    if parts.next().is_some()
        || version != "00"
        || trace_id_hex.len() != 32
        || span_id_hex.len() != 16
        || flags_hex.len() != 2
    {
        return None;
    }
    let trace_id = TraceId::from_hex(trace_id_hex).ok()?;
    let span_id = SpanId::from_hex(span_id_hex).ok()?;
    let flags = u8::from_str_radix(flags_hex, 16).ok()?;
    let span_context = SpanContext::new(
        trace_id,
        span_id,
        TraceFlags::new(flags),
        true,
        TraceState::default(),
    );
    span_context
        .is_valid()
        .then(|| opentelemetry::Context::new().with_remote_span_context(span_context))
}

pub fn normalize_im_chat_type(chat_type: &str) -> &'static str {
    match chat_type {
        "user" | "private" | "peer_user" => "private",
        "chat" | "group" | "peer_chat" => "group",
        "channel" | "supergroup" | "peer_channel" => "channel",
        "messages" | "unknown" => "unknown",
        _ => "other",
    }
}

pub fn normalize_im_delivery_stage(stage: &str) -> &'static str {
    match stage {
        "auth" => "auth",
        "persist" => "persist",
        "route" => "route",
        "updates" => "updates",
        "websocket" => "websocket",
        "offline_queue" => "offline_queue",
        "push_enqueue" => "push_enqueue",
        "push_terminal_failure" => "push_terminal_failure",
        _ => "other",
    }
}

pub fn normalize_im_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "error" => "error",
        "skipped" => "skipped",
        "queued" => "queued",
        "delivered" => "delivered",
        "offline" => "offline",
        _ => "unknown",
    }
}

pub fn normalize_push_type(push_type: impl std::fmt::Debug) -> &'static str {
    let value = format!("{push_type:?}");
    match value.as_str() {
        "Realtime" => "realtime",
        "PtsUpdate" => "pts_update",
        "QtsUpdate" => "qts_update",
        "ChannelUpdate" => "channel_update",
        "DeviceSeqUpdate" => "device_seq_update",
        _ => "other",
    }
}

pub fn error_type_from_result<T, E>(result: &Result<T, E>) -> &'static str {
    if result.is_ok() {
        "none"
    } else {
        "error"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcSpanAttributes {
    pub rpc_method: TraceAttribute,
    pub rpc_method_id: TraceAttribute,
    pub app_scope: TraceAttribute,
    pub auth_state: TraceAttribute,
    pub error_type: TraceAttribute,
}

impl RpcSpanAttributes {
    pub fn new(
        method_name: &str,
        method_id: i32,
        app_scope: impl AsRef<str>,
        auth_state: impl AsRef<str>,
        error_type: impl AsRef<str>,
    ) -> Self {
        Self {
            rpc_method: TraceAttribute::sanitized("rpc.method", method_name),
            rpc_method_id: TraceAttribute::sanitized("rpc.method_id", method_id.to_string()),
            app_scope: TraceAttribute::sanitized("app.scope", app_scope),
            auth_state: TraceAttribute::sanitized("auth.state", auth_state),
            error_type: TraceAttribute::sanitized("error.type", error_type),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_span_name_uses_required_prefix() {
        assert_eq!(
            rpc_span_name("messages.sendMessage"),
            "rpc messages.sendMessage"
        );
    }

    #[test]
    fn rpc_span_attributes_use_required_low_cardinality_keys() {
        let attrs = RpcSpanAttributes::new(
            "messages.sendMessage",
            1001,
            "authenticated",
            "authenticated",
            "none",
        );

        assert_eq!(attrs.rpc_method.key, "rpc.method");
        assert_eq!(attrs.rpc_method.value, "messages.sendMessage");
        assert_eq!(attrs.rpc_method_id.key, "rpc.method_id");
        assert_eq!(attrs.rpc_method_id.value, "1001");
        assert_eq!(attrs.app_scope.key, "app.scope");
        assert_eq!(attrs.app_scope.value, "authenticated");
        assert_eq!(attrs.auth_state.key, "auth.state");
        assert_eq!(attrs.auth_state.value, "authenticated");
        assert_eq!(attrs.error_type.key, "error.type");
        assert_eq!(attrs.error_type.value, "none");
    }

    #[test]
    fn im_trace_label_normalizers_keep_low_cardinality_values() {
        assert_eq!(normalize_im_chat_type("user"), "private");
        assert_eq!(normalize_im_chat_type("chat"), "group");
        assert_eq!(normalize_im_chat_type("channel"), "channel");
        assert_eq!(normalize_im_chat_type("123456"), "other");

        assert_eq!(normalize_im_delivery_stage("persist"), "persist");
        assert_eq!(normalize_im_delivery_stage("anything"), "other");

        assert_eq!(normalize_im_status("ok"), "ok");
        assert_eq!(normalize_im_status("unexpected"), "unknown");
    }

    #[cfg(feature = "otel")]
    #[test]
    fn remote_parent_context_accepts_only_valid_w3c_traceparent() {
        use opentelemetry::trace::TraceContextExt;

        let context =
            remote_parent_context("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
                .expect("valid traceparent should produce a remote parent context");
        let span = context.span();
        let span_context = span.span_context();
        assert!(span_context.is_remote());
        assert_eq!(
            span_context.trace_id().to_string(),
            "4bf92f3577b34da6a3ce929d0e0e4736"
        );
        assert_eq!(span_context.span_id().to_string(), "00f067aa0ba902b7");
        assert!(remote_parent_context("invalid").is_none());
        assert!(
            remote_parent_context("00-00000000000000000000000000000000-00f067aa0ba902b7-01")
                .is_none()
        );
    }
}
