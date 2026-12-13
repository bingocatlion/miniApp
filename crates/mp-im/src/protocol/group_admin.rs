//! Stable basic-group administrator changes on the authenticated Wire2 gateway.

use super::{
    auth_scope::AuthSessionScope,
    group_write::{
        group_operation_id, group_write_scope, rpc_error, scoped_group_user, GroupWriter,
    },
};
use crate::{
    envelope::rpc::PgPool,
    groups::{set_group_admin_once, GroupStateUpdate, GroupStorageError},
    updates::types::UpdatesStorageError,
};
use im_protocol::{
    protocol::{
        ApiMethodId, ConversationKind, ConversationRef, MessagesEditChatAdminRequest,
        MessagesEditChatAdminResponse,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;
use std::time::Duration;
use uuid::Uuid;

/// Builds the role mutation with the serving quota and post-commit publisher.
pub fn edit_chat_admin_handler(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(EditChatAdmin(GroupWriter::new(pool, check_quota, publish)))
}

struct EditChatAdmin(GroupWriter);

impl RpcHandler for EditChatAdmin {
    /// Keeps the PostgreSQL transaction off the connection executor.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "group role change requires asynchronous dispatch".into(),
        ))
    }

    /// Enables the cancellable asynchronous dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Uses the established basic-group administrator method.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesEditchatadmin as i32
    }

    /// Matches the stable invitation and removal deadlines.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }

    /// Returns the original committed role receipt and publishes only fresh committed state.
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
                    "GROUP_ROLE_UNAVAILABLE",
                    repository_error,
                    move |tx, scope| {
                        let receipt = set_group_admin_once(
                            tx,
                            scope,
                            request.operation,
                            request.group,
                            request.target,
                            request.is_admin,
                        )?;
                        let response = MessagesEditChatAdminResponse {
                            result: true,
                            conversation: Some(ConversationRef {
                                kind: ConversationKind::Chat as i32,
                                id: request.group,
                                ..Default::default()
                            }),
                            replayed: Some(receipt.replayed),
                            changed: Some(receipt.changed),
                            member_revision: Some(receipt.member_revision),
                        };
                        Ok((response.encode_to_vec(), receipt.updates))
                    },
                )
                .await
        })
    }
}

struct PreparedRoleChange {
    scope: AuthSessionScope,
    operation: Uuid,
    group: i64,
    target: i64,
    is_admin: bool,
}

/// Checks the negotiated scope, operation ID and concrete same-app target.
fn prepare(context: &RpcContext, params: &[u8]) -> ProtocolResult<PreparedRoleChange> {
    let scope = group_write_scope(context, "GROUP_ROLE_V2_NOT_NEGOTIATED")?;
    let request = MessagesEditChatAdminRequest::decode(params)
        .map_err(|_| rpc_error(400, "GROUP_ROLE_INVALID"))?;
    if request.chat_id <= 0 {
        return Err(rpc_error(400, "GROUP_ROLE_INVALID"));
    }
    let operation = group_operation_id(
        request.operation_id.as_deref(),
        "GROUP_MEMBER_OPERATION_INVALID",
    )?;
    let target = request
        .user_id
        .and_then(|user| scoped_group_user(user, &scope, false))
        .ok_or_else(|| rpc_error(400, "GROUP_ROLE_INVALID"))?;
    Ok(PreparedRoleChange {
        scope,
        operation,
        group: request.chat_id,
        target,
        is_admin: request.is_admin,
    })
}

/// Maps domain failures to bounded public reasons and suppresses private database diagnostics.
fn repository_error(error: GroupStorageError) -> ProtocolError {
    if let GroupStorageError::Validation(reason) = error {
        match reason.as_str() {
            "RPC_CANCELLED" => return rpc_error(408, &reason),
            "GROUP_NOT_AVAILABLE" | "GROUP_MEMBER_NOT_AVAILABLE" => return rpc_error(404, &reason),
            "GROUP_ROLE_FORBIDDEN" => return rpc_error(403, &reason),
            "GROUP_MEMBER_REQUEST_CONFLICT" => return rpc_error(409, &reason),
            "GROUP_ROLE_INVALID" | "GROUP_MEMBER_OPERATION_INVALID" => {
                return rpc_error(400, &reason)
            }
            _ => {}
        }
    }
    rpc_error(503, "GROUP_ROLE_UNAVAILABLE")
}
