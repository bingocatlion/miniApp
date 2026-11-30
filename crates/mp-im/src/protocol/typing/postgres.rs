//! Authenticated, app-scoped typing requests for the independent IM listener.

use super::user_typing_update;
use crate::envelope::rpc::PgPool;
use crate::protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope};
use crate::protocol::user_profile::postgres::find_platform_im_profile;
use crate::updates::computation::realtime_push::build_realtime_push_notification;
use crate::updates::types::PushNotification;
use im_protocol::protocol::{
    input_peer, ApiMethodId, MessagesSetTypingRequest, MessagesSetTypingResponse,
};
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use std::time::Duration;

/// Resolves private peers through the original host-scoped user projection.
pub struct PostgresTypingHandler<F> {
    pool: PgPool,
    publish: F,
}

impl<F> PostgresTypingHandler<F> {
    /// Uses a bounded, best-effort publication callback supplied by the gateway.
    pub fn new(pool: PgPool, publish: F) -> Self {
        Self { pool, publish }
    }
}

/// Extracts the supported direct peer forms within the current application scope.
fn direct_peer(
    request: &MessagesSetTypingRequest,
    scope: &AuthSessionScope,
) -> ProtocolResult<i64> {
    let target = match request.peer.as_ref().and_then(|peer| peer.kind.as_ref()) {
        Some(input_peer::Kind::InputPeerSelf(_)) => Some(scope.user_id),
        Some(input_peer::Kind::InputPeerUser(peer)) => {
            if peer
                .app_id
                .is_some_and(|app| app != 0 && app != scope.app_id)
            {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "peer application mismatch".into(),
                });
            }
            Some(peer.user_id)
        }
        Some(input_peer::Kind::InputPeerExtendedUser(peer)) => peer.user_id.parse().ok(),
        _ => None,
    };
    target
        .filter(|id| *id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "direct typing peer is required".into(),
        })
}

impl<F: Fn(PushNotification) + Send + Sync> RpcHandler for PostgresTypingHandler<F> {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "messages.setTyping requires asynchronous dispatch".into(),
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
            let scope = auth_session_scope_from_context(context)?;
            let request = MessagesSetTypingRequest::decode(params)
                .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
            let target = direct_peer(&request, &scope)?;
            let action = request
                .action
                .filter(|action| action.kind.is_some())
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "typing action is required".into(),
                })?;
            if target != scope.user_id {
                let visible = find_platform_im_profile(
                    self.pool.clone(),
                    scope.tenant_id,
                    scope.app_id,
                    target,
                )
                .await
                .map_err(|_| ProtocolError::InternalError("typing peer lookup failed".into()))?
                .is_some();
                if !visible {
                    return Err(ProtocolError::RpcError {
                        code: 404,
                        message: "typing peer not found".into(),
                    });
                }
                if cancellation.is_cancelled() {
                    return Err(ProtocolError::RpcError {
                        code: 408,
                        message: "RPC_CANCELLED".into(),
                    });
                }
                let update = user_typing_update(scope.user_id, request.top_msg_id, action);
                (self.publish)(build_realtime_push_notification(
                    scope.app_id,
                    target,
                    0,
                    update,
                ));
            }
            Ok(MessagesSetTypingResponse { result: true }.encode_to_vec())
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSettyping as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
