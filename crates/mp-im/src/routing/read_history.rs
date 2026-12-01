//! Legacy read receipts and their host storage boundary.

use im_protocol::protocol::{
    messages_affected_messages, peer, uk_update, MessagesAffectedMessages,
    MessagesAffectedMessagesCtor, MessagesReadHistoryRequest, MessagesReadHistoryResponse,
    UkUpdate, UpdateReadHistoryInboxCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::dialog_state::{read_history_is_already_applied, DialogData};
use super::resolve_input_peer_with_default;
use crate::updates::types::UpdateStateSnapshot;

pub mod channel;
pub mod contents;

/// Distinguishes V2 read receipts from the legacy peer and max message ID.
pub fn selects_canonical_read_receipt(request: &MessagesReadHistoryRequest) -> bool {
    request.conversation.is_some()
        || request.max_conv_seq != 0
        || request.still_unread.is_some()
        || request.max_hlc != 0
}

/// Application, actor and dialog coordinates of a compatibility read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyReadDialog {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub peer_type: &'static str,
    pub peer_id: i64,
    pub owner_user_id: Option<i64>,
}

/// Storage, membership and event publication for a legacy read receipt.
pub trait LegacyReadHistoryHost {
    /// Supplies the storage application when the client omitted it.
    fn default_app_id(&self) -> i64;

    /// Checks the actor's access to a legacy chat.
    fn require_chat_participant(&self, dialog: LegacyReadDialog) -> ProtocolResult<()>;

    /// Loads the snapshot used to test whether the requested position was already read.
    fn get_dialog(&self, dialog: LegacyReadDialog) -> ProtocolResult<Option<DialogData>>;

    /// Allocates the account position for a new read update.
    fn next_state(&self, dialog: LegacyReadDialog) -> UpdateStateSnapshot;

    /// Persists the read watermark and returns the unread count and updated snapshot.
    fn update_dialog(
        &self,
        dialog: LegacyReadDialog,
        max_id: i64,
        pts: i64,
    ) -> ProtocolResult<(i32, Option<DialogData>)>;

    /// Records the inbox read update, followed by any separate dialog state update.
    fn publish_read(
        &self,
        dialog: LegacyReadDialog,
        state: UpdateStateSnapshot,
        update: UkUpdate,
        snapshot: Option<&DialogData>,
    );
}

/// Applies the legacy user or chat read operation using host-supplied dependencies.
pub fn read_legacy_history(
    host: &impl LegacyReadHistoryHost,
    context: &RpcContext,
    request: &MessagesReadHistoryRequest,
) -> ProtocolResult<Vec<u8>> {
    let user_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let context_app_id = context.app_id().filter(|app_id| *app_id > 0);
    let app_id = context_app_id.unwrap_or_else(|| host.default_app_id());
    let input = request
        .peer
        .as_ref()
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
    ensure_positive_max_id(request.max_id)?;
    let (peer, _) = resolve_input_peer_with_default(input, user_id, context_app_id)?;
    let (peer_type, peer_id, owner_user_id) = match peer.kind.as_ref() {
        Some(peer::Kind::PeerUser(peer)) => ("user", peer.user_id, Some(user_id)),
        Some(peer::Kind::PeerChat(peer)) => ("chat", peer.chat_id, None),
        _ => {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "channel read acknowledgements are not supported".into(),
            });
        }
    };
    let dialog = LegacyReadDialog {
        app_id,
        user_id,
        device_id: context.device_id(),
        peer_type,
        peer_id,
        owner_user_id,
    };
    if peer_type == "chat" {
        host.require_chat_participant(dialog)?;
    }
    let max_id = i64::from(request.max_id);
    if let Some(existing) = host.get_dialog(dialog)? {
        if read_history_is_already_applied(Some(&existing), max_id) {
            tracing::debug!(
                user_id,
                peer_type,
                peer_id,
                max_id,
                read_inbox_max = existing.read_inbox_max,
                "messages.readHistory is already applied"
            );
            return Ok(read_history_response(
                i64::from(legacy_receipt_value(existing.pts)),
                0,
            ));
        }
    }

    let state = host.next_state(dialog);
    let (still_unread_count, snapshot) = host.update_dialog(dialog, max_id, state.pts)?;
    let pts = i64::from(legacy_receipt_value(state.pts));
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
            UpdateReadHistoryInboxCtor {
                folder_id: None,
                peer: Some(peer),
                top_msg_id: Some(request.max_id),
                max_id: request.max_id,
                still_unread_count,
                pts,
                pts_count: 1,
                ..Default::default()
            },
        )),
    };
    host.publish_read(dialog, state, update, snapshot.as_ref());
    tracing::debug!(user_id, max_id, pts, "handling messages.readHistory");
    Ok(read_history_response(pts, 1))
}

/// Rejects a nonpositive legacy read position before touching storage.
pub fn ensure_positive_max_id(max_id: i32) -> ProtocolResult<()> {
    if max_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "max_id must be positive".into(),
        });
    }
    Ok(())
}

/// Preserves the 32-bit range of legacy receipt fields.
fn legacy_receipt_value(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Builds the affected-messages record shared by account read acknowledgements.
fn affected_read_messages(pts: i64, pts_count: i32) -> MessagesAffectedMessages {
    MessagesAffectedMessages {
        kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
            MessagesAffectedMessagesCtor { pts, pts_count },
        )),
    }
}

/// Encodes a read receipt with its account position at wire width.
pub fn read_history_response(pts: i64, pts_count: i32) -> Vec<u8> {
    MessagesReadHistoryResponse {
        result: Some(affected_read_messages(pts, pts_count)),
    }
    .encode_to_vec()
}

#[cfg(test)]
mod tests;
