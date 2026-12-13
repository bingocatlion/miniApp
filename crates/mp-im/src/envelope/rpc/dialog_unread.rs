//! Manual unread mutations on the independent Wire2 gateway.

use std::{sync::Arc, time::Duration};

use im_protocol::{
    protocol::{
        peer, ApiMethodId, MessagesMarkDialogUnreadRequest, MessagesMarkDialogUnreadResponse,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;

use crate::{
    envelope::{dialog_unread::set_dialog_unread, EnvelopeStorageError},
    routing::{dialog_unread::resolve_dialog_unread_mark_key, enforce_user_peer_app},
    updates::{
        types::{UpdateMessage, UpdatesStorageError},
        write::committed::committed_account_state_message,
    },
};

use super::{read::dialog_snapshot_scope, rpc_error, PgPool};

/// Checks the current dialog and publishes only committed account state.
pub(super) struct MarkUnread<F> {
    pub(super) pool: PgPool,
    pub(super) publish: Arc<F>,
}

impl<F: Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static> RpcHandler
    for MarkUnread<F>
{
    /// Keeps synchronous dispatch away from PostgreSQL.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "dialog unread requires asynchronous dispatch".into(),
        ))
    }

    /// Uses the authenticated gateway's asynchronous dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Retains the upstream method number for manual unread.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesMarkdialogunread as i32
    }

    /// Uses the same deadline as other dialog mutations.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }

    /// Resolves the request in the authenticated app and writes it on the blocking pool.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let scope = dialog_snapshot_scope(context)?
                .ok_or_else(|| rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"))?;
            let request = MessagesMarkDialogUnreadRequest::decode(params)
                .map_err(|_| rpc_error(400, "DIALOG_UNREAD_INVALID"))?;
            if request.parent_peer.is_some() {
                return Err(rpc_error(400, "DIALOG_UNREAD_UNSUPPORTED"));
            }
            let target = request
                .peer
                .as_ref()
                .ok_or_else(|| rpc_error(400, "DIALOG_UNREAD_INVALID"))?;
            let key =
                resolve_dialog_unread_mark_key(target, scope.user_id, scope.app_id, |value| {
                    match value.kind.as_ref() {
                        Some(peer::Kind::PeerUser(user)) => {
                            enforce_user_peer_app(user, scope.app_id)
                        }
                        Some(peer::Kind::PeerChat(chat)) if chat.app_id == Some(scope.app_id) => {
                            Ok(())
                        }
                        Some(peer::Kind::PeerChat(_)) => {
                            Err(rpc_error(403, "PEER_APP_SCOPE_MISMATCH"))
                        }
                        _ => Err(rpc_error(400, "DIALOG_UNREAD_UNSUPPORTED")),
                    }
                })?;
            let unread = request.unread.unwrap_or(true);
            let pool = self.pool.clone();
            let publish = Arc::clone(&self.publish);
            tokio::task::spawn_blocking(move || {
                if cancellation.is_cancelled() {
                    return Err(rpc_error(408, "RPC_CANCELLED"));
                }
                let mut conn = pool
                    .get()
                    .map_err(|_| rpc_error(503, "IM_STATE_WRITE_UNAVAILABLE"))?;
                if cancellation.is_cancelled() {
                    return Err(rpc_error(408, "RPC_CANCELLED"));
                }
                let entry =
                    set_dialog_unread(&mut conn, &scope, key, unread).map_err(unread_error)?;
                if let Some(entry) = entry {
                    tracing::debug!(
                        app_id = scope.app_id,
                        seq = entry.seq,
                        unread,
                        "committed dialog unread mark"
                    );
                    let update =
                        committed_account_state_message(scope.app_id, scope.user_id, entry);
                    if publish(&update).is_err() {
                        tracing::warn!(
                            app_id = scope.app_id,
                            "committed dialog unread push unavailable"
                        );
                    }
                }
                Ok(MessagesMarkDialogUnreadResponse { result: true }.encode_to_vec())
            })
            .await
            .map_err(|_| rpc_error(503, "IM_STATE_WRITE_UNAVAILABLE"))?
        })
    }
}

/// Preserves domain failures without exposing connection or SQL details.
fn unread_error(error: EnvelopeStorageError) -> ProtocolError {
    match error {
        EnvelopeStorageError::Validation(reason) => match reason.as_str() {
            "SYNC_BASELINE_REQUIRED" => rpc_error(428, reason),
            "PRIVATE_DIALOG_UNAVAILABLE" | "GROUP_HISTORY_NOT_AVAILABLE" => rpc_error(404, reason),
            "DIALOG_UNREAD_UNSUPPORTED" => rpc_error(400, reason),
            _ => rpc_error(503, "IM_STATE_WRITE_UNAVAILABLE"),
        },
        _ => rpc_error(503, "IM_STATE_WRITE_UNAVAILABLE"),
    }
}
