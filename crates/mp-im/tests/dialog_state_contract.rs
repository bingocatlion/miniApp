#![cfg(feature = "server")]

use mp_im::routing::dialog_state::{
    apply_message_dialog_event, paginate_dialog_list, read_history_is_already_applied, DialogData,
    MessageDialogEvent,
};

/// Handles a persisted legacy snapshot in the standalone IM crate.
#[test]
fn a_legacy_dialog_can_receive_a_message_and_join_a_stable_page_without_the_host() {
    let legacy: DialogData = serde_json::from_value(serde_json::json!({
        "app_id": 9,
        "peer_type": "user",
        "peer_id": 40,
        "top_message": 22,
        "read_inbox_max": 20,
        "unread_count": 1,
        "pts": 26,
        "folder_id": 3,
        "pinned_order": null,
        "notify_settings": {"mute": true},
        "notify_settings_from": 11,
        "updated_at": 210
    }))
    .unwrap();
    assert_eq!(legacy.owner_user_id, None);

    let next = apply_message_dialog_event(
        Some(&legacy),
        MessageDialogEvent {
            app_id: 9,
            owner_user_id: Some(5),
            peer_type: "user",
            peer_id: 40,
            top_message: 30,
            read_inbox_max: None,
            unread_increment: 1,
            pts: 40,
            now: 300,
        },
    );
    assert_eq!(
        (next.owner_user_id, next.unread_count, next.folder_id),
        (Some(5), 2, 3)
    );
    assert_eq!(next.notify_settings, legacy.notify_settings);
    assert_eq!(next.notify_settings_from, Some(11));
    assert!(read_history_is_already_applied(Some(&next), 20));
    assert!(!read_history_is_already_applied(Some(&next), 21));

    let dialogs = vec![
        DialogData {
            peer_id: 41,
            ..next.clone()
        },
        DialogData {
            peer_id: 50,
            pinned_order: Some(1),
            ..legacy
        },
        next,
    ];
    let page = paginate_dialog_list(dialogs, 1, 1);
    assert_eq!(
        page.iter().map(|dialog| dialog.peer_id).collect::<Vec<_>>(),
        [40]
    );
}
