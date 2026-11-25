#![cfg(feature = "server")]

//! Property Test for Task 25.1: Login Updates Device Context
//!
//! Feature: message-client-server, Property 34: Login Updates Device Context
//! Validates: Requirements 13.3, 14.1
//!
//! After login, verify DeviceContext has user_id

use mp_im_protocol::server::{DeviceContext, InMemoryServerStorage, MessageServer, ServerConfig};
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
    /// Feature: message-client-server, Property 34: Login Updates Device Context
    /// Validates: Requirements 13.3, 14.1
    ///
    /// For any device_id and user_id, after calling handle_user_login,
    /// the DeviceContext should have the user_id set.
    #[test]
    fn prop_login_updates_device_context(
        device_id in 1i64..1_000_000i64,
        user_id in 1i64..1_000_000i64,
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Setup: Create server and registry
            let storage = Arc::new(InMemoryServerStorage::new());
            let server = MessageServer::new(storage.clone(), ServerConfig::default());

            // Create a device context and register it

            let device_context = DeviceContext::new(device_id, MockConnection);

            // Register the device in the online registry
            server.online_registry().register_device(device_context);

            // Verify device is registered without user_id
            let context_before = server.get_device_context(device_id);
            prop_assert!(context_before.is_some());
            prop_assert_eq!(context_before.unwrap().user_id, None);

            // Action: Handle user login
            let result = server.handle_user_login(device_id, user_id).await;
            prop_assert!(result.is_ok());

            // Verification: Check that DeviceContext now has user_id
            let context_after = server.get_device_context(device_id);
            prop_assert!(context_after.is_some());
            let context = context_after.unwrap();
            prop_assert_eq!(context.user_id, Some(user_id));

            Ok::<(), proptest::test_runner::TestCaseError>(())
        }).unwrap();
    }
}
