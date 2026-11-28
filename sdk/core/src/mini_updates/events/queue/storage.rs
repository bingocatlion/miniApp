//! Platform storage for application distribution event queues.

use std::path::{Path, PathBuf};

use super::{encoded_len, PendingEvents, EVENT_QUEUE_MAX_BYTES, EVENT_QUEUE_MAX_ENTRIES};
use crate::{SdkError, SdkResult};

#[cfg(target_arch = "wasm32")]
const TABLE: &str = "event_queues";

// Only the bounded lease and retry metadata sit outside the 2 MiB event payload.
const STORAGE_MAX_BYTES: usize = EVENT_QUEUE_MAX_BYTES + 512;

#[derive(Clone)]
pub(super) struct Store {
    location: PathBuf,
    key: String,
}

impl Store {
    /// Stores platform-specific names for lazily opening the queue.
    pub(super) fn new(root: &Path, name: &str, key: String) -> Self {
        Self {
            location: root.join(name),
            key,
        }
    }

    /// Applies one queue transaction under the native database's write lock.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn transact<T>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut PendingEvents) -> SdkResult<T>,
    ) -> SdkResult<T> {
        use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
        use std::time::Duration;

        let file = self.location.with_extension("sqlite");
        let directory = file.parent().ok_or_else(unavailable)?;
        std::fs::create_dir_all(directory).map_err(|_| unavailable())?;
        let mut db = Connection::open(file).map_err(|_| unavailable())?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(|_| unavailable())?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS event_queues (
                queue_key TEXT PRIMARY KEY NOT NULL,
                payload BLOB NOT NULL
            ) WITHOUT ROWID;",
        )
        .map_err(|_| unavailable())?;
        let mode = if write {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = db
            .transaction_with_behavior(mode)
            .map_err(|_| unavailable())?;
        let bytes: Option<Vec<u8>> = tx
            .query_row(
                "SELECT payload FROM event_queues WHERE queue_key = ?1",
                [&self.key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| unavailable())?;
        let mut pending = decode(bytes.as_deref())?;
        let output = apply(&mut pending)?;
        if write {
            let bytes = encode(&pending)?;
            tx.execute(
                "INSERT INTO event_queues(queue_key, payload) VALUES (?1, ?2)
                 ON CONFLICT(queue_key) DO UPDATE SET payload = excluded.payload",
                params![self.key, bytes],
            )
            .map_err(|_| unavailable())?;
        }
        tx.commit().map_err(|_| unavailable())?;
        Ok(output)
    }

    /// Applies one queue transaction in the browser.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn transact<T>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut PendingEvents) -> SdkResult<T>,
    ) -> SdkResult<T> {
        use rexie::{ObjectStore, Rexie, TransactionMode};
        use wasm_bindgen::{JsCast, JsValue};

        let db = Rexie::builder(&self.location.to_string_lossy())
            .version(1)
            .add_object_store(ObjectStore::new(TABLE))
            .build()
            .await
            .map_err(|_| unavailable())?;
        let result = async {
            let mode = if write {
                TransactionMode::ReadWrite
            } else {
                TransactionMode::ReadOnly
            };
            let tx = db.transaction(&[TABLE], mode).map_err(|_| unavailable())?;
            let store = tx.store(TABLE).map_err(|_| unavailable())?;
            let key = JsValue::from_str(&self.key);
            let bytes = store
                .get(key.clone())
                .await
                .map_err(|_| unavailable())?
                .map(|value| {
                    value
                        .dyn_into::<js_sys::Uint8Array>()
                        .map_err(|_| unavailable())
                })
                .transpose()?;
            if bytes
                .as_ref()
                .is_some_and(|value| value.length() as usize > STORAGE_MAX_BYTES)
            {
                return Err(unavailable());
            }
            let bytes = bytes.map(|value| value.to_vec());
            let mut pending = decode(bytes.as_deref())?;
            let output = apply(&mut pending)?;
            if write {
                let bytes = encode(&pending)?;
                store
                    .put(
                        js_sys::Uint8Array::from(bytes.as_slice()).as_ref(),
                        Some(&key),
                    )
                    .await
                    .map_err(|_| unavailable())?;
            }
            if !tx.done().await.map_err(|_| unavailable())?.is_committed() {
                return Err(unavailable());
            }
            Ok(output)
        }
        .await;
        db.close();
        result
    }
}

/// Rejects corrupted or oversized snapshots without replacing them with an empty queue.
fn decode(bytes: Option<&[u8]>) -> SdkResult<PendingEvents> {
    let Some(bytes) = bytes else {
        return Ok(PendingEvents::default());
    };
    if bytes.len() > STORAGE_MAX_BYTES {
        return Err(unavailable());
    }
    // The original queue encoded only the FIFO array.
    let pending = if bytes.starts_with(b"[") {
        PendingEvents {
            records: serde_json::from_slice(bytes).map_err(|_| unavailable())?,
            ..PendingEvents::default()
        }
    } else {
        serde_json::from_slice(bytes).map_err(|_| unavailable())?
    };
    if pending.records.len() > EVENT_QUEUE_MAX_ENTRIES
        || encoded_len(&pending.records)? > EVENT_QUEUE_MAX_BYTES
    {
        return Err(unavailable());
    }
    Ok(pending)
}

/// Checks the byte limit again before storing an updated snapshot.
fn encode(pending: &PendingEvents) -> SdkResult<Vec<u8>> {
    let payload = serde_json::to_vec(pending).map_err(|_| unavailable())?;
    if payload.len() > STORAGE_MAX_BYTES {
        return Err(unavailable());
    }
    Ok(payload)
}

/// Returns a storage failure without leaking event or environment data.
pub(super) fn unavailable() -> SdkError {
    SdkError::StorageError("distribution event queue unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Queued IDs survive upgrading the original array-only snapshot.
    #[test]
    fn should_reopen_existing_array_only_event_snapshots() {
        // given
        let previous = br#"[{"app_id":"fixture-app","event_id":"stable-id","locale":"zh-CN","scene":"1001","ts":"2026-11-28T00:00:00Z","type":"launch","version_code":1}]"#;

        // when
        let pending = decode(Some(previous)).unwrap();
        let next = encode(&pending).unwrap();
        let reopened = decode(Some(&next)).unwrap();

        // then
        assert_eq!(reopened.records[0].event_id.as_deref(), Some("stable-id"));
        assert!(reopened.attempt.is_none());
        assert!(reopened.retry_at.is_none());
    }
}
