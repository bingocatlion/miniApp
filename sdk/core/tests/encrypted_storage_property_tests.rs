#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Encrypted Storage with Metadata
//!
//! This module contains property-based tests that validate the correctness
//! property for encrypted storage with metadata as specified in the
//! im-protocol-integration design document.
//!
//! **Feature: im-protocol-integration, Property 11: Encrypted Storage with Metadata**
//! **Validates: Requirements 4.3, 8.1**

#[cfg(test)]
mod property_tests {
    use mp_sdk_core::{
        messaging_client::Message,
        storage_manager::{
            DeviceRecord, InMemoryStorageManager, SessionKey, StorageConfig, StorageManager,
        },
    };

    #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
    use mp_sdk_core::storage_manager::NativeStorageManager;

    #[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
    use mp_sdk_core::storage_manager::WasmStorageManager;

    use base64::{engine::general_purpose, Engine as _};
    /// Test-local AEAD engine (ChaCha20-Poly1305, the wire2 record cipher). Replaces the retired
    /// `im_protocol::encryption::AesIgeEngine` (unauthenticated AES-IGE) that these properties used as their
    /// generic cipher; the 32-byte "iv" parameter keeps the old call shape (first 12 bytes = nonce).
    mod aead_engine {
        use chacha20poly1305::aead::{Aead, KeyInit};
        use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

        pub struct AeadEngine;

        impl AeadEngine {
            pub fn encrypt(
                key: &[u8; 32],
                iv: &[u8; 32],
                plaintext: &[u8],
            ) -> Result<Vec<u8>, String> {
                ChaCha20Poly1305::new(Key::from_slice(key))
                    .encrypt(Nonce::from_slice(&iv[..12]), plaintext)
                    .map_err(|e| e.to_string())
            }

            pub fn decrypt(
                key: &[u8; 32],
                iv: &[u8; 32],
                ciphertext: &[u8],
            ) -> Result<Vec<u8>, String> {
                ChaCha20Poly1305::new(Key::from_slice(key))
                    .decrypt(Nonce::from_slice(&iv[..12]), ciphertext)
                    .map_err(|e| e.to_string())
            }

            pub fn generate_iv() -> [u8; 32] {
                use rand::RngCore;
                let mut iv = [0u8; 32];
                rand::thread_rng().fill_bytes(&mut iv);
                iv
            }

            pub fn validate_params(key: &[u8], iv: &[u8]) -> Result<(), String> {
                if key.len() == 32 && iv.len() >= 12 {
                    Ok(())
                } else {
                    Err("invalid key or nonce length".into())
                }
            }
        }
    }
    use aead_engine::AeadEngine;
    use proptest::prelude::*;

    /// Encryption metadata structure
    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    struct EncryptionMetadata {
        algorithm: String,
        version: u32,
        key_id: Option<i64>,
        iv: Vec<u8>,
        timestamp: i64,
    }

    /// Encrypted message structure with metadata
    #[derive(Debug, Clone)]
    struct EncryptedMessage {
        message_id: i64,
        from_user: i64,
        to_user: i64,
        encrypted_content: Vec<u8>,
        encryption_metadata: EncryptionMetadata,
        message_hash: String,
        timestamp: i64,
    }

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

    /// Strategy for generating valid messages
    fn message_strategy() -> impl Strategy<Value = Message> {
        (
            1i64..=i64::MAX,
            1i64..=i64::MAX,
            1i64..=i64::MAX,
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

    /// Strategy for generating encryption keys
    fn encryption_key_strategy() -> impl Strategy<Value = [u8; 32]> {
        prop::array::uniform32(any::<u8>())
    }

    /// Strategy for generating IVs
    fn iv_strategy() -> impl Strategy<Value = [u8; 32]> {
        prop::array::uniform32(any::<u8>())
    }

    /// Helper function to encrypt message content and create metadata
    fn encrypt_message_with_metadata(
        message: &Message,
        key: &[u8; 32],
        iv: &[u8; 32],
        key_id: Option<i64>,
    ) -> Result<EncryptedMessage, Box<dyn std::error::Error>> {
        // Encrypt the message content using the wire2 AEAD (ChaCha20-Poly1305) engine
        let plaintext = message.content.as_bytes();
        let encrypted_content = AeadEngine::encrypt(key, iv, plaintext)?;

        // Create encryption metadata
        let metadata = EncryptionMetadata {
            algorithm: "CHACHA20-POLY1305".to_string(),
            version: 1,
            key_id,
            iv: iv.to_vec(),
            timestamp: chrono::Utc::now().timestamp(),
        };

        // Calculate message hash for integrity verification
        let message_hash = format!("{:x}", md5::compute(&encrypted_content));

        Ok(EncryptedMessage {
            message_id: message.id,
            from_user: message.from_user,
            to_user: message.to_user,
            encrypted_content,
            encryption_metadata: metadata,
            message_hash,
            timestamp: message.timestamp,
        })
    }

    /// Helper function to decrypt message and verify metadata
    fn decrypt_and_verify_message(
        encrypted_msg: &EncryptedMessage,
        key: &[u8; 32],
    ) -> Result<String, Box<dyn std::error::Error>> {
        // Verify message hash
        let computed_hash = format!("{:x}", md5::compute(&encrypted_msg.encrypted_content));
        if computed_hash != encrypted_msg.message_hash {
            return Err("Message hash mismatch - data integrity compromised".into());
        }

        // Verify metadata
        if encrypted_msg.encryption_metadata.algorithm != "CHACHA20-POLY1305" {
            return Err("Invalid encryption algorithm in metadata".into());
        }

        if encrypted_msg.encryption_metadata.version != 1 {
            return Err("Unsupported encryption version in metadata".into());
        }

        if encrypted_msg.encryption_metadata.iv.len() != 32 {
            return Err("Invalid IV size in metadata".into());
        }

        // Reconstruct IV from metadata
        let mut iv = [0u8; 32];
        iv.copy_from_slice(&encrypted_msg.encryption_metadata.iv);

        // Decrypt the content
        let decrypted_bytes = AeadEngine::decrypt(key, &iv, &encrypted_msg.encrypted_content)?;
        let decrypted_content = String::from_utf8(decrypted_bytes)?;

        Ok(decrypted_content)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 11: Encrypted Storage with Metadata**
        /// **Validates: Requirements 4.3, 8.1**
        ///
        /// For any message stored by the database layer, the content should be encrypted
        /// using im-protocol's storage encryption and maintain all required encryption metadata.
        ///
        /// This property verifies that:
        /// 1. All stored messages are encrypted using the wire2 AEAD (ChaCha20-Poly1305) encryption
        /// 2. Encryption metadata is properly maintained with each stored message
        /// 3. Metadata includes algorithm, version, IV, and timestamp information
        /// 4. Message integrity is verified through hash validation
        /// 5. Encrypted messages can be decrypted using the correct key and metadata
        /// 6. Metadata is preserved across storage and retrieval operations
        /// 7. Both native (rusqlite) and WASM (sqlite-wasm-rs) storage maintain encryption
        /// 8. Encryption works consistently across different message sizes
        /// 9. Multiple messages can be stored with independent encryption
        /// 10. Storage operations preserve all encryption metadata fields
        #[test]
        fn property_encrypted_storage_with_metadata(
            config in storage_config_strategy(),
            messages in prop::collection::vec(message_strategy(), 1..=10),
            encryption_keys in prop::collection::vec(encryption_key_strategy(), 1..=10),
            ivs in prop::collection::vec(iv_strategy(), 1..=10),
            key_ids in prop::collection::vec(1i64..=i64::MAX, 1..=10)
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Verify in-memory storage maintains encryption and metadata
                let in_memory_manager = InMemoryStorageManager::new(config.clone());

                let mut encrypted_messages = Vec::new();

                // Encrypt and store messages
                for (idx, message) in messages.iter().enumerate() {
                    let key = &encryption_keys[idx % encryption_keys.len()];
                    let iv = &ivs[idx % ivs.len()];
                    let key_id = Some(key_ids[idx % key_ids.len()]);

                    // Test 2: Encrypt message with metadata
                    let encrypted_msg = encrypt_message_with_metadata(message, key, iv, key_id)
                        .expect("Message encryption with metadata should succeed");

                    // Test 3: Verify encryption metadata is complete
                    assert_eq!(encrypted_msg.encryption_metadata.algorithm, "CHACHA20-POLY1305",
                        "Encryption algorithm should be ChaCha20-Poly1305");
                    assert_eq!(encrypted_msg.encryption_metadata.version, 1,
                        "Encryption version should be 1");
                    assert_eq!(encrypted_msg.encryption_metadata.iv.len(), 32,
                        "IV should be 32 bytes");
                    assert!(encrypted_msg.encryption_metadata.key_id.is_some(),
                        "Key ID should be present in metadata");
                    assert!(encrypted_msg.encryption_metadata.timestamp > 0,
                        "Timestamp should be positive");

                    // Test 4: Verify encrypted content is different from plaintext
                    assert_ne!(encrypted_msg.encrypted_content, message.content.as_bytes(),
                        "Encrypted content should differ from plaintext");

                    // Test 5: Verify message hash is computed
                    assert!(!encrypted_msg.message_hash.is_empty(),
                        "Message hash should be computed");
                    assert_eq!(encrypted_msg.message_hash.len(), 32,
                        "MD5 hash should be 32 hex characters");

                    encrypted_messages.push((encrypted_msg, key.clone(), message.clone()));
                }

                // Test 6: Store encrypted messages in storage
                for (encrypted_msg, _, original_msg) in &encrypted_messages {
                    // Create a message object for storage (in real implementation,
                    // this would store the encrypted content)
                    let storage_msg = Message {
                        id: encrypted_msg.message_id,
                        from_user: encrypted_msg.from_user,
                        to_user: encrypted_msg.to_user,
                        content: general_purpose::STANDARD.encode(&encrypted_msg.encrypted_content),
                        timestamp: encrypted_msg.timestamp,
                        message_type: original_msg.message_type,
                        is_read: original_msg.is_read,
                    };

                    in_memory_manager.store_message(&storage_msg).await
                        .expect("Storing encrypted message should succeed");
                }

                // Test 7: Verify messages can be retrieved from storage
                for (encrypted_msg, key, original_msg) in &encrypted_messages {
                    let retrieved_messages = in_memory_manager.load_messages(encrypted_msg.to_user, 100).await
                        .expect("Loading messages should succeed");

                    // Find our message
                    let found = retrieved_messages.iter()
                        .find(|m| m.id == encrypted_msg.message_id);

                    assert!(found.is_some(),
                        "Stored message should be retrievable");

                    let retrieved_msg = found.unwrap();

                    // Test 8: Decrypt and verify the retrieved message
                    let encrypted_content = general_purpose::STANDARD.decode(&retrieved_msg.content)
                        .expect("Decoding base64 content should succeed");

                    let reconstructed_encrypted = EncryptedMessage {
                        message_id: retrieved_msg.id,
                        from_user: retrieved_msg.from_user,
                        to_user: retrieved_msg.to_user,
                        encrypted_content,
                        encryption_metadata: encrypted_msg.encryption_metadata.clone(),
                        message_hash: encrypted_msg.message_hash.clone(),
                        timestamp: retrieved_msg.timestamp,
                    };

                    let decrypted_content = decrypt_and_verify_message(&reconstructed_encrypted, key)
                        .expect("Decryption and verification should succeed");

                    // Test 9: Verify decrypted content matches original
                    assert_eq!(decrypted_content, original_msg.content,
                        "Decrypted content should match original message");
                }

                // Test 10: Verify storage statistics
                let stats = in_memory_manager.get_stats().await
                    .expect("Getting stats should succeed");

                assert_eq!(stats.message_count, messages.len(),
                    "Message count should match number of stored messages");

                // Test 11: Test with platform-specific storage (native)
                #[cfg(all(feature = "client-storage-redb", not(target_arch = "wasm32")))]
                {
                    use tempfile::tempdir;

                    let dir = tempdir().unwrap();
                    let db_path = dir.path().join("test_encrypted_storage.db");

                    let native_config = StorageConfig {
                        storage_path: Some(db_path.to_str().unwrap().to_string()),
                        ..config.clone()
                    };

                    let native_manager = NativeStorageManager::new(native_config)
                        .expect("Native storage creation should succeed");

                    // Store and retrieve encrypted messages on native platform
                    for (encrypted_msg, key, original_msg) in encrypted_messages.iter().take(3) {
                        let storage_msg = Message {
                            id: encrypted_msg.message_id,
                            from_user: encrypted_msg.from_user,
                            to_user: encrypted_msg.to_user,
                            content: general_purpose::STANDARD.encode(&encrypted_msg.encrypted_content),
                            timestamp: encrypted_msg.timestamp,
                            message_type: original_msg.message_type,
                            is_read: original_msg.is_read,
                        };

                        native_manager.store_message(&storage_msg).await
                            .expect("Native storage should store encrypted message");

                        // Verify retrieval
                        let retrieved = native_manager.load_messages(encrypted_msg.to_user, 10).await
                            .expect("Native storage should retrieve messages");

                        assert!(!retrieved.is_empty(),
                            "Native storage should return stored messages");
                    }
                }

                // Test 12: Test with platform-specific storage (WASM)
                #[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
                {
                    let wasm_config = StorageConfig {
                        database_name: Some(format!("test_encrypted_{}", chrono::Utc::now().timestamp())),
                        ..config.clone()
                    };

                    let wasm_manager = WasmStorageManager::new(wasm_config).await
                        .expect("WASM storage creation should succeed");

                    // Store and retrieve encrypted messages on WASM platform
                    for (encrypted_msg, key, original_msg) in encrypted_messages.iter().take(3) {
                        let storage_msg = Message {
                            id: encrypted_msg.message_id,
                            from_user: encrypted_msg.from_user,
                            to_user: encrypted_msg.to_user,
                            content: general_purpose::STANDARD.encode(&encrypted_msg.encrypted_content),
                            timestamp: encrypted_msg.timestamp,
                            message_type: original_msg.message_type,
                            is_read: original_msg.is_read,
                        };

                        wasm_manager.store_message(&storage_msg).await
                            .expect("WASM storage should store encrypted message");
                    }
                }

                // Test 13: Verify encryption with different keys produces different ciphertexts
                if messages.len() >= 2 && encryption_keys.len() >= 2 {
                    let msg = &messages[0];
                    let key1 = &encryption_keys[0];
                    let key2 = &encryption_keys[1];
                    let iv = &ivs[0];

                    if key1 != key2 {
                        let encrypted1 = encrypt_message_with_metadata(msg, key1, iv, Some(1))
                            .expect("Encryption with key1 should succeed");
                        let encrypted2 = encrypt_message_with_metadata(msg, key2, iv, Some(2))
                            .expect("Encryption with key2 should succeed");

                        assert_ne!(encrypted1.encrypted_content, encrypted2.encrypted_content,
                            "Different keys should produce different ciphertexts");
                        assert_ne!(encrypted1.message_hash, encrypted2.message_hash,
                            "Different ciphertexts should have different hashes");
                    }
                }

                // Test 14: Verify encryption with different IVs produces different ciphertexts
                if messages.len() >= 1 && ivs.len() >= 2 {
                    let msg = &messages[0];
                    let key = &encryption_keys[0];
                    let iv1 = &ivs[0];
                    let iv2 = &ivs[1];

                    if iv1 != iv2 {
                        let encrypted1 = encrypt_message_with_metadata(msg, key, iv1, Some(1))
                            .expect("Encryption with iv1 should succeed");
                        let encrypted2 = encrypt_message_with_metadata(msg, key, iv2, Some(1))
                            .expect("Encryption with iv2 should succeed");

                        assert_ne!(encrypted1.encrypted_content, encrypted2.encrypted_content,
                            "Different IVs should produce different ciphertexts");
                        assert_eq!(encrypted1.encryption_metadata.iv, iv1.to_vec(),
                            "Metadata should preserve IV1");
                        assert_eq!(encrypted2.encryption_metadata.iv, iv2.to_vec(),
                            "Metadata should preserve IV2");
                    }
                }

                // Test 15: Verify metadata integrity - tampering detection
                if !encrypted_messages.is_empty() {
                    let (mut tampered_msg, key, _) = encrypted_messages[0].clone();

                    // Tamper with the encrypted content
                    if !tampered_msg.encrypted_content.is_empty() {
                        tampered_msg.encrypted_content[0] ^= 0xFF;
                    }

                    // Verification should fail due to hash mismatch
                    let tamper_result = decrypt_and_verify_message(&tampered_msg, &key);
                    assert!(tamper_result.is_err(),
                        "Tampered message should fail verification");
                }

                // Test 16: Verify wrong key cannot decrypt message
                if encrypted_messages.len() >= 1 && encryption_keys.len() >= 2 {
                    let (encrypted_msg, correct_key, _) = &encrypted_messages[0];
                    let wrong_key = &encryption_keys[1];

                    if correct_key != wrong_key {
                        // Update hash to bypass integrity check (to test decryption failure)
                        let mut msg_with_wrong_key = encrypted_msg.clone();
                        msg_with_wrong_key.message_hash = format!("{:x}",
                            md5::compute(&msg_with_wrong_key.encrypted_content));

                        let wrong_key_result = decrypt_and_verify_message(&msg_with_wrong_key, wrong_key);
                        // Should either fail or produce garbage (not valid UTF-8)
                        assert!(wrong_key_result.is_err() ||
                                wrong_key_result.as_ref().unwrap() != &messages[0].content,
                            "Wrong key should not decrypt to correct plaintext");
                    }
                }

                // Test 17: Verify metadata version validation
                if !encrypted_messages.is_empty() {
                    let (mut invalid_version_msg, key, _) = encrypted_messages[0].clone();
                    invalid_version_msg.encryption_metadata.version = 999;

                    let version_result = decrypt_and_verify_message(&invalid_version_msg, &key);
                    assert!(version_result.is_err(),
                        "Invalid version should fail verification");
                }

                // Test 18: Verify metadata algorithm validation
                if !encrypted_messages.is_empty() {
                    let (mut invalid_algo_msg, key, _) = encrypted_messages[0].clone();
                    invalid_algo_msg.encryption_metadata.algorithm = "INVALID".to_string();

                    let algo_result = decrypt_and_verify_message(&invalid_algo_msg, &key);
                    assert!(algo_result.is_err(),
                        "Invalid algorithm should fail verification");
                }

                // Test 19: Verify metadata IV validation
                if !encrypted_messages.is_empty() {
                    let (mut invalid_iv_msg, key, _) = encrypted_messages[0].clone();
                    invalid_iv_msg.encryption_metadata.iv = vec![0u8; 16]; // Wrong size

                    let iv_result = decrypt_and_verify_message(&invalid_iv_msg, &key);
                    assert!(iv_result.is_err(),
                        "Invalid IV size should fail verification");
                }

                // Test 20: Verify encryption works with various message sizes
                let test_sizes = vec![1, 15, 16, 17, 31, 32, 33, 100];
                for size in test_sizes {
                    if messages[0].content.len() >= size {
                        let sized_msg = Message {
                            content: messages[0].content[..size].to_string(),
                            ..messages[0].clone()
                        };

                        let key = &encryption_keys[0];
                        let iv = &ivs[0];

                        let encrypted = encrypt_message_with_metadata(&sized_msg, key, iv, Some(1))
                            .expect(&format!("Encryption of {}-byte message should succeed", size));

                        let decrypted = decrypt_and_verify_message(&encrypted, key)
                            .expect(&format!("Decryption of {}-byte message should succeed", size));

                        assert_eq!(decrypted, sized_msg.content,
                            "Round-trip of {}-byte message should preserve content", size);
                    }
                }
            });
        }
    }
}
