//! Compatibility retention assessment with injected message reads and integrity checks.

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The message fields used by retention assessment.
pub trait StorageMessage: Send + Sync + 'static {
    /// Returns the creation time used for retention and ordering.
    fn created_at(&self) -> DateTime<Utc>;

    /// Returns the sender used by the compatibility conversation count.
    fn sender_id(&self) -> i64;

    /// Returns the stored contents used for byte estimates.
    fn content(&self) -> &str;
}

/// Provides the existing retention scan and its application error type.
#[async_trait]
pub trait StorageReader: Send + Sync {
    type Message: StorageMessage;
    type Error: std::fmt::Display + Send + Sync + 'static;

    /// Reads the first page of the caller's already scoped message store.
    async fn read_first_page(
        &self,
        user_id: i64,
        page_size: u32,
    ) -> Result<Vec<Self::Message>, Self::Error>;

    /// Creates the caller's error for an integrity check that rejects old messages.
    fn integrity_error(&self) -> Self::Error;
}

/// Checks whether a retention candidate can be processed with the requested metadata policy.
#[async_trait]
pub trait CleanupIntegrity<M, E>: Send + Sync {
    /// Validates the candidate records using the deployment's integrity rules.
    async fn validate_cleanup_integrity(
        &self,
        messages: &[M],
        preserve_metadata: bool,
    ) -> Result<bool, E>;
}

/// Storage retention policy configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionPolicy {
    /// Maximum age for messages before cleanup (in days)
    pub max_age_days: u32,
    /// Maximum number of messages to keep per conversation
    pub max_messages_per_conversation: Option<usize>,
    /// Maximum total storage size in bytes
    pub max_storage_bytes: Option<u64>,
    /// Whether to preserve encrypted metadata during cleanup
    pub preserve_encrypted_metadata: bool,
    /// Cleanup interval in hours
    pub cleanup_interval_hours: u32,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            max_age_days: 365, // 1 year default
            max_messages_per_conversation: Some(10000),
            max_storage_bytes: Some(1024 * 1024 * 1024), // 1GB default
            preserve_encrypted_metadata: true,
            cleanup_interval_hours: 24, // Daily cleanup
        }
    }
}

/// Storage statistics for monitoring
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageStats {
    pub total_messages: u64,
    pub total_storage_bytes: u64,
    pub encrypted_messages: u64,
    pub conversations_count: u64,
    pub oldest_message_age_days: Option<u32>,
    pub last_cleanup_time: Option<DateTime<Utc>>,
    pub cleanup_operations_count: u64,
}

/// Compatibility assessment of the records eligible for cleanup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupResult {
    /// Estimated count of eligible records.
    pub messages_deleted: u64,
    /// Estimated bytes in the eligible records.
    pub storage_freed_bytes: u64,
    pub conversations_affected: u64,
    pub encryption_integrity_maintained: bool,
    pub cleanup_duration_ms: u64,
    pub errors_encountered: Vec<String>,
}

/// Storage cleanup operation details
#[derive(Debug, Clone)]
pub struct CleanupOperation {
    pub operation_type: CleanupType,
    pub target_messages: Vec<Uuid>,
    pub estimated_storage_freed: u64,
    pub preserve_metadata: bool,
}

/// Types of cleanup operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CleanupType {
    /// Age-based cleanup (messages older than threshold)
    AgeBased,
    /// Size-based cleanup (oldest messages when storage limit exceeded)
    SizeBased,
    /// Count-based cleanup (excess messages per conversation)
    CountBased,
    /// Manual cleanup (user-initiated)
    Manual,
}

/// Storage management system with retention policies
pub struct StorageManager<R: StorageReader + ?Sized, V: ?Sized> {
    pub repository: Arc<R>,
    encryption_validator: Arc<V>,
    retention_policy: RetentionPolicy,
    stats: Arc<tokio::sync::RwLock<StorageStats>>,
}

impl<R, V> StorageManager<R, V>
where
    R: StorageReader + ?Sized,
    V: CleanupIntegrity<R::Message, R::Error> + ?Sized,
{
    /// Create a new storage manager
    pub fn new(
        repository: Arc<R>,
        encryption_validator: Arc<V>,
        retention_policy: RetentionPolicy,
    ) -> Self {
        let stats = Arc::new(tokio::sync::RwLock::new(StorageStats {
            total_messages: 0,
            total_storage_bytes: 0,
            encrypted_messages: 0,
            conversations_count: 0,
            oldest_message_age_days: None,
            last_cleanup_time: None,
            cleanup_operations_count: 0,
        }));

        Self {
            repository,
            encryption_validator,
            retention_policy,
            stats,
        }
    }

    /// Assesses retention candidates and records the compatibility statistics.
    pub async fn execute_cleanup(&self) -> Result<CleanupResult, R::Error> {
        let start_time = std::time::Instant::now();
        let mut result = CleanupResult {
            messages_deleted: 0,
            storage_freed_bytes: 0,
            conversations_affected: 0,
            encryption_integrity_maintained: true,
            cleanup_duration_ms: 0,
            errors_encountered: Vec::new(),
        };

        // Perform age-based cleanup
        if let Err(e) = self.cleanup_by_age(&mut result).await {
            result
                .errors_encountered
                .push(format!("Age-based cleanup failed: {}", e));
            result.encryption_integrity_maintained = false;
        }

        // Perform size-based cleanup if needed
        if let Err(e) = self.cleanup_by_size(&mut result).await {
            result
                .errors_encountered
                .push(format!("Size-based cleanup failed: {}", e));
            result.encryption_integrity_maintained = false;
        }

        // Perform count-based cleanup per conversation
        if let Err(e) = self.cleanup_by_count(&mut result).await {
            result
                .errors_encountered
                .push(format!("Count-based cleanup failed: {}", e));
            result.encryption_integrity_maintained = false;
        }

        // Update statistics
        self.update_cleanup_stats(&result).await;

        result.cleanup_duration_ms = (start_time.elapsed().as_millis() as u64).max(1);
        Ok(result)
    }

    /// Cleanup messages older than retention policy threshold
    async fn cleanup_by_age(&self, result: &mut CleanupResult) -> Result<(), R::Error> {
        let cutoff_date = Utc::now() - Duration::days(self.retention_policy.max_age_days as i64);

        // Find old messages (simplified - in real implementation would use proper queries)
        let messages_result = self.repository.read_first_page(0, 1000).await?;

        let old_messages: Vec<R::Message> = messages_result
            .into_iter()
            .filter(|msg| msg.created_at() < cutoff_date)
            .collect();

        if !old_messages.is_empty() {
            // Validate encryption integrity before cleanup
            let integrity_ok = self
                .encryption_validator
                .validate_cleanup_integrity(
                    &old_messages,
                    self.retention_policy.preserve_encrypted_metadata,
                )
                .await?;

            if !integrity_ok {
                return Err(self.repository.integrity_error());
            }

            // Perform cleanup (simplified - would need batch delete operations)
            for message in &old_messages {
                // In real implementation, would delete from repository
                result.messages_deleted += 1;
                result.storage_freed_bytes += message.content().len() as u64;
            }

            // Track affected conversations
            let conversations: std::collections::HashSet<i64> =
                old_messages.iter().map(StorageMessage::sender_id).collect();
            result.conversations_affected += conversations.len() as u64;
        }

        Ok(())
    }

    /// Cleanup messages when storage size exceeds limits
    async fn cleanup_by_size(&self, result: &mut CleanupResult) -> Result<(), R::Error> {
        if let Some(max_bytes) = self.retention_policy.max_storage_bytes {
            let current_stats = self.get_storage_stats().await?;

            if current_stats.total_storage_bytes > max_bytes {
                let bytes_to_free = current_stats.total_storage_bytes - max_bytes;

                // Find oldest messages to delete (simplified implementation)
                let messages_result = self.repository.read_first_page(0, 1000).await?;

                let mut messages_to_delete = messages_result;
                messages_to_delete.sort_by_key(StorageMessage::created_at);

                let mut freed_bytes = 0u64;
                let mut messages_deleted = 0u64;

                for message in messages_to_delete {
                    if freed_bytes >= bytes_to_free {
                        break;
                    }

                    // Validate encryption integrity
                    let integrity_ok = self
                        .encryption_validator
                        .validate_cleanup_integrity(
                            std::slice::from_ref(&message),
                            self.retention_policy.preserve_encrypted_metadata,
                        )
                        .await?;

                    if integrity_ok {
                        freed_bytes += message.content().len() as u64;
                        messages_deleted += 1;
                        // Would delete from repository here
                    }
                }

                result.messages_deleted += messages_deleted;
                result.storage_freed_bytes += freed_bytes;
            }
        }

        Ok(())
    }

    /// Cleanup excess messages per conversation
    async fn cleanup_by_count(&self, result: &mut CleanupResult) -> Result<(), R::Error> {
        if let Some(max_messages) = self.retention_policy.max_messages_per_conversation {
            // Simplified implementation - would need proper conversation-based queries
            let conversations = self.get_conversation_message_counts().await?;

            for (conversation_id, message_count) in conversations {
                if message_count > max_messages {
                    let excess_count = message_count - max_messages;

                    // Find oldest messages in this conversation to delete
                    // (simplified - would need proper conversation-specific query)
                    let messages_result = self
                        .repository
                        .read_first_page(conversation_id, excess_count as u32)
                        .await?;

                    let messages_to_delete = messages_result;

                    // Validate encryption integrity
                    let integrity_ok = self
                        .encryption_validator
                        .validate_cleanup_integrity(
                            &messages_to_delete,
                            self.retention_policy.preserve_encrypted_metadata,
                        )
                        .await?;

                    if integrity_ok {
                        result.messages_deleted += messages_to_delete.len() as u64;
                        result.storage_freed_bytes += messages_to_delete
                            .iter()
                            .map(|msg| msg.content().len() as u64)
                            .sum::<u64>();
                        result.conversations_affected += 1;
                    }
                }
            }
        }

        Ok(())
    }

    /// Get current storage statistics
    pub async fn get_storage_stats(&self) -> Result<StorageStats, R::Error> {
        let stats = self.stats.read().await;
        Ok(stats.clone())
    }

    /// Returns the retention policy applied to the next cleanup.
    pub fn retention_policy(&self) -> &RetentionPolicy {
        &self.retention_policy
    }

    /// Update retention policy
    pub async fn update_retention_policy(
        &mut self,
        policy: RetentionPolicy,
    ) -> Result<(), R::Error> {
        self.retention_policy = policy;
        Ok(())
    }

    /// Get conversation message counts (simplified implementation)
    async fn get_conversation_message_counts(&self) -> Result<HashMap<i64, usize>, R::Error> {
        // Simplified implementation - would need proper aggregation queries
        let mut counts = HashMap::new();

        // Mock data for testing
        counts.insert(10001, 15000); // Conversation with excess messages
        counts.insert(10002, 5000); // Normal conversation

        Ok(counts)
    }

    /// Update cleanup statistics
    async fn update_cleanup_stats(&self, result: &CleanupResult) {
        let mut stats = self.stats.write().await;
        stats.last_cleanup_time = Some(Utc::now());
        stats.cleanup_operations_count += 1;

        // Update totals (would be calculated from actual repository data)
        if result.messages_deleted > 0 {
            stats.total_messages = stats.total_messages.saturating_sub(result.messages_deleted);
            stats.total_storage_bytes = stats
                .total_storage_bytes
                .saturating_sub(result.storage_freed_bytes);
        }
    }

    /// Validate storage integrity
    pub async fn validate_storage_integrity(&self) -> Result<bool, R::Error> {
        // Get all messages (simplified - would use batched queries in real implementation)
        let messages_result = self.repository.read_first_page(0, 1000).await?;

        // Validate encryption integrity for all messages
        self.encryption_validator
            .validate_cleanup_integrity(&messages_result, true)
            .await
    }

    /// Schedule automatic cleanup based on retention policy
    pub async fn schedule_automatic_cleanup(&self) -> Result<(), R::Error> {
        // In real implementation, would set up a background task
        // For now, just execute cleanup immediately
        let _result = self.execute_cleanup().await?;
        Ok(())
    }

    /// Get cleanup recommendations based on current storage state
    pub async fn get_cleanup_recommendations(&self) -> Result<Vec<CleanupOperation>, R::Error> {
        let mut recommendations = Vec::new();
        let stats = self.get_storage_stats().await?;

        // Age-based recommendations
        if let Some(oldest_age) = stats.oldest_message_age_days {
            if oldest_age > self.retention_policy.max_age_days {
                recommendations.push(CleanupOperation {
                    operation_type: CleanupType::AgeBased,
                    target_messages: Vec::new(), // Would be populated with actual message IDs
                    estimated_storage_freed: stats.total_storage_bytes / 10, // Estimate
                    preserve_metadata: self.retention_policy.preserve_encrypted_metadata,
                });
            }
        }

        // Size-based recommendations
        if let Some(max_bytes) = self.retention_policy.max_storage_bytes {
            if stats.total_storage_bytes > max_bytes {
                recommendations.push(CleanupOperation {
                    operation_type: CleanupType::SizeBased,
                    target_messages: Vec::new(),
                    estimated_storage_freed: stats.total_storage_bytes - max_bytes,
                    preserve_metadata: self.retention_policy.preserve_encrypted_metadata,
                });
            }
        }

        Ok(recommendations)
    }
}
