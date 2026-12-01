//! Account message-content receipts and the host persistence boundary.

use im_protocol::protocol::{
    uk_update, MessagesReadMessageContentsRequest, MessagesReadMessageContentsResponse, UkUpdate,
    UpdateReadMessagesContentsCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{affected_read_messages, legacy_receipt_value};
use crate::routing::ensure_positive_ids;
use crate::updates::types::UpdateStateSnapshot;

/// Application, account and device that own a content-read update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentReadScope {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

/// Host operations needed to record account message-content receipts.
pub trait ContentReadHost {
    /// Supplies the storage application when the connection omitted it.
    fn default_app_id(&self) -> i64;

    /// Allocates the next account update position in the supplied application.
    fn next_state(&self, scope: ContentReadScope) -> UpdateStateSnapshot;

    /// Records which message contents were read by the current account.
    fn mark_contents_read(
        &self,
        scope: ContentReadScope,
        message_ids: &[i32],
    ) -> ProtocolResult<usize>;

    /// Records the compatibility event for the same account and application.
    fn publish_contents_read(
        &self,
        scope: ContentReadScope,
        state: UpdateStateSnapshot,
        update: UkUpdate,
    );
}

/// Applies a read receipt to the authenticated connection's application and account.
pub fn read_message_contents(
    host: &impl ContentReadHost,
    context: &RpcContext,
    request: &MessagesReadMessageContentsRequest,
) -> ProtocolResult<Vec<u8>> {
    let user_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let scope = ContentReadScope {
        app_id: context
            .app_id()
            .filter(|app_id| *app_id > 0)
            .unwrap_or_else(|| host.default_app_id()),
        user_id,
        device_id: context.device_id(),
    };
    ensure_positive_ids(&request.id)?;

    let state = host.next_state(scope);
    let updated = host.mark_contents_read(scope, &request.id)?;
    let pts = legacy_receipt_value(state.pts);
    let pts_count = request.id.len() as i32;
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateReadMessagesContents(
            UpdateReadMessagesContentsCtor {
                messages: request.id.clone(),
                pts,
                pts_count,
                date: Some(legacy_receipt_value(state.date)),
            },
        )),
    };
    host.publish_contents_read(scope, state, update);
    tracing::debug!(
        app_id = scope.app_id,
        user_id,
        msg_count = pts_count,
        pts,
        updated,
        "handling messages.readMessageContents"
    );
    Ok(MessagesReadMessageContentsResponse {
        result: Some(affected_read_messages(i64::from(pts), pts_count)),
    }
    .encode_to_vec())
}

#[cfg(test)]
mod tests;
