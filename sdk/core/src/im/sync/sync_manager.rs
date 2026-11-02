//! Cross-Device Synchronization Manager
//!
//! This module implements cross-device synchronization using im-protocol's Message_Sync.
//! It handles device state reconciliation, conflict resolution, and efficient delta synchronization.
//!
//! Requirements:
//! - 4.4: Device synchronization uses im-protocol's Message_Sync mechanisms
//! - 6.3: Devices coming online synchronize pending messages using Message_Sync protocols
//! - 8.3: Message history synchronization uses im-protocol's sync protocols

use crate::errors::{Result, SdkError};
use crate::messaging_client::{ClientDeviceInfo, Message};
use crate::storage_manager::StorageManager;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

/// Synchronization configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    /// Enable automatic synchronization
    pub auto_sync: bool,

    /// Sync interval in milliseconds
    pub sync_interval_ms: u64,

    /// Maximum number of messages to sync per batch
    pub batch_size: usize,

    /// Enable delta synchronization (only sync changes)
    pub enable_delta_sync: bool,

    /// Conflict resolution strategy
    pub conflict_resolution: ConflictResolutionStrategy,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            auto_sync: true,
            sync_interval_ms: 30000, // 30 seconds
            batch_size: 100,
            enable_delta_sync: true,
            conflict_resolution: ConflictResolutionStrategy::ServerWins,
        }
    }
}

/// Conflict resolution strategy for synchronization
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictResolutionStrategy {
    /// Server version always wins
    ServerWins,
    /// Client version always wins
    ClientWins,
    /// Most recent timestamp wins
    TimestampWins,
    /// Merge both versions (application-specific)
    Merge,
}

/// Synchronization type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncType {
    /// Full synchronization (all data)
    Full,
    /// Incremental synchronization (only changes since last sync)
    Incremental,
    /// Recovery synchronization (after connection loss)
    Recovery,
}

/// Synchronization state for a device
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceSyncState {
    /// Device identifier
    pub device_id: i64,

    /// Last confirmed PTS (Packet Transfer Sequence)
    pub last_confirmed_pts: i64,

    /// Last update ID received
    pub last_update_id: i64,

    /// Last synchronization timestamp
    pub last_sync_timestamp: i64,

    /// Number of pending updates
    pub pending_updates: usize,

    /// Whether the device is currently syncing
    pub is_syncing: bool,
}

impl DeviceSyncState {
    /// Creates a new device sync state
    pub fn new(device_id: i64) -> Self {
        Self {
            device_id,
            last_confirmed_pts: 0,
            last_update_id: 0,
            last_sync_timestamp: 0,
            pending_updates: 0,
            is_syncing: false,
        }
    }
}

/// Synchronization update representing a change to be synced
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncUpdate {
    /// Update identifier
    pub update_id: i64,

    /// PTS (Packet Transfer Sequence) value
    pub pts: i64,

    /// PTS count (number of PTS changes)
    pub pts_count: i64,

    /// Update type
    pub update_type: UpdateType,

    /// Timestamp when the update was created
    pub timestamp: i64,

    /// Update payload (serialized data)
    pub payload: Vec<u8>,
}

/// Type of synchronization update
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateType {
    /// New message
    NewMessage,
    /// Message edited
    EditMessage,
    /// Messages deleted
    DeleteMessages,
    /// Message acknowledged
    MessageAck,
    /// Message read
    MessageRead,
    /// User status changed
    UserStatus,
    /// Typing status
    TypingStatus,
    /// Sync needed (gap detected)
    SyncNeeded,
    /// Gap in updates
    Gap,
}

/// Synchronization request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncRequest {
    /// Last confirmed PTS
    pub last_confirmed_pts: i64,

    /// Last update ID
    pub last_update_id: i64,

    /// Synchronization type
    pub sync_type: SyncType,

    /// Missing update IDs (for recovery)
    pub missing_updates: Vec<i64>,
}

/// Synchronization response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResponse {
    /// List ID
    pub list_id: i64,

    /// Current PTS
    pub pts: i64,

    /// PTS count
    pub pts_count: i64,

    /// Updates to apply
    pub updates: Vec<SyncUpdate>,

    /// Whether synchronization is finished
    pub is_finished: bool,

    /// Next sequence number for pagination
    pub next_seq: i64,
}

/// Synchronization statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncStats {
    /// Total number of syncs performed
    pub total_syncs: u64,

    /// Number of successful syncs
    pub successful_syncs: u64,

    /// Number of failed syncs
    pub failed_syncs: u64,

    /// Total updates received
    pub total_updates_received: u64,

    /// Total updates applied
    pub total_updates_applied: u64,

    /// Number of conflicts resolved
    pub conflicts_resolved: u64,

    /// Last sync timestamp
    pub last_sync_timestamp: i64,

    /// Average sync duration in milliseconds
    pub avg_sync_duration_ms: u64,
}

impl Default for SyncStats {
    fn default() -> Self {
        Self {
            total_syncs: 0,
            successful_syncs: 0,
            failed_syncs: 0,
            total_updates_received: 0,
            total_updates_applied: 0,
            conflicts_resolved: 0,
            last_sync_timestamp: 0,
            avg_sync_duration_ms: 0,
        }
    }
}

/// Synchronization Manager trait
///
/// This trait defines the interface for cross-device synchronization using
/// im-protocol's Message_Sync mechanisms.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait SyncManager: Send + Sync {
    /// Performs synchronization with the server
    ///
    /// # Arguments
    /// * `sync_type` - Type of synchronization to perform
    ///
    /// # Returns
    /// * `Ok(SyncResponse)` - Synchronization response with updates
    /// * `Err(SdkError)` - Synchronization failed
    ///
    /// # Requirements
    /// Validates: Requirements 4.4, 6.3
    async fn sync(&mut self, sync_type: SyncType) -> Result<SyncResponse>;

    /// Applies updates received from synchronization
    ///
    /// # Arguments
    /// * `updates` - List of updates to apply
    ///
    /// # Returns
    /// * `Ok(usize)` - Number of updates successfully applied
    /// * `Err(SdkError)` - Failed to apply updates
    ///
    /// # Requirements
    /// Validates: Requirements 4.4, 8.3
    async fn apply_updates(&mut self, updates: Vec<SyncUpdate>) -> Result<usize>;

    /// Resolves conflicts between local and remote updates
    ///
    /// # Arguments
    /// * `local_update` - Local update
    /// * `remote_update` - Remote update
    ///
    /// # Returns
    /// * `Ok(SyncUpdate)` - Resolved update
    /// * `Err(SdkError)` - Conflict resolution failed
    async fn resolve_conflict(
        &self,
        local_update: &SyncUpdate,
        remote_update: &SyncUpdate,
    ) -> Result<SyncUpdate>;

    /// Gets the current synchronization state
    ///
    /// # Returns
    /// Current device sync state
    async fn get_sync_state(&self) -> DeviceSyncState;

    /// Updates the synchronization state
    ///
    /// # Arguments
    /// * `state` - New sync state
    async fn update_sync_state(&mut self, state: DeviceSyncState) -> Result<()>;

    /// Gets synchronization statistics
    ///
    /// # Returns
    /// Current sync statistics
    async fn get_stats(&self) -> SyncStats;

    /// Detects gaps in the update sequence
    ///
    /// # Returns
    /// * `Ok(Vec<i64>)` - List of missing update IDs
    /// * `Err(SdkError)` - Gap detection failed
    async fn detect_gaps(&self) -> Result<Vec<i64>>;

    /// Performs delta synchronization (only sync changes)
    ///
    /// # Arguments
    /// * `since_pts` - PTS to sync from
    ///
    /// # Returns
    /// * `Ok(SyncResponse)` - Delta sync response
    /// * `Err(SdkError)` - Delta sync failed
    async fn delta_sync(&mut self, since_pts: i64) -> Result<SyncResponse>;
}

/// Synchronization Manager trait (WASM version)
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait SyncManager {
    /// Performs synchronization with the server
    async fn sync(&mut self, sync_type: SyncType) -> Result<SyncResponse>;

    /// Applies updates received from synchronization
    async fn apply_updates(&mut self, updates: Vec<SyncUpdate>) -> Result<usize>;

    /// Resolves conflicts between local and remote updates
    async fn resolve_conflict(
        &self,
        local_update: &SyncUpdate,
        remote_update: &SyncUpdate,
    ) -> Result<SyncUpdate>;

    /// Gets the current synchronization state
    async fn get_sync_state(&self) -> DeviceSyncState;

    /// Updates the synchronization state
    async fn update_sync_state(&mut self, state: DeviceSyncState) -> Result<()>;

    /// Gets synchronization statistics
    async fn get_stats(&self) -> SyncStats;

    /// Detects gaps in the update sequence
    async fn detect_gaps(&self) -> Result<Vec<i64>>;

    /// Performs delta synchronization (only sync changes)
    async fn delta_sync(&mut self, since_pts: i64) -> Result<SyncResponse>;
}

/// Default synchronization manager implementation
pub struct DefaultSyncManager<S: StorageManager> {
    /// Storage manager for persisting sync state
    storage: Arc<S>,

    /// Configuration
    config: SyncConfig,

    /// Current device sync state
    sync_state: Arc<RwLock<DeviceSyncState>>,

    /// Synchronization statistics
    stats: Arc<RwLock<SyncStats>>,

    /// Pending updates to be applied
    pending_updates: Arc<RwLock<HashMap<i64, SyncUpdate>>>,

    /// Device information
    #[allow(dead_code)]
    device_info: Arc<RwLock<Option<ClientDeviceInfo>>>,
}

impl<S: StorageManager> DefaultSyncManager<S> {
    /// Creates a new default sync manager
    ///
    /// # Arguments
    /// * `storage` - Storage manager for persisting sync state
    /// * `config` - Synchronization configuration
    /// * `device_info` - Device information
    ///
    /// # Returns
    /// New sync manager instance
    pub fn new(storage: Arc<S>, config: SyncConfig, device_info: Option<ClientDeviceInfo>) -> Self {
        let device_id = device_info.as_ref().map(|d| d.device_id).unwrap_or(0);

        Self {
            storage,
            config,
            sync_state: Arc::new(RwLock::new(DeviceSyncState::new(device_id))),
            stats: Arc::new(RwLock::new(SyncStats::default())),
            pending_updates: Arc::new(RwLock::new(HashMap::new())),
            device_info: Arc::new(RwLock::new(device_info)),
        }
    }

    /// Loads sync state from storage
    async fn load_sync_state(&self) -> Result<()> {
        debug!("Loading sync state from storage");

        // Try to load sync state from storage
        if let Some(data) = self.storage.load_session_data("sync_state").await? {
            match serde_json::from_slice::<DeviceSyncState>(&data) {
                Ok(state) => {
                    let mut sync_state = self.sync_state.write().await;
                    *sync_state = state;
                    debug!("Loaded sync state: {:?}", *sync_state);
                }
                Err(e) => {
                    warn!("Failed to deserialize sync state: {}", e);
                }
            }
        }

        Ok(())
    }

    /// Saves sync state to storage
    async fn save_sync_state(&self) -> Result<()> {
        debug!("Saving sync state to storage");

        let sync_state = self.sync_state.read().await;
        let data = serde_json::to_vec(&*sync_state).map_err(|e| {
            SdkError::InternalError(format!("Failed to serialize sync state: {}", e))
        })?;

        self.storage.store_session_data("sync_state", &data).await?;

        Ok(())
    }

    /// Processes a single update
    async fn process_update(&self, update: &SyncUpdate) -> Result<()> {
        debug!("Processing update: {:?}", update.update_type);

        match update.update_type {
            UpdateType::NewMessage => {
                // Deserialize and store the new message
                if let Ok(message) = serde_json::from_slice::<Message>(&update.payload) {
                    self.storage.store_message(&message).await?;
                    debug!("Stored new message: {}", message.id);
                }
            }
            UpdateType::EditMessage => {
                // Handle message edit
                debug!("Processing message edit update");
            }
            UpdateType::DeleteMessages => {
                // Handle message deletion
                debug!("Processing message deletion update");
            }
            UpdateType::MessageAck => {
                // Handle message acknowledgment
                debug!("Processing message acknowledgment");
            }
            UpdateType::MessageRead => {
                // Handle message read status
                debug!("Processing message read status");
            }
            UpdateType::UserStatus => {
                // Handle user status change
                debug!("Processing user status change");
            }
            UpdateType::TypingStatus => {
                // Handle typing status
                debug!("Processing typing status");
            }
            UpdateType::SyncNeeded => {
                // Handle sync needed notification
                warn!("Sync needed notification received");
            }
            UpdateType::Gap => {
                // Handle gap in updates
                warn!("Gap detected in updates");
            }
        }

        Ok(())
    }

    /// Checks if an update conflicts with a local update
    fn has_conflict(&self, update: &SyncUpdate, local_updates: &HashMap<i64, SyncUpdate>) -> bool {
        if let Some(local_update) = local_updates.get(&update.update_id) {
            // Check if timestamps differ (indicating a conflict)
            local_update.timestamp != update.timestamp
        } else {
            false
        }
    }

    async fn build_sync_response_from_pending(
        &self,
        request: &SyncRequest,
        fallback_pts: i64,
        fallback_next_seq: i64,
    ) -> SyncResponse {
        let pending_updates = self.pending_updates.read().await;
        let mut ordered_updates: Vec<SyncUpdate> = pending_updates.values().cloned().collect();
        ordered_updates.sort_by_key(|update| update.update_id);

        let missing_lookup: std::collections::HashSet<i64> =
            request.missing_updates.iter().copied().collect();
        ordered_updates.retain(|update| match request.sync_type {
            SyncType::Full => true,
            SyncType::Incremental => {
                update.pts > request.last_confirmed_pts || update.update_id > request.last_update_id
            }
            SyncType::Recovery => {
                update.update_id > request.last_update_id
                    || missing_lookup.contains(&update.update_id)
            }
        });

        let total_candidates = ordered_updates.len();
        let limit = self.config.batch_size.max(1);
        let updates: Vec<SyncUpdate> = ordered_updates.into_iter().take(limit).collect();

        let pts_count = updates.iter().map(|update| update.pts_count).sum();
        let resolved_pts = updates
            .iter()
            .map(|update| update.pts)
            .max()
            .unwrap_or(fallback_pts);
        let resolved_next_seq = updates
            .last()
            .map(|update| update.update_id.saturating_add(1))
            .unwrap_or(fallback_next_seq);

        SyncResponse {
            list_id: crate::time::utc_now().timestamp_millis(),
            pts: resolved_pts,
            pts_count,
            updates,
            is_finished: total_candidates <= limit,
            next_seq: resolved_next_seq,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl<S: StorageManager + Send + Sync> SyncManager for DefaultSyncManager<S> {
    async fn sync(&mut self, sync_type: SyncType) -> Result<SyncResponse> {
        info!("Starting synchronization: {:?}", sync_type);

        let start_time = Instant::now();

        // Update sync state
        {
            let mut sync_state = self.sync_state.write().await;
            sync_state.is_syncing = true;
        }

        // Load current sync state
        self.load_sync_state().await?;

        let sync_state = self.sync_state.read().await.clone();

        // Create sync request
        let request = SyncRequest {
            last_confirmed_pts: sync_state.last_confirmed_pts,
            last_update_id: sync_state.last_update_id,
            sync_type,
            missing_updates: Vec::new(),
        };

        debug!("Sync request: {:?}", request);

        let response = self
            .build_sync_response_from_pending(
                &request,
                sync_state.last_confirmed_pts + 1,
                sync_state.last_update_id + 1,
            )
            .await;

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.total_syncs += 1;
            stats.successful_syncs += 1;
            stats.last_sync_timestamp = crate::time::utc_now().timestamp_millis();

            let duration = start_time.elapsed().as_millis() as u64;
            stats.avg_sync_duration_ms = (stats.avg_sync_duration_ms * (stats.total_syncs - 1)
                + duration)
                / stats.total_syncs;
        }

        // Update sync state
        let pending_count = self.pending_updates.read().await.len();
        {
            let mut sync_state = self.sync_state.write().await;
            sync_state.is_syncing = false;
            sync_state.last_confirmed_pts = response.pts;
            sync_state.last_update_id = response.next_seq.saturating_sub(1);
            sync_state.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
            sync_state.pending_updates = pending_count;
        }

        // Save sync state
        self.save_sync_state().await?;

        info!("Synchronization completed successfully");
        Ok(response)
    }

    async fn apply_updates(&mut self, updates: Vec<SyncUpdate>) -> Result<usize> {
        info!("Applying {} updates", updates.len());

        let mut applied_count = 0;
        let pending_updates = self.pending_updates.read().await;

        for update in &updates {
            // Check for conflicts
            if self.has_conflict(update, &pending_updates) {
                debug!("Conflict detected for update {}", update.update_id);

                if let Some(local_update) = pending_updates.get(&update.update_id) {
                    // Resolve conflict
                    let resolved = self.resolve_conflict(local_update, update).await?;

                    // Process resolved update
                    self.process_update(&resolved).await?;

                    // Update statistics
                    let mut stats = self.stats.write().await;
                    stats.conflicts_resolved += 1;
                }
            } else {
                // No conflict, apply update directly
                self.process_update(update).await?;
            }

            applied_count += 1;

            // Update sync state
            {
                let mut sync_state = self.sync_state.write().await;
                sync_state.last_update_id = update.update_id;
                sync_state.last_confirmed_pts = update.pts;
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.total_updates_received += updates.len() as u64;
            stats.total_updates_applied += applied_count as u64;
        }

        // Save sync state
        self.save_sync_state().await?;

        info!("Applied {} updates successfully", applied_count);
        Ok(applied_count)
    }

    async fn resolve_conflict(
        &self,
        local_update: &SyncUpdate,
        remote_update: &SyncUpdate,
    ) -> Result<SyncUpdate> {
        debug!("Resolving conflict between local and remote updates");

        let resolved = match self.config.conflict_resolution {
            ConflictResolutionStrategy::ServerWins => {
                debug!("Using server version (remote wins)");
                remote_update.clone()
            }
            ConflictResolutionStrategy::ClientWins => {
                debug!("Using client version (local wins)");
                local_update.clone()
            }
            ConflictResolutionStrategy::TimestampWins => {
                debug!("Using timestamp-based resolution");
                if remote_update.timestamp > local_update.timestamp {
                    remote_update.clone()
                } else {
                    local_update.clone()
                }
            }
            ConflictResolutionStrategy::Merge => {
                debug!("Merging updates (using remote for now)");
                // In a full implementation, this would merge the updates
                remote_update.clone()
            }
        };

        Ok(resolved)
    }

    async fn get_sync_state(&self) -> DeviceSyncState {
        self.sync_state.read().await.clone()
    }

    async fn update_sync_state(&mut self, state: DeviceSyncState) -> Result<()> {
        debug!("Updating sync state: {:?}", state);

        {
            let mut sync_state = self.sync_state.write().await;
            *sync_state = state;
        }

        self.save_sync_state().await?;

        Ok(())
    }

    async fn get_stats(&self) -> SyncStats {
        self.stats.read().await.clone()
    }

    async fn detect_gaps(&self) -> Result<Vec<i64>> {
        debug!("Detecting gaps in update sequence");

        let _sync_state = self.sync_state.read().await;
        let pending_updates = self.pending_updates.read().await;

        let mut missing_ids = Vec::new();

        // Check for gaps in the sequence
        if !pending_updates.is_empty() {
            let mut update_ids: Vec<i64> = pending_updates.keys().copied().collect();
            update_ids.sort_unstable();

            // Find gaps in the sequence
            for i in 0..update_ids.len() - 1 {
                let current = update_ids[i];
                let next = update_ids[i + 1];

                if next - current > 1 {
                    // Gap detected
                    for missing_id in (current + 1)..next {
                        missing_ids.push(missing_id);
                    }
                }
            }
        }

        if !missing_ids.is_empty() {
            warn!("Detected {} gaps in update sequence", missing_ids.len());
        }

        Ok(missing_ids)
    }

    async fn delta_sync(&mut self, since_pts: i64) -> Result<SyncResponse> {
        info!("Starting delta synchronization from PTS: {}", since_pts);

        if !self.config.enable_delta_sync {
            return Err(SdkError::InternalError(
                "Delta synchronization is disabled".to_string(),
            ));
        }

        // Reuse persisted state so update-id filtering remains monotonic across restarts.
        self.load_sync_state().await?;
        let sync_state = self.sync_state.read().await.clone();

        // Create sync request for delta sync
        let request = SyncRequest {
            last_confirmed_pts: since_pts,
            last_update_id: sync_state.last_update_id,
            sync_type: SyncType::Incremental,
            missing_updates: Vec::new(),
        };

        debug!("Delta sync request: {:?}", request);

        let response = self
            .build_sync_response_from_pending(
                &request,
                since_pts + 1,
                sync_state.last_update_id + 1,
            )
            .await;

        {
            let mut stats = self.stats.write().await;
            stats.total_syncs += 1;
            stats.successful_syncs += 1;
            stats.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
        }

        let pending_count = self.pending_updates.read().await.len();
        {
            let mut sync_state = self.sync_state.write().await;
            sync_state.last_confirmed_pts = response.pts;
            sync_state.last_update_id = response.next_seq.saturating_sub(1);
            sync_state.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
            sync_state.pending_updates = pending_count;
        }
        self.save_sync_state().await?;

        info!("Delta synchronization completed");
        Ok(response)
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl<S: StorageManager> SyncManager for DefaultSyncManager<S> {
    async fn sync(&mut self, sync_type: SyncType) -> Result<SyncResponse> {
        info!("Starting synchronization: {:?}", sync_type);

        // Update sync state
        {
            let mut sync_state = self.sync_state.write().await;
            sync_state.is_syncing = true;
        }

        // Load current sync state
        self.load_sync_state().await?;

        let sync_state = self.sync_state.read().await.clone();

        // Create sync request
        let request = SyncRequest {
            last_confirmed_pts: sync_state.last_confirmed_pts,
            last_update_id: sync_state.last_update_id,
            sync_type,
            missing_updates: Vec::new(),
        };

        debug!("Sync request: {:?}", request);

        let response = self
            .build_sync_response_from_pending(
                &request,
                sync_state.last_confirmed_pts + 1,
                sync_state.last_update_id + 1,
            )
            .await;

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.total_syncs += 1;
            stats.successful_syncs += 1;
            stats.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
        }

        // Update sync state
        let pending_count = self.pending_updates.read().await.len();
        {
            let mut sync_state = self.sync_state.write().await;
            sync_state.is_syncing = false;
            sync_state.last_confirmed_pts = response.pts;
            sync_state.last_update_id = response.next_seq.saturating_sub(1);
            sync_state.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
            sync_state.pending_updates = pending_count;
        }

        // Save sync state
        self.save_sync_state().await?;

        info!("Synchronization completed successfully");
        Ok(response)
    }

    async fn apply_updates(&mut self, updates: Vec<SyncUpdate>) -> Result<usize> {
        info!("Applying {} updates", updates.len());

        let mut applied_count = 0;
        let pending_updates = self.pending_updates.read().await;

        for update in &updates {
            if self.has_conflict(update, &pending_updates) {
                debug!("Conflict detected for update {}", update.update_id);

                if let Some(local_update) = pending_updates.get(&update.update_id) {
                    let resolved = self.resolve_conflict(local_update, update).await?;
                    self.process_update(&resolved).await?;

                    let mut stats = self.stats.write().await;
                    stats.conflicts_resolved += 1;
                }
            } else {
                self.process_update(update).await?;
            }

            applied_count += 1;

            {
                let mut sync_state = self.sync_state.write().await;
                sync_state.last_update_id = update.update_id;
                sync_state.last_confirmed_pts = update.pts;
            }
        }

        {
            let mut stats = self.stats.write().await;
            stats.total_updates_received += updates.len() as u64;
            stats.total_updates_applied += applied_count as u64;
        }

        self.save_sync_state().await?;

        info!("Applied {} updates successfully", applied_count);
        Ok(applied_count)
    }

    async fn resolve_conflict(
        &self,
        local_update: &SyncUpdate,
        remote_update: &SyncUpdate,
    ) -> Result<SyncUpdate> {
        debug!("Resolving conflict between local and remote updates");

        let resolved = match self.config.conflict_resolution {
            ConflictResolutionStrategy::ServerWins => remote_update.clone(),
            ConflictResolutionStrategy::ClientWins => local_update.clone(),
            ConflictResolutionStrategy::TimestampWins => {
                if remote_update.timestamp > local_update.timestamp {
                    remote_update.clone()
                } else {
                    local_update.clone()
                }
            }
            ConflictResolutionStrategy::Merge => remote_update.clone(),
        };

        Ok(resolved)
    }

    async fn get_sync_state(&self) -> DeviceSyncState {
        self.sync_state.read().await.clone()
    }

    async fn update_sync_state(&mut self, state: DeviceSyncState) -> Result<()> {
        debug!("Updating sync state: {:?}", state);

        {
            let mut sync_state = self.sync_state.write().await;
            *sync_state = state;
        }

        self.save_sync_state().await?;

        Ok(())
    }

    async fn get_stats(&self) -> SyncStats {
        self.stats.read().await.clone()
    }

    async fn detect_gaps(&self) -> Result<Vec<i64>> {
        debug!("Detecting gaps in update sequence");

        let pending_updates = self.pending_updates.read().await;
        let mut missing_ids = Vec::new();

        if !pending_updates.is_empty() {
            let mut update_ids: Vec<i64> = pending_updates.keys().copied().collect();
            update_ids.sort_unstable();

            for i in 0..update_ids.len() - 1 {
                let current = update_ids[i];
                let next = update_ids[i + 1];

                if next - current > 1 {
                    for missing_id in (current + 1)..next {
                        missing_ids.push(missing_id);
                    }
                }
            }
        }

        if !missing_ids.is_empty() {
            warn!("Detected {} gaps in update sequence", missing_ids.len());
        }

        Ok(missing_ids)
    }

    async fn delta_sync(&mut self, since_pts: i64) -> Result<SyncResponse> {
        info!("Starting delta synchronization from PTS: {}", since_pts);

        if !self.config.enable_delta_sync {
            return Err(SdkError::InternalError(
                "Delta synchronization is disabled".to_string(),
            ));
        }

        self.load_sync_state().await?;
        let sync_state = self.sync_state.read().await.clone();

        let request = SyncRequest {
            last_confirmed_pts: since_pts,
            last_update_id: sync_state.last_update_id,
            sync_type: SyncType::Incremental,
            missing_updates: Vec::new(),
        };
        let response = self
            .build_sync_response_from_pending(
                &request,
                since_pts + 1,
                sync_state.last_update_id + 1,
            )
            .await;

        {
            let mut stats = self.stats.write().await;
            stats.total_syncs += 1;
            stats.successful_syncs += 1;
            stats.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
        }

        let pending_count = self.pending_updates.read().await.len();
        {
            let mut sync_state = self.sync_state.write().await;
            sync_state.last_confirmed_pts = response.pts;
            sync_state.last_update_id = response.next_seq.saturating_sub(1);
            sync_state.last_sync_timestamp = crate::time::utc_now().timestamp_millis();
            sync_state.pending_updates = pending_count;
        }
        self.save_sync_state().await?;

        info!("Delta synchronization completed");
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage_manager::InMemoryStorageManager;

    fn create_test_sync_manager() -> DefaultSyncManager<InMemoryStorageManager> {
        let storage = Arc::new(InMemoryStorageManager::new(
            crate::storage_manager::StorageConfig::default(),
        ));

        let config = SyncConfig::default();

        let device_info = Some(ClientDeviceInfo {
            device_id: 12345,
            user_id: 100,
            device_name: "Test Device".to_string(),
            platform: "Test".to_string(),
            is_active: true,
            last_seen: crate::time::utc_now().timestamp_millis(),
        });

        DefaultSyncManager::new(storage, config, device_info)
    }

    #[tokio::test]
    async fn test_sync_manager_creation() {
        let manager = create_test_sync_manager();
        let state = manager.get_sync_state().await;

        assert_eq!(state.device_id, 12345);
        assert_eq!(state.last_confirmed_pts, 0);
        assert_eq!(state.last_update_id, 0);
        assert!(!state.is_syncing);
    }

    #[tokio::test]
    async fn test_sync_state_persistence() {
        let mut manager = create_test_sync_manager();

        // Update sync state
        let mut state = manager.get_sync_state().await;
        state.last_confirmed_pts = 100;
        state.last_update_id = 50;

        manager.update_sync_state(state.clone()).await.unwrap();

        // Load and verify
        manager.load_sync_state().await.unwrap();
        let loaded_state = manager.get_sync_state().await;

        assert_eq!(loaded_state.last_confirmed_pts, 100);
        assert_eq!(loaded_state.last_update_id, 50);
    }

    #[tokio::test]
    async fn test_full_sync() {
        let mut manager = create_test_sync_manager();

        let response = manager.sync(SyncType::Full).await.unwrap();

        assert!(response.is_finished);
        assert_eq!(response.pts, 1);

        let stats = manager.get_stats().await;
        assert_eq!(stats.total_syncs, 1);
        assert_eq!(stats.successful_syncs, 1);
    }

    #[tokio::test]
    async fn test_incremental_sync() {
        let mut manager = create_test_sync_manager();

        let response = manager.sync(SyncType::Incremental).await.unwrap();

        assert!(response.is_finished);

        let stats = manager.get_stats().await;
        assert_eq!(stats.total_syncs, 1);
    }

    #[tokio::test]
    async fn test_delta_sync() {
        let mut manager = create_test_sync_manager();

        let response = manager.delta_sync(10).await.unwrap();

        assert!(response.is_finished);
        assert_eq!(response.pts, 11);
    }

    #[tokio::test]
    async fn test_sync_and_delta_use_pending_updates() {
        let mut manager = create_test_sync_manager();

        {
            let mut pending = manager.pending_updates.write().await;
            pending.insert(
                1,
                SyncUpdate {
                    update_id: 1,
                    pts: 5,
                    pts_count: 1,
                    update_type: UpdateType::NewMessage,
                    timestamp: 1000,
                    payload: vec![],
                },
            );
            pending.insert(
                2,
                SyncUpdate {
                    update_id: 2,
                    pts: 12,
                    pts_count: 2,
                    update_type: UpdateType::NewMessage,
                    timestamp: 2000,
                    payload: vec![],
                },
            );
        }

        let full = manager.sync(SyncType::Incremental).await.unwrap();
        assert_eq!(full.updates.len(), 2);
        assert_eq!(full.pts, 12);
        assert_eq!(full.next_seq, 3);
        assert_eq!(full.pts_count, 3);

        let delta = manager.delta_sync(10).await.unwrap();
        assert_eq!(delta.updates.len(), 1);
        assert_eq!(delta.updates[0].update_id, 2);
        assert_eq!(delta.pts, 12);

        let state_after_delta = manager.get_sync_state().await;
        assert_eq!(state_after_delta.last_confirmed_pts, 12);
        assert_eq!(state_after_delta.last_update_id, 2);
    }

    #[tokio::test]
    async fn test_apply_updates() {
        let mut manager = create_test_sync_manager();

        let message = Message {
            id: 1,
            from_user: 100,
            to_user: 200,
            content: "Test message".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };

        let update = SyncUpdate {
            update_id: 1,
            pts: 1,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: crate::time::utc_now().timestamp_millis(),
            payload: serde_json::to_vec(&message).unwrap(),
        };

        let applied = manager.apply_updates(vec![update]).await.unwrap();

        assert_eq!(applied, 1);

        let stats = manager.get_stats().await;
        assert_eq!(stats.total_updates_received, 1);
        assert_eq!(stats.total_updates_applied, 1);
    }

    #[tokio::test]
    async fn test_conflict_resolution_server_wins() {
        let storage = Arc::new(InMemoryStorageManager::new(
            crate::storage_manager::StorageConfig::default(),
        ));

        let mut config = SyncConfig::default();
        config.conflict_resolution = ConflictResolutionStrategy::ServerWins;

        let manager = DefaultSyncManager::new(storage, config, None);

        let local_update = SyncUpdate {
            update_id: 1,
            pts: 1,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: 1000,
            payload: vec![1, 2, 3],
        };

        let remote_update = SyncUpdate {
            update_id: 1,
            pts: 1,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: 2000,
            payload: vec![4, 5, 6],
        };

        let resolved = manager
            .resolve_conflict(&local_update, &remote_update)
            .await
            .unwrap();

        assert_eq!(resolved.payload, vec![4, 5, 6]); // Server wins
    }

    #[tokio::test]
    async fn test_conflict_resolution_timestamp_wins() {
        let storage = Arc::new(InMemoryStorageManager::new(
            crate::storage_manager::StorageConfig::default(),
        ));

        let mut config = SyncConfig::default();
        config.conflict_resolution = ConflictResolutionStrategy::TimestampWins;

        let manager = DefaultSyncManager::new(storage, config, None);

        let local_update = SyncUpdate {
            update_id: 1,
            pts: 1,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: 2000,
            payload: vec![1, 2, 3],
        };

        let remote_update = SyncUpdate {
            update_id: 1,
            pts: 1,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: 1000,
            payload: vec![4, 5, 6],
        };

        let resolved = manager
            .resolve_conflict(&local_update, &remote_update)
            .await
            .unwrap();

        assert_eq!(resolved.payload, vec![1, 2, 3]); // Local wins (newer timestamp)
    }

    #[tokio::test]
    async fn test_gap_detection() {
        let manager = create_test_sync_manager();

        // Add some updates with gaps
        {
            let mut pending = manager.pending_updates.write().await;
            pending.insert(
                1,
                SyncUpdate {
                    update_id: 1,
                    pts: 1,
                    pts_count: 1,
                    update_type: UpdateType::NewMessage,
                    timestamp: 1000,
                    payload: vec![],
                },
            );
            pending.insert(
                5,
                SyncUpdate {
                    update_id: 5,
                    pts: 5,
                    pts_count: 1,
                    update_type: UpdateType::NewMessage,
                    timestamp: 5000,
                    payload: vec![],
                },
            );
        }

        let gaps = manager.detect_gaps().await.unwrap();

        assert_eq!(gaps.len(), 3); // Missing 2, 3, 4
        assert_eq!(gaps, vec![2, 3, 4]);
    }

    #[tokio::test]
    async fn test_sync_stats() {
        let mut manager = create_test_sync_manager();

        // Perform multiple syncs
        manager.sync(SyncType::Full).await.unwrap();
        manager.sync(SyncType::Incremental).await.unwrap();

        let stats = manager.get_stats().await;

        assert_eq!(stats.total_syncs, 2);
        assert_eq!(stats.successful_syncs, 2);
        assert_eq!(stats.failed_syncs, 0);
        assert!(stats.last_sync_timestamp > 0);
    }
}
