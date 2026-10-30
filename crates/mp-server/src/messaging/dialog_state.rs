//! Dialog state transition helpers.
//!
//! This module keeps the business rules for dialog snapshots separate from RPC
//! handlers. Repository writes and Updates fanout stay in the handlers.

use crate::repository::dialog_repository::DialogData;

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
