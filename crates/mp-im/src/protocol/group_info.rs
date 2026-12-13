//! Metadata edits on the authenticated basic-group Wire2 link.

use super::group_write::{group_write_scope, rpc_error, GroupWriter};
use crate::{
    envelope::rpc::PgPool,
    groups::{edit_group_info, GroupInfoEdit, GroupStateUpdate, GroupStorageError},
    updates::{
        computation::push_builder::build_updates_packet, types::UpdatesStorageError,
        write::committed::committed_account_state_message,
    },
};
use im_protocol::{
    protocol::{
        input_peer, ApiMethodId, MessagesEditChatAboutRequest, MessagesEditChatAboutResponse,
        MessagesEditChatTitleRequest, MessagesEditChatTitleResponse,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;
use std::{sync::Arc, time::Duration};

const UNAVAILABLE: &str = "GROUP_INFO_UNAVAILABLE";

/// Registers both existing wire methods with a common quota and post-commit publisher.
pub(super) fn edit_group_info_handlers(
    pool: PgPool,
    check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
    publish: impl Fn(&GroupStateUpdate) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
) -> [Box<dyn RpcHandler>; 2] {
    let writer = Arc::new(GroupWriter::new(pool, check_quota, publish));
    [
        ApiMethodId::ApiMessagesEditchattitle,
        ApiMethodId::ApiMessagesEditchatabout,
    ]
    .map(|method| {
        Box::new(EditGroupInfo {
            method,
            writer: Arc::clone(&writer),
        }) as Box<dyn RpcHandler>
    })
}

struct EditGroupInfo {
    method: ApiMethodId,
    writer: Arc<GroupWriter>,
}

impl RpcHandler for EditGroupInfo {
    /// Keeps the transaction off the connection executor.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "group metadata edit requires asynchronous dispatch".into(),
        ))
    }

    /// Exposes the existing title or description method ID.
    fn method_id(&self) -> i32 {
        self.method as i32
    }

    /// Enables the gateway's cancellable asynchronous dispatch.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Matches the roster mutation deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }

    /// Commits one field and returns the response expected by its wire method.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let scope = group_write_scope(context, "GROUP_INFO_V2_NOT_NEGOTIATED")?;
            let (group, value, is_title) = if self.method == ApiMethodId::ApiMessagesEditchattitle {
                let request = MessagesEditChatTitleRequest::decode(params)
                    .map_err(|_| rpc_error(400, "GROUP_INFO_INVALID"))?;
                (request.chat_id, request.title, true)
            } else {
                let request = MessagesEditChatAboutRequest::decode(params)
                    .map_err(|_| rpc_error(400, "GROUP_INFO_INVALID"))?;
                let Some(input_peer::Kind::InputPeerChat(peer)) =
                    request.peer.and_then(|peer| peer.kind)
                else {
                    return Err(rpc_error(400, "GROUP_INFO_INVALID"));
                };
                if peer.app_id.is_some_and(|app| app != scope.app_id) {
                    return Err(rpc_error(403, "GROUP_INFO_FORBIDDEN"));
                }
                (peer.chat_id, request.about, false)
            };
            self.writer
                .commit(
                    scope,
                    cancellation,
                    UNAVAILABLE,
                    repository_error,
                    move |tx, scope| {
                        let edit = if is_title {
                            GroupInfoEdit::Title(&value)
                        } else {
                            GroupInfoEdit::About(&value)
                        };
                        let updates = edit_group_info(tx, scope, group, edit)?;
                        let response = if is_title {
                            let own = updates
                                .iter()
                                .find(|update| update.user_id == scope.user_id);
                            let packet = build_updates_packet(
                                own.map(|update| {
                                    committed_account_state_message(
                                        scope.app_id,
                                        scope.user_id,
                                        update.entry.clone(),
                                    )
                                    .update
                                })
                                .into_iter()
                                .collect(),
                                chrono::Utc::now().timestamp(),
                                0,
                            );
                            MessagesEditChatTitleResponse {
                                result: Some(packet),
                            }
                            .encode_to_vec()
                        } else {
                            MessagesEditChatAboutResponse { result: true }.encode_to_vec()
                        };
                        Ok((response, updates))
                    },
                )
                .await
        })
    }
}

/// Preserves public authorization errors and bounds internal failures.
fn repository_error(error: GroupStorageError) -> ProtocolError {
    if let GroupStorageError::Validation(reason) = error {
        match reason.as_str() {
            "RPC_CANCELLED" => return rpc_error(408, &reason),
            "GROUP_NOT_AVAILABLE" => return rpc_error(404, &reason),
            "GROUP_INFO_FORBIDDEN" => return rpc_error(403, &reason),
            "GROUP_ID_INVALID" | "GROUP_TITLE_INVALID" | "GROUP_ABOUT_INVALID" => {
                return rpc_error(400, &reason)
            }
            _ => {}
        }
    }
    rpc_error(503, UNAVAILABLE)
}
