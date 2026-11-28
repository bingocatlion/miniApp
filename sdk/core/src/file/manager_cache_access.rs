//! `FileManager`: cache access, encryption helpers, usable handles, stats, search and cleanup.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// Clear the file cache
    pub async fn clear_cache(&self) -> SdkResult<()> {
        tracing::info!("Clearing file cache");

        if self.memory_cache_enabled {
            let mut cache = self.cache.write().await;
            cache.clear();

            let mut cache_size = self.cache_size.write().await;
            *cache_size = 0;
        }

        #[cfg(not(target_arch = "wasm32"))]
        self.with_native_cache(Self::clear_native_cache).await?;

        #[cfg(target_arch = "wasm32")]
        self.clear_wasm_cache_entries().await;

        Ok(())
    }

    /// Rebuilds the disk cache and its index while holding the native cache lock.
    #[cfg(not(target_arch = "wasm32"))]
    fn clear_native_cache(&self) -> SdkResult<()> {
        if self.disk_cache_enabled {
            match std::fs::remove_dir_all(&self.disk_cache_dir) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(SdkError::file_operation(format!(
                        "failed to clear disk cache directory {}: {error}",
                        self.disk_cache_dir.display()
                    )));
                }
            }
            Self::init_native_cache_index(
                &self.cache_index_backend,
                &self.disk_cache_dir,
                &self.disk_cache_db_path,
                &self.disk_cache_redb_path,
            )?;
        }
        self.clear_disk_cache_index()
    }

    /// Get current cache size
    pub async fn get_cache_size(&self) -> u64 {
        let mut total = 0u64;
        if self.memory_cache_enabled {
            total += *self.cache_size.read().await;
        }

        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(size) = self.disk_cache_size_bytes().await {
            total = total.saturating_add(size);
        }
        #[cfg(target_arch = "wasm32")]
        {
            total = total.saturating_add(self.wasm_cache_size_bytes().await);
        }
        total
    }

    /// Lists native cache records on a blocking worker.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn list_native_cache_records(&self) -> SdkResult<Vec<MediaFileCacheRecord>> {
        self.with_native_cache(Self::list_native_cache_records_sync)
            .await
    }

    /// Lists native cache records.
    #[cfg(not(target_arch = "wasm32"))]
    fn list_native_cache_records_sync(&self) -> SdkResult<Vec<MediaFileCacheRecord>> {
        match self.cache_index_backend {
            NativeCacheIndexBackend::Memory => self.list_disk_cache_entries_memory(),
            NativeCacheIndexBackend::Rusqlite => self.list_disk_cache_entries_sqlite(),
            NativeCacheIndexBackend::Redb => self.list_disk_cache_entries_redb(),
        }
    }

    /// Lists disk cache entries memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn list_disk_cache_entries_memory(&self) -> SdkResult<Vec<MediaFileCacheRecord>> {
        let entries = self
            .memory_cache_index
            .lock()
            .map_err(|_| SdkError::file_operation("memory cache index lock poisoned"))?;
        Ok(entries.values().cloned().collect())
    }

    /// Lists wasm cache records.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn list_wasm_cache_records(&self) -> Vec<MediaFileCacheRecord> {
        if !self.wasm_cache_enabled() {
            return Vec::new();
        }
        let registry = self.wasm_load_registry().await;
        let mut records = Vec::new();
        for file_id in registry {
            if let Some(entry) = self.get_wasm_cache_entry(&file_id).await {
                records.push(entry);
            }
        }
        records
    }

    /// Records to search hit.
    pub(super) fn record_to_search_hit(record: &MediaFileCacheRecord) -> FileCacheSearchHit {
        FileCacheSearchHit {
            file_id: record.file_id.clone(),
            bucket: record.bucket.clone(),
            domain: record.domain.clone(),
            scene_key: record.scene_key.clone(),
            mime_type: record.mime_type.clone(),
            file_size: record.file_size,
            updated_at: record.updated_at,
            local_path: record.local_path.clone(),
        }
    }

    /// Handles from cache record.
    pub(super) fn handle_from_cache_record(
        record: &MediaFileCacheRecord,
        cache_hit: bool,
    ) -> CachedFileHandle {
        CachedFileHandle {
            file_id: record.file_id.clone(),
            source_file_id: record.source_file_id.clone().unwrap_or_else(|| {
                record
                    .server_file_id
                    .clone()
                    .unwrap_or_else(|| record.file_id.clone())
            }),
            variant_key: record.variant_key.clone(),
            local_path: record.local_path.clone(),
            mime_type: record.mime_type.clone(),
            size: record.file_size.max(0) as u64,
            cache_hit,
            cache_state: record.cache_state.clone(),
            from_negative_cache: record.cache_state == FILE_CACHE_STATE_NOT_FOUND,
        }
    }

    /// Returns the usable handle from cache record.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn usable_handle_from_cache_record(
        record: &MediaFileCacheRecord,
        cache_hit: bool,
        handle_id: String,
        local_path: String,
        is_temporary: bool,
        expires_at: Option<i64>,
    ) -> UsableFileHandle {
        UsableFileHandle {
            handle_id,
            file_id: record.file_id.clone(),
            source_file_id: record.source_file_id.clone().unwrap_or_else(|| {
                record
                    .server_file_id
                    .clone()
                    .unwrap_or_else(|| record.file_id.clone())
            }),
            variant_key: record.variant_key.clone(),
            local_path,
            mime_type: record.mime_type.clone(),
            size: record.file_size.max(0) as u64,
            cache_hit,
            cache_state: record.cache_state.clone(),
            cache_content_state: record.cache_content_state.clone(),
            is_temporary,
            expires_at,
        }
    }

    /// Returns the access options to cache lookup.
    pub(super) fn access_options_to_cache_lookup(
        options: &FileAccessOptions,
    ) -> FileCacheLookupOptions {
        FileCacheLookupOptions {
            bucket: options.bucket.clone(),
            force_refresh: options.force_refresh,
            negative_cache_ttl_secs: options.negative_cache_ttl_secs,
            chunk_size: options.chunk_size,
        }
    }

    /// Generates file encryption key.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn generate_file_encryption_key() -> [u8; FILE_ENCRYPTION_KEY_LEN] {
        let mut key = [0u8; FILE_ENCRYPTION_KEY_LEN];
        OsRng.fill_bytes(&mut key);
        key
    }

    /// Returns the key ref from raw key.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn key_ref_from_raw_key(key: &[u8; FILE_ENCRYPTION_KEY_LEN]) -> String {
        base64::engine::general_purpose::STANDARD.encode(key)
    }

    /// Returns the raw key from key ref.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn raw_key_from_key_ref(key_ref: &str) -> SdkResult<[u8; FILE_ENCRYPTION_KEY_LEN]> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(key_ref)
            .map_err(|e| SdkError::invalid_input(format!("invalid file encryption key: {}", e)))?;
        bytes
            .try_into()
            .map_err(|_| SdkError::invalid_input("file encryption key must be 32 bytes"))
    }

    /// Encrypts file payload with key.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn encrypt_file_payload_with_key(
        plaintext: &[u8],
        key: &[u8; FILE_ENCRYPTION_KEY_LEN],
    ) -> SdkResult<FilePayloadEncryptionResult> {
        let mut nonce_bytes = [0u8; FILE_ENCRYPTION_NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|e| SdkError::file_operation(format!("failed to init file cipher: {}", e)))?;
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
            .map_err(|e| {
                SdkError::file_operation(format!("failed to encrypt file payload: {}", e))
            })?;
        let mut envelope = Vec::with_capacity(
            FILE_ENCRYPTION_ENVELOPE_V1.len() + FILE_ENCRYPTION_NONCE_LEN + encrypted.len(),
        );
        envelope.extend_from_slice(FILE_ENCRYPTION_ENVELOPE_V1);
        envelope.extend_from_slice(&nonce_bytes);
        envelope.extend_from_slice(&encrypted);
        let plaintext_md5 = format!("{:x}", md5::compute(plaintext));
        let ciphertext_md5 = format!("{:x}", md5::compute(&envelope));
        Ok(FilePayloadEncryptionResult {
            ciphertext: envelope,
            encrypt_type: FILE_ENCRYPT_TYPE_AES_256_GCM,
            key_ref: Self::key_ref_from_raw_key(key),
            plaintext_md5,
            ciphertext_md5,
        })
    }

    /// Decrypts file payload with key ref.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn decrypt_file_payload_with_key_ref(
        ciphertext: &[u8],
        key_ref: &str,
    ) -> SdkResult<Vec<u8>> {
        let header_len = FILE_ENCRYPTION_ENVELOPE_V1.len();
        if ciphertext.len() <= header_len + FILE_ENCRYPTION_NONCE_LEN
            || &ciphertext[..header_len] != FILE_ENCRYPTION_ENVELOPE_V1
        {
            return Err(SdkError::file_operation(
                "unsupported encrypted file cache envelope",
            ));
        }
        let nonce_start = header_len;
        let nonce_end = nonce_start + FILE_ENCRYPTION_NONCE_LEN;
        let key = Self::raw_key_from_key_ref(key_ref)?;
        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|e| SdkError::file_operation(format!("failed to init file cipher: {}", e)))?;
        cipher
            .decrypt(
                Nonce::from_slice(&ciphertext[nonce_start..nonce_end]),
                &ciphertext[nonce_end..],
            )
            .map_err(|e| SdkError::file_operation(format!("failed to decrypt file cache: {}", e)))
    }

    /// Returns the encryption result to info.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn encryption_result_to_info(
        result: &FilePayloadEncryptionResult,
    ) -> FileEncryptionInfo {
        FileEncryptionInfo {
            encrypt_type: result.encrypt_type,
            key_ref: Some(result.key_ref.clone()),
            algorithm: FILE_ENCRYPTION_ALGORITHM_AES_256_GCM.to_string(),
            plaintext_md5: Some(result.plaintext_md5.clone()),
            ciphertext_md5: Some(result.ciphertext_md5.clone()),
        }
    }

    /// Returns the encryption policy to payload.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn encryption_policy_to_payload(
        policy: Option<FileEncryptPolicy>,
        plaintext: &[u8],
    ) -> SdkResult<Option<FilePayloadEncryptionResult>> {
        match policy.unwrap_or(FileEncryptPolicy::None) {
            FileEncryptPolicy::None => Ok(None),
            FileEncryptPolicy::Auto => {
                let key = Self::generate_file_encryption_key();
                Self::encrypt_file_payload_with_key(plaintext, &key).map(Some)
            }
            FileEncryptPolicy::Provided {
                encrypt_type,
                key_ref,
                key_b64,
            } => {
                if encrypt_type != FILE_ENCRYPT_TYPE_AES_256_GCM {
                    return Err(SdkError::invalid_input(format!(
                        "unsupported file encrypt_type: {}",
                        encrypt_type
                    )));
                }
                let key = Self::raw_key_from_key_ref(&key_b64)?;
                let mut result = Self::encrypt_file_payload_with_key(plaintext, &key)?;
                result.key_ref = key_ref.unwrap_or(key_b64);
                Ok(Some(result))
            }
        }
    }

    /// Returns the cover file id from relation json.
    pub(super) fn cover_file_id_from_relation_json(relation_json: Option<&str>) -> Option<String> {
        let relation = relation_json?;
        let value: serde_json::Value = serde_json::from_str(relation).ok()?;
        value
            .get("cover_file_id")
            .and_then(|cover| cover.as_str())
            .map(str::trim)
            .filter(|cover| !cover.is_empty())
            .map(ToOwned::to_owned)
    }

    /// Returns the stable u64 hash.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn stable_u64_hash(value: &str) -> u64 {
        let digest = md5::compute(value.as_bytes());
        u64::from_be_bytes(digest[0..8].try_into().expect("md5 digest has 16 bytes"))
    }

    /// Returns the source uuid from local ids.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn source_uuid_from_local_ids(
        video_local_file_id: &str,
        cover_local_file_id: &str,
    ) -> [u8; 16] {
        let seed = format!("{}:{}", video_local_file_id, cover_local_file_id);
        let digest = md5::compute(seed.as_bytes());
        let mut uuid = [0u8; 16];
        uuid.copy_from_slice(digest.as_ref());
        uuid
    }

    /// Returns the video cover params json.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn video_cover_params_json(options: &VideoCoverUploadOptions) -> String {
        serde_json::json!({
            "cover_time_ms": options.cover_time_ms,
            "cover_quality": options.cover_quality.clamp(1, 100),
            "cover_format": options.cover_format,
            "cover_source": options.cover_source,
        })
        .to_string()
    }

    /// Parses file media metadata.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn parse_file_media_metadata(
        value: Option<&str>,
    ) -> SdkResult<Option<FileMediaMetadata>> {
        let Some(raw) = value else {
            return Ok(None);
        };
        if raw.trim().is_empty() {
            return Ok(None);
        }
        let data: serde_json::Value = serde_json::from_str(raw)
            .map_err(|e| SdkError::serialization(format!("invalid media_metadata_json: {}", e)))?;
        Ok(Some(FileMediaMetadata {
            duration_ms: data.get("duration_ms").and_then(|v| v.as_i64()),
            width: data
                .get("width")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok()),
            height: data
                .get("height")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok()),
            bitrate: data.get("bitrate").and_then(|v| v.as_u64()),
            frame_rate: data
                .get("frame_rate")
                .and_then(|v| v.as_f64())
                .map(|v| v as f32),
            video_codec: data
                .get("video_codec")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            audio_codec: data
                .get("audio_codec")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            container: data
                .get("container")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            rotation_degrees: data
                .get("rotation_degrees")
                .and_then(|v| v.as_i64())
                .and_then(|v| i32::try_from(v).ok()),
        }))
    }

    /// Parses file media relation.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn parse_file_media_relation(
        value: Option<&str>,
    ) -> SdkResult<Option<FileMediaRelation>> {
        let Some(raw) = value else {
            return Ok(None);
        };
        if raw.trim().is_empty() {
            return Ok(None);
        }
        let data: serde_json::Value = serde_json::from_str(raw)
            .map_err(|e| SdkError::serialization(format!("invalid media_relation_json: {}", e)))?;
        Ok(Some(FileMediaRelation {
            media_role: data
                .get("media_role")
                .and_then(|v| v.as_i64())
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(FileMediaRoleValue::FileMediaRoleOriginal as i32),
            relation_flags: data
                .get("relation_flags")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or_default(),
            variant_type: data
                .get("variant_type")
                .and_then(|v| v.as_i64())
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(FileVariantTypeValue::FileVariantTypeOriginal as i32),
            variant_param_hash: data
                .get("variant_param_hash")
                .and_then(|v| v.as_u64())
                .unwrap_or_default(),
            source_uuid: data
                .get("source_uuid")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            source_file_id: data
                .get("source_file_id")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            cover_file_id: data
                .get("cover_file_id")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            cover_params_json: data
                .get("cover_params_json")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
        }))
    }

    /// Returns the temporary usable file path.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn temporary_usable_file_path(&self, handle_id: &str) -> PathBuf {
        self.disk_cache_dir.join("tmp_plaintext").join(format!(
            "{}.bin",
            Self::sanitize_variant_component(handle_id)
        ))
    }

    /// Cleans up expired temporary usable files.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn cleanup_expired_temporary_usable_files(&self) {
        let now = chrono::Utc::now().timestamp();
        let mut handles = self.temporary_usable_files.clone().write_owned().await;
        if !handles.values().any(|handle| handle.expires_at <= now) {
            return;
        }
        if let Err(error) = self.with_native_cache(move |_| {
            handles.retain(|_, handle| {
                if handle.expires_at > now {
                    return true;
                }
                match std::fs::remove_file(&handle.local_path) {
                    Ok(()) => false,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                    Err(error) => {
                        tracing::warn!(error = %error, "Failed to remove expired temporary plaintext file");
                        true
                    }
                }
            });
            Ok(())
        }).await {
            tracing::warn!(error = %error, "Temporary plaintext cleanup failed");
        }
    }

    /// Finds disk cache entry by variant.
    #[cfg(not(target_arch = "wasm32"))]
    fn find_disk_cache_entry_by_variant(
        &self,
        source_file_id: &str,
        variant: &FileVariantSpec,
    ) -> SdkResult<Option<MediaFileCacheRecord>> {
        let variant_key = variant.variant_key();
        for record in self.list_native_cache_records_sync()? {
            let source_matches = record
                .source_file_id
                .as_deref()
                .map(|source| source == source_file_id)
                .unwrap_or(record.file_id == source_file_id);
            if source_matches && record.variant_key == variant_key {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }

    /// Finds wasm cache entry by variant.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn find_wasm_cache_entry_by_variant(
        &self,
        source_file_id: &str,
        variant: &FileVariantSpec,
    ) -> Option<MediaFileCacheRecord> {
        let variant_key = variant.variant_key();
        for record in self.list_wasm_cache_records().await {
            let source_matches = record
                .source_file_id
                .as_deref()
                .map(|source| source == source_file_id)
                .unwrap_or(record.file_id == source_file_id);
            if source_matches && record.variant_key == variant_key {
                return Some(record);
            }
        }
        None
    }

    /// Probes cached file.
    pub async fn probe_cached_file(
        &self,
        file_id: &str,
        variant: Option<FileVariantSpec>,
    ) -> SdkResult<Option<CachedFileHandle>> {
        let variant = variant.unwrap_or_default();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let file_id = file_id.to_owned();
            self.with_native_cache(move |cache| cache.probe_native_cache(&file_id, &variant))
                .await
        }
        #[cfg(target_arch = "wasm32")]
        {
            let record = if variant.kind == FileVariantKind::Original {
                self.get_wasm_cache_entry(file_id).await
            } else {
                self.find_wasm_cache_entry_by_variant(file_id, &variant)
                    .await
            };
            if let Some(record) = record {
                if record.cache_state == FILE_CACHE_STATE_NOT_FOUND {
                    return Ok(Some(Self::handle_from_cache_record(&record, true)));
                }
                if self.get_wasm_cache_payload(&record.file_id).await.is_some() {
                    self.touch_wasm_cache_access(&record.file_id).await;
                    return Ok(Some(Self::handle_from_cache_record(&record, true)));
                }
            }
            Ok(None)
        }
    }

    /// Looks up the raw cache entry, validates the local path and records access.
    #[cfg(not(target_arch = "wasm32"))]
    fn probe_native_cache(
        &self,
        file_id: &str,
        variant: &FileVariantSpec,
    ) -> SdkResult<Option<CachedFileHandle>> {
        let record = if variant.kind == FileVariantKind::Original {
            self.get_disk_cache_entry_sync(file_id)?
        } else {
            self.find_disk_cache_entry_by_variant(file_id, variant)?
        };
        if let Some(record) = record {
            if record.cache_state == FILE_CACHE_STATE_NOT_FOUND {
                return Ok(Some(Self::handle_from_cache_record(&record, true)));
            }
            if Path::new(&record.local_path).exists() {
                let _ = self.touch_disk_cache_access_sync(&record.file_id);
                return Ok(Some(Self::handle_from_cache_record(&record, true)));
            }
        }
        Ok(None)
    }

    /// Returns or download cached file.
    pub async fn get_or_download_cached_file<P>(
        &self,
        file_id: &str,
        options: FileCacheLookupOptions,
        progress_listener: Option<P>,
    ) -> SdkResult<CachedFileHandle>
    where
        P: ProgressCallback + 'static,
    {
        if !options.force_refresh {
            if let Some(handle) = self.probe_cached_file(file_id, None).await? {
                if handle.from_negative_cache {
                    return Err(SdkError::not_found(format!(
                        "file is known missing in local cache: {}",
                        file_id
                    )));
                }
                return Ok(handle);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !options.force_refresh {
            if let Some(record) = self.get_disk_cache_entry(file_id).await? {
                if Self::is_negative_cache_fresh(&record, options.negative_cache_ttl_secs) {
                    return Err(SdkError::file_operation(format!(
                        "file is known missing in local negative cache: {}",
                        file_id
                    )));
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if !options.force_refresh {
            if let Some(record) = self.get_wasm_cache_entry(file_id).await {
                if Self::is_negative_cache_fresh(&record, options.negative_cache_ttl_secs) {
                    return Err(SdkError::file_operation(format!(
                        "file is known missing in local negative cache: {}",
                        file_id
                    )));
                }
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.disk_cache_enabled {
            let cache_path = self.disk_cache_file_path(file_id);
            let chunk_size = options.chunk_size.unwrap_or(self.chunk_size as u64);
            if let Err(err) = self
                .file_client
                .download_to_path_with_resume(
                    file_id,
                    &cache_path.to_string_lossy(),
                    chunk_size,
                    None,
                )
                .await
            {
                if Self::is_not_found_error(&err) {
                    let record = Self::not_found_cache_record(
                        file_id.to_string(),
                        options
                            .bucket
                            .clone()
                            .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
                        "download_not_found".to_string(),
                    );
                    self.upsert_disk_cache_index(&record).await?;
                }
                return Err(err);
            }
            let data = tokio::fs::read(&cache_path).await.map_err(|e| {
                SdkError::file_operation(format!("failed to read cached download: {}", e))
            })?;
            let metadata_hint = self.fetch_file_metadata_hint(file_id).await;
            let mut record = Self::completed_cache_record(
                file_id.to_string(),
                Some(file_id.to_string()),
                options
                    .bucket
                    .clone()
                    .or(metadata_hint.bucket.clone())
                    .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
                metadata_hint
                    .domain
                    .clone()
                    .unwrap_or_else(default_file_domain),
                metadata_hint.scene_key.clone(),
                metadata_hint.mime_type.clone(),
                metadata_hint
                    .md5
                    .clone()
                    .or_else(|| Some(format!("{:x}", md5::compute(&data)))),
                metadata_hint.encrypt_type.unwrap_or(0),
                metadata_hint.encryption_key.clone(),
                metadata_hint.content_type,
                data.len() as i64,
                cache_path.to_string_lossy().to_string(),
                "download".to_string(),
            );
            record.media_metadata_json = metadata_hint.media_metadata_json.clone();
            record.media_relation_json = metadata_hint.media_relation_json.clone();
            self.upsert_disk_cache_index(&record).await?;
            return Ok(Self::handle_from_cache_record(&record, false));
        }

        let downloaded_data = match self.download_file(file_id, progress_listener).await {
            Ok(data) => data,
            Err(err) => {
                if Self::is_not_found_error(&err) {
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.disk_cache_enabled {
                        let record = Self::not_found_cache_record(
                            file_id.to_string(),
                            options
                                .bucket
                                .clone()
                                .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
                            "download_not_found".to_string(),
                        );
                        self.upsert_disk_cache_index(&record).await?;
                    }
                    #[cfg(target_arch = "wasm32")]
                    if self.wasm_cache_enabled() {
                        let record = Self::not_found_cache_record(
                            file_id.to_string(),
                            options
                                .bucket
                                .clone()
                                .unwrap_or_else(|| DEFAULT_HTTP_FILE_BUCKET.to_string()),
                            "download_not_found".to_string(),
                        );
                        self.upsert_wasm_cache_entry(record).await;
                    }
                }
                return Err(err);
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let _ = downloaded_data;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let entry = self.get_disk_cache_entry(file_id).await?.ok_or_else(|| {
                SdkError::file_operation("download completed without cache entry")
            })?;
            Ok(Self::handle_from_cache_record(&entry, false))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = downloaded_data;
            let entry = self.get_wasm_cache_entry(file_id).await.ok_or_else(|| {
                SdkError::file_operation("download completed without wasm cache entry")
            })?;
            Ok(Self::handle_from_cache_record(&entry, false))
        }
    }

    /// Returns or download cached variant.
    pub async fn get_or_download_cached_variant<P>(
        &self,
        file_id: &str,
        variant: FileVariantSpec,
        options: FileCacheLookupOptions,
        progress_listener: Option<P>,
    ) -> SdkResult<CachedFileHandle>
    where
        P: ProgressCallback + 'static,
    {
        if variant.kind == FileVariantKind::Original {
            return self
                .get_or_download_cached_file(file_id, options, progress_listener)
                .await;
        }
        if !options.force_refresh {
            if let Some(handle) = self
                .probe_cached_file(file_id, Some(variant.clone()))
                .await?
            {
                return Ok(handle);
            }
        }

        let _source = self
            .get_or_download_cached_file(file_id, options.clone(), progress_listener)
            .await?;
        match variant.kind {
            FileVariantKind::CenterCrop => {
                let width = variant
                    .width
                    .ok_or_else(|| SdkError::invalid_input("center_crop variant requires width"))?;
                let height = variant.height.ok_or_else(|| {
                    SdkError::invalid_input("center_crop variant requires height")
                })?;
                let derived_local_path = self.crop_cached_image(file_id, width, height).await?;
                let derived_id = format!("{}__crop_{}x{}", file_id, width, height);
                #[cfg(not(target_arch = "wasm32"))]
                let _ = &derived_local_path;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let mut entry =
                        self.get_disk_cache_entry(&derived_id)
                            .await?
                            .ok_or_else(|| {
                                SdkError::file_operation("crop completed without cache entry")
                            })?;
                    entry.source_file_id = Some(file_id.to_string());
                    entry.variant_key = variant.variant_key();
                    entry.variant_kind = variant.kind.as_key_part();
                    entry.variant_width = Some(width as i64);
                    entry.variant_height = Some(height as i64);
                    entry.format = variant.format.clone().or_else(|| {
                        entry
                            .mime_type
                            .as_deref()
                            .and_then(|mime| mime.split('/').nth(1))
                            .map(ToOwned::to_owned)
                    });
                    entry.cache_state = FILE_CACHE_STATE_COMPLETED.to_string();
                    entry.cache_content_state = FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string();
                    self.upsert_disk_cache_index(&entry).await?;
                    Ok(Self::handle_from_cache_record(&entry, false))
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = derived_local_path;
                    let mut entry =
                        self.get_wasm_cache_entry(&derived_id)
                            .await
                            .ok_or_else(|| {
                                SdkError::file_operation("crop completed without wasm cache entry")
                            })?;
                    entry.source_file_id = Some(file_id.to_string());
                    entry.variant_key = variant.variant_key();
                    entry.variant_kind = variant.kind.as_key_part();
                    entry.variant_width = Some(width as i64);
                    entry.variant_height = Some(height as i64);
                    entry.cache_state = FILE_CACHE_STATE_COMPLETED.to_string();
                    entry.cache_content_state = FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string();
                    self.upsert_wasm_cache_entry(entry.clone()).await;
                    Ok(Self::handle_from_cache_record(&entry, false))
                }
            }
            _ => Err(SdkError::invalid_input(format!(
                "unsupported get_or_download cached variant: {}",
                variant.kind.as_key_part()
            ))),
        }
    }

    /// Returns or prepare file.
    pub async fn get_or_prepare_file<P>(
        &self,
        file_id: &str,
        options: FileAccessOptions,
        progress_listener: Option<P>,
    ) -> SdkResult<UsableFileHandle>
    where
        P: ProgressCallback + 'static,
    {
        if file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("file_id cannot be empty"));
        }
        let cache_options = Self::access_options_to_cache_lookup(&options);
        let variant = options.variant.clone();
        let cached = if let Some(variant) = variant {
            self.get_or_download_cached_variant(file_id, variant, cache_options, progress_listener)
                .await?
        } else {
            self.get_or_download_cached_file(file_id, cache_options, progress_listener)
                .await?
        };

        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cleanup_expired_temporary_usable_files().await;
            let record = self
                .get_disk_cache_entry(&cached.file_id)
                .await?
                .ok_or_else(|| {
                    SdkError::file_operation(format!(
                        "cache entry missing after prepare: {}",
                        cached.file_id
                    ))
                })?;
            if record.cache_state == FILE_CACHE_STATE_NOT_FOUND {
                return Err(SdkError::not_found(format!(
                    "file is known missing in local cache: {}",
                    file_id
                )));
            }
            let cache_path = PathBuf::from(&record.local_path);
            if !tokio::fs::try_exists(&cache_path).await.unwrap_or(false) {
                return Err(SdkError::file_operation(format!(
                    "cache file payload missing: file_id={}, path={}",
                    record.file_id,
                    cache_path.display()
                )));
            }
            match options.security_policy.unwrap_or_default() {
                FileLocalCacheSecurityPolicy::PlaintextCache => {
                    Ok(Self::usable_handle_from_cache_record(
                        &record,
                        cached.cache_hit,
                        format!("stable:{}", record.file_id),
                        record.local_path.clone(),
                        false,
                        None,
                    ))
                }
                FileLocalCacheSecurityPolicy::EncryptedAtRest {
                    temporary_plaintext_ttl_secs,
                } => {
                    let mut handles = self.temporary_usable_files.clone().write_owned().await;
                    let cache_hit = cached.cache_hit;
                    self.with_native_cache(move |cache| {
                        if record.cache_content_state != FILE_CACHE_CONTENT_STATE_PLAINTEXT
                            && record.cache_content_state != FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST
                        {
                            return Err(SdkError::file_operation(format!(
                                "unsupported cache content state for usable file: file_id={}, content_state={}",
                                record.file_id, record.cache_content_state
                            )));
                        }
                        let ttl_secs = temporary_plaintext_ttl_secs.max(1);
                        let expires_at = chrono::Utc::now().timestamp() + ttl_secs as i64;
                        let handle_id = format!("tmp_{}", uuid::Uuid::now_v7());
                        let temporary_path = cache.temporary_usable_file_path(&handle_id);
                        if let Some(parent) = temporary_path.parent() {
                            std::fs::create_dir_all(parent).map_err(|e| {
                                SdkError::file_operation(format!(
                                    "failed to create temporary plaintext directory {}: {}",
                                    parent.display(),
                                    e
                                ))
                            })?;
                        }
                        let temporary_plaintext = if record.cache_content_state
                            == FILE_CACHE_CONTENT_STATE_ENCRYPTED_AT_REST
                        {
                            let encrypted = std::fs::read(&cache_path).map_err(|e| {
                                SdkError::file_operation(format!(
                                    "failed to read encrypted cache file {}: {}",
                                    cache_path.display(),
                                    e
                                ))
                            })?;
                            let key_ref = record.encryption_key.as_deref().ok_or_else(|| {
                                SdkError::file_operation(format!(
                                    "encrypted cache missing key_ref: file_id={}",
                                    record.file_id
                                ))
                            })?;
                            Self::decrypt_file_payload_with_key_ref(&encrypted, key_ref)?
                        } else {
                            std::fs::read(&cache_path).map_err(|e| {
                                SdkError::file_operation(format!(
                                    "failed to read plaintext cache file {}: {}",
                                    cache_path.display(),
                                    e
                                ))
                            })?
                        };
                        std::fs::write(&temporary_path, temporary_plaintext).map_err(|error| {
                            if let Err(cleanup) = std::fs::remove_file(&temporary_path) {
                                if cleanup.kind() != std::io::ErrorKind::NotFound {
                                    tracing::warn!(error = %cleanup, "Partial plaintext cache cleanup failed");
                                }
                            }
                            SdkError::file_operation(format!("failed to write temporary plaintext: {error}"))
                        })?;
                        handles.insert(
                            handle_id.clone(),
                            TemporaryUsableFile {
                                local_path: temporary_path.clone(),
                                expires_at,
                            },
                        );
                        Ok(Self::usable_handle_from_cache_record(
                            &record,
                            cache_hit,
                            handle_id,
                            temporary_path.to_string_lossy().to_string(),
                            true,
                            Some(expires_at),
                        ))
                    }).await
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            let _ = options;
            Ok(UsableFileHandle {
                handle_id: format!("wasm:{}", cached.file_id),
                file_id: cached.file_id,
                source_file_id: cached.source_file_id,
                variant_key: cached.variant_key,
                local_path: cached.local_path,
                mime_type: cached.mime_type,
                size: cached.size,
                cache_hit: cached.cache_hit,
                cache_state: cached.cache_state,
                cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
                is_temporary: false,
                expires_at: None,
            })
        }
    }

    /// Releases usable file.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn release_usable_file(&self, handle_id: &str) -> SdkResult<()> {
        if handle_id.trim().is_empty() {
            return Err(SdkError::invalid_input("handle_id cannot be empty"));
        }
        let handle_id = handle_id.to_owned();
        let mut handles = self.temporary_usable_files.clone().write_owned().await;
        self.with_native_cache(move |_| {
            if let Some(handle) = handles.get(&handle_id) {
                match std::fs::remove_file(&handle.local_path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(SdkError::file_operation(format!(
                            "failed to release temporary plaintext file {}: {error}",
                            handle.local_path.display()
                        )));
                    }
                }
                handles.remove(&handle_id);
            }
            Ok(())
        })
        .await
    }

    /// Returns or prepare media.
    pub async fn get_or_prepare_media<P>(
        &self,
        file_id: &str,
        options: MediaAccessOptions,
        mut progress_listener: Option<P>,
    ) -> SdkResult<UsableMediaResource>
    where
        P: ProgressCallback + 'static,
    {
        if file_id.trim().is_empty() {
            return Err(SdkError::invalid_input("file_id cannot be empty"));
        }

        let mode = options.mode.clone();
        let needs_primary = matches!(
            mode,
            MediaPrepareMode::PrimaryAndCover
                | MediaPrepareMode::PrimaryOnly
                | MediaPrepareMode::CoverThenPrimary
                | MediaPrepareMode::Full
        );
        let needs_cover = matches!(
            mode,
            MediaPrepareMode::PrimaryAndCover
                | MediaPrepareMode::CoverOnly
                | MediaPrepareMode::CoverThenPrimary
                | MediaPrepareMode::Full
        );

        let primary_progress = if needs_primary {
            progress_listener.take()
        } else {
            None
        };
        let cover_progress = if needs_cover && !needs_primary {
            progress_listener
        } else {
            None
        };

        let primary = if needs_primary {
            Some(
                self.get_or_prepare_file(file_id, options.file.clone(), primary_progress)
                    .await?,
            )
        } else {
            None
        };

        let primary_record = {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.get_disk_cache_entry(file_id).await?
            }
            #[cfg(target_arch = "wasm32")]
            {
                self.get_wasm_cache_entry(file_id).await
            }
        };
        let metadata_hint = if primary_record.is_none()
            || primary_record.as_ref().is_some_and(|record| {
                record.media_metadata_json.is_none() || record.media_relation_json.is_none()
            }) {
            Some(self.fetch_file_metadata_hint(file_id).await)
        } else {
            None
        };
        let cover_file_id = options.cover_file_id.clone().or_else(|| {
            primary_record
                .as_ref()
                .and_then(|record| {
                    Self::cover_file_id_from_relation_json(record.media_relation_json.as_deref())
                })
                .or_else(|| {
                    metadata_hint.as_ref().and_then(|hint| {
                        Self::cover_file_id_from_relation_json(hint.media_relation_json.as_deref())
                    })
                })
        });

        let cover = if needs_cover {
            match cover_file_id.as_deref() {
                Some(cover_id) => Some(
                    self.get_or_prepare_file(cover_id, options.file.clone(), cover_progress)
                        .await?,
                ),
                None if matches!(
                    mode,
                    MediaPrepareMode::CoverOnly
                        | MediaPrepareMode::CoverThenPrimary
                        | MediaPrepareMode::Full
                ) =>
                {
                    return Err(SdkError::not_found(format!(
                        "cover file id is not available for media: {}",
                        file_id
                    )));
                }
                None => None,
            }
        } else {
            None
        };

        Ok(UsableMediaResource {
            primary,
            cover,
            primary_file_id: file_id.to_string(),
            cover_file_id,
            media_metadata_json: primary_record
                .as_ref()
                .and_then(|record| record.media_metadata_json.clone())
                .or_else(|| {
                    metadata_hint
                        .as_ref()
                        .and_then(|hint| hint.media_metadata_json.clone())
                }),
            media_relation_json: primary_record
                .as_ref()
                .and_then(|record| record.media_relation_json.clone())
                .or_else(|| {
                    metadata_hint
                        .as_ref()
                        .and_then(|hint| hint.media_relation_json.clone())
                }),
        })
    }

    /// Removes cached variant.
    pub async fn remove_cached_variant(
        &self,
        file_id: &str,
        variant: FileVariantSpec,
    ) -> SdkResult<()> {
        if variant.kind == FileVariantKind::Original {
            return self.remove_cached_file(file_id).await;
        }
        if let Some(handle) = self.probe_cached_file(file_id, Some(variant)).await? {
            self.remove_cached_file(&handle.file_id).await?;
        }
        Ok(())
    }

    /// Removes cached file family.
    pub async fn remove_cached_file_family(&self, file_id: &str) -> SdkResult<()> {
        for record in self.cached_file_family_records(file_id).await? {
            self.remove_cached_file(&record.file_id).await?;
            self.remove_file_send_records_for_file(&record.file_id)
                .await?;
        }
        self.remove_file_send_records_for_file(file_id).await?;
        Ok(())
    }

    /// Returns the cached file family records.
    pub(super) async fn cached_file_family_records(
        &self,
        file_id: &str,
    ) -> SdkResult<Vec<MediaFileCacheRecord>> {
        #[cfg(not(target_arch = "wasm32"))]
        let records = self.list_native_cache_records().await?;
        #[cfg(target_arch = "wasm32")]
        let records = self.list_wasm_cache_records().await;

        Ok(records
            .into_iter()
            .filter(|record| {
                record.file_id == file_id || record.source_file_id.as_deref() == Some(file_id)
            })
            .collect())
    }

    /// Searches hits locally.
    pub(super) fn search_hits_locally(
        mut hits: Vec<FileCacheSearchHit>,
        query: &FileCacheSearchQuery,
    ) -> Vec<FileCacheSearchHit> {
        if let Some(bucket) = query.bucket.as_ref() {
            hits.retain(|h| &h.bucket == bucket);
        }
        if let Some(domain) = query.domain.as_ref() {
            hits.retain(|h| &h.domain == domain);
        }
        if let Some(scene_key) = query.scene_key.as_ref() {
            hits.retain(|h| h.scene_key.as_deref() == Some(scene_key.as_str()));
        }
        if let Some(prefix) = query.mime_prefix.as_ref() {
            hits.retain(|h| {
                h.mime_type
                    .as_ref()
                    .map(|mime| mime.starts_with(prefix))
                    .unwrap_or(false)
            });
        }
        if let Some(keyword) = query.keyword.as_ref() {
            let needle = keyword.to_ascii_lowercase();
            hits.retain(|h| {
                h.file_id.to_ascii_lowercase().contains(&needle)
                    || h.mime_type
                        .as_ref()
                        .map(|mime| mime.to_ascii_lowercase().contains(&needle))
                        .unwrap_or(false)
                    || h.scene_key
                        .as_ref()
                        .map(|scene| scene.to_ascii_lowercase().contains(&needle))
                        .unwrap_or(false)
            });
        }
        hits.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        hits.truncate(query.limit.max(1));
        hits
    }

    /// Returns cache stats report.
    pub async fn get_cache_stats_report(&self) -> SdkResult<FileCacheStatsReport> {
        #[cfg(not(target_arch = "wasm32"))]
        let records = self.list_native_cache_records().await?;
        #[cfg(target_arch = "wasm32")]
        let records = self.list_wasm_cache_records().await;

        let mut report = FileCacheStatsReport::default();
        for record in records {
            let size = record.file_size.max(0) as u64;
            report.total_files = report.total_files.saturating_add(1);
            report.total_size_bytes = report.total_size_bytes.saturating_add(size);

            let bucket_entry = report.by_bucket.entry(record.bucket.clone()).or_default();
            bucket_entry.file_count = bucket_entry.file_count.saturating_add(1);
            bucket_entry.total_size_bytes = bucket_entry.total_size_bytes.saturating_add(size);

            let domain_entry = report.by_domain.entry(record.domain.clone()).or_default();
            domain_entry.file_count = domain_entry.file_count.saturating_add(1);
            domain_entry.total_size_bytes = domain_entry.total_size_bytes.saturating_add(size);

            if let Some(scene_key) = record.scene_key {
                let scene_entry = report.by_scene.entry(scene_key).or_default();
                scene_entry.file_count = scene_entry.file_count.saturating_add(1);
                scene_entry.total_size_bytes = scene_entry.total_size_bytes.saturating_add(size);
            }
        }

        Ok(report)
    }

    /// Reconciles cache index.
    pub async fn reconcile_cache_index(&self) -> SdkResult<FileCacheReconcileReport> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.with_native_cache(Self::reconcile_native_cache).await
        }

        #[cfg(target_arch = "wasm32")]
        {
            let mut report = FileCacheReconcileReport::default();
            if !self.wasm_cache_enabled() {
                return Ok(report);
            }
            for record in self.list_wasm_cache_records().await {
                if record.cache_state == FILE_CACHE_STATE_NOT_FOUND {
                    continue;
                }
                if self.get_wasm_cache_payload(&record.file_id).await.is_none() {
                    self.remove_wasm_cache_entry(&record.file_id).await;
                    report.removed_missing_index_entries =
                        report.removed_missing_index_entries.saturating_add(1);
                }
            }
            Ok(report)
        }
    }

    /// Reconciles the native index and files as one operation under the cache lock.
    #[cfg(not(target_arch = "wasm32"))]
    fn reconcile_native_cache(&self) -> SdkResult<FileCacheReconcileReport> {
        let mut report = FileCacheReconcileReport::default();
        if !self.disk_cache_enabled {
            return Ok(report);
        }

        let records = self.list_native_cache_records_sync()?;
        let mut indexed_paths = std::collections::HashSet::new();
        for record in records {
            if record.cache_state == FILE_CACHE_STATE_NOT_FOUND {
                continue;
            }
            let path = PathBuf::from(&record.local_path);
            indexed_paths.insert(path.clone());
            if !path.exists() {
                self.remove_disk_cache_index_sync(&record.file_id)?;
                report.removed_missing_index_entries =
                    report.removed_missing_index_entries.saturating_add(1);
            }
        }

        if self.disk_cache_dir.exists() {
            for entry in std::fs::read_dir(&self.disk_cache_dir).map_err(|e| {
                SdkError::file_operation(format!("failed to scan disk cache dir: {}", e))
            })? {
                let entry = entry.map_err(|e| {
                    SdkError::file_operation(format!("failed to read disk cache entry: {}", e))
                })?;
                let path = entry.path();
                if !path.is_file() || indexed_paths.contains(&path) {
                    continue;
                }
                if !self.is_managed_disk_cache_data_path(&path) {
                    continue;
                }
                let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                std::fs::remove_file(&path).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to remove orphan cache file {}: {}",
                        path.display(),
                        e
                    ))
                })?;
                report.removed_orphan_files = report.removed_orphan_files.saturating_add(1);
                report.removed_orphan_bytes = report.removed_orphan_bytes.saturating_add(size);
            }
        }
        Ok(report)
    }

    /// Sets cache cleanup policy.
    pub async fn set_cache_cleanup_policy(&self, policy: FileCacheCleanupPolicy) {
        *self.cache_cleanup_policy.write().await = policy;
    }

    /// Returns cache cleanup policy.
    pub async fn get_cache_cleanup_policy(&self) -> FileCacheCleanupPolicy {
        self.cache_cleanup_policy.read().await.clone()
    }

    /// Sets file search provider.
    pub async fn set_file_search_provider(&self, provider: Option<Arc<dyn FileSearchProvider>>) {
        *self.search_provider.write().await = provider;
    }

    /// Searches cached files.
    pub async fn search_cached_files(
        &self,
        query: FileCacheSearchQuery,
    ) -> SdkResult<Vec<FileCacheSearchHit>> {
        #[cfg(not(target_arch = "wasm32"))]
        let records = self.list_native_cache_records().await?;
        #[cfg(target_arch = "wasm32")]
        let records = self.list_wasm_cache_records().await;

        let hits: Vec<FileCacheSearchHit> =
            records.iter().map(Self::record_to_search_hit).collect();
        if let Some(provider) = self.search_provider.read().await.clone() {
            return provider.search(&query, &hits);
        }
        Ok(Self::search_hits_locally(hits, &query))
    }

    /// Enforces cache cleanup policy.
    pub async fn enforce_cache_cleanup_policy(&self) -> SdkResult<usize> {
        let policy = self.cache_cleanup_policy.read().await.clone();
        if policy.max_size_bytes == 0 {
            return Ok(0);
        }
        let _ = self.reconcile_cache_index().await?;
        let current_size = self.get_cache_size().await;
        if current_size <= policy.max_size_bytes {
            return Ok(0);
        }
        let target = policy.target_size_bytes.min(policy.max_size_bytes);
        let query = FileCacheSearchQuery {
            limit: usize::MAX,
            ..FileCacheSearchQuery::default()
        };
        let mut records = self.search_cached_files(query).await?;
        match policy.strategy {
            FileCacheCleanupStrategy::OldestFirst => {
                records.sort_by(|a, b| a.updated_at.cmp(&b.updated_at))
            }
            FileCacheCleanupStrategy::LargestFirst => {
                records.sort_by(|a, b| b.file_size.cmp(&a.file_size))
            }
            FileCacheCleanupStrategy::LeastRecentlyUsed => {
                records.sort_by(|a, b| a.updated_at.cmp(&b.updated_at))
            }
            FileCacheCleanupStrategy::LeastActiveScene => {
                let mut scene_counts: HashMap<String, usize> = HashMap::new();
                for record in &records {
                    let key = record
                        .scene_key
                        .clone()
                        .unwrap_or_else(|| "__none__".to_string());
                    *scene_counts.entry(key).or_insert(0) += 1;
                }
                records.sort_by(|a, b| {
                    let a_key = a
                        .scene_key
                        .clone()
                        .unwrap_or_else(|| "__none__".to_string());
                    let b_key = b
                        .scene_key
                        .clone()
                        .unwrap_or_else(|| "__none__".to_string());
                    let a_count = scene_counts.get(&a_key).copied().unwrap_or(0);
                    let b_count = scene_counts.get(&b_key).copied().unwrap_or(0);
                    a_count
                        .cmp(&b_count)
                        .then_with(|| a.updated_at.cmp(&b.updated_at))
                });
            }
        }
        let keep = policy.keep_recent_files.min(records.len());
        if keep > 0 {
            let end = records.len();
            let start = end.saturating_sub(keep);
            records.drain(start..end);
        }
        let mut deleted = 0usize;
        let mut rolling_size = current_size;
        for record in records {
            if rolling_size <= target {
                break;
            }
            let family_records = self.cached_file_family_records(&record.file_id).await?;
            if family_records.is_empty() {
                self.remove_cached_file(&record.file_id).await?;
                rolling_size = rolling_size.saturating_sub(record.file_size.max(0) as u64);
                deleted = deleted.saturating_add(1);
                continue;
            }

            let family_size = family_records.iter().fold(0_u64, |total, entry| {
                total.saturating_add(entry.file_size.max(0) as u64)
            });
            let family_count = family_records.len();
            for family_record in family_records {
                self.remove_cached_file(&family_record.file_id).await?;
                self.remove_file_send_records_for_file(&family_record.file_id)
                    .await?;
            }
            self.remove_file_send_records_for_file(&record.file_id)
                .await?;
            rolling_size = rolling_size.saturating_sub(family_size);
            deleted = deleted.saturating_add(family_count);
        }
        Ok(deleted)
    }
}
