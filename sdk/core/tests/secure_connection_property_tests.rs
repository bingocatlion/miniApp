#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Secure Connection Establishment
//!
//! These tests validate the correctness properties for secure connection establishment
//! using im-protocol's key exchange mechanisms, device authentication, and key management.

use mp_sdk_core::{
    secure_connection::{
        DefaultSecureConnectionManager, HandshakeState, SecureConnectionConfig,
        SecureConnectionManager,
    },
    storage_manager::{ImDeviceInfo, InMemoryStorageManager, StorageConfig, StorageManager},
};
use proptest::prelude::*;
use std::sync::Arc;

/// Strategy for generating valid device info
fn device_info_strategy() -> impl Strategy<Value = ImDeviceInfo> {
    (
        1i64..1_000_000i64,
        "[a-zA-Z0-9 ]{5,20}",
        "[a-zA-Z0-9. ]{3,15}",
        "[0-9]{1,2}\\.[0-9]{1,2}\\.[0-9]{1,2}",
    )
        .prop_map(
            |(device_id, device_model, os_version, app_version)| ImDeviceInfo {
                device_id,
                device_model,
                os_version,
                app_version,
            },
        )
}

/// Strategy for generating secure connection config
fn secure_connection_config_strategy() -> impl Strategy<Value = SecureConnectionConfig> {
    (
        any::<bool>(),
        1u64..365 * 24 * 60 * 60,
        1u64..365 * 24 * 60 * 60,
        1u32..10,
        1000u64..60000,
    )
        .prop_map(
            |(
                enable_key_rotation,
                key_rotation_interval_secs,
                session_key_ttl_secs,
                max_handshake_retries,
                handshake_timeout_ms,
            )| SecureConnectionConfig {
                enable_key_rotation,
                key_rotation_interval_secs,
                session_key_ttl_secs,
                max_handshake_retries,
                handshake_timeout_ms,
            },
        )
}

proptest! {
    /// **Feature: im-protocol-integration, Property 13: Secure Connection Establishment**
    ///
    /// *For any* connection establishment, the system should use im-protocol's key exchange
    /// mechanisms and manage encryption keys using im-protocol's key management capabilities.
    ///
    /// **Validates: Requirements 5.1, 5.3**
    #[test]
    fn property_secure_connection_establishment(
        device_info in device_info_strategy(),
        config in secure_connection_config_strategy(),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Create storage and secure connection manager
            let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));
            let mut manager = DefaultSecureConnectionManager::new(storage.clone(), config.clone());

            // Property 1: Initial state should be Uninitialized
            assert_eq!(manager.get_handshake_state(), HandshakeState::Uninitialized);

            // Property 2: Initiating handshake should produce a valid message
            let hello_msg = manager.initiate_handshake(device_info.clone()).await;
            prop_assert!(hello_msg.is_ok(), "Handshake initiation should succeed");

            let hello_data = hello_msg.unwrap();
            prop_assert!(!hello_data.is_empty(), "Handshake message should not be empty");

            // Property 3: State should transition to AwaitingServerHello
            assert_eq!(manager.get_handshake_state(), HandshakeState::AwaitingServerHello);

            // Property 4: Handshake message should be valid JSON with required fields
            let hello_json: serde_json::Value = serde_json::from_slice(&hello_data)
                .expect("Handshake message should be valid JSON");

            prop_assert_eq!(hello_json["type"].as_str(), Some("ECDHClientHello"));
            prop_assert!(hello_json["client_public_key"].is_string());
            prop_assert!(hello_json["client_random"].is_string());
            prop_assert_eq!(hello_json["ecdh_curve"].as_str(), Some("Curve25519"));
            prop_assert!(hello_json["nonce"].is_number());

            // Property 5: Device info should be correctly embedded
            prop_assert_eq!(hello_json["device_info"]["device_id"].as_i64(), Some(device_info.device_id));
            prop_assert_eq!(hello_json["device_info"]["device_model"].as_str(), Some(device_info.device_model.as_str()));
            prop_assert_eq!(hello_json["device_info"]["os_version"].as_str(), Some(device_info.os_version.as_str()));
            prop_assert_eq!(hello_json["device_info"]["app_version"].as_str(), Some(device_info.app_version.as_str()));

            Ok(())
        }).unwrap();
    }
}

proptest! {
    /// **Feature: im-protocol-integration, Property 13.1: Device Authentication**
    ///
    /// *For any* device authentication process, the system should verify device identity
    /// using im-protocol's authentication protocols and store session keys securely.
    ///
    /// **Validates: Requirements 5.1, 5.4**
    #[test]
    fn property_device_authentication(
        device_info in device_info_strategy(),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));
            let mut manager = DefaultSecureConnectionManager::new(
                storage.clone(),
                SecureConnectionConfig::default(),
            );

            // Initiate handshake
            let hello_msg = manager.initiate_handshake(device_info.clone()).await.unwrap();

            // Extract client random from hello message
            let hello_json: serde_json::Value = serde_json::from_slice(&hello_msg).unwrap();
            let client_random_b64 = hello_json["client_random"].as_str().unwrap();
            let client_random = base64::decode(client_random_b64).unwrap();

            // Create mock server hello (no collision)
            let device_id = 12345i64;
            let symmetric_key = vec![1u8; 32];
            let now = chrono::Utc::now().timestamp_millis();

            let server_hello = serde_json::json!({
                "device_id": device_id,
                "symmetric_key": base64::encode(&symmetric_key),
                "verification_token": base64::encode(&client_random),
                "device_id_collision": 0,
                "expires_at": now + 365 * 24 * 60 * 60 * 1000,
                "created_at": now,
            });

            let server_hello_data = serde_json::to_vec(&server_hello).unwrap();

            // Property 1: Handling server hello should succeed
            let retry_result = manager.handle_server_hello(&server_hello_data).await;
            prop_assert!(retry_result.is_ok(), "Server hello handling should succeed");
            prop_assert!(retry_result.unwrap().is_none(), "Should not need retry");

            // Property 2: State should transition to AwaitingVerification
            assert_eq!(manager.get_handshake_state(), HandshakeState::AwaitingVerification);

            // Property 3: Auth info should be available
            let auth_info_result = manager.get_auth_info().await;
            prop_assert!(auth_info_result.is_ok(), "Auth info should be available");

            let auth_info = auth_info_result.unwrap();
            prop_assert_eq!(auth_info.device_id, device_id);
            prop_assert_eq!(auth_info.symmetric_key, symmetric_key);
            prop_assert!(!auth_info.is_authenticated, "Should not be authenticated yet");

            // Property 4: Session key should be stored
            let session_key_result = storage.get_session_key(device_id).await;
            prop_assert!(session_key_result.is_ok(), "Session key retrieval should succeed");
            prop_assert!(session_key_result.unwrap().is_some(), "Session key should be stored");

            // Property 5: Complete authentication should succeed
            let verify_result = manager.complete_authentication().await;
            prop_assert!(verify_result.is_ok(), "Authentication completion should succeed");

            let verify_data = verify_result.unwrap();
            prop_assert!(!verify_data.is_empty(), "Verification message should not be empty");

            // Property 6: State should transition to Authenticated
            assert_eq!(manager.get_handshake_state(), HandshakeState::Authenticated);

            // Property 7: Auth info should show authenticated
            let final_auth_info = manager.get_auth_info().await.unwrap();
            prop_assert!(final_auth_info.is_authenticated, "Should be authenticated");

            // Property 8: Device record should be stored
            let device_record_result = storage.get_device_record(device_id).await;
            prop_assert!(device_record_result.is_ok(), "Device record retrieval should succeed");
            prop_assert!(device_record_result.unwrap().is_some(), "Device record should be stored");

            Ok(())
        }).unwrap();
    }
}

proptest! {
    /// **Feature: im-protocol-integration, Property 13.2: Collision Handling**
    ///
    /// *For any* device ID collision scenario, the system should automatically retry
    /// with a new random value while maintaining the same encryption keys.
    ///
    /// **Validates: Requirements 5.1, 5.4**
    #[test]
    fn property_collision_handling(
        device_info in device_info_strategy(),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));
            let mut manager = DefaultSecureConnectionManager::new(
                storage.clone(),
                SecureConnectionConfig::default(),
            );

            // Initiate handshake
            let hello_msg = manager.initiate_handshake(device_info.clone()).await.unwrap();

            // Extract client random from hello message
            let hello_json: serde_json::Value = serde_json::from_slice(&hello_msg).unwrap();
            let client_random_b64 = hello_json["client_random"].as_str().unwrap();
            let client_random = base64::decode(client_random_b64).unwrap();

            // Create mock server hello with collision
            let symmetric_key = vec![1u8; 32];
            let now = chrono::Utc::now().timestamp_millis();

            let server_hello = serde_json::json!({
                "device_id": 0,
                "symmetric_key": base64::encode(&symmetric_key),
                "verification_token": base64::encode(&client_random),
                "device_id_collision": 1,
                "session_id": "test-session-123",
                "expires_at": now + 365 * 24 * 60 * 60 * 1000,
                "created_at": now,
            });

            let server_hello_data = serde_json::to_vec(&server_hello).unwrap();

            // Property 1: Handling collision should return retry message
            let retry_result = manager.handle_server_hello(&server_hello_data).await;
            prop_assert!(retry_result.is_ok(), "Collision handling should succeed");

            let retry_msg = retry_result.unwrap();
            prop_assert!(retry_msg.is_some(), "Should return retry message");

            // Property 2: State should transition to AwaitingRetryResponse
            assert_eq!(manager.get_handshake_state(), HandshakeState::AwaitingRetryResponse);

            // Property 3: Retry message should have correct structure
            let retry_data = retry_msg.unwrap();
            let retry_json: serde_json::Value = serde_json::from_slice(&retry_data).unwrap();

            prop_assert_eq!(retry_json["type"].as_str(), Some("ECDHClientRetry"));
            prop_assert_eq!(retry_json["session_id"].as_str(), Some("test-session-123"));
            prop_assert!(retry_json["new_client_random"].is_string());
            prop_assert!(retry_json["nonce"].is_number());

            // Property 4: New client random should be different from original
            let new_client_random_b64 = retry_json["new_client_random"].as_str().unwrap();
            let new_client_random = base64::decode(new_client_random_b64).unwrap();
            prop_assert_ne!(new_client_random, client_random, "New random should be different");

            Ok(())
        }).unwrap();
    }
}

proptest! {
    /// **Feature: im-protocol-integration, Property 13.3: Key Rotation**
    ///
    /// *For any* key rotation operation, the system should use im-protocol's key management
    /// capabilities to rotate encryption keys while maintaining device identity.
    ///
    /// **Validates: Requirements 5.3**
    #[test]
    fn property_key_rotation(
        device_info in device_info_strategy(),
        rotation_interval_secs in 1u64..100,
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));
            let mut config = SecureConnectionConfig::default();
            config.enable_key_rotation = true;
            config.key_rotation_interval_secs = rotation_interval_secs;

            let mut manager = DefaultSecureConnectionManager::new(storage.clone(), config);

            // Complete a full handshake first to setup authenticated state
            let hello_msg = manager.initiate_handshake(device_info.clone()).await.unwrap();

            // Extract client random from hello message
            let hello_json: serde_json::Value = serde_json::from_slice(&hello_msg).unwrap();
            let client_random_b64 = hello_json["client_random"].as_str().unwrap();
            let client_random = base64::decode(client_random_b64).unwrap();

            // Create mock server hello (no collision)
            let device_id = 12345i64;
            let symmetric_key = vec![1u8; 32];
            let now = chrono::Utc::now().timestamp_millis();

            let server_hello = serde_json::json!({
                "device_id": device_id,
                "symmetric_key": base64::encode(&symmetric_key),
                "verification_token": base64::encode(&client_random),
                "device_id_collision": 0,
                "expires_at": now + 365 * 24 * 60 * 60 * 1000,
                "created_at": now - (rotation_interval_secs as i64 * 2000), // Past rotation time
            });

            manager.handle_server_hello(&serde_json::to_vec(&server_hello).unwrap()).await.unwrap();
            manager.complete_authentication().await.unwrap();

            // Wait a bit to ensure rotation is needed
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;

            // Property 1: Should detect that rotation is needed (if enabled)
            let needs_rotation = manager.needs_key_rotation().await;
            prop_assert!(needs_rotation, "Should need key rotation");

            // Property 2: Rotation should succeed
            let rotation_result = manager.rotate_key().await;
            prop_assert!(rotation_result.is_ok(), "Key rotation should succeed");

            let rotation_msg = rotation_result.unwrap();
            prop_assert!(!rotation_msg.is_empty(), "Rotation message should not be empty");

            // Property 3: Rotation message should be valid handshake
            let rotation_json: serde_json::Value = serde_json::from_slice(&rotation_msg).unwrap();
            prop_assert_eq!(rotation_json["type"].as_str(), Some("ECDHClientHello"));

            // Property 4: Rotation info should be updated
            let rotation_info = manager.get_rotation_info().await;
            prop_assert!(rotation_info.is_ok(), "Rotation info should be available");

            let info = rotation_info.unwrap();
            prop_assert_eq!(info.rotation_count, 1, "Rotation count should increment");
            prop_assert!(!info.rotation_in_progress, "Rotation should not be in progress");

            Ok(())
        }).unwrap();
    }
}

proptest! {
    /// **Feature: im-protocol-integration, Property 13.4: Configuration Validation**
    ///
    /// *For any* secure connection configuration, the system should respect the
    /// configuration settings for key rotation, timeouts, and retry attempts.
    ///
    /// **Validates: Requirements 5.3**
    #[test]
    fn property_configuration_validation(
        config in secure_connection_config_strategy(),
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));
            let manager = DefaultSecureConnectionManager::new(storage, config.clone());

            // Property 1: Key rotation should respect enable flag
            if !config.enable_key_rotation {
                let needs_rotation = manager.needs_key_rotation().await;
                prop_assert!(!needs_rotation, "Should not need rotation when disabled");
            }

            // Property 2: Configuration values should be preserved (test via public accessor)
            let stored_config = manager.config();
            prop_assert_eq!(stored_config.enable_key_rotation, config.enable_key_rotation);
            prop_assert_eq!(stored_config.key_rotation_interval_secs, config.key_rotation_interval_secs);
            prop_assert_eq!(stored_config.session_key_ttl_secs, config.session_key_ttl_secs);
            prop_assert_eq!(stored_config.max_handshake_retries, config.max_handshake_retries);
            prop_assert_eq!(stored_config.handshake_timeout_ms, config.handshake_timeout_ms);

            Ok(())
        }).unwrap();
    }
}
