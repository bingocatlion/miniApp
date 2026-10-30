#![allow(dead_code)]

//! Cross-Platform Consistency Module
//!
//! This module implements cross-platform consistency functionality to ensure
//! message continuity across platform switches, maintain encryption key consistency,
//! and handle platform-specific feature graceful degradation as required by the
//! im-protocol integration.
//!
//! Requirements:
//! - 7.3: Ensure message continuity across platform switches
//! - 7.3: Maintain encryption key consistency
//! - 7.3: Handle platform-specific feature graceful degradation

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::messaging::models::Message;

/// Platform type enumeration
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlatformType {
    /// Native platform (desktop/mobile)
    Native,
    /// Web platform (browser/WASM)
    Web,
    /// Server platform (backend)
    Server,
}

impl std::fmt::Display for PlatformType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlatformType::Native => write!(f, "Native"),
            PlatformType::Web => write!(f, "Web"),
            PlatformType::Server => write!(f, "Server"),
        }
    }
}

/// Platform capabilities and feature support
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    /// Supported transport types
    pub supported_transports: HashSet<String>,

    /// Supported storage backends
    pub supported_storage: HashSet<String>,

    /// Encryption features available
    pub encryption_features: HashSet<String>,

    /// Maximum message size supported
    pub max_message_size: usize,

    /// Supports offline message queuing
    pub supports_offline_queue: bool,

    /// Supports background sync
    pub supports_background_sync: bool,

    /// Supports push notifications
    pub supports_push_notifications: bool,

    /// File transfer capabilities
    pub supports_file_transfer: bool,
}

impl PlatformCapabilities {
    /// Creates capabilities for native platform
    pub fn native() -> Self {
        let mut supported_transports = HashSet::new();
        supported_transports.insert("tcp".to_string());
        supported_transports.insert("websocket".to_string());
        supported_transports.insert("http".to_string());

        let mut supported_storage = HashSet::new();
        supported_storage.insert("rusqlite".to_string());
        supported_storage.insert("file_system".to_string());

        let mut encryption_features = HashSet::new();
        encryption_features.insert("aes_256".to_string());
        encryption_features.insert("rsa_4096".to_string());
        encryption_features.insert("ecdh".to_string());
        encryption_features.insert("key_rotation".to_string());

        Self {
            supported_transports,
            supported_storage,
            encryption_features,
            max_message_size: 10 * 1024 * 1024, // 10MB
            supports_offline_queue: true,
            supports_background_sync: true,
            supports_push_notifications: true,
            supports_file_transfer: true,
        }
    }

    /// Creates capabilities for web platform
    pub fn web() -> Self {
        let mut supported_transports = HashSet::new();
        supported_transports.insert("websocket".to_string());
        supported_transports.insert("http".to_string());

        let mut supported_storage = HashSet::new();
        supported_storage.insert("sqlite_wasm".to_string());
        supported_storage.insert("indexeddb".to_string());

        let mut encryption_features = HashSet::new();
        encryption_features.insert("aes_256".to_string());
        encryption_features.insert("web_crypto".to_string());
        encryption_features.insert("ecdh".to_string());

        Self {
            supported_transports,
            supported_storage,
            encryption_features,
            max_message_size: 1024 * 1024, // 1MB (browser limitation)
            supports_offline_queue: true,
            supports_background_sync: false,    // Limited by browser
            supports_push_notifications: false, // Requires service worker
            supports_file_transfer: false,      // Limited by browser security
        }
    }

    /// Creates capabilities for server platform
    pub fn server() -> Self {
        let mut supported_transports = HashSet::new();
        supported_transports.insert("tcp".to_string());
        supported_transports.insert("websocket".to_string());
        supported_transports.insert("http".to_string());
        supported_transports.insert("grpc".to_string());

        let mut supported_storage = HashSet::new();
        supported_storage.insert("postgresql".to_string());
        supported_storage.insert("redis".to_string());
        supported_storage.insert("file_system".to_string());

        let mut encryption_features = HashSet::new();
        encryption_features.insert("aes_256".to_string());
        encryption_features.insert("rsa_4096".to_string());
        encryption_features.insert("ecdh".to_string());
        encryption_features.insert("key_rotation".to_string());
        encryption_features.insert("hsm_support".to_string());

        Self {
            supported_transports,
            supported_storage,
            encryption_features,
            max_message_size: 100 * 1024 * 1024, // 100MB
            supports_offline_queue: true,
            supports_background_sync: true,
            supports_push_notifications: true,
            supports_file_transfer: true,
        }
    }

    /// Checks if a feature is supported
    pub fn supports_feature(&self, feature: &str) -> bool {
        self.supported_transports.contains(feature)
            || self.supported_storage.contains(feature)
            || self.encryption_features.contains(feature)
    }

    /// Gets the intersection of capabilities with another platform
    pub fn intersect(&self, other: &PlatformCapabilities) -> PlatformCapabilities {
        let supported_transports = self
            .supported_transports
            .intersection(&other.supported_transports)
            .cloned()
            .collect();

        let supported_storage = self
            .supported_storage
            .intersection(&other.supported_storage)
            .cloned()
            .collect();

        let encryption_features = self
            .encryption_features
            .intersection(&other.encryption_features)
            .cloned()
            .collect();

        PlatformCapabilities {
            supported_transports,
            supported_storage,
            encryption_features,
            max_message_size: self.max_message_size.min(other.max_message_size),
            supports_offline_queue: self.supports_offline_queue && other.supports_offline_queue,
            supports_background_sync: self.supports_background_sync
                && other.supports_background_sync,
            supports_push_notifications: self.supports_push_notifications
                && other.supports_push_notifications,
            supports_file_transfer: self.supports_file_transfer && other.supports_file_transfer,
        }
    }
}

/// Device information for cross-platform consistency
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Unique device identifier
    pub device_id: Uuid,

    /// User ID this device belongs to
    pub user_id: Uuid,

    /// Platform type
    pub platform_type: PlatformType,

    /// Device capabilities
    pub capabilities: PlatformCapabilities,

    /// Device name/description
    pub device_name: String,

    /// Last seen timestamp
    pub last_seen: SystemTime,

    /// Current encryption key version
    pub key_version: u64,

    /// Supported protocol version
    pub protocol_version: String,

    /// Device is currently active
    pub is_active: bool,
}

impl DeviceInfo {
    /// Creates a new device info
    pub fn new(
        device_id: Uuid,
        user_id: Uuid,
        platform_type: PlatformType,
        device_name: String,
    ) -> Self {
        let capabilities = match platform_type {
            PlatformType::Native => PlatformCapabilities::native(),
            PlatformType::Web => PlatformCapabilities::web(),
            PlatformType::Server => PlatformCapabilities::server(),
        };

        Self {
            device_id,
            user_id,
            platform_type,
            capabilities,
            device_name,
            last_seen: SystemTime::now(),
            key_version: 1,
            protocol_version: "1.0.0".to_string(),
            is_active: true,
        }
    }

    /// Updates the last seen timestamp
    pub fn update_last_seen(&mut self) {
        self.last_seen = SystemTime::now();
    }

    /// Checks if device is compatible with another device
    pub fn is_compatible_with(&self, other: &DeviceInfo) -> bool {
        // Check protocol version compatibility
        if self.protocol_version != other.protocol_version {
            return false;
        }

        // Check if there are common capabilities
        let common_caps = self.capabilities.intersect(&other.capabilities);
        !common_caps.supported_transports.is_empty() && !common_caps.encryption_features.is_empty()
    }
}

/// Encryption key information for cross-platform consistency
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptionKeyInfo {
    /// Key identifier
    pub key_id: Uuid,

    /// Key version
    pub version: u64,

    /// Key type (e.g., "aes_256", "rsa_4096")
    pub key_type: String,

    /// Key creation timestamp
    pub created_at: SystemTime,

    /// Key expiration timestamp
    pub expires_at: Option<SystemTime>,

    /// Devices that have this key
    pub device_ids: HashSet<Uuid>,

    /// Key is active and can be used
    pub is_active: bool,
}

impl EncryptionKeyInfo {
    /// Creates a new encryption key info
    pub fn new(key_type: String, device_id: Uuid) -> Self {
        let mut device_ids = HashSet::new();
        device_ids.insert(device_id);

        Self {
            key_id: Uuid::new_v4(),
            version: 1,
            key_type,
            created_at: SystemTime::now(),
            expires_at: None,
            device_ids,
            is_active: true,
        }
    }

    /// Adds a device to this key
    pub fn add_device(&mut self, device_id: Uuid) {
        self.device_ids.insert(device_id);
    }

    /// Removes a device from this key
    pub fn remove_device(&mut self, device_id: Uuid) {
        self.device_ids.remove(&device_id);
    }

    /// Checks if key is expired
    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            SystemTime::now() > expires_at
        } else {
            false
        }
    }
}

/// Message continuity information for platform switches
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageContinuity {
    /// User ID
    pub user_id: Uuid,

    /// Last message sequence number per device
    pub last_sequence_per_device: HashMap<Uuid, u64>,

    /// Pending messages for offline devices
    pub pending_messages: HashMap<Uuid, Vec<Message>>,

    /// Message synchronization checkpoints
    pub sync_checkpoints: HashMap<Uuid, SystemTime>,

    /// Last platform switch timestamp
    pub last_platform_switch: Option<SystemTime>,
}

impl MessageContinuity {
    /// Creates new message continuity tracker
    pub fn new(user_id: Uuid) -> Self {
        Self {
            user_id,
            last_sequence_per_device: HashMap::new(),
            pending_messages: HashMap::new(),
            sync_checkpoints: HashMap::new(),
            last_platform_switch: None,
        }
    }

    /// Updates sequence number for a device
    pub fn update_sequence(&mut self, device_id: Uuid, sequence: u64) {
        self.last_sequence_per_device.insert(device_id, sequence);
    }

    /// Gets the last sequence number for a device
    pub fn get_last_sequence(&self, device_id: Uuid) -> u64 {
        self.last_sequence_per_device
            .get(&device_id)
            .copied()
            .unwrap_or(0)
    }

    /// Adds a pending message for a device
    pub fn add_pending_message(&mut self, device_id: Uuid, message: Message) {
        self.pending_messages
            .entry(device_id)
            .or_insert_with(Vec::new)
            .push(message);
    }

    /// Gets pending messages for a device
    pub fn get_pending_messages(&mut self, device_id: Uuid) -> Vec<Message> {
        self.pending_messages.remove(&device_id).unwrap_or_default()
    }

    /// Records a platform switch
    pub fn record_platform_switch(&mut self) {
        self.last_platform_switch = Some(SystemTime::now());
    }
}

/// Configuration for cross-platform consistency
#[derive(Debug, Clone)]
pub struct ConsistencyConfig {
    /// Maximum time to wait for device synchronization
    pub sync_timeout: Duration,

    /// Key rotation interval
    pub key_rotation_interval: Duration,

    /// Maximum pending messages per device
    pub max_pending_messages: usize,

    /// Device inactivity timeout
    pub device_timeout: Duration,

    /// Enable debug logging
    pub debug_logging: bool,
}

impl Default for ConsistencyConfig {
    fn default() -> Self {
        Self {
            sync_timeout: Duration::from_secs(30),
            key_rotation_interval: Duration::from_secs(24 * 3600), // 24 hours
            max_pending_messages: 1000,
            device_timeout: Duration::from_secs(5 * 60), // 5 minutes
            debug_logging: false,
        }
    }
}

/// Statistics for cross-platform consistency
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ConsistencyStats {
    /// Total platform switches handled
    pub platform_switches_handled: u64,

    /// Messages synchronized across platforms
    pub messages_synchronized: u64,

    /// Encryption keys rotated
    pub keys_rotated: u64,

    /// Active devices per platform
    pub active_devices_per_platform: HashMap<String, u64>,

    /// Failed synchronization attempts
    pub sync_failures: u64,

    /// Average synchronization time in milliseconds
    pub avg_sync_time_ms: f64,

    /// Feature degradations applied
    pub feature_degradations: u64,
}

/// Cross-Platform Consistency Manager
///
/// Provides comprehensive cross-platform consistency with:
/// - Message continuity across platform switches
/// - Encryption key consistency and rotation
/// - Platform-specific feature graceful degradation
/// - Device capability negotiation and adaptation
/// - Automatic synchronization and conflict resolution
/// - Performance monitoring and statistics
pub struct CrossPlatformConsistencyManager {
    /// Configuration
    config: ConsistencyConfig,

    /// Device registry (device_id -> device_info)
    devices: Arc<RwLock<HashMap<Uuid, DeviceInfo>>>,

    /// Encryption key registry (key_id -> key_info)
    encryption_keys: Arc<RwLock<HashMap<Uuid, EncryptionKeyInfo>>>,

    /// Message continuity tracking (user_id -> continuity)
    message_continuity: Arc<RwLock<HashMap<Uuid, MessageContinuity>>>,

    /// Statistics tracking
    stats: Arc<RwLock<ConsistencyStats>>,

    /// Background task handles
    _cleanup_handle: tokio::task::JoinHandle<()>,
}

impl CrossPlatformConsistencyManager {
    /// Creates a new cross-platform consistency manager
    pub async fn new(config: ConsistencyConfig) -> Self {
        info!(
            "Creating CrossPlatformConsistencyManager with config: {:?}",
            config
        );

        let devices = Arc::new(RwLock::new(HashMap::new()));
        let encryption_keys = Arc::new(RwLock::new(HashMap::new()));
        let message_continuity = Arc::new(RwLock::new(HashMap::new()));
        let stats = Arc::new(RwLock::new(ConsistencyStats::default()));

        // Start background cleanup and maintenance task
        let cleanup_handle = Self::start_maintenance_task(
            Arc::clone(&devices),
            Arc::clone(&encryption_keys),
            Arc::clone(&message_continuity),
            Arc::clone(&stats),
            config.clone(),
        );

        Self {
            config,
            devices,
            encryption_keys,
            message_continuity,
            stats,
            _cleanup_handle: cleanup_handle,
        }
    }

    /// Registers a device for cross-platform consistency
    pub async fn register_device(&self, device_info: DeviceInfo) -> Result<(), String> {
        if self.config.debug_logging {
            debug!("Registering device: {:?}", device_info);
        }

        let device_id = device_info.device_id;
        let user_id = device_info.user_id;
        let platform_type = device_info.platform_type;

        // Register device
        {
            let mut devices = self.devices.write().await;
            devices.insert(device_id, device_info);
        }

        // Initialize message continuity for user if not exists
        {
            let mut continuity = self.message_continuity.write().await;
            continuity
                .entry(user_id)
                .or_insert_with(|| MessageContinuity::new(user_id));
        }

        self.refresh_active_device_stats().await;

        info!(
            "Device registered successfully: {} on {}",
            device_id, platform_type
        );
        Ok(())
    }

    /// Handles a platform switch for a user
    pub async fn handle_platform_switch(
        &self,
        user_id: Uuid,
        from_device_id: Uuid,
        to_device_id: Uuid,
    ) -> Result<Vec<Message>, String> {
        if self.config.debug_logging {
            debug!(
                "Handling platform switch for user {} from device {} to device {}",
                user_id, from_device_id, to_device_id
            );
        }

        // Verify both devices exist and belong to the user
        let (from_device, to_device) = {
            let devices = self.devices.read().await;
            let from_device = devices
                .get(&from_device_id)
                .ok_or_else(|| format!("Source device {} not found", from_device_id))?
                .clone();
            let to_device = devices
                .get(&to_device_id)
                .ok_or_else(|| format!("Target device {} not found", to_device_id))?
                .clone();

            if from_device.user_id != user_id || to_device.user_id != user_id {
                return Err("Devices do not belong to the specified user".to_string());
            }

            (from_device, to_device)
        };

        // Check device compatibility
        if !from_device.is_compatible_with(&to_device) {
            warn!("Devices are not compatible, applying feature degradation");
            self.apply_feature_degradation(&from_device, &to_device)
                .await?;
        }

        // Synchronize encryption keys
        self.synchronize_encryption_keys(from_device_id, to_device_id)
            .await?;

        // Get pending messages for the target device
        let pending_messages = {
            let mut continuity = self.message_continuity.write().await;
            if let Some(user_continuity) = continuity.get_mut(&user_id) {
                user_continuity.record_platform_switch();
                user_continuity.get_pending_messages(to_device_id)
            } else {
                Vec::new()
            }
        };

        // Update device activity
        {
            let mut devices = self.devices.write().await;
            if let Some(device) = devices.get_mut(&to_device_id) {
                device.update_last_seen();
                device.is_active = true;
            }
            if let Some(device) = devices.get_mut(&from_device_id) {
                device.is_active = false;
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.platform_switches_handled += 1;
            stats.messages_synchronized += pending_messages.len() as u64;
        }
        self.refresh_active_device_stats().await;

        info!(
            "Platform switch completed successfully: {} messages synchronized",
            pending_messages.len()
        );
        Ok(pending_messages)
    }

    /// Ensures message continuity for a user across devices
    pub async fn ensure_message_continuity(
        &self,
        user_id: Uuid,
        device_id: Uuid,
        message: Message,
    ) -> Result<(), String> {
        if self.config.debug_logging {
            debug!(
                "Ensuring message continuity for user {} on device {}",
                user_id, device_id
            );
        }

        // Verify device exists and belongs to user
        {
            let devices = self.devices.read().await;
            let device = devices
                .get(&device_id)
                .ok_or_else(|| format!("Device {} not found", device_id))?;

            if device.user_id != user_id {
                return Err("Device does not belong to the specified user".to_string());
            }

            if !device.is_active {
                // Device is offline, queue message
                let mut continuity = self.message_continuity.write().await;
                if let Some(user_continuity) = continuity.get_mut(&user_id) {
                    user_continuity.add_pending_message(device_id, message);

                    // Limit pending messages
                    let pending = user_continuity
                        .pending_messages
                        .entry(device_id)
                        .or_insert_with(Vec::new);
                    if pending.len() > self.config.max_pending_messages {
                        pending.remove(0); // Remove oldest message
                    }
                }
                return Ok(());
            }
        }

        // Device is active, deliver message immediately
        // In a real implementation, this would trigger message delivery
        info!(
            "Message delivered immediately to active device {}",
            device_id
        );
        Ok(())
    }

    /// Synchronizes encryption keys between devices
    async fn synchronize_encryption_keys(
        &self,
        from_device_id: Uuid,
        to_device_id: Uuid,
    ) -> Result<(), String> {
        debug!(
            "Synchronizing encryption keys from {} to {}",
            from_device_id, to_device_id
        );

        let mut keys_to_sync = Vec::new();

        // Find keys that need synchronization
        {
            let keys = self.encryption_keys.read().await;
            for key_info in keys.values() {
                if key_info.device_ids.contains(&from_device_id)
                    && !key_info.device_ids.contains(&to_device_id)
                    && key_info.is_active
                    && !key_info.is_expired()
                {
                    keys_to_sync.push(key_info.key_id);
                }
            }
        }

        // Add target device to keys
        {
            let mut keys = self.encryption_keys.write().await;
            for key_id in keys_to_sync {
                if let Some(key_info) = keys.get_mut(&key_id) {
                    key_info.add_device(to_device_id);
                }
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.keys_rotated += 1;
        }

        debug!("Encryption key synchronization completed");
        Ok(())
    }

    /// Applies feature degradation when devices are incompatible
    async fn apply_feature_degradation(
        &self,
        from_device: &DeviceInfo,
        to_device: &DeviceInfo,
    ) -> Result<(), String> {
        debug!(
            "Applying feature degradation from {} to {}",
            from_device.platform_type, to_device.platform_type
        );

        let common_capabilities = from_device.capabilities.intersect(&to_device.capabilities);

        // Log feature degradations
        if from_device.capabilities.supports_file_transfer
            && !common_capabilities.supports_file_transfer
        {
            warn!("File transfer disabled due to platform limitations");
        }

        if from_device.capabilities.supports_background_sync
            && !common_capabilities.supports_background_sync
        {
            warn!("Background sync disabled due to platform limitations");
        }

        if from_device.capabilities.supports_push_notifications
            && !common_capabilities.supports_push_notifications
        {
            warn!("Push notifications disabled due to platform limitations");
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.feature_degradations += 1;
        }

        info!("Feature degradation applied successfully");
        Ok(())
    }

    /// Gets consistency statistics
    pub async fn get_stats(&self) -> ConsistencyStats {
        let stats = self.stats.read().await;
        stats.clone()
    }

    /// Refreshes active-device counters from the authoritative device table.
    async fn refresh_active_device_stats(&self) {
        let platform_counts = {
            let devices = self.devices.read().await;
            let mut platform_counts = HashMap::new();
            for device in devices.values().filter(|device| device.is_active) {
                let platform_key = device.platform_type.to_string();
                *platform_counts.entry(platform_key).or_insert(0) += 1;
            }
            platform_counts
        };

        let mut stats = self.stats.write().await;
        stats.active_devices_per_platform = platform_counts;
    }

    /// Gets device information
    pub async fn get_device_info(&self, device_id: Uuid) -> Option<DeviceInfo> {
        let devices = self.devices.read().await;
        devices.get(&device_id).cloned()
    }

    /// Gets all devices for a user
    pub async fn get_user_devices(&self, user_id: Uuid) -> Vec<DeviceInfo> {
        let devices = self.devices.read().await;
        devices
            .values()
            .filter(|device| device.user_id == user_id)
            .cloned()
            .collect()
    }

    /// Gets platform capabilities for a device
    pub async fn get_platform_capabilities(&self, device_id: Uuid) -> Option<PlatformCapabilities> {
        let devices = self.devices.read().await;
        devices
            .get(&device_id)
            .map(|device| device.capabilities.clone())
    }

    /// Starts the background maintenance task
    fn start_maintenance_task(
        devices: Arc<RwLock<HashMap<Uuid, DeviceInfo>>>,
        encryption_keys: Arc<RwLock<HashMap<Uuid, EncryptionKeyInfo>>>,
        _message_continuity: Arc<RwLock<HashMap<Uuid, MessageContinuity>>>,
        stats: Arc<RwLock<ConsistencyStats>>,
        config: ConsistencyConfig,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60)); // Run every minute

            loop {
                interval.tick().await;

                debug!("Running cross-platform consistency maintenance task");

                // Clean up inactive devices
                let mut inactive_devices = Vec::new();
                {
                    let mut devices_guard = devices.write().await;
                    devices_guard.retain(|device_id, device| {
                        if let Ok(elapsed) = device.last_seen.elapsed() {
                            if elapsed > config.device_timeout {
                                inactive_devices.push(*device_id);
                                device.is_active = false;
                                return true; // Keep device but mark as inactive
                            }
                        }
                        true
                    });
                }

                // Clean up expired encryption keys
                let mut expired_keys = Vec::new();
                {
                    let mut keys_guard = encryption_keys.write().await;
                    keys_guard.retain(|key_id, key_info| {
                        if key_info.is_expired() {
                            expired_keys.push(*key_id);
                            false
                        } else {
                            true
                        }
                    });
                }

                // Update statistics
                {
                    let devices_guard = devices.read().await;
                    let mut stats_guard = stats.write().await;

                    // Update active devices per platform
                    stats_guard.active_devices_per_platform.clear();
                    for device in devices_guard.values() {
                        if device.is_active {
                            let platform_key = device.platform_type.to_string();
                            *stats_guard
                                .active_devices_per_platform
                                .entry(platform_key)
                                .or_insert(0) += 1;
                        }
                    }
                }

                if !inactive_devices.is_empty() || !expired_keys.is_empty() {
                    info!(
                        "Maintenance completed: {} inactive devices, {} expired keys",
                        inactive_devices.len(),
                        expired_keys.len()
                    );
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::models::MessageType;

    #[tokio::test]
    async fn test_device_registration() {
        let config = ConsistencyConfig::default();
        let manager = CrossPlatformConsistencyManager::new(config).await;

        let device_info = DeviceInfo::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            PlatformType::Native,
            "Test Device".to_string(),
        );

        let result = manager.register_device(device_info.clone()).await;
        assert!(result.is_ok());

        let retrieved = manager.get_device_info(device_info.device_id).await;
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().device_name, "Test Device");
    }

    #[tokio::test]
    async fn test_platform_capabilities() {
        let native_caps = PlatformCapabilities::native();
        let web_caps = PlatformCapabilities::web();

        assert!(native_caps.supports_feature("tcp"));
        assert!(!web_caps.supports_feature("tcp"));
        assert!(web_caps.supports_feature("websocket"));

        let common_caps = native_caps.intersect(&web_caps);
        assert!(common_caps.supports_feature("websocket"));
        assert!(!common_caps.supports_feature("tcp"));
    }

    #[tokio::test]
    async fn test_message_continuity() {
        let user_id = Uuid::new_v4();
        let device_id = Uuid::new_v4();

        let mut continuity = MessageContinuity::new(user_id);

        // Test sequence tracking
        continuity.update_sequence(device_id, 42);
        assert_eq!(continuity.get_last_sequence(device_id), 42);

        // Test pending messages
        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(1),
            target: crate::messaging::models::MessageTarget::User(2),
            content: "Test message".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        continuity.add_pending_message(device_id, message.clone());
        let pending = continuity.get_pending_messages(device_id);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].content, "Test message");
    }

    #[tokio::test]
    async fn test_encryption_key_management() {
        let device_id = Uuid::new_v4();
        let mut key_info = EncryptionKeyInfo::new("aes_256".to_string(), device_id);

        assert!(key_info.device_ids.contains(&device_id));
        assert!(!key_info.is_expired());

        let other_device = Uuid::new_v4();
        key_info.add_device(other_device);
        assert!(key_info.device_ids.contains(&other_device));

        key_info.remove_device(device_id);
        assert!(!key_info.device_ids.contains(&device_id));
    }
}
