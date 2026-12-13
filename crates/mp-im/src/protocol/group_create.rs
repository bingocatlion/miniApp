//! Negotiated basic-group creation controller; durable storage stays in the shared groups layer.

use super::auth_scope::AuthSessionScope;
use super::group_write::{
    group_operation_id, group_write_scope, rpc_error, scoped_group_user, GroupWriter,
};
use crate::envelope::rpc::PgPool;
use crate::groups::{create_group_once, GroupStateUpdate, GroupStorageError};
use crate::updates::types::UpdatesStorageError;
use im_protocol::{
    protocol::{
        ApiMethodId, ConversationKind, ConversationRef, MessagesCreateChatRequest,
        MessagesCreateChatResponse,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;
use std::{collections::BTreeSet, time::Duration};
use uuid::Uuid;

/// Builds the group controller with the host's quota check and post-commit state publisher.
pub fn create_chat_handler(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> Box<dyn RpcHandler> {
    Box::new(CreateChat(GroupWriter::new(pool, check_quota, publish)))
}

/// Keeps transport admission independent of the metadata and request-receipt repositories.
struct CreateChat(GroupWriter);

impl RpcHandler for CreateChat {
    /// Rejects synchronous dispatch so blocking storage cannot run on the connection executor.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "group creation requires asynchronous dispatch".into(),
        ))
    }
    /// Allows the host's cancellation and deadline-aware asynchronous dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }
    /// Admits input before storage and publishes inside the worker after the transaction commits.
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
                    "GROUP_CREATE_UNAVAILABLE",
                    repository_error,
                    move |tx, scope| {
                        let receipt = create_group_once(
                            tx,
                            scope,
                            request.operation_id,
                            &request.title,
                            &request.members,
                        )?;
                        tracing::debug!(
                            app_id = scope.app_id,
                            replayed = receipt.replayed,
                            "stable group creation prepared"
                        );
                        let response = MessagesCreateChatResponse {
                            conversation: Some(ConversationRef {
                                kind: ConversationKind::Chat as i32,
                                id: receipt.group.id,
                                ..Default::default()
                            }),
                            replayed: Some(receipt.replayed),
                            ..Default::default()
                        };
                        Ok((response.encode_to_vec(), receipt.updates))
                    },
                )
                .await
        })
    }
    /// Uses the existing upstream method ID while retaining its old compatibility handler.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesCreatechat as i32
    }
    /// Bounds the controller consistently with other mutation repositories.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Owns request data before crossing into the blocking worker; identity remains server-selected.
struct Prepared {
    scope: AuthSessionScope,
    operation_id: Uuid,
    title: String,
    members: Vec<i64>,
}

/// Admits negotiated synchronized requests with an explicit stable UUID and scoped user selectors.
fn prepare(context: &RpcContext, params: &[u8]) -> ProtocolResult<Prepared> {
    let scope = group_write_scope(context, "CHAT_CREATION_ATOMICITY_PENDING")?;
    let request = MessagesCreateChatRequest::decode(params)
        .map_err(|_| rpc_error(400, "GROUP_CREATE_INVALID"))?;
    let operation_id = group_operation_id(
        request.operation_id.as_deref(),
        "GROUP_CREATE_OPERATION_INVALID",
    )?;
    if request.ttl_period.is_some() {
        return Err(rpc_error(501, "GROUP_TTL_NOT_IMPLEMENTED"));
    }
    let mut members = BTreeSet::new();
    for user in request.users {
        let id = scoped_group_user(user, &scope, true)
            .ok_or_else(|| rpc_error(400, "GROUP_MEMBERS_INVALID"))?;
        if id != scope.user_id {
            members.insert(id);
        }
    }
    if members.is_empty() {
        return Err(rpc_error(400, "GROUP_MEMBERS_INVALID"));
    }
    Ok(Prepared {
        scope,
        operation_id,
        title: request.title,
        members: members.into_iter().collect(),
    })
}

/// Keeps SQL diagnostics and untrusted request data out of the public error surface.
fn repository_error(error: GroupStorageError) -> ProtocolError {
    match error {
        GroupStorageError::Validation(reason) if reason == "RPC_CANCELLED" => {
            rpc_error(408, &reason)
        }
        GroupStorageError::Validation(reason) if reason == "GROUP_CREATE_REQUEST_CONFLICT" => {
            rpc_error(409, &reason)
        }
        GroupStorageError::Validation(reason)
            if matches!(
                reason.as_str(),
                "GROUP_NOT_AVAILABLE" | "GROUP_MEMBER_NOT_AVAILABLE"
            ) =>
        {
            rpc_error(404, &reason)
        }
        GroupStorageError::Validation(reason)
            if matches!(
                reason.as_str(),
                "GROUP_TITLE_INVALID" | "GROUP_MEMBERS_INVALID" | "GROUP_CREATE_OPERATION_INVALID"
            ) =>
        {
            rpc_error(400, &reason)
        }
        GroupStorageError::Validation(_) => rpc_error(401, "AUTH_SESSION_SCOPE_INVALID"),
        GroupStorageError::Database(_) => rpc_error(503, "GROUP_CREATE_UNAVAILABLE"),
    }
}
