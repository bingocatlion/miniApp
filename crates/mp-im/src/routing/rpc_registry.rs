//! IM RPC registration, admission checks and dispatch.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use parking_lot::RwLock as ParkingRwLock;
use tracing::{info, info_span};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};

use super::rpc_audit::{AuditEvent, AuditEventKind, GatewayAuditLogger};
use super::rpc_descriptor::{ImplementationStatus, MethodDescriptor};
use super::MethodMeta;

/// Decision from the request limiter selected by the host.
#[derive(Debug, Clone)]
pub enum RateLimitResult {
    Allowed,
    Limited { retry_after: Duration },
}

/// Applies the host's existing RPC limit to an authenticated user and method.
pub trait RpcRateLimiter: Send + Sync {
    /// Checks and records a request against the current window.
    fn check(&self, user_id: i64, method_id: i32) -> RateLimitResult;
}

/// Receives dispatch metrics using the host's metrics implementation.
pub trait RpcMetrics: Send + Sync {
    /// Records a known RPC entering dispatch.
    fn rpc_request_started(&self, method: &str, method_id: i32);

    /// Records the final dispatch outcome and payload sizes.
    #[allow(clippy::too_many_arguments)]
    fn rpc_request_finished(
        &self,
        method: &str,
        method_id: i32,
        status: &str,
        error_class: &str,
        duration_us: u64,
        request_bytes: u64,
        response_bytes: u64,
    );

    /// Records an invalid RPC payload.
    fn record_rpc_decode_error(&self, method: &str, method_id: i32, error_class: &str);

    /// Records a failed RPC authorization check.
    fn record_rpc_auth_failure(&self, method: &str, method_id: i32, reason: &str);

    /// Records a registered method reporting that it is unimplemented.
    fn record_rpc_unimplemented(&self, method: &str, method_id: i32);
}

/// 方法注册条目
struct MethodEntry {
    meta: MethodMeta,
    owner: Option<&'static str>,
    handler: Box<dyn RpcHandler>,
}

/// 网关方法注册表
///
/// 在 im-protocol RpcServer 之上增加频控、审计、权限校验层。
/// ProtocolServer 初始化时将此注册表的 handler 注入到 RpcServer。
pub struct MethodRegistry {
    methods: HashMap<i32, MethodEntry>,
    rate_limiter: Arc<dyn RpcRateLimiter>,
    audit_logger: Arc<GatewayAuditLogger>,
    system_metrics: ParkingRwLock<Option<Arc<dyn RpcMetrics>>>,
    descriptors: &'static [MethodDescriptor],
}

impl AsRef<MethodRegistry> for MethodRegistry {
    /// Returns the dispatch registry used by the Wire2 adapter.
    fn as_ref(&self) -> &MethodRegistry {
        self
    }
}

/// Adapts a shared registry entry to a unary Wire2 handler.
pub struct GatewayDispatchHandler<R> {
    method_id: i32,
    registry: Arc<R>,
    timeout: Duration,
}

impl<R> GatewayDispatchHandler<R> {
    /// Binds a method to the registry and to the timeout used by its host.
    pub fn new(method_id: i32, registry: Arc<R>, timeout: Duration) -> Self {
        Self {
            method_id,
            registry,
            timeout,
        }
    }
}

impl<R: AsRef<MethodRegistry> + Send + Sync> RpcHandler for GatewayDispatchHandler<R> {
    /// Dispatches a synchronous request through the shared policy.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        self.registry
            .as_ref()
            .as_ref()
            .handle_request(context, self.method_id, params)
    }

    /// Reports the underlying handler's opt-in to cooperative cancellation.
    fn supports_async_dispatch(&self) -> bool {
        self.registry
            .as_ref()
            .as_ref()
            .supports_async_dispatch(self.method_id)
    }

    /// Carries the original cancellation token through the shared async policy.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(self.registry.as_ref().as_ref().handle_request_async(
            context,
            self.method_id,
            params,
            cancellation,
        ))
    }

    /// Returns the method's existing Wire2 identifier.
    fn method_id(&self) -> i32 {
        self.method_id
    }

    /// Returns the deadline selected when assembling the transport handler.
    fn timeout(&self) -> Duration {
        self.timeout
    }
}

impl MethodRegistry {
    /// Creates a registry using the host's limiter, audit sinks and immutable method catalog.
    pub fn new(
        rate_limiter: Arc<dyn RpcRateLimiter>,
        audit_logger: Arc<GatewayAuditLogger>,
        descriptors: &'static [MethodDescriptor],
    ) -> Self {
        Self {
            methods: HashMap::new(),
            rate_limiter,
            audit_logger,
            system_metrics: ParkingRwLock::new(None),
            descriptors,
        }
    }

    /// Attaches a host metrics receiver to a registry that may already be shared.
    pub fn set_system_metrics(&self, metrics: Arc<dyn RpcMetrics>) {
        *self.system_metrics.write() = Some(metrics);
    }

    /// Registers a handler without a declared catalog owner.
    pub fn register(&mut self, meta: MethodMeta, handler: Box<dyn RpcHandler>) {
        self.register_inner(None, meta, handler);
    }

    /// Register a handler with the manifest owner declared by its handler module.
    ///
    /// Catalogued partial/implemented methods must use this path so startup can
    /// reject a handler moved to another owner without updating the manifest.
    pub fn register_catalogued(
        &mut self,
        owner: &'static str,
        meta: MethodMeta,
        handler: Box<dyn RpcHandler>,
    ) {
        self.register_inner(Some(owner), meta, handler);
    }

    fn register_inner(
        &mut self,
        owner: Option<&'static str>,
        meta: MethodMeta,
        handler: Box<dyn RpcHandler>,
    ) {
        assert_eq!(meta.method_id, handler.method_id(), "method_id mismatch");
        if let Some(descriptor) = self
            .descriptors
            .iter()
            .find(|descriptor| descriptor.method_id == meta.method_id)
        {
            assert_eq!(
                meta.name, descriptor.wire_name,
                "manifest wire_name mismatch for method_id={}",
                meta.method_id
            );
            assert_eq!(
                meta.requires_auth,
                descriptor.requires_auth(),
                "manifest auth policy mismatch for method_id={}",
                meta.method_id
            );
            assert_eq!(
                meta.mutating, descriptor.mutating,
                "manifest mutating policy mismatch for method_id={}",
                meta.method_id
            );
            if descriptor.status != ImplementationStatus::Unsupported {
                assert_eq!(
                    owner,
                    Some(descriptor.owner),
                    "manifest owner mismatch for method_id={}",
                    meta.method_id
                );
            }
        }
        if let Some(existing) = self.methods.get(&meta.method_id) {
            panic!(
                "duplicate rpc handler registration: method_id={} existing_owner={} incoming_owner={}",
                meta.method_id, existing.meta.name, meta.name
            );
        }
        self.methods.insert(
            meta.method_id,
            MethodEntry {
                meta,
                owner,
                handler,
            },
        );
    }

    /// Verify that every catalogued non-stub method has a real registration.
    ///
    /// This runs while the protocol server is assembled, before the registry
    /// becomes shared with the RPC dispatcher. It deliberately does not treat
    /// a registered handler as proof that its business behavior is complete.
    pub fn validate_manifest_factory_coverage(&self) {
        let missing: Vec<&str> = self
            .descriptors
            .iter()
            .filter(|descriptor| descriptor.status != ImplementationStatus::Unsupported)
            .filter(|descriptor| {
                self.methods
                    .get(&descriptor.method_id)
                    .is_none_or(|entry| entry.owner != Some(descriptor.owner))
            })
            .map(|descriptor| descriptor.wire_name)
            .collect();

        assert!(
            missing.is_empty(),
            "manifest handler-factory coverage missing registrations: {}",
            missing.join(", ")
        );
    }

    /// 通过网关处理 RPC 请求（频控 + 审计 + handler 调用）
    pub fn handle_request(
        &self,
        context: &RpcContext,
        method_id: i32,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let start = Instant::now();

        let entry = match self.methods.get(&method_id) {
            Some(entry) => entry,
            None => {
                let span = rpc_dispatch_span(
                    "unknown",
                    method_id,
                    rpc_auth_state(context),
                    rpc_app_scope(context),
                );
                let _guard = span.enter();
                span.record("error.type", "unknown_method");
                if let Some(metrics) = self.system_metrics.read().clone() {
                    metrics.rpc_request_finished(
                        "unknown",
                        method_id,
                        "unknown_method",
                        "unknown_method",
                        duration_to_micros(start.elapsed()),
                        params.len() as u64,
                        0,
                    );
                }
                return Err(ProtocolError::InvalidConstructorId(method_id));
            }
        };

        let user_id = context.user_id();
        let method_name = entry.meta.name.as_str();
        let span = rpc_dispatch_span(
            method_name,
            method_id,
            rpc_auth_state(context),
            rpc_app_scope(context),
        );
        let _guard = span.enter();
        if let Some(metrics) = self.system_metrics.read().clone() {
            metrics.rpc_request_started(method_name, method_id);
        }
        info!(
            "rpc dispatch start: method_id={} method_name={} params_len={}",
            method_id,
            method_name,
            params.len()
        );

        // 1. 频控检查
        if let Some(uid) = user_id {
            match self.rate_limiter.check(uid, method_id) {
                RateLimitResult::Allowed => {}
                RateLimitResult::Limited { retry_after } => {
                    let elapsed = start.elapsed();
                    span.record("error.type", "rate_limited");
                    self.emit_audit(
                        context,
                        &entry.meta,
                        AuditEventKind::RateLimited,
                        false,
                        Some(429),
                        elapsed,
                    );
                    if let Some(metrics) = self.system_metrics.read().clone() {
                        metrics.rpc_request_finished(
                            method_name,
                            method_id,
                            "rate_limited",
                            "rate_limited",
                            duration_to_micros(elapsed),
                            params.len() as u64,
                            0,
                        );
                    }
                    return Err(ProtocolError::RpcError {
                        code: 429,
                        message: format!("FLOOD_WAIT_{}", retry_after.as_secs()),
                    });
                }
            }
        }

        // 2. 认证检查
        if entry.meta.requires_auth && user_id.is_none() {
            let elapsed = start.elapsed();
            span.record("error.type", "auth_failed");
            self.emit_audit(
                context,
                &entry.meta,
                AuditEventKind::AuthDenied,
                false,
                Some(401),
                elapsed,
            );
            if let Some(metrics) = self.system_metrics.read().clone() {
                metrics.record_rpc_auth_failure(method_name, method_id, "authentication_required");
                metrics.rpc_request_finished(
                    method_name,
                    method_id,
                    "auth_failed",
                    "auth_failed",
                    duration_to_micros(elapsed),
                    params.len() as u64,
                    0,
                );
            }
            return Err(ProtocolError::AuthenticationFailed(
                "authentication required".to_string(),
            ));
        }

        // 3. 调用 handler
        let result = entry.handler.handle(context, params);
        let elapsed = start.elapsed();

        // 4. 审计日志
        let (success, error_code) = match &result {
            Ok(_) => (true, None),
            Err(e) => (false, Some(e.error_code())),
        };
        let span_error_type = result
            .as_ref()
            .err()
            .map(classify_protocol_error)
            .unwrap_or("none");
        span.record("error.type", span_error_type);
        if let Some(metrics) = self.system_metrics.read().clone() {
            let (status, error_class, response_bytes) = match &result {
                Ok(response) => ("ok", "none", response.len() as u64),
                Err(error) => {
                    let error_class = classify_protocol_error(error);
                    if error_class == "decode_error" {
                        metrics.record_rpc_decode_error(method_name, method_id, error_class);
                    }
                    if error_class == "auth_failed" {
                        metrics.record_rpc_auth_failure(method_name, method_id, error_class);
                    }
                    if matches!(error, ProtocolError::RpcError { code: 501, .. }) {
                        metrics.record_rpc_unimplemented(method_name, method_id);
                    }
                    ("error", error_class, 0)
                }
            };
            metrics.rpc_request_finished(
                method_name,
                method_id,
                status,
                error_class,
                duration_to_micros(elapsed),
                params.len() as u64,
                response_bytes,
            );
        }

        if entry.meta.mutating || !success {
            self.emit_audit(
                context,
                &entry.meta,
                AuditEventKind::RpcCall,
                success,
                error_code,
                elapsed,
            );
        }

        info!(
            "rpc dispatch done: method_id={} method_name={} success={} error_code={:?} latency_ms={}",
            method_id,
            method_name,
            success,
            error_code,
            elapsed.as_millis()
        );

        result
    }

    /// Reports whether a registered gateway handler explicitly supports the
    /// cooperative async dispatch contract.
    pub fn supports_async_dispatch(&self, method_id: i32) -> bool {
        self.methods
            .get(&method_id)
            .is_some_and(|entry| entry.handler.supports_async_dispatch())
    }

    /// Dispatches a request through an opt-in asynchronous gateway handler.
    /// Dispatches an async handler with the cancellation token supplied by the transport.
    pub async fn handle_request_async(
        &self,
        context: &RpcContext,
        method_id: i32,
        params: &[u8],
        cancellation: RpcCancellationToken,
    ) -> ProtocolResult<Vec<u8>> {
        let start = Instant::now();
        let entry = self
            .methods
            .get(&method_id)
            .ok_or(ProtocolError::InvalidConstructorId(method_id))?;
        if !entry.handler.supports_async_dispatch() {
            return Err(ProtocolError::InternalError(
                "asynchronous dispatch requested for a synchronous gateway handler".to_string(),
            ));
        }

        let method_name = entry.meta.name.as_str();
        let span = rpc_dispatch_span(
            method_name,
            method_id,
            rpc_auth_state(context),
            rpc_app_scope(context),
        );
        let _guard = span.enter();
        if let Some(metrics) = self.system_metrics.read().clone() {
            metrics.rpc_request_started(method_name, method_id);
        }

        if let Some(user_id) = context.user_id() {
            if let RateLimitResult::Limited { retry_after } =
                self.rate_limiter.check(user_id, method_id)
            {
                let elapsed = start.elapsed();
                span.record("error.type", "rate_limited");
                self.emit_audit(
                    context,
                    &entry.meta,
                    AuditEventKind::RateLimited,
                    false,
                    Some(429),
                    elapsed,
                );
                if let Some(metrics) = self.system_metrics.read().clone() {
                    metrics.rpc_request_finished(
                        method_name,
                        method_id,
                        "rate_limited",
                        "rate_limited",
                        duration_to_micros(elapsed),
                        params.len() as u64,
                        0,
                    );
                }
                return Err(ProtocolError::RpcError {
                    code: 429,
                    message: format!("FLOOD_WAIT_{}", retry_after.as_secs()),
                });
            }
        }

        if entry.meta.requires_auth && context.user_id().is_none() {
            let elapsed = start.elapsed();
            span.record("error.type", "auth_failed");
            self.emit_audit(
                context,
                &entry.meta,
                AuditEventKind::AuthDenied,
                false,
                Some(401),
                elapsed,
            );
            if let Some(metrics) = self.system_metrics.read().clone() {
                metrics.record_rpc_auth_failure(method_name, method_id, "authentication_required");
                metrics.rpc_request_finished(
                    method_name,
                    method_id,
                    "auth_failed",
                    "auth_failed",
                    duration_to_micros(elapsed),
                    params.len() as u64,
                    0,
                );
            }
            return Err(ProtocolError::AuthenticationFailed(
                "authentication required".to_string(),
            ));
        }

        let result = entry
            .handler
            .handle_async(context, params, cancellation)
            .await;
        let elapsed = start.elapsed();
        let (success, error_code) = match &result {
            Ok(_) => (true, None),
            Err(error) => (false, Some(error.error_code())),
        };
        let error_class = result
            .as_ref()
            .err()
            .map(classify_protocol_error)
            .unwrap_or("none");
        span.record("error.type", error_class);
        if let Some(metrics) = self.system_metrics.read().clone() {
            let (status, response_bytes) = match &result {
                Ok(response) => ("ok", response.len() as u64),
                Err(error) => {
                    if error_class == "decode_error" {
                        metrics.record_rpc_decode_error(method_name, method_id, error_class);
                    }
                    if error_class == "auth_failed" {
                        metrics.record_rpc_auth_failure(method_name, method_id, error_class);
                    }
                    if matches!(error, ProtocolError::RpcError { code: 501, .. }) {
                        metrics.record_rpc_unimplemented(method_name, method_id);
                    }
                    ("error", 0)
                }
            };
            metrics.rpc_request_finished(
                method_name,
                method_id,
                status,
                error_class,
                duration_to_micros(elapsed),
                params.len() as u64,
                response_bytes,
            );
        }
        if entry.meta.mutating || !success {
            self.emit_audit(
                context,
                &entry.meta,
                AuditEventKind::RpcCall,
                success,
                error_code,
                elapsed,
            );
        }
        result
    }

    /// 获取所有注册的方法 ID
    pub fn method_ids(&self) -> Vec<i32> {
        self.methods.keys().copied().collect()
    }

    /// 获取方法元数据
    pub fn get_meta(&self, method_id: i32) -> Option<&MethodMeta> {
        self.methods.get(&method_id).map(|e| &e.meta)
    }

    /// 注册计数
    pub fn len(&self) -> usize {
        self.methods.len()
    }

    /// Returns whether any handlers have been registered.
    pub fn is_empty(&self) -> bool {
        self.methods.is_empty()
    }

    /// 提取所有 handler（用于注入到 im-protocol RpcServer）
    /// 注意：调用后 MethodRegistry 中的 handler 被消耗
    pub fn take_handlers(&mut self) -> Vec<Box<dyn RpcHandler>> {
        let mut handlers = Vec::new();
        let keys: Vec<i32> = self.methods.keys().copied().collect();
        for key in keys {
            if let Some(entry) = self.methods.remove(&key) {
                handlers.push(entry.handler);
            }
        }
        handlers
    }

    fn emit_audit(
        &self,
        context: &RpcContext,
        meta: &MethodMeta,
        kind: AuditEventKind,
        success: bool,
        error_code: Option<i32>,
        elapsed: Duration,
    ) {
        let event = AuditEvent {
            timestamp: Utc::now(),
            user_id: context.user_id(),
            device_id: context.device_id(),
            method_id: meta.method_id,
            method_name: meta.name.clone(),
            kind,
            peer_id: None, // 业务 handler 可在返回数据中附加
            success,
            error_code,
            latency_ms: Some(elapsed.as_millis() as u64),
            details: None,
        };
        self.audit_logger.emit(&event);
    }
}

fn duration_to_micros(duration: Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

fn classify_protocol_error(error: &ProtocolError) -> &'static str {
    match error {
        ProtocolError::DecodingError(_) => "decode_error",
        ProtocolError::AuthenticationFailed(_) | ProtocolError::SessionExpired => "auth_failed",
        ProtocolError::RpcTimeout => "timeout",
        ProtocolError::InvalidConstructorId(_) => "unknown_method",
        ProtocolError::InternalError(_) => "internal_error",
        ProtocolError::RpcError { code: 429, .. } => "rate_limited",
        ProtocolError::RpcError { .. } => "rpc_error",
        _ => "rpc_error",
    }
}

fn rpc_dispatch_span(
    method_name: &str,
    method_id: i32,
    auth_state: &'static str,
    app_scope: &'static str,
) -> tracing::Span {
    info_span!(
        "rpc dispatch",
        otel.name = %format_args!("rpc {}", method_name.trim()),
        rpc.method = %method_name,
        rpc.method_id = method_id,
        auth.state = auth_state,
        app.scope = app_scope,
        error.type = tracing::field::Empty,
    )
}

fn rpc_auth_state(context: &RpcContext) -> &'static str {
    if context.is_authenticated() {
        "authenticated"
    } else {
        "anonymous"
    }
}

fn rpc_app_scope(context: &RpcContext) -> &'static str {
    if context.app_id().is_some() {
        "app_scoped"
    } else {
        "default"
    }
}
