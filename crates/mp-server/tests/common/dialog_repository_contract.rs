use mp_im::routing::dialog_state::DialogPeerKey;
use mp_server::repository::dialog_repository::{DialogData, DialogRepository, FolderEdit};

// Test fixture builder mirroring every DialogData field; a params struct would only add noise.
#[allow(clippy::too_many_arguments)]
fn dialog(
    app_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
    folder_id: i32,
    top_message: i64,
    pinned_order: Option<i32>,
    updated_at: i64,
) -> DialogData {
    DialogData {
        app_id,
        owner_user_id,
        peer_type: peer_type.to_string(),
        peer_id,
        top_message,
        read_inbox_max: 0,
        unread_count: 0,
        pts: top_message,
        folder_id,
        pinned_order,
        notify_settings: None,
        notify_settings_from: None,
        updated_at,
    }
}

pub fn exercise_owner_crud_sort_folder_delete_and_count_contract(
    repo: &dyn DialogRepository,
    app_id: i64,
) {
    repo.upsert_dialog(&dialog(
        app_id,
        Some(1001),
        "user",
        2001,
        0,
        51,
        None,
        1_700_000_300,
    ))
    .expect("upsert owner 1001 private dialog");
    repo.upsert_dialog(&dialog(
        app_id,
        Some(1002),
        "user",
        2001,
        0,
        52,
        Some(1),
        1_700_000_400,
    ))
    .expect("upsert owner 1002 private dialog with same peer");
    repo.upsert_dialog(&dialog(
        app_id,
        None,
        "chat",
        3001,
        0,
        53,
        Some(2),
        1_700_000_100,
    ))
    .expect("upsert shared chat dialog");
    repo.upsert_dialog(&dialog(
        app_id,
        Some(1001),
        "user",
        2002,
        1,
        54,
        Some(3),
        1_700_000_500,
    ))
    .expect("upsert owner 1001 archived dialog");

    repo.update_pinned_order_for_owner(app_id, Some(1001), "user", 2001, Some(9))
        .expect("pin owner 1001 private dialog");
    repo.update_dialog_fields_for_owner(
        app_id,
        Some(1001),
        "user",
        2001,
        Some(7),
        Some(51),
        None,
        None,
    )
    .expect("update owner 1001 private dialog fields");

    let owner_1001_private = repo
        .get_dialog_for_owner(app_id, Some(1001), "user", 2001)
        .expect("get owner 1001 private dialog")
        .expect("owner 1001 private dialog exists");
    assert_eq!(owner_1001_private.pinned_order, Some(9));
    assert_eq!(owner_1001_private.unread_count, 7);
    assert_eq!(owner_1001_private.read_inbox_max, 51);

    let owner_1002_private = repo
        .get_dialog_for_owner(app_id, Some(1002), "user", 2001)
        .expect("get owner 1002 private dialog")
        .expect("owner 1002 private dialog exists");
    assert_eq!(owner_1002_private.pinned_order, Some(1));
    assert_eq!(owner_1002_private.unread_count, 0);
    assert_eq!(owner_1002_private.read_inbox_max, 0);

    let owner_1001_dialogs = repo
        .list_all_dialogs_for_owner(app_id, 1001, 0, 10)
        .expect("list owner 1001 dialogs");
    assert_eq!(
        owner_1001_dialogs
            .iter()
            .map(|dialog| (
                dialog.peer_type.as_str(),
                dialog.peer_id,
                dialog.owner_user_id
            ))
            .collect::<Vec<_>>(),
        vec![
            ("chat", 3001, None),
            ("user", 2002, Some(1001)),
            ("user", 2001, Some(1001))
        ]
    );

    let owner_1001_folder = repo
        .list_dialogs_by_folder_for_owner(app_id, 1001, 1, 10)
        .expect("list owner 1001 archived dialogs");
    assert_eq!(
        owner_1001_folder
            .iter()
            .map(|dialog| (
                dialog.peer_type.as_str(),
                dialog.peer_id,
                dialog.owner_user_id
            ))
            .collect::<Vec<_>>(),
        vec![("user", 2002, Some(1001))]
    );

    let changed = repo
        .move_dialogs_to_folders_for_owner(
            app_id,
            1001,
            &[
                FolderEdit {
                    key: DialogPeerKey::User(2001),
                    folder_id: 2,
                },
                FolderEdit {
                    key: DialogPeerKey::Chat(3001),
                    folder_id: 4,
                },
                FolderEdit {
                    key: DialogPeerKey::User(2001),
                    folder_id: 3,
                },
            ],
        )
        .expect("write folder batch");
    assert_eq!(
        changed
            .iter()
            .map(|row| (row.peer_id, row.folder_id))
            .collect::<Vec<_>>(),
        [(2001, 3), (3001, 4), (2001, 3)]
    );
    let updated = repo
        .get_dialog_for_owner(app_id, Some(1001), "user", 2001)
        .expect("read updated private dialog")
        .expect("updated private dialog exists");
    assert_eq!(
        (
            updated.folder_id,
            updated.pinned_order,
            updated.unread_count
        ),
        (3, Some(9), 7)
    );
    assert_eq!(updated.updated_at, owner_1001_private.updated_at);
    let other = repo
        .get_dialog_for_owner(app_id, Some(1002), "user", 2001)
        .expect("read other private dialog")
        .expect("other private dialog exists");
    assert_eq!(other.folder_id, 0);

    repo.delete_dialog_for_owner(app_id, Some(1001), "user", 2001)
        .expect("delete owner 1001 private dialog");
    assert!(repo
        .get_dialog_for_owner(app_id, Some(1001), "user", 2001)
        .expect("get deleted owner 1001 private dialog")
        .is_none());
    assert!(repo
        .get_dialog_for_owner(app_id, Some(1002), "user", 2001)
        .expect("get owner 1002 private dialog after owner 1001 delete")
        .is_some());

    assert_eq!(
        repo.count_dialogs_for_owner(app_id, 1001)
            .expect("count owner 1001 dialogs"),
        2
    );
    assert_eq!(
        repo.count_dialogs_for_owner(app_id, 1002)
            .expect("count owner 1002 dialogs"),
        2
    );
}
