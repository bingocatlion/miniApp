//! `FileManager`: native disk-cache index (memory / SQLite / redb backends).
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// Runs a native cache operation off the executor. A running worker retains the lock on cancellation.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn with_native_cache<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Self) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let access = self.disk_cache_io.clone().lock_owned().await;
        let manager = self.clone();
        tokio::task::spawn_blocking(move || {
            let _access = access;
            operation(&manager)
        })
        .await
        .map_err(|error| SdkError::file_operation(format!("native cache worker failed: {error}")))?
    }

    /// Reads the cache entry and payload under one lock, retiring a stale index entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn read_indexed_disk_cache(&self, file_id: &str) -> SdkResult<Option<Bytes>> {
        let file_id = file_id.to_owned();
        self.with_native_cache(move |cache| {
            let Some(entry) = cache.get_disk_cache_entry_sync(&file_id)? else {
                return Ok(None);
            };
            match std::fs::read(&entry.local_path) {
                Ok(bytes) => {
                    let _ = cache.touch_disk_cache_access_sync(&file_id);
                    Ok(Some(Bytes::from(bytes)))
                }
                Err(error) => {
                    let _ = cache.remove_disk_cache_index_sync(&file_id);
                    if error.kind() != std::io::ErrorKind::NotFound {
                        return Err(SdkError::file_operation(format!(
                            "read cache payload failed: {error}"
                        )));
                    }
                    Ok(None)
                }
            }
        })
        .await
    }

    /// Writes a cache payload and updates its index before maintenance can visit the path.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn write_indexed_disk_cache(
        &self,
        record: &MediaFileCacheRecord,
        data: Bytes,
    ) -> SdkResult<()> {
        let record = record.clone();
        self.with_native_cache(move |cache| {
            std::fs::create_dir_all(&cache.disk_cache_dir).map_err(|error| {
                SdkError::file_operation(format!("create cache directory failed: {error}"))
            })?;
            std::fs::write(&record.local_path, data).map_err(|error| {
                SdkError::file_operation(format!("write cache payload failed: {error}"))
            })?;
            cache.upsert_disk_cache_index_sync(&record)
        })
        .await
    }

    /// Sanitizes file id.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn sanitize_file_id(file_id: &str) -> String {
        file_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// Returns the scoped disk cache key.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn scoped_disk_cache_key(&self, file_id: &str) -> String {
        file_id.to_string()
    }

    /// Returns the disk cache file path.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn disk_cache_file_path(&self, file_id: &str) -> PathBuf {
        self.disk_cache_dir
            .join(format!("{}.bin", Self::sanitize_file_id(file_id)))
    }

    /// Returns whether managed disk cache data path holds.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_managed_disk_cache_data_path(&self, path: &Path) -> bool {
        if path.parent() != Some(self.disk_cache_dir.as_path()) {
            return false;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        !file_name.starts_with("file_cache_index.sqlite")
            && !file_name.starts_with("file_cache_index.redb")
            && !file_name.ends_with(".resume.json")
            && path.extension().and_then(|ext| ext.to_str()) != Some("part")
    }

    /// Looks up a cache index entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn get_disk_cache_entry(
        &self,
        file_id: &str,
    ) -> SdkResult<Option<MediaFileCacheRecord>> {
        let file_id = file_id.to_owned();
        self.with_native_cache(move |cache| cache.get_disk_cache_entry_sync(&file_id))
            .await
    }

    /// Returns disk cache entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn get_disk_cache_entry_sync(
        &self,
        file_id: &str,
    ) -> SdkResult<Option<MediaFileCacheRecord>> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.get_disk_cache_entry_memory(file_id),
            NativeCacheIndexBackend::Rusqlite => self.get_disk_cache_entry_sqlite(file_id),
            NativeCacheIndexBackend::Redb => self.get_disk_cache_entry_redb(file_id),
        }
    }

    /// Returns disk cache entry memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn get_disk_cache_entry_memory(
        &self,
        file_id: &str,
    ) -> SdkResult<Option<MediaFileCacheRecord>> {
        let entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        Ok(entries.get(file_id).cloned())
    }

    /// Returns disk cache entry sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn get_disk_cache_entry_sqlite(
        &self,
        file_id: &str,
    ) -> SdkResult<Option<MediaFileCacheRecord>> {
        use rusqlite::OptionalExtension;

        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;

        let query_sql = format!(
            "SELECT
                file_id, server_file_id, bucket, domain, scene_key, mime_type, md5,
                encrypt_type, encryption_key, content_type, file_size,
                local_path, status, source, created_at, updated_at, last_accessed_at,
                source_file_id, variant_key, variant_kind, variant_width, variant_height,
                format, quality, cache_state, negative_cached_at, cache_content_state,
                media_metadata_json, media_relation_json
             FROM {table}
             WHERE file_id = ?1",
            table = MEDIA_FILE_CACHE_TABLE
        );

        let entry: Option<MediaFileCacheRecord> = conn
            .query_row(&query_sql, rusqlite::params![file_id], |row| {
                Self::read_cache_record_from_sqlite_row(row)
            })
            .optional()
            .map_err(|e| SdkError::file_operation(format!("query cache index failed: {}", e)))?;

        Ok(entry)
    }

    /// Updates one cache index entry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn upsert_disk_cache_index(
        &self,
        entry: &MediaFileCacheRecord,
    ) -> SdkResult<()> {
        let entry = entry.clone();
        self.with_native_cache(move |cache| cache.upsert_disk_cache_index_sync(&entry))
            .await
    }

    /// Inserts or updates disk cache index.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn upsert_disk_cache_index_sync(
        &self,
        entry: &MediaFileCacheRecord,
    ) -> SdkResult<()> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.upsert_disk_cache_index_memory(entry),
            NativeCacheIndexBackend::Rusqlite => self.upsert_disk_cache_index_sqlite(entry),
            NativeCacheIndexBackend::Redb => self.upsert_disk_cache_index_redb(entry),
        }
    }

    /// Inserts or updates disk cache index memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn upsert_disk_cache_index_memory(
        &self,
        entry: &MediaFileCacheRecord,
    ) -> SdkResult<()> {
        let mut entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        entries.insert(entry.file_id.clone(), entry.clone());
        Ok(())
    }

    /// Inserts or updates disk cache index sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn upsert_disk_cache_index_sqlite(
        &self,
        entry: &MediaFileCacheRecord,
    ) -> SdkResult<()> {
        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;

        let upsert_sql = format!(
            "INSERT INTO {table} (
                file_id, server_file_id, bucket, domain, scene_key, mime_type, md5,
                encrypt_type, encryption_key, content_type, file_size,
                local_path, status, source, created_at, updated_at, last_accessed_at,
                source_file_id, variant_key, variant_kind, variant_width, variant_height,
                format, quality, cache_state, negative_cached_at, cache_content_state,
                media_metadata_json, media_relation_json
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27,
                ?28, ?29
             )
             ON CONFLICT(file_id) DO UPDATE SET
                server_file_id = excluded.server_file_id,
                bucket = excluded.bucket,
                domain = excluded.domain,
                scene_key = excluded.scene_key,
                mime_type = excluded.mime_type,
                md5 = excluded.md5,
                encrypt_type = excluded.encrypt_type,
                encryption_key = excluded.encryption_key,
                content_type = excluded.content_type,
                file_size = excluded.file_size,
                local_path = excluded.local_path,
                status = excluded.status,
                source = excluded.source,
                updated_at = excluded.updated_at,
                last_accessed_at = excluded.last_accessed_at,
                source_file_id = excluded.source_file_id,
                variant_key = excluded.variant_key,
                variant_kind = excluded.variant_kind,
                variant_width = excluded.variant_width,
                variant_height = excluded.variant_height,
                format = excluded.format,
                quality = excluded.quality,
                cache_state = excluded.cache_state,
                negative_cached_at = excluded.negative_cached_at,
                cache_content_state = excluded.cache_content_state,
                media_metadata_json = excluded.media_metadata_json,
                media_relation_json = excluded.media_relation_json",
            table = MEDIA_FILE_CACHE_TABLE
        );

        conn.execute(
            &upsert_sql,
            rusqlite::params![
                entry.file_id,
                entry.server_file_id,
                entry.bucket,
                entry.domain,
                entry.scene_key,
                entry.mime_type,
                entry.md5,
                entry.encrypt_type,
                entry.encryption_key,
                entry.content_type,
                entry.file_size,
                entry.local_path,
                entry.status,
                entry.source,
                entry.created_at,
                entry.updated_at,
                entry.last_accessed_at,
                entry.source_file_id,
                entry.variant_key,
                entry.variant_kind,
                entry.variant_width,
                entry.variant_height,
                entry.format,
                entry.quality,
                entry.cache_state,
                entry.negative_cached_at,
                entry.cache_content_state,
                entry.media_metadata_json,
                entry.media_relation_json
            ],
        )
        .map_err(|e| SdkError::file_operation(format!("upsert cache index failed: {}", e)))?;

        Ok(())
    }

    /// Removes disk cache index.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remove_disk_cache_index_sync(&self, file_id: &str) -> SdkResult<()> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.remove_disk_cache_index_memory(file_id),
            NativeCacheIndexBackend::Rusqlite => self.remove_disk_cache_index_sqlite(file_id),
            NativeCacheIndexBackend::Redb => self.remove_disk_cache_index_redb(file_id),
        }
    }

    /// Removes disk cache index memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remove_disk_cache_index_memory(&self, file_id: &str) -> SdkResult<()> {
        let mut entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        entries.remove(file_id);
        Ok(())
    }

    /// Removes disk cache index sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remove_disk_cache_index_sqlite(&self, file_id: &str) -> SdkResult<()> {
        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;

        let delete_sql = format!(
            "DELETE FROM {table} WHERE file_id = ?1",
            table = MEDIA_FILE_CACHE_TABLE
        );

        conn.execute(&delete_sql, rusqlite::params![file_id])
            .map_err(|e| SdkError::file_operation(format!("delete cache index failed: {}", e)))?;

        Ok(())
    }

    /// Clears disk cache index.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn clear_disk_cache_index(&self) -> SdkResult<()> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.clear_disk_cache_index_memory(),
            NativeCacheIndexBackend::Rusqlite => self.clear_disk_cache_index_sqlite(),
            NativeCacheIndexBackend::Redb => self.clear_disk_cache_index_redb(),
        }
    }

    /// Clears disk cache index memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn clear_disk_cache_index_memory(&self) -> SdkResult<()> {
        let mut entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        entries.clear();
        Ok(())
    }

    /// Clears disk cache index sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn clear_disk_cache_index_sqlite(&self) -> SdkResult<()> {
        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;

        let clear_sql = format!("DELETE FROM {table}", table = MEDIA_FILE_CACHE_TABLE);
        conn.execute(&clear_sql, [])
            .map_err(|e| SdkError::file_operation(format!("clear cache index failed: {}", e)))?;
        Ok(())
    }

    /// Reads the indexed byte count.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn disk_cache_size_bytes(&self) -> SdkResult<u64> {
        self.with_native_cache(move |cache| cache.disk_cache_size_bytes_sync())
            .await
    }

    /// Returns the disk cache size bytes.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn disk_cache_size_bytes_sync(&self) -> SdkResult<u64> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.disk_cache_size_bytes_memory(),
            NativeCacheIndexBackend::Rusqlite => self.disk_cache_size_bytes_sqlite(),
            NativeCacheIndexBackend::Redb => self.disk_cache_size_bytes_redb(),
        }
    }

    /// Returns the disk cache size bytes memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn disk_cache_size_bytes_memory(&self) -> SdkResult<u64> {
        let entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        Ok(entries
            .values()
            .map(|entry| entry.file_size.max(0) as u64)
            .sum())
    }

    /// Returns the disk cache size bytes sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn disk_cache_size_bytes_sqlite(&self) -> SdkResult<u64> {
        use rusqlite::OptionalExtension;

        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;
        let sum_sql = format!(
            "SELECT SUM(file_size) FROM {table}",
            table = MEDIA_FILE_CACHE_TABLE
        );
        let total: Option<i64> = conn
            .query_row(&sum_sql, [], |row| row.get(0))
            .optional()
            .map_err(|e| SdkError::file_operation(format!("sum cache size failed: {}", e)))?;
        Ok(total.unwrap_or(0).max(0) as u64)
    }

    /// Refreshes the access time for disk cache access.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn touch_disk_cache_access_sync(&self, file_id: &str) -> SdkResult<()> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.touch_disk_cache_access_memory(file_id),
            NativeCacheIndexBackend::Rusqlite => self.touch_disk_cache_access_sqlite(file_id),
            NativeCacheIndexBackend::Redb => self.touch_disk_cache_access_redb(file_id),
        }
    }

    /// Refreshes the access time for disk cache access memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn touch_disk_cache_access_memory(&self, file_id: &str) -> SdkResult<()> {
        let mut entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        if let Some(entry) = entries.get_mut(file_id) {
            let now = chrono::Utc::now().timestamp();
            entry.last_accessed_at = now;
            entry.updated_at = now;
        }
        Ok(())
    }

    /// Refreshes the access time for disk cache access sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn touch_disk_cache_access_sqlite(&self, file_id: &str) -> SdkResult<()> {
        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;
        let now = chrono::Utc::now().timestamp();
        let touch_sql = format!(
            "UPDATE {table} SET last_accessed_at = ?1, updated_at = ?1 WHERE file_id = ?2",
            table = MEDIA_FILE_CACHE_TABLE
        );
        conn.execute(&touch_sql, rusqlite::params![now, file_id])
            .map_err(|e| SdkError::file_operation(format!("touch cache entry failed: {}", e)))?;
        Ok(())
    }

    /// Lists disk cache entries sqlite.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn list_disk_cache_entries_sqlite(&self) -> SdkResult<Vec<MediaFileCacheRecord>> {
        let conn = rusqlite::Connection::open(&self.disk_cache_db_path)
            .map_err(|e| SdkError::file_operation(format!("open cache index db failed: {}", e)))?;
        let query_sql = format!(
            "SELECT
                file_id, server_file_id, bucket, domain, scene_key, mime_type, md5,
                encrypt_type, encryption_key, content_type, file_size,
                local_path, status, source, created_at, updated_at, last_accessed_at,
                source_file_id, variant_key, variant_kind, variant_width, variant_height,
                format, quality, cache_state, negative_cached_at, cache_content_state,
                media_metadata_json, media_relation_json
             FROM {table}",
            table = MEDIA_FILE_CACHE_TABLE
        );
        let mut stmt = conn
            .prepare(&query_sql)
            .map_err(|e| SdkError::file_operation(format!("prepare cache query failed: {}", e)))?;
        let mapped = stmt
            .query_map([], |row| Self::read_cache_record_from_sqlite_row(row))
            .map_err(|e| SdkError::file_operation(format!("query cache index failed: {}", e)))?;
        let mut records = Vec::new();
        for row in mapped {
            records.push(row.map_err(|e| {
                SdkError::file_operation(format!("decode cache row failed: {}", e))
            })?);
        }
        Ok(records)
    }

    /// Opens redb cache db.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open_redb_cache_db(&self) -> SdkResult<redb::Database> {
        redb::Database::create(&self.disk_cache_redb_path).map_err(|e| {
            SdkError::file_operation(format!(
                "open redb cache index failed ({}): {}",
                self.disk_cache_redb_path.display(),
                e
            ))
        })
    }

    /// Returns disk cache entry redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn get_disk_cache_entry_redb(
        &self,
        file_id: &str,
    ) -> SdkResult<Option<MediaFileCacheRecord>> {
        use redb::ReadableTable;

        let db = self.open_redb_cache_db()?;
        let read_txn = db
            .begin_read()
            .map_err(|e| SdkError::file_operation(format!("redb begin_read failed: {}", e)))?;
        let table = read_txn
            .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
            .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;

        let scoped_key = self.scoped_disk_cache_key(file_id);
        let value = table
            .get(scoped_key.as_str())
            .map_err(|e| SdkError::file_operation(format!("redb get failed: {}", e)))?;

        if let Some(v) = value {
            let record: MediaFileCacheRecord = serde_json::from_slice(v.value())
                .map_err(|e| SdkError::file_operation(format!("redb decode failed: {}", e)))?;
            Ok(Some(record))
        } else {
            Ok(None)
        }
    }

    /// Inserts or updates disk cache index redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn upsert_disk_cache_index_redb(
        &self,
        entry: &MediaFileCacheRecord,
    ) -> SdkResult<()> {
        let db = self.open_redb_cache_db()?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::file_operation(format!("redb begin_write failed: {}", e)))?;
        {
            let mut table = write_txn
                .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
                .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
            let raw = serde_json::to_vec(entry)
                .map_err(|e| SdkError::file_operation(format!("redb encode failed: {}", e)))?;
            let scoped_key = self.scoped_disk_cache_key(&entry.file_id);
            table
                .insert(scoped_key.as_str(), raw.as_slice())
                .map_err(|e| SdkError::file_operation(format!("redb insert failed: {}", e)))?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::file_operation(format!("redb commit failed: {}", e)))?;
        Ok(())
    }

    /// Removes disk cache index redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remove_disk_cache_index_redb(&self, file_id: &str) -> SdkResult<()> {
        let db = self.open_redb_cache_db()?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::file_operation(format!("redb begin_write failed: {}", e)))?;
        {
            let mut table = write_txn
                .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
                .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
            let scoped_key = self.scoped_disk_cache_key(file_id);
            table
                .remove(scoped_key.as_str())
                .map_err(|e| SdkError::file_operation(format!("redb remove failed: {}", e)))?;
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::file_operation(format!("redb commit failed: {}", e)))?;
        Ok(())
    }

    /// Clears disk cache index redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn clear_disk_cache_index_redb(&self) -> SdkResult<()> {
        use redb::ReadableTable;

        let db = self.open_redb_cache_db()?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::file_operation(format!("redb begin_write failed: {}", e)))?;
        let mut keys_to_remove: Vec<String> = Vec::new();
        {
            let table = write_txn
                .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
                .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
            let iter = table
                .iter()
                .map_err(|e| SdkError::file_operation(format!("redb iter failed: {}", e)))?;
            for item in iter {
                let (key, _) = item.map_err(|e| {
                    SdkError::file_operation(format!("redb iter item failed: {}", e))
                })?;
                let key_str = key.value();
                keys_to_remove.push(key_str.to_string());
            }
        }
        {
            let mut table = write_txn
                .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
                .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
            for key in keys_to_remove {
                table.remove(key.as_str()).map_err(|e| {
                    SdkError::file_operation(format!("redb scoped remove failed: {}", e))
                })?;
            }
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::file_operation(format!("redb commit failed: {}", e)))?;
        Ok(())
    }

    /// Returns the disk cache size bytes redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn disk_cache_size_bytes_redb(&self) -> SdkResult<u64> {
        use redb::ReadableTable;

        let db = self.open_redb_cache_db()?;
        let read_txn = db
            .begin_read()
            .map_err(|e| SdkError::file_operation(format!("redb begin_read failed: {}", e)))?;
        let table = read_txn
            .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
            .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
        let iter = table
            .iter()
            .map_err(|e| SdkError::file_operation(format!("redb iter failed: {}", e)))?;

        let mut total: u64 = 0;
        for item in iter {
            let (_key, value) = item
                .map_err(|e| SdkError::file_operation(format!("redb iter item failed: {}", e)))?;
            let record: MediaFileCacheRecord = serde_json::from_slice(value.value())
                .map_err(|e| SdkError::file_operation(format!("redb decode failed: {}", e)))?;
            total = total.saturating_add(record.file_size.max(0) as u64);
        }
        Ok(total)
    }

    /// Refreshes the access time for disk cache access redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn touch_disk_cache_access_redb(&self, file_id: &str) -> SdkResult<()> {
        if let Some(mut entry) = self.get_disk_cache_entry_redb(file_id)? {
            let now = chrono::Utc::now().timestamp();
            entry.updated_at = now;
            entry.last_accessed_at = now;
            self.upsert_disk_cache_index_redb(&entry)?;
        }
        Ok(())
    }

    /// Lists disk cache entries redb.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn list_disk_cache_entries_redb(&self) -> SdkResult<Vec<MediaFileCacheRecord>> {
        use redb::ReadableTable;

        let db = self.open_redb_cache_db()?;
        let read_txn = db
            .begin_read()
            .map_err(|e| SdkError::file_operation(format!("redb begin_read failed: {}", e)))?;
        let table = read_txn
            .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
            .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
        let iter = table
            .iter()
            .map_err(|e| SdkError::file_operation(format!("redb iter failed: {}", e)))?;
        let mut records = Vec::new();
        for item in iter {
            let (_, value) = item
                .map_err(|e| SdkError::file_operation(format!("redb iter item failed: {}", e)))?;
            let record: MediaFileCacheRecord =
                serde_json::from_slice(value.value()).map_err(|e| {
                    SdkError::serialization(format!("decode redb cache row failed: {}", e))
                })?;
            records.push(record);
        }
        Ok(records)
    }
}
