//! Conversation pin changes for a negotiated independent gateway.

use std::{sync::Arc, time::Duration};

use im_protocol::{
    protocol::{ApiMethodId, MessagesToggleDialogPinRequest, MessagesToggleDialogPinResponse},
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;

use crate::{
    envelope::{
        dialog_pin::{set_dm_pinned, set_group_pinned},
        EnvelopeStorageError,
    },
    routing::dialog_state::pinned::{resolve_dialog_pin_key, DialogPinKey},
    updates::{
        types::{UpdateMessage, UpdatesStorageError},
        write::committed::committed_account_state_message,
    },
};

use super::{read::dialog_snapshot_scope, rpc_error, PgPool};

/// Resolves a PLAIN dialog pin in the authorization's app and commits it on the serving pool.
pub(super) struct TogglePin<F> {
    pub(super) pool: PgPool,
    pub(super) publish: Arc<F>,
}

impl<F> RpcHandler for TogglePin<F>
where
    F: Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
{
    /// Keeps connection processing independent of PostgreSQL transaction latency.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "dialog pin requires asynchronous dispatch".into(),
        ))
    }

    /// Registers this method with the cancellable async dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Uses the existing dialog pin protocol method.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesToggledialogpin as i32
    }

    /// Retains the hosted pin operation's request deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }

    /// Emits the owner's state only after applying the requested pin and its SEQ together.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let scope = dialog_snapshot_scope(context)?
                .ok_or_else(|| rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"))?;
            let request = MessagesToggleDialogPinRequest::decode(params)
                .map_err(|_| rpc_error(400, "DIALOG_PIN_INVALID"))?;
            let dialog = request
                .peer
                .ok_or_else(|| rpc_error(400, "DIALOG_PIN_INVALID"))?;
            let Some(key @ (DialogPinKey::User(_) | DialogPinKey::Chat(_))) =
                resolve_dialog_pin_key(&dialog, scope.user_id, scope.app_id)?
            else {
                return Err(rpc_error(400, "DIALOG_PIN_UNSUPPORTED"));
            };
            let pinned = request.pinned.unwrap_or(false);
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
                let entry = match key {
                    DialogPinKey::User(peer_id) => Some(
                        set_dm_pinned(&mut conn, &scope, peer_id, pinned)
                            .map_err(pin_error)?
                            .ok_or_else(|| rpc_error(404, "PRIVATE_DIALOG_UNAVAILABLE"))?,
                    ),
                    DialogPinKey::Chat(group_id) => {
                        set_group_pinned(&mut conn, &scope, group_id, pinned).map_err(pin_error)?
                    }
                    _ => unreachable!("only private dialogs and basic groups reach persistence"),
                };
                if let Some(entry) = entry {
                    tracing::debug!(
                        app_id = scope.app_id,
                        pinned,
                        seq = entry.seq,
                        "committed dialog pin"
                    );
                    let update =
                        committed_account_state_message(scope.app_id, scope.user_id, entry);
                    if publish(&update).is_err() {
                        tracing::warn!(
                            app_id = scope.app_id,
                            "committed dialog pin push unavailable"
                        );
                    }
                }
                Ok(MessagesToggleDialogPinResponse { result: true }.encode_to_vec())
            })
            .await
            .map_err(|_| rpc_error(503, "IM_STATE_WRITE_UNAVAILABLE"))?
        })
    }
}

/// Converts storage failures to a public reason without exposing SQL or connection details.
fn pin_error(error: EnvelopeStorageError) -> ProtocolError {
    if let EnvelopeStorageError::Validation(reason) = error {
        match reason.as_str() {
            "SYNC_BASELINE_REQUIRED" => return rpc_error(428, reason),
            "GROUP_HISTORY_NOT_AVAILABLE" => return rpc_error(404, reason),
            _ => {}
        }
    }
    rpc_error(503, "IM_STATE_WRITE_UNAVAILABLE")
}
