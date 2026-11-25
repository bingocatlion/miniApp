#![cfg(feature = "server")]

//! Property Test for Task 25.2: User Association Persistence Round-Trip
//!
//! Feature: message-client-server, Property 35: User Association Persistence Round-Trip
//! Validates: Requirements 13.3, 14.2
//!
//! After login, verify user_id is retrievable from storage

use mp_im_protocol::server::{
    DeviceContext, DeviceRecord, InMemoryServerStorage, MessageServer, ServerConfig, ServerStorage,
};
use mp_im_protocol::transport::Connection;
use proptest::prelude::*;
use std::sync::Arc;

// Mock connection for testing
struct MockConnection;

/// Test capture sink (records serialized wire2 messages).
impl mp_im_protocol::server::SecureSink for MockConnection {}

#[async_trait::async_trait]
impl Connection for MockConnection {
    async fn send(&mut self, _data: &[u8]) -> mp_im_protocol::error::ProtocolResult<()> {
        Ok(())
    }

    async fn receive(&mut self) -> mp_im_protocol::error::ProtocolResult<Vec<u8>> {
        Ok(vec![])
    }

    async fn close(&mut self) -> mp_im_protocol::error::ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn connection_id(&self) -> String {
        "mock-connection".to_string()
    }

    fn remote_addr(&self) -> Option<String> {
        Some("127.0.0.1:8080".to_string())
    }
}

proptest! {
    /// Feature: message-client-server, Property 35: User Association Persistence Round-Trip
    /// Validates: Requirements 13.3, 14.2
    ///
    /// For any device_id and user_id, after calling handle_user_login,
    /// the user_id should be retrievable from storage.
    #[test]
    fn prop_user_association_persistence_round_trip(
        device_id in 1i64..1_000_000i64,
        user_id in 1i64..1_000_000i64,
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Setup: Create server and storage
            let storage = Arc::new(InMemoryServerStorage::new());
            let server = MessageServer::new(storage.clone(), ServerConfig::default());

            // First, store a device record (simulating handshake completion)
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;

            let device_record = DeviceRecord {
                device_id,
                symmetric_key: vec![1u8; 32],
                device_info: Some("Test Device".to_string()),
                user_id: None, // Initially no user_id
                created_at: now,
                expires_at: now + 3600,
            };

            storage.store_device_record(device_record).await.unwrap();

            // Verify device record exists without user_id
            let record_before = storage.get_device_record(device_id).await.unwrap();
            prop_assert!(record_before.is_some());
            prop_assert_eq!(record_before.unwrap().user_id, None);

            // Register the device in the online registry

            let device_context = DeviceContext::new(device_id, MockConnection);

            server.online_registry().register_device(device_context);

            // Action: Handle user login
            let result = server.handle_user_login(device_id, user_id).await;
            prop_assert!(result.is_ok());

            // Verification: Check that user_id is persisted to storage
            let record_after = storage.get_device_record(device_id).await.unwrap();
            prop_assert!(record_after.is_some());
            let record = record_after.unwrap();
            prop_assert_eq!(record.user_id, Some(user_id));

            Ok::<(), proptest::test_runner::TestCaseError>(())
        }).unwrap();
    }
}
