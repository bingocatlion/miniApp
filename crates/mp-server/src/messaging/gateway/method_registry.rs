#![allow(dead_code)]

//! 方法注册表与网关路由
//!
//! 实现 `method_id → schema 注册 → 频控/权限/审计 → 业务 handler` 的完整网关层。
//! 设计文档 §14, §17。
//!
//! 网关在 im-protocol RpcServer 之上增加一层业务校验：
//! 1. 从 RpcContext 中提取 user_id / device_id
//! 2. 频控检查（RateLimiter）
//! 3. 业务权限校验（ChatAdminRights / ChannelParticipant 等）
//! 4. 调用 handler
//! 5. 写入审计日志

use std::collections::HashMap;
use std::panic::Location;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use parking_lot::RwLock as ParkingRwLock;
use tracing::{info, info_span};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler};

use crate::monitoring::SystemMetrics;
use crate::observability::tracing::rpc_span_name;

use super::audit::{AuditEvent, AuditEventKind, GatewayAuditLogger};
use super::method_descriptor::{find_method_descriptor, ImplementationStatus, METHOD_DESCRIPTORS};
use super::rate_limiter::{RateLimitResult, RateLimiter};

/// 方法元数据
#[derive(Debug, Clone)]
pub struct MethodMeta {
    pub method_id: i32,
    pub name: String,
    /// 是否为 mutating 方法（写操作需审计）
    pub mutating: bool,
    /// 是否需要认证
    pub requires_auth: bool,
    /// 撤回时限（秒），仅用于 deleteMessages 类方法
    pub revoke_time_limit: Option<u64>,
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
    rate_limiter: Arc<RateLimiter>,
    audit_logger: Arc<GatewayAuditLogger>,
    system_metrics: ParkingRwLock<Option<Arc<SystemMetrics>>>,
}

impl MethodRegistry {
    pub fn new(rate_limiter: Arc<RateLimiter>, audit_logger: Arc<GatewayAuditLogger>) -> Self {
        Self {
            methods: HashMap::new(),
            rate_limiter,
            audit_logger,
            system_metrics: ParkingRwLock::new(None),
        }
    }

    pub fn set_system_metrics(&self, metrics: Arc<SystemMetrics>) {
        *self.system_metrics.write() = Some(metrics);
    }

    /// 注册一个带元数据的 RPC handler
    #[track_caller]
    pub fn register(&mut self, meta: MethodMeta, handler: Box<dyn RpcHandler>) {
        self.register_inner(
            owner_from_registration_source(meta.method_id),
            meta,
            handler,
        );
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
        if let Some(descriptor) = find_method_descriptor(meta.method_id) {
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
        let missing: Vec<&str> = METHOD_DESCRIPTORS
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
        otel.name = %rpc_span_name(method_name),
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

/// 用于包装已存在的 RpcHandler 并自动注入撤回时限检查
pub struct RevokeTimeGuard<H: RpcHandler> {
    inner: H,
    /// 撤回允许窗口（秒）
    time_limit_secs: u64,
}

impl<H: RpcHandler> RevokeTimeGuard<H> {
    pub fn new(inner: H, time_limit_secs: u64) -> Self {
        Self {
            inner,
            time_limit_secs,
        }
    }
}

impl<H: RpcHandler> RpcHandler for RevokeTimeGuard<H> {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        // 撤回时限检查由业务 handler 内部进行
        // 此处仅作为标记/提示 wrapper
        self.inner.handle(context, params)
    }

    fn method_id(&self) -> i32 {
        self.inner.method_id()
    }

    fn timeout(&self) -> Duration {
        self.inner.timeout()
    }
}

#[cfg(test)]
mod tests {
    use super::super::audit::InMemoryAuditSink;
    use super::super::rate_limiter::RateLimitConfig;
    use super::*;
    use crate::monitoring::SystemMetrics;
    use im_protocol::rpc_context::RpcContext;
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
