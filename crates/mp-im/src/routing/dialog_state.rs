//! Shared snapshot transitions for compatible IM dialogs.
//!
//! The caller supplies an authorized snapshot and persists the result after applying the rules.

use im_protocol::protocol::{peer, InputPeer, Peer, PeerChannelCtor, PeerChatCtor, PeerUserCtor};
use im_protocol::{ProtocolError, ProtocolResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;

use super::resolve_input_peer_with_default;

pub mod folders;
pub mod pinned;

/// 对话数据模型
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogData {
    pub app_id: i64,
    /// 会话所属用户。私聊会话必须持久化该字段，群聊 / 频道可为空。
    #[serde(default)]
    pub owner_user_id: Option<i64>,
    pub peer_type: String, // "user" / "chat" / "channel"
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: i64,
    pub unread_count: i32,
    pub pts: i64,
    pub folder_id: i32,
    pub pinned_order: Option<i32>,
    pub notify_settings: Option<Value>,
    pub notify_settings_from: Option<i64>,
    pub updated_at: i64,
}

/// Legacy dialog coordinates shared by snapshot mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DialogPeerKey {
    User(i64),
    Chat(i64),
    Channel(i64),
}

impl DialogPeerKey {
    /// Decodes coordinates from an existing snapshot without accepting invalid IDs.
    pub fn from_snapshot(data: &DialogData) -> Option<Self> {
        if data.peer_id <= 0 {
            return None;
        }
        match data.peer_type.as_str() {
            "user" => Some(Self::User(data.peer_id)),
            "chat" => Some(Self::Chat(data.peer_id)),
            "channel" => Some(Self::Channel(data.peer_id)),
            _ => None,
        }
    }

    /// Returns the storage discriminator and numeric target.
    pub fn storage_peer(self) -> (&'static str, i64) {
        match self {
            Self::User(id) => ("user", id),
            Self::Chat(id) => ("chat", id),
            Self::Channel(id) => ("channel", id),
        }
    }

    /// Selects the actor's private snapshot or a shared group and channel snapshot.
    pub fn owner(self, caller_id: i64) -> Option<i64> {
        matches!(self, Self::User(_)).then_some(caller_id)
    }

    /// Builds the protocol peer for authorization or the legacy update.
    pub fn peer(self, app_id: Option<i64>) -> Peer {
        let kind = match self {
            Self::User(user_id) => peer::Kind::PeerUser(PeerUserCtor { user_id, app_id }),
            Self::Chat(chat_id) => peer::Kind::PeerChat(PeerChatCtor { chat_id, app_id }),
            Self::Channel(channel_id) => {
                peer::Kind::PeerChannel(PeerChannelCtor { channel_id, app_id })
            }
        };
        Peer { kind: Some(kind) }
    }
}

/// Resolves a dialog peer and verifies any supplied app against the effective write scope.
pub fn resolve_scoped_dialog_peer(
    input: &InputPeer,
    caller_id: i64,
    app_id: i64,
    wire_app_id: Option<i64>,
) -> ProtocolResult<(DialogPeerKey, Peer)> {
    let (resolved, _) = resolve_input_peer_with_default(input, caller_id, wire_app_id)?;
    let (key, peer_app) = match resolved.kind.as_ref() {
        Some(peer::Kind::PeerUser(peer)) => (DialogPeerKey::User(peer.user_id), peer.app_id),
        Some(peer::Kind::PeerChat(peer)) => (DialogPeerKey::Chat(peer.chat_id), peer.app_id),
        Some(peer::Kind::PeerChannel(peer)) => {
            (DialogPeerKey::Channel(peer.channel_id), peer.app_id)
        }
        _ => {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "unsupported dialog peer".into(),
            })
        }
    };
    if app_id <= 0 || peer_app.is_some_and(|peer_app| peer_app != app_id) {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "APP_ID_MISMATCH".into(),
        });
    }
    if key.storage_peer().1 <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "dialog peer ID must be positive".into(),
        });
    }
    Ok((key, resolved))
}

/// 商业化会话列表的统一排序规则。
///
/// 规则与 `messages.getDialogs` 保持一致：置顶优先、置顶顺序升序、最后活动时间
/// 倒序、`top_message` 倒序，最后用 peer 类型和 peer ID 稳定打散同序键。
pub fn compare_dialog_list_order(left: &DialogData, right: &DialogData) -> Ordering {
    let left_pinned_rank = if left.pinned_order.is_some() { 0 } else { 1 };
    let right_pinned_rank = if right.pinned_order.is_some() { 0 } else { 1 };

    left_pinned_rank
        .cmp(&right_pinned_rank)
        .then_with(|| {
            left.pinned_order
                .unwrap_or(i32::MAX)
                .cmp(&right.pinned_order.unwrap_or(i32::MAX))
        })
        .then_with(|| right.updated_at.cmp(&left.updated_at))
        .then_with(|| right.top_message.cmp(&left.top_message))
        .then_with(|| left.peer_type.cmp(&right.peer_type))
        .then_with(|| left.peer_id.cmp(&right.peer_id))
}

/// Sorts an already scoped list of dialog snapshots.
pub fn sort_dialog_list(dialogs: &mut [DialogData]) {
    dialogs.sort_by(compare_dialog_list_order);
}

/// Sorts and slices snapshots using the compatibility offset and limit.
pub fn paginate_dialog_list(
    mut dialogs: Vec<DialogData>,
    offset: i32,
    limit: i32,
) -> Vec<DialogData> {
    sort_dialog_list(&mut dialogs);
    let start = offset.max(0) as usize;
    let take = if limit <= 0 {
        dialogs.len().saturating_sub(start)
    } else {
        limit as usize
    };
    dialogs.into_iter().skip(start).take(take).collect()
}

/// Input for creating or updating a dialog from a message-side event.
#[derive(Debug, Clone, Copy)]
pub struct MessageDialogEvent<'a> {
    pub app_id: i64,
    pub owner_user_id: Option<i64>,
    pub peer_type: &'a str,
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: Option<i64>,
    pub unread_increment: i32,
    pub pts: i64,
    pub now: i64,
}

/// Fields that should be written when readHistory advances a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadHistoryDialogUpdate {
    pub unread_count: i32,
    pub read_inbox_max: i64,
    pub pts: i64,
}

/// Builds the next persisted dialog snapshot for a send/receive event.
pub fn apply_message_dialog_event(
    existing: Option<&DialogData>,
    event: MessageDialogEvent<'_>,
) -> DialogData {
    let unread_count = existing
        .map(|dialog| dialog.unread_count)
        .unwrap_or(0)
        .saturating_add(event.unread_increment);

    DialogData {
        app_id: event.app_id,
        owner_user_id: event
            .owner_user_id
            .or_else(|| existing.and_then(|dialog| dialog.owner_user_id)),
        peer_type: event.peer_type.to_string(),
        peer_id: event.peer_id,
        top_message: event.top_message,
        read_inbox_max: event
            .read_inbox_max
            .unwrap_or_else(|| existing.map(|dialog| dialog.read_inbox_max).unwrap_or(0)),
        unread_count,
        pts: event.pts,
        folder_id: existing.map(|dialog| dialog.folder_id).unwrap_or(0),
        pinned_order: existing.and_then(|dialog| dialog.pinned_order),
        notify_settings: existing.and_then(|dialog| dialog.notify_settings.clone()),
        notify_settings_from: existing.and_then(|dialog| dialog.notify_settings_from),
        updated_at: event.now,
    }
}

/// Returns true when readHistory has already been applied to this max id.
pub fn read_history_is_already_applied(existing: Option<&DialogData>, max_id: i64) -> bool {
    existing
        .map(|dialog| dialog.read_inbox_max >= max_id)
        .unwrap_or(false)
}

/// Produces the dialog field update for a readHistory event.
pub fn read_history_dialog_update(max_id: i64, pts: i64) -> ReadHistoryDialogUpdate {
    ReadHistoryDialogUpdate {
        unread_count: 0,
        read_inbox_max: max_id,
        pts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> DialogData {
        DialogData {
            app_id: 7,
            owner_user_id: Some(42),
            peer_type: "user".to_string(),
            peer_id: 99,
            top_message: 10,
            read_inbox_max: 4,
            unread_count: 3,
            pts: 8,
            folder_id: 2,
            pinned_order: Some(1),
            notify_settings: Some(serde_json::json!({ "mute": true })),
            notify_settings_from: Some(11),
            updated_at: 100,
        }
    }

    #[test]
    fn message_event_preserves_existing_dialog_metadata() {
        let existing = dialog();
        let next = apply_message_dialog_event(
            Some(&existing),
            MessageDialogEvent {
                app_id: 7,
                owner_user_id: None,
                peer_type: "user",
                peer_id: 99,
                top_message: 12,
                read_inbox_max: None,
                unread_increment: 2,
                pts: 13,
                now: 200,
            },
        );

        assert_eq!(next.owner_user_id, Some(42));
        assert_eq!(next.top_message, 12);
        assert_eq!(next.read_inbox_max, 4);
        assert_eq!(next.unread_count, 5);
        assert_eq!(next.pts, 13);
        assert_eq!(next.folder_id, 2);
        assert_eq!(next.pinned_order, Some(1));
        assert_eq!(next.notify_settings, existing.notify_settings);
        assert_eq!(next.notify_settings_from, Some(11));
        assert_eq!(next.updated_at, 200);
    }

    #[test]
    fn message_event_honors_explicit_owner_and_read_watermark() {
        let next = apply_message_dialog_event(
            None,
            MessageDialogEvent {
                app_id: 9,
                owner_user_id: Some(100),
                peer_type: "chat",
                peer_id: 55,
                top_message: 77,
                read_inbox_max: Some(77),
                unread_increment: 0,
                pts: 88,
                now: 300,
            },
        );

        assert_eq!(next.app_id, 9);
        assert_eq!(next.owner_user_id, Some(100));
        assert_eq!(next.peer_type, "chat");
        assert_eq!(next.peer_id, 55);
        assert_eq!(next.read_inbox_max, 77);
        assert_eq!(next.unread_count, 0);
    }

    #[test]
    fn read_history_update_is_idempotent_by_watermark() {
        let existing = dialog();
        assert!(read_history_is_already_applied(Some(&existing), 4));
        assert!(!read_history_is_already_applied(Some(&existing), 5));
        assert!(!read_history_is_already_applied(None, 5));

        assert_eq!(
            read_history_dialog_update(15, 21),
            ReadHistoryDialogUpdate {
                unread_count: 0,
                read_inbox_max: 15,
                pts: 21,
            }
        );
    }
}
