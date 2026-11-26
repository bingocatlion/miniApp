#![cfg(all(target_arch = "wasm32", feature = "im", feature = "sqlite"))]

use mp_sdk_core::updates::wasm_storage::WasmUpdatesStorage;
use mp_sdk_core::updates::{LocalUpdatesState, UpdatesStorage};
use sqlite_wasm_rs as sqlite;
use std::ffi::CString;
use wasm_bindgen_test::wasm_bindgen_test;

struct LegacyDb(*mut sqlite::sqlite3);

impl Drop for LegacyDb {
    /// Closes the fixture connection after the SDK has reopened the snapshot.
    fn drop(&mut self) {
        unsafe { sqlite::sqlite3_close(self.0) };
    }
}

/// Seeds the previous WASM SQLite table using its original bincode layout.
fn seed_legacy_snapshot(name: &str) -> LegacyDb {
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
    let sql = CString::new(format!(
        "CREATE TABLE wasm_updates_snapshot (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           state_blob BLOB NOT NULL,
           updated_at INTEGER NOT NULL DEFAULT 0
         );
         INSERT INTO wasm_updates_snapshot (id, state_blob) VALUES (1, X'{}');",
        hex::encode(blob)
    ))
    .unwrap();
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
    db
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
