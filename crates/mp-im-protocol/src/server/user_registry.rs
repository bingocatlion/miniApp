//! User Registry Module
//!
//! This module provides the UserRegistry for managing user-to-device mappings.
//! It maintains a mapping from user_id to a set of device_ids for O(1) lookups.
//!
//! # Requirements
//! - 7.5: Maintain UserRegistry mapping user_id to device_ids
//! - 13.1: Maintain bidirectional mapping in OnlineDeviceRegistry
//! - 13.4: Support O(1) lookup by user_id

use crate::lock::RwLock;
use std::collections::{HashMap, HashSet};

/// User Registry for managing user-to-device mappings.
///
/// This registry maintains a mapping from user_id to a set of device_ids,
/// providing O(1) lookup performance. It uses RwLock for concurrent access,
/// optimized for read-heavy workloads (many lookups, fewer modifications).
///
/// # Thread Safety
/// This structure is thread-safe and can be shared across multiple threads
/// using Arc<UserRegistry>.
///
/// # Example
/// ```
/// use im_protocol::server::UserRegistry;
///
/// let registry = UserRegistry::new();
/// registry.add_user_device(12345, 100);
/// registry.add_user_device(12345, 200);
///
/// let devices = registry.get_user_devices(12345);
/// assert_eq!(devices.map(|d| d.len()), Some(2));
/// ```
pub struct UserRegistry {
    /// Mapping from user_id to set of device_ids
    users: RwLock<HashMap<i64, HashSet<i64>>>,
}

impl UserRegistry {
    /// Creates a new empty UserRegistry.
    ///
    /// # Example
    /// ```
    /// use im_protocol::server::UserRegistry;
    ///
    /// let registry = UserRegistry::new();
    /// ```
    pub fn new() -> Self {
        Self {
            users: RwLock::new(HashMap::new()),
        }
    }

    /// Adds a device to a user's device set.
    ///
    /// If the user doesn't exist in the registry, a new entry is created.
    /// If the device is already associated with the user, this is a no-op.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    /// * `device_id` - The device identifier to add
    ///
    /// # Example
    /// ```
    /// use im_protocol::server::UserRegistry;
    ///
    /// let registry = UserRegistry::new();
    /// registry.add_user_device(12345, 100);
    /// registry.add_user_device(12345, 200);
    /// ```
    pub fn add_user_device(&self, user_id: i64, device_id: i64) {
        let mut users = self.users.write();
        users
            .entry(user_id)
            .or_insert_with(HashSet::new)
            .insert(device_id);
    }

    /// Removes a device from a user's device set.
    ///
    /// If the user has no more devices after removal, the user entry is removed
    /// from the registry.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    /// * `device_id` - The device identifier to remove
    ///
    /// # Returns
    /// true if the device was found and removed, false otherwise.
    ///
    /// # Example
    /// ```
    /// use im_protocol::server::UserRegistry;
    ///
    /// let registry = UserRegistry::new();
    /// registry.add_user_device(12345, 100);
    ///
    /// let removed = registry.remove_user_device(12345, 100);
    /// assert!(removed);
    ///
    /// let removed_again = registry.remove_user_device(12345, 100);
    /// assert!(!removed_again);
    /// ```
    pub fn remove_user_device(&self, user_id: i64, device_id: i64) -> bool {
        let mut users = self.users.write();

        if let Some(devices) = users.get_mut(&user_id) {
            let removed = devices.remove(&device_id);

            // Clean up empty user entries
            if devices.is_empty() {
                users.remove(&user_id);
            }

            removed
        } else {
            false
        }
    }

    /// Gets all device IDs for a user.
    ///
    /// Returns a cloned HashSet of device_ids if the user exists.
    /// This is an O(1) operation for lookup, plus O(n) for cloning the set.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier to look up
    ///
    /// # Returns
    /// Some(HashSet<i64>) if the user has devices, None otherwise.
    ///
    /// # Example
    /// ```
    /// use im_protocol::server::UserRegistry;
    ///
    /// let registry = UserRegistry::new();
    /// registry.add_user_device(12345, 100);
    /// registry.add_user_device(12345, 200);
    ///
    /// let devices = registry.get_user_devices(12345);
    /// assert!(devices.is_some());
    /// assert_eq!(devices.unwrap().len(), 2);
    /// ```
    pub fn get_user_devices(&self, user_id: i64) -> Option<HashSet<i64>> {
        self.users.read().get(&user_id).cloned()
    }

    /// Returns the number of users in the registry.
    ///
    /// # Example
    /// ```
    /// use im_protocol::server::UserRegistry;
    ///
    /// let registry = UserRegistry::new();
    /// assert_eq!(registry.user_count(), 0);
    ///
    /// registry.add_user_device(12345, 100);
    /// assert_eq!(registry.user_count(), 1);
    /// ```
    pub fn user_count(&self) -> usize {
        self.users.read().len()
    }

    /// Returns all user IDs currently in the registry.
    ///
    /// # Returns
    /// A vector of all user_ids in the registry.
    pub fn all_user_ids(&self) -> Vec<i64> {
        self.users.read().keys().copied().collect()
    }

    /// Checks if a user has any devices registered.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier to check
    ///
    /// # Returns
    /// true if the user has at least one device, false otherwise.
    pub fn contains_user(&self, user_id: i64) -> bool {
        self.users.read().contains_key(&user_id)
    }

    /// Gets the number of devices for a specific user.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    ///
    /// # Returns
    /// The number of devices for the user, or 0 if the user doesn't exist.
    pub fn device_count_for_user(&self, user_id: i64) -> usize {
        self.users
            .read()
            .get(&user_id)
            .map(|devices| devices.len())
            .unwrap_or(0)
    }

    /// Removes all devices for a user.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    ///
    /// # Returns
    /// The set of device_ids that were removed, or None if the user didn't exist.
    pub fn remove_user(&self, user_id: i64) -> Option<HashSet<i64>> {
        self.users.write().remove(&user_id)
    }
}

impl Default for UserRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_registry_new() {
        let registry = UserRegistry::new();
        assert_eq!(registry.user_count(), 0);
    }

    #[test]
    fn test_user_registry_add_user_device() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);

        assert_eq!(registry.user_count(), 1);
        assert!(registry.contains_user(12345));
        assert_eq!(registry.device_count_for_user(12345), 1);
    }

    #[test]
    fn test_user_registry_add_multiple_devices() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);
        registry.add_user_device(12345, 200);
        registry.add_user_device(12345, 300);

        assert_eq!(registry.user_count(), 1);
        assert_eq!(registry.device_count_for_user(12345), 3);
    }

    #[test]
    fn test_user_registry_add_duplicate_device() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);
        registry.add_user_device(12345, 100); // Duplicate

        assert_eq!(registry.device_count_for_user(12345), 1);
    }

    #[test]
    fn test_user_registry_get_user_devices() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);
        registry.add_user_device(12345, 200);

        let devices = registry.get_user_devices(12345);
        assert!(devices.is_some());

        let device_set = devices.unwrap();
        assert_eq!(device_set.len(), 2);
        assert!(device_set.contains(&100));
        assert!(device_set.contains(&200));
    }

    #[test]
    fn test_user_registry_get_nonexistent_user() {
        let registry = UserRegistry::new();

        let devices = registry.get_user_devices(99999);
        assert!(devices.is_none());
    }

    #[test]
    fn test_user_registry_remove_user_device() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);
        registry.add_user_device(12345, 200);

        let removed = registry.remove_user_device(12345, 100);
        assert!(removed);
        assert_eq!(registry.device_count_for_user(12345), 1);

        let devices = registry.get_user_devices(12345).unwrap();
        assert!(!devices.contains(&100));
        assert!(devices.contains(&200));
    }

    #[test]
    fn test_user_registry_remove_nonexistent_device() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);

        let removed = registry.remove_user_device(12345, 999);
        assert!(!removed);
    }

    #[test]
    fn test_user_registry_remove_last_device_removes_user() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);
        assert_eq!(registry.user_count(), 1);

        registry.remove_user_device(12345, 100);

        assert_eq!(registry.user_count(), 0);
        assert!(!registry.contains_user(12345));
    }

    #[test]
    fn test_user_registry_multiple_users() {
        let registry = UserRegistry::new();

        registry.add_user_device(100, 1);
        registry.add_user_device(100, 2);
        registry.add_user_device(200, 3);
        registry.add_user_device(200, 4);
        registry.add_user_device(300, 5);

        assert_eq!(registry.user_count(), 3);
        assert_eq!(registry.device_count_for_user(100), 2);
        assert_eq!(registry.device_count_for_user(200), 2);
        assert_eq!(registry.device_count_for_user(300), 1);
    }

    #[test]
    fn test_user_registry_all_user_ids() {
        let registry = UserRegistry::new();

        let user_ids = vec![100, 200, 300];
        for &user_id in &user_ids {
            registry.add_user_device(user_id, user_id * 10);
        }

        let mut retrieved_ids = registry.all_user_ids();
        retrieved_ids.sort();

        assert_eq!(retrieved_ids, user_ids);
    }

    #[test]
    fn test_user_registry_contains_user() {
        let registry = UserRegistry::new();

        assert!(!registry.contains_user(12345));

        registry.add_user_device(12345, 100);

        assert!(registry.contains_user(12345));
        assert!(!registry.contains_user(67890));
    }

    #[test]
    fn test_user_registry_device_count_for_user() {
        let registry = UserRegistry::new();

        assert_eq!(registry.device_count_for_user(12345), 0);

        registry.add_user_device(12345, 100);
        assert_eq!(registry.device_count_for_user(12345), 1);

        registry.add_user_device(12345, 200);
        assert_eq!(registry.device_count_for_user(12345), 2);
    }

    #[test]
    fn test_user_registry_remove_user() {
        let registry = UserRegistry::new();

        registry.add_user_device(12345, 100);
        registry.add_user_device(12345, 200);
        registry.add_user_device(12345, 300);

        let removed = registry.remove_user(12345);
        assert!(removed.is_some());

        let device_set = removed.unwrap();
        assert_eq!(device_set.len(), 3);

        assert_eq!(registry.user_count(), 0);
        assert!(!registry.contains_user(12345));
    }

    #[test]
    fn test_user_registry_remove_nonexistent_user() {
        let registry = UserRegistry::new();

        let removed = registry.remove_user(99999);
        assert!(removed.is_none());
    }

    #[test]
    fn test_user_registry_default() {
        let registry = UserRegistry::default();
        assert_eq!(registry.user_count(), 0);
    }

    // ============================================================================
    // Property-Based Tests
    // ============================================================================

    use proptest::prelude::*;

    /// Feature: message-client-server, Property 23: User Device Lookup
    /// Validates: Requirements 7.5, 13.4
    ///
    /// For any user with devices, verify all device_ids are retrievable.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_user_device_lookup(
            user_id in 1i64..1_000_000i64,
            device_ids in prop::collection::hash_set(1i64..1_000_000i64, 1..20)
        ) {
            let registry = UserRegistry::new();

            // Add all devices for the user
            for &device_id in &device_ids {
                registry.add_user_device(user_id, device_id);
            }

            // Verify all devices are retrievable
            let retrieved = registry.get_user_devices(user_id);
            prop_assert!(retrieved.is_some(), "User should have devices after registration");

            let retrieved_devices = retrieved.unwrap();
            prop_assert_eq!(
                retrieved_devices.len(),
                device_ids.len(),
                "Retrieved device count should match registered count"
            );

            // Verify all registered devices are in the retrieved set
            for &device_id in &device_ids {
                prop_assert!(
                    retrieved_devices.contains(&device_id),
                    "Device {} should be in retrieved set",
                    device_id
                );
            }

            // Verify no extra devices are in the retrieved set
            for &device_id in &retrieved_devices {
                prop_assert!(
                    device_ids.contains(&device_id),
                    "Retrieved device {} should be in original set",
                    device_id
                );
            }
        }
    }
}
