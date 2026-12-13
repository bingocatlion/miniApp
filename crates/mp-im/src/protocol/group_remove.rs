//! Stable member removal and self-leave on the authenticated Wire2 gateway.

use super::{
    auth_scope::AuthSessionScope,
    group_write::{
        group_operation_id, group_write_scope, rpc_error, scoped_group_user, GroupWriter,
    },
};
use crate::{
    envelope::rpc::PgPool,
    groups::{remove_group_member_once, GroupStateUpdate, GroupStorageError},
    updates::types::UpdatesStorageError,
};
use im_protocol::{
    protocol::{
        ApiMethodId, ConversationKind, ConversationRef, MessagesDeleteChatUserRequest,
        MessagesDeleteChatUserResponse,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;
use std::time::Duration;
use uuid::Uuid;

/// Builds the serving removal endpoint using the shared commit and account-state publisher.
pub fn remove_chat_user_handler(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(RemoveChatUser(GroupWriter::new(pool, check_quota, publish)))
}

struct RemoveChatUser(GroupWriter);

impl RpcHandler for RemoveChatUser {
    /// Keeps the serving transaction off the connection executor.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "group removal requires asynchronous dispatch".into(),
        ))
    }

    /// Enables the cancellable asynchronous dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Uses the existing basic-group removal method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesDeletechatuser as i32
    }

    /// Uses the same deadline as stable invitation.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }

    /// Validates the scoped request and returns its original committed result on retry.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let request = prepare(context, params)?;
            self.0
                .commit(
                    request.scope,
                    cancellation,
                    "GROUP_REMOVE_UNAVAILABLE",
                    repository_error,
                    move |tx, scope| {
                        let receipt = remove_group_member_once(
                            tx,
                            scope,
                            request.operation,
                            request.group,
                            request.target,
                        )?;
                        let response = MessagesDeleteChatUserResponse {
                            conversation: Some(ConversationRef {
                                kind: ConversationKind::Chat as i32,
                                id: request.group,
                                ..Default::default()
                            }),
                            replayed: Some(receipt.replayed),
                            changed: Some(receipt.changed),
                            member_revision: Some(receipt.member_revision),
                            ..Default::default()
                        };
                        Ok((response.encode_to_vec(), receipt.updates))
                    },
                )
                .await
        })
    }
}

struct PreparedRemoval {
    scope: AuthSessionScope,
    operation: Uuid,
    group: i64,
    target: i64,
}

/// Checks the synchronized scope, operation ID and supported member selector.
fn prepare(context: &RpcContext, params: &[u8]) -> ProtocolResult<PreparedRemoval> {
    let scope = group_write_scope(context, "GROUP_REMOVE_V2_NOT_NEGOTIATED")?;
    let request = MessagesDeleteChatUserRequest::decode(params)
        .map_err(|_| rpc_error(400, "GROUP_REMOVE_INVALID"))?;
    if request.chat_id <= 0 || request.revoke_history == Some(true) {
        return Err(rpc_error(400, "GROUP_REMOVE_INVALID"));
    }
    let operation = group_operation_id(
        request.operation_id.as_deref(),
        "GROUP_MEMBER_OPERATION_INVALID",
    )?;
    let target = request
        .user_id
        .and_then(|user| scoped_group_user(user, &scope, true))
        .ok_or_else(|| rpc_error(400, "GROUP_REMOVE_INVALID"))?;
    Ok(PreparedRemoval {
        scope,
        operation,
        group: request.chat_id,
        target,
    })
}

/// Maps public removal failures without including database diagnostics.
fn repository_error(error: GroupStorageError) -> ProtocolError {
    if let GroupStorageError::Validation(reason) = error {
        match reason.as_str() {
            "RPC_CANCELLED" => return rpc_error(408, &reason),
            "GROUP_NOT_AVAILABLE" | "GROUP_MEMBER_NOT_AVAILABLE" => return rpc_error(404, &reason),
            "GROUP_REMOVE_FORBIDDEN" => return rpc_error(403, &reason),
            "GROUP_MEMBER_REQUEST_CONFLICT" => return rpc_error(409, &reason),
            "GROUP_REMOVE_INVALID" | "GROUP_MEMBER_OPERATION_INVALID" => {
                return rpc_error(400, &reason)
            }
            _ => {}
        }
    }
    rpc_error(503, "GROUP_REMOVE_UNAVAILABLE")
}
