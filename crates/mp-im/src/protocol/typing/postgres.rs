//! Authenticated, app-scoped typing requests for the independent IM listener.

use super::{group_typing_update, user_typing_update};
use crate::envelope::rpc::PgPool;
use crate::groups::{group_typing_recipients, GroupStorageError};
use crate::protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope};
use crate::protocol::user_profile::postgres::find_platform_im_profile;
use crate::updates::computation::realtime_push::build_realtime_push_notification;
use crate::updates::types::PushNotification;
use im_protocol::protocol::{
    input_peer, send_message_action, ApiMethodId, MessagesSetTypingRequest,
    MessagesSetTypingResponse,
};
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use std::time::Duration;

/// Resolves private peers and current ordinary group members in the verified application.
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

/// Builds a public RPC rejection without exposing the group's roster or SQL errors.
fn typing_error(code: i32, message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}

/// Resolves an authenticated group typing request without changing durable positions.
async fn group_recipients(
    pool: PgPool,
    scope: AuthSessionScope,
    group_id: i64,
    starting: bool,
    cancellation: RpcCancellationToken,
) -> ProtocolResult<Vec<i64>> {
    tokio::task::spawn_blocking(move || {
        if cancellation.is_cancelled() {
            return Err(typing_error(408, "RPC_CANCELLED"));
        }
        let mut conn = pool
            .get()
            .map_err(|_| typing_error(503, "IM_STATE_READ_UNAVAILABLE"))?;
        group_typing_recipients(&mut conn, &scope, group_id, starting).map_err(
            |error| match error {
                GroupStorageError::Validation(reason) if reason == "GROUP_NOT_AVAILABLE" => {
                    typing_error(404, reason)
                }
                GroupStorageError::Validation(reason) if reason == "GROUP_TYPING_FORBIDDEN" => {
                    typing_error(403, reason)
                }
                GroupStorageError::Validation(reason)
                    if reason == "GROUP_TYPING_ROSTER_TOO_LARGE" =>
                {
                    typing_error(400, reason)
                }
                _ => typing_error(503, "IM_STATE_READ_UNAVAILABLE"),
            },
        )
    })
    .await
    .map_err(|_| typing_error(503, "IM_STATE_READ_UNAVAILABLE"))?
}

impl<F: Fn(Vec<PushNotification>) + Send + Sync> RpcHandler for PostgresTypingHandler<F> {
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
            let action = request
                .action
                .as_ref()
                .filter(|action| action.kind.is_some())
                .ok_or_else(|| typing_error(400, "typing action is required"))?;
            let (recipients, update) = if let Some(input_peer::Kind::InputPeerChat(group)) =
                request.peer.as_ref().and_then(|peer| peer.kind.as_ref())
            {
                if group
                    .app_id
                    .is_some_and(|app| app != 0 && app != scope.app_id)
                {
                    return Err(typing_error(403, "peer application mismatch"));
                }
                let active = match action.kind.as_ref() {
                    Some(send_message_action::Kind::SendMessageTypingAction(_)) => true,
                    Some(send_message_action::Kind::SendMessageCancelAction(_)) => false,
                    _ => return Err(typing_error(400, "GROUP_TYPING_ACTION_UNSUPPORTED")),
                };
                if group.chat_id <= 0 || request.top_msg_id.is_some() {
                    return Err(typing_error(400, "GROUP_TYPING_INVALID"));
                }
                let recipients = group_recipients(
                    self.pool.clone(),
                    scope.clone(),
                    group.chat_id,
                    active,
                    cancellation.clone(),
                )
                .await?;
                (
                    recipients,
                    group_typing_update(scope.app_id, scope.user_id, group.chat_id, action.clone()),
                )
            } else {
                let target = direct_peer(&request, &scope)?;
                if target == scope.user_id {
                    return Ok(MessagesSetTypingResponse { result: true }.encode_to_vec());
                }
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
                (
                    vec![target],
                    user_typing_update(scope.user_id, request.top_msg_id, action.clone()),
                )
            };
            if cancellation.is_cancelled() {
                return Err(typing_error(408, "RPC_CANCELLED"));
            }
            if !recipients.is_empty() {
                tracing::debug!(
                    app_id = scope.app_id,
                    recipients = recipients.len(),
                    "queued realtime typing"
                );
                (self.publish)(
                    recipients
                        .into_iter()
                        .map(|target| {
                            build_realtime_push_notification(
                                scope.app_id,
                                target,
                                0,
                                update.clone(),
                            )
                        })
                        .collect(),
                );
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
