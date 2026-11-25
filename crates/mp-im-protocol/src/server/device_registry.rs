//! Device Registry Module
//!
//! This module provides the DeviceRegistry for managing online device contexts.
//! It maintains a bidirectional mapping for O(1) lookups by device_id.
//!
//! # Requirements
//! - 7.6: Maintain DeviceRegistry mapping device_id to DeviceContext for fast lookup
//! - 13.1: Maintain bidirectional mapping in OnlineDeviceRegistry
//! - 13.5: Support O(1) lookup by device_id

use crate::lock::RwLock;
use crate::time::Instant;
use crate::transport::connection::Connection;
pub use crate::wire2::channel::SecureSink;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Device Context containing all information about a connected device.
///
/// This structure holds the complete state for a device connection, including:
/// - Device identification (device_id)
/// - User association (user_id, set after login)
/// - Secure outbound sink (a wire2 [`SecureSink`]: messages are sealed with the connection's Noise session)
/// - Timing information (connected_at, last_activity)
///
/// # Example
/// ```
/// use mp_im_protocol::server::DeviceContext;
/// use mp_im_protocol::time::Instant;
///
/// // Note: In real usage, you would provide an actual Connection implementation
/// // This example shows the structure
/// ```
pub type SharedConnection = Arc<Mutex<Box<dyn Connection>>>;

#[derive(Clone)]
pub struct DeviceContext {
    /// Unique transport connection identifier
    pub connection_id: String,

    /// Unique device identifier
    pub device_id: i64,

    /// User identifier (None until user logs in)
    pub user_id: Option<i64>,

    /// App identifier for tenant isolation (None means legacy default app)
    pub app_id: Option<i64>,

    /// Outbound sink (Arc<Mutex<Box<dyn Connection>>>). Everything written is a serialized wire2 message that the
    /// sink seals before it reaches the bearer (see [`crate::wire2::SealingConnection`]).
    pub connection: SharedConnection,

    /// Timestamp when device connected
    pub connected_at: Instant,

    /// Timestamp of last activity
    pub last_activity: Instant,
}

impl DeviceContext {
    /// Creates a new DeviceContext.
    ///
    /// # Arguments
    /// * `device_id` - Unique device identifier
    /// * `connection` - Secure outbound sink (type-level guarantee that pushes are sealed)
    ///
    /// # Returns
    /// A new DeviceContext with user_id set to None and timestamps set to now.
    pub fn new<C>(device_id: i64, connection: C) -> Self
    where
        C: SecureSink + 'static,
    {
        let now = Instant::now();
        let connection_id = connection.connection_id();
        Self {
            connection_id,
            device_id,
            user_id: None,
            app_id: None,
            connection: Arc::new(Mutex::new(Box::new(connection))),
            connected_at: now,
            last_activity: now,
        }
    }

    /// Updates the last activity timestamp to now.
    pub fn update_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    /// Sets the user_id for this device (called after login).
    pub fn set_user_id(&mut self, user_id: i64) {
        self.user_id = Some(user_id);
    }

    /// Sets the app_id for this device context (called after app/session binding).
    pub fn set_app_id(&mut self, app_id: i64) {
        self.app_id = (app_id > 0).then_some(app_id);
    }

    /// Returns true if the device is authenticated (has a user_id).
    pub fn is_authenticated(&self) -> bool {
        self.user_id.is_some()
    }
}

/// Device Registry for managing online device contexts.
///
/// This registry maintains a mapping from device_id to DeviceContext,
/// providing O(1) lookup performance. It uses RwLock for concurrent access,
/// optimized for read-heavy workloads (many lookups, fewer modifications).
///
/// # Thread Safety
/// This structure is thread-safe and can be shared across multiple threads
/// using Arc<DeviceRegistry>.
///
/// # Example
/// ```
/// use mp_im_protocol::server::{DeviceRegistry, DeviceContext};
/// use std::sync::Arc;
///
/// let registry = DeviceRegistry::new();
///
/// // Note: In real usage, you would provide an actual Connection implementation
/// // This example shows the API
/// ```
pub struct DeviceRegistry {
    /// Mapping from device_id to DeviceContext
    devices: RwLock<HashMap<i64, DeviceContext>>,
}

impl DeviceRegistry {
    /// Creates a new empty DeviceRegistry.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::DeviceRegistry;
    ///
    /// let registry = DeviceRegistry::new();
    /// ```
    pub fn new() -> Self {
        Self {
            devices: RwLock::new(HashMap::new()),
        }
    }

    /// Registers a device in the registry.
    ///
    /// If a device with the same device_id already exists, it will be replaced.
    ///
    /// # Arguments
    /// * `context` - The DeviceContext to register
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{DeviceRegistry, DeviceContext};
    /// use std::sync::Arc;
    ///
    /// let registry = DeviceRegistry::new();
    ///
    /// // Note: In real usage, you would provide an actual Connection implementation
    /// ```
    pub fn register_device(&self, context: DeviceContext) {
        let device_id = context.device_id;
        self.devices.write().insert(device_id, context);
    }

    /// Removes a device from the registry.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier to remove
    ///
    /// # Returns
    /// The removed DeviceContext if it existed, None otherwise.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::DeviceRegistry;
    ///
    /// let registry = DeviceRegistry::new();
    /// let removed = registry.remove_device(12345);
    /// assert!(removed.is_none()); // Device wasn't registered
    /// ```
    pub fn remove_device(&self, device_id: i64) -> Option<DeviceContext> {
        self.devices.write().remove(&device_id)
    }

    /// Gets a device context by device_id.
    ///
    /// Returns a clone of the DeviceContext if found. This is an O(1) operation.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier to look up
    ///
    /// # Returns
    /// Some(DeviceContext) if the device is registered, None otherwise.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::DeviceRegistry;
    ///
    /// let registry = DeviceRegistry::new();
    /// let context = registry.get_device_context(12345);
    /// assert!(context.is_none()); // Device not found
    /// ```
    pub fn get_device_context(&self, device_id: i64) -> Option<DeviceContext> {
        self.devices.read().get(&device_id).cloned()
    }

    /// Updates the user_id for a device.
    ///
    /// This is typically called after a user successfully logs in.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    /// * `user_id` - The user identifier to associate with the device
    ///
    /// # Returns
    /// true if the device was found and updated, false otherwise.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::DeviceRegistry;
    ///
    /// let registry = DeviceRegistry::new();
    /// let updated = registry.update_user_id(12345, 67890);
    /// assert!(!updated); // Device not found
    /// ```
    pub fn update_user_id(&self, device_id: i64, user_id: i64) -> bool {
        let mut devices = self.devices.write();
        if let Some(context) = devices.get_mut(&device_id) {
            context.set_user_id(user_id);
            true
        } else {
            false
        }
    }

    /// Updates the app_id for a device.
    ///
    /// This is typically called after app/session binding and before subsequent RPC routing.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    /// * `app_id` - The app identifier to associate with the device
    ///
    /// # Returns
    /// true if the device was found and updated, false otherwise.
    pub fn update_app_id(&self, device_id: i64, app_id: i64) -> bool {
        let mut devices = self.devices.write();
        if let Some(context) = devices.get_mut(&device_id) {
            context.set_app_id(app_id);
            true
        } else {
            false
        }
    }

    /// Updates the last activity timestamp for a device.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    ///
    /// # Returns
    /// true if the device was found and updated, false otherwise.
    pub fn update_activity(&self, device_id: i64) -> bool {
        let mut devices = self.devices.write();
        if let Some(context) = devices.get_mut(&device_id) {
            context.update_activity();
            true
        } else {
            false
        }
    }

    /// Returns the number of registered devices.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::DeviceRegistry;
    ///
    /// let registry = DeviceRegistry::new();
    /// assert_eq!(registry.device_count(), 0);
    /// ```
    pub fn device_count(&self) -> usize {
        self.devices.read().len()
    }

    /// Returns all device IDs currently registered.
    ///
    /// # Returns
    /// A vector of all device_ids in the registry.
    pub fn all_device_ids(&self) -> Vec<i64> {
        self.devices.read().keys().copied().collect()
    }

    /// Returns all registered device contexts.
    ///
    /// # Returns
    /// A cloned vector of all DeviceContext values currently in the registry.
    pub fn all_device_contexts(&self) -> Vec<DeviceContext> {
        self.devices.read().values().cloned().collect()
    }

    /// Checks if a device is registered.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier to check
    ///
    /// # Returns
    /// true if the device is registered, false otherwise.
    pub fn contains_device(&self, device_id: i64) -> bool {
        self.devices.read().contains_key(&device_id)
    }
}

impl Default for DeviceRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ProtocolResult;
    use crate::transport::connection::Connection;
    use async_trait::async_trait;

    // Mock Connection for testing
    struct MockConnection {
        id: String,
    }

    impl MockConnection {
        fn new(id: String) -> Self {
            Self { id }
        }
    }

    /// Test capture sink: observes serialized wire2 messages.
    impl crate::wire2::channel::SecureSink for MockConnection {}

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

    #[test]
    fn test_device_context_creation() {
        let context = create_test_context(12345);

        assert_eq!(context.device_id, 12345);
        assert_eq!(context.user_id, None);
        assert_eq!(context.app_id, None);
        assert!(!context.is_authenticated());
    }

    #[test]
    fn test_device_context_set_user_id() {
        let mut context = create_test_context(12345);

        context.set_user_id(67890);

        assert_eq!(context.user_id, Some(67890));
        assert!(context.is_authenticated());
    }

    #[test]
    fn test_device_context_set_app_id() {
        let mut context = create_test_context(12345);

        context.set_app_id(5001);

        assert_eq!(context.app_id, Some(5001));
    }

    #[test]
    fn test_device_context_update_activity() {
        let mut context = create_test_context(12345);
        let initial_activity = context.last_activity;

        std::thread::sleep(crate::time::Duration::from_millis(10));
        context.update_activity();

        assert!(context.last_activity > initial_activity);
    }

    #[test]
    fn test_device_registry_new() {
        let registry = DeviceRegistry::new();
        assert_eq!(registry.device_count(), 0);
    }

    #[test]
    fn test_device_registry_register_device() {
        let registry = DeviceRegistry::new();
        let context = create_test_context(12345);

        registry.register_device(context);

        assert_eq!(registry.device_count(), 1);
        assert!(registry.contains_device(12345));
    }

    #[test]
    fn test_device_registry_get_device_context() {
        let registry = DeviceRegistry::new();
        let context = create_test_context(12345);

        registry.register_device(context);

        let retrieved = registry.get_device_context(12345);
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().device_id, 12345);
    }

    #[test]
    fn test_device_registry_get_nonexistent_device() {
        let registry = DeviceRegistry::new();

        let retrieved = registry.get_device_context(99999);
        assert!(retrieved.is_none());
    }

    #[test]
    fn test_device_registry_remove_device() {
        let registry = DeviceRegistry::new();
        let context = create_test_context(12345);

        registry.register_device(context);
        assert_eq!(registry.device_count(), 1);

        let removed = registry.remove_device(12345);
        assert!(removed.is_some());
        assert_eq!(removed.unwrap().device_id, 12345);
        assert_eq!(registry.device_count(), 0);
    }

    #[test]
    fn test_device_registry_remove_nonexistent_device() {
        let registry = DeviceRegistry::new();

        let removed = registry.remove_device(99999);
        assert!(removed.is_none());
    }

    #[test]
    fn test_device_registry_update_user_id() {
        let registry = DeviceRegistry::new();
        let context = create_test_context(12345);

        registry.register_device(context);

        let updated = registry.update_user_id(12345, 67890);
        assert!(updated);

        let retrieved = registry.get_device_context(12345).unwrap();
        assert_eq!(retrieved.user_id, Some(67890));
        assert!(retrieved.is_authenticated());
    }

    #[test]
    fn test_device_registry_update_user_id_nonexistent() {
        let registry = DeviceRegistry::new();

        let updated = registry.update_user_id(99999, 67890);
        assert!(!updated);
    }

    #[test]
    fn test_device_registry_update_app_id() {
        let registry = DeviceRegistry::new();
        let context = create_test_context(12345);

        registry.register_device(context);

        let updated = registry.update_app_id(12345, 5001);
        assert!(updated);

        let retrieved = registry.get_device_context(12345).unwrap();
        assert_eq!(retrieved.app_id, Some(5001));
    }

    #[test]
    fn test_device_registry_update_app_id_nonexistent() {
        let registry = DeviceRegistry::new();

        let updated = registry.update_app_id(99999, 5001);
        assert!(!updated);
    }

    #[test]
    fn test_device_registry_update_activity() {
        let registry = DeviceRegistry::new();
        let context = create_test_context(12345);
        let initial_activity = context.last_activity;

        registry.register_device(context);

        std::thread::sleep(crate::time::Duration::from_millis(10));
        let updated = registry.update_activity(12345);
        assert!(updated);

        let retrieved = registry.get_device_context(12345).unwrap();
        assert!(retrieved.last_activity > initial_activity);
    }

    #[test]
    fn test_device_registry_multiple_devices() {
        let registry = DeviceRegistry::new();

        for i in 1..=5 {
            let context = create_test_context(i);
            registry.register_device(context);
        }

        assert_eq!(registry.device_count(), 5);

        for i in 1..=5 {
            assert!(registry.contains_device(i));
        }
    }

    #[test]
    fn test_device_registry_replace_device() {
        let registry = DeviceRegistry::new();
        let context1 = create_test_context(12345);

        registry.register_device(context1);
        assert_eq!(registry.device_count(), 1);

        // Register another device with same ID
        let context2 = create_test_context(12345);
        registry.register_device(context2);

        // Should still have only 1 device (replaced)
        assert_eq!(registry.device_count(), 1);
    }

    #[test]
    fn test_device_registry_all_device_ids() {
        let registry = DeviceRegistry::new();

        let device_ids = vec![100, 200, 300, 400, 500];
        for &id in &device_ids {
            let context = create_test_context(id);
            registry.register_device(context);
        }

        let mut retrieved_ids = registry.all_device_ids();
        retrieved_ids.sort();

        assert_eq!(retrieved_ids, device_ids);
    }

    #[test]
    fn test_device_registry_contains_device() {
        let registry = DeviceRegistry::new();

        assert!(!registry.contains_device(12345));

        let context = create_test_context(12345);
        registry.register_device(context);

        assert!(registry.contains_device(12345));
        assert!(!registry.contains_device(67890));
    }

    #[test]
    fn test_device_registry_default() {
        let registry = DeviceRegistry::default();
        assert_eq!(registry.device_count(), 0);
    }

    // ============================================================================
    // Property-Based Tests
    // ============================================================================

    use proptest::prelude::*;

    /// Feature: message-client-server, Property 24: Device Context Lookup
    /// Validates: Requirements 7.6, 13.5
    ///
    /// For any registered device, verify context is retrievable by device_id.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_device_context_lookup(device_id in 1i64..1_000_000i64) {
            let registry = DeviceRegistry::new();
            let context = create_test_context(device_id);

            // Register the device
            registry.register_device(context.clone());

            // Verify it's retrievable
            let retrieved = registry.get_device_context(device_id);
            prop_assert!(retrieved.is_some(), "Device should be retrievable after registration");

            let retrieved_context = retrieved.unwrap();
            prop_assert_eq!(retrieved_context.device_id, device_id, "Retrieved device_id should match");
            prop_assert_eq!(retrieved_context.user_id, context.user_id, "Retrieved user_id should match");
        }
    }

    /// Feature: message-client-server, Property 32: Registry Bidirectional Consistency
    /// Validates: Requirements 13.1
    ///
    /// For any device, verify forward and reverse lookups are consistent.
    ///
    /// Note: This property tests the DeviceRegistry's internal consistency.
    /// The current implementation only has forward lookup (device_id -> DeviceContext).
    /// The full bidirectional mapping (user_id -> device_ids) will be implemented
    /// in the UserRegistry (task 10) and OnlineDeviceRegistry (task 11).
    ///
    /// For now, we verify that:
    /// 1. If a device is registered, it can be looked up by device_id
    /// 2. If a device is removed, it cannot be looked up
    /// 3. The device count is consistent with registrations/removals
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_registry_bidirectional_consistency(
            device_ids in prop::collection::vec(1i64..1_000_000i64, 1..20)
        ) {
            let registry = DeviceRegistry::new();
            let mut registered_devices = std::collections::HashSet::new();

            // Register all devices
            for &device_id in &device_ids {
                let context = create_test_context(device_id);
                registry.register_device(context);
                registered_devices.insert(device_id);
            }

            // Verify forward lookup consistency: all registered devices should be retrievable
            for &device_id in &registered_devices {
                let retrieved = registry.get_device_context(device_id);
                prop_assert!(
                    retrieved.is_some(),
                    "Forward lookup: device {} should be retrievable",
                    device_id
                );
                prop_assert_eq!(
                    retrieved.unwrap().device_id,
                    device_id,
                    "Forward lookup: retrieved device_id should match"
                );
            }

            // Verify device count consistency
            prop_assert_eq!(
                registry.device_count(),
                registered_devices.len(),
                "Device count should match number of unique registered devices"
            );

            // Verify all_device_ids consistency
            let all_ids = registry.all_device_ids();
            prop_assert_eq!(
                all_ids.len(),
                registered_devices.len(),
                "all_device_ids length should match registered device count"
            );

            for id in all_ids {
                prop_assert!(
                    registered_devices.contains(&id),
                    "all_device_ids should only contain registered devices"
                );
            }

            // Remove half the devices and verify consistency
            let devices_to_remove: Vec<_> = registered_devices.iter().take(registered_devices.len() / 2).copied().collect();
            for &device_id in &devices_to_remove {
                let removed = registry.remove_device(device_id);
                prop_assert!(removed.is_some(), "Removing registered device should return Some");
                registered_devices.remove(&device_id);
            }

            // Verify removed devices are not retrievable
            for &device_id in &devices_to_remove {
                let retrieved = registry.get_device_context(device_id);
                prop_assert!(
                    retrieved.is_none(),
                    "Removed device {} should not be retrievable",
                    device_id
                );
            }

            // Verify remaining devices are still retrievable
            for &device_id in &registered_devices {
                let retrieved = registry.get_device_context(device_id);
                prop_assert!(
                    retrieved.is_some(),
                    "Remaining device {} should still be retrievable",
                    device_id
                );
            }

            // Verify final device count
            prop_assert_eq!(
                registry.device_count(),
                registered_devices.len(),
                "Final device count should match remaining devices"
            );
        }
    }
}
