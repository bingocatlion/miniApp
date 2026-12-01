//! Shared metadata and application scope rules for IM RPC dispatch.

pub mod authorization;
pub mod broadcast;
pub mod chat_details;
#[cfg(feature = "websocket")]
pub mod connection_manager;
pub mod cross_platform_consistency;
pub mod dialog_state;
pub mod dialog_unread;
pub mod envelope_read;
pub mod history;
pub mod message_deletion;
pub mod models;
pub mod offline;
pub mod ordering;
pub mod performance;
pub mod permission_integrator;
pub mod rate_limiter;
pub mod read_history;
pub mod router;
pub mod rpc_audit;
pub mod rpc_descriptor;
pub mod rpc_registry;
pub mod secure_search;
pub mod send;
pub mod storage_management;
pub mod tenant_scope;
pub mod topic;
pub mod transport_failure_handling;
pub mod update_state;

#[cfg(test)]
mod cross_platform_consistency_property_tests;
#[cfg(test)]
mod offline_property_tests;
#[cfg(test)]
mod ordering_property_tests;
#[cfg(test)]
mod transport_failure_handling_property_tests;

use im_protocol::{
    protocol::{
        input_channel, input_peer, peer, InputChannel, InputPeer, Peer, PeerChannelCtor,
        PeerChatCtor, PeerUserCtor,
    },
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

/// Resolves each supported wire channel selector to its compatibility ID.
pub fn extract_channel_id(input: &InputChannel) -> Option<i64> {
    match input.kind.as_ref()? {
        input_channel::Kind::InputChannel(channel) => Some(channel.channel_id),
        input_channel::Kind::InputChannelFromMessage(channel) => Some(channel.channel_id),
        input_channel::Kind::InputExtendedChannel(channel) => channel.channel_id.parse().ok(),
        _ => None,
    }
}

/// Requires a nonempty list of positive compatibility message IDs.
pub fn ensure_positive_ids(ids: &[i32]) -> ProtocolResult<()> {
    if ids.is_empty() {
        return Err(ProtocolError::InvalidMessageFormat);
    }
    if ids.iter().any(|id| *id <= 0) {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "message id must be positive".into(),
        });
    }
    Ok(())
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

/// Resolves a legacy message peer and reports whether it identifies a channel.
pub fn resolve_input_peer_with_default(
    input: &InputPeer,
    caller_id: i64,
    default_app_id: Option<i64>,
) -> ProtocolResult<(Peer, bool)> {
    let normalize_optional_app_id = |app_id: Option<i64>| app_id.filter(|value| *value > 0);
    let default_app_id = normalize_optional_app_id(default_app_id);
    if let Some(user) = resolve_user_peer(input, caller_id, default_app_id)? {
        return Ok((
            Peer {
                kind: Some(peer::Kind::PeerUser(user)),
            },
            false,
        ));
    }
    match input.kind.as_ref() {
        Some(input_peer::Kind::InputPeerChat(peer_chat)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                    chat_id: peer_chat.chat_id,
                    app_id: normalize_optional_app_id(peer_chat.app_id).or(default_app_id),
                })),
            },
            false,
        )),
        Some(input_peer::Kind::InputPeerExtendedChat(peer_chat)) => {
            let chat_id =
                peer_chat
                    .chat_id
                    .parse::<i64>()
                    .map_err(|_| ProtocolError::RpcError {
                        code: 400,
                        message: "invalid peer chat id".to_string(),
                    })?;

            Ok((
                Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id,
                        app_id: default_app_id,
                    })),
                },
                false,
            ))
        }
        Some(input_peer::Kind::InputPeerChannel(peer_channel)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: peer_channel.channel_id,
                    app_id: normalize_optional_app_id(peer_channel.app_id).or(default_app_id),
                })),
            },
            true,
        )),
        Some(input_peer::Kind::InputPeerChannelFromMessage(peer_channel)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: peer_channel.channel_id,
                    app_id: default_app_id,
                })),
            },
            true,
        )),
        Some(input_peer::Kind::InputPeerExtendedChannel(peer_channel)) => {
            let channel_id =
                peer_channel
                    .channel_id
                    .parse::<i64>()
                    .map_err(|_| ProtocolError::RpcError {
                        code: 400,
                        message: "invalid peer channel id".to_string(),
                    })?;

            Ok((
                Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id,
                        app_id: default_app_id,
                    })),
                },
                true,
            ))
        }
        _ => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid or missing peer".to_string(),
        }),
    }
}
