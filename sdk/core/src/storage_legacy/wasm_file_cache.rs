//! Cooperative file cache I/O for the browser's SQLite backend.

use super::WasmStorage;
use crate::errors::{Result, SdkError};
use sqlite_wasm_rs as sqlite;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::rc::{Rc, Weak};
use std::time::Duration;
use tokio::sync::Mutex;

// Keep SQLite's allocations, copies and database work bounded between browser tasks.
const CHUNK_SIZE: usize = 1024 * 1024;
const CACHE_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS sdk_file_cache_blobs (
        cache_key TEXT PRIMARY KEY NOT NULL,
        generation TEXT NOT NULL UNIQUE,
        size INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS sdk_file_cache_blob_parts (
        generation TEXT NOT NULL,
        part INTEGER NOT NULL,
        bytes BLOB NOT NULL,
        PRIMARY KEY (generation, part)
    );
    DELETE FROM sdk_file_cache_blob_parts
    WHERE generation NOT IN (SELECT generation FROM sdk_file_cache_blobs);
";

thread_local! {
    static CACHE_LOCKS: RefCell<HashMap<String, Weak<Mutex<()>>>> =
        RefCell::new(HashMap::new());
}

/// Serializes payload operations across file managers that use the same browser database.
pub(crate) struct WasmFileCacheStorage {
    database: WasmStorage,
    access: Rc<Mutex<()>>,
    payload_namespace: &'static str,
}

impl WasmFileCacheStorage {
    /// Opens a cache connection and shares its access lock with other managers in this runtime.
    pub(crate) async fn new(name: &str, payload_namespace: &'static str) -> Result<Rc<Self>> {
        let access = CACHE_LOCKS.with_borrow_mut(|locks| {
            if let Some(access) = locks.get(name).and_then(Weak::upgrade) {
                return access;
            }
            let access = Rc::new(Mutex::new(()));
            locks.retain(|_, stored| stored.strong_count() > 0);
            locks.insert(name.to_owned(), Rc::downgrade(&access));
            access
        });
        let database = {
            let _access = access.lock().await;
            let database = WasmStorage::new(name).await?;
            database.with_db(|db| WasmStorage::exec_sql(db, CACHE_SCHEMA))?;
            database
        };
        Ok(Rc::new(Self {
            database,
            access,
            payload_namespace,
        }))
    }

    /// Writes chunks into an unpublished generation, then commits the index change.
    pub(crate) async fn store_blob(&self, key: &str, data: &[u8]) -> Result<()> {
        if !self.is_payload(key) {
            return self.database.store_session_data(key, data).await;
        }
        let size = Self::blob_size(data.len() as i64)?;
        let _access = self.access.lock().await;
        let generation = uuid::Uuid::new_v4().to_string();
        let mut stage = PendingCacheBlob {
            cache: self,
            generation: &generation,
            published: false,
        };
        let mut parts = data.chunks(CHUNK_SIZE).enumerate().peekable();
        while let Some((part, bytes)) = parts.next() {
            self.statement(
                "INSERT INTO sdk_file_cache_blob_parts (generation, part, bytes) VALUES (?1, ?2, ?3)",
                |db, stmt| {
                    Self::bind_text(stmt, 1, &generation)?;
                    WasmStorage::bind_int64(stmt, 2, part as i64)?;
                    WasmStorage::bind_blob(stmt, 3, bytes)?;
                    WasmStorage::step(db, stmt)?;
                    Ok(())
                },
            )?;
            if parts.peek().is_some() {
                crate::time::sleep(Duration::ZERO).await;
            }
        }

        let previous = self.find_blob(key)?;
        self.transaction(|| {
            self.statement(
                "INSERT INTO sdk_file_cache_blobs (cache_key, generation, size)
                 VALUES (?1, ?2, ?3) ON CONFLICT(cache_key) DO UPDATE SET
                 generation = excluded.generation, size = excluded.size",
                |db, stmt| {
                    Self::bind_text(stmt, 1, key)?;
                    Self::bind_text(stmt, 2, &generation)?;
                    WasmStorage::bind_int64(stmt, 3, size as i64)?;
                    WasmStorage::step(db, stmt)?;
                    Ok(())
                },
            )?;
            self.remove_legacy_blob(key)?;
            if let Some((previous, _)) = previous {
                self.remove_parts(&previous)?;
            }
            Ok(())
        })?;
        stage.published = true;
        tracing::debug!(
            size_bytes = data.len(),
            "stored SQLite browser file cache blob"
        );
        Ok(())
    }

    /// Loads one complete generation or reads a legacy single-row cache blob.
    pub(crate) async fn load_blob(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if !self.is_payload(key) {
            return self.database.load_session_data(key).await;
        }
        let _access = self.access.lock().await;
        let Some((generation, size)) = self.find_blob(key)? else {
            return self.load_legacy_blob(key).await;
        };
        let mut data = Self::reserve_blob(size)?;
        for (part, offset) in (0..size).step_by(CHUNK_SIZE).enumerate() {
            let end = (offset + CHUNK_SIZE).min(size);
            data.resize(end, 0);
            let bytes = &mut data[offset..end];
            self.statement(
                "SELECT bytes FROM sdk_file_cache_blob_parts WHERE generation = ?1 AND part = ?2",
                |db, stmt| {
                    Self::bind_text(stmt, 1, &generation)?;
                    WasmStorage::bind_int64(stmt, 2, part as i64)?;
                    if WasmStorage::step(db, stmt)? != sqlite::SQLITE_ROW {
                        return Err(SdkError::StorageError("missing SQLite cache part".into()));
                    }
                    let stored_size = unsafe { sqlite::sqlite3_column_bytes(stmt, 0) };
                    let stored = unsafe { sqlite::sqlite3_column_blob(stmt, 0) };
                    if stored.is_null() || usize::try_from(stored_size) != Ok(bytes.len()) {
                        return Err(SdkError::StorageError(
                            "invalid SQLite cache part length".into(),
                        ));
                    }
                    // The result remains valid until the statement is finalized.
                    let stored =
                        unsafe { std::slice::from_raw_parts(stored.cast::<u8>(), bytes.len()) };
                    bytes.copy_from_slice(stored);
                    Ok(())
                },
            )?;
            if end < size {
                crate::time::sleep(Duration::ZERO).await;
            }
        }
        tracing::debug!(size_bytes = size, "loaded SQLite browser file cache blob");
        Ok(Some(data))
    }

    /// Removes the current generation and any fallback data in one transaction.
    pub(crate) async fn delete_blob(&self, key: &str) -> Result<()> {
        if !self.is_payload(key) {
            return self.database.delete_session_data(key).await;
        }
        let _access = self.access.lock().await;
        let current = self.find_blob(key)?;
        self.transaction(|| {
            self.remove_legacy_blob(key)?;
            if let Some((generation, _)) = current {
                self.remove_parts(&generation)?;
                self.delete_by_key("DELETE FROM sdk_file_cache_blobs WHERE cache_key = ?1", key)?;
            }
            Ok(())
        })
    }

    /// Keeps the existing short registry operations synchronous within their browser poll.
    fn is_payload(&self, key: &str) -> bool {
        key.strip_prefix(self.payload_namespace)
            .is_some_and(|suffix| suffix.starts_with(':'))
    }

    /// Reads the generation and its logical size without loading the payload.
    fn find_blob(&self, key: &str) -> Result<Option<(String, usize)>> {
        self.statement(
            "SELECT generation, size FROM sdk_file_cache_blobs WHERE cache_key = ?1",
            |db, stmt| {
                Self::bind_text(stmt, 1, key)?;
                if WasmStorage::step(db, stmt)? == sqlite::SQLITE_DONE {
                    return Ok(None);
                }
                let generation = WasmStorage::column_text(stmt, 0)?;
                let size = Self::blob_size(WasmStorage::column_int64(stmt, 1))?;
                Ok(Some((generation, size)))
            },
        )
    }

    /// Reads legacy BLOB slices by row ID, releasing SQLite's read lock before yielding.
    async fn load_legacy_blob(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let legacy = self.statement(
            "SELECT rowid, length(value) FROM session_data WHERE key = ?1",
            |db, stmt| {
                Self::bind_text(stmt, 1, key)?;
                if WasmStorage::step(db, stmt)? == sqlite::SQLITE_DONE {
                    return Ok(None);
                }
                let row = WasmStorage::column_int64(stmt, 0);
                let size = Self::blob_size(WasmStorage::column_int64(stmt, 1))?;
                Ok(Some((row, size)))
            },
        )?;
        let Some((row, size)) = legacy else {
            return Ok(None);
        };
        let mut data = Self::reserve_blob(size)?;
        for offset in (0..size).step_by(CHUNK_SIZE) {
            let end = (offset + CHUNK_SIZE).min(size);
            data.resize(end, 0);
            let bytes = &mut data[offset..end];
            self.database.with_db(|db| {
                let mut handle = std::ptr::null_mut();
                let rc = unsafe {
                    sqlite::sqlite3_blob_open(
                        db,
                        c"main".as_ptr(),
                        c"session_data".as_ptr(),
                        c"value".as_ptr(),
                        row,
                        0,
                        &mut handle,
                    )
                };
                if rc != sqlite::SQLITE_OK {
                    return Err(WasmStorage::sqlite_error(db, "open legacy cache blob"));
                }
                let read = unsafe {
                    sqlite::sqlite3_blob_read(
                        handle,
                        bytes.as_mut_ptr().cast(),
                        bytes.len() as i32,
                        offset as i32,
                    )
                };
                let close = unsafe { sqlite::sqlite3_blob_close(handle) };
                if read != sqlite::SQLITE_OK || close != sqlite::SQLITE_OK {
                    return Err(WasmStorage::sqlite_error(db, "read legacy cache blob"));
                }
                Ok(())
            })?;
            if end < size {
                crate::time::sleep(Duration::ZERO).await;
            }
        }
        Ok(Some(data))
    }

    /// Validates SQLite lengths before converting them to WASM buffer offsets.
    fn blob_size(size: i64) -> Result<usize> {
        i32::try_from(size)
            .ok()
            .and_then(|size| usize::try_from(size).ok())
            .ok_or_else(|| SdkError::StorageError("invalid SQLite cache blob length".into()))
    }

    /// Allocates the result buffer without initializing the full payload in one browser task.
    fn reserve_blob(size: usize) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        data.try_reserve_exact(size).map_err(|error| {
            SdkError::StorageError(format!("allocate SQLite cache blob: {error}"))
        })?;
        Ok(data)
    }

    /// Cleans all parts of a generation that is unpublished or has been replaced.
    fn remove_parts(&self, generation: &str) -> Result<()> {
        self.delete_by_key(
            "DELETE FROM sdk_file_cache_blob_parts WHERE generation = ?1",
            generation,
        )
    }

    /// Prevents a removed or replaced file from falling back to old bytes.
    fn remove_legacy_blob(&self, key: &str) -> Result<()> {
        self.delete_by_key("DELETE FROM session_data WHERE key = ?1", key)
    }

    /// Executes a keyed delete using a bound parameter.
    fn delete_by_key(&self, sql: &str, key: &str) -> Result<()> {
        self.statement(sql, |db, stmt| {
            Self::bind_text(stmt, 1, key)?;
            WasmStorage::step(db, stmt)?;
            Ok(())
        })
    }

    /// Runs a synchronous SQLite transaction without carrying a transaction across a yield.
    fn transaction<T>(&self, change: impl FnOnce() -> Result<T>) -> Result<T> {
        self.database.with_db(|db| {
            WasmStorage::exec_sql(db, "BEGIN IMMEDIATE")?;
            let result = change().and_then(|result| {
                WasmStorage::exec_sql(db, "COMMIT")?;
                Ok(result)
            });
            if result.is_err() {
                if let Err(error) = WasmStorage::exec_sql(db, "ROLLBACK") {
                    tracing::error!(%error, "failed to roll back SQLite file cache");
                }
            }
            result
        })
    }

    /// Keeps each prepared statement confined to one poll and finalizes it on errors.
    fn statement<T>(
        &self,
        sql: &str,
        run: impl FnOnce(*mut sqlite::sqlite3, *mut sqlite::sqlite3_stmt) -> Result<T>,
    ) -> Result<T> {
        self.database.with_db(|db| {
            let stmt = WasmStorage::prepare(db, sql)?;
            let result = run(db, stmt);
            WasmStorage::finalize(stmt);
            result
        })
    }

    /// Gives SQLite its own copy of a short key for the statement's entire lifetime.
    fn bind_text(stmt: *mut sqlite::sqlite3_stmt, index: i32, value: &str) -> Result<()> {
        let value =
            CString::new(value).map_err(|error| SdkError::StorageError(error.to_string()))?;
        let rc = unsafe {
            sqlite::sqlite3_bind_text(stmt, index, value.as_ptr(), -1, sqlite::SQLITE_TRANSIENT())
        };
        if rc != sqlite::SQLITE_OK {
            return Err(SdkError::StorageError(
                "bind SQLite file cache key failed".into(),
            ));
        }
        Ok(())
    }
}

/// Discards staged pieces on write failure or when the caller drops a pending future.
struct PendingCacheBlob<'a> {
    cache: &'a WasmFileCacheStorage,
    generation: &'a str,
    published: bool,
}

impl Drop for PendingCacheBlob<'_> {
    fn drop(&mut self) {
        if !self.published {
            if let Err(error) = self.cache.remove_parts(self.generation) {
                tracing::warn!(%error, "failed to discard staged SQLite cache blob");
            }
        }
    }
}
