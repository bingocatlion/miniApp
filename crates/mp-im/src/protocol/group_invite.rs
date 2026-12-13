//! Stable direct invitations over the authenticated Wire2 basic-group interface.

use super::{
    auth_scope::AuthSessionScope,
    group_write::{
        group_operation_id, group_write_scope, rpc_error, scoped_group_user, GroupWriter,
    },
};
use crate::{
    envelope::rpc::PgPool,
    groups::{invite_group_member_once, GroupStateUpdate, GroupStorageError},
    updates::types::UpdatesStorageError,
};
use im_protocol::{
    protocol::{
        ApiMethodId, ConversationKind, ConversationRef, MessagesAddChatUserRequest,
        MessagesAddChatUserResponse,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;
use std::time::Duration;
use uuid::Uuid;

/// Builds the serving invitation method with the group's commit and account-state publisher.
pub fn invite_chat_user_handler(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(InviteChatUser(GroupWriter::new(pool, check_quota, publish)))
}

struct InviteChatUser(GroupWriter);

impl RpcHandler for InviteChatUser {
    /// Keeps the database work off the connection executor.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "group invitation requires asynchronous dispatch".into(),
        ))
    }

    /// Enables the asynchronous dispatcher and its cancellation token.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Reuses the existing basic-group invitation method without changing its identifier.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesAddchatuser as i32
    }

    /// Uses the same deadline as stable group creation.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }

    /// Validates negotiated identity and input before starting the stable invitation transaction.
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
                    "GROUP_INVITE_UNAVAILABLE",
                    repository_error,
                    move |tx, scope| {
                        let receipt = invite_group_member_once(
                            tx,
                            scope,
                            request.operation,
                            request.group,
                            request.target,
                        )?;
                        let response = MessagesAddChatUserResponse {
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

struct PreparedInvite {
    scope: AuthSessionScope,
    operation: Uuid,
    group: i64,
    target: i64,
}

/// Admits only scoped direct invitations with an explicit, non-nil operation UUID.
fn prepare(context: &RpcContext, params: &[u8]) -> ProtocolResult<PreparedInvite> {
    let scope = group_write_scope(context, "GROUP_INVITE_V2_NOT_NEGOTIATED")?;
    let request = MessagesAddChatUserRequest::decode(params)
        .map_err(|_| rpc_error(400, "GROUP_INVITE_INVALID"))?;
    if request.chat_id <= 0 || request.fwd_limit != 0 {
        return Err(rpc_error(400, "GROUP_INVITE_INVALID"));
    }
    let operation = group_operation_id(
        request.operation_id.as_deref(),
        "GROUP_MEMBER_OPERATION_INVALID",
    )?;
    let target = request
        .user_id
        .and_then(|user| scoped_group_user(user, &scope, false))
        .ok_or_else(|| rpc_error(400, "GROUP_INVITE_INVALID"))?;
    Ok(PreparedInvite {
        scope,
        operation,
        group: request.chat_id,
        target,
    })
}

/// Keeps repository failures and request data out of public replies.
fn repository_error(error: GroupStorageError) -> ProtocolError {
    if let GroupStorageError::Validation(reason) = error {
        match reason.as_str() {
            "RPC_CANCELLED" => return rpc_error(408, &reason),
            "GROUP_NOT_AVAILABLE" | "GROUP_MEMBER_NOT_AVAILABLE" => return rpc_error(404, &reason),
            "GROUP_INVITE_FORBIDDEN" => return rpc_error(403, &reason),
            "GROUP_CAPACITY_REACHED" | "GROUP_MEMBER_REQUEST_CONFLICT" => {
                return rpc_error(409, &reason)
            }
            "GROUP_INVITE_INVALID" | "GROUP_MEMBER_OPERATION_INVALID" => {
                return rpc_error(400, &reason)
            }
            _ => {}
        }
    }
    rpc_error(503, "GROUP_INVITE_UNAVAILABLE")
}
