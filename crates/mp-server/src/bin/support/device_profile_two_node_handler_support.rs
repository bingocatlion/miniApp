use std::sync::Arc;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, ApiRequest, InitConnectionRequest, InitConnectionResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::init_connection_handler::{InitConnectionHandler, NestedMethodPolicy};
use mp_server::repository::{DeviceProfileRepository, DeviceProfileScope};
use prost::Message;

const NESTED_METHOD_ID: i32 = 97_001;

struct NestedEchoHandler;

struct NestedCancellationHandler;

impl RpcHandler for NestedEchoHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "async handler required".to_string(),
        ))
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
        NESTED_METHOD_ID
    }

    fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }
}

impl RpcHandler for NestedCancellationHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "async handler required".to_string(),
        ))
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
        Box::pin(async move {
            cancellation.cancelled().await;
            Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_DEADLINE_EXCEEDED".to_string(),
            })
        })
    }

    fn method_id(&self) -> i32 {
        NESTED_METHOD_ID
    }

    fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }
}

fn context(scope: &DeviceProfileScope) -> RpcContext {
    RpcContext::builder()
        .connection_id("device-profile-two-node".to_string())
        .session_id(22)
        .device_id(scope.device_id)
        .user_id(Some(scope.user_id))
        .app_id(Some(scope.app_id))
        .auth_session_id(Some("server-issued-session".to_string()))
        .tenant_id(Some(scope.tenant_id.to_string()))
        .request_id(66)
        .method_id(ApiMethodId::ApiInitconnection as i32)
        .build()
}

fn handler(
    repository: Arc<dyn DeviceProfileRepository>,
    nested_handler: Box<dyn RpcHandler>,
) -> (Arc<MethodRegistry>, InitConnectionHandler) {
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    registry.register(
        MethodMeta {
            method_id: NESTED_METHOD_ID,
            name: "deviceProfile.twoNodeEcho".to_string(),
            mutating: false,
            requires_auth: false,
            revoke_time_limit: None,
        },
        nested_handler,
    );
    let registry = Arc::new(registry);
    let handler = InitConnectionHandler::new(
        Arc::clone(&registry),
        repository,
        vec![NestedMethodPolicy {
            method_id: NESTED_METHOD_ID,
            mutating: false,
        }],
        "server-ios",
        vec!["calls".to_string(), "push".to_string()],
    );
    (registry, handler)
}

fn init_request(model: &str) -> InitConnectionRequest {
    InitConnectionRequest {
        api_id: 9001,
        device_model: model.to_string(),
        system_version: "18.0".to_string(),
        app_version: "1.2.3".to_string(),
        system_lang_code: "en".to_string(),
        lang_pack: String::new(),
        lang_code: "en-US".to_string(),
        proxy: None,
        params: None,
        query: ApiRequest {
            request_id: 7,
            method: "deviceProfile.twoNodeEcho".to_string(),
            method_id: NESTED_METHOD_ID,
            params: b"handler-nested-response".to_vec(),
            request_time: 0,
            timeout: 5,
            app_id: 0,
            invoke_mode: 0,
            invoke_layer: 0,
            invoke_scope: None,
        }
        .encode_to_vec(),
    }
}

pub async fn invoke_handler(
    repository: Arc<dyn DeviceProfileRepository>,
    scope: &DeviceProfileScope,
    model: &str,
) -> InitConnectionResponse {
    let (_registry_guard, handler) = handler(repository, Box::new(NestedEchoHandler));
    let bytes = handler
        .handle_async(
            &context(scope),
            &init_request(model).encode_to_vec(),
            RpcCancellationToken::default(),
        )
        .await
        .expect("InitConnection handler must persist profile");
    InitConnectionResponse::decode(bytes.as_slice()).expect("typed response")
}

pub async fn invoke_cancelled_handler(
    repository: Arc<dyn DeviceProfileRepository>,
    scope: &DeviceProfileScope,
    model: &str,
) -> ProtocolResult<InitConnectionResponse> {
    let (_registry_guard, handler) = handler(repository, Box::new(NestedEchoHandler));
    let cancellation = RpcCancellationToken::default();
    cancellation.cancel();
    handler
        .handle_async(
            &context(scope),
            &init_request(model).encode_to_vec(),
            cancellation,
        )
        .await
        .and_then(|bytes| {
            InitConnectionResponse::decode(bytes.as_slice())
                .map_err(|error| ProtocolError::DecodingError(error.to_string()))
        })
}

pub async fn invoke_deadline_handler(
    repository: Arc<dyn DeviceProfileRepository>,
    scope: &DeviceProfileScope,
    model: &str,
) -> ProtocolResult<InitConnectionResponse> {
    let (_registry_guard, handler) = handler(repository, Box::new(NestedCancellationHandler));
    handler
        .handle_async(
            &context(scope),
            &init_request(model).encode_to_vec(),
            RpcCancellationToken::default(),
        )
        .await
        .and_then(|bytes| {
            InitConnectionResponse::decode(bytes.as_slice())
                .map_err(|error| ProtocolError::DecodingError(error.to_string()))
        })
}
