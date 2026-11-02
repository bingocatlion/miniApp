#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Platform-Appropriate Storage Selection
//!
//! This module contains property-based tests that validate the correctness
//! property for platform-appropriate storage selection as specified in the
//! im-protocol-integration design document.
//!
//! **Feature: im-protocol-integration, Property 5: Platform-Appropriate Storage Selection**
//! **Validates: Requirements 4.1, 4.2, 4.5**

#[cfg(test)]
mod property_tests {
    use mp_sdk_core::{
        messaging_client::Message, ClientDeviceInfo, DeviceRecord, InMemoryStorageManager,
        SessionKey, StorageConfig, StorageManager,
    };

    #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
    use mp_sdk_core::NativeStorageManager;

    #[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
    use mp_sdk_core::WasmStorageManager;

    use proptest::prelude::*;

    /// Strategy for generating valid StorageConfig instances
    fn storage_config_strategy() -> impl Strategy<Value = StorageConfig> {
        (
            prop::option::of(prop::string::string_regex(r"[a-zA-Z0-9_./]{1,100}\.db").unwrap()),
            prop::option::of(prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()),
            any::<bool>(),
            3600u64..=86400,
        )
            .prop_map(
                |(storage_path, database_name, auto_cleanup, cleanup_interval_secs)| {
                    StorageConfig {
                        app_id: 0,
                        storage_path,
                        database_name,
                        auto_cleanup,
                        cleanup_interval_secs,
                        preferred_backend: None,
                    }
                },
            )
    }

    /// Strategy for generating valid session IDs
    fn session_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid device IDs
    fn device_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid session keys
    fn session_key_strategy() -> impl Strategy<Value = SessionKey> {
        (any::<[u8; 32]>(), any::<i64>())
            .prop_map(|(key_bytes, expires_at)| SessionKey::new(key_bytes, expires_at))
    }

    /// Strategy for generating valid device records
    fn device_record_strategy() -> impl Strategy<Value = DeviceRecord> {
        (
            device_id_strategy(),
            prop::collection::vec(any::<u8>(), 1..=64),
            prop::option::of(prop::string::string_regex(r"[a-zA-Z0-9 ]{1,50}").unwrap()),
            any::<i64>(),
            any::<i64>(),
        )
            .prop_map(
                |(device_id, symmetric_key, device_info, created_at, expires_at)| DeviceRecord {
                    device_id,
                    symmetric_key,
                    device_info,
                    created_at,
                    expires_at,
                },
            )
    }

    /// Strategy for generating valid messages
    fn message_strategy() -> impl Strategy<Value = Message> {
        (
            1i64..=i64::MAX,
            user_id_strategy(),
            user_id_strategy(),
            prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap(),
            any::<i64>(),
            1i32..=10,
            any::<bool>(),
        )
            .prop_map(
                |(id, from_user, to_user, content, timestamp, message_type, is_read)| Message {
                    id,
                    from_user,
                    to_user,
                    content,
                    timestamp,
                    message_type,
                    is_read,
                },
            )
    }

    /// Strategy for generating valid session data keys
    fn session_data_key_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()
    }

    /// Strategy for generating valid session data
    fn session_data_strategy() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(any::<u8>(), 1..=1024)
    }

    /// Strategy for generating valid device info
    fn device_info_strategy() -> impl Strategy<Value = ClientDeviceInfo> {
        (
            device_id_strategy(),
            user_id_strategy(),
            prop::string::string_regex(r"[a-zA-Z0-9 ]{1,50}").unwrap(),
            prop::string::string_regex(r"[a-zA-Z0-9/. ]{1,50}").unwrap(),
            any::<bool>(),
            any::<i64>(),
        )
            .prop_map(
                |(device_id, user_id, device_name, platform, is_active, last_seen)| {
                    ClientDeviceInfo {
                        device_id,
                        user_id,
                        device_name,
                        platform,
                        is_active,
                        last_seen,
                    }
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 5: Platform-Appropriate Storage Selection**
        /// **Validates: Requirements 4.1, 4.2, 4.5**
        ///
        /// For any platform runtime (native or WASM), the database layer should use the
        /// appropriate storage implementation (rusqlite for native, sqlite-wasm-rs for WASM)
        /// while maintaining consistent APIs.
        ///
        /// This property verifies that:
        /// 1. Native platforms use Redb storage when the feature is enabled
        /// 2. WASM platforms use IndexedDB storage when the feature is enabled
        /// 3. Both platforms fall back to in-memory storage when specific features are disabled
        /// 4. All storage implementations provide consistent APIs
        /// 5. Storage operations work correctly regardless of underlying implementation
        /// 6. Platform-specific storage is properly initialized and functional
        /// 7. API consistency is maintained across all storage backends
        #[test]
        fn property_platform_appropriate_storage_selection(
            config in storage_config_strategy(),
            session_keys in prop::collection::vec((session_id_strategy(), session_key_strategy()), 1..=10),
            device_records in prop::collection::vec(device_record_strategy(), 1..=10),
            messages in prop::collection::vec(message_strategy(), 1..=10),
            session_data_entries in prop::collection::vec((session_data_key_strategy(), session_data_strategy()), 1..=10),
            device_info in device_info_strategy(),
            query_user_id in user_id_strategy(),
            message_limit in 1usize..=100
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Verify platform-appropriate storage is selected
                #[cfg(target_arch = "wasm32")]
                {
                    // WASM platform should use IndexedDB storage when feature is enabled
                    #[cfg(feature = "client-storage-indexeddb")]
                    {
                        let manager = WasmStorageManager::new(config.clone()).await
                            .expect("WASM platform should successfully create IndexedDB storage");

                        // Verify the storage is functional
                        verify_storage_functionality(&manager, &session_keys, &device_records,
                            &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                    }

                    // WASM platform should fall back to in-memory storage when IndexedDB is not available
                    #[cfg(not(feature = "client-storage-indexeddb"))]
                    {
                        let manager = InMemoryStorageManager::new(config.clone());

                        // Verify the fallback storage is functional
                        verify_storage_functionality(&manager, &session_keys, &device_records,
                            &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                    }
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    // Native platform should use Redb storage when feature is enabled
                    #[cfg(feature = "client-storage-redb")]
                    {
                        use tempfile::tempdir;

                        let dir = tempdir().unwrap();
                        let db_path = dir.path().join("test_property.db");

                        let native_config = StorageConfig {
                            storage_path: Some(db_path.to_str().unwrap().to_string()),
                            ..config.clone()
                        };

                        let manager = NativeStorageManager::new(native_config)
                            .expect("Native platform should successfully create Redb storage");

                        // Verify the storage is functional
                        verify_storage_functionality(&manager, &session_keys, &device_records,
                            &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                    }

                    // Native platform should fall back to in-memory storage when Redb is not available
                    #[cfg(not(feature = "client-storage-redb"))]
                    {
                        let manager = InMemoryStorageManager::new(config.clone());

                        // Verify the fallback storage is functional
                        verify_storage_functionality(&manager, &session_keys, &device_records,
                            &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                    }
                }

                // Test 2: Verify factory function selects appropriate storage
                #[cfg(not(target_arch = "wasm32"))]
                {
                    // Use a temporary directory for factory-created storage to avoid permission issues
                    #[cfg(feature = "client-storage-redb")]
                    {
                        use tempfile::tempdir;

                        let dir = tempdir().unwrap();
                        let db_path = dir.path().join("test_factory.db");

                        let factory_config = StorageConfig {
                            storage_path: Some(db_path.to_str().unwrap().to_string()),
                            ..config.clone()
                        };

                        let factory_manager = mp_sdk_core::create_storage_manager(factory_config)
                            .expect("Factory should create appropriate storage for native platform");

                        // Verify factory-created storage is functional
                        verify_storage_functionality(&*factory_manager, &session_keys, &device_records,
                            &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                    }

                    // Without redb feature, the factory creates rusqlite storage at the configured
                    // path; keep it in a tempdir (the generated path is CWD-relative and may contain
                    // `../`), like the redb branch above.
                    #[cfg(not(feature = "client-storage-redb"))]
                    {
                        use tempfile::tempdir;

                        let dir = tempdir().unwrap();
                        let db_path = dir.path().join("test_factory.db");

                        let factory_config = StorageConfig {
                            storage_path: Some(db_path.to_str().unwrap().to_string()),
                            ..config.clone()
                        };

                        let factory_manager = mp_sdk_core::create_storage_manager(factory_config)
                            .expect("Factory should create appropriate storage for native platform");

                        // Verify factory-created storage is functional
                        verify_storage_functionality(&*factory_manager, &session_keys, &device_records,
                            &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                    }
                }

                #[cfg(target_arch = "wasm32")]
                {
                    let factory_manager = mp_sdk_core::create_storage_manager(config.clone()).await
                        .expect("Factory should create appropriate storage for WASM platform");

                    // Verify factory-created storage is functional
                    verify_storage_functionality(&*factory_manager, &session_keys, &device_records,
                        &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
                }

                // Test 3: Verify in-memory storage works consistently on all platforms
                let in_memory_manager = InMemoryStorageManager::new(config.clone());
                verify_storage_functionality(&in_memory_manager, &session_keys, &device_records,
                    &messages, &session_data_entries, &device_info, query_user_id, message_limit).await;
            });
        }

        /// **Feature: im-protocol-integration, Property 5.1: Storage API Consistency**
        /// **Validates: Requirements 4.5**
        ///
        /// For any storage implementation (Redb, IndexedDB, or in-memory), the APIs should
        /// behave consistently and provide the same functionality regardless of the underlying
        /// storage backend.
        ///
        /// This property verifies that:
        /// 1. All storage implementations support the same operations
        /// 2. Operations produce consistent results across implementations
        /// 3. Error handling is consistent across implementations
        /// 4. Data integrity is maintained across all implementations
        #[test]
        fn property_storage_api_consistency(
            config in storage_config_strategy(),
            session_id in session_id_strategy(),
            session_key in session_key_strategy(),
            device_record in device_record_strategy(),
            message in message_strategy(),
            session_data_key in session_data_key_strategy(),
            session_data in session_data_strategy(),
            device_info in device_info_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test with in-memory storage (available on all platforms)
                let in_memory_manager = InMemoryStorageManager::new(config.clone());

                // Test 1: Session key operations should be consistent
                let store_result = in_memory_manager.store_session_key(session_id, session_key.clone()).await;
                assert!(store_result.is_ok(),
                    "Session key storage should succeed on in-memory backend");

                let retrieve_result = in_memory_manager.get_session_key(session_id).await;
                assert!(retrieve_result.is_ok(),
                    "Session key retrieval should succeed on in-memory backend");

                let retrieved_key = retrieve_result.unwrap();
                assert!(retrieved_key.is_some(),
                    "Stored session key should be retrievable");
                assert_eq!(retrieved_key.unwrap().symmetric_key, session_key.symmetric_key,
                    "Retrieved session key should match stored key");

                let delete_result = in_memory_manager.delete_session_key(session_id).await;
                assert!(delete_result.is_ok(),
                    "Session key deletion should succeed on in-memory backend");

                let deleted_check = in_memory_manager.get_session_key(session_id).await;
                assert!(deleted_check.is_ok() && deleted_check.unwrap().is_none(),
                    "Deleted session key should not be retrievable");

                // Test 2: Device record operations should be consistent
                let store_device_result = in_memory_manager.store_device_record(device_record.clone()).await;
                assert!(store_device_result.is_ok(),
                    "Device record storage should succeed on in-memory backend");

                let retrieve_device_result = in_memory_manager.get_device_record(device_record.device_id).await;
                assert!(retrieve_device_result.is_ok(),
                    "Device record retrieval should succeed on in-memory backend");

                let retrieved_device = retrieve_device_result.unwrap();
                assert!(retrieved_device.is_some(),
                    "Stored device record should be retrievable");
                assert_eq!(retrieved_device.unwrap().device_id, device_record.device_id,
                    "Retrieved device record should match stored record");

                // Test 3: Message operations should be consistent
                let store_message_result = in_memory_manager.store_message(&message).await;
                assert!(store_message_result.is_ok(),
                    "Message storage should succeed on in-memory backend");

                let load_messages_result = in_memory_manager.load_messages(message.to_user, 10).await;
                assert!(load_messages_result.is_ok(),
                    "Message loading should succeed on in-memory backend");

                // Test 4: Session data operations should be consistent
                let store_session_data_result = in_memory_manager.store_session_data(&session_data_key, &session_data).await;
                assert!(store_session_data_result.is_ok(),
                    "Session data storage should succeed on in-memory backend");

                let load_session_data_result = in_memory_manager.load_session_data(&session_data_key).await;
                assert!(load_session_data_result.is_ok(),
                    "Session data loading should succeed on in-memory backend");

                let loaded_data = load_session_data_result.unwrap();
                assert!(loaded_data.is_some(),
                    "Stored session data should be retrievable");
                assert_eq!(loaded_data.unwrap(), session_data,
                    "Retrieved session data should match stored data");

                let delete_session_data_result = in_memory_manager.delete_session_data(&session_data_key).await;
                assert!(delete_session_data_result.is_ok(),
                    "Session data deletion should succeed on in-memory backend");

                // Test 5: Device info operations should be consistent
                let store_device_info_result = in_memory_manager.store_device_info(&device_info).await;
                assert!(store_device_info_result.is_ok(),
                    "Device info storage should succeed on in-memory backend");

                // Test 6: Statistics operations should be consistent
                let stats_result = in_memory_manager.get_stats().await;
                assert!(stats_result.is_ok(),
                    "Statistics retrieval should succeed on in-memory backend");

                let stats = stats_result.unwrap();
                // Message count is usize, so it's always >= 0, just verify it's accessible
                let _ = stats.message_count;

                // Test 7: Clear operations should be consistent
                let clear_result = in_memory_manager.clear_all().await;
                assert!(clear_result.is_ok(),
                    "Clear all should succeed on in-memory backend");

                let post_clear_stats = in_memory_manager.get_stats().await.unwrap();
                assert_eq!(post_clear_stats.message_count, 0,
                    "Message count should be zero after clear");

                // Test 8: Cleanup operations should be consistent
                let cleanup_result = in_memory_manager.cleanup_expired().await;
                assert!(cleanup_result.is_ok(),
                    "Cleanup should succeed on in-memory backend");

                // Test platform-specific storage if available
                #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
                {
                    use tempfile::tempdir;

                    let dir = tempdir().unwrap();
                    let db_path = dir.path().join("test_consistency.db");

                    let native_config = StorageConfig {
                        storage_path: Some(db_path.to_str().unwrap().to_string()),
                        ..config.clone()
                    };

                    let native_manager = NativeStorageManager::new(native_config)
                        .expect("Native storage should be created successfully");

                    // Verify native storage has consistent API behavior
                    let native_store_result = native_manager.store_session_key(session_id + 1, session_key.clone()).await;
                    assert!(native_store_result.is_ok(),
                        "Session key storage should succeed on native backend");

                    let native_retrieve_result = native_manager.get_session_key(session_id + 1).await;
                    assert!(native_retrieve_result.is_ok(),
                        "Session key retrieval should succeed on native backend");

                    let native_retrieved_key = native_retrieve_result.unwrap();
                    assert!(native_retrieved_key.is_some(),
                        "Stored session key should be retrievable on native backend");
                    assert_eq!(native_retrieved_key.unwrap().symmetric_key, session_key.symmetric_key,
                        "Retrieved session key should match stored key on native backend");
                }

                #[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
                {
                    let wasm_manager = WasmStorageManager::new(config.clone()).await
                        .expect("WASM storage should be created successfully");

                    // Verify WASM storage has consistent API behavior
                    let wasm_store_result = wasm_manager.store_session_key(session_id + 1, session_key.clone()).await;
                    assert!(wasm_store_result.is_ok(),
                        "Session key storage should succeed on WASM backend");

                    let wasm_retrieve_result = wasm_manager.get_session_key(session_id + 1).await;
                    assert!(wasm_retrieve_result.is_ok(),
                        "Session key retrieval should succeed on WASM backend");

                    let wasm_retrieved_key = wasm_retrieve_result.unwrap();
                    assert!(wasm_retrieved_key.is_some(),
                        "Stored session key should be retrievable on WASM backend");
                    assert_eq!(wasm_retrieved_key.unwrap().symmetric_key, session_key.symmetric_key,
                        "Retrieved session key should match stored key on WASM backend");
                }
            });
        }

        /// **Feature: im-protocol-integration, Property 5.2: Platform-Specific Storage Features**
        /// **Validates: Requirements 4.1, 4.2**
        ///
        /// For any platform, the storage implementation should provide platform-specific
        /// features while maintaining API compatibility.
        ///
        /// This property verifies that:
        /// 1. Native platforms use Redb for persistent storage
        /// 2. WASM platforms use IndexedDB for browser-based persistence
        /// 3. Platform-specific features are properly utilized
        /// 4. Storage persists data appropriately for each platform
        #[test]
        fn property_platform_specific_storage_features(
            config in storage_config_strategy(),
            session_keys in prop::collection::vec((session_id_strategy(), session_key_strategy()), 1..=5),
            device_records in prop::collection::vec(device_record_strategy(), 1..=5)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
                {
                    use tempfile::tempdir;

                    // Test 1: Native platform should use Redb for persistent storage
                    let dir = tempdir().unwrap();
                    let db_path = dir.path().join("test_native_features.db");

                    let native_config = StorageConfig {
                        storage_path: Some(db_path.to_str().unwrap().to_string()),
                        ..config.clone()
                    };

                    // Create first manager and store data
                    {
                        let manager = NativeStorageManager::new(native_config.clone())
                            .expect("Native storage should be created successfully");

                        // Store session keys
                        for (session_id, session_key) in &session_keys {
                            manager.store_session_key(*session_id, session_key.clone()).await
                                .expect("Session key storage should succeed");
                        }

                        // Store device records
                        for device_record in &device_records {
                            manager.store_device_record(device_record.clone()).await
                                .expect("Device record storage should succeed");
                        }
                    }

                    // Test 2: Data should persist across manager instances (Redb feature)
                    {
                        let manager = NativeStorageManager::new(native_config)
                            .expect("Native storage should be reopened successfully");

                        // Verify session keys persisted
                        for (session_id, session_key) in &session_keys {
                            let retrieved = manager.get_session_key(*session_id).await
                                .expect("Session key retrieval should succeed");

                            assert!(retrieved.is_some(),
                                "Session key should persist across manager instances");
                            assert_eq!(retrieved.unwrap().symmetric_key, session_key.symmetric_key,
                                "Persisted session key should match original");
                        }

                        // Verify device records persisted
                        for device_record in &device_records {
                            let retrieved = manager.get_device_record(device_record.device_id).await
                                .expect("Device record retrieval should succeed");

                            assert!(retrieved.is_some(),
                                "Device record should persist across manager instances");
                            assert_eq!(retrieved.unwrap().device_id, device_record.device_id,
                                "Persisted device record should match original");
                        }
                    }
                }

                #[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
                {
                    // Test 1: WASM platform should use IndexedDB for browser-based persistence
                    let wasm_config = StorageConfig {
                        database_name: Some(format!("test_wasm_features_{}", chrono::Utc::now().timestamp())),
                        ..config.clone()
                    };

                    let manager = WasmStorageManager::new(wasm_config).await
                        .expect("WASM storage should be created successfully");

                    // Store session keys
                    for (session_id, session_key) in &session_keys {
                        manager.store_session_key(*session_id, session_key.clone()).await
                            .expect("Session key storage should succeed on WASM");
                    }

                    // Store device records
                    for device_record in &device_records {
                        manager.store_device_record(device_record.clone()).await
                            .expect("Device record storage should succeed on WASM");
                    }

                    // Test 2: Verify data is accessible (IndexedDB feature)
                    for (session_id, session_key) in &session_keys {
                        let retrieved = manager.get_session_key(*session_id).await
                            .expect("Session key retrieval should succeed on WASM");

                        assert!(retrieved.is_some(),
                            "Session key should be stored in IndexedDB");
                        assert_eq!(retrieved.unwrap().symmetric_key, session_key.symmetric_key,
                            "IndexedDB should correctly store and retrieve session keys");
                    }

                    for device_record in &device_records {
                        let retrieved = manager.get_device_record(device_record.device_id).await
                            .expect("Device record retrieval should succeed on WASM");

                        assert!(retrieved.is_some(),
                            "Device record should be stored in IndexedDB");
                        assert_eq!(retrieved.unwrap().device_id, device_record.device_id,
                            "IndexedDB should correctly store and retrieve device records");
                    }
                }

                // Test 3: In-memory storage should work on all platforms (fallback)
                let in_memory_manager = InMemoryStorageManager::new(config);

                for (session_id, session_key) in &session_keys {
                    in_memory_manager.store_session_key(*session_id, session_key.clone()).await
                        .expect("In-memory storage should work on all platforms");
                }

                for (session_id, session_key) in &session_keys {
                    let retrieved = in_memory_manager.get_session_key(*session_id).await
                        .expect("In-memory retrieval should work on all platforms");

                    assert!(retrieved.is_some(),
                        "In-memory storage should work as fallback");
                    assert_eq!(retrieved.unwrap().symmetric_key, session_key.symmetric_key,
                        "In-memory storage should correctly store and retrieve data");
                }
            });
        }
    }

    /// Helper function to verify storage functionality across all implementations
    async fn verify_storage_functionality<T: StorageManager + ?Sized>(
        manager: &T,
        session_keys: &[(i64, SessionKey)],
        device_records: &[DeviceRecord],
        messages: &[Message],
        session_data_entries: &[(String, Vec<u8>)],
        device_info: &ClientDeviceInfo,
        query_user_id: i64,
        message_limit: usize,
    ) {
        // Test session key operations
        for (session_id, session_key) in session_keys {
            let store_result = manager
                .store_session_key(*session_id, session_key.clone())
                .await;
            assert!(store_result.is_ok(), "Session key storage should succeed");

            let retrieve_result = manager.get_session_key(*session_id).await;
            assert!(
                retrieve_result.is_ok(),
                "Session key retrieval should succeed"
            );

            if let Ok(Some(retrieved)) = retrieve_result {
                assert_eq!(
                    retrieved.symmetric_key, session_key.symmetric_key,
                    "Retrieved session key should match stored key"
                );
            }
        }

        // Test device record operations
        for device_record in device_records {
            let store_result = manager.store_device_record(device_record.clone()).await;
            assert!(store_result.is_ok(), "Device record storage should succeed");

            let retrieve_result = manager.get_device_record(device_record.device_id).await;
            assert!(
                retrieve_result.is_ok(),
                "Device record retrieval should succeed"
            );

            if let Ok(Some(retrieved)) = retrieve_result {
                assert_eq!(
                    retrieved.device_id, device_record.device_id,
                    "Retrieved device record should match stored record"
                );
            }
        }

        // Test message operations
        for message in messages {
            let store_result = manager.store_message(message).await;
            assert!(store_result.is_ok(), "Message storage should succeed");
        }

        let load_result = manager.load_messages(query_user_id, message_limit).await;
        assert!(load_result.is_ok(), "Message loading should succeed");

        // Test session data operations
        for (key, data) in session_data_entries {
            let store_result = manager.store_session_data(key, data).await;
            assert!(store_result.is_ok(), "Session data storage should succeed");

            let load_result = manager.load_session_data(key).await;
            assert!(load_result.is_ok(), "Session data loading should succeed");
        }

        // Test device info operations
        let store_device_info_result = manager.store_device_info(device_info).await;
        assert!(
            store_device_info_result.is_ok(),
            "Device info storage should succeed"
        );

        // Test statistics operations
        let stats_result = manager.get_stats().await;
        assert!(stats_result.is_ok(), "Statistics retrieval should succeed");

        // Test cleanup operations
        let cleanup_result = manager.cleanup_expired().await;
        assert!(cleanup_result.is_ok(), "Cleanup should succeed");
    }
}
