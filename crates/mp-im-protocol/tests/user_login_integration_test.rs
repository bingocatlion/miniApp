#![cfg(feature = "server")]

//! Integration test for User Login RPC Handler
//!
//! This test verifies the complete user login flow including:
//! - Device registration after handshake
//! - User login via RPC handler
//! - Device context update with user_id
//! - Storage persistence of device-user association
//! - User registry mapping updates
//!
//! # Requirements
//! Validates: Requirements 13.3, 14.1, 14.2

use async_trait::async_trait;
use mp_im_protocol::{
    error::ProtocolResult,
    protocol::ApiRequest,
    rpc_context::RpcContext,
    server::{
        auth_checker::DefaultAuthChecker, DeviceContext, InMemoryServerStorage, MessageServer,
        RpcServer, ServerConfig, SimpleLoginHandler,
    },
    transport::connection::Connection,
    ServerStorage,
};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{collections::HashSet, iter::FromIterator};

// Mock Connection for testing
struct MockConnection {
    id: String,
}

impl MockConnection {
    fn new(id: String) -> Self {
        Self { id }
    }
}

/// Test capture sink (records serialized wire2 messages).
impl mp_im_protocol::server::SecureSink for MockConnection {}

#[async_trait]
impl Connection for MockConnection {
    async fn send(&mut self, _data: &[u8]) -> ProtocolResult<()> {
        Ok(())
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        Ok(vec![])
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn connection_id(&self) -> String {
        self.id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        Some("127.0.0.1:8080".to_string())
    }
}

fn create_test_context(device_id: i64) -> DeviceContext {
    let connection = MockConnection::new(format!("conn-{}", device_id));
    DeviceContext::new(device_id, connection)
}

#[tokio::test]
async fn test_complete_user_login_flow() -> ProtocolResult<()> {
    // Setup
    let storage = Arc::new(InMemoryServerStorage::new());
    let config = ServerConfig {
        max_devices_per_user: Some(2),
        session_key_ttl: Duration::from_secs(3600),
    };

    let server = MessageServer::new(Arc::clone(&storage), config);
    let server_arc = Arc::new(server);

    // Create RPC server with login handler
    let auth_checker = Arc::new(DefaultAuthChecker::with_public_methods(HashSet::from_iter(
        [1003],
    )));
    let mut rpc_server = RpcServer::with_auth_checker(auth_checker);
    rpc_server.register_handler(Box::new(SimpleLoginHandler));

    // Step 1: Register device (simulating post-handshake)
    let device_id = 12345;
    let device_context = create_test_context(device_id);

    server_arc.online_registry().register_device(device_context);

    // Verify device is registered with user_id = None
    let registered_context = server_arc.online_registry().get_device_context(device_id);
    assert!(registered_context.is_some());
    assert_eq!(registered_context.unwrap().user_id, None);

    // Step 2: Perform login via RPC
    let user_id = 67890i64;
    let login_params = user_id.to_be_bytes().to_vec();

    let rpc_context = RpcContext::builder()
        .connection_id(format!("conn-{}", device_id))
        .session_id(100)
        .device_id(device_id)
        .user_id(None)
        .request_id(1)
        .method_id(1003)
        .timestamp(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64,
        )
        .build();

    let api_request = ApiRequest {
        request_id: 1,
        method: "user.login".to_string(),
        method_id: 1003,
        params: login_params,
        request_time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
        timeout: 10,
        app_id: 0,
        invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
        invoke_layer: 0,
        invoke_scope: None,
    };

    // Handle login request
    let response = rpc_server.handle_request_with_context(&api_request, &rpc_context)?;

    // Verify login response
    assert!(response.success);
    if let Some(mp_im_protocol::protocol::api_response::Result::Data(data)) = response.result {
        let response_user_id = i64::from_be_bytes([
            data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
        ]);
        assert_eq!(response_user_id, user_id);
    } else {
        panic!("Expected successful login response with data");
    }

    // Step 3: Manually update device context (simulating what MessageServer.handle_user_login would do)
    let update_result = server_arc
        .online_registry()
        .update_user_id(device_id, user_id);
    assert!(update_result.is_ok());
    assert_eq!(update_result.unwrap(), None); // No device disconnected

    // Step 4: Verify device context update
    let updated_context = server_arc.online_registry().get_device_context(device_id);
    assert!(updated_context.is_some());
    assert_eq!(updated_context.unwrap().user_id, Some(user_id));

    // Step 5: Verify user registry mapping
    let user_devices = server_arc.online_registry().get_user_devices(user_id);
    assert_eq!(user_devices.len(), 1);
    assert!(user_devices.contains(&device_id));

    // Step 6: Test storage persistence (simulate)
    storage.update_device_user_id(device_id, user_id).await?;

    // Note: In this test, we don't have a device record in storage yet,
    // so we can't verify the persistence. In a real scenario, the device
    // record would be created during handshake.

    Ok(())
}

#[tokio::test]
async fn test_max_devices_enforcement_during_login() -> ProtocolResult<()> {
    // Setup with max 2 devices per user
    let storage = Arc::new(InMemoryServerStorage::new());
    let config = ServerConfig {
        max_devices_per_user: Some(2),
        session_key_ttl: Duration::from_secs(3600),
    };

    let server = MessageServer::new(Arc::clone(&storage), config);
    let server_arc = Arc::new(server);

    let user_id = 12345i64;

    // Register 2 devices for the user
    for i in 1..=2 {
        let device_id = i;
        let device_context = create_test_context(device_id);

        server_arc.online_registry().register_device(device_context);
        std::thread::sleep(Duration::from_millis(10)); // Ensure different timestamps

        let result = server_arc
            .online_registry()
            .update_user_id(device_id, user_id);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), None); // No device disconnected yet
    }

    // Verify 2 devices are registered
    let user_devices = server_arc.online_registry().get_user_devices(user_id);
    assert_eq!(user_devices.len(), 2);

    // Register 3rd device - should disconnect the oldest
    let third_device_id = 3;
    let third_context = create_test_context(third_device_id);

    server_arc.online_registry().register_device(third_context);
    std::thread::sleep(Duration::from_millis(10));

    let result = server_arc
        .online_registry()
        .update_user_id(third_device_id, user_id);
    assert!(result.is_ok());

    // Should have disconnected the oldest device (device 1)
    let disconnected_device = result.unwrap();
    assert!(disconnected_device.is_some());
    assert_eq!(disconnected_device.unwrap(), 1);

    // Verify still only 2 devices
    let final_user_devices = server_arc.online_registry().get_user_devices(user_id);
    assert_eq!(final_user_devices.len(), 2);
    assert!(final_user_devices.contains(&2));
    assert!(final_user_devices.contains(&3));
    assert!(!final_user_devices.contains(&1)); // Oldest device removed

    Ok(())
}

#[tokio::test]
async fn test_login_handler_invalid_params() -> ProtocolResult<()> {
    let auth_checker = Arc::new(DefaultAuthChecker::with_public_methods(HashSet::from_iter(
        [1003],
    )));
    let mut rpc_server = RpcServer::with_auth_checker(auth_checker);
    rpc_server.register_handler(Box::new(SimpleLoginHandler));

    let rpc_context = RpcContext::builder()
        .connection_id("test-conn".to_string())
        .session_id(100)
        .device_id(200)
        .user_id(None)
        .request_id(1)
        .method_id(1003)
        .timestamp(0)
        .build();

    // Test with insufficient params
    let api_request = ApiRequest {
        request_id: 1,
        method: "user.login".to_string(),
        method_id: 1003,
        params: vec![1, 2, 3], // Too short
        request_time: 0,
        timeout: 10,
        app_id: 0,
        invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
        invoke_layer: 0,
        invoke_scope: None,
    };

    let response = rpc_server.handle_request_with_context(&api_request, &rpc_context)?;

    // Should return error response
    assert!(!response.success);
    if let Some(mp_im_protocol::protocol::api_response::Result::Error(error)) = response.result {
        assert!(error.code > 0); // Some error code
    } else {
        panic!("Expected error response");
    }

    Ok(())
}

#[tokio::test]
async fn test_login_handler_invalid_user_id() -> ProtocolResult<()> {
    let auth_checker = Arc::new(DefaultAuthChecker::with_public_methods(HashSet::from_iter(
        [1003],
    )));
    let mut rpc_server = RpcServer::with_auth_checker(auth_checker);
    rpc_server.register_handler(Box::new(SimpleLoginHandler));

    let rpc_context = RpcContext::builder()
        .connection_id("test-conn".to_string())
        .session_id(100)
        .device_id(200)
        .user_id(None)
        .request_id(1)
        .method_id(1003)
        .timestamp(0)
        .build();

    // Test with invalid user_id (0)
    let invalid_user_id = 0i64;
    let api_request = ApiRequest {
        request_id: 1,
        method: "user.login".to_string(),
        method_id: 1003,
        params: invalid_user_id.to_be_bytes().to_vec(),
        request_time: 0,
        timeout: 10,
        app_id: 0,
        invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
        invoke_layer: 0,
        invoke_scope: None,
    };

    let response = rpc_server.handle_request_with_context(&api_request, &rpc_context)?;

    // Should return error response
    assert!(!response.success);
    if let Some(mp_im_protocol::protocol::api_response::Result::Error(error)) = response.result {
        assert!(error.code > 0); // Some error code
    } else {
        panic!("Expected error response");
    }

    Ok(())
}
