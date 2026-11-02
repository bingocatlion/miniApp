//! Cross-Device Synchronization Example
//!
//! This example demonstrates how to use the SyncManager for cross-device synchronization
//! using im-protocol's Message_Sync mechanisms.
//!
//! Requirements validated:
//! - 4.4: Device synchronization uses im-protocol's Message_Sync mechanisms
//! - 6.3: Devices coming online synchronize pending messages
//! - 8.3: Message history synchronization uses im-protocol's sync protocols

#[cfg(not(target_arch = "wasm32"))]
use mp_sdk_core::{
    messaging_client::{ClientDeviceInfo, Message},
    storage_manager::{
        InMemoryStorageManager, StorageConfig, StorageManager as StorageManagerTrait,
    },
    sync_manager::{
        ConflictResolutionStrategy, DefaultSyncManager, SyncConfig, SyncManager, SyncType,
        SyncUpdate, UpdateType,
    },
};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("=== Cross-Device Synchronization Example ===\n");

    // 1. Create storage manager
    println!("1. Creating storage manager...");
    let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));

    // 2. Configure synchronization
    println!("2. Configuring synchronization...");
    let sync_config = SyncConfig {
        auto_sync: true,
        sync_interval_ms: 30000,
        batch_size: 100,
        enable_delta_sync: true,
        conflict_resolution: ConflictResolutionStrategy::TimestampWins,
    };

    // 3. Create device info
    let device_info = Some(ClientDeviceInfo {
        device_id: 12345,
        user_id: 100,
        device_name: "Example Device".to_string(),
        platform: "Native".to_string(),
        is_active: true,
        last_seen: chrono::Utc::now().timestamp_millis(),
    });

    // 4. Create sync manager
    println!("3. Creating sync manager...");
    let mut sync_manager = DefaultSyncManager::new(storage.clone(), sync_config, device_info);

    // 5. Perform full synchronization
    println!("\n4. Performing full synchronization...");
    let sync_response = sync_manager.sync(SyncType::Full).await?;
    println!(
        "   - Sync completed: {} updates received",
        sync_response.updates.len()
    );
    println!("   - Current PTS: {}", sync_response.pts);
    println!("   - Is finished: {}", sync_response.is_finished);

    // 6. Check sync state
    println!("\n5. Checking sync state...");
    let sync_state = sync_manager.get_sync_state().await;
    println!("   - Device ID: {}", sync_state.device_id);
    println!("   - Last confirmed PTS: {}", sync_state.last_confirmed_pts);
    println!("   - Last update ID: {}", sync_state.last_update_id);
    println!("   - Is syncing: {}", sync_state.is_syncing);

    // 7. Simulate receiving updates
    println!("\n6. Simulating received updates...");
    let message1 = Message {
        id: 1,
        from_user: 200,
        to_user: 100,
        content: "Hello from device 2!".to_string(),
        timestamp: chrono::Utc::now().timestamp_millis(),
        message_type: 1,
        is_read: false,
    };

    let message2 = Message {
        id: 2,
        from_user: 200,
        to_user: 100,
        content: "How are you?".to_string(),
        timestamp: chrono::Utc::now().timestamp_millis() + 1000,
        message_type: 1,
        is_read: false,
    };

    let updates = vec![
        SyncUpdate {
            update_id: 1,
            pts: 1,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: message1.timestamp,
            payload: serde_json::to_vec(&message1)?,
        },
        SyncUpdate {
            update_id: 2,
            pts: 2,
            pts_count: 1,
            update_type: UpdateType::NewMessage,
            timestamp: message2.timestamp,
            payload: serde_json::to_vec(&message2)?,
        },
    ];

    // 8. Apply updates
    println!("7. Applying {} updates...", updates.len());
    let applied_count = sync_manager.apply_updates(updates).await?;
    println!("   - Successfully applied {} updates", applied_count);

    // 9. Verify messages were stored
    println!("\n8. Verifying stored messages...");
    let messages = storage.load_messages(100, 10).await?;
    println!("   - Found {} messages in storage", messages.len());
    for msg in &messages {
        println!("   - Message {}: {}", msg.id, msg.content);
    }

    // 10. Perform delta synchronization
    println!("\n9. Performing delta synchronization...");
    let delta_response = sync_manager.delta_sync(2).await?;
    println!("   - Delta sync completed");
    println!("   - New PTS: {}", delta_response.pts);

    // 11. Check for gaps
    println!("\n10. Checking for gaps in update sequence...");
    let gaps = sync_manager.detect_gaps().await?;
    if gaps.is_empty() {
        println!("   - No gaps detected");
    } else {
        println!("   - Found {} gaps: {:?}", gaps.len(), gaps);
    }

    // 12. Get synchronization statistics
    println!("\n11. Synchronization statistics:");
    let stats = sync_manager.get_stats().await;
    println!("   - Total syncs: {}", stats.total_syncs);
    println!("   - Successful syncs: {}", stats.successful_syncs);
    println!("   - Failed syncs: {}", stats.failed_syncs);
    println!(
        "   - Total updates received: {}",
        stats.total_updates_received
    );
    println!(
        "   - Total updates applied: {}",
        stats.total_updates_applied
    );
    println!("   - Conflicts resolved: {}", stats.conflicts_resolved);
    println!(
        "   - Average sync duration: {}ms",
        stats.avg_sync_duration_ms
    );

    // 13. Demonstrate conflict resolution
    println!("\n12. Demonstrating conflict resolution...");
    let local_update = SyncUpdate {
        update_id: 3,
        pts: 3,
        pts_count: 1,
        update_type: UpdateType::EditMessage,
        timestamp: 1000,
        payload: vec![1, 2, 3],
    };

    let remote_update = SyncUpdate {
        update_id: 3,
        pts: 3,
        pts_count: 1,
        update_type: UpdateType::EditMessage,
        timestamp: 2000,
        payload: vec![4, 5, 6],
    };

    let resolved = sync_manager
        .resolve_conflict(&local_update, &remote_update)
        .await?;
    println!("   - Conflict resolved using TimestampWins strategy");
    println!("   - Winner timestamp: {}", resolved.timestamp);

    println!("\n=== Synchronization Example Complete ===");

    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {}
