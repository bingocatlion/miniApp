//! UpdatesStorage 跨端行为契约测试
//!
//! 同一套测试在 native/wasm 分别运行，确保核心行为（状态、消息、空洞、持久化请求）
//! 在两端语义保持一致。

#[cfg(not(target_arch = "wasm32"))]
use crate::updates::native_storage::RusqliteUpdatesStorage;
#[cfg(not(target_arch = "wasm32"))]
use crate::updates::redb_storage::RedbUpdatesStorage;
use crate::updates::storage::UpdatesStorage;
use crate::updates::types::{
    LocalDialog, LocalMessage, LocalUpdatesState, MessageHole, PendingRequestStatus,
};
#[cfg(target_arch = "wasm32")]
use crate::updates::wasm_storage::WasmUpdatesStorage;
use std::sync::Arc;

#[cfg(target_arch = "wasm32")]
wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

#[cfg(not(target_arch = "wasm32"))]
fn unique_test_db_path(prefix: &str) -> String {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    format!(
        "{}/uak_updates_storage_contract_{}_{}_{}.db",
        std::env::temp_dir().display(),
        prefix,
        std::process::id(),
        nonce
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn open_native_storage(test_name: &str) -> Arc<dyn UpdatesStorage> {
    let db_path = unique_test_db_path(test_name);
    Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open native updates storage"))
}

#[cfg(not(target_arch = "wasm32"))]
fn open_native_storage_with_app_id(test_name: &str, app_id: i64) -> Arc<dyn UpdatesStorage> {
    let db_path = unique_test_db_path(test_name);
    Arc::new(
        RusqliteUpdatesStorage::open_with_app_id(db_path.as_str(), app_id)
            .expect("open native updates storage"),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn open_redb_storage(test_name: &str) -> Arc<dyn UpdatesStorage> {
    let redb_path = unique_test_db_path(test_name).replace(".db", ".redb");
    Arc::new(
        RedbUpdatesStorage::open_with_app_id(redb_path.as_str(), 0)
            .expect("open redb updates storage"),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn open_redb_storage_with_app_id(test_name: &str, app_id: i64) -> Arc<dyn UpdatesStorage> {
    let redb_path = unique_test_db_path(test_name).replace(".db", ".redb");
    Arc::new(
        RedbUpdatesStorage::open_with_app_id(redb_path.as_str(), app_id)
            .expect("open redb updates storage"),
    )
}

fn p95_micros(samples: &mut [u128]) -> u128 {
    samples.sort_unstable();
    let index = ((samples.len() * 95).saturating_add(99) / 100).saturating_sub(1);
    samples[index.min(samples.len().saturating_sub(1))]
}

#[cfg(not(target_arch = "wasm32"))]
fn now_micros() -> u128 {
    use std::time::SystemTime;

    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time")
        .as_micros()
}

#[cfg(target_arch = "wasm32")]
fn now_micros() -> u128 {
    (js_sys::Date::now() * 1_000.0) as u128
}

#[cfg(target_arch = "wasm32")]
async fn open_wasm_storage(test_name: &str) -> Arc<dyn UpdatesStorage> {
    Arc::new(
        WasmUpdatesStorage::open(test_name)
            .await
            .expect("open wasm updates storage"),
    )
}

#[cfg(target_arch = "wasm32")]
async fn open_wasm_storage_with_app_id(test_name: &str, app_id: i64) -> Arc<dyn UpdatesStorage> {
    Arc::new(
        WasmUpdatesStorage::open_with_app_id(test_name, app_id)
            .await
            .expect("open wasm updates storage"),
    )
}

fn sample_message(peer_type: i32, peer_id: i64, message_id: i64, text: &str) -> LocalMessage {
    LocalMessage {
        app_id: 0,
        message_id,
        peer_type,
        peer_id,
        from_id_type: 1,
        from_id: peer_id,
        date: 1_700_000_000 + message_id,
        message_text: Some(text.to_string()),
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
        created_at: 1_700_000_000 + message_id,
    }
}

fn sample_dialog(
    peer_type: i32,
    peer_id: i64,
    folder_id: i32,
    top_message: i64,
    pinned_order: i32,
    updated_at: i64,
) -> LocalDialog {
    LocalDialog {
        app_id: 0,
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

#[cfg(not(target_arch = "wasm32"))]
async fn seed_dialogs_for_performance_contract(
    storage: Arc<dyn UpdatesStorage>,
    app_id: i64,
    dialog_count: usize,
) {
    for index in 0..dialog_count {
        let peer_type = (index % 3 + 1) as i32;
        let peer_id = 10_000 + index as i64;
        let folder_id = if index % 4 == 0 { 1 } else { 0 };
        let updated_at = 1_700_100_000 + index as i64;
        let pinned_order = if index < 12 { 10_000 - index as i32 } else { 0 };
        let mut dialog = sample_dialog(
            peer_type,
            peer_id,
            folder_id,
            100_000 + index as i64,
            pinned_order,
            updated_at,
        );
        dialog.app_id = app_id;
        storage
            .upsert_dialog(&dialog)
            .await
            .expect("seed performance dialog");
    }
}

#[cfg(target_arch = "wasm32")]
async fn seed_dialogs_for_performance_contract(
    storage: Arc<dyn UpdatesStorage>,
    app_id: i64,
    dialog_count: usize,
) {
    for index in 0..dialog_count {
        let peer_type = (index % 3 + 1) as i32;
        let peer_id = 10_000 + index as i64;
        let folder_id = if index % 4 == 0 { 1 } else { 0 };
        let updated_at = 1_700_100_000 + index as i64;
        let pinned_order = if index < 12 { 10_000 - index as i32 } else { 0 };
        let mut dialog = sample_dialog(
            peer_type,
            peer_id,
            folder_id,
            100_000 + index as i64,
            pinned_order,
            updated_at,
        );
        dialog.app_id = app_id;
        storage
            .upsert_dialog(&dialog)
            .await
            .expect("seed performance dialog");
    }
}

async fn assert_updates_state_and_channel_pts_contract(storage: Arc<dyn UpdatesStorage>) {
    let state = LocalUpdatesState {
        app_id: 0,
        pts: 11,
        qts: 22,
        date: 33,
        seq: 44,
    };

    storage
        .save_updates_state(&state)
        .await
        .expect("save updates state");
    storage
        .save_channel_pts(9001, 77)
        .await
        .expect("save channel pts");

    let loaded = storage
        .get_updates_state()
        .await
        .expect("load updates state");
    assert_eq!(loaded.pts, 11);
    assert_eq!(loaded.qts, 22);
    assert_eq!(loaded.date, 33);
    assert_eq!(loaded.seq, 44);
    assert_eq!(
        storage
            .get_channel_pts(9001)
            .await
            .expect("load channel pts"),
        77
    );
}

async fn assert_dialogs_are_sorted_by_commercial_list_order(
    storage: Arc<dyn UpdatesStorage>,
    expected_app_id: i64,
) {
    storage
        .upsert_dialog(&sample_dialog(1, 5101, 0, 51, 0, 1_700_000_300))
        .await
        .expect("upsert newest unpinned dialog");
    storage
        .upsert_dialog(&sample_dialog(2, 5102, 0, 52, 10, 1_700_000_100))
        .await
        .expect("upsert pinned dialog");
    storage
        .upsert_dialog(&sample_dialog(3, 5103, 0, 53, 0, 1_700_000_200))
        .await
        .expect("upsert older unpinned dialog");
    storage
        .upsert_dialog(&sample_dialog(1, 5104, 1, 54, 100, 1_700_000_400))
        .await
        .expect("upsert other-folder dialog");

    let dialogs = storage.get_dialogs(0, 10, 0).await.expect("load dialogs");
    assert!(dialogs
        .iter()
        .all(|dialog| dialog.app_id == expected_app_id));
    let order: Vec<(i32, i64)> = dialogs
        .into_iter()
        .map(|dialog| (dialog.peer_type, dialog.peer_id))
        .collect();
    assert_eq!(order, vec![(2, 5102), (1, 5101), (3, 5103)]);
}

async fn assert_upsert_dialog_overwrites_input_app_id_contract(
    storage: Arc<dyn UpdatesStorage>,
    expected_app_id: i64,
) {
    let mut dialog = sample_dialog(1, 5151, 0, 99, 0, 1_700_000_500);
    dialog.app_id = 0;
    storage
        .upsert_dialog(&dialog)
        .await
        .expect("upsert dialog with stale app_id");

    let stored = storage
        .get_dialog(1, 5151)
        .await
        .expect("load dialog")
        .expect("dialog exists");
    assert_eq!(stored.app_id, expected_app_id);

    let mut foreign_dialog = sample_dialog(1, 5152, 0, 100, 0, 1_700_000_501);
    foreign_dialog.app_id = expected_app_id + 999;
    storage
        .upsert_dialog(&foreign_dialog)
        .await
        .expect("upsert dialog with foreign app_id");

    let stored_foreign = storage
        .get_dialog(1, 5152)
        .await
        .expect("load foreign dialog")
        .expect("foreign dialog exists");
    assert_eq!(stored_foreign.app_id, expected_app_id);
}

async fn assert_delete_messages_recomputes_dialog_snapshot_contract(
    storage: Arc<dyn UpdatesStorage>,
    expected_app_id: i64,
) {
    let peer_type = 1;
    let peer_id = 5201;
    let read_inbox_max = 10;
    let message_10 = sample_message(peer_type, peer_id, 10, "read message");
    let message_20 = sample_message(peer_type, peer_id, 20, "remaining unread message");
    let message_30 = sample_message(peer_type, peer_id, 30, "deleted top unread message");

    storage
        .upsert_messages(&[message_10.clone(), message_20.clone(), message_30])
        .await
        .expect("upsert dialog messages");

    let mut dialog = sample_dialog(peer_type, peer_id, 0, 30, 0, 1_700_000_000 + 30);
    dialog.read_inbox_max = read_inbox_max;
    dialog.unread_count = 2;
    storage
        .upsert_dialog(&dialog)
        .await
        .expect("upsert dialog snapshot");

    storage
        .delete_messages(peer_type, peer_id, &[30])
        .await
        .expect("delete top message");
    let dialog = storage
        .get_dialog(peer_type, peer_id)
        .await
        .expect("load dialog after top delete")
        .expect("dialog is retained after top delete");
    assert_eq!(dialog.app_id, expected_app_id);
    assert_eq!(dialog.top_message, 20);
    assert_eq!(dialog.updated_at, message_20.date);
    assert_eq!(dialog.unread_count, 1);

    storage
        .delete_messages(peer_type, peer_id, &[20, 10])
        .await
        .expect("delete remaining messages");
    let dialog = storage
        .get_dialog(peer_type, peer_id)
        .await
        .expect("load dialog after final delete")
        .expect("dialog is retained after final delete");
    assert_eq!(dialog.app_id, expected_app_id);
    assert_eq!(dialog.top_message, 0);
    assert_eq!(dialog.updated_at, 0);
    assert_eq!(dialog.unread_count, 0);
}

async fn assert_messages_lookup_and_delete_contract(storage: Arc<dyn UpdatesStorage>) {
    storage
        .upsert_messages(&[
            sample_message(1, 5101, 1001, "msg-1"),
            sample_message(1, 5101, 1002, "msg-2"),
            sample_message(3, 6101, 2001, "msg-3"),
        ])
        .await
        .expect("upsert messages");

    assert!(storage
        .message_exists(1, 5101, 1001)
        .await
        .expect("message 1001 exists"));
    assert_eq!(
        storage
            .get_max_message_id(1, 5101)
            .await
            .expect("get max message id"),
        Some(1002)
    );

    let mut coords = storage
        .lookup_message_coords_by_ids(&[1002, 2001])
        .await
        .expect("lookup message coords");
    coords.sort_by(|a, b| a.2.cmp(&b.2));
    assert_eq!(coords, vec![(1, 5101, 1002), (3, 6101, 2001)]);

    storage
        .delete_messages(1, 5101, &[1001])
        .await
        .expect("delete one message");
    assert!(!storage
        .message_exists(1, 5101, 1001)
        .await
        .expect("message 1001 removed"));

    storage
        .delete_messages_by_peer(1, 5101)
        .await
        .expect("delete messages by peer");
    assert!(!storage
        .message_exists(1, 5101, 1002)
        .await
        .expect("peer messages removed"));
}

async fn assert_holes_contract(storage: Arc<dyn UpdatesStorage>) {
    storage
        .create_first_holes(1, 7001, 120)
        .await
        .expect("create first holes");
    assert!(storage
        .has_holes(1, 7001)
        .await
        .expect("holes should exist"));

    storage
        .close_holes_in_table(1, 7001, 1, 120)
        .await
        .expect("close full range");
    assert!(!storage
        .has_holes(1, 7001)
        .await
        .expect("holes should be closed"));

    storage
        .create_first_holes(1, 7001, 80)
        .await
        .expect("recreate holes");
    storage
        .delete_all_holes_global()
        .await
        .expect("delete all holes globally");
    assert!(!storage
        .has_holes(1, 7001)
        .await
        .expect("holes should be cleared globally"));
}

fn hole_ranges(holes: Vec<MessageHole>) -> Vec<(i64, i64)> {
    holes
        .into_iter()
        .map(|hole| (hole.hole_start, hole.hole_end))
        .collect()
}

async fn assert_message_hole_boundary_contract(storage: Arc<dyn UpdatesStorage>) {
    storage
        .create_first_holes(1, 7101, 100)
        .await
        .expect("create initial hole");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7101).await.expect("load initial hole")),
        vec![(1, 99)],
        "initial message holes use closed interval [1, top_message_id - 1]",
    );

    storage
        .create_first_holes(1, 7101, 150)
        .await
        .expect("repeat initial hole");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7101).await.expect("load repeat hole")),
        vec![(1, 99)],
        "repeat initialization must not widen or overlap existing holes",
    );

    storage
        .delete_all_holes(1, 7101)
        .await
        .expect("clear repeated hole case");

    storage
        .create_first_holes(1, 7102, 100)
        .await
        .expect("create full-cover hole");
    storage
        .close_holes_in_table(1, 7102, 1, 99)
        .await
        .expect("close full-cover hole");
    assert!(
        storage
            .get_holes(1, 7102)
            .await
            .expect("load full-cover holes")
            .is_empty(),
        "full-cover close must remove the hole",
    );

    storage
        .create_first_holes(1, 7103, 100)
        .await
        .expect("create left-trim hole");
    storage
        .close_holes_in_table(1, 7103, 1, 20)
        .await
        .expect("close left side");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7103).await.expect("load left trim")),
        vec![(21, 99)],
        "left trim must keep the right residual interval",
    );

    storage
        .create_first_holes(1, 7104, 100)
        .await
        .expect("create right-trim hole");
    storage
        .close_holes_in_table(1, 7104, 80, 99)
        .await
        .expect("close right side");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7104).await.expect("load right trim")),
        vec![(1, 79)],
        "right trim must keep the left residual interval",
    );

    storage
        .create_first_holes(1, 7105, 100)
        .await
        .expect("create split hole");
    storage
        .close_holes_in_table(1, 7105, 40, 60)
        .await
        .expect("close middle");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7105).await.expect("load split")),
        vec![(1, 39), (61, 99)],
        "middle close must split the hole into two residual intervals",
    );

    storage
        .create_first_holes(1, 7106, 100)
        .await
        .expect("create non-overlap hole");
    storage
        .close_holes_in_table(1, 7106, 120, 130)
        .await
        .expect("close non-overlap range");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7106).await.expect("load non-overlap")),
        vec![(1, 99)],
        "non-overlapping close must keep the hole unchanged",
    );

    storage
        .create_first_holes(1, 7107, 100)
        .await
        .expect("create done hole");
    storage
        .done_holes_in_table(1, 7107, 60)
        .await
        .expect("mark empty history range done");
    assert_eq!(
        hole_ranges(storage.get_holes(1, 7107).await.expect("load done trim")),
        vec![(61, 99)],
        "empty history done must remove max_id and older ids while retaining newer residual holes",
    );

    storage
        .done_holes_in_table(1, 7107, 99)
        .await
        .expect("finish done residual hole");
    assert!(
        storage
            .get_holes(1, 7107)
            .await
            .expect("load finished done hole")
            .is_empty(),
        "done through the hole end must remove the residual interval",
    );
}

async fn assert_pending_requests_status_flow_contract(storage: Arc<dyn UpdatesStorage>) {
    let request_id = storage
        .insert_pending_request(3001, "messages.sendMessage", &[9, 9], 10, None)
        .await
        .expect("insert pending request");

    let requests = storage
        .get_pending_requests()
        .await
        .expect("get pending requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].local_request_id, request_id);
    assert_eq!(requests[0].status, PendingRequestStatus::Pending);

    storage
        .update_pending_status(request_id, PendingRequestStatus::Sending as i32)
        .await
        .expect("mark sending");
    storage
        .reset_sending_requests_to_pending()
        .await
        .expect("reset sending to pending");
    let requests = storage
        .get_pending_requests()
        .await
        .expect("reload pending requests");
    assert_eq!(requests[0].status, PendingRequestStatus::Pending);

    storage
        .update_pending_status(request_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");
    let requests = storage
        .get_pending_requests()
        .await
        .expect("reload failed request");
    assert_eq!(requests[0].status, PendingRequestStatus::Failed);
    assert_eq!(requests[0].retry_count, 1);

    storage
        .update_pending_status(request_id, PendingRequestStatus::Expired as i32)
        .await
        .expect("mark expired");
    let requests = storage
        .get_pending_requests()
        .await
        .expect("reload expired request");
    assert_eq!(requests[0].status, PendingRequestStatus::Expired);

    storage
        .delete_pending_request(request_id)
        .await
        .expect("delete pending request");
    assert!(storage
        .get_pending_requests()
        .await
        .expect("pending requests should be empty")
        .is_empty());
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn updates_state_and_channel_pts_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_updates_state_and_channel_pts_contract(open_native_storage("state_and_pts_native"))
            .await;
        assert_updates_state_and_channel_pts_contract(open_redb_storage("state_and_pts_redb"))
            .await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_updates_state_and_channel_pts_contract(open_wasm_storage("state_and_pts").await)
            .await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn messages_lookup_and_delete_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_messages_lookup_and_delete_contract(open_native_storage("messages_native")).await;
        assert_messages_lookup_and_delete_contract(open_redb_storage("messages_redb")).await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_messages_lookup_and_delete_contract(open_wasm_storage("messages").await).await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn dialogs_commercial_list_order_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_dialogs_are_sorted_by_commercial_list_order(
            open_native_storage_with_app_id("dialogs_order_native", 1001),
            1001,
        )
        .await;
        assert_dialogs_are_sorted_by_commercial_list_order(
            open_redb_storage_with_app_id("dialogs_order_redb", 1001),
            1001,
        )
        .await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_dialogs_are_sorted_by_commercial_list_order(
            open_wasm_storage_with_app_id("dialogs_order", 1001).await,
            1001,
        )
        .await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn upsert_dialog_overwrites_input_app_id_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_upsert_dialog_overwrites_input_app_id_contract(
            open_native_storage_with_app_id("dialog_app_id_native", 2026),
            2026,
        )
        .await;
        assert_upsert_dialog_overwrites_input_app_id_contract(
            open_redb_storage_with_app_id("dialog_app_id_redb", 2026),
            2026,
        )
        .await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_upsert_dialog_overwrites_input_app_id_contract(
            open_wasm_storage_with_app_id("dialog_app_id", 2026).await,
            2026,
        )
        .await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn delete_messages_recomputes_dialog_snapshot_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_delete_messages_recomputes_dialog_snapshot_contract(
            open_native_storage_with_app_id("delete_recompute_native", 1001),
            1001,
        )
        .await;
        assert_delete_messages_recomputes_dialog_snapshot_contract(
            open_redb_storage_with_app_id("delete_recompute_redb", 1001),
            1001,
        )
        .await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_delete_messages_recomputes_dialog_snapshot_contract(
            open_wasm_storage_with_app_id("delete_recompute", 1001).await,
            1001,
        )
        .await;
    }
}

/// Exact group points and their invalidation remain isolated from a same-ID private history.
async fn assert_group_history_scope(storage: &dyn UpdatesStorage) {
    use crate::wire2_config::EnvelopeSyncScope;

    let scope = EnvelopeSyncScope {
        app_id: storage.app_id(),
        account_ref: "group-test-account".into(),
        device_ref: "group-test-device".into(),
    };
    let other_device = EnvelopeSyncScope {
        device_ref: "group-other-device".into(),
        ..scope.clone()
    };
    let id = i64::MAX;
    let pos = id - 2;
    for (owner, key, label) in [
        (&scope, id, &b"private"[..]),
        (&scope, -id, &b"group"[..]),
        (&scope, -17, &b"second group"[..]),
        (&other_device, -id, &b"other device"[..]),
    ] {
        storage
            .save_envelope_history_record(owner, key, pos, label)
            .await
            .unwrap();
    }
    let mut groups = storage.envelope_group_history_ids(&scope).await.unwrap();
    groups.sort_unstable();
    assert_eq!(groups, [17, id]);
    storage
        .delete_envelope_group_history(&scope, id)
        .await
        .unwrap();
    for (owner, key, expected) in [
        (&scope, id, vec![b"private".to_vec()]),
        (&scope, -id, vec![]),
        (&scope, -17, vec![b"second group".to_vec()]),
        (&other_device, -id, vec![b"other device".to_vec()]),
    ] {
        assert_eq!(
            storage
                .read_envelope_history_records(owner, key, pos..=pos, 1, true)
                .await
                .unwrap(),
            expected,
        );
    }
    assert_eq!(
        storage.envelope_group_history_ids(&scope).await.unwrap(),
        [17]
    );
}

/// Applies the group cache contract to each platform's active storage implementation.
#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn scoped_group_history_keys_and_deletion_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_group_history_scope(
            open_native_storage_with_app_id("group_scope_sqlite", 91).as_ref(),
        )
        .await;
        assert_group_history_scope(open_redb_storage_with_app_id("group_scope_redb", 91).as_ref())
            .await;
    }
    #[cfg(target_arch = "wasm32")]
    assert_group_history_scope(
        open_wasm_storage_with_app_id("group_scope", 91)
            .await
            .as_ref(),
    )
    .await;
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn holes_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_holes_contract(open_native_storage("holes_native")).await;
        assert_holes_contract(open_redb_storage("holes_redb")).await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_holes_contract(open_wasm_storage("holes").await).await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn message_hole_boundary_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_message_hole_boundary_contract(open_native_storage("hole_boundary_native")).await;
        assert_message_hole_boundary_contract(open_redb_storage("hole_boundary_redb")).await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_message_hole_boundary_contract(open_wasm_storage("hole_boundary").await).await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), tokio::test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
async fn pending_requests_status_flow_contract() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert_pending_requests_status_flow_contract(open_native_storage(
            "pending_requests_native",
        ))
        .await;
        assert_pending_requests_status_flow_contract(open_redb_storage("pending_requests_redb"))
            .await;
    }

    #[cfg(target_arch = "wasm32")]
    {
        assert_pending_requests_status_flow_contract(open_wasm_storage("pending_requests").await)
            .await;
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn native_get_dialogs_50_p95_under_10ms_contract() {
    let storage = open_native_storage_with_app_id("dialogs_p95_native", 1001);
    seed_dialogs_for_performance_contract(storage.clone(), 1001, 1000).await;

    for _ in 0..8 {
        let dialogs = storage
            .get_dialogs(0, 50, 0)
            .await
            .expect("warm up dialog page");
        assert_eq!(dialogs.len(), 50);
    }

    let mut samples = Vec::with_capacity(48);
    for _ in 0..48 {
        let started = now_micros();
        let dialogs = storage
            .get_dialogs(0, 50, 0)
            .await
            .expect("load dialog page");
        assert_eq!(dialogs.len(), 50);
        samples.push(now_micros().saturating_sub(started));
    }

    let p95 = p95_micros(samples.as_mut_slice());
    assert!(
        p95 < 10_000,
        "native get_dialogs(50) p95 {}us exceeded target 10_000us; samples={:?}",
        p95,
        samples
    );
    eprintln!(
        "native get_dialogs(50) p95={}us over {} samples",
        p95,
        samples.len()
    );
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test::wasm_bindgen_test]
async fn wasm_browser_get_dialogs_50_p95_under_30ms_contract() {
    let storage = open_wasm_storage_with_app_id("dialogs_p95_wasm", 1001).await;
    seed_dialogs_for_performance_contract(storage.clone(), 1001, 1000).await;

    for _ in 0..8 {
        let dialogs = storage
            .get_dialogs(0, 50, 0)
            .await
            .expect("warm up dialog page");
        assert_eq!(dialogs.len(), 50);
    }

    let mut samples = Vec::with_capacity(48);
    for _ in 0..48 {
        let started = now_micros();
        let dialogs = storage
            .get_dialogs(0, 50, 0)
            .await
            .expect("load dialog page");
        assert_eq!(dialogs.len(), 50);
        samples.push(now_micros().saturating_sub(started));
    }

    let p95 = p95_micros(samples.as_mut_slice());
    assert!(
        p95 < 30_000,
        "wasm get_dialogs(50) p95 {}us exceeded target 30_000us; samples={:?}",
        p95,
        samples
    );
    eprintln!(
        "wasm get_dialogs(50) p95={}us over {} samples",
        p95,
        samples.len()
    );
}
