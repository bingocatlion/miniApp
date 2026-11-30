//! Policy, decoding and cooperative dispatch for the IM connection bootstrap.

use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, ApiRequest, InitConnectionRequest, InitConnectionResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use im_protocol::{ProtocolError, ProtocolResult};
use mp_kernel::im_device_profile::{DeviceProfileScope, NewDeviceProfileEntity};
use prost::Message;
use uuid::Uuid;

#[cfg(test)]
mod tests;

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

/// Decode the outer message only after verifying the server-issued scope and policy.
pub fn decode_init_connection(
    context: &RpcContext,
    params: &[u8],
    policies: &[NestedMethodPolicy],
) -> ProtocolResult<InitConnectionRequest> {
    ensure_init_connection_scope(context)?;
    if policies.is_empty() {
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
    InitConnectionRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))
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

/// Prefer the requested locale, then fall back to the system locale.
fn non_empty_or_fallback(primary: &str, fallback: &str) -> String {
    let primary = primary.trim();
    if primary.is_empty() {
        fallback.trim().to_string()
    } else {
        primary.to_string()
    }
}

/// Host-provided policy for admitting a nested method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NestedMethodPolicy {
    pub method_id: i32,
    pub mutating: bool,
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

/// Host registry that dispatches nested calls without replacing the outer authorization context.
pub trait NestedQueryDispatcher: Sync {
    /// Checks that a method participates in cooperative cancellation.
    fn supports_async_dispatch(&self, method_id: i32) -> bool;

    /// Dispatches through the host's existing async admission and handler path.
    fn dispatch<'a>(
        &'a self,
        context: &'a RpcContext,
        method_id: i32,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a>;
}

impl NestedQueryDispatcher for crate::routing::rpc_registry::MethodRegistry {
    fn supports_async_dispatch(&self, method_id: i32) -> bool {
        self.supports_async_dispatch(method_id)
    }

    fn dispatch<'a>(
        &'a self,
        context: &'a RpcContext,
        method_id: i32,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(self.handle_request_async(context, method_id, params, cancellation))
    }
}

/// Writes bounded device metadata for a successfully dispatched connection bootstrap.
#[async_trait::async_trait]
pub trait InitConnectionProfileWriter: Send + Sync {
    /// Persist the report within the original server-issued scope after checking cancellation.
    async fn write(
        &self,
        context: &RpcContext,
        request: &InitConnectionRequest,
        cancellation: RpcCancellationToken,
    ) -> ProtocolResult<()>;
}

/// Late binding to the owning registry without keeping it alive through its handler.
pub type InitConnectionRegistryBinding<D> = Arc<RwLock<Weak<D>>>;

/// Authenticated connection bootstrap with host-provided dispatch and persistence.
pub struct InitConnectionHandler<D> {
    registry: InitConnectionRegistryBinding<D>,
    writer: Arc<dyn InitConnectionProfileWriter>,
    policies: Vec<NestedMethodPolicy>,
    deadline: Duration,
}

impl<D: NestedQueryDispatcher + Send> InitConnectionHandler<D> {
    /// Construct the handler before the final registry is available.
    pub fn new_deferred(
        writer: Arc<dyn InitConnectionProfileWriter>,
        policies: Vec<NestedMethodPolicy>,
        deadline: Duration,
    ) -> (Self, InitConnectionRegistryBinding<D>) {
        let binding = Arc::new(RwLock::new(Weak::new()));
        (
            Self {
                registry: Arc::clone(&binding),
                writer,
                policies,
                deadline,
            },
            binding,
        )
    }

    /// Bind the registry once it owns the handler.
    pub fn bind_registry(binding: &InitConnectionRegistryBinding<D>, registry: &Arc<D>) {
        *binding
            .write()
            .expect("initConnection registry binding lock") = Arc::downgrade(registry);
    }
}

impl<D: NestedQueryDispatcher + Send> RpcHandler for InitConnectionHandler<D> {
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
            let request = decode_init_connection(context, params, &self.policies)?;
            let registry = self
                .registry
                .read()
                .expect("initConnection registry binding lock")
                .upgrade()
                .ok_or_else(|| {
                    ProtocolError::InternalError("initConnection registry unavailable".to_string())
                })?;
            let nested = dispatch_nested_read_only_query(
                registry.as_ref(),
                context,
                &request.query,
                MAX_NESTED_DEPTH,
                &self.policies,
                cancellation.clone(),
                self.deadline,
            )
            .await?;
            self.writer.write(context, &request, cancellation).await?;
            tracing::debug!(
                request_id = context.request_id(),
                "IM connection bootstrap completed"
            );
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

/// Runs a bounded nested query with the original authenticated context and a child cancellation token.
pub async fn dispatch_nested_read_only_query(
    registry: &impl NestedQueryDispatcher,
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
    let dispatch = registry.dispatch(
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
