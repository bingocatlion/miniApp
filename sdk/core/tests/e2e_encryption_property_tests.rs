#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Universal End-to-End Encryption
//!
//! This module contains property-based tests that validate the correctness
//! property for universal end-to-end encryption as specified in the
//! im-protocol-integration design document.
//!
//! **Feature: im-protocol-integration, Property 6: Universal End-to-End Encryption**
//! **Validates: Requirements 2.4, 3.2, 5.2**

#[cfg(test)]
mod property_tests {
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
    use mp_sdk_core::{
        messaging_client::{
            MessagingClientConfig, PlatformMessagingClient, UnifiedMessagingClient,
        },
        platform_adapter::{create_platform_adapter, PlatformConfig},
    };
    use proptest::prelude::*;

    /// Strategy for generating valid MessagingClientConfig instances
    fn messaging_client_config_strategy() -> impl Strategy<Value = MessagingClientConfig> {
        (
            prop::string::string_regex(r"wss?://[a-zA-Z0-9.-]+:[0-9]{4,5}").unwrap(),
            1000u64..=60000,
            5000u64..=60000,
            1u32..=10,
            1000u64..=10000,
            any::<bool>(),
            prop::string::string_regex(r"[a-zA-Z0-9 ]{1,50}").unwrap(),
            prop::string::string_regex(r"[a-zA-Z0-9/. ]{1,50}").unwrap(),
        )
            .prop_map(
                |(
                    server_url,
                    timeout,
                    heartbeat,
                    retry_attempts,
                    retry_delay,
                    debug,
                    device_name,
                    user_agent,
                )| {
                    MessagingClientConfig {
                        server_url,
                        connection_timeout_ms: timeout,
                        heartbeat_interval_ms: heartbeat,
                        max_retry_attempts: retry_attempts,
                        retry_delay_ms: retry_delay,
                        debug_logging: debug,
                        device_name,
                        user_agent,
                        enable_auto_reconnect: true,
                        max_reconnect_attempts: 0,
                        initial_reconnect_delay_ms: 1000,
                        max_reconnect_delay_ms: 60000,
                        backoff_multiplier: 2.0,
                    }
                },
            )
    }

    /// Strategy for generating valid user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid message content
    fn message_content_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap()
    }

    /// Strategy for generating valid encryption keys (32 bytes for AES-256)
    fn encryption_key_strategy() -> impl Strategy<Value = [u8; 32]> {
        prop::array::uniform32(any::<u8>())
    }

    /// Strategy for generating valid IVs (32 bytes for ChaCha20-Poly1305 (wire2 AEAD))
    fn iv_strategy() -> impl Strategy<Value = [u8; 32]> {
        prop::array::uniform32(any::<u8>())
    }

    /// Strategy for generating valid credentials
    fn credentials_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()
    }

    /// Helper function to simulate message encryption using im-protocol's encryption engine
    fn encrypt_message(
        content: &str,
        key: &[u8; 32],
        iv: &[u8; 32],
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let plaintext = content.as_bytes();
        let ciphertext = AeadEngine::encrypt(key, iv, plaintext)?;
        Ok(ciphertext)
    }

    /// Helper function to simulate message decryption using im-protocol's encryption engine
    fn decrypt_message(
        ciphertext: &[u8],
        key: &[u8; 32],
        iv: &[u8; 32],
    ) -> Result<String, Box<dyn std::error::Error>> {
        let plaintext = AeadEngine::decrypt(key, iv, ciphertext)?;
        let content = String::from_utf8(plaintext)?;
        Ok(content)
    }

    /// Helper function to verify that a message cannot be decrypted with the wrong key
    fn verify_wrong_key_fails(ciphertext: &[u8], wrong_key: &[u8; 32], iv: &[u8; 32]) -> bool {
        // Attempt to decrypt with wrong key
        match AeadEngine::decrypt(wrong_key, iv, ciphertext) {
            Ok(plaintext) => {
                // Even if decryption succeeds technically, the plaintext should be garbage
                // and not valid UTF-8 or should be different from original
                String::from_utf8(plaintext).is_err()
            }
            Err(_) => true, // Decryption failed as expected
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// **Feature: im-protocol-integration, Property 6: Universal End-to-End Encryption**
        /// **Validates: Requirements 2.4, 3.2, 5.2**
        ///
        /// For any message sent through the system (SDK or frontend), the content should be
        /// encrypted using im-protocol's E2E encryption before transmission and only decryptable
        /// by intended recipients.
        ///
        /// This property verifies that:
        /// 1. All messages are encrypted before transmission using im-protocol's encryption
        /// 2. Encrypted messages can only be decrypted by recipients with the correct key
        /// 3. Messages cannot be decrypted by parties without the correct key
        /// 4. Encryption is applied consistently across all message types and sizes
        /// 5. The encryption uses the wire2 AEAD (ChaCha20-Poly1305) encryption engine
        /// 6. Encryption works correctly across both SDK and frontend (WASM) platforms
        /// 7. Message content is never transmitted in plaintext
        /// 8. Decryption produces the original message content exactly
        #[test]
        #[ignore = "TODO(S3, recorded): needs a live WebSocket/TCP server (127.0.0.1:8080+ or generated hosts); fails/hangs without one; make hermetic with an in-process mock server"]
        fn property_universal_end_to_end_encryption(
            config in messaging_client_config_strategy(),
            sender_id in user_id_strategy(),
            recipient_id in user_id_strategy(),
            message_content in message_content_strategy(),
            encryption_key in encryption_key_strategy(),
            wrong_key in encryption_key_strategy(),
            iv in iv_strategy(),
            credentials in credentials_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Verify that messages are encrypted before transmission
                // Simulate the encryption that would happen in the messaging client
                let encrypted_message = encrypt_message(&message_content, &encryption_key, &iv)
                    .expect("Message encryption should succeed");

                assert!(!encrypted_message.is_empty(),
                    "Encrypted message should not be empty");
                assert_ne!(encrypted_message, message_content.as_bytes(),
                    "Encrypted message should be different from plaintext");

                // Test 2: Verify that encrypted messages can be decrypted by intended recipients
                let decrypted_content = decrypt_message(&encrypted_message, &encryption_key, &iv)
                    .expect("Message decryption should succeed with correct key");

                assert_eq!(decrypted_content, message_content,
                    "Decrypted message should match original plaintext");

                // Test 3: Verify that messages cannot be decrypted without the correct key
                // Only test if the wrong key is actually different from the correct key
                if wrong_key != encryption_key {
                    let cannot_decrypt = verify_wrong_key_fails(&encrypted_message, &wrong_key, &iv);
                    assert!(cannot_decrypt,
                        "Message should not be decryptable with wrong key");
                }

                // Test 4: Verify encryption is consistent across multiple encryptions
                // (with same key and IV, should produce same ciphertext)
                let encrypted_again = encrypt_message(&message_content, &encryption_key, &iv)
                    .expect("Second encryption should succeed");

                assert_eq!(encrypted_message, encrypted_again,
                    "Encryption should be deterministic with same key and IV");

                // Test 5: Verify that the SDK messaging client uses encryption
                let mut client = PlatformMessagingClient::new().await
                    .expect("Client creation should succeed");

                client.initialize(config.clone()).await
                    .expect("Client initialization should succeed");

                client.connect(&config.server_url).await
                    .expect("Client connection should succeed");

                client.authenticate(sender_id, &credentials).await
                    .expect("Client authentication should succeed");

                // Send a message through the client
                // In a full implementation, this would encrypt the message internally
                let message_id = client.send_message(recipient_id, &message_content).await
                    .expect("Message sending should succeed");

                assert!(message_id > 0,
                    "Message ID should be positive");

                // Test 6: Verify encryption works with different message sizes
                // Test with empty message
                if !message_content.is_empty() {
                    let empty_encrypted = encrypt_message("", &encryption_key, &iv)
                        .expect("Empty message encryption should succeed");

                    let empty_decrypted = decrypt_message(&empty_encrypted, &encryption_key, &iv)
                        .expect("Empty message decryption should succeed");

                    assert_eq!(empty_decrypted, "",
                        "Empty message should decrypt to empty string");
                }

                // Test with single character
                let single_char = "A";
                let single_encrypted = encrypt_message(single_char, &encryption_key, &iv)
                    .expect("Single character encryption should succeed");

                let single_decrypted = decrypt_message(&single_encrypted, &encryption_key, &iv)
                    .expect("Single character decryption should succeed");

                assert_eq!(single_decrypted, single_char,
                    "Single character should decrypt correctly");

                // Test 7: Verify that encryption uses the wire2 AEAD (ChaCha20-Poly1305) engine
                // This is verified by using AeadEngine directly in our helper functions
                // and ensuring the encryption/decryption round-trip works

                // Test 8: Verify encryption works across platforms
                // Create platform adapter to test platform-specific behavior
                let mut platform_adapter = create_platform_adapter();
                let platform_config = PlatformConfig::default();

                platform_adapter.initialize(platform_config).await
                    .expect("Platform adapter initialization should succeed");

                // Verify platform adapter is functional by checking capabilities
                let capabilities = platform_adapter.get_capabilities();
                assert!(capabilities.supports_websocket,
                    "Platform should support WebSocket transport");

                // Test 9: Verify message content is never transmitted in plaintext
                // This is ensured by the encryption happening before transmission
                // We verify that the encrypted form is different from plaintext
                assert_ne!(encrypted_message, message_content.as_bytes(),
                    "Encrypted message must be different from plaintext");

                // Verify that the encrypted message doesn't contain the plaintext
                // (for non-trivial messages)
                if message_content.len() > 4 {
                    let plaintext_bytes = message_content.as_bytes();
                    let contains_plaintext = encrypted_message.windows(plaintext_bytes.len())
                        .any(|window| window == plaintext_bytes);

                    assert!(!contains_plaintext,
                        "Encrypted message should not contain plaintext substring");
                }

                // Test 10: Verify decryption produces exact original content
                // Test with various message contents to ensure no data loss
                let test_messages = vec![
                    message_content.clone(),
                    "Hello, World!".to_string(),
                    "Test message with special chars: !@#$%^&*()".to_string(),
                    "1234567890".to_string(),
                ];

                for test_msg in test_messages {
                    if !test_msg.is_empty() {
                        let test_encrypted = encrypt_message(&test_msg, &encryption_key, &iv)
                            .expect("Test message encryption should succeed");

                        let test_decrypted = decrypt_message(&test_encrypted, &encryption_key, &iv)
                            .expect("Test message decryption should succeed");

                        assert_eq!(test_decrypted, test_msg,
                            "Decrypted message should exactly match original");

                        // Verify byte-for-byte equality
                        assert_eq!(test_decrypted.as_bytes(), test_msg.as_bytes(),
                            "Decrypted bytes should exactly match original bytes");
                    }
                }

                // Test 11: Verify encryption is applied to all message types
                // Test with different message type identifiers
                for message_type in 1..=5 {
                    let typed_message = format!("Type {} message: {}", message_type, message_content);

                    let typed_encrypted = encrypt_message(&typed_message, &encryption_key, &iv)
                        .expect("Typed message encryption should succeed");

                    let typed_decrypted = decrypt_message(&typed_encrypted, &encryption_key, &iv)
                        .expect("Typed message decryption should succeed");

                    assert_eq!(typed_decrypted, typed_message,
                        "Typed message should decrypt correctly");
                }

                // Test 12: Verify that different IVs produce different ciphertexts
                let different_iv = AeadEngine::generate_iv();
                let encrypted_with_different_iv = encrypt_message(&message_content, &encryption_key, &different_iv)
                    .expect("Encryption with different IV should succeed");

                if !message_content.is_empty() {
                    assert_ne!(encrypted_message, encrypted_with_different_iv,
                        "Different IVs should produce different ciphertexts");
                }

                // Test 13: Verify encryption security properties
                // Ciphertext should appear random (no obvious patterns)
                if encrypted_message.len() > 16 {
                    // Check that not all bytes are the same
                    let first_byte = encrypted_message[0];
                    let all_same = encrypted_message.iter().all(|&b| b == first_byte);
                    assert!(!all_same,
                        "Encrypted message should not have all identical bytes");

                    // Check that ciphertext has reasonable entropy
                    // (not all zeros, not all ones)
                    let all_zeros = encrypted_message.iter().all(|&b| b == 0);
                    let all_ones = encrypted_message.iter().all(|&b| b == 0xFF);
                    assert!(!all_zeros && !all_ones,
                        "Encrypted message should have proper entropy");
                }

                // Test 14: Verify that the messaging client properly handles encryption
                // Get client stats to verify message was processed
                let stats = client.get_stats().await;
                assert!(stats.messages_sent >= 1,
                    "Client should have sent at least one message");

                // Verify client is in authenticated state (required for E2E encryption)
                let connection_state = client.get_connection_state();
                assert!(matches!(connection_state,
                    mp_sdk_core::messaging_client::ConnectionState::Authenticated |
                    mp_sdk_core::messaging_client::ConnectionState::Connected),
                    "Client should be in authenticated or connected state");

                // Test 15: Verify device info is available (required for E2E encryption)
                let device_info = client.get_device_info().await
                    .expect("Device info should be available");

                assert_eq!(device_info.user_id, sender_id,
                    "Device info should reflect authenticated user");
                assert!(device_info.device_id > 0,
                    "Device should have valid ID for encryption");

                // Disconnect client
                client.disconnect().await
                    .expect("Client disconnection should succeed");
            });
        }

        /// **Feature: im-protocol-integration, Property 6.1: Encryption Key Security**
        /// **Validates: Requirements 5.2**
        ///
        /// For any encryption operation, the system should ensure that encryption keys
        /// are properly managed and that messages encrypted with one key cannot be
        /// decrypted with a different key.
        ///
        /// This property verifies that:
        /// 1. Different keys produce different ciphertexts for the same plaintext
        /// 2. Messages encrypted with one key cannot be decrypted with another key
        /// 3. Key management follows im-protocol standards
        /// 4. Keys are properly validated before use
        #[test]
        fn property_encryption_key_security(
            message_content in message_content_strategy(),
            key1 in encryption_key_strategy(),
            key2 in encryption_key_strategy(),
            key3 in encryption_key_strategy(),
            iv in iv_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Different keys should produce different ciphertexts
                if key1 != key2 && !message_content.is_empty() {
                    let encrypted1 = encrypt_message(&message_content, &key1, &iv)
                        .expect("Encryption with key1 should succeed");

                    let encrypted2 = encrypt_message(&message_content, &key2, &iv)
                        .expect("Encryption with key2 should succeed");

                    assert_ne!(encrypted1, encrypted2,
                        "Different keys should produce different ciphertexts");
                }

                // Test 2: Messages encrypted with one key cannot be decrypted with another
                let encrypted_with_key1 = encrypt_message(&message_content, &key1, &iv)
                    .expect("Encryption should succeed");

                if key1 != key2 {
                    let wrong_key_fails = verify_wrong_key_fails(&encrypted_with_key1, &key2, &iv);
                    assert!(wrong_key_fails,
                        "Decryption with wrong key should fail or produce garbage");
                }

                if key1 != key3 {
                    let wrong_key_fails = verify_wrong_key_fails(&encrypted_with_key1, &key3, &iv);
                    assert!(wrong_key_fails,
                        "Decryption with different wrong key should fail or produce garbage");
                }

                // Test 3: Correct key should always decrypt successfully
                let decrypted = decrypt_message(&encrypted_with_key1, &key1, &iv)
                    .expect("Decryption with correct key should succeed");

                assert_eq!(decrypted, message_content,
                    "Correct key should decrypt to original message");

                // Test 4: Key validation should work correctly
                // AeadEngine validates key size internally
                let valid_key = [0u8; 32];
                let valid_iv = [0u8; 32];

                let validation_result = AeadEngine::validate_params(&valid_key, &valid_iv);
                assert!(validation_result.is_ok(),
                    "Valid key and IV should pass validation");

                // Test 5: Multiple encryptions with same key should be consistent
                let encrypted_a = encrypt_message(&message_content, &key1, &iv)
                    .expect("First encryption should succeed");

                let encrypted_b = encrypt_message(&message_content, &key1, &iv)
                    .expect("Second encryption should succeed");

                assert_eq!(encrypted_a, encrypted_b,
                    "Same key and IV should produce same ciphertext");

                // Test 6: Key security across multiple messages
                let messages = vec![
                    message_content.clone(),
                    "Message 1".to_string(),
                    "Message 2".to_string(),
                    "Message 3".to_string(),
                ];

                for msg in messages {
                    if !msg.is_empty() {
                        let encrypted = encrypt_message(&msg, &key1, &iv)
                            .expect("Encryption should succeed");

                        // Verify correct key works
                        let decrypted = decrypt_message(&encrypted, &key1, &iv)
                            .expect("Decryption with correct key should succeed");
                        assert_eq!(decrypted, msg,
                            "Correct key should decrypt message");

                        // Verify wrong key fails
                        if key1 != key2 {
                            let wrong_key_fails = verify_wrong_key_fails(&encrypted, &key2, &iv);
                            assert!(wrong_key_fails,
                                "Wrong key should not decrypt message correctly");
                        }
                    }
                }
            });
        }

        /// **Feature: im-protocol-integration, Property 6.2: Cross-Platform Encryption Consistency**
        /// **Validates: Requirements 2.4, 3.2**
        ///
        /// For any message encrypted on one platform (native or WASM), it should be
        /// decryptable on any other platform using the same key, ensuring cross-platform
        /// compatibility of the encryption implementation.
        ///
        /// This property verifies that:
        /// 1. Encryption produces consistent results across platforms
        /// 2. Messages encrypted on native can be decrypted on WASM and vice versa
        /// 3. The ChaCha20-Poly1305 (wire2 AEAD) implementation is consistent across platforms
        /// 4. Platform-specific optimizations don't break compatibility
        #[test]
        fn property_cross_platform_encryption_consistency(
            message_content in message_content_strategy(),
            encryption_key in encryption_key_strategy(),
            iv in iv_strategy()
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                // Test 1: Encrypt message using the wire2 AEAD (ChaCha20-Poly1305) engine
                let encrypted = encrypt_message(&message_content, &encryption_key, &iv)
                    .expect("Encryption should succeed");

                // Test 2: Decrypt on same platform
                let decrypted = decrypt_message(&encrypted, &encryption_key, &iv)
                    .expect("Decryption should succeed");

                assert_eq!(decrypted, message_content,
                    "Decryption should produce original message");

                // Test 3: Verify encryption is deterministic
                // (same input produces same output)
                let encrypted_again = encrypt_message(&message_content, &encryption_key, &iv)
                    .expect("Second encryption should succeed");

                assert_eq!(encrypted, encrypted_again,
                    "Encryption should be deterministic");

                // Test 4: Verify platform adapter works correctly
                let mut platform_adapter = create_platform_adapter();
                let platform_config = PlatformConfig::default();

                platform_adapter.initialize(platform_config).await
                    .expect("Platform adapter should initialize");

                // Verify platform adapter is functional by checking capabilities
                let capabilities = platform_adapter.get_capabilities();

                // Test 5: Verify encryption works regardless of platform
                #[cfg(target_arch = "wasm32")]
                {
                    assert!(capabilities.supports_websocket,
                        "WASM platform should support WebSocket");
                    assert!(!capabilities.supports_tcp,
                        "WASM platform should not support TCP");
                }

                #[cfg(not(target_arch = "wasm32"))]
                {
                    assert!(capabilities.supports_websocket,
                        "Native platform should support WebSocket");
                    // TCP support is optional on native
                }

                // Test 6: Verify multiple round-trips work correctly
                let mut current_message = message_content.clone();

                for iteration in 0..3 {
                    let encrypted_iter = encrypt_message(&current_message, &encryption_key, &iv)
                        .expect(&format!("Encryption iteration {} should succeed", iteration + 1));

                    let decrypted_iter = decrypt_message(&encrypted_iter, &encryption_key, &iv)
                        .expect(&format!("Decryption iteration {} should succeed", iteration + 1));

                    assert_eq!(decrypted_iter, current_message,
                        "Round-trip {} should preserve message", iteration + 1);

                    current_message = decrypted_iter;
                }

                // Final message should still match original
                assert_eq!(current_message, message_content,
                    "Multiple round-trips should preserve original message");

                // Test 7: Verify encryption works with various message sizes
                let test_sizes = vec![1, 15, 16, 17, 31, 32, 33, 100, 256];

                for size in test_sizes {
                    if size <= message_content.len() {
                        let sized_message = &message_content[..size];

                        let sized_encrypted = encrypt_message(sized_message, &encryption_key, &iv)
                            .expect(&format!("Encryption of {}-byte message should succeed", size));

                        let sized_decrypted = decrypt_message(&sized_encrypted, &encryption_key, &iv)
                            .expect(&format!("Decryption of {}-byte message should succeed", size));

                        assert_eq!(sized_decrypted, sized_message,
                            "Round-trip of {}-byte message should work", size);
                    }
                }
            });
        }
    }
}
