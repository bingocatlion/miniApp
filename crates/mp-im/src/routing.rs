//! Shared metadata and application scope rules for IM RPC dispatch.

#[cfg(feature = "websocket")]
pub mod connection_manager;
pub mod dialog_state;
pub mod models;
pub mod offline;
pub mod ordering;
pub mod rate_limiter;
pub mod router;
pub mod rpc_audit;
pub mod rpc_descriptor;
pub mod rpc_registry;
pub mod tenant_scope;
pub mod topic;
pub mod update_state;

#[cfg(test)]
mod offline_property_tests;
#[cfg(test)]
mod ordering_property_tests;

use im_protocol::{
    protocol::{input_peer, InputPeer, PeerUserCtor},
    rpc_context::RpcContext,
    wire2::control::error_code,
    ProtocolError, ProtocolResult,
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

/// Resolves user peer variants, filling their app from the active context when omitted.
pub fn resolve_user_peer(
    input: &InputPeer,
    caller_id: i64,
    default_app_id: Option<i64>,
) -> ProtocolResult<Option<PeerUserCtor>> {
    let (user_id, explicit_app) = match input.kind.as_ref() {
        Some(input_peer::Kind::InputPeerSelf(_)) => (caller_id, None),
        Some(input_peer::Kind::InputPeerUser(peer)) => (peer.user_id, peer.app_id),
        Some(input_peer::Kind::InputPeerUserFromMessage(peer)) => (peer.user_id, None),
        Some(input_peer::Kind::InputPeerExtendedUser(peer)) => {
            let user_id = peer.user_id.parse().map_err(|_| ProtocolError::RpcError {
                code: 400,
                message: "invalid peer user id".into(),
            })?;
            (user_id, None)
        }
        _ => return Ok(None),
    };
    Ok(Some(PeerUserCtor {
        user_id,
        app_id: explicit_app
            .filter(|app_id| *app_id > 0)
            .or(default_app_id.filter(|app_id| *app_id > 0)),
    }))
}

/// Requires a positive peer ID in the host already authenticated by the gateway.
pub fn enforce_user_peer_app(peer: &PeerUserCtor, app_id: i64) -> ProtocolResult<()> {
    if peer.user_id <= 0 || peer.app_id != Some(app_id) {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "PEER_APP_SCOPE_MISMATCH".into(),
        });
    }
    Ok(())
}
