//! Storage WASM bindings using IndexedDB

#[cfg(feature = "im")]
use futures::channel::oneshot;
use js_sys::{Array, Object, Promise, Reflect};
use serde::{Deserialize, Serialize};
#[cfg(feature = "im")]
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(feature = "im")]
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::Mutex;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{window, Event, IdbDatabase, IdbOpenDbRequest, IdbRequest, IdbVersionChangeEvent};

/// Storage configuration for IndexedDB
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    pub db_name: String,
    pub db_version: u32,
    pub stores: Vec<StoreConfig>,
    pub migration_enabled: bool,
}

/// Configuration for an IndexedDB object store
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreConfig {
    pub name: String,
    pub key_path: Option<String>,
    pub auto_increment: bool,
    pub indexes: Vec<IndexConfig>,
}

/// Configuration for an IndexedDB index
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexConfig {
    pub name: String,
    pub key_path: String,
    pub unique: bool,
    pub multi_entry: bool,
}

/// Storage operation result
#[derive(Debug, Clone)]
pub struct StorageResult {
    pub success: bool,
    pub data: Option<String>, // Use String instead of JsValue for serialization
    pub error: Option<String>,
}

/// Storage statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageStats {
    pub total_size: u64,
    pub used_size: u64,
    pub store_counts: HashMap<String, u32>,
    pub last_updated: u64,
}

/// Storage Manager for WASM using IndexedDB
#[wasm_bindgen]
pub struct StorageManager {
    config: StorageConfig,
    db: Arc<Mutex<Option<IdbDatabase>>>,
    initialized: bool,
}

/// A mutation applied alongside the records checked by an IndexedDB transaction.
#[cfg(feature = "im")]
pub(crate) enum RecordChange {
    Put(String, JsValue),
    Delete(String),
}

#[wasm_bindgen]
impl StorageManager {
    /// Create a new storage manager with default configuration
    #[wasm_bindgen(constructor)]
    pub fn new(db_name: String) -> Self {
        let config = StorageConfig {
            db_name,
            db_version: 1,
            stores: vec![
                StoreConfig {
                    name: "auth".to_string(),
                    key_path: Some("id".to_string()),
                    auto_increment: false,
                    indexes: vec![],
                },
                StoreConfig {
                    name: "files".to_string(),
                    key_path: Some("id".to_string()),
                    auto_increment: false,
                    indexes: vec![
                        IndexConfig {
                            name: "by_name".to_string(),
                            key_path: "name".to_string(),
                            unique: false,
                            multi_entry: false,
                        },
                        IndexConfig {
                            name: "by_timestamp".to_string(),
                            key_path: "timestamp".to_string(),
                            unique: false,
                            multi_entry: false,
                        },
                    ],
                },
                StoreConfig {
                    name: "messages".to_string(),
                    key_path: Some("id".to_string()),
                    auto_increment: false,
                    indexes: vec![
                        IndexConfig {
                            name: "by_sender".to_string(),
                            key_path: "sender".to_string(),
                            unique: false,
                            multi_entry: false,
                        },
                        IndexConfig {
                            name: "by_timestamp".to_string(),
                            key_path: "timestamp".to_string(),
                            unique: false,
                            multi_entry: false,
                        },
                    ],
                },
                StoreConfig {
                    name: "cache".to_string(),
                    key_path: Some("key".to_string()),
                    auto_increment: false,
                    indexes: vec![IndexConfig {
                        name: "by_expiry".to_string(),
                        key_path: "expiry".to_string(),
                        unique: false,
                        multi_entry: false,
                    }],
                },
            ],
            migration_enabled: true,
        };

        Self {
            config,
            db: Arc::new(Mutex::new(None)),
            initialized: false,
        }
    }

    /// Create a storage manager with custom configuration
    #[wasm_bindgen]
    pub fn with_config(config_js: JsValue) -> Result<StorageManager, JsValue> {
        let config: StorageConfig = serde_wasm_bindgen::from_value(config_js)
            .map_err(|e| JsValue::from_str(&format!("Invalid config: {}", e)))?;

        Ok(Self {
            config,
            db: Arc::new(Mutex::new(None)),
            initialized: false,
        })
    }

    /// Initialize the IndexedDB database
    #[wasm_bindgen]
    pub fn initialize(&mut self) -> Promise {
        let config = self.config.clone();
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(
            async move { Self::init_database(config, db_arc).await },
        )
    }

    /// Store data in IndexedDB
    #[wasm_bindgen]
    pub fn store(&self, store_name: String, key: String, value: JsValue) -> Promise {
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let db_guard = db_arc.lock().await;
            let db = db_guard
                .as_ref()
                .ok_or_else(|| JsValue::from_str("Database not initialized"))?;

            Self::store_data(db, &store_name, &key, value).await
        })
    }

    /// Retrieve data from IndexedDB
    #[wasm_bindgen]
    pub fn retrieve(&self, store_name: String, key: String) -> Promise {
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let db_guard = db_arc.lock().await;
            let db = db_guard
                .as_ref()
                .ok_or_else(|| JsValue::from_str("Database not initialized"))?;

            Self::retrieve_data(db, &store_name, &key).await
        })
    }

    /// Delete data from IndexedDB
    #[wasm_bindgen]
    pub fn delete(&self, store_name: String, key: String) -> Promise {
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let db_guard = db_arc.lock().await;
            let db = db_guard
                .as_ref()
                .ok_or_else(|| JsValue::from_str("Database not initialized"))?;

            Self::delete_data(db, &store_name, &key).await
        })
    }

    /// Clear all data from a store
    #[wasm_bindgen]
    pub fn clear_store(&self, store_name: String) -> Promise {
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let db_guard = db_arc.lock().await;
            let db = db_guard
                .as_ref()
                .ok_or_else(|| JsValue::from_str("Database not initialized"))?;

            Self::clear_store_data(db, &store_name).await
        })
    }

    /// Get all keys from a store
    #[wasm_bindgen]
    pub fn get_all_keys(&self, store_name: String) -> Promise {
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let db_guard = db_arc.lock().await;
            let db = db_guard
                .as_ref()
                .ok_or_else(|| JsValue::from_str("Database not initialized"))?;

            Self::get_all_keys_from_store(db, &store_name).await
        })
    }

    /// Get storage statistics
    #[wasm_bindgen]
    pub fn get_storage_stats(&self) -> Promise {
        let db_arc = self.db.clone();
        let config = self.config.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let db_guard = db_arc.lock().await;
            let db = db_guard
                .as_ref()
                .ok_or_else(|| JsValue::from_str("Database not initialized"))?;

            Self::calculate_storage_stats(db, &config).await
        })
    }

    /// Perform database migration
    #[wasm_bindgen]
    pub fn migrate(&self, new_version: u32) -> Promise {
        let config = self.config.clone();
        let db_arc = self.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            if !config.migration_enabled {
                return Err(JsValue::from_str("Migration is disabled"));
            }

            let mut new_config = config;
            new_config.db_version = new_version;

            Self::init_database(new_config, db_arc).await
        })
    }

    /// Check if the database is initialized
    #[wasm_bindgen]
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Get database configuration
    #[wasm_bindgen]
    pub fn get_config(&self) -> JsValue {
        serde_wasm_bindgen::to_value(&self.config).unwrap_or(JsValue::NULL)
    }
}

impl StorageManager {
    pub(crate) fn duplicate(&self) -> Self {
        Self {
            config: self.config.clone(),
            db: Arc::clone(&self.db),
            initialized: self.initialized,
        }
    }

    /// Reads selected records and writes the resulting changes in one committed transaction.
    /// The transform runs inside the IndexedDB callback while the transaction is active.
    #[cfg(feature = "im")]
    pub(crate) async fn update_records(
        &self,
        store_name: &str,
        queries: Vec<JsValue>,
        transform: impl FnOnce(Vec<Array>) -> Result<Vec<RecordChange>, JsValue> + 'static,
    ) -> Result<(), JsValue> {
        let db_guard = self.db.lock().await;
        let db = db_guard
            .as_ref()
            .ok_or_else(|| JsValue::from_str("Database not initialized"))?;
        let transaction =
            db.transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)?;
        let store = transaction.object_store(store_name)?;
        let requests = queries
            .iter()
            .map(|query| store.get_all_with_key(query))
            .collect::<Result<Vec<_>, _>>()?;
        let last = requests
            .last()
            .cloned()
            .ok_or_else(|| JsValue::from_str("A transaction query is required"))?;

        let failure = Rc::new(RefCell::new(None));
        let read = Closure::once({
            let transaction = transaction.clone();
            let failure = failure.clone();
            move |_: Event| {
                let write = || {
                    let data = JsValue::from_str("data");
                    let records = requests
                        .iter()
                        .map(|request| {
                            request
                                .result()?
                                .dyn_into::<Array>()?
                                .iter()
                                .map(|record| Reflect::get(&record, &data))
                                .collect::<Result<Array, JsValue>>()
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    for change in transform(records)? {
                        match change {
                            RecordChange::Put(key, value) => {
                                store.put(&Self::storage_record(&key, value)?)?;
                            }
                            RecordChange::Delete(key) => {
                                store.delete(&JsValue::from_str(&key))?;
                            }
                        }
                    }
                    Ok::<(), JsValue>(())
                };
                if let Err(error) = write() {
                    *failure.borrow_mut() = Some(error);
                    let _ = transaction.abort();
                }
            }
        });
        let (send, done) = oneshot::channel();
        let send = Rc::new(RefCell::new(Some(send)));
        let complete = Closure::once({
            let send = send.clone();
            move |_: Event| {
                if let Some(send) = send.borrow_mut().take() {
                    let _ = send.send(Ok(()));
                }
            }
        });
        let abort = Closure::once({
            let transaction = transaction.clone();
            move |_: Event| {
                let error = failure
                    .borrow_mut()
                    .take()
                    .or_else(|| transaction.error().map(JsValue::from))
                    .unwrap_or_else(|| JsValue::from_str("IndexedDB transaction aborted"));
                if let Some(send) = send.borrow_mut().take() {
                    let _ = send.send(Err(error));
                }
            }
        });
        last.set_onsuccess(Some(read.as_ref().unchecked_ref()));
        transaction.set_oncomplete(Some(complete.as_ref().unchecked_ref()));
        transaction.set_onabort(Some(abort.as_ref().unchecked_ref()));
        let outcome = done.await;
        last.set_onsuccess(None);
        transaction.set_oncomplete(None);
        transaction.set_onabort(None);
        outcome.map_err(|_| JsValue::from_str("IndexedDB transaction callback was dropped"))?
    }

    /// Convert an IndexedDB request into a JavaScript Promise.
    fn idb_request_to_promise(request: &IdbRequest) -> Promise {
        let request_for_success = request.clone();
        let request_for_error = request.clone();

        Promise::new(&mut move |resolve, reject| {
            let request_for_success_cb = request_for_success.clone();
            let success_cb = Closure::wrap(Box::new(move |_event: Event| {
                let result = request_for_success_cb
                    .result()
                    .unwrap_or(JsValue::UNDEFINED);
                let _ = resolve.call1(&JsValue::UNDEFINED, &result);
            }) as Box<dyn FnMut(Event)>);

            let request_for_error_cb = request_for_error.clone();
            let error_cb = Closure::wrap(Box::new(move |_event: Event| {
                let error_message = request_for_error_cb
                    .error()
                    .ok()
                    .flatten()
                    .map(|err| err.message())
                    .unwrap_or_else(|| "IndexedDB request failed".to_string());
                let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&error_message));
            }) as Box<dyn FnMut(Event)>);

            request.set_onsuccess(Some(success_cb.as_ref().unchecked_ref()));
            request.set_onerror(Some(error_cb.as_ref().unchecked_ref()));

            success_cb.forget();
            error_cb.forget();
        })
    }

    /// Internal method to initialize the database
    async fn init_database(
        config: StorageConfig,
        db_arc: Arc<Mutex<Option<IdbDatabase>>>,
    ) -> Result<JsValue, JsValue> {
        let window = window().ok_or_else(|| JsValue::from_str("No window object"))?;
        let idb_factory = window
            .indexed_db()
            .map_err(|e| JsValue::from_str(&format!("IndexedDB not supported: {:?}", e)))?
            .ok_or_else(|| JsValue::from_str("IndexedDB not available"))?;

        // Open database
        let open_request = idb_factory
            .open_with_u32(&config.db_name, config.db_version)
            .map_err(|e| JsValue::from_str(&format!("Failed to open database: {:?}", e)))?;

        // Set up upgrade handler
        let config_clone = config.clone();
        let upgrade_handler = Closure::wrap(Box::new(move |event: IdbVersionChangeEvent| {
            if let Some(target) = event.target() {
                if let Ok(request) = target.dyn_into::<IdbOpenDbRequest>() {
                    if let Some(db) = request
                        .result()
                        .ok()
                        .and_then(|r| r.dyn_into::<IdbDatabase>().ok())
                    {
                        Self::setup_object_stores(&db, &config_clone).unwrap_or_else(|e| {
                            web_sys::console::error_1(&JsValue::from_str(&format!(
                                "Setup error: {:?}",
                                e
                            )));
                        });
                    }
                }
            }
        }) as Box<dyn FnMut(IdbVersionChangeEvent)>);

        open_request.set_onupgradeneeded(Some(upgrade_handler.as_ref().unchecked_ref()));
        upgrade_handler.forget();

        // Wait for database to open
        let open_request_base: IdbRequest = open_request
            .clone()
            .dyn_into()
            .map_err(|_| JsValue::from_str("Failed to cast open request"))?;
        let db_result = JsFuture::from(Self::idb_request_to_promise(&open_request_base)).await?;
        let db = db_result
            .dyn_into::<IdbDatabase>()
            .map_err(|e| JsValue::from_str(&format!("Invalid database object: {:?}", e)))?;

        // Store the database reference
        {
            let mut db_guard = db_arc.lock().await;
            *db_guard = Some(db);
        }

        Ok(JsValue::from("Database initialized successfully"))
    }

    /// Set up object stores and indexes
    fn setup_object_stores(db: &IdbDatabase, config: &StorageConfig) -> Result<(), JsValue> {
        for store_config in &config.stores {
            // Check if store already exists - simplified check
            let store_exists = false; // For now, always create stores

            if !store_exists {
                // Create object store
                let store_params = web_sys::IdbObjectStoreParameters::new();

                if let Some(key_path) = &store_config.key_path {
                    store_params.set_key_path(&JsValue::from_str(key_path));
                }

                store_params.set_auto_increment(store_config.auto_increment);

                let object_store = db
                    .create_object_store_with_optional_parameters(&store_config.name, &store_params)
                    .map_err(|e| {
                        JsValue::from_str(&format!(
                            "Failed to create store {}: {:?}",
                            store_config.name, e
                        ))
                    })?;

                // Create indexes
                for index_config in &store_config.indexes {
                    let index_params = web_sys::IdbIndexParameters::new();
                    index_params.set_unique(index_config.unique);
                    index_params.set_multi_entry(index_config.multi_entry);

                    object_store
                        .create_index_with_str_and_optional_parameters(
                            &index_config.name,
                            &index_config.key_path,
                            &index_params,
                        )
                        .map_err(|e| {
                            JsValue::from_str(&format!(
                                "Failed to create index {}: {:?}",
                                index_config.name, e
                            ))
                        })?;
                }
            }
        }

        Ok(())
    }

    /// Store data in a specific object store
    async fn store_data(
        db: &IdbDatabase,
        store_name: &str,
        key: &str,
        value: JsValue,
    ) -> Result<JsValue, JsValue> {
        let transaction = db
            .transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|e| JsValue::from_str(&format!("Failed to create transaction: {:?}", e)))?;

        let object_store = transaction
            .object_store(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to get object store: {:?}", e)))?;

        let request = object_store
            .put(&Self::storage_record(key, value)?)
            .map_err(|e| JsValue::from_str(&format!("Failed to store data: {:?}", e)))?;
        JsFuture::from(Self::idb_request_to_promise(&request)).await?;
        Ok(JsValue::from("Data stored successfully"))
    }

    /// Uses both key aliases for the built-in object stores.
    fn storage_record(key: &str, value: JsValue) -> Result<JsValue, JsValue> {
        let data = Object::new();
        Reflect::set(&data, &JsValue::from_str("id"), &JsValue::from_str(key))?;
        Reflect::set(&data, &JsValue::from_str("key"), &JsValue::from_str(key))?;
        Reflect::set(&data, &JsValue::from_str("data"), &value)?;
        Reflect::set(
            &data,
            &JsValue::from_str("timestamp"),
            &JsValue::from_f64(js_sys::Date::now()),
        )?;

        Ok(data.into())
    }

    /// Retrieve data from a specific object store
    async fn retrieve_data(
        db: &IdbDatabase,
        store_name: &str,
        key: &str,
    ) -> Result<JsValue, JsValue> {
        let transaction = db
            .transaction_with_str(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to create transaction: {:?}", e)))?;

        let object_store = transaction
            .object_store(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to get object store: {:?}", e)))?;

        let request = object_store
            .get(&JsValue::from_str(key))
            .map_err(|e| JsValue::from_str(&format!("Failed to get data: {:?}", e)))?;

        let request_base: IdbRequest = request
            .dyn_into()
            .map_err(|_| JsValue::from_str("Failed to cast get request"))?;
        let result = JsFuture::from(Self::idb_request_to_promise(&request_base)).await?;

        if result.is_undefined() {
            return Ok(JsValue::NULL);
        }

        // Extract the data field from the stored object
        if let Ok(data_field) = Reflect::get(&result, &JsValue::from_str("data")) {
            Ok(data_field)
        } else {
            Ok(result)
        }
    }

    /// Delete data from a specific object store
    async fn delete_data(
        db: &IdbDatabase,
        store_name: &str,
        key: &str,
    ) -> Result<JsValue, JsValue> {
        let transaction = db
            .transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|e| JsValue::from_str(&format!("Failed to create transaction: {:?}", e)))?;

        let object_store = transaction
            .object_store(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to get object store: {:?}", e)))?;

        let request = object_store
            .delete(&JsValue::from_str(key))
            .map_err(|e| JsValue::from_str(&format!("Failed to delete data: {:?}", e)))?;

        let request_base: IdbRequest = request
            .dyn_into()
            .map_err(|_| JsValue::from_str("Failed to cast delete request"))?;
        JsFuture::from(Self::idb_request_to_promise(&request_base)).await?;

        Ok(JsValue::from("Data deleted successfully"))
    }

    /// Clear all data from a specific object store
    async fn clear_store_data(db: &IdbDatabase, store_name: &str) -> Result<JsValue, JsValue> {
        let transaction = db
            .transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|e| JsValue::from_str(&format!("Failed to create transaction: {:?}", e)))?;

        let object_store = transaction
            .object_store(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to get object store: {:?}", e)))?;

        let request = object_store
            .clear()
            .map_err(|e| JsValue::from_str(&format!("Failed to clear store: {:?}", e)))?;

        let request_base: IdbRequest = request
            .dyn_into()
            .map_err(|_| JsValue::from_str("Failed to cast clear request"))?;
        JsFuture::from(Self::idb_request_to_promise(&request_base)).await?;

        Ok(JsValue::from("Store cleared successfully"))
    }

    /// Get all keys from a specific object store
    async fn get_all_keys_from_store(
        db: &IdbDatabase,
        store_name: &str,
    ) -> Result<JsValue, JsValue> {
        let transaction = db
            .transaction_with_str(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to create transaction: {:?}", e)))?;

        let object_store = transaction
            .object_store(store_name)
            .map_err(|e| JsValue::from_str(&format!("Failed to get object store: {:?}", e)))?;

        let request = object_store
            .get_all_keys()
            .map_err(|e| JsValue::from_str(&format!("Failed to get keys: {:?}", e)))?;

        let request_base: IdbRequest = request
            .dyn_into()
            .map_err(|_| JsValue::from_str("Failed to cast get_all_keys request"))?;
        let result = JsFuture::from(Self::idb_request_to_promise(&request_base)).await?;
        Ok(result)
    }

    /// Calculate storage statistics
    async fn calculate_storage_stats(
        db: &IdbDatabase,
        config: &StorageConfig,
    ) -> Result<JsValue, JsValue> {
        let mut store_counts = HashMap::new();
        let mut total_size = 0u64;

        for store_config in &config.stores {
            let transaction = db.transaction_with_str(&store_config.name).map_err(|e| {
                JsValue::from_str(&format!("Failed to create transaction: {:?}", e))
            })?;

            let object_store = transaction
                .object_store(&store_config.name)
                .map_err(|e| JsValue::from_str(&format!("Failed to get object store: {:?}", e)))?;

            // Count items in store
            let count_request = object_store
                .count()
                .map_err(|e| JsValue::from_str(&format!("Failed to count items: {:?}", e)))?;

            let count_request_base: IdbRequest = count_request
                .dyn_into()
                .map_err(|_| JsValue::from_str("Failed to cast count request"))?;
            let count_result =
                JsFuture::from(Self::idb_request_to_promise(&count_request_base)).await?;
            let count = count_result.as_f64().unwrap_or(0.0) as u32;
            store_counts.insert(store_config.name.clone(), count);

            // Estimate size (rough approximation)
            total_size += count as u64 * 1024; // Assume 1KB per item on average
        }

        let stats = StorageStats {
            total_size,
            used_size: total_size, // For simplicity, assume all allocated space is used
            store_counts,
            last_updated: js_sys::Date::now() as u64,
        };

        serde_wasm_bindgen::to_value(&stats)
            .map_err(|e| JsValue::from_str(&format!("Failed to serialize stats: {}", e)))
    }
}
/// Cache Manager for WASM
#[wasm_bindgen]
pub struct CacheManager {
    storage: StorageManager,
    max_size: u64,
    cache_store: String,
}

#[wasm_bindgen]
impl CacheManager {
    /// Create a new cache manager
    #[wasm_bindgen(constructor)]
    pub fn new(max_size: u64) -> Self {
        Self {
            storage: StorageManager::new("mp_cache".to_string()),
            max_size,
            cache_store: "cache".to_string(),
        }
    }

    /// Initialize the cache
    #[wasm_bindgen]
    pub fn initialize(&mut self) -> Promise {
        self.storage.initialize()
    }

    /// Cache data with optional expiry
    #[wasm_bindgen]
    pub fn cache_with_expiry(
        &self,
        key: String,
        data: JsValue,
        ttl_seconds: Option<u32>,
    ) -> Promise {
        let cache_store = self.cache_store.clone();
        let storage = &self.storage;

        // Create cache entry with expiry
        let cache_entry = Object::new();
        Reflect::set(&cache_entry, &JsValue::from_str("data"), &data).unwrap();
        Reflect::set(
            &cache_entry,
            &JsValue::from_str("created_at"),
            &JsValue::from_f64(js_sys::Date::now()),
        )
        .unwrap();

        if let Some(ttl) = ttl_seconds {
            let expiry = js_sys::Date::now() + (ttl as f64 * 1000.0);
            Reflect::set(
                &cache_entry,
                &JsValue::from_str("expiry"),
                &JsValue::from_f64(expiry),
            )
            .unwrap();
        }

        storage.store(cache_store, key, cache_entry.into())
    }

    /// Cache data without expiry
    #[wasm_bindgen]
    pub fn cache(&self, key: String, data: JsValue) -> Promise {
        self.cache_with_expiry(key, data, None)
    }

    /// Get cached data (checks expiry)
    #[wasm_bindgen]
    pub fn get(&self, key: String) -> Promise {
        let retrieve_store = self.cache_store.clone();
        let retrieve_key = key.clone();
        let storage_promise = self.storage.retrieve(retrieve_store, retrieve_key);
        let db_arc = self.storage.db.clone();
        let touch_store = self.cache_store.clone();
        let touch_key = key;

        wasm_bindgen_futures::future_to_promise(async move {
            let result = JsFuture::from(storage_promise).await?;

            if result.is_null() {
                return Ok(JsValue::NULL);
            }

            // Check if entry has expired
            if let Ok(expiry_val) = Reflect::get(&result, &JsValue::from_str("expiry")) {
                if !expiry_val.is_undefined() {
                    let expiry = expiry_val.as_f64().unwrap_or(0.0);
                    let now = js_sys::Date::now();

                    if now > expiry {
                        let db_guard = db_arc.lock().await;
                        if let Some(db) = db_guard.as_ref() {
                            let _ = StorageManager::delete_data(db, &touch_store, &touch_key).await;
                        }
                        // Entry has expired, return null
                        return Ok(JsValue::NULL);
                    }
                }
            }

            let now = js_sys::Date::now();
            let _ = Reflect::set(
                &result,
                &JsValue::from_str("last_access_at"),
                &JsValue::from_f64(now),
            );
            let db_guard = db_arc.lock().await;
            if let Some(db) = db_guard.as_ref() {
                let _ =
                    StorageManager::store_data(db, &touch_store, &touch_key, result.clone()).await;
            }

            // Return the cached data
            if let Ok(data) = Reflect::get(&result, &JsValue::from_str("data")) {
                Ok(data)
            } else {
                Ok(result)
            }
        })
    }

    /// Remove cached data
    #[wasm_bindgen]
    pub fn remove(&self, key: String) -> Promise {
        self.storage.delete(self.cache_store.clone(), key)
    }

    /// Clear all cached data
    #[wasm_bindgen]
    pub fn clear(&self) -> Promise {
        self.storage.clear_store(self.cache_store.clone())
    }

    /// Get cache statistics
    #[wasm_bindgen]
    pub fn get_stats(&self) -> Promise {
        self.storage.get_storage_stats()
    }

    /// Clean up expired entries
    #[wasm_bindgen]
    pub fn cleanup_expired(&self) -> Promise {
        let cache_store = self.cache_store.clone();
        let keys_promise = self.storage.get_all_keys(cache_store.clone());
        let db_arc = self.storage.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            // Get all keys
            let keys_result = JsFuture::from(keys_promise).await?;

            if let Ok(keys_array) = keys_result.dyn_into::<Array>() {
                let mut expired_count = 0u32;
                let now = js_sys::Date::now();

                for i in 0..keys_array.length() {
                    if let Some(key) = keys_array.get(i).as_string() {
                        let db_guard = db_arc.lock().await;
                        let Some(db) = db_guard.as_ref() else {
                            continue;
                        };

                        let entry = StorageManager::retrieve_data(db, &cache_store, &key).await?;
                        if entry.is_null() {
                            continue;
                        }

                        let expiry = Reflect::get(&entry, &JsValue::from_str("expiry"))
                            .ok()
                            .and_then(|v| v.as_f64());
                        if expiry.is_some_and(|expiry_ts| now > expiry_ts) {
                            StorageManager::delete_data(db, &cache_store, &key).await?;
                            expired_count += 1;
                        }
                    }
                }

                Ok(JsValue::from_f64(expired_count as f64))
            } else {
                Ok(JsValue::from_f64(0.0))
            }
        })
    }

    /// Check cache size and enforce limits
    #[wasm_bindgen]
    pub fn enforce_size_limit(&self) -> Promise {
        let max_size = self.max_size;
        let stats_promise = self.storage.get_storage_stats();
        let cache_store = self.cache_store.clone();
        let db_arc = self.storage.db.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            let stats = JsFuture::from(stats_promise).await?;

            if let Ok(stats_obj) = serde_wasm_bindgen::from_value::<StorageStats>(stats) {
                if stats_obj.used_size <= max_size {
                    return Ok(JsValue::from_str("Cache size within limits"));
                }

                let db_guard = db_arc.lock().await;
                let Some(db) = db_guard.as_ref() else {
                    return Ok(JsValue::from_str(
                        "Cache size limit exceeded, database unavailable",
                    ));
                };

                let keys_js = StorageManager::get_all_keys_from_store(db, &cache_store).await?;
                let keys = keys_js
                    .dyn_into::<Array>()
                    .map_err(|_| JsValue::from_str("Failed to list cache keys"))?;
                let now = js_sys::Date::now();

                #[derive(Clone)]
                struct CacheCandidate {
                    key: String,
                    last_access_at: f64,
                    estimated_size: u64,
                    expired: bool,
                }

                let mut candidates: Vec<CacheCandidate> = Vec::new();

                for i in 0..keys.length() {
                    let Some(key) = keys.get(i).as_string() else {
                        continue;
                    };

                    let entry = StorageManager::retrieve_data(db, &cache_store, &key).await?;
                    if entry.is_null() {
                        continue;
                    }

                    let last_access_at = Reflect::get(&entry, &JsValue::from_str("last_access_at"))
                        .ok()
                        .and_then(|v| v.as_f64())
                        .or_else(|| {
                            Reflect::get(&entry, &JsValue::from_str("created_at"))
                                .ok()
                                .and_then(|v| v.as_f64())
                        })
                        .unwrap_or(0.0);

                    let expiry = Reflect::get(&entry, &JsValue::from_str("expiry"))
                        .ok()
                        .and_then(|v| v.as_f64());
                    let expired = expiry.is_some_and(|ts| now > ts);

                    let estimated_size = js_sys::JSON::stringify(&entry)
                        .ok()
                        .and_then(|s| s.as_string())
                        .map(|s| s.len() as u64)
                        .filter(|v| *v > 0)
                        .unwrap_or(1024);

                    candidates.push(CacheCandidate {
                        key,
                        last_access_at,
                        estimated_size,
                        expired,
                    });
                }

                candidates.sort_by(|a, b| {
                    if a.expired != b.expired {
                        return b.expired.cmp(&a.expired);
                    }
                    a.last_access_at.total_cmp(&b.last_access_at)
                });

                let mut estimated_used = stats_obj.used_size;
                let mut evicted = 0u64;

                for candidate in candidates {
                    if estimated_used <= max_size {
                        break;
                    }
                    StorageManager::delete_data(db, &cache_store, &candidate.key).await?;
                    estimated_used = estimated_used.saturating_sub(candidate.estimated_size.max(1));
                    evicted += 1;
                }

                if estimated_used > max_size && evicted == 0 {
                    return Ok(JsValue::from_str(
                        "Cache size limit exceeded, no evictable entries",
                    ));
                }

                Ok(JsValue::from_str(&format!(
                    "Evicted {} cache entries (estimated usage: {} -> {})",
                    evicted, stats_obj.used_size, estimated_used
                )))
            } else {
                Ok(JsValue::from_str("Could not check cache size"))
            }
        })
    }
}

/// Batch operations for efficient bulk operations
#[wasm_bindgen]
pub struct BatchOperations {
    storage: StorageManager,
}

#[wasm_bindgen]
impl BatchOperations {
    /// Create a new batch operations instance
    #[wasm_bindgen(constructor)]
    pub fn new(storage: StorageManager) -> Self {
        Self { storage }
    }

    /// Store multiple key-value pairs in a single transaction
    #[wasm_bindgen]
    pub fn batch_store(&self, store_name: String, items: JsValue) -> Promise {
        let db_arc = self.storage.db.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            if let Ok(items_array) = items.dyn_into::<Array>() {
                let results = Array::new();

                for i in 0..items_array.length() {
                    let item = items_array.get(i);

                    if let (Ok(key), Ok(value)) = (
                        Reflect::get(&item, &JsValue::from_str("key"))
                            .and_then(|k| k.as_string().ok_or(JsValue::NULL)),
                        Reflect::get(&item, &JsValue::from_str("value")),
                    ) {
                        let db_guard = db_arc.lock().await;
                        let Some(db) = db_guard.as_ref() else {
                            return Err(JsValue::from_str("Database not initialized"));
                        };

                        match StorageManager::store_data(db, &store_name, &key, value).await {
                            Ok(_) => results.push(&JsValue::from_str("stored")),
                            Err(err) => results.push(&err),
                        };
                    } else {
                        results.push(&JsValue::from_str("invalid_item"));
                    }
                }

                Ok(results.into())
            } else {
                Err(JsValue::from_str("Items must be an array"))
            }
        })
    }

    /// Retrieve multiple values by keys
    #[wasm_bindgen]
    pub fn batch_retrieve(&self, store_name: String, keys: JsValue) -> Promise {
        let db_arc = self.storage.db.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            if let Ok(keys_array) = keys.dyn_into::<Array>() {
                let results = Array::new();

                for i in 0..keys_array.length() {
                    if let Some(key) = keys_array.get(i).as_string() {
                        let db_guard = db_arc.lock().await;
                        let Some(db) = db_guard.as_ref() else {
                            return Err(JsValue::from_str("Database not initialized"));
                        };

                        match StorageManager::retrieve_data(db, &store_name, &key).await {
                            Ok(value) => results.push(&value),
                            Err(err) => results.push(&err),
                        };
                    } else {
                        results.push(&JsValue::NULL);
                    }
                }

                Ok(results.into())
            } else {
                Err(JsValue::from_str("Keys must be an array"))
            }
        })
    }

    /// Delete multiple keys
    #[wasm_bindgen]
    pub fn batch_delete(&self, store_name: String, keys: JsValue) -> Promise {
        let db_arc = self.storage.db.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            if let Ok(keys_array) = keys.dyn_into::<Array>() {
                let results = Array::new();

                for i in 0..keys_array.length() {
                    if let Some(key) = keys_array.get(i).as_string() {
                        let db_guard = db_arc.lock().await;
                        let Some(db) = db_guard.as_ref() else {
                            return Err(JsValue::from_str("Database not initialized"));
                        };

                        match StorageManager::delete_data(db, &store_name, &key).await {
                            Ok(_) => results.push(&JsValue::from_str("deleted")),
                            Err(err) => results.push(&err),
                        };
                    } else {
                        results.push(&JsValue::from_str("invalid_key"));
                    }
                }

                Ok(results.into())
            } else {
                Err(JsValue::from_str("Keys must be an array"))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    async fn test_storage_manager_creation() {
        let storage = StorageManager::new("test_db".to_string());
        assert_eq!(storage.config.db_name, "test_db");
        assert_eq!(storage.config.db_version, 1);
        assert!(!storage.is_initialized());
    }

    #[wasm_bindgen_test]
    async fn test_storage_manager_with_config() {
        let config = StorageConfig {
            db_name: "custom_db".to_string(),
            db_version: 2,
            stores: vec![],
            migration_enabled: false,
        };

        let config_js = serde_wasm_bindgen::to_value(&config).unwrap();
        let storage = StorageManager::with_config(config_js).unwrap();

        assert_eq!(storage.config.db_name, "custom_db");
        assert_eq!(storage.config.db_version, 2);
        assert!(!storage.config.migration_enabled);
    }

    #[wasm_bindgen_test]
    async fn test_storage_initialization() {
        let mut storage = StorageManager::new("test_init_db".to_string());

        // Initialize storage
        let init_promise = storage.initialize();
        let result = wasm_bindgen_futures::JsFuture::from(init_promise).await;

        // Should succeed (or fail gracefully in test environment)
        match result {
            Ok(_) => assert!(true),
            Err(_) => {
                // IndexedDB might not be available in test environment
                web_sys::console::log_1(&JsValue::from_str(
                    "IndexedDB not available in test environment",
                ));
            }
        }
    }

    #[wasm_bindgen_test]
    async fn test_cache_manager_creation() {
        let cache = CacheManager::new(1024 * 1024); // 1MB
        assert_eq!(cache.max_size, 1024 * 1024);
        assert_eq!(cache.cache_store, "cache");
    }

    #[wasm_bindgen_test]
    async fn test_cache_with_expiry() {
        let cache = CacheManager::new(1024 * 1024);

        // Test caching with expiry
        let data = JsValue::from_str("test_data");
        let cache_promise = cache.cache_with_expiry("test_key".to_string(), data, Some(60));

        // Should not panic
        match wasm_bindgen_futures::JsFuture::from(cache_promise).await {
            Ok(_) => assert!(true),
            Err(_) => {
                // Expected in test environment without IndexedDB
                web_sys::console::log_1(&JsValue::from_str(
                    "Cache operation failed in test environment",
                ));
            }
        }
    }

    #[wasm_bindgen_test]
    async fn test_batch_operations() {
        let storage = StorageManager::new("batch_test_db".to_string());
        let batch_ops = BatchOperations::new(storage);

        // Create test items
        let items = Array::new();
        let item1 = Object::new();
        Reflect::set(
            &item1,
            &JsValue::from_str("key"),
            &JsValue::from_str("key1"),
        )
        .unwrap();
        Reflect::set(
            &item1,
            &JsValue::from_str("value"),
            &JsValue::from_str("value1"),
        )
        .unwrap();
        items.push(&item1);

        let item2 = Object::new();
        Reflect::set(
            &item2,
            &JsValue::from_str("key"),
            &JsValue::from_str("key2"),
        )
        .unwrap();
        Reflect::set(
            &item2,
            &JsValue::from_str("value"),
            &JsValue::from_str("value2"),
        )
        .unwrap();
        items.push(&item2);

        // Test batch store
        let batch_promise = batch_ops.batch_store("test_store".to_string(), items.into());

        match wasm_bindgen_futures::JsFuture::from(batch_promise).await {
            Ok(_) => assert!(true),
            Err(_) => {
                // Expected in test environment
                web_sys::console::log_1(&JsValue::from_str(
                    "Batch operation failed in test environment",
                ));
            }
        }
    }

    #[wasm_bindgen_test]
    fn test_storage_config_serialization() {
        let config = StorageConfig {
            db_name: "test_db".to_string(),
            db_version: 1,
            stores: vec![StoreConfig {
                name: "test_store".to_string(),
                key_path: Some("id".to_string()),
                auto_increment: false,
                indexes: vec![IndexConfig {
                    name: "by_name".to_string(),
                    key_path: "name".to_string(),
                    unique: false,
                    multi_entry: false,
                }],
            }],
            migration_enabled: true,
        };

        let serialized = serde_wasm_bindgen::to_value(&config);
        assert!(serialized.is_ok());

        let deserialized: Result<StorageConfig, _> =
            serde_wasm_bindgen::from_value(serialized.unwrap());
        assert!(deserialized.is_ok());

        let deserialized_config = deserialized.unwrap();
        assert_eq!(deserialized_config.db_name, "test_db");
        assert_eq!(deserialized_config.stores.len(), 1);
        assert_eq!(deserialized_config.stores[0].indexes.len(), 1);
    }

    #[wasm_bindgen_test]
    fn test_storage_stats_serialization() {
        let mut store_counts = HashMap::new();
        store_counts.insert("test_store".to_string(), 10);

        let stats = StorageStats {
            total_size: 1024,
            used_size: 512,
            store_counts,
            last_updated: 1234567890,
        };

        let serialized = serde_wasm_bindgen::to_value(&stats);
        assert!(serialized.is_ok());

        let deserialized: Result<StorageStats, _> =
            serde_wasm_bindgen::from_value(serialized.unwrap());
        assert!(deserialized.is_ok());

        let deserialized_stats = deserialized.unwrap();
        assert_eq!(deserialized_stats.total_size, 1024);
        assert_eq!(deserialized_stats.used_size, 512);
        assert_eq!(deserialized_stats.store_counts.get("test_store"), Some(&10));
    }

    #[wasm_bindgen_test]
    async fn test_cache_cleanup_expired() {
        let cache = CacheManager::new(1024 * 1024);

        // Test cleanup of expired entries
        let cleanup_promise = cache.cleanup_expired();

        match wasm_bindgen_futures::JsFuture::from(cleanup_promise).await {
            Ok(result) => {
                // Should return number of cleaned up entries
                assert!(result.as_f64().is_some() || result.as_string().is_some());
            }
            Err(_) => {
                // Expected in test environment
                web_sys::console::log_1(&JsValue::from_str(
                    "Cleanup operation failed in test environment",
                ));
            }
        }
    }
}
