//! Current basic-group query on the negotiated, authenticated Wire2 link.

use super::auth_scope::auth_session_scope_from_context;
use crate::envelope::rpc::PgPool;
use crate::groups::{project_current_group, read_group, GroupStorageError};
use im_protocol::{
    protocol::{ApiMethodId, MessagesGetFullChatRequest},
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;
use std::time::Duration;

/// Builds the asynchronous current group query using the serving PostgreSQL pool.
pub fn get_full_chat_handler(pool: PgPool) -> Box<dyn RpcHandler> {
    Box::new(GetFullChat(pool))
}

/// Keeps transport validation and database work outside the storage-only group module.
struct GetFullChat(PgPool);
impl RpcHandler for GetFullChat {
    /// Refuses synchronous dispatch so repository work stays outside the connection executor.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "group query requires asynchronous dispatch".into(),
        ))
    }
    /// Selects the existing group details method without changing its wire identifier.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetfullchat as i32
    }
    /// Uses the same bounded repository deadline as stable group creation.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
    /// Enables the host's deadline-aware asynchronous dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }
    /// Returns one current authorized snapshot after validating the negotiated connection.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            if !context.message_envelope_v2() {
                return Err(rpc_error(501, "GROUP_VIEW_V2_NOT_NEGOTIATED"));
            }
            let scope = auth_session_scope_from_context(context)?;
            scope
                .validate()
                .map_err(|_| rpc_error(401, "AUTH_SESSION_SCOPE_INVALID"))?;
            if scope.tenant_id.is_nil() {
                return Err(rpc_error(401, "AUTH_SESSION_SCOPE_INVALID"));
            }
            if !context.envelope_sync_gate_open() {
                return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
            }
            let request = MessagesGetFullChatRequest::decode(params)
                .map_err(|_| rpc_error(400, "GROUP_VIEW_INVALID"))?;
            if request.chat_id <= 0 {
                return Err(rpc_error(400, "GROUP_ID_INVALID"));
            }
            check_cancelled(&cancellation)?;
            let pool = self.0.clone();
            tokio::task::spawn_blocking(move || {
                check_cancelled(&cancellation)?;
                let mut conn = pool
                    .get()
                    .map_err(|_| rpc_error(503, "GROUP_VIEW_UNAVAILABLE"))?;
                check_cancelled(&cancellation)?;
                if !crate::envelope::sync::has_sync_baseline(&mut conn, &scope)
                    .map_err(|_| rpc_error(503, "GROUP_VIEW_UNAVAILABLE"))?
                {
                    return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
                }
                let group =
                    read_group(&mut conn, &scope, request.chat_id).map_err(repository_error)?;
                drop(conn);
                check_cancelled(&cancellation)?;
                tracing::debug!(
                    app_id = scope.app_id,
                    member_count = group.members.len(),
                    "current group query completed"
                );
                let response = project_current_group(&group, scope.app_id, scope.user_id)
                    .ok_or_else(|| rpc_error(503, "GROUP_VIEW_UNAVAILABLE"))?;
                Ok(response.encode_to_vec())
            })
            .await
            .map_err(|_| rpc_error(503, "GROUP_VIEW_UNAVAILABLE"))?
        })
    }
}

/// Stops canceled reads before taking or using a pooled database connection.
fn check_cancelled(cancellation: &RpcCancellationToken) -> ProtocolResult<()> {
    if cancellation.is_cancelled() {
        Err(rpc_error(408, "RPC_CANCELLED"))
    } else {
        Ok(())
    }
}

/// Preserves the same public result for unavailable groups and memberships and hides SQL diagnostics.
fn repository_error(error: GroupStorageError) -> ProtocolError {
    match error {
        GroupStorageError::Validation(reason) if reason == "GROUP_NOT_AVAILABLE" => {
            rpc_error(404, &reason)
        }
        GroupStorageError::Validation(_) => rpc_error(401, "AUTH_SESSION_SCOPE_INVALID"),
        GroupStorageError::Database(_) => rpc_error(503, "GROUP_VIEW_UNAVAILABLE"),
    }
}

/// Bounds the public query error surface to controlled codes and reason strings.
fn rpc_error(code: i32, message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use crate::groups::view::admin_rights;
    use im_protocol::protocol::chat_admin_rights;

    /// Locks every published permission field to its protocol bit, including the two reserved gaps.
    #[test]
    fn should_project_each_admin_permission_independently_and_ignore_reserved_bits() {
        // given
        let bits = [0, 1, 2, 3, 4, 5, 7, 9, 10, 11, 12, 13, 14, 15, 16, 17];
        for selected in 0..bits.len() + 3 {
            let mask = if selected < bits.len() {
                1_i64 << bits[selected]
            } else if selected == bits.len() {
                0
            } else if selected == bits.len() + 1 {
                1 << 6
            } else {
                1 << 8
            };
            // when
            let Some(chat_admin_rights::Kind::ChatAdminRights(rights)) = admin_rights(mask).kind
            else {
                panic!("permission constructor required");
            };
            // then
            let actual = [
                rights.change_info,
                rights.post_messages,
                rights.edit_messages,
                rights.delete_messages,
                rights.ban_users,
                rights.invite_users,
                rights.pin_messages,
                rights.add_admins,
                rights.anonymous,
                rights.manage_call,
                rights.other,
                rights.manage_topics,
                rights.post_stories,
                rights.edit_stories,
                rights.delete_stories,
                rights.manage_direct_messages,
            ];
            for (index, field) in actual.into_iter().enumerate() {
                assert_eq!(
                    field,
                    Some(index == selected),
                    "input mask {mask}, field {index}"
                );
            }
        }
    }
}
