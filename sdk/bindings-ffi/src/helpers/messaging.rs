//! Models and the update listener shared by the IM bindings.

use crate::error::FfiResult;
use mp_sdk_core as core;
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// Private E2EE runtime storage backend type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum E2eePrivateStoreBackendType {
    Memory,
    Sqlite,
    Redb,
}

/// Peer type for unified messaging peer references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerType {
    User,
    Chat,
    Channel,
}

/// Dialog peer type for composite dialog identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogPeerType {
    User,
    Chat,
    Channel,
    SecretChat,
}

/// Unified peer identifier.
#[derive(Debug, Clone)]
pub struct PeerId {
    pub peer_type: PeerType,
    pub id: i64,
    pub access_hash: i64,
}

impl PeerId {
    pub fn require_channel(&self) -> FfiResult<(i64, i64)> {
        if self.peer_type != PeerType::Channel {
            return Err(crate::error::SdkError::invalid_input());
        }
        if self.id <= 0 || self.access_hash == 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        Ok((self.id, self.access_hash))
    }
}

/// Composite dialog identifier (`app_id:peer_type:peer_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogId {
    pub app_id: i64,
    pub peer_type: DialogPeerType,
    pub peer_id: i64,
}

impl DialogId {
    pub fn to_key(&self) -> String {
        let peer_type = match self.peer_type {
            DialogPeerType::User => "user",
            DialogPeerType::Chat => "chat",
            DialogPeerType::Channel => "channel",
            DialogPeerType::SecretChat => "secret_chat",
        };
        format!("{}:{}:{}", self.app_id, peer_type, self.peer_id)
    }

    pub fn from_key(key: &str) -> FfiResult<Self> {
        let parsed: core::DialogId = key
            .parse()
            .map_err(|_| crate::error::SdkError::invalid_input())?;
        let peer_type = match parsed.peer_type {
            core::DialogPeerType::User => DialogPeerType::User,
            core::DialogPeerType::Chat => DialogPeerType::Chat,
            core::DialogPeerType::Channel => DialogPeerType::Channel,
            core::DialogPeerType::SecretChat => DialogPeerType::SecretChat,
        };

        Ok(Self {
            app_id: parsed.app_id,
            peer_type,
            peer_id: parsed.peer_id,
        })
    }
}

/// SDK updates callback payload.
#[derive(Debug, Clone)]
pub struct SdkUpdateEvent {
    pub kind: String,
    pub payload_json: String,
}

/// SDK updates listener for FFI consumers.
pub trait SdkUpdateListener: Send + Sync {
    fn on_update(&self, event: SdkUpdateEvent);
}

fn sdk_update_kind(update: &core::updates::SdkUpdate) -> &'static str {
    match update {
        core::updates::SdkUpdate::NewMessage { .. } => "new_message",
        core::updates::SdkUpdate::MessageEdited { .. } => "message_edited",
        core::updates::SdkUpdate::MessagesDeleted { .. } => "messages_deleted",
        core::updates::SdkUpdate::DialogUpdated { .. } => "dialog_updated",
        core::updates::SdkUpdate::ContactUpdated { .. } => "contact_updated",
        core::updates::SdkUpdate::ChatUpdated { .. } => "chat_updated",
        core::updates::SdkUpdate::UserStatusChanged { .. } => "user_status_changed",
        core::updates::SdkUpdate::UserTyping { .. } => "user_typing",
        core::updates::SdkUpdate::ReadHistoryUpdated { .. } => "read_history_updated",
        core::updates::SdkUpdate::PersistentRequestSuccess { .. } => "persistent_request_success",
        core::updates::SdkUpdate::PersistentRequestFailed { .. } => "persistent_request_failed",
        core::updates::SdkUpdate::MessageSentSuccess { .. } => "message_sent_success",
        core::updates::SdkUpdate::MessageSentFailed { .. } => "message_sent_failed",
        core::updates::SdkUpdate::DatabaseRebuilt => "database_rebuilt",
        core::updates::SdkUpdate::HistoryInvalidated { .. } => "history_invalidated",
        core::updates::SdkUpdate::EncryptedSessionGap { .. } => "encrypted_session_gap",
        core::updates::SdkUpdate::SyncCompleted { .. } => "sync_completed",
        core::updates::SdkUpdate::SyncProgress { .. } => "sync_progress",
        core::updates::SdkUpdate::SyncError { .. } => "sync_error",
        core::updates::SdkUpdate::ConnectionStateChanged { .. } => "connection_state_changed",
        core::updates::SdkUpdate::SdkReady => "sdk_ready",
    }
}

fn sdk_update_payload_json(update: &core::updates::SdkUpdate) -> String {
    let payload = match update {
        core::updates::SdkUpdate::NewMessage { message } => serde_json::json!({
            "kind": "new_message",
            "message": message,
        }),
        core::updates::SdkUpdate::MessageEdited { message } => serde_json::json!({
            "kind": "message_edited",
            "message": message,
        }),
        core::updates::SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids,
        } => serde_json::json!({
            "kind": "messages_deleted",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "message_ids": message_ids,
        }),
        core::updates::SdkUpdate::DialogUpdated { dialog } => serde_json::json!({
            "kind": "dialog_updated",
            "dialog": dialog,
        }),
        core::updates::SdkUpdate::ContactUpdated { contact } => serde_json::json!({
            "kind": "contact_updated",
            "contact": contact,
        }),
        core::updates::SdkUpdate::ChatUpdated { chat } => serde_json::json!({
            "kind": "chat_updated",
            "chat": chat,
        }),
        core::updates::SdkUpdate::UserStatusChanged { user_id, status } => serde_json::json!({
            "kind": "user_status_changed",
            "user_id": user_id,
            "status": status,
        }),
        core::updates::SdkUpdate::UserTyping {
            peer_type,
            peer_id,
            user_id,
        } => serde_json::json!({
            "kind": "user_typing",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "user_id": user_id,
        }),
        core::updates::SdkUpdate::ReadHistoryUpdated {
            peer_type,
            peer_id,
            max_id,
            is_outbox,
        } => serde_json::json!({
            "kind": "read_history_updated",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "max_id": max_id,
            "is_outbox": is_outbox,
        }),
        core::updates::SdkUpdate::PersistentRequestSuccess {
            local_request_id,
            method_id,
            response_data,
        } => serde_json::json!({
            "kind": "persistent_request_success",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "response_data_len": response_data.len(),
        }),
        core::updates::SdkUpdate::PersistentRequestFailed {
            local_request_id,
            method_id,
            error,
            retry_count,
        } => serde_json::json!({
            "kind": "persistent_request_failed",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "error": error,
            "retry_count": retry_count,
        }),
        core::updates::SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id,
            server_message,
        } => serde_json::json!({
            "kind": "message_sent_success",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "server_message": server_message,
        }),
        core::updates::SdkUpdate::MessageSentFailed {
            local_request_id,
            local_message_id,
            error,
        } => serde_json::json!({
            "kind": "message_sent_failed",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "error": error,
        }),
        core::updates::SdkUpdate::DatabaseRebuilt => serde_json::json!({
            "kind": "database_rebuilt",
        }),
        core::updates::SdkUpdate::HistoryInvalidated {
            peer_type,
            peer_id,
            min_id,
            max_id,
            reason,
        } => serde_json::json!({
            "kind": "history_invalidated",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "min_id": min_id,
            "max_id": max_id,
            "reason": reason,
        }),
        core::updates::SdkUpdate::EncryptedSessionGap {
            chat_id,
            from_qts,
            to_qts,
            reason,
        } => serde_json::json!({
            "kind": "encrypted_session_gap",
            "chat_id": chat_id,
            "from_qts": from_qts,
            "to_qts": to_qts,
            "reason": reason,
        }),
        core::updates::SdkUpdate::SyncCompleted { updates_applied } => serde_json::json!({
            "kind": "sync_completed",
            "updates_applied": updates_applied,
        }),
        core::updates::SdkUpdate::SyncProgress { current, total } => serde_json::json!({
            "kind": "sync_progress",
            "current": current,
            "total": total,
        }),
        core::updates::SdkUpdate::SyncError { reason, fatal } => reason.event_payload(*fatal),
        core::updates::SdkUpdate::ConnectionStateChanged { state } => serde_json::json!({
            "kind": "connection_state_changed",
            "state": state,
        }),
        core::updates::SdkUpdate::SdkReady => serde_json::json!({
            "kind": "sdk_ready",
        }),
    };
    payload.to_string()
}

pub(crate) struct CoreUpdateListenerAdapter {
    listener: Arc<dyn SdkUpdateListener>,
    callback_dispatch_enabled: Arc<AtomicBool>,
}

impl std::fmt::Debug for CoreUpdateListenerAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreUpdateListenerAdapter").finish()
    }
}

impl CoreUpdateListenerAdapter {
    pub(crate) fn new(
        listener: Arc<dyn SdkUpdateListener>,
        callback_dispatch_enabled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            listener,
            callback_dispatch_enabled,
        }
    }
}

impl core::updates::UpdateListener for CoreUpdateListenerAdapter {
    fn on_update(&self, update: core::updates::SdkUpdate) {
        if !self.callback_dispatch_enabled.load(Ordering::Relaxed) {
            return;
        }
        self.listener.on_update(SdkUpdateEvent {
            kind: sdk_update_kind(&update).to_string(),
            payload_json: sdk_update_payload_json(&update),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_sdk_core::updates::{LocalMessage, SdkUpdate};

    fn test_local_message(message_id: i64) -> LocalMessage {
        LocalMessage {
            app_id: 42,
            message_id,
            peer_type: 1,
            peer_id: 1001,
            from_id_type: 1,
            from_id: 1002,
            date: 1_700_000_000,
            message_text: Some("hello".to_string()),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing: false,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period: None,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: None,
            created_at: 1_700_000_001,
        }
    }

    #[test]
    fn test_sdk_update_payload_json_includes_new_message_body() {
        let update = SdkUpdate::NewMessage {
            message: test_local_message(9001),
        };

        let payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&update)).expect("valid payload json");

        assert_eq!(payload["kind"], "new_message");
        assert_eq!(payload["message"]["message_id"], 9001);
        assert_eq!(payload["message"]["message_text"], "hello");
    }

    #[test]
    fn test_sdk_update_payload_json_for_persistent_success_omits_raw_response_data() {
        let update = SdkUpdate::PersistentRequestSuccess {
            local_request_id: 7,
            method_id: 100,
            response_data: vec![1, 2, 3, 4],
        };

        let payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&update)).expect("valid payload json");

        assert_eq!(payload["kind"], "persistent_request_success");
        assert_eq!(payload["local_request_id"], 7);
        assert_eq!(payload["method_id"], 100);
        assert_eq!(payload["response_data_len"], 4);
        assert!(payload.get("response_data").is_none());
    }

    #[test]
    fn test_sdk_update_payload_json_for_recovery_events() {
        let history = SdkUpdate::HistoryInvalidated {
            peer_type: 1,
            peer_id: 9001,
            min_id: 10,
            max_id: 99,
            reason: "local_history_rebuilt".to_string(),
        };
        let history_payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&history)).expect("valid payload json");

        assert_eq!(sdk_update_kind(&history), "history_invalidated");
        assert_eq!(history_payload["kind"], "history_invalidated");
        assert_eq!(history_payload["peer_type"], 1);
        assert_eq!(history_payload["peer_id"], 9001);
        assert_eq!(history_payload["min_id"], 10);
        assert_eq!(history_payload["max_id"], 99);
        assert_eq!(history_payload["reason"], "local_history_rebuilt");

        let encrypted_gap = SdkUpdate::EncryptedSessionGap {
            chat_id: 7001,
            from_qts: 40,
            to_qts: 45,
            reason: "qts_gap_detected".to_string(),
        };
        let encrypted_payload: serde_json::Value =
            serde_json::from_str(&sdk_update_payload_json(&encrypted_gap))
                .expect("valid payload json");

        assert_eq!(sdk_update_kind(&encrypted_gap), "encrypted_session_gap");
        assert_eq!(encrypted_payload["kind"], "encrypted_session_gap");
        assert_eq!(encrypted_payload["chat_id"], 7001);
        assert_eq!(encrypted_payload["from_qts"], 40);
        assert_eq!(encrypted_payload["to_qts"], 45);
        assert_eq!(encrypted_payload["reason"], "qts_gap_detected");
    }

    /// Keeps the public mobile payload aligned with the core sync error contract.
    #[test]
    fn should_serialize_the_wire2_delivery_guard_as_a_nonfatal_sync_error() {
        let event = SdkUpdate::SyncError {
            reason: core::updates::SyncErrorReason::AckBeyondDelivered,
            fatal: false,
        };
        assert_eq!(sdk_update_kind(&event), "sync_error");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&sdk_update_payload_json(&event)).unwrap(),
            serde_json::json!({"kind": "sync_error", "reason": "ack_beyond_delivered", "fatal": false})
        );
    }

    /// Carries the affected queue without changing the existing error message contract.
    #[test]
    fn should_serialize_the_wire2_position_halt_as_a_fatal_sync_error() {
        let event = SdkUpdate::SyncError {
            reason: core::updates::SyncErrorReason::PositionAhead {
                queue: core::updates::SyncPositionQueue::Qts,
            },
            fatal: true,
        };
        assert_eq!(sdk_update_kind(&event), "sync_error");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&sdk_update_payload_json(&event)).unwrap(),
            serde_json::json!({"kind": "sync_error", "reason": "position_ahead", "queue": "qts", "fatal": true})
        );
    }

    #[test]
    fn test_peer_id_require_channel_success() {
        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 1001,
            access_hash: 2002,
        };
        let resolved = peer.require_channel();
        assert_eq!(resolved.unwrap(), (1001, 2002));
    }

    #[test]
    fn test_peer_id_require_channel_rejects_non_channel() {
        let peer = PeerId {
            peer_type: PeerType::User,
            id: 1001,
            access_hash: 2002,
        };
        assert!(peer.require_channel().is_err());
    }

    #[test]
    fn test_peer_id_require_channel_rejects_invalid_ids() {
        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 0,
            access_hash: 2002,
        };
        assert!(peer.require_channel().is_err());

        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 1001,
            access_hash: 0,
        };
        assert!(peer.require_channel().is_err());
    }

    #[test]
    fn test_dialog_id_key_roundtrip() {
        let dialog = DialogId {
            app_id: 3001,
            peer_type: DialogPeerType::Chat,
            peer_id: 7788,
        };
        let key = dialog.to_key();
        assert_eq!(key, "3001:chat:7788");

        let parsed = DialogId::from_key(&key).expect("dialog key should parse");
        assert_eq!(parsed, dialog);
    }
}
