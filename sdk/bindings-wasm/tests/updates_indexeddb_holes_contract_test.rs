#![cfg(target_arch = "wasm32")]

use im_protocol::protocol::{
    peer, uk_message, MessageCtor, Peer, PeerUserCtor, UkMessage, UpdatesDifference,
    UpdatesDifferenceCtor,
};
use mp_sdk_core::updates::{
    update_applier::apply_difference_data, LocalDialog, SdkUpdate, UpdatesStorageBackend,
    UpdatesStorageFactory,
};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

fn unique_db_name(prefix: &str) -> String {
    format!("{}_{}", prefix, js_sys::Date::now() as u64)
}

fn dialog(
    app_id: i64,
    peer_type: i32,
    peer_id: i64,
    folder_id: i32,
    top_message: i64,
    pinned_order: i32,
    updated_at: i64,
) -> LocalDialog {
    LocalDialog {
        app_id,
        peer_type,
        peer_id,
        top_message,
        read_inbox_max: 0,
        read_outbox_max: 0,
        unread_count: 0,
        unread_mentions: 0,
        unread_reactions: 0,
        pts: 0,
        folder_id,
        ttl_period: None,
        has_draft: false,
        pinned_order,
        is_pinned: pinned_order > 0,
        is_unread_mark: false,
        notify_mute_until: None,
        notify_settings: None,
        updated_at,
    }
}

#[wasm_bindgen_test(async)]
async fn indexeddb_dialogs_follow_commercial_order_and_app_id_contract() {
    let backend = UpdatesStorageBackend::IndexedDb {
        database_name: unique_db_name("uak_updates_dialogs_order"),
    };
    let storage = UpdatesStorageFactory::create(&backend, 2026).expect("open IndexedDB storage");

    storage
        .upsert_dialog(&dialog(0, 1, 5101, 0, 51, 0, 1_700_000_300))
        .await
        .expect("upsert newest unpinned dialog");
    storage
        .upsert_dialog(&dialog(0, 2, 5102, 0, 52, 10, 1_700_000_100))
        .await
        .expect("upsert pinned dialog");
    storage
        .upsert_dialog(&dialog(0, 3, 5103, 0, 53, 0, 1_700_000_200))
        .await
        .expect("upsert older unpinned dialog");
    storage
        .upsert_dialog(&dialog(0, 1, 5104, 1, 54, 100, 1_700_000_400))
        .await
        .expect("upsert archived dialog");

    let dialogs = storage
        .get_dialogs(0, 10, 0)
        .await
        .expect("load active dialogs");
    assert!(dialogs.iter().all(|dialog| dialog.app_id == 2026));
    assert_eq!(
        dialogs
            .iter()
            .map(|dialog| (dialog.peer_type, dialog.peer_id))
            .collect::<Vec<_>>(),
        vec![(2, 5102), (1, 5101), (3, 5103)]
    );

    let archived = storage
        .get_dialogs(1, 10, 0)
        .await
        .expect("load archived dialogs");
    assert_eq!(
        archived
            .iter()
            .map(|dialog| (dialog.peer_type, dialog.peer_id, dialog.app_id))
            .collect::<Vec<_>>(),
        vec![(1, 5104, 2026)]
    );
}

#[wasm_bindgen_test(async)]
async fn indexeddb_message_holes_open_close_and_done_contract() {
    let backend = UpdatesStorageBackend::IndexedDb {
        database_name: unique_db_name("uak_updates_holes_contract"),
    };
    let storage = UpdatesStorageFactory::create(&backend, 2026).expect("open IndexedDB storage");

    storage
        .create_first_holes(1, 7107, 100)
        .await
        .expect("create first holes");
    let holes = storage.get_holes(1, 7107).await.expect("load first holes");
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].hole_start, 1);
    assert_eq!(holes[0].hole_end, 99);

    storage
        .close_holes_in_table(1, 7107, 40, 60)
        .await
        .expect("close middle range");
    let holes = storage.get_holes(1, 7107).await.expect("load split holes");
    assert_eq!(
        holes
            .iter()
            .map(|hole| (hole.hole_start, hole.hole_end))
            .collect::<Vec<_>>(),
        vec![(1, 39), (61, 99)]
    );

    storage
        .done_holes_in_table(1, 7107, 70)
        .await
        .expect("mark history done through max id");
    let holes = storage
        .get_holes(1, 7107)
        .await
        .expect("load holes after done");
    assert_eq!(
        holes
            .iter()
            .map(|hole| (hole.hole_start, hole.hole_end))
            .collect::<Vec<_>>(),
        vec![(71, 99)]
    );
}

#[wasm_bindgen_test(async)]
async fn indexeddb_difference_new_messages_close_message_holes() {
    let backend = UpdatesStorageBackend::IndexedDb {
        database_name: unique_db_name("uak_updates_holes_difference"),
    };
    let storage = UpdatesStorageFactory::create(&backend, 2026).expect("open IndexedDB storage");

    storage
        .create_first_holes(1, 7108, 100)
        .await
        .expect("create first holes");

    let difference = UpdatesDifference {
        kind: Some(
            im_protocol::protocol::updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    new_messages: vec![UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 42,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 7108,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 7108,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_042,
                            message: "difference closes IndexedDB hole".to_string(),
                            ..Default::default()
                        })),
                    }],
                    new_encrypted_messages: vec![],
                    other_updates: vec![],
                    chats: vec![],
                    users: vec![],
                    state: None,
                    ..Default::default()
                },
            ),
        ),
    };

    let events = apply_difference_data(storage.as_ref(), &difference)
        .await
        .expect("apply difference data");
    assert!(
        events.iter().any(|event| matches!(
            event,
            SdkUpdate::NewMessage { message }
                if message.peer_type == 1 && message.peer_id == 7108 && message.message_id == 42
        )),
        "difference apply must emit the recovered message event, got {events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            SdkUpdate::DialogUpdated { dialog }
                if dialog.peer_type == 1 && dialog.peer_id == 7108 && dialog.top_message == 42
        )),
        "difference apply should refresh the affected dialog summary, got {events:?}"
    );

    let messages = storage
        .get_messages_around(1, 7108, 42, 1)
        .await
        .expect("read persisted difference message");
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert_eq!(message.message_id, 42);
    assert_eq!(
        message.message_text.as_deref(),
        Some("difference closes IndexedDB hole")
    );

    let holes = storage
        .get_holes(1, 7108)
        .await
        .expect("load holes after difference");
    assert_eq!(
        holes
            .iter()
            .map(|hole| (hole.hole_start, hole.hole_end))
            .collect::<Vec<_>>(),
        vec![(1, 41), (43, 99)]
    );
}
