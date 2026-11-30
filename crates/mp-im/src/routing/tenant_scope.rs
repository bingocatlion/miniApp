//! Validates tenant and application scope before a synchronous IM handler decodes its payload.

use std::future::Future;

use im_protocol::{rpc_context::RpcContext, ProtocolError, ProtocolResult};
use uuid::Uuid;

/// Requires an authenticated user and an app owned by the context tenant before payload decoding.
pub fn require_tenant_app_scope<F>(
    context: &RpcContext,
    is_mapped: impl FnOnce(Uuid, i64) -> F,
) -> ProtocolResult<i64>
where
    F: Future<Output = ProtocolResult<bool>> + Send,
{
    context
        .user_id()
        .filter(|user_id| *user_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "AUTH_KEY_UNREGISTERED".to_string(),
        })?;
    let app_id = context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "APP_ID_REQUIRED".to_string(),
        })?;
    let tenant_id = context
        .tenant_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
        .parse::<Uuid>()
        .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))?;
    if !block_on_scope_check(is_mapped(tenant_id, app_id))? {
        return Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".to_string(),
        ));
    }
    Ok(app_id)
}

/// Bridges a synchronous RPC handler to its async mapping check without nesting runtimes.
fn block_on_scope_check<F>(future: F) -> ProtocolResult<bool>
where
    F: Future<Output = ProtocolResult<bool>> + Send,
{
    let run = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| ProtocolError::InternalError(error.to_string()))?
            .block_on(future)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|scope| scope.spawn(run).join()).map_err(|_| {
            ProtocolError::InternalError("tenant-app repository bridge panicked".to_string())
        })?
    } else {
        run()
    }
}
