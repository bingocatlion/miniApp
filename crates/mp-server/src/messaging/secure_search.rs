//! Adapts the platform message repository, errors and encryption to shared search.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::errors::{AppError, ErrorCode};
use crate::repository::entities::MessageEntity;
use crate::repository::traits::{MessageRepository, Pagination};
use mp_im::routing::secure_search::{self as shared, SearchMessage, SearchReader};

pub use shared::{
    DateRange, MatchPosition, SearchConfig, SearchIndexEntry, SearchQuery, SearchStats,
};

/// A compatibility result containing the original platform record.
pub type SearchResult = shared::SearchResult<MessageEntity>;
/// A compatibility page of search results.
pub type SearchResults = shared::SearchResults<MessageEntity>;

/// Trait for secure search encryption operations
#[async_trait]
pub trait SearchEncryption: Send + Sync {
    /// Encrypt search terms for secure indexing
    async fn encrypt_search_terms(&self, terms: &[String]) -> Result<Vec<String>, AppError>;

    /// Decrypt search results while preserving security
    async fn decrypt_search_results(
        &self,
        results: &[SearchResult],
    ) -> Result<Vec<SearchResult>, AppError>;

    /// Validate that search operations maintain encryption integrity
    async fn validate_search_security(&self, query: &SearchQuery) -> Result<bool, AppError>;

    /// Generate secure search index for a message
    async fn create_search_index(
        &self,
        message: &MessageEntity,
    ) -> Result<SearchIndexEntry, AppError>;
}

/// Mock search encryption for testing
pub struct MockSearchEncryption;

#[async_trait]
impl SearchEncryption for MockSearchEncryption {
    async fn encrypt_search_terms(&self, terms: &[String]) -> Result<Vec<String>, AppError> {
        // Mock encryption - in real implementation, would use proper encryption
        let encrypted_terms = terms
            .iter()
            .map(|term| format!("encrypted:{}", term))
            .collect();
        Ok(encrypted_terms)
    }

    async fn decrypt_search_results(
        &self,
        results: &[SearchResult],
    ) -> Result<Vec<SearchResult>, AppError> {
        // Mock decryption - in real implementation, would decrypt content
        let mut decrypted_results = results.to_vec();
        for result in &mut decrypted_results {
            if result.message.content.starts_with("encrypted:") {
                // Simulate decryption
                result.message.content = result.message.content.replace("encrypted:", "");
            }
        }
        Ok(decrypted_results)
    }

    async fn validate_search_security(&self, _query: &SearchQuery) -> Result<bool, AppError> {
        // Mock validation - always returns true for testing
        Ok(true)
    }

    async fn create_search_index(
        &self,
        message: &MessageEntity,
    ) -> Result<SearchIndexEntry, AppError> {
        // Mock indexing - create simple term extraction
        let terms: Vec<String> = message
            .content
            .split_whitespace()
            .filter(|term| term.len() >= 2)
            .map(|term| term.to_lowercase())
            .collect();

        let encrypted_terms = self.encrypt_search_terms(&terms).await?;

        let mut term_positions = HashMap::new();
        for (pos, term) in terms.iter().enumerate() {
            term_positions
                .entry(term.clone())
                .or_insert_with(Vec::new)
                .push(pos);
        }

        Ok(SearchIndexEntry {
            message_id: message.id,
            encrypted_terms,
            term_positions,
            message_hash: format!("hash:{}", message.id),
            created_at: message.created_at,
        })
    }
}

/// Application and protocol account already authorized by the host.
#[derive(Clone, Copy, Debug)]
pub struct SearchScope(shared::SearchScope);

impl SearchScope {
    /// Preserves the platform error when a scope has invalid coordinates.
    pub fn new(app_id: i64, user_id: i64) -> Result<Self, AppError> {
        shared::SearchScope::new(app_id, user_id)
            .map(Self)
            .map_err(|_| AppError::new(ErrorCode::InvalidParams))
    }
}

impl From<SearchScope> for shared::SearchScope {
    /// Passes the validated scope to the shared index.
    fn from(scope: SearchScope) -> Self {
        scope.0
    }
}

/// The shared manager with the existing platform repository and encryption interfaces.
pub type SecureSearchManager =
    shared::SecureSearchManager<dyn MessageRepository, dyn SearchEncryption>;

impl SearchMessage for MessageEntity {
    /// Uses the original stored identifier.
    fn id(&self) -> Uuid {
        self.id
    }

    /// Uses the application's stored scope.
    fn app_id(&self) -> i64 {
        self.app_id
    }

    /// Uses the original sending account.
    fn sender_id(&self) -> i64 {
        self.sender_id
    }

    /// Borrows the stored recipient type.
    fn target_type(&self) -> &str {
        &self.target_type
    }

    /// Borrows the stored recipient when present.
    fn target_id(&self) -> Option<&str> {
        self.target_id.as_deref()
    }

    /// Borrows the stored message type.
    fn message_type(&self) -> &str {
        &self.message_type
    }

    /// Borrows the stored contents for ranking.
    fn content(&self) -> &str {
        &self.content
    }

    /// Uses the original creation time.
    fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }
}

#[async_trait]
impl SearchReader for dyn MessageRepository {
    type Message = MessageEntity;
    type Error = AppError;

    /// Reuses the compatibility repository's paging and error mapping.
    async fn read_first_page(
        &self,
        user_id: i64,
        page_size: u32,
    ) -> Result<Vec<MessageEntity>, AppError> {
        self.find_by_user(user_id, Pagination::new(1, page_size))
            .await
            .map(|page| page.items)
            .map_err(|error| AppError::with_message(ErrorCode::General, error.to_string()))
    }

    /// Preserves the platform permission code for a scope violation.
    fn scope_denied(&self) -> AppError {
        AppError::new(ErrorCode::PermissionDenied)
    }

    /// Preserves the compatibility error from encryption validation.
    fn validation_failed(&self) -> AppError {
        AppError::with_message(
            ErrorCode::General,
            "Search query failed security validation",
        )
    }
}

#[async_trait]
impl shared::SearchEncryption<MessageEntity, AppError> for dyn SearchEncryption {
    /// Forwards search terms to the host's encryption implementation.
    async fn encrypt_search_terms(&self, terms: &[String]) -> Result<Vec<String>, AppError> {
        SearchEncryption::encrypt_search_terms(self, terms).await
    }

    /// Preserves the original result objects passed to the host's decryption.
    async fn decrypt_search_results(
        &self,
        results: &[SearchResult],
    ) -> Result<Vec<SearchResult>, AppError> {
        SearchEncryption::decrypt_search_results(self, results).await
    }

    /// Preserves the host's validation callback and error.
    async fn validate_search_security(&self, query: &SearchQuery) -> Result<bool, AppError> {
        SearchEncryption::validate_search_security(self, query).await
    }

    /// Passes the complete platform record to the host's indexer.
    async fn create_search_index(
        &self,
        message: &MessageEntity,
    ) -> Result<SearchIndexEntry, AppError> {
        SearchEncryption::create_search_index(self, message).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::entities::NewMessageEntity;
    use crate::repository::mock_message_repository::MockMessageRepository;
    use std::sync::Arc;

    async fn create_test_search_manager(user_id: i64) -> SecureSearchManager {
        let repository = Arc::new(MockMessageRepository::new());
        let encryption = Arc::new(MockSearchEncryption);
        let config = SearchConfig::default();

        SecureSearchManager::new(
            repository,
            encryption,
            config,
            SearchScope::new(1, user_id).unwrap(),
        )
    }

    /// Rejects an unrelated application's records before they may enter the search index.
    #[tokio::test]
    async fn should_reject_indexing_a_message_outside_the_search_app() {
        let manager = create_test_search_manager(10001).await;
        let unrelated = MessageEntity {
            id: Uuid::new_v4(),
            app_id: 2,
            protocol_message_id: None,
            sender_id: 10001,
            message_type: "text".into(),
            target_type: "user".into(),
            target_id: Some("10002".into()),
            content: "synthetic test message".into(),
            metadata: None,
            created_at: Utc::now(),
        };

        assert!(matches!(
            manager.index_message(&unrelated).await,
            Err(error) if matches!(error.code, ErrorCode::PermissionDenied)
        ));
        assert_eq!(
            manager.get_search_stats().await.unwrap().indexed_messages,
            0
        );
    }

    /// The index for an authorized account cannot be queried or replaced for another account.
    #[tokio::test]
    async fn should_keep_bound_account_suggestions_when_other_account_operations_are_denied() {
        let manager = create_test_search_manager(10001).await;
        let message = manager
            .repository
            .create(NewMessageEntity::new(
                1,
                10001,
                "text".into(),
                "user".into(),
                "orbit".into(),
            ))
            .await
            .unwrap();
        manager.index_message(&message).await.unwrap();

        let query = SearchQuery {
            terms: vec!["orbit".into()],
            user_id: 10002,
            conversation_id: None,
            date_range: None,
            message_type: None,
            limit: 10,
            offset: 0,
        };
        assert!(matches!(
            manager.search(query).await,
            Err(error) if matches!(error.code, ErrorCode::PermissionDenied)
        ));
        assert!(matches!(
            manager.rebuild_index(10002).await,
            Err(error) if matches!(error.code, ErrorCode::PermissionDenied)
        ));
        assert_eq!(
            manager.get_search_suggestions("or", 10).await.unwrap(),
            ["orbit"]
        );
    }

    /// Rebuilds the selected application's suggestions even when the reader supplies mixed apps.
    #[tokio::test]
    async fn should_rebuild_suggestions_only_for_the_bound_app() {
        let manager = create_test_search_manager(10001).await;
        for (app_id, text) in [(1, "orbit"), (2, "orchard")] {
            manager
                .repository
                .create(NewMessageEntity::new(
                    app_id,
                    10001,
                    "text".into(),
                    "user".into(),
                    text.into(),
                ))
                .await
                .unwrap();
        }

        manager.rebuild_index(10001).await.unwrap();

        assert_eq!(
            manager.get_search_suggestions("or", 10).await.unwrap(),
            ["orbit"]
        );
        assert_eq!(
            manager.get_search_stats().await.unwrap().indexed_messages,
            1
        );
    }

    #[tokio::test]
    async fn test_search_manager_creation() {
        let manager = create_test_search_manager(10001).await;
        let stats = manager.get_search_stats().await.unwrap();

        assert_eq!(stats.indexed_messages, 0);
        assert_eq!(stats.total_terms, 0);
    }

    #[tokio::test]
    async fn test_message_indexing() {
        let manager = create_test_search_manager(10001).await;

        let message = MessageEntity {
            id: Uuid::new_v4(),
            app_id: 1,
            protocol_message_id: None,
            sender_id: 10001,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("10002".to_string()),
            content: "Hello world test message".to_string(),
            metadata: None,
            created_at: Utc::now(),
        };

        let result = manager.index_message(&message).await;
        assert!(result.is_ok());

        let stats = manager.get_search_stats().await.unwrap();
        assert_eq!(stats.indexed_messages, 1);
    }

    #[tokio::test]
    async fn test_search_execution() {
        let manager = create_test_search_manager(10003).await;

        // Index a test message
        let message = MessageEntity {
            id: Uuid::new_v4(),
            app_id: 1,
            protocol_message_id: None,
            sender_id: 10003,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("10004".to_string()),
            content: "Hello world test message".to_string(),
            metadata: None,
            created_at: Utc::now(),
        };

        manager.index_message(&message).await.unwrap();

        // Execute search
        let query = SearchQuery {
            terms: vec!["hello".to_string()],
            user_id: message.sender_id,
            conversation_id: None,
            date_range: None,
            message_type: None,
            limit: 10,
            offset: 0,
        };

        let results = manager.search(query).await.unwrap();
        assert!(results.encryption_preserved);
        assert!(results.search_time_ms > 0);
    }

    #[tokio::test]
    async fn test_index_integrity_validation() {
        let manager = create_test_search_manager(10001).await;

        let integrity_ok = manager.validate_index_integrity().await.unwrap();
        assert!(integrity_ok);
    }

    #[tokio::test]
    async fn test_search_suggestions() {
        let manager = create_test_search_manager(10005).await;

        // Index a test message
        let message = MessageEntity {
            id: Uuid::new_v4(),
            app_id: 1,
            protocol_message_id: None,
            sender_id: 10005,
            message_type: "text".to_string(),
            target_type: "user".to_string(),
            target_id: Some("10006".to_string()),
            content: "Hello world wonderful test".to_string(),
            metadata: None,
            created_at: Utc::now(),
        };

        manager.index_message(&message).await.unwrap();

        let suggestions = manager.get_search_suggestions("wo", 5).await.unwrap();
        assert!(!suggestions.is_empty());
    }
}
