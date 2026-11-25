#![cfg(feature = "server")]

//! Property-Based Tests for MessageServer Update Broadcasting
//!
//! This module contains property-based tests for the MessageServer broadcasting functionality.
//! These tests validate the correctness properties defined in the design document.

use async_trait::async_trait;
use mp_im_protocol::error::ProtocolResult;
use mp_im_protocol::message::UpdateBuilder;
use mp_im_protocol::server::storage::{DeviceRecord, ServerStorage};
use mp_im_protocol::server::{DeviceContext, InMemoryServerStorage, MessageServer, ServerConfig};
use mp_im_protocol::transport::connection::Connection;
use proptest::prelude::*;

mod support;
use std::sync::Arc;

// Mock Connection for testing
struct MockConnection {
    id: String,
    remote_addr: Option<String>,
    is_connected: bool,
}

impl MockConnection {
    fn new(id: String, remote_addr: Option<String>) -> Self {
        Self {
            id,
            remote_addr,
            is_connected: true,
        }
    }
}

/// Test capture sink (records serialized wire2 messages).
impl mp_im_protocol::server::SecureSink for MockConnection {}

#[async_trait]
impl Connection for MockConnection {
    async fn send(&mut self, _data: &[u8]) -> ProtocolResult<()> {
        if !self.is_connected {
            return Err(mp_im_protocol::error::ProtocolError::InternalError(
                "Connection closed".to_string(),
            ));
        }
        Ok(())
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        Ok(vec![])
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        self.is_connected = false;
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.is_connected
    }

    fn connection_id(&self) -> String {
        self.id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        self.remote_addr.clone()
    }
}

fn create_test_device_context(device_id: i64) -> DeviceContext {
    let connection = MockConnection::new(
        format!("conn-{}", device_id),
        Some(format!("127.0.0.1:{}", 8000 + device_id % 1000)),
    );
    DeviceContext::new(device_id, connection)
}

async fn setup_server_with_devices(
    user_id: i64,
    device_ids: Vec<i64>,
) -> (MessageServer<InMemoryServerStorage>, Vec<i64>) {
    let storage = Arc::new(InMemoryServerStorage::new());
    let server = MessageServer::new(storage.clone(), ServerConfig::default());

    // Register devices and associate with user
    for &device_id in &device_ids {
        let context = create_test_device_context(device_id);
        server.online_registry().register_device(context);

        // Create a device record in storage for encryption
        let device_record = DeviceRecord {
            device_id,
            symmetric_key: vec![1u8; 32],
            device_info: Some("Test Device".to_string()),
            user_id: Some(user_id),
            created_at: 0,
            expires_at: 9999999999,
        };
        storage.store_device_record(device_record).await.unwrap();

        // Associate device with user
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .unwrap();

        // Upstream changed registration to start in `Pending`; only `Normal` connections accept
        // pushed updates. Promote the authenticated connection (migration S2: this file only compiles
        // with the `server` feature, which the workspace build now enables).
        server
            .online_registry()
            .mark_connection_role(
                &format!("conn-{}", device_id),
                mp_im_protocol::server::ConnectionRole::Normal,
            )
            .expect("promote test connection to Normal");
    }

    (server, device_ids)
}

// ============================================================================
// Property-Based Tests
// ============================================================================

/// Feature: message-client-server, Property 19: Targeted Update Delivery
/// Validates: Requirements 7.1
///
/// For online device, verify UpdateList is delivered to specific device.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    #[test]
    fn prop_targeted_update_delivery(
        user_id in 1i64..1_000_000i64,
        device_id in 1i64..1_000_000i64,
        message_text in "[a-zA-Z0-9 ]{1,100}",
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Setup server with one device
            let (server, _) = setup_server_with_devices(user_id, vec![device_id]).await;

            // Create test update
            let update = UpdateBuilder::new(1, 100, 1)
                .build_new_message(1001, user_id, 201, message_text)
                .expect("should build update");

            // Send update to specific device
            let result = server.send_update_to_device(user_id, device_id, update).await;

            // Should succeed for online device
            prop_assert!(
                result.is_ok(),
                "Should successfully send update to online device"
            );

            Ok(())
        })?;
    }
}

/// Feature: message-client-server, Property 20: Broadcast Reaches All User Devices
/// Validates: Requirements 7.2
///
/// For user with N devices, verify all N receive the UpdateList.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    #[test]
    fn prop_broadcast_reaches_all_devices(
        user_id in 1i64..1_000_000i64,
        device_count in 1usize..10usize,
        message_text in "[a-zA-Z0-9 ]{1,100}",
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Generate unique device IDs
            let device_ids: Vec<i64> = (0..device_count)
                .map(|i| user_id * 1000 + i as i64)
                .collect();

            // Setup server with multiple devices
            let (server, _) = setup_server_with_devices(user_id, device_ids.clone()).await;

            // Create test update
            let update = UpdateBuilder::new(1, 100, 1)
                .build_new_message(1001, user_id, 201, message_text)
                .expect("should build update");

            // Broadcast to all user's devices
            let result = server.broadcast_update_to_user(user_id, update).await;

            // Should succeed and reach all devices
            prop_assert!(result.is_ok(), "Broadcast should succeed");

            let devices_reached = result.unwrap();
            prop_assert_eq!(
                devices_reached,
                device_count,
                "Should reach all {} devices, but reached {}",
                device_count,
                devices_reached
            );

            Ok(())
        })?;
    }
}

/// Feature: message-client-server, Property 21: Offline Device Message Drop
/// Validates: Requirements 7.3
///
/// For offline device, verify message is not queued or persisted.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    #[test]
    fn prop_offline_device_message_drop(
        user_id in 1i64..1_000_000i64,
        offline_device_id in 1i64..1_000_000i64,
        message_text in "[a-zA-Z0-9 ]{1,100}",
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Setup server with no devices (all offline)
            let storage = Arc::new(InMemoryServerStorage::new());
            let server = MessageServer::new(storage, ServerConfig::default());

            // Create test update
            let update = UpdateBuilder::new(1, 100, 1)
                .build_new_message(1001, user_id, 201, message_text)
                .expect("should build update");

            // Try to send to offline device
            let result = server
                .send_update_to_device(user_id, offline_device_id, update)
                .await;

            // Should fail for offline device (message dropped, not queued)
            prop_assert!(
                result.is_err(),
                "Should fail to send to offline device (message dropped)"
            );

            // Verify error indicates device is offline
            match result {
                Err(mp_im_protocol::error::ProtocolError::InternalError(msg)) => {
                    prop_assert!(
                        msg.contains("offline") || msg.contains("not found"),
                        "Error should indicate device is offline: {}",
                        msg
                    );
                }
                _ => prop_assert!(false, "Expected InternalError for offline device"),
            }

            Ok(())
        })?;
    }
}

/// Feature: message-client-server, Property 22 (wire2): Update Encryption Round-Trip
/// Validates: Requirements 7.4
///
/// A UkUpdates PUSH sealed with a device's wire2 session (Noise XK transport, ChaCha20-Poly1305) decrypts back
/// to the same UkUpdates at the device, the record never contains the plaintext, and a flipped bit is rejected.
/// (Replaces the retired AES-IGE round trip with a per-device stored symmetric key.)
proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    #[test]
    fn prop_update_encryption_round_trip(
        user_id in 1i64..1_000_000i64,
        message_text in "[a-zA-Z0-9 ]{8,100}",
        pts in 1i64..1_000_000i64,
        device_key in prop::array::uniform32(1u8..255u8),
    ) {
        use mp_im_protocol::wire2::{uk, Fields};
        let update = UpdateBuilder::new(1, pts, 1)
            .build_new_message(1001, user_id, 201, message_text.clone())
            .expect("should build update");
        let (client, server, _) = support::session_pair(device_key);
        let frames = server.session.lock().seal_bytes(&uk::push_bytes(&update).unwrap()).unwrap();
        prop_assert_eq!(frames.len(), 1);
        prop_assert!(!frames[0].windows(message_text.len()).any(|w| w == message_text.as_bytes()), "plaintext must not appear in the record");
        let mut tampered = frames[0].clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        let (spare_client, spare_server, _) = support::session_pair(device_key);
        let spare = spare_server.session.lock().seal_bytes(&uk::push_bytes(&update).unwrap()).unwrap();
        let mut spare_tampered = spare[0].clone();
        let n = spare_tampered.len() - 1;
        spare_tampered[n] ^= 0x01;
        prop_assert!(spare_client.open(&spare_tampered).is_err(), "tampered record is rejected");
        let opened = client.open(&frames[0]).unwrap();
        prop_assert_eq!(opened.messages.len(), 1);
        let first_push = matches!(opened.messages[0].fields, Fields::Push { push_seq: 1, .. });
        prop_assert!(first_push);
        prop_assert_eq!(uk::decode_push(&opened.messages[0]).unwrap(), update);
        let _ = tampered;
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;

    #[tokio::test]
    async fn test_broadcast_with_mixed_online_offline_devices() {
        let user_id = 12345;
        let online_devices = vec![100, 200, 300];
        let offline_device = 999;

        // Setup server with online devices
        let (server, _) = setup_server_with_devices(user_id, online_devices.clone()).await;

        // Create test update
        let update = UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, user_id, 201, "Mixed test".to_string())
            .expect("should build update");

        // Broadcast should reach only online devices
        let result = server.broadcast_update_to_user(user_id, update).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), online_devices.len());

        // Try to send to offline device should fail
        let update2 = UpdateBuilder::new(2, 101, 1)
            .build_new_message(1002, user_id, 201, "Offline test".to_string())
            .expect("should build update");

        let result2 = server
            .send_update_to_device(user_id, offline_device, update2)
            .await;
        assert!(result2.is_err());
    }

    #[tokio::test]
    async fn test_broadcast_empty_update_list() {
        let user_id = 67890;
        let device_ids = vec![400, 500];

        // Setup server with devices
        let (server, _) = setup_server_with_devices(user_id, device_ids.clone()).await;

        // Broadcast empty update list
        // Empty updates are represented by kind=None in UkUpdates.
        let result = server
            .broadcast_update_to_user(user_id, mp_im_protocol::protocol::UkUpdates { kind: None })
            .await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), device_ids.len()); // Should still "reach" devices
    }

    #[tokio::test]
    async fn test_send_to_device_wrong_user() {
        let user1_id = 111;
        let user2_id = 222;
        let device_id = 333;

        // Setup device for user1
        let (server, _) = setup_server_with_devices(user1_id, vec![device_id]).await;

        // Try to send to device as user2 (should fail)
        let update = UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, user2_id, 201, "Wrong user".to_string())
            .expect("should build update");

        let result = server
            .send_update_to_device(user2_id, device_id, update)
            .await;
        assert!(result.is_err());

        // Error should indicate device doesn't belong to user
        match result {
            Err(mp_im_protocol::error::ProtocolError::InternalError(msg)) => {
                assert!(msg.contains("does not belong to user"));
            }
            _ => panic!("Expected InternalError for wrong user"),
        }
    }
}
