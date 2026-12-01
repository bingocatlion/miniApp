//! Channel read receipts and their host storage boundary.

use im_protocol::protocol::{
    uk_update, ChannelsReadHistoryRequest, ChannelsReadHistoryResponse, UkUpdate,
    UpdateChannelReadMessagesContentsCtor, UpdateReadChannelInboxCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{
    ensure_positive_max_id, legacy_receipt_pts, read_history_is_already_applied, DialogData,
};
use crate::routing::extract_channel_id;

/// Application, actor and target of a compatibility channel read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelReadScope {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub channel_id: i64,
}

/// Membership, storage and Updates publication for channel read receipts.
pub trait ChannelReadHistoryHost {
    /// Supplies the storage application when the connection omitted it.
    fn default_app_id(&self) -> i64;

    /// Checks that the current actor can read the channel.
    fn require_participant(&self, scope: ChannelReadScope) -> ProtocolResult<()>;

    /// Reads the existing channel dialog used to detect repeated positions.
    fn get_dialog(&self, scope: ChannelReadScope) -> ProtocolResult<Option<DialogData>>;

    /// Allocates one PTS in the same channel partition as the published update.
    fn next_channel_pts(&self, scope: ChannelReadScope) -> i64;

    /// Persists the watermark and returns the unread count and current dialog snapshot.
    fn update_dialog(
        &self,
        scope: ChannelReadScope,
        max_id: i64,
        pts: i64,
    ) -> ProtocolResult<(i32, Option<DialogData>)>;

    /// Publishes one update to the scoped channel PTS queue.
    fn publish_channel_update(&self, scope: ChannelReadScope, pts: i64, update: UkUpdate);

    /// Publishes the resulting dialog snapshot to the current account.
    fn publish_dialog_state(&self, scope: ChannelReadScope, dialog: &DialogData);
}

/// Applies a channel read using the authenticated connection and scoped host dependencies.
pub fn read_channel_history(
    host: &impl ChannelReadHistoryHost,
    context: &RpcContext,
    request: &ChannelsReadHistoryRequest,
) -> ProtocolResult<Vec<u8>> {
    let user_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    ensure_positive_max_id(request.max_id)?;
    let channel_id = request
        .channel
        .as_ref()
        .and_then(extract_channel_id)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "invalid or missing channel".into(),
        })?;
    let scope = ChannelReadScope {
        app_id: context
            .app_id()
            .filter(|app_id| *app_id > 0)
            .unwrap_or_else(|| host.default_app_id()),
        user_id,
        device_id: context.device_id(),
        channel_id,
    };
    host.require_participant(scope)?;

    let max_id = i64::from(request.max_id);
    let existing = host.get_dialog(scope)?;
    if read_history_is_already_applied(existing.as_ref(), max_id) {
        tracing::debug!(
            app_id = scope.app_id,
            user_id,
            channel_id,
            max_id,
            "channels.readHistory is already applied"
        );
        return Ok(ChannelsReadHistoryResponse { result: true }.encode_to_vec());
    }

    let inbox_pts = host.next_channel_pts(scope);
    let (still_unread_count, snapshot) = host.update_dialog(scope, max_id, inbox_pts)?;
    let inbox = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadChannelInbox(
            UpdateReadChannelInboxCtor {
                folder_id: None,
                channel_id,
                max_id: request.max_id,
                still_unread_count,
                pts: legacy_receipt_pts(inbox_pts) as i32,
            },
        )),
    };
    host.publish_channel_update(scope, inbox_pts, inbox);

    let contents_pts = host.next_channel_pts(scope);
    let contents = UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
            UpdateChannelReadMessagesContentsCtor {
                channel_id,
                top_msg_id: Some(request.max_id),
                saved_peer_id: None,
                messages: vec![request.max_id],
            },
        )),
    };
    host.publish_channel_update(scope, contents_pts, contents);
    if let Some(snapshot) = snapshot.as_ref() {
        host.publish_dialog_state(scope, snapshot);
    }

    tracing::debug!(
        app_id = scope.app_id,
        user_id,
        channel_id,
        max_id,
        inbox_pts,
        contents_pts,
        "handling channels.readHistory"
    );
    Ok(ChannelsReadHistoryResponse { result: true }.encode_to_vec())
}

#[cfg(test)]
mod tests;
