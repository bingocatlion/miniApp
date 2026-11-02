//! Validation boundary for the `initConnection` nested query.
//!
//! The public route accepts only the authenticated, read-only nested policy
//! declared below; all other nested methods remain fail-closed.

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, ApiRequest, InitConnectionRequest, InitConnectionResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use prost::Message;
use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;
use uuid::Uuid;

use crate::messaging::gateway::method_registry::MethodRegistry;
use crate::repository::{
    DeviceProfileEntity, DeviceProfileRepository, DeviceProfileScope, NewDeviceProfileEntity,
};

pub const MAX_NESTED_QUERY_BYTES: usize = 64 * 1024;
pub const MAX_NESTED_DEPTH: u8 = 1;
pub const NESTED_QUERY_DEADLINE: Duration = Duration::from_secs(5);

/// Returns the production allowlist for authenticated, read-only nested queries.
pub fn production_nested_method_policies() -> Vec<NestedMethodPolicy> {
    vec![NestedMethodPolicy {
        method_id: ApiMethodId::ApiMessagesGetdhconfig as i32,
        mutating: false,
    }]
}

/// Registered by the protocol server for live InitConnection RPC handling.
pub struct InitConnectionHandler {
    registry: Arc<RwLock<Weak<MethodRegistry>>>,
    #[cfg(test)]
    _registry_guard: Option<Arc<MethodRegistry>>,
    repository: Arc<dyn DeviceProfileRepository>,
    policies: Vec<NestedMethodPolicy>,
    platform: String,
    capabilities: Vec<String>,
    deadline: Duration,
}

impl InitConnectionHandler {
    pub fn new(
        registry: Arc<MethodRegistry>,
        repository: Arc<dyn DeviceProfileRepository>,
        policies: Vec<NestedMethodPolicy>,
        platform: impl Into<String>,
        capabilities: Vec<String>,
    ) -> Self {
        Self {
            registry: Arc::new(RwLock::new(Arc::downgrade(&registry))),
            #[cfg(test)]
            _registry_guard: Some(registry),
            repository,
            policies,
            platform: platform.into(),
            capabilities,
            deadline: NESTED_QUERY_DEADLINE,
        }
    }

    /// Construct a handler before the final registry `Arc` exists.
    pub fn new_deferred(
        repository: Arc<dyn DeviceProfileRepository>,
        policies: Vec<NestedMethodPolicy>,
        platform: impl Into<String>,
        capabilities: Vec<String>,
    ) -> (Self, Arc<RwLock<Weak<MethodRegistry>>>) {
        let binding = Arc::new(RwLock::new(Weak::new()));
        let handler = Self {
            registry: Arc::clone(&binding),
            #[cfg(test)]
            _registry_guard: None,
            repository,
            policies,
            platform: platform.into(),
            capabilities,
            deadline: NESTED_QUERY_DEADLINE,
        };
        (handler, binding)
    }

    /// Bind the registry after the handler has been registered in it.
    pub fn bind_registry(
        binding: &Arc<RwLock<Weak<MethodRegistry>>>,
        registry: &Arc<MethodRegistry>,
    ) {
        *binding
            .write()
            .expect("initConnection registry binding lock") = Arc::downgrade(registry);
    }

    #[cfg(test)]
    fn with_deadline(
        registry: Arc<MethodRegistry>,
        repository: Arc<dyn DeviceProfileRepository>,
        policies: Vec<NestedMethodPolicy>,
        platform: impl Into<String>,
        capabilities: Vec<String>,
        deadline: Duration,
    ) -> Self {
        Self {
            registry: Arc::new(RwLock::new(Arc::downgrade(&registry))),
            #[cfg(test)]
            _registry_guard: Some(registry),
            repository,
            policies,
            platform: platform.into(),
            capabilities,
            deadline,
        }
    }
}

impl RpcHandler for InitConnectionHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "initConnection requires asynchronous dispatch".to_string(),
        ))
    }

    fn supports_async_dispatch(&self) -> bool {
        true
    }

    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            ensure_init_connection_scope(context)?;
            if self.policies.is_empty() {
                return Err(ProtocolError::RpcError {
                    code: 501,
                    message: "ApiInitconnection not implemented".to_string(),
                });
            }
            if params.len() > MAX_NESTED_QUERY_BYTES {
                return Err(ProtocolError::RpcError {
                    code: 413,
                    message: "INIT_CONNECTION_PAYLOAD_TOO_LARGE".to_string(),
                });
            }
            let request = InitConnectionRequest::decode(params)
                .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
            let registry = self
                .registry
                .read()
                .expect("initConnection registry binding lock")
                .upgrade()
                .ok_or_else(|| {
                    ProtocolError::InternalError("initConnection registry unavailable".to_string())
                })?;
            let nested = dispatch_nested_read_only_query_with_deadline(
                registry,
                context,
                &request.query,
                1,
                &self.policies,
                cancellation.clone(),
                self.deadline,
            )
            .await?;
            let profile = device_profile_from_init_connection(
                context,
                &request,
                &self.platform,
                self.capabilities.clone(),
            )?;
            persist_device_profile(Arc::clone(&self.repository), profile, cancellation).await?;
            Ok(InitConnectionResponse { result: nested }.encode_to_vec())
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiInitconnection as i32
    }

    fn timeout(&self) -> Duration {
        self.deadline
    }
}

/// Require the server-issued authorization scope before the fail-closed policy gate.
fn ensure_init_connection_scope(context: &RpcContext) -> ProtocolResult<()> {
    let tenant_id = context
        .tenant_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant scope required".into()))?;
    if tenant_id.parse::<Uuid>().is_err()
        || context.auth_session_id().is_none()
        || context.app_id().is_none_or(|value| value <= 0)
        || context.user_id().is_none_or(|value| value <= 0)
        || context.device_id() <= 0
    {
        return Err(ProtocolError::AuthenticationFailed(
            "complete authorization scope required".into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NestedMethodPolicy {
    pub method_id: i32,
    pub mutating: bool,
}

/// Build the bounded metadata record from server-issued scope and client
/// display fields. `platform` and `capabilities` are supplied by trusted
/// server-side adapters; proxy, params, query and `api_id` are intentionally
/// ignored.
pub fn device_profile_from_init_connection(
    context: &RpcContext,
    request: &InitConnectionRequest,
    platform: &str,
    capabilities: Vec<String>,
) -> ProtocolResult<NewDeviceProfileEntity> {
    let tenant_id = context
        .tenant_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant scope required".into()))?
        .parse::<Uuid>()
        .map_err(|_| ProtocolError::AuthenticationFailed("tenant scope invalid".into()))?;
    if context.auth_session_id().is_none()
        || context.app_id().is_none_or(|value| value <= 0)
        || context.user_id().is_none_or(|value| value <= 0)
        || context.device_id() <= 0
    {
        return Err(ProtocolError::AuthenticationFailed(
            "complete authorization scope required".into(),
        ));
    }

    let locale = non_empty_or_fallback(&request.lang_code, &request.system_lang_code);
    let profile = NewDeviceProfileEntity {
        scope: DeviceProfileScope {
            tenant_id,
            app_id: context.app_id().expect("validated app scope"),
            user_id: context.user_id().expect("validated user scope"),
            device_id: context.device_id(),
        },
        platform: platform.trim().to_string(),
        device_model: request.device_model.trim().to_string(),
        system_version: request.system_version.trim().to_string(),
        app_version: request.app_version.trim().to_string(),
        locale,
        capabilities,
    };
    profile
        .validate()
        .map_err(|message| ProtocolError::RpcError { code: 400, message })?;
    Ok(profile)
}

/// Persist validated metadata only after the parent cancellation token is clear.
/// The repository call itself must provide the backend's atomic upsert contract.
pub async fn persist_device_profile(
    repository: Arc<dyn DeviceProfileRepository>,
    profile: NewDeviceProfileEntity,
    cancellation: RpcCancellationToken,
) -> ProtocolResult<DeviceProfileEntity> {
    if cancellation.is_cancelled() {
        return Err(ProtocolError::RpcError {
            code: 408,
            message: "RPC_CANCELLED".to_string(),
        });
    }

    repository
        .upsert(profile)
        .await
        .map_err(|error| ProtocolError::InternalError(error.to_string()))
}

fn non_empty_or_fallback(primary: &str, fallback: &str) -> String {
    let primary = primary.trim();
    if primary.is_empty() {
        fallback.trim().to_string()
    } else {
        primary.to_string()
    }
}

/// Decode and validate a nested read-only query before any dispatch or side effect.
pub fn decode_nested_read_only_query(
    query: &[u8],
    depth: u8,
    policies: &[NestedMethodPolicy],
) -> ProtocolResult<ApiRequest> {
    if query.len() > MAX_NESTED_QUERY_BYTES {
        return Err(ProtocolError::RpcError {
            code: 413,
            message: "INIT_CONNECTION_QUERY_TOO_LARGE".to_string(),
        });
    }
    if depth != MAX_NESTED_DEPTH {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "INIT_CONNECTION_NESTED_DEPTH_INVALID".to_string(),
        });
    }

    let request = ApiRequest::decode(query)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.request_id <= 0 || request.method.trim().is_empty() || request.method_id == 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "INIT_CONNECTION_NESTED_REQUEST_INVALID".to_string(),
        });
    }
    if request.method_id == ApiMethodId::ApiInitconnection as i32 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "INIT_CONNECTION_NESTED_RECURSION".to_string(),
        });
    }

    let policy = policies
        .iter()
        .find(|policy| policy.method_id == request.method_id)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 403,
            message: "INIT_CONNECTION_NESTED_METHOD_NOT_ALLOWED".to_string(),
        })?;
    if policy.mutating {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "INIT_CONNECTION_NESTED_WRITE_NOT_ALLOWED".to_string(),
        });
    }

    Ok(request)
}

/// Dispatch a validated nested query through the existing async gateway path.
///
/// The parent context is passed by reference unchanged: nested client fields
/// cannot replace the server-issued tenant/app/user/device scope or request ID.
/// This helper is intentionally not wired to the public bootstrap route until
/// DeviceProfile persistence and the remaining InitConnection acceptance gates
/// are complete.
pub async fn dispatch_nested_read_only_query(
    registry: Arc<MethodRegistry>,
    context: &RpcContext,
    query: &[u8],
    depth: u8,
    policies: &[NestedMethodPolicy],
    cancellation: RpcCancellationToken,
) -> ProtocolResult<Vec<u8>> {
    dispatch_nested_read_only_query_with_deadline(
        registry,
        context,
        query,
        depth,
        policies,
        cancellation,
        NESTED_QUERY_DEADLINE,
    )
    .await
}

/// Testable deadline variant used to prove cancellation without waiting five seconds.
pub async fn dispatch_nested_read_only_query_with_deadline(
    registry: Arc<MethodRegistry>,
    context: &RpcContext,
    query: &[u8],
    depth: u8,
    policies: &[NestedMethodPolicy],
    parent_cancellation: RpcCancellationToken,
    deadline: Duration,
) -> ProtocolResult<Vec<u8>> {
    let request = decode_nested_read_only_query(query, depth, policies)?;
    if parent_cancellation.is_cancelled() {
        return Err(ProtocolError::RpcError {
            code: 408,
            message: "RPC_CANCELLED".to_string(),
        });
    }
    if !registry.supports_async_dispatch(request.method_id) {
        return Err(ProtocolError::InternalError(
            "nested method does not support asynchronous dispatch".to_string(),
        ));
    }

    let nested_cancellation = RpcCancellationToken::default();
    let dispatch = registry.handle_request_async(
        context,
        request.method_id,
        &request.params,
        nested_cancellation.clone(),
    );
    tokio::pin!(dispatch);

    tokio::select! {
        result = &mut dispatch => result,
        _ = parent_cancellation.cancelled() => {
            nested_cancellation.cancel();
            let _ = tokio::time::timeout(Duration::from_millis(100), &mut dispatch).await;
            Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_CANCELLED".to_string(),
            })
        }
        _ = tokio::time::sleep(deadline) => {
            nested_cancellation.cancel();
            let _ = tokio::time::timeout(Duration::from_millis(100), &mut dispatch).await;
            Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_DEADLINE_EXCEEDED".to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::gateway::audit::GatewayAuditLogger;
    use crate::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
    use crate::repository::RepositoryError;
    use chrono::Utc;
    use im_protocol::protocol::{
        messages_dh_config, MessagesGetDhConfigRequest, MessagesGetDhConfigResponse,
    };
    use im_protocol::server::rpc::{RpcHandler, RpcHandlerFuture};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[cfg(feature = "diesel-backend")]
    use crate::repository::DatabaseManager;

    type SeenContext = (i64, Option<String>, Option<i64>, Option<i64>);

    struct ContextEchoHandler {
        id: i32,
        seen: Arc<std::sync::Mutex<Option<SeenContext>>>,
    }

    impl RpcHandler for ContextEchoHandler {
        fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
            panic!("nested dispatcher must use async handler")
        }

        fn supports_async_dispatch(&self) -> bool {
            true
        }

        fn handle_async<'a>(
            &'a self,
            context: &'a RpcContext,
            params: &'a [u8],
            _cancellation: RpcCancellationToken,
        ) -> RpcHandlerFuture<'a> {
            let seen = Arc::clone(&self.seen);
            Box::pin(async move {
                *seen.lock().expect("context capture lock") = Some((
                    context.request_id(),
                    context.tenant_id().map(ToOwned::to_owned),
                    context.app_id(),
                    context.user_id(),
                ));
                Ok(params.to_vec())
            })
        }

        fn method_id(&self) -> i32 {
            self.id
        }

        fn timeout(&self) -> std::time::Duration {
            std::time::Duration::from_secs(5)
        }
    }

    struct CancellationHandler {
        id: i32,
        observed: Arc<AtomicBool>,
    }

    struct RecordingProfileRepository {
        calls: Arc<AtomicBool>,
        error: Option<RepositoryError>,
    }

    #[async_trait::async_trait]
    impl DeviceProfileRepository for RecordingProfileRepository {
        async fn upsert(
            &self,
            profile: NewDeviceProfileEntity,
        ) -> Result<DeviceProfileEntity, RepositoryError> {
            self.calls.store(true, Ordering::SeqCst);
            if let Some(error) = &self.error {
                return Err(RepositoryError::Internal(error.to_string()));
            }
            Ok(DeviceProfileEntity {
                scope: profile.scope,
                platform: profile.platform,
                device_model: profile.device_model,
                system_version: profile.system_version,
                app_version: profile.app_version,
                locale: profile.locale,
                capabilities: profile.capabilities,
                created_at: Utc::now(),
                last_seen_at: Utc::now(),
                version: 1,
            })
        }

        async fn find_exact(
            &self,
            _scope: &DeviceProfileScope,
        ) -> Result<Option<DeviceProfileEntity>, RepositoryError> {
            Ok(None)
        }
    }

    impl RpcHandler for CancellationHandler {
        fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
            panic!("nested deadline must not call synchronous handler")
        }

        fn supports_async_dispatch(&self) -> bool {
            true
        }

        fn handle_async<'a>(
            &'a self,
            _context: &'a RpcContext,
            _params: &'a [u8],
            cancellation: RpcCancellationToken,
        ) -> RpcHandlerFuture<'a> {
            let observed = Arc::clone(&self.observed);
            Box::pin(async move {
                cancellation.cancelled().await;
                observed.store(true, Ordering::SeqCst);
                Err(ProtocolError::RpcError {
                    code: 408,
                    message: "RPC_DEADLINE_EXCEEDED".to_string(),
                })
            })
        }

        fn method_id(&self) -> i32 {
            self.id
        }

        fn timeout(&self) -> std::time::Duration {
            std::time::Duration::from_secs(5)
        }
    }

    fn registry(handler: Box<dyn RpcHandler>) -> Arc<MethodRegistry> {
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        let method_id = handler.method_id();
        registry.register(
            crate::messaging::gateway::method_registry::MethodMeta {
                method_id,
                name: "nested.read".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            handler,
        );
        Arc::new(registry)
    }

    fn context() -> RpcContext {
        context_for_tenant(Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap())
    }

    fn context_for_tenant(tenant_id: Uuid) -> RpcContext {
        RpcContext::builder()
            .connection_id("nested-connection".to_string())
            .session_id(22)
            .device_id(33)
            .user_id(Some(44))
            .app_id(Some(55))
            .auth_session_id(Some("server-session".to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(66)
            .method_id(ApiMethodId::ApiInitconnection as i32)
            .build()
    }

    fn init_request() -> InitConnectionRequest {
        InitConnectionRequest {
            api_id: 9001,
            device_model: "Pixel 9".to_string(),
            system_version: "Android 15".to_string(),
            app_version: "1.2.3".to_string(),
            system_lang_code: "en".to_string(),
            lang_pack: "".to_string(),
            lang_code: "en-US".to_string(),
            proxy: None,
            params: None,
            query: vec![0xde, 0xad, 0xbe, 0xef],
        }
    }

    #[tokio::test]
    async fn empty_nested_policy_fails_closed_before_decoding_payload() {
        let handler = InitConnectionHandler::new(
            registry(Box::new(ContextEchoHandler {
                id: 47,
                seen: Arc::new(std::sync::Mutex::new(None)),
            })),
            Arc::new(RecordingProfileRepository {
                calls: Arc::new(AtomicBool::new(false)),
                error: None,
            }),
            Vec::new(),
            "backend",
            Vec::new(),
        );
        let context = context();
        let result = handler
            .handle_async(&context, b"malformed", RpcCancellationToken::default())
            .await;

        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 501, message })
                if message == "ApiInitconnection not implemented"
        ));
    }

    #[tokio::test]
    async fn production_policy_dispatches_authenticated_dh_config_query_and_persists_profile() {
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        crate::messaging::dh_config_handlers::register_dh_config_handlers(
            &mut registry,
            crate::messaging::tenant_app_scope::test_support::mappings(true),
        );
        let registry = Arc::new(registry);
        let profile_repository = Arc::new(RecordingProfileRepository {
            calls: Arc::new(AtomicBool::new(false)),
            error: None,
        });
        let handler = InitConnectionHandler::new(
            Arc::clone(&registry),
            profile_repository.clone(),
            production_nested_method_policies(),
            "backend",
            Vec::new(),
        );
        let nested = ApiRequest {
            request_id: 7,
            method: "messages.getDhConfig".to_string(),
            method_id: ApiMethodId::ApiMessagesGetdhconfig as i32,
            params: MessagesGetDhConfigRequest {
                version: 0,
                random_length: 8,
            }
            .encode_to_vec(),
            request_time: 0,
            timeout: 5,
            app_id: 0,
            invoke_mode: 0,
            invoke_layer: 0,
            invoke_scope: None,
        };
        let response = handler
            .handle_async(
                &context(),
                &InitConnectionRequest {
                    query: nested.encode_to_vec(),
                    ..init_request()
                }
                .encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await
            .expect("production nested allowlist should dispatch DH config");

        let decoded = InitConnectionResponse::decode(response.as_slice())
            .expect("initConnection response must decode");
        let dh_response = MessagesGetDhConfigResponse::decode(decoded.result.as_slice())
            .expect("nested DH response must decode");
        assert!(matches!(
            dh_response.result.and_then(|value| value.kind),
            Some(messages_dh_config::Kind::MessagesDhConfig(_))
        ));
        assert!(profile_repository.calls.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn init_connection_rejects_missing_authorization_scope_before_policy_dispatch() {
        let handler = InitConnectionHandler::new(
            registry(Box::new(ContextEchoHandler {
                id: 47,
                seen: Arc::new(std::sync::Mutex::new(None)),
            })),
            Arc::new(RecordingProfileRepository {
                calls: Arc::new(AtomicBool::new(false)),
                error: None,
            }),
            vec![policy(47, false)],
            "backend",
            Vec::new(),
        );
        let context = RpcContext::builder()
            .connection_id("missing-init-scope".to_string())
            .session_id(1)
            .device_id(1)
            .request_id(1)
            .method_id(ApiMethodId::ApiInitconnection as i32)
            .build();

        assert!(matches!(
            handler
                .handle_async(
                    &context,
                    &init_request().encode_to_vec(),
                    RpcCancellationToken::default(),
                )
                .await,
            Err(ProtocolError::AuthenticationFailed(_))
        ));
    }

    #[tokio::test]
    async fn deferred_registry_binding_routes_nested_query_through_registry() {
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        registry.register(
            crate::messaging::gateway::method_registry::MethodMeta {
                method_id: 47,
                name: "nested.read".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(ContextEchoHandler {
                id: 47,
                seen: Arc::new(std::sync::Mutex::new(None)),
            }),
        );
        let (handler, binding) = InitConnectionHandler::new_deferred(
            Arc::new(RecordingProfileRepository {
                calls: Arc::new(AtomicBool::new(false)),
                error: None,
            }),
            vec![policy(47, false)],
            "backend",
            Vec::new(),
        );
        registry.register(
            crate::messaging::gateway::method_registry::MethodMeta {
                method_id: ApiMethodId::ApiInitconnection as i32,
                name: "initConnection".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(handler),
        );
        let registry = Arc::new(registry);
        InitConnectionHandler::bind_registry(&binding, &registry);

        let response = registry
            .handle_request_async(
                &context(),
                ApiMethodId::ApiInitconnection as i32,
                &InitConnectionRequest {
                    query: request(47).encode_to_vec(),
                    ..init_request()
                }
                .encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await
            .expect("deferred handler must resolve its bound registry");
        let decoded = InitConnectionResponse::decode(response.as_slice())
            .expect("initConnection response must decode");
        assert_eq!(decoded.result, request(47).params);
    }

    fn policy(method_id: i32, mutating: bool) -> NestedMethodPolicy {
        NestedMethodPolicy {
            method_id,
            mutating,
        }
    }

    fn request(method_id: i32) -> ApiRequest {
        ApiRequest {
            request_id: 7,
            method: "nested.read".to_string(),
            method_id,
            params: vec![],
            request_time: 0,
            timeout: 5,
            app_id: 0,
            invoke_mode: 0,
            invoke_layer: 0,
            invoke_scope: None,
        }
    }

    #[test]
    fn rejects_empty_and_malformed_nested_payloads() {
        let empty = decode_nested_read_only_query(&[], 1, &[policy(41, false)]);
        assert!(matches!(
            empty,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));

        let malformed = decode_nested_read_only_query(&[0xff, 0x00], 1, &[policy(41, false)]);
        assert!(matches!(malformed, Err(ProtocolError::DecodingError(_))));
    }

    #[test]
    fn rejects_payload_over_64_kib() {
        let mut query = request(41).encode_to_vec();
        query.resize(MAX_NESTED_QUERY_BYTES + 1, 0);
        let result = decode_nested_read_only_query(query.as_slice(), 1, &[policy(41, false)]);
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 413, .. })
        ));
    }

    #[test]
    fn rejects_recursion_and_depth_above_one() {
        let query = request(ApiMethodId::ApiInitconnection as i32).encode_to_vec();
        for depth in [0, 2] {
            let result = decode_nested_read_only_query(query.as_slice(), depth, &[]);
            assert!(matches!(
                result,
                Err(ProtocolError::RpcError { code: 400, .. })
            ));
        }
    }

    #[test]
    fn rejects_unallowlisted_and_mutating_methods_but_allows_negative_tl_ids() {
        let cases = [
            (request(42), vec![policy(41, false)], 403),
            (request(41), vec![policy(41, true)], 403),
        ];
        for (nested, policies, code) in cases {
            let result =
                decode_nested_read_only_query(nested.encode_to_vec().as_slice(), 1, &policies);
            assert!(
                matches!(result, Err(ProtocolError::RpcError { code: actual, .. }) if actual == code)
            );
        }

        let nested = request(-41);
        let result = decode_nested_read_only_query(
            nested.encode_to_vec().as_slice(),
            1,
            &[policy(-41, false)],
        );
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn dispatches_nested_response_and_inherits_server_context() {
        let seen = Arc::new(std::sync::Mutex::new(None));
        let registry = registry(Box::new(ContextEchoHandler {
            id: 41,
            seen: Arc::clone(&seen),
        }));
        let nested = ApiRequest {
            request_id: 900,
            method: "nested.read".to_string(),
            method_id: 41,
            params: b"response-bytes".to_vec(),
            ..request(41)
        };
        let response = dispatch_nested_read_only_query(
            registry,
            &context(),
            &nested.encode_to_vec(),
            1,
            &[policy(41, false)],
            RpcCancellationToken::default(),
        )
        .await
        .expect("nested response");
        assert_eq!(response, b"response-bytes");
        assert_eq!(
            *seen.lock().expect("context capture lock"),
            Some((
                66,
                Some("00000000-0000-0000-0000-000000000001".to_string()),
                Some(55),
                Some(44)
            ))
        );
    }

    #[tokio::test]
    async fn cancellation_and_deadline_return_without_late_handler_success() {
        let observed = Arc::new(AtomicBool::new(false));
        let registry = registry(Box::new(CancellationHandler {
            id: 42,
            observed: Arc::clone(&observed),
        }));
        let nested = request(42).encode_to_vec();
        let cancellation = RpcCancellationToken::default();
        let caller_cancellation = cancellation.clone();
        let task = tokio::spawn(async move {
            dispatch_nested_read_only_query_with_deadline(
                registry,
                &context(),
                &nested,
                1,
                &[policy(42, false)],
                caller_cancellation,
                Duration::from_secs(5),
            )
            .await
        });
        tokio::task::yield_now().await;
        cancellation.cancel();
        let result = task.await.expect("nested task");
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 408, message }) if message == "RPC_CANCELLED"
        ));
        assert!(observed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn already_cancelled_parent_does_not_start_nested_handler() {
        let observed = Arc::new(AtomicBool::new(false));
        let registry = registry(Box::new(CancellationHandler {
            id: 44,
            observed: Arc::clone(&observed),
        }));
        let cancellation = RpcCancellationToken::default();
        cancellation.cancel();
        let result = dispatch_nested_read_only_query(
            registry,
            &context(),
            &request(44).encode_to_vec(),
            1,
            &[policy(44, false)],
            cancellation,
        )
        .await;
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 408, message }) if message == "RPC_CANCELLED"
        ));
        assert!(!observed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn deadline_cancels_nested_handler() {
        let observed = Arc::new(AtomicBool::new(false));
        let registry = registry(Box::new(CancellationHandler {
            id: 43,
            observed: Arc::clone(&observed),
        }));
        let result = dispatch_nested_read_only_query_with_deadline(
            registry,
            &context(),
            &request(43).encode_to_vec(),
            1,
            &[policy(43, false)],
            RpcCancellationToken::default(),
            Duration::from_millis(10),
        )
        .await;
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 408, message }) if message == "RPC_DEADLINE_EXCEEDED"
        ));
        assert!(observed.load(Ordering::SeqCst));
    }

    #[test]
    fn metadata_uses_server_scope_and_ignores_client_identity_fields() {
        let mut request = init_request();
        request.api_id = 1;
        request.query = vec![99; 1024];
        let profile = device_profile_from_init_connection(
            &context(),
            &request,
            "android",
            vec!["push".to_string()],
        )
        .expect("server-scoped metadata");
        assert_eq!(
            profile.scope.tenant_id,
            Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap()
        );
        assert_eq!(profile.scope.app_id, 55);
        assert_eq!(profile.scope.user_id, 44);
        assert_eq!(profile.scope.device_id, 33);
        assert_eq!(profile.device_model, "Pixel 9");
        assert_eq!(profile.locale, "en-US");
    }

    #[test]
    fn metadata_rejects_missing_server_scope_and_unbounded_fields() {
        let missing_tenant = RpcContext::builder()
            .connection_id("nested-connection".to_string())
            .session_id(22)
            .device_id(33)
            .user_id(Some(44))
            .app_id(Some(55))
            .auth_session_id(Some("server-session".to_string()))
            .request_id(66)
            .method_id(ApiMethodId::ApiInitconnection as i32)
            .build();
        assert!(matches!(
            device_profile_from_init_connection(
                &missing_tenant,
                &init_request(),
                "android",
                vec![]
            ),
            Err(ProtocolError::AuthenticationFailed(_))
        ));

        let mut request = init_request();
        request.device_model = "x".repeat(257);
        assert!(matches!(
            device_profile_from_init_connection(&context(), &request, "android", vec![]),
            Err(ProtocolError::RpcError { code: 400, .. })
        ));
    }

    #[tokio::test]
    async fn cancelled_parent_does_not_write_device_profile() {
        let calls = Arc::new(AtomicBool::new(false));
        let repository = Arc::new(RecordingProfileRepository {
            calls: Arc::clone(&calls),
            error: None,
        });
        let cancellation = RpcCancellationToken::default();
        cancellation.cancel();

        let result = persist_device_profile(
            repository,
            device_profile_from_init_connection(&context(), &init_request(), "android", vec![])
                .expect("valid profile"),
            cancellation,
        )
        .await;

        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 408, message }) if message == "RPC_CANCELLED"
        ));
        assert!(!calls.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn repository_failure_is_returned_without_success() {
        let calls = Arc::new(AtomicBool::new(false));
        let repository = Arc::new(RecordingProfileRepository {
            calls: Arc::clone(&calls),
            error: Some(RepositoryError::Connection("db unavailable".to_string())),
        });

        let result = persist_device_profile(
            repository,
            device_profile_from_init_connection(&context(), &init_request(), "android", vec![])
                .expect("valid profile"),
            RpcCancellationToken::default(),
        )
        .await;

        assert!(
            matches!(result, Err(ProtocolError::InternalError(message)) if message.contains("db unavailable"))
        );
        assert!(calls.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn typed_handler_wraps_nested_response_after_metadata_persists() {
        let calls = Arc::new(AtomicBool::new(false));
        let handler = InitConnectionHandler::new(
            registry(Box::new(ContextEchoHandler {
                id: 47,
                seen: Arc::new(std::sync::Mutex::new(None)),
            })),
            Arc::new(RecordingProfileRepository {
                calls: Arc::clone(&calls),
                error: None,
            }),
            vec![policy(47, false)],
            "android",
            vec!["push".to_string()],
        );
        let mut init = init_request();
        init.query = ApiRequest {
            method_id: 47,
            params: b"nested-response".to_vec(),
            ..request(47)
        }
        .encode_to_vec();

        let bytes = handler
            .handle_async(
                &context(),
                &init.encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await
            .expect("typed init connection response");
        let response = InitConnectionResponse::decode(bytes.as_slice()).expect("response decode");
        assert_eq!(response.result, b"nested-response");
        assert!(calls.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn typed_handler_does_not_write_profile_when_nested_dispatch_fails() {
        let calls = Arc::new(AtomicBool::new(false));
        let handler = InitConnectionHandler::new(
            registry(Box::new(ContextEchoHandler {
                id: 48,
                seen: Arc::new(std::sync::Mutex::new(None)),
            })),
            Arc::new(RecordingProfileRepository {
                calls: Arc::clone(&calls),
                error: None,
            }),
            vec![policy(47, false)],
            "android",
            vec![],
        );
        let mut init = init_request();
        init.query = request(48).encode_to_vec();

        let result = handler
            .handle_async(
                &context(),
                &init.encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await;

        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 403, message })
                if message == "INIT_CONNECTION_NESTED_METHOD_NOT_ALLOWED"
        ));
        assert!(!calls.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn typed_handler_deadline_does_not_write_device_profile() {
        let calls = Arc::new(AtomicBool::new(false));
        let handler = InitConnectionHandler::with_deadline(
            registry(Box::new(CancellationHandler {
                id: 49,
                observed: Arc::new(AtomicBool::new(false)),
            })),
            Arc::new(RecordingProfileRepository {
                calls: Arc::clone(&calls),
                error: None,
            }),
            vec![policy(49, false)],
            "android",
            vec![],
            Duration::from_millis(10),
        );
        let mut init = init_request();
        init.query = request(49).encode_to_vec();

        let result = handler
            .handle_async(
                &context(),
                &init.encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await;

        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 408, message })
                if message == "RPC_DEADLINE_EXCEEDED"
        ));
        assert!(!calls.load(Ordering::SeqCst));
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn typed_handler_persists_server_scoped_metadata_to_native_postgres() {
        let context = context_for_tenant(Uuid::new_v4());
        // Lib unit tests hide DATABASE_URL at start (AB-H-26): build the pool from the URL test_support kept.
        let url = crate::test_support::database_url(
            "typed_handler_persists_server_scoped_metadata_to_native_postgres",
        );
        let pool = diesel::r2d2::Pool::builder()
            .max_size(2)
            .build(diesel::r2d2::ConnectionManager::<crate::db::DbConnection>::new(url))
            .expect("native PostgreSQL pool");
        let repository = DatabaseManager::with_diesel_pool(pool)
            .device_profile_repository()
            .expect("native PostgreSQL DeviceProfile repository");
        let handler = InitConnectionHandler::new(
            registry(Box::new(ContextEchoHandler {
                id: 51,
                seen: Arc::new(std::sync::Mutex::new(None)),
            })),
            Arc::clone(&repository),
            vec![policy(51, false)],
            "server-ios",
            vec!["calls".to_string()],
        );
        let mut init = init_request();
        init.query = ApiRequest {
            method_id: 51,
            params: b"nested-postgres-response".to_vec(),
            ..request(51)
        }
        .encode_to_vec();

        let response = handler
            .handle_async(
                &context,
                &init.encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await
            .expect("native PostgreSQL InitConnection response");
        let profile = repository
            .find_exact(&DeviceProfileScope {
                tenant_id: context
                    .tenant_id()
                    .expect("server tenant scope")
                    .parse()
                    .expect("tenant UUID"),
                app_id: 55,
                user_id: 44,
                device_id: 33,
            })
            .await
            .expect("native PostgreSQL profile readback")
            .expect("server-scoped profile must persist");

        assert_eq!(
            InitConnectionResponse::decode(response.as_slice())
                .expect("typed InitConnection response")
                .result,
            b"nested-postgres-response"
        );
        assert_eq!(profile.platform, "server-ios");
        assert_eq!(profile.device_model, "Pixel 9");
        assert_eq!(profile.locale, "en-US");
        assert_eq!(profile.capabilities, vec!["calls"]);
        assert_eq!(profile.version, 1);
    }
}
