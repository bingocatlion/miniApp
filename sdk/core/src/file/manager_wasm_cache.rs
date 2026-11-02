//! `FileManager`: WASM (IndexedDB) cache registry and payload storage.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// WASM cache: caches enabled.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_cache_enabled(&self) -> bool {
        match self.wasm_cache_backend {
            WasmCacheIndexBackend::Memory => false,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                {
                    self.wasm_indexeddb_blob_store.is_some()
                }
                #[cfg(not(feature = "client-storage-indexeddb"))]
                {
                    false
                }
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                {
                    self.wasm_sqlite_storage.is_some()
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    false
                }
            }
        }
    }

    /// WASM cache: returns the registry key.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_registry_key(&self) -> String {
        format!("{}:{}", WASM_MEDIA_CACHE_REGISTRY_KEY, self.app_id.max(0))
    }

    /// WASM cache: returns the legacy registry key.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_legacy_registry_key(&self) -> Option<&'static str> {
        if self.app_id.max(0) == 0 {
            Some(WASM_MEDIA_CACHE_REGISTRY_KEY)
        } else {
            None
        }
    }

    /// WASM cache: returns the meta key.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_meta_key(&self, file_id: &str) -> String {
        format!(
            "{}:{}:{}",
            WASM_MEDIA_CACHE_META_PREFIX,
            self.app_id.max(0),
            file_id
        )
    }

    /// WASM cache: returns the meta key legacy.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_meta_key_legacy(&self, file_id: &str) -> Option<String> {
        if self.app_id.max(0) == 0 {
            Some(format!("{}:{}", WASM_MEDIA_CACHE_META_PREFIX, file_id))
        } else {
            None
        }
    }

    /// WASM cache: returns the payload key.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_payload_key(&self, file_id: &str) -> String {
        format!(
            "{}:{}:{}",
            WASM_MEDIA_CACHE_PAYLOAD_PREFIX,
            self.app_id.max(0),
            file_id
        )
    }

    /// WASM cache: returns the payload key legacy.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn wasm_payload_key_legacy(&self, file_id: &str) -> Option<String> {
        if self.app_id.max(0) == 0 {
            Some(format!("{}:{}", WASM_MEDIA_CACHE_PAYLOAD_PREFIX, file_id))
        } else {
            None
        }
    }

    /// Decodes wasm registry.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn decode_wasm_registry(raw: &[u8]) -> Vec<String> {
        match serde_json::from_slice::<Vec<String>>(raw) {
            Ok(registry) => registry,
            Err(err) => {
                tracing::warn!("Failed to decode wasm file cache registry: {}", err);
                Vec::new()
            }
        }
    }

    /// WASM cache: stores blob.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_store_blob(&self, key: &str, data: &[u8]) -> bool {
        #[cfg(not(any(feature = "client-storage-indexeddb", feature = "sqlite")))]
        {
            let _ = key;
            let _ = data;
        }
        match self.wasm_cache_backend {
            WasmCacheIndexBackend::Memory => false,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                if let Some(store) = self.wasm_indexeddb_blob_store.as_ref() {
                    if let Err(err) = store.store_blob(key, data).await {
                        tracing::warn!("Failed to persist wasm IndexedDB blob '{}': {}", key, err);
                        return false;
                    }
                    return true;
                }
                false
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                if let Some(storage) = self.wasm_sqlite_storage.as_ref() {
                    if let Err(err) = storage.store_session_data(key, data).await {
                        tracing::warn!("Failed to persist wasm sqlite blob '{}': {}", key, err);
                        return false;
                    }
                    return true;
                }
                false
            }
        }
    }

    /// WASM cache: loads blob.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_load_blob(&self, key: &str) -> Option<Vec<u8>> {
        #[cfg(not(any(feature = "client-storage-indexeddb", feature = "sqlite")))]
        {
            let _ = key;
        }
        match self.wasm_cache_backend {
            WasmCacheIndexBackend::Memory => None,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                if let Some(store) = self.wasm_indexeddb_blob_store.as_ref() {
                    match store.load_blob(key).await {
                        Ok(data) => return data,
                        Err(err) => {
                            tracing::warn!("Failed to load wasm IndexedDB blob '{}': {}", key, err);
                            return None;
                        }
                    }
                }
                None
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                if let Some(storage) = self.wasm_sqlite_storage.as_ref() {
                    match storage.load_session_data(key).await {
                        Ok(data) => return data,
                        Err(err) => {
                            tracing::warn!("Failed to load wasm sqlite blob '{}': {}", key, err);
                            return None;
                        }
                    }
                }
                None
            }
        }
    }

    /// WASM cache: deletes blob.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_delete_blob(&self, key: &str) -> bool {
        #[cfg(not(any(feature = "client-storage-indexeddb", feature = "sqlite")))]
        {
            let _ = key;
        }
        match self.wasm_cache_backend {
            WasmCacheIndexBackend::Memory => false,
            WasmCacheIndexBackend::IndexedDb => {
                #[cfg(feature = "client-storage-indexeddb")]
                if let Some(store) = self.wasm_indexeddb_blob_store.as_ref() {
                    if let Err(err) = store.delete_blob(key).await {
                        tracing::warn!("Failed to delete wasm IndexedDB blob '{}': {}", key, err);
                        return false;
                    }
                    return true;
                }
                false
            }
            WasmCacheIndexBackend::SqliteWasm => {
                #[cfg(feature = "sqlite")]
                if let Some(storage) = self.wasm_sqlite_storage.as_ref() {
                    if let Err(err) = storage.delete_session_data(key).await {
                        tracing::warn!("Failed to delete wasm sqlite blob '{}': {}", key, err);
                        return false;
                    }
                    return true;
                }
                false
            }
        }
    }

    /// WASM cache: loads registry.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_load_registry(&self) -> Vec<String> {
        let scoped_key = self.wasm_registry_key();
        if let Some(raw) = self.wasm_load_blob(&scoped_key).await {
            return Self::decode_wasm_registry(&raw);
        }

        if let Some(legacy_key) = self.wasm_legacy_registry_key() {
            if let Some(raw) = self.wasm_load_blob(legacy_key).await {
                return Self::decode_wasm_registry(&raw);
            }
        }

        Vec::new()
    }

    /// WASM cache: persists registry.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_persist_registry(&self, registry: &[String]) {
        let encoded = match serde_json::to_vec(registry) {
            Ok(data) => data,
            Err(err) => {
                tracing::warn!("Failed to encode wasm file cache registry: {}", err);
                return;
            }
        };
        let key = self.wasm_registry_key();
        let _ = self.wasm_store_blob(&key, &encoded).await;
    }

    /// WASM cache: tracks file id.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_track_file_id(&self, file_id: &str) {
        let mut registry = self.wasm_load_registry().await;
        if registry.iter().any(|item| item == file_id) {
            return;
        }
        registry.push(file_id.to_string());
        self.wasm_persist_registry(&registry).await;
    }

    /// WASM cache: stops tracking file id.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_untrack_file_id(&self, file_id: &str) {
        let mut registry = self.wasm_load_registry().await;
        let previous_len = registry.len();
        registry.retain(|item| item != file_id);
        if previous_len != registry.len() {
            self.wasm_persist_registry(&registry).await;
        }
    }

    /// Returns wasm cache entry.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn get_wasm_cache_entry(&self, file_id: &str) -> Option<MediaFileCacheRecord> {
        if !self.wasm_cache_enabled() {
            return None;
        }

        if let Some(entry) = self.wasm_cache_entries.read().await.get(file_id).cloned() {
            return Some(entry);
        }

        let key = self.wasm_meta_key(file_id);
        let raw = match self.wasm_load_blob(&key).await {
            Some(raw) => raw,
            None => {
                if let Some(legacy_key) = self.wasm_meta_key_legacy(file_id) {
                    self.wasm_load_blob(&legacy_key).await?
                } else {
                    return None;
                }
            }
        };
        let entry: MediaFileCacheRecord = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(
                    "Failed to decode wasm media cache metadata for '{}': {}",
                    file_id,
                    err
                );
                return None;
            }
        };
        let entry = Self::normalize_cache_record(entry);
        self.wasm_cache_entries
            .write()
            .await
            .insert(file_id.to_string(), entry.clone());
        Some(entry)
    }

    /// Inserts or updates wasm cache entry.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn upsert_wasm_cache_entry(&self, entry: MediaFileCacheRecord) {
        if !self.wasm_cache_enabled() {
            return;
        }
        let file_id = entry.file_id.clone();
        self.wasm_cache_entries
            .write()
            .await
            .insert(file_id.clone(), entry.clone());
        if let Ok(encoded) = serde_json::to_vec(&entry) {
            let key = self.wasm_meta_key(&file_id);
            if self.wasm_store_blob(&key, &encoded).await {
                self.wasm_track_file_id(&file_id).await;
            }
        }
    }

    /// Returns wasm cache payload.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn get_wasm_cache_payload(&self, file_id: &str) -> Option<Bytes> {
        if !self.wasm_cache_enabled() {
            return None;
        }

        let key = self.wasm_payload_key(file_id);
        let payload = match self.wasm_load_blob(&key).await {
            Some(payload) => payload,
            None => {
                if let Some(legacy_key) = self.wasm_payload_key_legacy(file_id) {
                    self.wasm_load_blob(&legacy_key).await?
                } else {
                    return None;
                }
            }
        };
        Some(Bytes::from(payload))
    }

    /// Inserts or updates wasm cache payload.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn upsert_wasm_cache_payload(&self, file_id: &str, data: Bytes) {
        if !self.wasm_cache_enabled() {
            return;
        }
        let persisted_data = data;
        let key = self.wasm_payload_key(file_id);
        let persisted = self.wasm_store_blob(&key, persisted_data.as_ref()).await;
        if persisted {
            self.wasm_track_file_id(file_id).await;
        }
    }

    /// Removes wasm cache entry.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn remove_wasm_cache_entry(&self, file_id: &str) {
        if !self.wasm_cache_enabled() {
            return;
        }
        self.wasm_cache_entries.write().await.remove(file_id);
        let _ = self.wasm_delete_blob(&self.wasm_meta_key(file_id)).await;
        let _ = self.wasm_delete_blob(&self.wasm_payload_key(file_id)).await;
        if let Some(legacy_key) = self.wasm_meta_key_legacy(file_id) {
            let _ = self.wasm_delete_blob(&legacy_key).await;
        }
        if let Some(legacy_key) = self.wasm_payload_key_legacy(file_id) {
            let _ = self.wasm_delete_blob(&legacy_key).await;
        }
        self.wasm_untrack_file_id(file_id).await;
    }

    /// Clears wasm cache entries.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn clear_wasm_cache_entries(&self) {
        self.wasm_cache_entries.write().await.clear();

        let registry = self.wasm_load_registry().await;
        for file_id in registry {
            let _ = self.wasm_delete_blob(&self.wasm_meta_key(&file_id)).await;
            let _ = self
                .wasm_delete_blob(&self.wasm_payload_key(&file_id))
                .await;
            if let Some(legacy_key) = self.wasm_meta_key_legacy(&file_id) {
                let _ = self.wasm_delete_blob(&legacy_key).await;
            }
            if let Some(legacy_key) = self.wasm_payload_key_legacy(&file_id) {
                let _ = self.wasm_delete_blob(&legacy_key).await;
            }
        }
        let _ = self.wasm_delete_blob(&self.wasm_registry_key()).await;
        if let Some(legacy_key) = self.wasm_legacy_registry_key() {
            let _ = self.wasm_delete_blob(legacy_key).await;
        }
    }

    /// WASM cache: caches size bytes.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn wasm_cache_size_bytes(&self) -> u64 {
        if !self.wasm_cache_enabled() {
            return 0;
        }

        let registry = self.wasm_load_registry().await;
        if !registry.is_empty() {
            let mut total = 0u64;
            for file_id in registry {
                let key = self.wasm_payload_key(&file_id);
                if let Some(data) = self.wasm_load_blob(&key).await {
                    total = total.saturating_add(data.len() as u64);
                }
            }
            return total;
        }

        0
    }

    /// Refreshes the access time for wasm cache access.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn touch_wasm_cache_access(&self, file_id: &str) {
        if !self.wasm_cache_enabled() {
            return;
        }
        if !self.wasm_cache_entries.read().await.contains_key(file_id) {
            let _ = self.get_wasm_cache_entry(file_id).await;
        }
        let updated_entry = {
            let mut entries = self.wasm_cache_entries.write().await;
            if let Some(entry) = entries.get_mut(file_id) {
                let now = chrono::Utc::now().timestamp();
                entry.updated_at = now;
                entry.last_accessed_at = now;
                Some(entry.clone())
            } else {
                None
            }
        };
        if let Some(entry) = updated_entry {
            self.upsert_wasm_cache_entry(entry).await;
        }
    }
}
