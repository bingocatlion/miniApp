//! Mock Message Repository for Testing
//!
//! Provides a mock implementation of MessageRepository for testing offline message handling

use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use super::entities::{
    merge_message_metadata, message_content_read_metadata_patch, HistoryDeleteScope, MessageEntity,
    NewMessageEntity,
};
use super::error::RepositoryError;
use super::traits::{MessageRepository, PagedResult, Pagination};
use crate::messaging::offline_handler::OfflineMessage;

/// Mock implementation of MessageRepository for testing
pub struct MockMessageRepository {
    /// In-memory storage for regular messages
    messages: Arc<Mutex<HashMap<Uuid, MessageEntity>>>,

    /// In-memory storage for offline messages
    offline_messages: Arc<Mutex<HashMap<Uuid, OfflineMessage>>>,

    /// Counter for generating message IDs
    next_id: Arc<Mutex<i64>>,
}

impl MockMessageRepository {
    /// Creates a new mock message repository
    pub fn new() -> Self {
        Self {
            messages: Arc::new(Mutex::new(HashMap::new())),
            offline_messages: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(Mutex::new(1)),
        }
    }

    /// Gets the next available ID
    fn get_next_id(&self) -> i64 {
        let mut counter = self.next_id.lock().unwrap();
        let id = *counter;
        *counter += 1;
        id
    }

    fn protocol_message_id(message: &MessageEntity) -> Option<i32> {
        message.protocol_message_id
    }
}

impl Default for MockMessageRepository {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl MessageRepository for MockMessageRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<MessageEntity>, RepositoryError> {
        let messages = self.messages.lock().unwrap();
        Ok(messages.get(&id).cloned())
    }

    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError> {
        let id = message.id;

        let entity = MessageEntity {
            id,
            app_id: message.app_id,
            protocol_message_id: message.normalized_protocol_message_id(),
            sender_id: message.sender_id,
            message_type: message.message_type,
            target_type: message.target_type,
            target_id: message.target_id,
            content: message.content,
            metadata: message.metadata,
            created_at: chrono::Utc::now(),
        };

        let mut messages = self.messages.lock().unwrap();
        messages.insert(id, entity.clone());

        Ok(entity)
    }

    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
        let messages = self.messages.lock().unwrap();
        let user_id_str = user_id.to_string();

        let user_messages: Vec<MessageEntity> = messages
            .values()
            .filter(|msg| msg.sender_id == user_id || msg.target_id == Some(user_id_str.clone()))
            .cloned()
            .collect();

        let total = user_messages.len() as i64;
        let offset = pagination.offset() as usize;
        let limit = pagination.page_size as usize;

        let items = if offset < user_messages.len() {
            user_messages.into_iter().skip(offset).take(limit).collect()
        } else {
            vec![]
        };

        Ok(PagedResult::new(items, total, &pagination))
    }

    async fn find_latest_by_target(
        &self,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut items = self
            .messages
            .lock()
            .unwrap()
            .values()
            .filter(|message| {
                message.target_type.eq_ignore_ascii_case(target_type)
                    && message.target_id.as_deref() == Some(target_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        items.truncate(limit as usize);
        Ok(items)
    }

    async fn find_latest_by_target_for_app(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut items = self
            .messages
            .lock()
            .unwrap()
            .values()
            .filter(|message| {
                message.app_id == app_id
                    && message.target_type.eq_ignore_ascii_case(target_type)
                    && message.target_id.as_deref() == Some(target_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        items.truncate(limit as usize);
        Ok(items)
    }

    async fn mark_as_read(&self, _message_id: Uuid, _user_id: i64) -> Result<(), RepositoryError> {
        // Note: The current MessageEntity doesn't have an is_read field
        // This is a placeholder implementation
        let _messages = self.messages.lock().unwrap();
        // In a real implementation, you would update the message status
        Ok(())
    }

    async fn find_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        let ids = protocol_message_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        let mut items = self
            .messages
            .lock()
            .unwrap()
            .values()
            .filter(|message| {
                message.app_id == app_id
                    && Self::protocol_message_id(message)
                        .map(|id| ids.contains(&id))
                        .unwrap_or(false)
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        Ok(items)
    }

    async fn delete_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<usize, RepositoryError> {
        let ids = protocol_message_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        let mut messages = self.messages.lock().unwrap();
        let before = messages.len();
        messages.retain(|_, message| {
            !(message.app_id == app_id
                && Self::protocol_message_id(message)
                    .map(|id| ids.contains(&id))
                    .unwrap_or(false))
        });
        Ok(before.saturating_sub(messages.len()))
    }

    /// Removes only selected UUIDs under the in-memory repository's write lock.
    async fn delete_selected_messages(
        &self,
        app_id: i64,
        storage_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, RepositoryError> {
        let mut messages = self.messages.lock().unwrap();
        let mut removed = Vec::new();
        for id in storage_ids {
            if messages
                .get(id)
                .is_some_and(|message| message.app_id == app_id)
            {
                messages.remove(id);
                removed.push(*id);
            }
        }
        Ok(removed)
    }

    async fn delete_history(
        &self,
        scope: HistoryDeleteScope,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let mut messages = self.messages.lock().unwrap();
        let mut deleted = messages
            .values()
            .filter(|message| {
                message.app_id == scope.app_id
                    && history_scope_matches(message, &scope)
                    && scope
                        .sender_id
                        .is_none_or(|sender_id| message.sender_id == sender_id)
                    && message
                        .protocol_message_id
                        .is_some_and(|id| id <= scope.max_protocol_message_id)
                    && scope
                        .min_timestamp
                        .is_none_or(|min| message.created_at.timestamp() >= min)
                    && scope
                        .max_timestamp
                        .is_none_or(|max| message.created_at.timestamp() <= max)
            })
            .cloned()
            .collect::<Vec<_>>();
        deleted.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        for message in &deleted {
            messages.remove(&message.id);
        }
        Ok(deleted)
    }

    async fn merge_metadata_by_protocol_message_id(
        &self,
        app_id: i64,
        protocol_message_id: i32,
        metadata_patch: serde_json::Value,
    ) -> Result<usize, RepositoryError> {
        let mut messages = self.messages.lock().unwrap();
        let mut updated = 0usize;
        for message in messages.values_mut() {
            if message.app_id == app_id
                && Self::protocol_message_id(message) == Some(protocol_message_id)
            {
                message.metadata = Some(
                    merge_message_metadata(message.metadata.take(), metadata_patch.clone())
                        .map_err(RepositoryError::Validation)?,
                );
                updated += 1;
            }
        }
        Ok(updated)
    }

    async fn mark_contents_read_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
        user_id: i64,
        read_at: i64,
    ) -> Result<usize, RepositoryError> {
        let mut updated = 0usize;
        for protocol_message_id in protocol_message_ids.iter().copied().filter(|id| *id > 0) {
            updated += self
                .merge_metadata_by_protocol_message_id(
                    app_id,
                    protocol_message_id,
                    message_content_read_metadata_patch(user_id, read_at),
                )
                .await?;
        }
        Ok(updated)
    }

    // Offline message handling methods
    async fn store_offline_message(&self, message: &OfflineMessage) -> Result<(), RepositoryError> {
        let mut offline_messages = self.offline_messages.lock().unwrap();
        offline_messages.insert(message.id, message.clone());
        Ok(())
    }

    async fn update_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), RepositoryError> {
        let mut offline_messages = self.offline_messages.lock().unwrap();
        offline_messages.insert(message.id, message.clone());
        Ok(())
    }

    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), RepositoryError> {
        let mut offline_messages = self.offline_messages.lock().unwrap();
        offline_messages.remove(&message_id);
        Ok(())
    }

    async fn load_all_offline_messages(&self) -> Result<Vec<OfflineMessage>, RepositoryError> {
        let offline_messages = self.offline_messages.lock().unwrap();
        Ok(offline_messages.values().cloned().collect())
    }

    async fn load_user_offline_messages(
        &self,
        user_id: i64,
    ) -> Result<Vec<OfflineMessage>, RepositoryError> {
        let offline_messages = self.offline_messages.lock().unwrap();
        let user_messages: Vec<OfflineMessage> = offline_messages
            .values()
            .filter(|msg| msg.target_user_id == user_id)
            .cloned()
            .collect();
        Ok(user_messages)
    }
}

fn history_scope_matches(message: &MessageEntity, scope: &HistoryDeleteScope) -> bool {
    if !message.target_type.eq_ignore_ascii_case(&scope.target_type) {
        return false;
    }
    if scope.target_type.eq_ignore_ascii_case("user") {
        let Some(participant) = scope.participant_user_id else {
            return false;
        };
        let Ok(peer_id) = scope.target_id.parse::<i64>() else {
            return false;
        };
        return (message.sender_id == participant
            && message.target_id.as_deref() == Some(scope.target_id.as_str()))
            || (message.sender_id == peer_id
                && message.target_id.as_deref() == Some(participant.to_string().as_str()));
    }
    message.target_id.as_deref() == Some(scope.target_id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::models::{Message, MessageTarget, MessageType};
    use crate::repository::entities::NewMessageEntity;

    #[tokio::test]
    async fn test_mock_repository_create_message() {
        let repo = MockMessageRepository::new();
        let app_id = 1_i64;
        let sender_id = 10001_i64;

        let new_message = NewMessageEntity::new(
            app_id,
            sender_id,
            "notification".to_string(),
            "user".to_string(),
            "Test message".to_string(),
        );

        let result = repo.create(new_message).await;
        assert!(result.is_ok());

        let message = result.unwrap();
        assert_eq!(message.content, "Test message");
        assert_eq!(message.sender_id, sender_id);
        assert_eq!(message.message_type, "notification");
    }

    #[tokio::test]
    async fn delete_by_protocol_message_ids_uses_native_protocol_message_id() {
        let repo = MockMessageRepository::new();
        let app_id = 42_i64;
        let protocol_message_id = 9001_i32;
        let message = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id,
            sender_id: 10001,
            message_type: "text".to_string(),
            target_type: "chat".to_string(),
            target_id: Some("7001".to_string()),
            content: "indexed message".to_string(),
            metadata: None,
            protocol_message_id: Some(protocol_message_id),
        };
        let storage_id = message.id;

        repo.create(message).await.unwrap();
        let deleted = repo
            .delete_by_protocol_message_ids(app_id, &[protocol_message_id])
            .await
            .unwrap();

        assert_eq!(deleted, 1);
        assert!(repo.find_by_id(storage_id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn delete_history_scope_never_matches_another_peer_or_app() {
        let repo = MockMessageRepository::new();
        let in_scope = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 1,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("42".to_string()),
            content: "in scope".to_string(),
            metadata: None,
            protocol_message_id: Some(99),
        };
        let other_peer = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 1,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("43".to_string()),
            content: "other peer".to_string(),
            metadata: None,
            protocol_message_id: Some(98),
        };
        let other_app = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 8,
            sender_id: 1,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("42".to_string()),
            content: "other app".to_string(),
            metadata: None,
            protocol_message_id: Some(97),
        };
        let in_scope_id = in_scope.id;
        let other_peer_id = other_peer.id;
        let other_app_id = other_app.id;
        repo.create(in_scope).await.unwrap();
        repo.create(other_peer).await.unwrap();
        repo.create(other_app).await.unwrap();

        let deleted = repo
            .delete_history(
                HistoryDeleteScope::new(7, "user", "42", 100).for_private_participant(1),
            )
            .await
            .unwrap();

        assert_eq!(
            deleted
                .iter()
                .map(|message| message.protocol_message_id)
                .collect::<Vec<_>>(),
            vec![Some(99)]
        );
        assert!(repo.find_by_id(in_scope_id).await.unwrap().is_none());
        assert!(repo.find_by_id(other_peer_id).await.unwrap().is_some());
        assert!(repo.find_by_id(other_app_id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn delete_private_history_matches_both_directions_but_not_third_party_messages() {
        let repo = MockMessageRepository::new();
        let outbound = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 1,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("42".to_string()),
            content: "outbound".to_string(),
            metadata: None,
            protocol_message_id: Some(10),
        };
        let inbound = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 42,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("1".to_string()),
            content: "inbound".to_string(),
            metadata: None,
            protocol_message_id: Some(9),
        };
        let third_party = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 42,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("99".to_string()),
            content: "third party".to_string(),
            metadata: None,
            protocol_message_id: Some(8),
        };
        let third_party_id = third_party.id;
        repo.create(outbound).await.unwrap();
        repo.create(inbound).await.unwrap();
        repo.create(third_party).await.unwrap();

        let deleted = repo
            .delete_history(HistoryDeleteScope::new(7, "user", "42", 10).for_private_participant(1))
            .await
            .unwrap();
        assert_eq!(deleted.len(), 2);
        assert!(repo.find_by_id(third_party_id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn delete_history_respects_sender_id_and_timestamp_bounds() {
        let repo = MockMessageRepository::new();
        let own = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 1,
            message_type: "text".to_string(),
            target_type: "chat".to_string(),
            target_id: Some("88".to_string()),
            content: "own".to_string(),
            metadata: None,
            protocol_message_id: Some(10),
        };
        let other = NewMessageEntity {
            id: Uuid::new_v4(),
            app_id: 7,
            sender_id: 2,
            message_type: "text".to_string(),
            target_type: "chat".to_string(),
            target_id: Some("88".to_string()),
            content: "other".to_string(),
            metadata: None,
            protocol_message_id: Some(9),
        };
        let other_id = other.id;
        repo.create(own).await.unwrap();
        repo.create(other).await.unwrap();

        let deleted = repo
            .delete_history(
                HistoryDeleteScope::new(7, "chat", "88", 10)
                    .for_sender(1)
                    .with_timestamp_range(Some(0), Some(chrono::Utc::now().timestamp())),
            )
            .await
            .unwrap();
        assert_eq!(deleted.len(), 1);
        assert!(repo.find_by_id(other_id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn test_mock_repository_offline_messages() {
        let repo = MockMessageRepository::new();
        let user_id = 20001_i64;

        let message = Message {
            id: Uuid::new_v4(),
            message_type: MessageType::Notification,
            sender: Some(1),
            target: MessageTarget::User(2),
            content: "Test offline message".to_string(),
            timestamp: chrono::Utc::now(),
            required_permissions: vec![],
        };

        let offline_message = OfflineMessage::new(message, user_id);
        let message_id = offline_message.id;

        // Store offline message
        let result = repo.store_offline_message(&offline_message).await;
        assert!(result.is_ok());

        // Load user offline messages
        let user_messages = repo.load_user_offline_messages(user_id).await.unwrap();
        assert_eq!(user_messages.len(), 1);
        assert_eq!(user_messages[0].id, message_id);

        // Delete offline message
        let result = repo.delete_offline_message(message_id).await;
        assert!(result.is_ok());

        // Verify deletion
        let user_messages = repo.load_user_offline_messages(user_id).await.unwrap();
        assert_eq!(user_messages.len(), 0);
    }
}
