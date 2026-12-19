//! `FileManager`: construction, storage-backend selection and cache-index initialisation.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

/// SQLite path sentinel that means "private, process-local, non-persistent database".
#[cfg(not(target_arch = "wasm32"))]
const IN_MEMORY_DB_PATH: &str = crate::storage_layout::IN_MEMORY_STORAGE_PATH;

impl FileManager {
    /// Returns the storage backend for the file transfer / multipart / send-record / resource
    /// task stores, derived from the SDK storage backend by suffixing the database path.
    ///
    /// The in-memory sentinel `":memory:"` is NOT suffixed: `":memory:.file_tasks.sqlite"` is a
    /// real relative file in the process CWD, which every `FileManager` in the process (and every
    /// later run) would share, so one manager's startup restore would re-run another manager's
    /// unfinished tasks (BugFix-20261028-sdk-file-task-store-isolation). In-memory SQLite therefore
    /// stays a private `":memory:"` connection per store.
    pub(super) fn file_task_storage_backend(
        backend: &crate::storage::StorageBackend,
    ) -> crate::storage::StorageBackend {
        let derived = match backend {
            #[cfg(not(target_arch = "wasm32"))]
            crate::storage::StorageBackend::Rusqlite { path } if path == IN_MEMORY_DB_PATH => {
                crate::storage::StorageBackend::Rusqlite {
                    path: IN_MEMORY_DB_PATH.to_string(),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            crate::storage::StorageBackend::Rusqlite { path } => {
                crate::storage::StorageBackend::Rusqlite {
                    path: crate::storage_layout::sidecar_path(
                        path,
                        crate::storage_layout::FILE_TASKS_SQLITE_SUFFIX,
                    ),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            crate::storage::StorageBackend::Redb { path } => crate::storage::StorageBackend::Redb {
                path: format!("{path}.file_tasks.redb"),
            },
            #[cfg(target_arch = "wasm32")]
            crate::storage::StorageBackend::IndexedDb { database_name } => {
                crate::storage::StorageBackend::IndexedDb {
                    database_name: crate::storage_layout::wasm_store_name(
                        database_name,
                        "file_tasks",
                    ),
                }
            }
            #[cfg(target_arch = "wasm32")]
            crate::storage::StorageBackend::SqliteWasm { database_name } => {
                crate::storage::StorageBackend::SqliteWasm {
                    database_name: crate::storage_layout::wasm_store_name(
                        database_name,
                        "file_tasks",
                    ),
                }
            }
            crate::storage::StorageBackend::Memory => crate::storage::StorageBackend::Memory,
        };
        tracing::debug!(
            input = ?backend,
            output = ?derived,
            "file_task_storage_backend derived file-task store backend"
        );
        derived
    }

    /// Sanitizes variant component.
    pub(super) fn sanitize_variant_component(value: &str) -> String {
        value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// Normalizes cache record.
    pub(super) fn normalize_cache_record(mut record: MediaFileCacheRecord) -> MediaFileCacheRecord {
        if record.source_file_id.is_none() {
            record.source_file_id = Some(
                record
                    .server_file_id
                    .clone()
                    .unwrap_or_else(|| record.file_id.clone()),
            );
        }
        if record.variant_key.trim().is_empty() {
            record.variant_key = FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string();
        }
        if record.variant_kind.trim().is_empty() {
            record.variant_kind = FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string();
        }
        if record.cache_state.trim().is_empty() {
            record.cache_state = FILE_CACHE_STATE_COMPLETED.to_string();
        }
        if record.cache_content_state.trim().is_empty() {
            record.cache_content_state = FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string();
        }
        record
    }

    /// Reads cache record from sqlite row.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read_cache_record_from_sqlite_row(
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<MediaFileCacheRecord> {
        Ok(Self::normalize_cache_record(MediaFileCacheRecord {
            file_id: row.get(0)?,
            server_file_id: row.get(1)?,
            bucket: row.get(2)?,
            domain: row.get(3)?,
            scene_key: row.get(4)?,
            mime_type: row.get(5)?,
            md5: row.get(6)?,
            encrypt_type: row.get(7)?,
            encryption_key: row.get(8)?,
            content_type: row.get(9)?,
            file_size: row.get(10)?,
            local_path: row.get(11)?,
            status: row.get(12)?,
            source: row.get(13)?,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
            last_accessed_at: row.get(16)?,
            source_file_id: row.get(17)?,
            variant_key: row.get(18)?,
            variant_kind: row.get(19)?,
            variant_width: row.get(20)?,
            variant_height: row.get(21)?,
            format: row.get(22)?,
            quality: row.get(23)?,
            cache_state: row.get(24)?,
            negative_cached_at: row.get(25)?,
            cache_content_state: row.get(26)?,
            media_metadata_json: row.get(27)?,
            media_relation_json: row.get(28)?,
        }))
    }

    /// Returns the completed cache record.
    #[expect(
        clippy::too_many_arguments,
        reason = "Mirrors fields shared by the existing native cache writers"
    )]
    pub(super) fn completed_cache_record(
        file_id: String,
        server_file_id: Option<String>,
        bucket: String,
        domain: String,
        scene_key: Option<String>,
        mime_type: Option<String>,
        md5: Option<String>,
        encrypt_type: i32,
        encryption_key: Option<String>,
        content_type: Option<i32>,
        file_size: i64,
        local_path: String,
        source: String,
    ) -> MediaFileCacheRecord {
        let now = chrono::Utc::now().timestamp();
        MediaFileCacheRecord {
            source_file_id: Some(server_file_id.clone().unwrap_or_else(|| file_id.clone())),
            file_id,
            server_file_id,
            bucket,
            domain,
            scene_key,
            mime_type,
            md5,
            encrypt_type,
            encryption_key,
            content_type,
            file_size,
            local_path,
            status: FILE_CACHE_STATE_COMPLETED.to_string(),
            source,
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            variant_key: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            variant_kind: FILE_CACHE_ORIGINAL_VARIANT_KEY.to_string(),
            variant_width: None,
            variant_height: None,
            format: None,
            quality: None,
            cache_state: FILE_CACHE_STATE_COMPLETED.to_string(),
            negative_cached_at: None,
            cache_content_state: FILE_CACHE_CONTENT_STATE_PLAINTEXT.to_string(),
            media_metadata_json: None,
            media_relation_json: None,
        }
    }

    /// Returns the not found cache record.
    pub(super) fn not_found_cache_record(
        file_id: String,
        bucket: String,
        source: String,
    ) -> MediaFileCacheRecord {
        let now = chrono::Utc::now().timestamp();
        MediaFileCacheRecord {
            file_id: file_id.clone(),
            server_file_id: Some(file_id.clone()),
            source_file_id: Some(file_id),
            bucket,
            domain: default_file_domain(),
            local_path: String::new(),
            status: FILE_CACHE_STATE_NOT_FOUND.to_string(),
            source,
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            cache_state: FILE_CACHE_STATE_NOT_FOUND.to_string(),
            negative_cached_at: Some(now),
            ..MediaFileCacheRecord::default()
        }
    }

    /// Returns whether negative cache fresh holds.
    pub(super) fn is_negative_cache_fresh(record: &MediaFileCacheRecord, ttl_secs: u64) -> bool {
        if record.cache_state != FILE_CACHE_STATE_NOT_FOUND {
            return false;
        }
        let Some(cached_at) = record.negative_cached_at else {
            return false;
        };
        let now = chrono::Utc::now().timestamp();
        now.saturating_sub(cached_at) <= ttl_secs as i64
    }

    /// Returns whether not found error holds.
    pub(super) fn is_not_found_error(error: &SdkError) -> bool {
        match error {
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::Api { code, .. },
                ..
            } => *code == 404,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotFound(_),
                ..
            } => true,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::FileOperationError(message),
                ..
            }
            | crate::SdkError {
                diagnostic: crate::SdkErrorKind::NetworkError(message),
                ..
            }
            | crate::SdkError {
                diagnostic: crate::SdkErrorKind::Unknown(message),
                ..
            } => {
                let lower = message.to_ascii_lowercase();
                lower.contains("404") || lower.contains("not found")
            }
            _ => false,
        }
    }

    /// 异步绑定协议 runtime 到底层 `FileClient`。
    #[cfg(feature = "im")]
    pub async fn set_protocol_runtime(
        &self,
        runtime: &crate::im_protocol_adapter::ProtocolClientRuntime,
    ) {
        let _ = runtime.set_app_id(self.app_id);
        self.file_client.set_protocol_runtime(runtime).await;
    }

    /// 同步尝试绑定协议 runtime（用于不能 `await` 的路径）。
    #[cfg(feature = "im")]
    pub fn try_set_protocol_runtime(
        &self,
        runtime: &crate::im_protocol_adapter::ProtocolClientRuntime,
    ) -> SdkResult<()> {
        runtime.set_app_id(self.app_id)?;
        self.file_client.try_set_protocol_runtime(runtime)
    }

    /// 异步绑定协议 transport 封装。
    #[cfg(feature = "im")]
    pub async fn set_protocol_client(
        &self,
        protocol_client: crate::file_protocol_client::FileProtocolClient,
    ) {
        self.file_client.set_protocol_client(protocol_client).await;
    }

    /// 同步尝试绑定协议 transport 封装。
    #[cfg(feature = "im")]
    pub fn try_set_protocol_client(
        &self,
        protocol_client: crate::file_protocol_client::FileProtocolClient,
    ) -> SdkResult<()> {
        self.file_client.try_set_protocol_client(protocol_client)
    }

    /// Drain diagnostic events captured by the dedicated file-transfer runtime.
    #[cfg(feature = "im")]
    pub fn drain_file_runtime_diagnostics(
        &self,
    ) -> Vec<crate::im_protocol_adapter::FileRuntimeDiagnostic> {
        self.file_client.drain_file_runtime_diagnostics()
    }

    /// Set file transport mode.
    pub fn set_file_transport_mode(&self, mode: FileTransportMode) {
        let _ = self.file_client.try_set_file_transport_mode(mode);
    }

    /// Create a new file manager
    pub async fn new(file_client: FileClient) -> SdkResult<Self> {
        let app_id = file_client.app_id();
        Self::new_with_storage_options_and_app_id(file_client, None, None, app_id).await
    }

    /// Create a file manager with optional persistent storage root path.
    ///
    /// `storage_path` is the SDK storage **directory** (D-SDK-FFI-01, see
    /// [`crate::storage_layout`]). When it is provided on native platforms, the file cache
    /// directory and metadata DB are placed under:
    /// - `<storage_path>/file_cache/`
    pub async fn new_with_storage_path(
        file_client: FileClient,
        _storage_path: Option<String>,
    ) -> SdkResult<Self> {
        let app_id = file_client.app_id();
        Self::new_with_storage_options_and_app_id(file_client, _storage_path, None, app_id).await
    }

    /// Create a file manager with storage root and backend hints from SDK config.
    pub async fn new_with_storage_options(
        file_client: FileClient,
        _storage_path: Option<String>,
        _storage_backend: Option<crate::storage::StorageBackend>,
    ) -> SdkResult<Self> {
        let app_id = file_client.app_id();
        Self::new_with_storage_options_and_app_id(
            file_client,
            _storage_path,
            _storage_backend,
            app_id,
        )
        .await
    }

    /// Create a file manager with explicit app_id scope for cache namespace isolation.
    pub async fn new_with_storage_options_and_app_id(
        mut file_client: FileClient,
        _storage_path: Option<String>,
        _storage_backend: Option<crate::storage::StorageBackend>,
        app_id: i64,
    ) -> SdkResult<Self> {
        let normalized_app_id = app_id.max(0);
        // Keep requests on the same app as the cache even if a caller reconfigures a clone.
        file_client.app_id = Arc::new(AtomicI64::new(normalized_app_id));
        #[cfg(not(target_arch = "wasm32"))]
        let cache_index_backend = match _storage_backend.as_ref() {
            Some(crate::storage::StorageBackend::Memory) => NativeCacheIndexBackend::Memory,
            Some(crate::storage::StorageBackend::Redb { .. }) => NativeCacheIndexBackend::Redb,
            Some(crate::storage::StorageBackend::Rusqlite { .. }) => {
                NativeCacheIndexBackend::Rusqlite
            }
            None => NativeCacheIndexBackend::Rusqlite,
        };
        #[cfg(not(target_arch = "wasm32"))]
        let disk_cache_enabled = cache_index_backend != NativeCacheIndexBackend::Memory;
        #[cfg(target_arch = "wasm32")]
        let wasm_cache_backend = match _storage_backend.as_ref() {
            Some(crate::storage::StorageBackend::Memory) => WasmCacheIndexBackend::Memory,
            Some(crate::storage::StorageBackend::IndexedDb { .. }) => {
                WasmCacheIndexBackend::IndexedDb
            }
            Some(crate::storage::StorageBackend::SqliteWasm { .. }) => {
                WasmCacheIndexBackend::SqliteWasm
            }
            None => WasmCacheIndexBackend::IndexedDb,
        };
        #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
        let wasm_indexeddb_blob_store = if wasm_cache_backend == WasmCacheIndexBackend::IndexedDb {
            let db_name = match _storage_backend.as_ref() {
                Some(crate::storage::StorageBackend::IndexedDb { database_name })
                    if !database_name.is_empty() =>
                {
                    database_name.clone()
                }
                _ => format!("mp_file_cache_indexeddb_app_{}", normalized_app_id),
            };
            match WasmIndexedDbBlobStore::new(&db_name).await {
                Ok(store) => Some(std::rc::Rc::new(store)),
                Err(err) => {
                    tracing::warn!(
                        "Failed to initialize IndexedDB file cache persistence (cache disabled for current wasm session): {}",
                        err
                    );
                    None
                }
            }
        } else {
            None
        };
        #[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
        let wasm_sqlite_storage = if wasm_cache_backend == WasmCacheIndexBackend::SqliteWasm {
            let db_name = match _storage_backend.as_ref() {
                Some(crate::storage::StorageBackend::SqliteWasm { database_name })
                    if !database_name.is_empty() =>
                {
                    database_name.clone()
                }
                _ => format!("mp_file_cache_sqlite_app_{}.db", normalized_app_id),
            };
            match crate::storage_legacy::WasmFileCacheStorage::new(
                &db_name,
                WASM_MEDIA_CACHE_PAYLOAD_PREFIX,
            )
            .await
            {
                Ok(storage) => Some(storage),
                Err(err) => {
                    tracing::warn!(
                        "Failed to initialize sqlite-wasm file cache persistence (cache disabled for current wasm session): {}",
                        err
                    );
                    None
                }
            }
        } else {
            None
        };

        #[cfg(not(target_arch = "wasm32"))]
        let disk_cache_dir = if let Some(path) = _storage_path.as_ref().filter(|p| !p.is_empty()) {
            PathBuf::from(path).join(crate::storage_layout::FILE_CACHE_DIR_NAME)
        } else {
            std::env::temp_dir().join("mp_file_cache")
        };
        #[cfg(not(target_arch = "wasm32"))]
        let disk_cache_db_path = disk_cache_dir.join("file_cache_index.sqlite");
        #[cfg(not(target_arch = "wasm32"))]
        let disk_cache_redb_path = disk_cache_dir.join("file_cache_index.redb");
        #[cfg(not(target_arch = "wasm32"))]
        if disk_cache_enabled {
            let cache_dir = disk_cache_dir.clone();
            let sqlite_path = disk_cache_db_path.clone();
            let redb_path = disk_cache_redb_path.clone();
            let backend = cache_index_backend;
            tokio::task::spawn_blocking(move || {
                Self::init_native_cache_index(&backend, &cache_dir, &sqlite_path, &redb_path)
            })
            .await
            .map_err(|error| {
                SdkError::file_operation(format!("initialize native cache failed: {error}"))
            })??;
        }

        let transfer_task_store: Arc<dyn crate::file_transfer::FileTransferTaskStore> =
            if let Some(storage_backend) = _storage_backend.as_ref() {
                let file_storage_backend = Self::file_task_storage_backend(storage_backend);
                match crate::storage::StorageFactory::create_sdk_storage_with_app_id(
                    &file_storage_backend,
                    normalized_app_id,
                )
                .await
                {
                    Ok(storage) => Arc::new(SdkStorageFileTransferTaskStore::new(storage)),
                    Err(err) => {
                        tracing::warn!(
                            "Failed to initialize persistent file transfer task store (falling back to memory): {}",
                            err
                        );
                        Arc::new(crate::file_transfer::MemoryFileTransferTaskStore::new())
                    }
                }
            } else {
                Arc::new(crate::file_transfer::MemoryFileTransferTaskStore::new())
            };
        let restored_transfer_tasks = match transfer_task_store.load_tasks().await {
            Ok(tasks) => tasks,
            Err(err) => {
                tracing::warn!(
                    "Failed to restore file transfer task snapshots (continuing with empty queue history): {}",
                    err
                );
                Vec::new()
            }
        };
        let multipart_transfer_state_store: Arc<dyn FileMultipartTransferStateStore> = if let Some(
            storage_backend,
        ) =
            _storage_backend.as_ref()
        {
            let file_storage_backend = Self::file_task_storage_backend(storage_backend);
            match crate::storage::StorageFactory::create_sdk_storage_with_app_id(
                &file_storage_backend,
                normalized_app_id,
            )
            .await
            {
                Ok(storage) => Arc::new(SdkStorageFileMultipartTransferStateStore::new(storage)),
                Err(err) => {
                    tracing::warn!(
                            "Failed to initialize persistent multipart transfer state store (falling back to memory): {}",
                            err
                        );
                    Arc::new(MemoryFileMultipartTransferStateStore::new())
                }
            }
        } else {
            Arc::new(MemoryFileMultipartTransferStateStore::new())
        };
        let file_send_record_store: Arc<dyn FileSendRecordStore> = if let Some(storage_backend) =
            _storage_backend.as_ref()
        {
            let file_storage_backend = Self::file_task_storage_backend(storage_backend);
            match crate::storage::StorageFactory::create_sdk_storage_with_app_id(
                &file_storage_backend,
                normalized_app_id,
            )
            .await
            {
                Ok(storage) => Arc::new(SdkStorageFileSendRecordStore::new(storage)),
                Err(err) => {
                    tracing::warn!(
                            "Failed to initialize persistent file send record store (falling back to memory): {}",
                            err
                        );
                    Arc::new(MemoryFileSendRecordStore::new())
                }
            }
        } else {
            Arc::new(MemoryFileSendRecordStore::new())
        };
        let file_resource_task_store: Arc<dyn FileResourceTaskStore> = if let Some(
            storage_backend,
        ) =
            _storage_backend.as_ref()
        {
            let file_storage_backend = Self::file_task_storage_backend(storage_backend);
            match crate::storage::StorageFactory::create_sdk_storage_with_app_id(
                &file_storage_backend,
                normalized_app_id,
            )
            .await
            {
                Ok(storage) => Arc::new(SdkStorageFileResourceTaskStore::new(storage)),
                Err(err) => {
                    tracing::warn!(
                            "Failed to initialize persistent file resource task store (falling back to memory): {}",
                            err
                        );
                    Arc::new(MemoryFileResourceTaskStore::new())
                }
            }
        } else {
            Arc::new(MemoryFileResourceTaskStore::new())
        };
        #[cfg(target_arch = "wasm32")]
        let wasm_cache_entries = Arc::new(RwLock::new(HashMap::new()));
        #[cfg(target_arch = "wasm32")]
        let wasm_queue_cache = Some(WasmQueueDownloadCache {
            backend: wasm_cache_backend,
            app_id: normalized_app_id,
            #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
            indexeddb_blob_store: wasm_indexeddb_blob_store
                .as_ref()
                .map(|store| std::rc::Rc::clone(store)),
            #[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
            sqlite_storage: wasm_sqlite_storage.clone(),
            entries: wasm_cache_entries.clone(),
        });

        let manager = Self {
            file_client: file_client.clone(),
            app_id: normalized_app_id,
            cache: Arc::new(RwLock::new(std::collections::HashMap::new())),
            cache_size: Arc::new(RwLock::new(0)),
            // Disable in-memory file cache by default to avoid OOM on large media files.
            max_cache_size: 0,
            memory_cache_enabled: false,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_enabled,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_io: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            cache_index_backend,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_dir,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_db_path,
            #[cfg(not(target_arch = "wasm32"))]
            disk_cache_redb_path,
            #[cfg(not(target_arch = "wasm32"))]
            memory_cache_index: Arc::new(StdMutex::new(HashMap::new())),
            #[cfg(not(target_arch = "wasm32"))]
            temporary_usable_files: Arc::new(RwLock::new(HashMap::new())),
            #[cfg(target_arch = "wasm32")]
            wasm_cache_backend,
            #[cfg(all(target_arch = "wasm32", feature = "client-storage-indexeddb"))]
            wasm_indexeddb_blob_store,
            #[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
            wasm_sqlite_storage,
            #[cfg(target_arch = "wasm32")]
            wasm_cache_entries,
            chunk_size: 1024 * 1024, // 1MB default chunk size
            upload_sessions: Arc::new(RwLock::new(HashMap::new())),
            transfer_queue: FileTransferQueue::new_with_task_store_and_restored_tasks(
                Arc::new(CoreFileTransferExecutor {
                    file_client: file_client.clone(),
                    multipart_transfer_state_store: multipart_transfer_state_store.clone(),
                    #[cfg(target_arch = "wasm32")]
                    wasm_queue_cache,
                }),
                3,
                3,
                transfer_task_store,
                restored_transfer_tasks,
            ),
            multipart_transfer_state_store,
            file_send_record_store,
            file_resource_task_store,
            media_tasks: Arc::new(RwLock::new(HashMap::new())),
            media_task_cancellations: Arc::new(StdMutex::new(HashMap::new())),
            cache_cleanup_policy: Arc::new(RwLock::new(FileCacheCleanupPolicy::default())),
            search_provider: Arc::new(RwLock::new(None)),
            #[cfg(not(target_arch = "wasm32"))]
            platform_video_transcoder: Arc::new(RwLock::new(None)),
            #[cfg(not(target_arch = "wasm32"))]
            platform_media_processor: Arc::new(RwLock::new(None)),
            #[cfg(not(target_arch = "wasm32"))]
            platform_media_composition_processor: Arc::new(RwLock::new(None)),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            test_sdk_ffmpeg_transcode_result: Arc::new(RwLock::new(None)),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            test_video_cover_extract_result: Arc::new(RwLock::new(None)),
        };
        #[cfg(not(target_arch = "wasm32"))]
        manager.restore_file_resource_tasks_from_snapshots().await;
        Ok(manager)
    }

    /// Initializes the persistent index selected for this cache directory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn init_native_cache_index(
        backend: &NativeCacheIndexBackend,
        cache_dir: &Path,
        sqlite_path: &Path,
        redb_path: &Path,
    ) -> SdkResult<()> {
        match backend {
            NativeCacheIndexBackend::Rusqlite => {
                Self::init_disk_cache_index(cache_dir, sqlite_path)
            }
            NativeCacheIndexBackend::Redb => Self::init_redb_cache_index(cache_dir, redb_path),
            NativeCacheIndexBackend::Memory => Ok(()),
        }
    }

    /// Initializes disk cache index.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn init_disk_cache_index(disk_cache_dir: &Path, db_path: &Path) -> SdkResult<()> {
        std::fs::create_dir_all(disk_cache_dir).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to create file cache directory {}: {}",
                disk_cache_dir.display(),
                e
            ))
        })?;

        let conn = rusqlite::Connection::open(db_path).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to open file cache index db {}: {}",
                db_path.display(),
                e
            ))
        })?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS media_file_cache_schema_meta (version INTEGER NOT NULL)",
            [],
        )
        .map_err(|e| {
            SdkError::file_operation(format!(
                "failed to create media file cache schema meta table: {}",
                e
            ))
        })?;

        let create_sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                file_id TEXT NOT NULL,
                server_file_id TEXT,
                bucket TEXT NOT NULL DEFAULT 'default',
                domain TEXT NOT NULL DEFAULT 'im',
                scene_key TEXT,
                mime_type TEXT,
                md5 TEXT,
                encrypt_type INTEGER NOT NULL DEFAULT 0,
                encryption_key TEXT,
                content_type INTEGER,
                file_size INTEGER NOT NULL DEFAULT 0,
                local_path TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'completed',
                source TEXT NOT NULL DEFAULT 'download',
                created_at INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0,
                last_accessed_at INTEGER NOT NULL DEFAULT 0,
                source_file_id TEXT,
                variant_key TEXT NOT NULL DEFAULT 'original',
                variant_kind TEXT NOT NULL DEFAULT 'original',
                variant_width INTEGER,
                variant_height INTEGER,
                format TEXT,
                quality INTEGER,
                cache_state TEXT NOT NULL DEFAULT 'completed',
                negative_cached_at INTEGER,
                cache_content_state TEXT NOT NULL DEFAULT 'plaintext',
                media_metadata_json TEXT,
                media_relation_json TEXT,
                PRIMARY KEY (file_id)
            );
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_bucket ON {table}(bucket);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_domain ON {table}(domain);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_scene_key ON {table}(scene_key);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_updated_at ON {table}(updated_at);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_last_accessed_at ON {table}(last_accessed_at);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_source_file_id ON {table}(source_file_id);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_variant_key ON {table}(variant_key);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_cache_state ON {table}(cache_state);
            CREATE INDEX IF NOT EXISTS idx_media_file_cache_negative_cached_at ON {table}(negative_cached_at);",
            table = MEDIA_FILE_CACHE_TABLE,
        );

        conn.execute_batch(&create_sql).map_err(|e| {
            SdkError::file_operation(format!("failed to init media file cache table: {}", e))
        })?;

        let has_app_id: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(1) FROM pragma_table_info('{}') WHERE name='app_id'",
                    MEDIA_FILE_CACHE_TABLE
                ),
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let has_domain: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(1) FROM pragma_table_info('{}') WHERE name='domain'",
                    MEDIA_FILE_CACHE_TABLE
                ),
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if has_app_id > 0 || has_domain == 0 {
            let migration_sql = format!(
                "DROP TABLE IF EXISTS {table}_v3;
                 CREATE TABLE {table}_v3 (
                    file_id TEXT NOT NULL,
                    server_file_id TEXT,
                    bucket TEXT NOT NULL DEFAULT 'default',
                    domain TEXT NOT NULL DEFAULT 'im',
                    scene_key TEXT,
                    mime_type TEXT,
                    md5 TEXT,
                    encrypt_type INTEGER NOT NULL DEFAULT 0,
                    encryption_key TEXT,
                    content_type INTEGER,
                    file_size INTEGER NOT NULL DEFAULT 0,
                    local_path TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'completed',
                    source TEXT NOT NULL DEFAULT 'download',
                    created_at INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0,
                    last_accessed_at INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (file_id)
                 );
                 INSERT OR REPLACE INTO {table}_v3 (
                    file_id, server_file_id, bucket, domain, scene_key, mime_type, md5,
                    encrypt_type, encryption_key, content_type, file_size,
                    local_path, status, source, created_at, updated_at, last_accessed_at
                 )
                 SELECT
                    file_id, server_file_id, bucket,
                    COALESCE(domain, 'im'),
                    scene_key,
                    mime_type, md5,
                    encrypt_type, encryption_key, content_type, file_size,
                    local_path, status, source, created_at, updated_at, last_accessed_at
                 FROM {table};
                 DROP TABLE {table};
                 ALTER TABLE {table}_v3 RENAME TO {table};
                 CREATE INDEX IF NOT EXISTS idx_media_file_cache_bucket ON {table}(bucket);
                 CREATE INDEX IF NOT EXISTS idx_media_file_cache_domain ON {table}(domain);
                 CREATE INDEX IF NOT EXISTS idx_media_file_cache_scene_key ON {table}(scene_key);
                 CREATE INDEX IF NOT EXISTS idx_media_file_cache_updated_at ON {table}(updated_at);
                 CREATE INDEX IF NOT EXISTS idx_media_file_cache_last_accessed_at ON {table}(last_accessed_at);",
                table = MEDIA_FILE_CACHE_TABLE
            );
            conn.execute_batch(&migration_sql).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to migrate media file cache table to global file_id scope: {}",
                    e
                ))
            })?;
        }

        for (column, definition) in [
            ("source_file_id", "TEXT"),
            ("variant_key", "TEXT NOT NULL DEFAULT 'original'"),
            ("variant_kind", "TEXT NOT NULL DEFAULT 'original'"),
            ("variant_width", "INTEGER"),
            ("variant_height", "INTEGER"),
            ("format", "TEXT"),
            ("quality", "INTEGER"),
            ("cache_state", "TEXT NOT NULL DEFAULT 'completed'"),
            ("negative_cached_at", "INTEGER"),
            ("cache_content_state", "TEXT NOT NULL DEFAULT 'plaintext'"),
            ("media_metadata_json", "TEXT"),
            ("media_relation_json", "TEXT"),
        ] {
            let exists: i64 = conn
                .query_row(
                    &format!(
                        "SELECT COUNT(1) FROM pragma_table_info('{}') WHERE name=?1",
                        MEDIA_FILE_CACHE_TABLE
                    ),
                    rusqlite::params![column],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if exists == 0 {
                conn.execute(
                    &format!(
                        "ALTER TABLE {table} ADD COLUMN {column} {definition}",
                        table = MEDIA_FILE_CACHE_TABLE
                    ),
                    [],
                )
                .map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to add media cache column {}: {}",
                        column, e
                    ))
                })?;
            }
        }

        let index_sql = format!(
            "CREATE INDEX IF NOT EXISTS idx_media_file_cache_source_file_id ON {table}(source_file_id);
             CREATE INDEX IF NOT EXISTS idx_media_file_cache_variant_key ON {table}(variant_key);
             CREATE INDEX IF NOT EXISTS idx_media_file_cache_cache_state ON {table}(cache_state);
             CREATE INDEX IF NOT EXISTS idx_media_file_cache_negative_cached_at ON {table}(negative_cached_at);",
            table = MEDIA_FILE_CACHE_TABLE
        );
        conn.execute_batch(&index_sql).map_err(|e| {
            SdkError::file_operation(format!("failed to init media variant cache indexes: {}", e))
        })?;

        // Backward compatibility: migrate old minimal table if present.
        let old_table_exists: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM sqlite_master WHERE type='table' AND name='file_cache_entries'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if old_table_exists > 0 {
            let migrate_sql = format!(
                "INSERT OR IGNORE INTO {table}
                    (file_id, local_path, file_size, status, source, domain, created_at, updated_at, last_accessed_at)
                 SELECT
                    file_id, file_path, file_size, 'completed', 'download', 'im', updated_at, updated_at, updated_at
                 FROM file_cache_entries",
                table = MEDIA_FILE_CACHE_TABLE
            );
            let _ = conn.execute(&migrate_sql, []);
            let _ = conn.execute("DROP TABLE IF EXISTS file_cache_entries", []);
        }

        conn.execute("DELETE FROM media_file_cache_schema_meta", [])
            .map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to clear media file cache schema meta row: {}",
                    e
                ))
            })?;
        conn.execute(
            "INSERT INTO media_file_cache_schema_meta (version) VALUES (?1)",
            rusqlite::params![MEDIA_FILE_CACHE_SCHEMA_VERSION],
        )
        .map_err(|e| {
            SdkError::file_operation(format!(
                "failed to set media file cache schema version: {}",
                e
            ))
        })?;
        conn.pragma_update(None, "user_version", MEDIA_FILE_CACHE_SCHEMA_VERSION)
            .map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to set media file cache PRAGMA user_version: {}",
                    e
                ))
            })?;

        Ok(())
    }

    /// Initializes redb cache index.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn init_redb_cache_index(disk_cache_dir: &Path, db_path: &Path) -> SdkResult<()> {
        std::fs::create_dir_all(disk_cache_dir).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to create file cache directory {}: {}",
                disk_cache_dir.display(),
                e
            ))
        })?;

        let db = redb::Database::create(db_path).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to open redb cache index {}: {}",
                db_path.display(),
                e
            ))
        })?;
        let write_txn = db
            .begin_write()
            .map_err(|e| SdkError::file_operation(format!("redb begin_write failed: {}", e)))?;
        {
            let _ = write_txn
                .open_table(MEDIA_FILE_CACHE_REDB_TABLE)
                .map_err(|e| SdkError::file_operation(format!("redb open_table failed: {}", e)))?;
            let mut meta = write_txn
                .open_table(MEDIA_FILE_CACHE_META_TABLE)
                .map_err(|e| {
                    SdkError::file_operation(format!("redb open meta table failed: {}", e))
                })?;
            let current = meta
                .get(MEDIA_FILE_CACHE_SCHEMA_VERSION_KEY)
                .map_err(|e| {
                    SdkError::file_operation(format!("redb read schema version failed: {}", e))
                })?
                .map(|v| v.value())
                .unwrap_or(0);
            if current < MEDIA_FILE_CACHE_SCHEMA_VERSION as u64 {
                meta.insert(
                    MEDIA_FILE_CACHE_SCHEMA_VERSION_KEY,
                    MEDIA_FILE_CACHE_SCHEMA_VERSION as u64,
                )
                .map_err(|e| {
                    SdkError::file_operation(format!("redb write schema version failed: {}", e))
                })?;
            }
        }
        write_txn
            .commit()
            .map_err(|e| SdkError::file_operation(format!("redb commit failed: {}", e)))?;
        Ok(())
    }
}
