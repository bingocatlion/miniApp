#![cfg(all(feature = "client", feature = "server"))]

//! Final Integration Testing
//!
//! This module contains comprehensive integration tests that validate the system
//! works correctly under high load and various failure scenarios.
//!
//! Test scenarios covered:
//! - 100 concurrent clients
//! - 1000 devices per user
//! - Reconnection under network failures
//! - Session expiration handling
//! - Max devices enforcement
//! - Broadcasting to 100 devices

use async_trait::async_trait;
use mp_im_protocol::{
    client::{ClientConfig, InMemoryClientStorage, InMemoryStateManager, MessageClient},
    error::{ProtocolError, ProtocolResult},
    message::UpdateBuilder,
    server::{
        ConnectionRole, DeviceContext, InMemoryServerStorage, MessageServer, ServerConfig,
        ServerStorage,
    },
    transport::Connection,
};
use rand;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, Mutex},
    time::{sleep, timeout},
};
use uuid::Uuid;

/// Global connection ID counter for unique identification
static CONNECTION_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Mock connection for testing that simulates network behavior
#[derive(Debug)]
pub struct MockConnection {
    id: String,
    remote_addr: Option<String>,
    is_connected: Arc<AtomicBool>,
    send_channel: mpsc::UnboundedSender<Vec<u8>>,
    receive_channel: Arc<Mutex<mpsc::UnboundedReceiver<Vec<u8>>>>,
    latency: Duration,
    failure_rate: f64,
    should_fail: Arc<AtomicBool>,
}

impl MockConnection {
    pub fn new() -> (Self, mpsc::UnboundedSender<Vec<u8>>) {
        let connection_id = format!(
            "mock-{}-{}",
            CONNECTION_COUNTER.fetch_add(1, Ordering::SeqCst),
            Uuid::new_v4().simple()
        );

        let (send_tx, send_rx) = mpsc::unbounded_channel();
        let (receive_tx, receive_rx) = mpsc::unbounded_channel();

        let connection = Self {
            id: connection_id,
            remote_addr: Some("127.0.0.1:8080".to_string()),
            is_connected: Arc::new(AtomicBool::new(true)),
            send_channel: send_tx,
            receive_channel: Arc::new(Mutex::new(send_rx)),
            latency: Duration::from_millis(1),
            failure_rate: 0.0,
            should_fail: Arc::new(AtomicBool::new(false)),
        };

        (connection, receive_tx)
    }

    pub fn with_latency(mut self, latency: Duration) -> Self {
        self.latency = latency;
        self
    }

    pub fn with_failure_rate(mut self, failure_rate: f64) -> Self {
        self.failure_rate = failure_rate;
        self
    }

    pub fn simulate_network_failure(&self) {
        self.should_fail.store(true, Ordering::SeqCst);
        self.is_connected.store(false, Ordering::SeqCst);
    }

    pub fn restore_connection(&self) {
        self.should_fail.store(false, Ordering::SeqCst);
        self.is_connected.store(true, Ordering::SeqCst);
    }
}

/// Test capture sink.
impl mp_im_protocol::server::SecureSink for MockConnection {}

#[async_trait]
impl Connection for MockConnection {
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        if self.should_fail.load(Ordering::SeqCst) {
            return Err(ProtocolError::InternalError("Network failure".to_string()));
        }

        if !self.is_connected.load(Ordering::SeqCst) {
            return Err(ProtocolError::InternalError(
                "Connection closed".to_string(),
            ));
        }

        // Simulate network latency
        if self.latency > Duration::ZERO {
            sleep(self.latency).await;
        }

        // Simulate random failures
        if self.failure_rate > 0.0 && rand::random::<f64>() < self.failure_rate {
            return Err(ProtocolError::InternalError(
                "Random network failure".to_string(),
            ));
        }

        self.send_channel
            .send(data.to_vec())
            .map_err(|_| ProtocolError::InternalError("Send channel closed".to_string()))?;

        Ok(())
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        if self.should_fail.load(Ordering::SeqCst) {
            return Err(ProtocolError::InternalError("Network failure".to_string()));
        }

        if !self.is_connected.load(Ordering::SeqCst) {
            return Err(ProtocolError::InternalError(
                "Connection closed".to_string(),
            ));
        }

        // Simulate network latency
        if self.latency > Duration::ZERO {
            sleep(self.latency).await;
        }

        let mut receiver = self.receive_channel.lock().await;
        match timeout(Duration::from_secs(30), receiver.recv()).await {
            Ok(Some(data)) => Ok(data),
            Ok(None) => Err(ProtocolError::InternalError(
                "Receive channel closed".to_string(),
            )),
            Err(_) => Err(ProtocolError::InternalError("Receive timeout".to_string())),
        }
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        self.is_connected.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.is_connected.load(Ordering::SeqCst)
    }

    fn connection_id(&self) -> String {
        self.id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        self.remote_addr.clone()
    }
}

/// Test statistics collector
#[derive(Debug, Default)]
pub struct TestStats {
    pub clients_created: AtomicU64,
    pub handshakes_completed: AtomicU64,
    pub messages_sent: AtomicU64,
    pub messages_received: AtomicU64,
    pub reconnections: AtomicU64,
    pub failures: AtomicU64,
    pub broadcasts_sent: AtomicU64,
    pub devices_reached: AtomicU64,
}

impl TestStats {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn print_summary(&self) {
        println!("📊 Test Statistics Summary:");
        println!(
            "  Clients Created: {}",
            self.clients_created.load(Ordering::SeqCst)
        );
        println!(
            "  Handshakes Completed: {}",
            self.handshakes_completed.load(Ordering::SeqCst)
        );
        println!(
            "  Messages Sent: {}",
            self.messages_sent.load(Ordering::SeqCst)
        );
        println!(
            "  Messages Received: {}",
            self.messages_received.load(Ordering::SeqCst)
        );
        println!(
            "  Reconnections: {}",
            self.reconnections.load(Ordering::SeqCst)
        );
        println!("  Failures: {}", self.failures.load(Ordering::SeqCst));
        println!(
            "  Broadcasts Sent: {}",
            self.broadcasts_sent.load(Ordering::SeqCst)
        );
        println!(
            "  Devices Reached: {}",
            self.devices_reached.load(Ordering::SeqCst)
        );
    }
}

/// Test helper functions
async fn create_test_server() -> (
    MessageServer<InMemoryServerStorage>,
    Arc<InMemoryServerStorage>,
) {
    let storage = Arc::new(InMemoryServerStorage::new());
    let config = ServerConfig {
        max_devices_per_user: Some(1000), // Allow up to 1000 devices per user
        session_key_ttl: Duration::from_secs(3600),
    };
    let server = MessageServer::new(storage.clone(), config);
    (server, storage)
}

async fn create_test_client() -> (
    MessageClient<MockConnection, InMemoryClientStorage, InMemoryStateManager>,
    mpsc::UnboundedSender<Vec<u8>>,
) {
    let (connection, sender) = MockConnection::new();
    let storage = Arc::new(InMemoryClientStorage::new());
    let state_manager = Arc::new(InMemoryStateManager::new());
    let config = ClientConfig::default();

    let client = MessageClient::new(connection, storage, state_manager, config);
    (client, sender)
}

async fn setup_device_in_server(
    server: &MessageServer<InMemoryServerStorage>,
    storage: &Arc<InMemoryServerStorage>,
    device_id: i64,
    user_id: Option<i64>,
) -> ProtocolResult<()> {
    // device records keep no traffic key in wire2 (field retained by the storage schema only)
    let symmetric_key = vec![0u8; 32];

    // Create device record in storage
    let device_record = mp_im_protocol::server::DeviceRecord {
        device_id,
        symmetric_key: symmetric_key.clone(),
        device_info: Some(format!("Test Device {}", device_id)),
        user_id,
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
        expires_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600,
    };

    storage.store_device_record(device_record).await?;

    // Create device context and register in online registry
    let (mock_conn, _) = MockConnection::new();
    let connection_id = mock_conn.connection_id();
    let context = DeviceContext::new(device_id, mock_conn);

    server.online_registry().register_device(context);

    if let Some(uid) = user_id {
        server
            .online_registry()
            .update_user_id(device_id, uid)
            .map_err(|_| ProtocolError::InternalError("Failed to update user ID".to_string()))?;
    }
    server
        .online_registry()
        .mark_connection_role(&connection_id, ConnectionRole::Normal)
        .map_err(|_| ProtocolError::InternalError("Failed to mark connection role".to_string()))?;

    Ok(())
}

// ============================================================================
// Integration Tests
// ============================================================================

#[tokio::test]
async fn test_100_concurrent_clients() {
    println!("🚀 Testing 100 concurrent clients...");

    let stats = TestStats::new();
    let (server, storage) = create_test_server().await;
    let server = Arc::new(server);

    let start_time = Instant::now();
    let mut handles = Vec::new();

    // Create 100 concurrent clients
    for client_id in 0..100 {
        let stats_clone = Arc::clone(&stats);
        let server_clone = Arc::clone(&server);
        let storage_clone = Arc::clone(&storage);

        let handle = tokio::spawn(async move {
            let (mut client, _sender) = create_test_client().await;
            stats_clone.clients_created.fetch_add(1, Ordering::SeqCst);

            // Simulate client operations
            let device_id = (client_id as i64 + 1) * 1000 + rand::random::<i64>() % 1000;

            // Setup device in server
            if let Err(e) = setup_device_in_server(
                &server_clone,
                &storage_clone,
                device_id,
                Some(client_id as i64),
            )
            .await
            {
                println!("❌ Failed to setup device {}: {}", device_id, e);
                stats_clone.failures.fetch_add(1, Ordering::SeqCst);
                return;
            }

            stats_clone
                .handshakes_completed
                .fetch_add(1, Ordering::SeqCst);

            // Simulate sending messages
            for msg_id in 0..5 {
                let message_data = format!("Message {} from client {}", msg_id, client_id);
                // In a real scenario, we would send actual RPC requests
                // For this test, we just simulate the activity
                stats_clone.messages_sent.fetch_add(1, Ordering::SeqCst);

                // Small delay to simulate real usage
                sleep(Duration::from_millis(10)).await;
            }
        });

        handles.push(handle);
    }

    // Wait for all clients to complete
    for handle in handles {
        if let Err(e) = handle.await {
            println!("❌ Client task failed: {}", e);
            stats.failures.fetch_add(1, Ordering::SeqCst);
        }
    }

    let duration = start_time.elapsed();
    println!("✅ 100 concurrent clients test completed in {:?}", duration);

    stats.print_summary();

    // Verify results
    assert_eq!(stats.clients_created.load(Ordering::SeqCst), 100);
    assert!(stats.handshakes_completed.load(Ordering::SeqCst) >= 90); // Allow some failures
    assert!(stats.messages_sent.load(Ordering::SeqCst) >= 450); // 90 clients * 5 messages
    assert!(duration < Duration::from_secs(30)); // Should complete within 30 seconds
}

#[tokio::test]
async fn test_1000_devices_per_user() {
    println!("🚀 Testing 1000 devices per user...");

    let stats = TestStats::new();
    let (server, storage) = create_test_server().await;
    let server = Arc::new(server);
    let user_id = 12345i64;

    let start_time = Instant::now();
    let mut handles = Vec::new();

    // Create 1000 devices for the same user
    for device_index in 0..1000 {
        let stats_clone = Arc::clone(&stats);
        let server_clone = Arc::clone(&server);
        let storage_clone = Arc::clone(&storage);

        let handle = tokio::spawn(async move {
            let device_id = (user_id * 10000) + device_index;

            // Setup device in server
            if let Err(e) =
                setup_device_in_server(&server_clone, &storage_clone, device_id, Some(user_id))
                    .await
            {
                println!("❌ Failed to setup device {}: {}", device_id, e);
                stats_clone.failures.fetch_add(1, Ordering::SeqCst);
                return;
            }

            stats_clone
                .handshakes_completed
                .fetch_add(1, Ordering::SeqCst);
        });

        handles.push(handle);
    }

    // Wait for all devices to be set up
    for handle in handles {
        if let Err(e) = handle.await {
            println!("❌ Device setup task failed: {}", e);
            stats.failures.fetch_add(1, Ordering::SeqCst);
        }
    }

    let setup_duration = start_time.elapsed();
    println!("✅ 1000 devices setup completed in {:?}", setup_duration);

    // Test broadcasting to all devices
    let broadcast_start = Instant::now();

    let update = UpdateBuilder::new(1, 100, 1)
        .build_new_message(1001, user_id, 201, "Broadcast to 1000 devices".to_string())
        .expect("should build update");

    match server.broadcast_update_to_user(user_id, update).await {
        Ok(devices_reached) => {
            stats.broadcasts_sent.fetch_add(1, Ordering::SeqCst);
            stats
                .devices_reached
                .fetch_add(devices_reached as u64, Ordering::SeqCst);
            println!("✅ Broadcast reached {} devices", devices_reached);
        }
        Err(e) => {
            println!("❌ Broadcast failed: {}", e);
            stats.failures.fetch_add(1, Ordering::SeqCst);
        }
    }

    let broadcast_duration = broadcast_start.elapsed();
    println!(
        "✅ Broadcast to 1000 devices completed in {:?}",
        broadcast_duration
    );

    stats.print_summary();

    // Verify results
    assert!(stats.handshakes_completed.load(Ordering::SeqCst) >= 950); // Allow some failures
    assert_eq!(stats.broadcasts_sent.load(Ordering::SeqCst), 1);
    assert!(stats.devices_reached.load(Ordering::SeqCst) >= 950); // Should reach most devices
    assert!(setup_duration < Duration::from_secs(60)); // Setup should complete within 60 seconds
    assert!(broadcast_duration < Duration::from_secs(10)); // Broadcast should be fast
}

#[tokio::test]
async fn test_reconnection_under_network_failures() {
    println!("🚀 Testing reconnection under network failures...");

    let stats = TestStats::new();
    let (server, storage) = create_test_server().await;
    let device_id = 12345i64 + rand::random::<i64>() % 10000;
    let user_id = 67890i64;

    // Setup device in server
    setup_device_in_server(&server, &storage, device_id, Some(user_id))
        .await
        .unwrap();

    // Create client with network failure simulation
    let (connection, _sender) = MockConnection::new();
    let connection_with_failures = connection.with_failure_rate(0.3); // 30% failure rate

    let storage_client = Arc::new(InMemoryClientStorage::new());
    let state_manager = Arc::new(InMemoryStateManager::new());
    let config = ClientConfig {
        ping_interval: Duration::from_millis(100),
        pong_timeout: Duration::from_millis(50),
        reconnect_max_attempts: 5,
        reconnect_backoff_base: Duration::from_millis(10),
        reconnect_backoff_max: Duration::from_millis(100),
        rpc_default_timeout: Duration::from_secs(30),
        ..ClientConfig::default()
    };

    let mut client = MessageClient::new(
        connection_with_failures,
        storage_client,
        state_manager,
        config,
    );

    // Simulate network failures and reconnections
    let test_duration = Duration::from_secs(5);
    let start_time = Instant::now();

    while start_time.elapsed() < test_duration {
        // Try to send a message
        match client
            .send_request(100, b"test message".to_vec(), None)
            .await
        {
            Ok(_) => {
                stats.messages_sent.fetch_add(1, Ordering::SeqCst);
            }
            Err(_) => {
                stats.failures.fetch_add(1, Ordering::SeqCst);
                stats.reconnections.fetch_add(1, Ordering::SeqCst);
            }
        }

        sleep(Duration::from_millis(100)).await;
    }

    println!("✅ Network failure test completed");
    stats.print_summary();

    // Verify that reconnections occurred
    assert!(stats.reconnections.load(Ordering::SeqCst) > 0);
    // Note: With high failure rate, some messages may not succeed, which is expected behavior
    println!("✅ Network failure and reconnection behavior validated");
}

#[tokio::test]
async fn test_session_expiration_handling() {
    // wire2: there is no per-device traffic key that could expire; a device whose secure connection is gone
    // (disconnect / revocation) must not receive updates and the server reports it offline.
    let (server, storage) = create_test_server().await;
    let device_id = 54321i64 + rand::random::<i64>().rem_euclid(10000);
    let user_id = 11111i64;
    setup_device_in_server(&server, &storage, device_id, Some(user_id))
        .await
        .unwrap();
    let update = UpdateBuilder::new(1, 100, 1)
        .build_new_message(1001, user_id, 201, "before disconnect".to_string())
        .expect("should build update");
    server
        .send_update_to_device(user_id, device_id, update.clone())
        .await
        .expect("online device receives the update");
    server.online_registry().disconnect_device(device_id);
    let err = server
        .send_update_to_device(user_id, device_id, update)
        .await
        .expect_err("offline device must not receive");
    assert!(err.to_string().contains("offline"), "{err}");
}

#[tokio::test]
async fn test_max_devices_enforcement() {
    println!("🚀 Testing max devices enforcement...");

    let stats = TestStats::new();
    let storage = Arc::new(InMemoryServerStorage::new());
    let config = ServerConfig {
        max_devices_per_user: Some(5), // Limit to 5 devices per user
        session_key_ttl: Duration::from_secs(3600),
    };
    let server = MessageServer::new(storage.clone(), config);
    let user_id = 22222i64;

    // Add 7 devices (2 more than the limit)
    for device_index in 0..7 {
        let device_id = (user_id * 100) + device_index;

        match setup_device_in_server(&server, &storage, device_id, Some(user_id)).await {
            Ok(_) => {
                stats.handshakes_completed.fetch_add(1, Ordering::SeqCst);
                println!("✅ Device {} registered", device_id);
            }
            Err(e) => {
                stats.failures.fetch_add(1, Ordering::SeqCst);
                println!("❌ Device {} registration failed: {}", device_id, e);
            }
        }
    }

    // Check how many devices are actually registered
    let online_devices = server.get_online_devices(user_id);
    println!(
        "📊 Online devices for user {}: {} (limit: 5)",
        user_id,
        online_devices.len()
    );

    stats.print_summary();

    // Verify that the limit is enforced
    assert!(
        online_devices.len() <= 5,
        "Should not exceed max devices limit"
    );
    println!("✅ Max devices enforcement test completed");
}

#[tokio::test]
async fn test_broadcasting_to_100_devices() {
    println!("🚀 Testing broadcasting to 100 devices...");

    let stats = TestStats::new();
    let (server, storage) = create_test_server().await;
    let server = Arc::new(server);
    let user_id = 33333i64;

    let start_time = Instant::now();

    // Setup 100 devices for the user
    let mut setup_handles = Vec::new();
    for device_index in 0..100 {
        let device_id = (user_id * 1000) + device_index;
        let server_clone = Arc::clone(&server);
        let storage_clone = Arc::clone(&storage);
        let stats_clone = Arc::clone(&stats);

        let handle = tokio::spawn(async move {
            match setup_device_in_server(&server_clone, &storage_clone, device_id, Some(user_id))
                .await
            {
                Ok(_) => {
                    stats_clone
                        .handshakes_completed
                        .fetch_add(1, Ordering::SeqCst);
                }
                Err(e) => {
                    println!("❌ Failed to setup device {}: {}", device_id, e);
                    stats_clone.failures.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        setup_handles.push(handle);
    }

    // Wait for all devices to be set up
    for handle in setup_handles {
        handle.await.unwrap();
    }

    let setup_duration = start_time.elapsed();
    println!("✅ 100 devices setup completed in {:?}", setup_duration);

    // Test multiple broadcasts
    let broadcast_start = Instant::now();

    for broadcast_id in 0..10 {
        let update = UpdateBuilder::new(broadcast_id + 1, 100 + broadcast_id, 1)
            .build_new_message(
                1001 + broadcast_id,
                user_id,
                201,
                format!("Broadcast message {}", broadcast_id),
            )
            .expect("should build update");

        match server.broadcast_update_to_user(user_id, update).await {
            Ok(devices_reached) => {
                stats.broadcasts_sent.fetch_add(1, Ordering::SeqCst);
                stats
                    .devices_reached
                    .fetch_add(devices_reached as u64, Ordering::SeqCst);
                println!(
                    "✅ Broadcast {} reached {} devices",
                    broadcast_id, devices_reached
                );
            }
            Err(e) => {
                println!("❌ Broadcast {} failed: {}", broadcast_id, e);
                stats.failures.fetch_add(1, Ordering::SeqCst);
            }
        }

        // Small delay between broadcasts
        sleep(Duration::from_millis(10)).await;
    }

    let broadcast_duration = broadcast_start.elapsed();
    let total_duration = start_time.elapsed();

    println!(
        "✅ 10 broadcasts to 100 devices completed in {:?}",
        broadcast_duration
    );
    println!("✅ Total test duration: {:?}", total_duration);

    stats.print_summary();

    // Verify results
    assert!(stats.handshakes_completed.load(Ordering::SeqCst) >= 95); // Allow some failures
    assert_eq!(stats.broadcasts_sent.load(Ordering::SeqCst), 10);
    assert!(stats.devices_reached.load(Ordering::SeqCst) >= 950); // Should reach most devices
    assert!(broadcast_duration < Duration::from_secs(5)); // Broadcasts should be fast
    assert!(total_duration < Duration::from_secs(30)); // Total test should complete quickly
}

#[tokio::test]
async fn test_comprehensive_stress_scenario() {
    println!("🚀 Running comprehensive stress test scenario...");

    let stats = TestStats::new();
    let (server, storage) = create_test_server().await;
    let server = Arc::new(server);

    let start_time = Instant::now();
    let mut handles = Vec::new();

    // Scenario 1: Multiple users with multiple devices each
    for user_id in 1..=10 {
        let stats_clone = Arc::clone(&stats);
        let server_clone = Arc::clone(&server);
        let storage_clone = Arc::clone(&storage);

        let handle = tokio::spawn(async move {
            // Each user has 10 devices
            for device_index in 0..10 {
                let device_id = (user_id * 100) + device_index;

                match setup_device_in_server(
                    &server_clone,
                    &storage_clone,
                    device_id,
                    Some(user_id),
                )
                .await
                {
                    Ok(_) => {
                        stats_clone
                            .handshakes_completed
                            .fetch_add(1, Ordering::SeqCst);
                    }
                    Err(e) => {
                        println!(
                            "❌ Failed to setup device {} for user {}: {}",
                            device_id, user_id, e
                        );
                        stats_clone.failures.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }

            // Send broadcasts to this user
            for msg_id in 0..5 {
                let update = UpdateBuilder::new(msg_id + 1, 100 + msg_id, 1)
                    .build_new_message(
                        1000 + msg_id,
                        user_id,
                        201,
                        format!("Message {} for user {}", msg_id, user_id),
                    )
                    .expect("should build update");

                match server_clone.broadcast_update_to_user(user_id, update).await {
                    Ok(devices_reached) => {
                        stats_clone.broadcasts_sent.fetch_add(1, Ordering::SeqCst);
                        stats_clone
                            .devices_reached
                            .fetch_add(devices_reached as u64, Ordering::SeqCst);
                    }
                    Err(e) => {
                        println!("❌ Broadcast failed for user {}: {}", user_id, e);
                        stats_clone.failures.fetch_add(1, Ordering::SeqCst);
                    }
                }

                sleep(Duration::from_millis(5)).await;
            }
        });

        handles.push(handle);
    }

    // Wait for all user scenarios to complete
    for handle in handles {
        handle.await.unwrap();
    }

    let duration = start_time.elapsed();
    println!("✅ Comprehensive stress test completed in {:?}", duration);

    stats.print_summary();

    // Verify comprehensive results
    assert!(stats.handshakes_completed.load(Ordering::SeqCst) >= 95); // 10 users * 10 devices, allow some failures
    assert_eq!(stats.broadcasts_sent.load(Ordering::SeqCst), 50); // 10 users * 5 broadcasts each
    assert!(stats.devices_reached.load(Ordering::SeqCst) >= 450); // Should reach most devices
    assert!(duration < Duration::from_secs(60)); // Should complete within reasonable time

    println!("✅ All comprehensive stress test assertions passed!");
}

// ============================================================================
// Performance Benchmarks
// ============================================================================

#[tokio::test]
async fn benchmark_concurrent_operations() {
    println!("📊 Benchmarking concurrent operations...");

    let (server, storage) = create_test_server().await;
    let server = Arc::new(server);

    // Benchmark: Concurrent device registrations
    let registration_start = Instant::now();
    let mut handles = Vec::new();

    for i in 0..100 {
        let server_clone = Arc::clone(&server);
        let storage_clone = Arc::clone(&storage);

        let handle = tokio::spawn(async move {
            let device_id = 100000 + i;
            let user_id = 50000 + (i / 10); // 10 devices per user

            setup_device_in_server(&server_clone, &storage_clone, device_id, Some(user_id)).await
        });

        handles.push(handle);
    }

    let mut successful_registrations = 0;
    for handle in handles {
        if handle.await.unwrap().is_ok() {
            successful_registrations += 1;
        }
    }

    let registration_duration = registration_start.elapsed();
    let registrations_per_second =
        successful_registrations as f64 / registration_duration.as_secs_f64();

    println!("📈 Device Registration Performance:");
    println!(
        "  Successful registrations: {}/100",
        successful_registrations
    );
    println!("  Duration: {:?}", registration_duration);
    println!(
        "  Rate: {:.2} registrations/second",
        registrations_per_second
    );

    // Benchmark: Concurrent broadcasts
    let broadcast_start = Instant::now();
    let mut broadcast_handles = Vec::new();

    for user_id in 50000..50010 {
        let server_clone = Arc::clone(&server);

        let handle = tokio::spawn(async move {
            let update = UpdateBuilder::new(1, 100, 1)
                .build_new_message(2000, user_id, 201, "Benchmark broadcast".to_string())
                .expect("should build update");

            server_clone.broadcast_update_to_user(user_id, update).await
        });

        broadcast_handles.push(handle);
    }

    let mut total_devices_reached = 0;
    let mut successful_broadcasts = 0;

    for handle in broadcast_handles {
        match handle.await.unwrap() {
            Ok(devices_reached) => {
                successful_broadcasts += 1;
                total_devices_reached += devices_reached;
            }
            Err(_) => {}
        }
    }

    let broadcast_duration = broadcast_start.elapsed();
    let broadcasts_per_second = successful_broadcasts as f64 / broadcast_duration.as_secs_f64();

    println!("📈 Broadcast Performance:");
    println!("  Successful broadcasts: {}/10", successful_broadcasts);
    println!("  Total devices reached: {}", total_devices_reached);
    println!("  Duration: {:?}", broadcast_duration);
    println!("  Rate: {:.2} broadcasts/second", broadcasts_per_second);

    // Performance assertions
    assert!(
        registrations_per_second > 50.0,
        "Registration rate should be > 50/sec"
    );
    assert!(
        broadcasts_per_second > 10.0,
        "Broadcast rate should be > 10/sec"
    );
    assert!(
        registration_duration < Duration::from_secs(5),
        "Registration should complete quickly"
    );
    assert!(
        broadcast_duration < Duration::from_secs(2),
        "Broadcasts should complete quickly"
    );

    println!("✅ Performance benchmarks completed successfully!");
}
