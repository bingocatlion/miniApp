//! Shared metadata and application scope rules for IM RPC dispatch.

pub mod update_state;

use im_protocol::{
    rpc_context::RpcContext, wire2::control::error_code, ProtocolError, ProtocolResult,
};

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

/// Enforces the app already assigned to a platform-authenticated connection.
pub fn enforce_platform_app(context: &RpcContext, app_id: i64) -> ProtocolResult<()> {
    if context.tenant_id().is_some() && context.app_id() != Some(app_id) {
        return Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            message: "TENANT_APP_SCOPE_MISMATCH".to_string(),
        });
    }
    Ok(())
}
