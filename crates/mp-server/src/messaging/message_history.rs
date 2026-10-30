#![allow(dead_code)]

//! Message History Retrieval Implementation
//!
//! This module implements efficient message history queries with chronological ordering,
//! proper decryption, pagination, and lazy loading capabilities.
//!
//! Requirements: 8.2 - Message history retrieval with chronological ordering and decryption

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::errors::{AppError, ErrorCode};
use crate::repository::entities::MessageEntity;
use crate::repository::traits::{MessageRepository, Pagination};

/// Message history query parameters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageHistoryQuery {
    /// User ID to retrieve history for
    pub user_id: i64,
    /// Conversation partner ID (optional, for direct messages)
    pub conversation_with: Option<i64>,
    /// Start timestamp for filtering (optional)
    pub start_time: Option<DateTime<Utc>>,
    /// End timestamp for filtering (optional)
    pub end_time: Option<DateTime<Utc>>,
    /// Maximum number of messages to retrieve
    pub limit: usize,
    /// Offset for pagination
    pub offset: usize,
    /// Whether to include encrypted content (default: false)
    pub include_encrypted: bool,
}

impl Default for MessageHistoryQuery {
    fn default() -> Self {
        Self {
            user_id: 0,
            conversation_with: None,
            start_time: None,
            end_time: None,
            limit: 50,
            offset: 0,
            include_encrypted: false,
        }
    }
}

/// Decrypted message for history display
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryMessage {
    pub id: Uuid,
    pub sender_id: i64,
    pub content: String,
    pub message_type: String,
    pub timestamp: DateTime<Utc>,
    pub is_encrypted: bool,
    pub metadata: Option<serde_json::Value>,
}

impl From<MessageEntity> for HistoryMessage {
    fn from(entity: MessageEntity) -> Self {
        Self {
            id: entity.id,
            sender_id: entity.sender_id,
            content: entity.content,
            message_type: entity.message_type,
            timestamp: entity.created_at,
            is_encrypted: false, // Will be updated during decryption
            metadata: entity.metadata,
        }
    }
}

/// Message history result with pagination info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageHistoryResult {
    pub messages: Vec<HistoryMessage>,
    pub total_count: i64,
    pub has_more: bool,
    pub next_offset: Option<usize>,
}

/// Trait for message decryption
#[async_trait]
pub trait MessageDecryptor: Send + Sync {
    /// Decrypt a message using im-protocol's decryption capabilities
    async fn decrypt_message(
        &self,
        encrypted_content: &str,
        user_id: i64,
    ) -> Result<String, AppError>;

    /// Check if content is encrypted
    fn is_encrypted(&self, content: &str) -> bool;
}

/// Mock decryptor for testing
pub struct MockDecryptor;

#[async_trait]
impl MessageDecryptor for MockDecryptor {
    async fn decrypt_message(
        &self,
        encrypted_content: &str,
        _user_id: i64,
    ) -> Result<String, AppError> {
        // Simple mock: if content starts with "encrypted:", remove the prefix
        if encrypted_content.starts_with("encrypted:") {
            Ok(encrypted_content
                .strip_prefix("encrypted:")
                .unwrap_or(encrypted_content)
                .to_string())
        } else {
            Ok(encrypted_content.to_string())
        }
    }

    fn is_encrypted(&self, content: &str) -> bool {
        content.starts_with("encrypted:")
    }
}

/// Message history manager
pub struct MessageHistoryManager {
    pub repository: Arc<dyn MessageRepository>,
    decryptor: Arc<dyn MessageDecryptor>,
}

impl MessageHistoryManager {
    /// Create a new message history manager
    pub fn new(
        repository: Arc<dyn MessageRepository>,
        decryptor: Arc<dyn MessageDecryptor>,
    ) -> Self {
        Self {
            repository,
            decryptor,
        }
    }

    /// Retrieve message history with efficient querying and proper decryption
    pub async fn get_message_history(
        &self,
        query: MessageHistoryQuery,
    ) -> Result<MessageHistoryResult, AppError> {
        // Create pagination parameters
        let pagination =
            Pagination::new((query.offset / query.limit + 1) as u32, query.limit as u32);

        // Query messages from repository
        let paged_result = self
            .repository
            .find_by_user(query.user_id, pagination)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        // Filters below can remove every repository item in the current page,
        // so pagination progress must be based on raw consumed rows.
        let consumed_count = paged_result.items.len();

        // Convert to history messages and decrypt if needed
        let mut history_messages = Vec::new();
        for entity in paged_result.items {
            let mut history_msg = HistoryMessage::from(entity);

            // Apply conversation filter if specified
            if let Some(conversation_with) = query.conversation_with {
                if history_msg.sender_id != conversation_with
                    && history_msg.sender_id != query.user_id
                {
                    continue;
                }
            }

            // Apply time filters if specified
            if let Some(start_time) = query.start_time {
                if history_msg.timestamp < start_time {
                    continue;
                }
            }
            if let Some(end_time) = query.end_time {
                if history_msg.timestamp > end_time {
                    continue;
                }
            }

            // Decrypt message if encrypted and requested
            if self.decryptor.is_encrypted(&history_msg.content) {
                history_msg.is_encrypted = true;
                if !query.include_encrypted {
                    match self
                        .decryptor
                        .decrypt_message(&history_msg.content, query.user_id)
                        .await
                    {
                        Ok(decrypted) => {
                            history_msg.content = decrypted;
                        }
                        Err(e) => {
                            tracing::warn!("Failed to decrypt message {}: {}", history_msg.id, e);
                            history_msg.content = "[Decryption failed]".to_string();
                        }
                    }
                }
            }

            history_messages.push(history_msg);
        }

        // Sort messages chronologically (newest first for chat history)
        history_messages.sort_by_key(|item| std::cmp::Reverse(item.timestamp));

        // Calculate pagination info
        let consumed_offset = query.offset.saturating_add(consumed_count);
        let has_more = consumed_offset < paged_result.total as usize;
        let next_offset = if has_more {
            Some(consumed_offset)
        } else {
            None
        };

        Ok(MessageHistoryResult {
            messages: history_messages,
            total_count: paged_result.total,
            has_more,
            next_offset,
        })
    }

    /// Get conversation history between two users
    pub async fn get_conversation_history(
        &self,
        user_id: i64,
        other_user_id: i64,
        limit: usize,
        offset: usize,
    ) -> Result<MessageHistoryResult, AppError> {
        let query = MessageHistoryQuery {
            user_id,
            conversation_with: Some(other_user_id),
            limit,
            offset,
            ..Default::default()
        };

        self.get_message_history(query).await
    }

    /// Get recent messages for a user (lazy loading support)
    pub async fn get_recent_messages(
        &self,
        user_id: i64,
        limit: usize,
    ) -> Result<Vec<HistoryMessage>, AppError> {
        let query = MessageHistoryQuery {
            user_id,
            limit,
            offset: 0,
            ..Default::default()
        };

        let result = self.get_message_history(query).await?;
        Ok(result.messages)
    }

    /// Search messages by content (basic implementation)
    pub async fn search_messages(
        &self,
        user_id: i64,
        search_term: &str,
        limit: usize,
    ) -> Result<Vec<HistoryMessage>, AppError> {
        // Get recent messages and filter by search term
        let recent_messages = self.get_recent_messages(user_id, limit * 2).await?;

        let filtered_messages: Vec<HistoryMessage> = recent_messages
            .into_iter()
            .filter(|msg| {
                msg.content
                    .to_lowercase()
                    .contains(&search_term.to_lowercase())
            })
            .take(limit)
            .collect();

        Ok(filtered_messages)
    }

    /// Get message statistics for a user
    pub async fn get_message_stats(&self, user_id: i64) -> Result<MessageStats, AppError> {
        // This is a simplified implementation
        // In a real system, you'd have dedicated statistics queries
        let recent_messages = self.get_recent_messages(user_id, 1000).await?;

        let total_messages = recent_messages.len();
        let encrypted_messages = recent_messages.iter().filter(|m| m.is_encrypted).count();
        let conversations = recent_messages
            .iter()
            .map(|m| m.sender_id)
            .collect::<std::collections::HashSet<_>>()
            .len();

        Ok(MessageStats {
            total_messages,
            encrypted_messages,
            active_conversations: conversations,
            last_message_time: recent_messages.first().map(|m| m.timestamp),
        })
    }
}

/// Message statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageStats {
    pub total_messages: usize,
    pub encrypted_messages: usize,
    pub active_conversations: usize,
    pub last_message_time: Option<DateTime<Utc>>,
}

#[cfg(test)]
#[allow(unused_imports)]
mod tests {
    use super::*;
    use crate::repository::entities::NewMessageEntity;
    use crate::repository::mock_message_repository::MockMessageRepository;
    use crate::repository::traits::MessageRepository;
    use std::sync::Arc;

    async fn create_test_manager() -> MessageHistoryManager {
        let repository = Arc::new(MockMessageRepository::new());
        let decryptor = Arc::new(MockDecryptor);
        MessageHistoryManager::new(repository, decryptor)
    }

    #[tokio::test]
    async fn test_get_message_history() {
        let manager = create_test_manager().await;
        let user_id = 1001i64;

        // Test message history retrieval
        let query = MessageHistoryQuery {
            user_id,
            limit: 10,
            offset: 0,
            ..Default::default()
        };

        let result = manager.get_message_history(query).await.unwrap();

        assert_eq!(result.messages.len(), 0);
        assert_eq!(result.total_count, 0);
    }

    #[tokio::test]
    async fn test_conversation_history() {
        let manager = create_test_manager().await;
        let user_id = 1002i64;
        let other_user_id = 1003i64;

        let result = manager
            .get_conversation_history(user_id, other_user_id, 10, 0)
            .await
            .unwrap();

        // Should return empty result for new conversation
        assert_eq!(result.messages.len(), 0);
        assert_eq!(result.total_count, 0);
        assert!(!result.has_more);
    }

    #[tokio::test]
    async fn test_message_stats() {
        let manager = create_test_manager().await;
        let user_id = 1004i64;

        let stats = manager.get_message_stats(user_id).await.unwrap();

        assert_eq!(stats.total_messages, 0);
        assert!(stats.last_message_time.is_none());
    }
}
