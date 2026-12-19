#![cfg(all(target_arch = "wasm32", feature = "im", feature = "sqlite"))]

use im_protocol::protocol::{
    peer, uk_message, uk_updates, updates_difference, updates_state, ApiMethodId, DialogItem,
    DialogPinnedState, MessageCtor, Peer, PeerUserCtor, StateEntry, UkMessage, UkUpdates,
    UpdateShortMessageCtor, UpdatesDifference, UpdatesDifferenceCtor, UpdatesGetDifferenceResponse,
    UpdatesState, UpdatesStateCtor,
};
use mp_sdk_core::group_channel_session::SessionRpcTransport;
use mp_sdk_core::updates::storage::UpdatesWriteBatch;
use mp_sdk_core::updates::wasm_storage::WasmUpdatesStorage;
use mp_sdk_core::updates::{
    EnvelopeDialogRecord, LocalUpdatesState, UpdatesConfig, UpdatesStorage, UpdatesSyncManager,
};
use mp_sdk_core::wire2_config::EnvelopeSyncScope;
use prost::Message;
use sqlite_wasm_rs as sqlite;
use std::ffi::CString;
use std::sync::Arc;
use wasm_bindgen_test::wasm_bindgen_test;

struct LegacyDb(*mut sqlite::sqlite3);

impl Drop for LegacyDb {
    /// Closes the fixture connection after the SDK has reopened the snapshot.
    fn drop(&mut self) {
        unsafe { sqlite::sqlite3_close(self.0) };
    }
}

/// Opens a fixture connection to the same database as the SDK.
fn open_fixture_db(name: &str) -> LegacyDb {
    let name = CString::new(name).unwrap();
    let mut db = LegacyDb(std::ptr::null_mut());
    assert_eq!(
        unsafe {
            sqlite::sqlite3_open_v2(
                name.as_ptr(),
                &mut db.0,
                sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
                std::ptr::null(),
            )
        },
        sqlite::SQLITE_OK,
    );
    db
}

/// Executes fixture SQL on a separate connection.
fn execute_sql(db: &LegacyDb, sql: &str) {
    let sql = CString::new(sql).unwrap();
    assert_eq!(
        unsafe {
            sqlite::sqlite3_exec(
                db.0,
                sql.as_ptr(),
                None,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        sqlite::SQLITE_OK,
    );
}

/// Seeds the previous WASM SQLite table using its original bincode layout.
fn seed_legacy_snapshot(name: &str) -> LegacyDb {
    let db = open_fixture_db(name);
    let cursor = (0_i64, 11_i32, 12_i32, 13_i32, 14_i32);
    let channel_pts = [(301_i64, 77_i32)]
        .into_iter()
        .collect::<std::collections::HashMap<_, _>>();
    // The nine following maps and vectors were empty in this snapshot.
    let empty_collections = [0_u64; 9];
    let blob = bincode::serialize(&(
        cursor,
        channel_pts,
        empty_collections,
        0_i64,
        3_i32,
        Option::<i64>::None,
    ))
    .unwrap();
    execute_sql(
        &db,
        &format!(
            "CREATE TABLE wasm_updates_snapshot (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           state_blob BLOB NOT NULL,
           updated_at INTEGER NOT NULL DEFAULT 0
         );
         INSERT INTO wasm_updates_snapshot (id, state_blob) VALUES (1, X'{}');",
            hex::encode(blob)
        ),
    );
    db
}

/// Provides an identical plaintext page to the initial difference and its retry.
struct PlainDifferenceRpc(Vec<u8>);

/// Emits an expired SEQ position and models loss of the connection during recovery.
struct InterruptedWire2ResetRpc {
    scope: EnvelopeSyncScope,
}

#[async_trait::async_trait(?Send)]
impl SessionRpcTransport for InterruptedWire2ResetRpc {
    /// Exposes the negotiated capability for this scoped fixture.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == im_protocol::wire2::control::MESSAGE_ENVELOPE_V2
    }

    /// Reuses the authenticated fixture identity throughout recovery.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(self.scope.clone())
    }

    /// The reset flow only uses request-response calls.
    async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        unreachable!("reset must await responses")
    }

    /// Returns a valid expiry envelope followed by a failed baseline request.
    async fn call_with_response(
        &self,
        method_id: i32,
        _payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        use im_protocol::protocol::{SyncState, UpdatesDifferenceTooLongCtor};

        if method_id == ApiMethodId::ApiUpdatesGetstate as i32 {
            return Err(mp_sdk_core::errors::SdkError::NotConnected(
                "fixture disconnected before baseline".into(),
            ));
        }
        assert_eq!(method_id, ApiMethodId::ApiUpdatesGetdifference as i32);
        let state = SyncState {
            pts: 25,
            seq: 30,
            qts: 18,
            date: 100,
            ..Default::default()
        };
        Ok(UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifferenceTooLong(
                    UpdatesDifferenceTooLongCtor {
                        pts: 25,
                        seq_too_long: true,
                        state: Some(state.clone()),
                        ..Default::default()
                    },
                )),
            }),
            sync_state: Some(state),
        }
        .encode_to_vec())
    }
}

/// A reset commits history deletion and its pending phase in the same WASM SQLite snapshot.
#[wasm_bindgen_test]
async fn should_persist_wasm_history_invalidation_across_baseline_failure() {
    let name = "mp-wasm-history-reset.db";
    let scope = EnvelopeSyncScope {
        app_id: 91,
        account_ref: "test-account".into(),
        device_ref: "first".into(),
    };
    let other = EnvelopeSyncScope {
        device_ref: "other".into(),
        ..scope.clone()
    };
    let cursor = LocalUpdatesState {
        app_id: 91,
        pts: 2,
        seq: 3,
        qts: (1 << 53) + 1,
        date: 90,
    };
    let store = Arc::new(WasmUpdatesStorage::open_sync_with_app_id(name, 91).unwrap());
    store
        .save_envelope_sync_state(&scope, &cursor)
        .await
        .unwrap();
    store
        .save_envelope_dialog_record(&scope, 0, &EnvelopeDialogRecord::default())
        .await
        .unwrap();
    store
        .save_envelope_history_record(&scope, 1001, 9, b"expired range")
        .await
        .unwrap();
    store
        .save_envelope_history_record(&other, 1001, 9, b"independent range")
        .await
        .unwrap();
    store.save_channel_pts(2002, 18).await.unwrap();
    let manager = UpdatesSyncManager::new(
        store.clone(),
        Arc::new(InterruptedWire2ResetRpc {
            scope: scope.clone(),
        }),
        UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    );
    assert!(matches!(
        manager.trigger_get_difference().await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::NotConnected(_),
            ..
        })
    ));
    drop(manager);
    drop(store);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, 91).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(LocalUpdatesState {
            app_id: 91,
            qts: cursor.qts,
            ..Default::default()
        })
    );
    let pending = reopened
        .get_envelope_dialog_record(&scope, 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        pending.phase,
        mp_sdk_core::updates::EnvelopeSnapshotPhase::AwaitingBaseline as i32
    );
    assert_eq!(pending.generation, 1);
    assert!(reopened
        .read_envelope_history_records(&scope, 1001, 9..=9, 1, true)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        reopened
            .read_envelope_history_records(&other, 1001, 9..=9, 1, true)
            .await
            .unwrap(),
        [b"independent range"]
    );
    assert_eq!(reopened.get_channel_pts(2002).await.unwrap(), 18);
}

#[async_trait::async_trait(?Send)]
impl SessionRpcTransport for PlainDifferenceRpc {
    /// This test only uses the request-response difference method.
    async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        unreachable!("plain difference must use request-response RPC");
    }

    /// Delivers the fixture page to the real updates manager.
    async fn call_with_response(
        &self,
        method_id: i32,
        _payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        assert_eq!(method_id, ApiMethodId::ApiUpdatesGetdifference as i32);
        Ok(self.0.clone())
    }
}

/// Creates a normal account-difference response with a single incoming message.
fn plain_difference_page() -> Vec<u8> {
    let peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: 8801,
            ..Default::default()
        })),
    };
    UpdatesGetDifferenceResponse {
        result: Some(UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    new_messages: vec![UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 601,
                            from_id: Some(peer.clone()),
                            peer_id: Some(peer),
                            message: "welcome".into(),
                            date: 123,
                            ..Default::default()
                        })),
                    }],
                    state: Some(UpdatesState {
                        kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                            pts: 2,
                            date: 123,
                            seq: 7,
                            ..Default::default()
                        })),
                    }),
                    ..Default::default()
                },
            )),
        }),
        ..Default::default()
    }
    .encode_to_vec()
}

/// Rejects the snapshot with the new PTS and verifies memory and disk remain at the previous page.
#[wasm_bindgen_test]
async fn should_rollback_a_wasm_plain_difference_when_snapshot_write_fails() {
    let name = "mp-wasm-plain-difference-test.db";
    let control = open_fixture_db(name);
    let storage = Arc::new(WasmUpdatesStorage::open_sync(name).unwrap());
    storage
        .save_updates_state(&LocalUpdatesState {
            pts: 1,
            date: 122,
            seq: 6,
            ..Default::default()
        })
        .await
        .unwrap();
    let manager = UpdatesSyncManager::new(
        storage.clone(),
        Arc::new(PlainDifferenceRpc(plain_difference_page())),
        UpdatesConfig {
            reconnect_get_difference: false,
            ..Default::default()
        },
    );
    manager.initialize().await.unwrap();
    reject_pts_two(&control);

    let error = manager.trigger_get_difference().await.unwrap_err();
    assert!(
        error.to_string().contains("injected snapshot failure"),
        "{error}"
    );
    assert_eq!(manager.state_snapshot().pts, 1);
    assert_eq!(storage.get_updates_state().await.unwrap().pts, 1);
    assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
    let reopened = WasmUpdatesStorage::open_sync(name).unwrap();
    assert_eq!(reopened.get_updates_state().await.unwrap().pts, 1);
    assert!(!reopened.message_exists(1, 8801, 601).await.unwrap());
    drop(reopened);

    execute_sql(&control, "DROP TRIGGER reject_cursor");
    manager.trigger_get_difference().await.unwrap();
    let reopened = WasmUpdatesStorage::open_sync(name).unwrap();
    assert_eq!(reopened.get_updates_state().await.unwrap().pts, 2);
    assert!(reopened.message_exists(1, 8801, 601).await.unwrap());
    let dialog = reopened.get_dialog(1, 8801).await.unwrap().unwrap();
    assert_eq!((dialog.top_message, dialog.unread_count), (601, 1));
}

/// Rejects snapshots whose encoded account PTS is 2.
fn reject_pts_two(control: &LegacyDb) {
    execute_sql(
        control,
        "CREATE TRIGGER reject_cursor BEFORE UPDATE ON wasm_updates_snapshot
         WHEN hex(substr(NEW.state_blob, 9, 8)) = '0200000000000000'
         BEGIN SELECT RAISE(ABORT, 'injected snapshot failure'); END;",
    );
}

/// A rejected live snapshot leaves both the app's current position and its reopened cache intact.
#[wasm_bindgen_test]
async fn should_rollback_a_wasm_live_packet_when_snapshot_write_fails() {
    let name = "mp-wasm-plain-live-test.db";
    let control = open_fixture_db(name);
    let storage = Arc::new(WasmUpdatesStorage::open_sync(name).unwrap());
    storage
        .save_updates_state(&LocalUpdatesState {
            pts: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let manager = UpdatesSyncManager::new(
        storage.clone(),
        Arc::new(PlainDifferenceRpc(plain_difference_page())),
        UpdatesConfig {
            reconnect_get_difference: false,
            ..Default::default()
        },
    );
    manager.initialize().await.unwrap();
    reject_pts_two(&control);
    let push = UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShortMessage(
            UpdateShortMessageCtor {
                id: 601,
                user_id: 8801,
                message: "welcome".into(),
                pts: 2,
                pts_count: 1,
                date: 123,
                ..Default::default()
            },
        )),
    };

    let error = manager.handle_updates(&push).await.unwrap_err();
    assert!(
        error.to_string().contains("injected snapshot failure"),
        "{error}"
    );
    assert_eq!(manager.state_snapshot().pts, 1);
    assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
    let reopened = WasmUpdatesStorage::open_sync(name).unwrap();
    assert_eq!(reopened.get_updates_state().await.unwrap().pts, 1);
    assert!(!reopened.message_exists(1, 8801, 601).await.unwrap());
    drop(reopened);

    execute_sql(&control, "DROP TRIGGER reject_cursor");
    manager.handle_updates(&push).await.unwrap();
    let reopened = WasmUpdatesStorage::open_sync(name).unwrap();
    assert_eq!(reopened.get_updates_state().await.unwrap().pts, 2);
    assert!(reopened.message_exists(1, 8801, 601).await.unwrap());
    assert_eq!(
        reopened
            .get_dialog(1, 8801)
            .await
            .unwrap()
            .unwrap()
            .top_message,
        601
    );
}

/// The upgraded account cursor and the surrounding legacy snapshot can both be reopened.
#[wasm_bindgen_test]
async fn should_upgrade_a_wasm_sqlite_snapshot_when_saving_full_width_positions() {
    let name = "mp-wasm-cursor-format-test.db";
    let _db = seed_legacy_snapshot(name);
    let storage = WasmUpdatesStorage::open_sync(name).expect("open prior WASM snapshot encoding");
    let legacy = storage.get_updates_state().await.unwrap();
    assert_eq!(
        (legacy.pts, legacy.qts, legacy.date, legacy.seq),
        (11, 12, 13, 14)
    );
    assert_eq!(storage.get_channel_pts(301).await.unwrap(), 77);

    let wide = LocalUpdatesState {
        pts: i64::from(i32::MAX) + 7,
        qts: (1_i64 << 53) + 1,
        date: i64::from(i32::MAX) + 19,
        seq: i64::MAX - 1,
        ..legacy
    };
    storage.save_updates_state(&wide).await.unwrap();
    drop(storage);

    let reopened = WasmUpdatesStorage::open_sync(name).unwrap();
    let restored = reopened.get_updates_state().await.unwrap();
    assert_eq!(
        (restored.pts, restored.qts, restored.date, restored.seq),
        (wide.pts, wide.qts, wide.date, wide.seq)
    );
    assert_eq!(reopened.get_channel_pts(301).await.unwrap(), 77);
}

/// Reopens the original wide-cursor encoding and preserves both device cursors in the new snapshot.
#[wasm_bindgen_test]
async fn should_reopen_a_wasm_snapshot_with_independent_device_cursors() {
    let name = "mp-wasm-device-cursor-test.db";
    let app_id = 91;
    let scoped_name = "mp-wasm-device-cursor-test.db.app_91";
    let control = open_fixture_db(scoped_name);
    let legacy = LocalUpdatesState {
        app_id,
        pts: i64::from(i32::MAX) + 6,
        qts: (1_i64 << 53) + 13,
        seq: 7,
        date: 8,
    };
    let bytes = bincode::serialize(&(
        legacy,
        [(301_i64, 42_i32)]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>(),
        [0_u64; 9],
        0_i64,
        3_i32,
        Option::<i64>::None,
    ))
    .unwrap();
    execute_sql(&control, &format!(
        "CREATE TABLE wasm_updates_snapshot (id INTEGER PRIMARY KEY, state_blob BLOB NOT NULL, updated_at INTEGER NOT NULL DEFAULT 0, state_format INTEGER NOT NULL DEFAULT 1);
         INSERT INTO wasm_updates_snapshot (id, state_blob, state_format) VALUES (1, X'{}', 2);",
        hex::encode(bytes),
    ));
    let first = EnvelopeSyncScope {
        app_id,
        account_ref: "account-1".into(),
        device_ref: "device-1".into(),
    };
    let second = EnvelopeSyncScope {
        device_ref: "device-2".into(),
        ..first.clone()
    };
    let first_state = LocalUpdatesState {
        qts: legacy.qts + 14,
        ..legacy
    };
    let second_state = LocalUpdatesState {
        qts: legacy.qts + 16,
        ..legacy
    };
    let storage = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(storage.get_updates_state().await.unwrap(), legacy);
    assert_eq!(storage.get_envelope_sync_state(&first).await.unwrap(), None);
    storage
        .save_envelope_sync_state(&first, &first_state)
        .await
        .unwrap();
    storage
        .save_envelope_sync_state(&second, &second_state)
        .await
        .unwrap();
    drop(storage);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&first).await.unwrap(),
        Some(first_state)
    );
    assert_eq!(
        reopened.get_envelope_sync_state(&second).await.unwrap(),
        Some(second_state)
    );
    assert_eq!(reopened.get_updates_state().await.unwrap(), legacy);
    assert_eq!(reopened.get_channel_pts(301).await.unwrap(), 42);
}

/// Adds a separate confirmation and retains the already applied inbox cursor across reopen.
#[wasm_bindgen_test]
async fn should_reopen_scoped_acked_qts_after_format_six_upgrade() {
    let name = "mp-wasm-inbox-v6.db";
    let app_id = 91;
    let control = open_fixture_db("mp-wasm-inbox-v6.db.app_91");
    let scope = EnvelopeSyncScope {
        app_id,
        account_ref: "account-1".into(),
        device_ref: "device-1".into(),
    };
    let cursor = LocalUpdatesState {
        app_id,
        pts: 19,
        qts: (1_i64 << 53) + 17,
        ..Default::default()
    };
    let format_six = (
        cursor,
        std::collections::HashMap::from([(scope.clone(), cursor)]),
        [0_u64; 3],
    );
    let bytes =
        bincode::serialize(&(format_six, [0_u64; 10], 0_i64, 3_i32, Option::<i64>::None)).unwrap();
    execute_sql(&control, &format!(
        "CREATE TABLE wasm_updates_snapshot (id INTEGER PRIMARY KEY, state_blob BLOB NOT NULL, updated_at INTEGER NOT NULL DEFAULT 0, state_format INTEGER NOT NULL DEFAULT 1);
         INSERT INTO wasm_updates_snapshot (id, state_blob, state_format) VALUES (1, X'{}', 6);",
        hex::encode(bytes),
    ));
    let storage = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(cursor)
    );
    assert_eq!(storage.get_envelope_acked_qts(&scope).await.unwrap(), None);
    let acked = cursor.qts - 3;
    storage
        .save_envelope_acked_qts(&scope, acked)
        .await
        .unwrap();
    storage
        .save_envelope_acked_qts(&scope, acked - 1)
        .await
        .unwrap();
    drop(storage);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(cursor)
    );
    assert_eq!(
        reopened.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(acked)
    );
    let other = EnvelopeSyncScope {
        device_ref: "device-2".into(),
        ..scope.clone()
    };
    assert_eq!(reopened.get_envelope_acked_qts(&other).await.unwrap(), None);
    let corrected = LocalUpdatesState {
        qts: acked - 1,
        ..cursor
    };
    assert!(reopened
        .try_commit_batch(&mut ResetInboxBatch {
            scope: &scope,
            cursor: corrected
        })
        .await
        .unwrap());
    drop(reopened);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(corrected)
    );
    assert_eq!(
        reopened.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(corrected.qts)
    );
    assert_eq!(reopened.get_envelope_acked_qts(&other).await.unwrap(), None);
}

/// Stages explicit replacement of the device's two positions in one snapshot transaction.
struct ResetInboxBatch<'a> {
    scope: &'a EnvelopeSyncScope,
    cursor: LocalUpdatesState,
}

#[async_trait::async_trait(?Send)]
impl UpdatesWriteBatch for ResetInboxBatch<'_> {
    /// Replaces the acknowledgment with the same lower position as the local cursor.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> mp_sdk_core::errors::Result<()> {
        storage
            .save_envelope_sync_state(self.scope, &self.cursor)
            .await?;
        storage.clear_envelope_acked_qts(self.scope).await?;
        storage
            .save_envelope_acked_qts(self.scope, self.cursor.qts)
            .await
    }
}

/// Reopens canonical history rows after upgrading a format-5 snapshot containing a dialog.
#[wasm_bindgen_test]
async fn should_reopen_wasm_history_after_format_five_upgrade() {
    use std::collections::HashMap;

    let name = "mp-wasm-history-v5.db";
    let app_id = 91;
    let control = open_fixture_db("mp-wasm-history-v5.db.app_91");
    let scope = EnvelopeSyncScope {
        app_id,
        account_ref: "account-1".into(),
        device_ref: "device-1".into(),
    };
    let position = (1_i64 << 53) + 7;
    let cursor = LocalUpdatesState {
        app_id,
        pts: position - 1,
        ..Default::default()
    };
    let dialog = EnvelopeDialogRecord {
        pts: cursor.pts,
        item: Some(DialogItem {
            top_conv_seq: position,
            ..Default::default()
        }),
        ..Default::default()
    };
    let format_five = (
        cursor,
        HashMap::from([(scope.clone(), cursor)]),
        HashMap::<EnvelopeSyncScope, HashMap<String, Vec<u8>>>::new(),
        HashMap::from([(
            scope.clone(),
            HashMap::from([(2_i64, dialog.encode_to_vec())]),
        )]),
    );
    let bytes =
        bincode::serialize(&(format_five, [0_u64; 10], 0_i64, 3_i32, Option::<i64>::None)).unwrap();
    execute_sql(&control, &format!(
        "CREATE TABLE wasm_updates_snapshot (id INTEGER PRIMARY KEY, state_blob BLOB NOT NULL, updated_at INTEGER NOT NULL DEFAULT 0, state_format INTEGER NOT NULL DEFAULT 1);
         INSERT INTO wasm_updates_snapshot (id, state_blob, state_format) VALUES (1, X'{}', 5);",
        hex::encode(bytes),
    ));
    let storage = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    for (seq, payload) in [
        (0, b"coverage".as_slice()),
        (position, b"older"),
        (position + 1, b"newer"),
    ] {
        storage
            .save_envelope_history_record(&scope, 2, seq, payload)
            .await
            .unwrap();
    }
    drop(storage);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(cursor)
    );
    assert_eq!(
        reopened.list_envelope_dialog_records(&scope).await.unwrap(),
        [dialog]
    );
    assert_eq!(
        reopened
            .read_envelope_history_records(&scope, 2, 0..=0, 1, true)
            .await
            .unwrap(),
        [b"coverage"]
    );
    assert_eq!(
        reopened
            .read_envelope_history_records(&scope, 2, position..=i64::MAX, 2, false)
            .await
            .unwrap(),
        [b"newer", b"older"]
    );
    let other = EnvelopeSyncScope {
        device_ref: "device-2".into(),
        ..scope
    };
    assert!(reopened
        .read_envelope_history_records(&other, 2, 0..=i64::MAX, 3, true)
        .await
        .unwrap()
        .is_empty());
}

/// Reopens a scoped dialog after upgrading a format-4 snapshot containing a state entry.
#[wasm_bindgen_test]
async fn should_reopen_a_wasm_dialog_record_after_format_four_upgrade() {
    use std::collections::HashMap;

    let name = "mp-wasm-dialog-record-v4.db";
    let app_id = 91;
    let control = open_fixture_db("mp-wasm-dialog-record-v4.db.app_91");
    let scope = EnvelopeSyncScope {
        app_id,
        account_ref: "account-1".into(),
        device_ref: "device-1".into(),
    };
    let other = EnvelopeSyncScope {
        device_ref: "device-2".into(),
        ..scope.clone()
    };
    let cursor = LocalUpdatesState {
        app_id,
        pts: (1_i64 << 53) + 2,
        seq: 9,
        ..Default::default()
    };
    let entry = StateEntry {
        entity_key: "dialog:dm:1:2:pinned".into(),
        seq: 9,
        rev: 1,
        ..Default::default()
    };
    let format_four = (
        cursor,
        HashMap::from([(scope.clone(), cursor)]),
        HashMap::from([(
            scope.clone(),
            HashMap::from([(entry.entity_key.clone(), entry.encode_to_vec())]),
        )]),
    );
    let bytes =
        bincode::serialize(&(format_four, [0_u64; 10], 0_i64, 3_i32, Option::<i64>::None)).unwrap();
    execute_sql(&control, &format!(
        "CREATE TABLE wasm_updates_snapshot (id INTEGER PRIMARY KEY, state_blob BLOB NOT NULL, updated_at INTEGER NOT NULL DEFAULT 0, state_format INTEGER NOT NULL DEFAULT 1);
         INSERT INTO wasm_updates_snapshot (id, state_blob, state_format) VALUES (1, X'{}', 4);",
        hex::encode(bytes),
    ));
    let record = EnvelopeDialogRecord {
        pts: cursor.pts,
        seq: cursor.seq,
        item: Some(DialogItem {
            top_conv_seq: (1_i64 << 53) + 7,
            ..Default::default()
        }),
        ..Default::default()
    };
    let storage = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        storage
            .get_envelope_state_entry(&scope, &entry.entity_key)
            .await
            .unwrap(),
        Some(entry.clone())
    );
    storage
        .save_envelope_dialog_record(&scope, 2, &record)
        .await
        .unwrap();
    drop(storage);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(cursor)
    );
    assert_eq!(
        reopened
            .get_envelope_state_entry(&scope, &entry.entity_key)
            .await
            .unwrap(),
        Some(entry)
    );
    assert_eq!(
        reopened.list_envelope_dialog_records(&scope).await.unwrap(),
        [record]
    );
    assert!(reopened
        .list_envelope_dialog_records(&other)
        .await
        .unwrap()
        .is_empty());
}

/// Writes the state entry and its position through one WASM SQLite transaction.
struct StateEntryBatch {
    scope: EnvelopeSyncScope,
    cursor: LocalUpdatesState,
    entry: StateEntry,
}

#[async_trait::async_trait(?Send)]
impl UpdatesWriteBatch for StateEntryBatch {
    /// Stages the state entry and cursor on the transaction's storage view.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> mp_sdk_core::errors::Result<()> {
        storage
            .save_envelope_state_entry(&self.scope, &self.entry)
            .await?;
        storage
            .save_envelope_sync_state(&self.scope, &self.cursor)
            .await
    }
}

/// Upgrades a v3 snapshot and proves the entry and its device cursor have the same commit boundary.
#[wasm_bindgen_test]
async fn should_commit_a_wasm_state_entry_and_its_scoped_seq_after_v3_upgrade() {
    let name = "mp-wasm-scoped-state-v3.db";
    let app_id = 91;
    let control = open_fixture_db("mp-wasm-scoped-state-v3.db.app_91");
    let scope = EnvelopeSyncScope {
        app_id,
        account_ref: "account-1".into(),
        device_ref: "device-1".into(),
    };
    let baseline = LocalUpdatesState {
        app_id,
        seq: (1 << 53) + 1,
        ..Default::default()
    };
    let bytes = bincode::serialize(&(
        (
            baseline,
            std::collections::HashMap::from([(scope.clone(), baseline)]),
        ),
        0_u64,
        [0_u64; 9],
        0_i64,
        3_i32,
        Option::<i64>::None,
    ))
    .unwrap();
    execute_sql(&control, &format!(
        "CREATE TABLE wasm_updates_snapshot (id INTEGER PRIMARY KEY, state_blob BLOB NOT NULL, updated_at INTEGER NOT NULL DEFAULT 0, state_format INTEGER NOT NULL DEFAULT 1);
         INSERT INTO wasm_updates_snapshot (id, state_blob, state_format) VALUES (1, X'{}', 3);",
        hex::encode(bytes),
    ));
    let storage = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(baseline)
    );
    let mut batch = StateEntryBatch {
        scope: scope.clone(),
        cursor: LocalUpdatesState {
            seq: baseline.seq + 3,
            ..baseline
        },
        entry: StateEntry {
            seq: baseline.seq + 3,
            entity_key: "pointer".into(),
            rev: 4,
            ..Default::default()
        },
    };
    execute_sql(
        &control,
        "CREATE TRIGGER reject_entry_snapshot BEFORE UPDATE ON wasm_updates_snapshot
        BEGIN SELECT RAISE(ABORT, 'reject state entry snapshot'); END;",
    );
    let error = storage.try_commit_batch(&mut batch).await.unwrap_err();
    assert!(error.to_string().contains("reject state entry snapshot"));
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(baseline)
    );
    assert!(storage
        .get_envelope_state_entry(&scope, "pointer")
        .await
        .unwrap()
        .is_none());

    execute_sql(&control, "DROP TRIGGER reject_entry_snapshot");
    assert!(storage.try_commit_batch(&mut batch).await.unwrap());
    drop(storage);
    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(batch.cursor)
    );
    assert_eq!(
        reopened
            .get_envelope_state_entry(&scope, "pointer")
            .await
            .unwrap(),
        Some(batch.entry)
    );
}

/// Reopens the WASM SQLite snapshot and reads the direct-dialog states of one device.
#[wasm_bindgen_test]
async fn should_list_dm_state_when_wasm_snapshot_has_multiple_device_scopes() {
    let name = "mp-wasm-dialog-pin-views.db";
    let scope = EnvelopeSyncScope {
        app_id: 91,
        account_ref: "pin-view-account".into(),
        device_ref: "pin-view-device".into(),
    };
    let other = EnvelopeSyncScope {
        device_ref: "other-device".into(),
        ..scope.clone()
    };
    let storage = WasmUpdatesStorage::open_sync_with_app_id(name, scope.app_id).unwrap();
    let pin = StateEntry {
        seq: 3,
        entity_key: "dialog:dm:17:33:pinned".into(),
        data: Some(
            DialogPinnedState {
                pinned: true,
                order: 4,
            }
            .encode_to_vec(),
        ),
        ..Default::default()
    };
    storage
        .save_envelope_state_entry(&scope, &pin)
        .await
        .unwrap();
    storage
        .save_envelope_state_entry(
            &other,
            &StateEntry {
                seq: 9,
                ..pin.clone()
            },
        )
        .await
        .unwrap();
    storage
        .save_envelope_state_entry(
            &scope,
            &StateEntry {
                seq: 4,
                entity_key: "profile:33".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    drop(storage);

    let reopened = WasmUpdatesStorage::open_sync_with_app_id(name, scope.app_id).unwrap();
    assert_eq!(
        reopened.get_envelope_dm_pin_entries(&scope).await.unwrap(),
        vec![pin]
    );
    assert_eq!(
        reopened.get_envelope_dm_pin_entries(&other).await.unwrap()[0].seq,
        9
    );
}
