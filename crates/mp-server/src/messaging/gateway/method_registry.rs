//! Platform bindings for the shared IM method registry.

use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::ProtocolResult;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use mp_im::routing::rpc_registry::{MethodRegistry as SharedMethodRegistry, RpcMetrics};

use super::audit::GatewayAuditLogger;
use super::method_descriptor::{find_method_descriptor, ImplementationStatus, METHOD_DESCRIPTORS};
use super::rate_limiter::RateLimiter;
use crate::monitoring::SystemMetrics;

pub use mp_im::routing::MethodMeta;

/// Supplies the platform RPC catalog and its source-owner compatibility rules.
pub struct MethodRegistry(SharedMethodRegistry);

impl AsRef<SharedMethodRegistry> for MethodRegistry {
    /// Exposes the registry to the shared Wire2 handler adapter.
    fn as_ref(&self) -> &SharedMethodRegistry {
        &self.0
    }
}

impl MethodRegistry {
    /// Creates the platform registry with its generated method catalog.
    pub fn new(rate_limiter: Arc<RateLimiter>, audit_logger: Arc<GatewayAuditLogger>) -> Self {
        Self(SharedMethodRegistry::new(
            rate_limiter,
            audit_logger,
            METHOD_DESCRIPTORS,
        ))
    }

    /// Registers a handler and records the owner declared by the platform catalog.
    #[track_caller]
    pub fn register(&mut self, meta: MethodMeta, handler: Box<dyn RpcHandler>) {
        if let Some(owner) = owner_from_registration_source(meta.method_id) {
            self.0.register_catalogued(owner, meta, handler);
        } else {
            self.0.register(meta, handler);
        }
    }

    /// Exposes the async dispatch capability to the platform nested-query adapter.
    pub fn supports_async_dispatch(&self, method_id: i32) -> bool {
        self.0.supports_async_dispatch(method_id)
    }

    /// Attaches the platform's metrics to this shared registry.
    pub fn set_system_metrics(&self, metrics: Arc<SystemMetrics>) {
        self.0.set_system_metrics(metrics);
    }
}

impl Deref for MethodRegistry {
    type Target = SharedMethodRegistry;

    /// Exposes the shared dispatch and catalog operations.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for MethodRegistry {
    /// Exposes shared registration operations during startup.
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl RpcMetrics for SystemMetrics {
    /// Records the request in the platform in-flight counter.
    fn rpc_request_started(&self, method: &str, method_id: i32) {
        SystemMetrics::rpc_request_started(self, method, method_id);
    }

    /// Records the platform latency and the request and response sizes.
    fn rpc_request_finished(
        &self,
        method: &str,
        method_id: i32,
        status: &str,
        error_class: &str,
        duration_us: u64,
        request_bytes: u64,
        response_bytes: u64,
    ) {
        SystemMetrics::rpc_request_finished(
            self,
            method,
            method_id,
            status,
            error_class,
            duration_us,
            request_bytes,
            response_bytes,
        );
    }

    /// Records a decode error in the platform RPC metrics.
    fn record_rpc_decode_error(&self, method: &str, method_id: i32, error_class: &str) {
        SystemMetrics::record_rpc_decode_error(self, method, method_id, error_class);
    }

    /// Records an authorization failure in the platform RPC metrics.
    fn record_rpc_auth_failure(&self, method: &str, method_id: i32, reason: &str) {
        SystemMetrics::record_rpc_auth_failure(self, method, method_id, reason);
    }

    /// Records the platform's unimplemented-method metric.
    fn record_rpc_unimplemented(&self, method: &str, method_id: i32) {
        SystemMetrics::record_rpc_unimplemented(self, method, method_id);
    }
}

/// Derive the manifest owner from the Rust module that invoked registration.
///
/// Non-catalogued methods intentionally have no tracked owner. Two catalog
/// owners are finer-grained than their source file and are mapped explicitly.
#[track_caller]
fn owner_from_registration_source(method_id: i32) -> Option<&'static str> {
    let descriptor = find_method_descriptor(method_id)?;
    if descriptor.status == ImplementationStatus::Unsupported {
        return None;
    }

    let source = Location::caller().file();
    let source_owner = source.rsplit('/').next()?.strip_suffix(".rs")?;
    let matches = match descriptor.owner {
        "auth_handlers.tl_auth_logout" => source_owner == "auth_handlers",
        "misc_stub_handlers.runtime_config" => source_owner == "misc_stub_handlers",
        owner => source_owner == owner,
    };
    matches.then_some(descriptor.owner)
}

/// Compatibility wrapper for handlers that enforce their own revocation window.
pub struct RevokeTimeGuard<H: RpcHandler> {
    inner: H,
    _time_limit_secs: u64,
}

impl<H: RpcHandler> RevokeTimeGuard<H> {
    /// Associates a revocation window with an existing handler.
    pub fn new(inner: H, time_limit_secs: u64) -> Self {
        Self {
            inner,
            _time_limit_secs: time_limit_secs,
        }
    }
}

impl<H: RpcHandler> RpcHandler for RevokeTimeGuard<H> {
    /// Forwards to the handler that owns the revocation check.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        self.inner.handle(context, params)
    }

    /// Returns the original handler's wire method ID.
    fn method_id(&self) -> i32 {
        self.inner.method_id()
    }

    /// Returns the original handler's timeout.
    fn timeout(&self) -> Duration {
        self.inner.timeout()
    }
}

#[cfg(test)]
mod tests {
    use im_protocol::error::ProtocolError;
    use im_protocol::server::rpc::RpcCancellationToken;
    use std::time::Instant;

    use super::super::audit::InMemoryAuditSink;
    use super::super::rate_limiter::RateLimitConfig;
    use super::*;
    use crate::monitoring::SystemMetrics;
    use im_protocol::server::rpc::RpcHandlerFuture;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::Subscriber;
    use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
    use tracing_subscriber::Layer;

    /// 测试用 echo handler
    struct EchoHandler {
        id: i32,
    }

    impl RpcHandler for EchoHandler {
        fn handle(&self, _ctx: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
            Ok(params.to_vec())
        }
        fn method_id(&self) -> i32 {
            self.id
        }
        fn timeout(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    struct DecodeErrorHandler {
        id: i32,
    }

    struct AsyncOnlyHandler {
        id: i32,
    }

    impl RpcHandler for AsyncOnlyHandler {
        fn handle(&self, _ctx: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
            panic!("async dispatch must not invoke the synchronous handler")
        }

        fn supports_async_dispatch(&self) -> bool {
            true
        }

        fn handle_async<'a>(
            &'a self,
            _context: &'a RpcContext,
            params: &'a [u8],
            _cancellation: RpcCancellationToken,
        ) -> RpcHandlerFuture<'a> {
            Box::pin(async move { Ok(params.to_vec()) })
        }

        fn method_id(&self) -> i32 {
            self.id
        }

        fn timeout(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    impl RpcHandler for DecodeErrorHandler {
        fn handle(&self, _ctx: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
            Err(ProtocolError::DecodingError(
                "invalid payload with token=secret".to_string(),
            ))
        }
        fn method_id(&self) -> i32 {
            self.id
        }
        fn timeout(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    struct RepresentativeWorkHandler {
        id: i32,
    }

    impl RpcHandler for RepresentativeWorkHandler {
        fn handle(&self, _ctx: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
            let mut accumulator = 0xcbf29ce484222325_u64;
            for index in 0..65_536_u64 {
                accumulator ^= index.wrapping_add(params.len() as u64);
                accumulator = accumulator.wrapping_mul(0x100000001b3);
            }
            std::hint::black_box(accumulator);
            Ok(params.to_vec())
        }

        fn method_id(&self) -> i32 {
            self.id
        }

        fn timeout(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    #[derive(Debug, Clone, Default)]
    struct CapturedSpan {
        name: String,
        fields: HashMap<String, String>,
    }

    #[derive(Clone, Default)]
    struct CaptureLayer {
        spans: Arc<Mutex<Vec<CapturedSpan>>>,
    }

    impl CaptureLayer {
        fn rpc_spans(&self) -> Vec<CapturedSpan> {
            self.spans
                .lock()
                .unwrap()
                .iter()
                .filter(|span| span.name.starts_with("rpc "))
                .cloned()
                .collect()
        }
    }

    impl<S> Layer<S> for CaptureLayer
    where
        S: Subscriber,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: LayerContext<'_, S>) {
            let mut visitor = FieldCaptureVisitor::default();
            attrs.record(&mut visitor);
            self.spans.lock().unwrap().push(CapturedSpan {
                name: attrs.metadata().name().to_string(),
                fields: visitor.fields,
            });
        }

        fn on_record(&self, _id: &Id, values: &Record<'_>, _ctx: LayerContext<'_, S>) {
            let mut visitor = FieldCaptureVisitor::default();
            values.record(&mut visitor);
            if visitor.fields.is_empty() {
                return;
            }
            if let Some(span) = self.spans.lock().unwrap().last_mut() {
                span.fields.extend(visitor.fields);
            }
        }
    }

    #[derive(Default)]
    struct FieldCaptureVisitor {
        fields: HashMap<String, String>,
    }

    impl Visit for FieldCaptureVisitor {
        fn record_str(&mut self, field: &Field, value: &str) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_i64(&mut self, field: &Field, value: i64) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_u64(&mut self, field: &Field, value: u64) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_bool(&mut self, field: &Field, value: bool) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.fields
                .insert(field.name().to_string(), format!("{value:?}"));
        }
    }

    fn make_context(user_id: Option<i64>) -> RpcContext {
        RpcContext::builder()
            .connection_id("test".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(user_id)
            .request_id(1)
            .method_id(0)
            .timestamp(0)
            .build()
    }

    #[test]
    fn test_gateway_basic_flow() {
        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let sink = Arc::new(InMemoryAuditSink::new(100));
        let mut audit = GatewayAuditLogger::new();
        audit.add_sink(sink.clone());
        let audit = Arc::new(audit);

        let mut registry = MethodRegistry::new(rl, audit);
        registry.register(
            MethodMeta {
                method_id: 1000,
                name: "test.echo".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 1000 }),
        );

        let ctx = make_context(Some(42));
        let result = registry.handle_request(&ctx, 1000, b"hello");
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), b"hello");

        // 应当有审计记录
        assert_eq!(sink.len(), 1);
    }

    #[test]
    fn test_gateway_auth_required() {
        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rl, audit);

        registry.register(
            MethodMeta {
                method_id: 2000,
                name: "test.secure".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 2000 }),
        );

        // 无 user_id → 401
        let ctx = make_context(None);
        let result = registry.handle_request(&ctx, 2000, b"data");
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn async_dispatch_delegates_only_to_an_opt_in_handler() {
        // given
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit_logger = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        registry.register(
            MethodMeta {
                method_id: 2002,
                name: "test.async".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(AsyncOnlyHandler { id: 2002 }),
        );

        // when
        let result = registry
            .handle_request_async(
                &make_context(Some(42)),
                2002,
                b"async-payload",
                RpcCancellationToken::default(),
            )
            .await;

        // then
        assert!(registry.supports_async_dispatch(2002));
        assert_eq!(
            result.expect("async handler should return its payload"),
            b"async-payload"
        );
    }

    #[test]
    #[should_panic(expected = "duplicate rpc handler registration")]
    fn duplicate_method_registration_fails_fast() {
        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rl, audit);

        registry.register(
            MethodMeta {
                method_id: 2001,
                name: "test.first_owner".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 2001 }),
        );
        registry.register(
            MethodMeta {
                method_id: 2001,
                name: "test.second_owner".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 2001 }),
        );
    }

    #[test]
    fn test_gateway_rate_limit() {
        let config = RateLimitConfig {
            window: Duration::from_secs(60),
            max_requests: 2,
        };
        let rl = Arc::new(RateLimiter::new(config));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rl, audit);

        registry.register(
            MethodMeta {
                method_id: 3000,
                name: "test.limited".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 3000 }),
        );

        let ctx = make_context(Some(1));
        assert!(registry.handle_request(&ctx, 3000, b"1").is_ok());
        assert!(registry.handle_request(&ctx, 3000, b"2").is_ok());
        // 第3次触发限流
        let result = registry.handle_request(&ctx, 3000, b"3");
        assert!(result.is_err());
    }

    #[test]
    fn test_gateway_records_rpc_metrics() {
        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let metrics = Arc::new(SystemMetrics::default());
        let mut registry = MethodRegistry::new(rl, audit);
        registry.set_system_metrics(metrics.clone());

        registry.register(
            MethodMeta {
                method_id: 4000,
                name: "test.echo".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 4000 }),
        );
        registry.register(
            MethodMeta {
                method_id: 4001,
                name: "test.decode".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(DecodeErrorHandler { id: 4001 }),
        );

        assert!(registry
            .handle_request(&make_context(Some(42)), 4000, b"hello")
            .is_ok());
        assert!(registry
            .handle_request(&make_context(None), 4000, b"secret-token")
            .is_err());
        assert!(registry
            .handle_request(&make_context(Some(42)), 4001, b"bad-payload")
            .is_err());

        let mut output = String::new();
        metrics.rpc.append_prometheus_metrics(&mut output);

        assert!(output.contains("backend_rpc_requests_total{rpc_method=\"test.echo\",rpc_method_id=\"4000\",status=\"ok\",error_class=\"none\"} 1"));
        assert!(output.contains("backend_rpc_requests_total{rpc_method=\"test.echo\",rpc_method_id=\"4000\",status=\"auth_failed\",error_class=\"auth_failed\"} 1"));
        assert!(output.contains("backend_rpc_auth_failures_total{rpc_method=\"test.echo\",rpc_method_id=\"4000\",reason=\"missing_credentials\"} 1"));
        assert!(output.contains("backend_rpc_requests_total{rpc_method=\"test.decode\",rpc_method_id=\"4001\",status=\"error\",error_class=\"decode_error\"} 1"));
        assert!(output.contains("backend_rpc_decode_errors_total{rpc_method=\"test.decode\",rpc_method_id=\"4001\",error_class=\"decode_error\"} 1"));
        assert!(output.contains("backend_rpc_payload_bytes_total{rpc_method=\"test.echo\",rpc_method_id=\"4000\",direction=\"request\"} 17"));
        assert!(output.contains("backend_rpc_payload_bytes_total{rpc_method=\"test.echo\",rpc_method_id=\"4000\",direction=\"response\"} 5"));
        assert!(output
            .contains("backend_rpc_in_flight{rpc_method=\"test.echo\",rpc_method_id=\"4000\"} 0"));
        assert!(!output.contains("secret-token"));
        assert!(!output.contains("bad-payload"));
        assert!(!output.contains("user_id"));
    }

    #[test]
    fn test_gateway_metrics_can_be_injected_after_registry_is_shared() {
        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rl, audit);

        registry.register(
            MethodMeta {
                method_id: 5000,
                name: "test.shared".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 5000 }),
        );

        let registry = Arc::new(registry);
        let metrics = Arc::new(SystemMetrics::default());
        registry.set_system_metrics(metrics.clone());

        assert!(registry
            .handle_request(&make_context(Some(42)), 5000, b"hello")
            .is_ok());

        let mut output = String::new();
        metrics.rpc.append_prometheus_metrics(&mut output);

        assert!(output.contains("backend_rpc_requests_total{rpc_method=\"test.shared\",rpc_method_id=\"5000\",status=\"ok\",error_class=\"none\"} 1"));
    }

    #[test]
    fn test_gateway_records_unimplemented_rpc_metric() {
        struct UnsupportedHandler;

        impl RpcHandler for UnsupportedHandler {
            fn handle(&self, _ctx: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
                Err(ProtocolError::RpcError {
                    code: 501,
                    message: "not implemented".to_string(),
                })
            }

            fn method_id(&self) -> i32 {
                5001
            }

            fn timeout(&self) -> Duration {
                Duration::from_secs(5)
            }
        }

        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let metrics = Arc::new(SystemMetrics::default());
        let mut registry = MethodRegistry::new(rl, audit);
        registry.set_system_metrics(metrics.clone());
        registry.register(
            MethodMeta {
                method_id: 5001,
                name: "test.unsupported".to_string(),
                mutating: false,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(UnsupportedHandler),
        );

        assert!(registry
            .handle_request(&make_context(None), 5001, b"payload")
            .is_err());

        let mut output = String::new();
        metrics.rpc.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_rpc_unimplemented_total{rpc_method=\"test.unsupported\",rpc_method_id=\"5001\"} 1"
        ));
    }

    #[test]
    #[should_panic(expected = "manifest auth policy mismatch")]
    fn catalogued_method_rejects_auth_policy_drift() {
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit);
        registry.register(
            MethodMeta {
                // messages.deleteHistory is catalogued as authenticated.
                method_id: -1332768214,
                name: "messages.deleteHistory".to_string(),
                mutating: true,
                requires_auth: false,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: -1332768214 }),
        );
    }

    #[test]
    #[should_panic(expected = "manifest mutating policy mismatch")]
    fn catalogued_method_rejects_mutating_policy_drift() {
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit);
        registry.register(
            MethodMeta {
                // messages.deleteHistory is catalogued as a write method.
                method_id: -1332768214,
                name: "messages.deleteHistory".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: -1332768214 }),
        );
    }

    #[test]
    #[should_panic(expected = "manifest owner mismatch")]
    fn catalogued_method_rejects_owner_drift() {
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit);
        let descriptor = METHOD_DESCRIPTORS
            .iter()
            .find(|descriptor| descriptor.status != ImplementationStatus::Unsupported)
            .expect("catalog must contain a handler-owned method");

        registry.register_catalogued(
            "wrong_handler_module",
            MethodMeta {
                method_id: descriptor.method_id,
                name: descriptor.wire_name.to_string(),
                mutating: descriptor.mutating,
                requires_auth: descriptor.requires_auth(),
                revoke_time_limit: None,
            },
            Box::new(EchoHandler {
                id: descriptor.method_id,
            }),
        );
    }

    #[test]
    #[should_panic(expected = "manifest handler-factory coverage missing registrations")]
    fn manifest_factory_coverage_rejects_missing_partial_or_implemented_methods() {
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let registry = MethodRegistry::new(rate_limiter, audit);

        registry.validate_manifest_factory_coverage();
    }

    #[test]
    fn manifest_factory_coverage_allows_all_non_stub_methods() {
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit);

        for descriptor in METHOD_DESCRIPTORS
            .iter()
            .filter(|descriptor| descriptor.status != ImplementationStatus::Unsupported)
        {
            registry.register_catalogued(
                descriptor.owner,
                MethodMeta {
                    method_id: descriptor.method_id,
                    name: descriptor.wire_name.to_string(),
                    mutating: descriptor.mutating,
                    requires_auth: descriptor.requires_auth(),
                    revoke_time_limit: None,
                },
                Box::new(EchoHandler {
                    id: descriptor.method_id,
                }),
            );
        }

        registry.validate_manifest_factory_coverage();
    }

    #[test]
    fn test_gateway_creates_rpc_trace_span() {
        let rl = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let audit = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rl, audit);

        registry.register(
            MethodMeta {
                method_id: 6000,
                name: "test.trace".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(EchoHandler { id: 6000 }),
        );

        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        tracing::subscriber::with_default(subscriber, || {
            assert!(registry
                .handle_request(&make_context(Some(42)), 6000, b"hello")
                .is_ok());
        });

        let spans = capture.rpc_spans();
        let span = spans
            .iter()
            .find(|span| span.fields.get("otel.name").map(String::as_str) == Some("rpc test.trace"))
            .expect("rpc dispatch should create a span with method-specific otel.name");
        assert_eq!(span.name, "rpc dispatch");
        assert_eq!(
            span.fields.get("rpc.method").map(String::as_str),
            Some("test.trace")
        );
        assert_eq!(
            span.fields.get("rpc.method_id").map(String::as_str),
            Some("6000")
        );
        assert_eq!(
            span.fields.get("auth.state").map(String::as_str),
            Some("authenticated")
        );
        assert_eq!(
            span.fields.get("app.scope").map(String::as_str),
            Some("default")
        );
        assert_eq!(
            span.fields.get("error.type").map(String::as_str),
            Some("none")
        );
    }

    #[test]
    #[ignore = "slow: host performance acceptance; run explicitly and serially"]
    fn rpc_metrics_p95_overhead_stays_below_five_percent() {
        fn registry(with_metrics: bool) -> MethodRegistry {
            let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
            let audit = Arc::new(GatewayAuditLogger::new());
            let mut registry = MethodRegistry::new(rate_limiter, audit);
            if with_metrics {
                registry.set_system_metrics(Arc::new(SystemMetrics::default()));
            }
            registry.register(
                MethodMeta {
                    method_id: 7000,
                    name: "test.performance".to_string(),
                    mutating: false,
                    requires_auth: false,
                    revoke_time_limit: None,
                },
                Box::new(RepresentativeWorkHandler { id: 7000 }),
            );
            registry
        }

        fn p95(samples: &mut [u128]) -> u128 {
            samples.sort_unstable();
            samples[(samples.len() * 95).div_ceil(100).saturating_sub(1)]
        }

        let baseline = registry(false);
        let observed = registry(true);
        let context = make_context(None);
        let payload = b"representative-rpc-payload";

        for _ in 0..1_000 {
            assert!(baseline.handle_request(&context, 7000, payload).is_ok());
            assert!(observed.handle_request(&context, 7000, payload).is_ok());
        }

        let mut baseline_samples = Vec::with_capacity(20_000);
        let mut observed_samples = Vec::with_capacity(20_000);
        for index in 0..20_000 {
            let (first, second) = if index % 2 == 0 {
                (&baseline, &observed)
            } else {
                (&observed, &baseline)
            };
            let started = Instant::now();
            assert!(first.handle_request(&context, 7000, payload).is_ok());
            let first_elapsed = started.elapsed().as_nanos();
            let started = Instant::now();
            assert!(second.handle_request(&context, 7000, payload).is_ok());
            let second_elapsed = started.elapsed().as_nanos();
            if index % 2 == 0 {
                baseline_samples.push(first_elapsed);
                observed_samples.push(second_elapsed);
            } else {
                observed_samples.push(first_elapsed);
                baseline_samples.push(second_elapsed);
            }
        }

        let baseline_p95_ns = p95(&mut baseline_samples);
        let observed_p95_ns = p95(&mut observed_samples);
        let overhead_percent =
            (observed_p95_ns as f64 - baseline_p95_ns as f64) * 100.0 / baseline_p95_ns as f64;
        println!(
            "PERF-003 baseline_p95_ns={baseline_p95_ns} observed_p95_ns={observed_p95_ns} overhead_percent={overhead_percent:.3} samples=20000"
        );

        assert!(
            overhead_percent < 5.0,
            "RPC metrics p95 overhead {overhead_percent:.3}% exceeded 5%: baseline={baseline_p95_ns}ns observed={observed_p95_ns}ns"
        );
    }
}
