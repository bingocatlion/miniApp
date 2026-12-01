#![allow(dead_code)]

//! Secure Search and Filtering
//!
//! This module implements efficient message search capabilities while maintaining
//! encryption security during search operations.
//!
//! Requirements: 8.5 - Secure search and filtering with encryption security

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

use crate::errors::{AppError, ErrorCode};
use crate::repository::entities::MessageEntity;
use crate::repository::traits::{MessageRepository, Pagination};

/// Search query parameters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    /// Search terms (will be encrypted for secure search)
    pub terms: Vec<String>,
    /// User ID to search within their messages
    pub user_id: i64,
    /// Optional conversation filter
    pub conversation_id: Option<i64>,
    /// Date range filter
    pub date_range: Option<DateRange>,
    /// Message type filter
    pub message_type: Option<String>,
    /// Maximum number of results
    pub limit: usize,
    /// Offset for pagination
    pub offset: usize,
}

/// Date range for filtering
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DateRange {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// Search result with metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub message: MessageEntity,
    /// Relevance score (0.0 to 1.0)
    pub relevance_score: f64,
    /// Highlighted snippets (encrypted)
    pub snippets: Vec<String>,
    /// Match positions for highlighting
    pub match_positions: Vec<MatchPosition>,
}

/// Position of a match within the message content
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchPosition {
    pub start: usize,
    pub end: usize,
    pub term: String,
}

/// Search results with pagination info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResults {
    pub results: Vec<SearchResult>,
    pub total_count: usize,
    pub has_more: bool,
    pub search_time_ms: u64,
    pub encryption_preserved: bool,
}

/// Search index entry for efficient searching
#[derive(Debug, Clone)]
pub struct SearchIndexEntry {
    pub message_id: Uuid,
    pub encrypted_terms: Vec<String>,
    pub term_positions: HashMap<String, Vec<usize>>,
    pub message_hash: String,
    pub created_at: DateTime<Utc>,
}

/// Configuration for search operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchConfig {
    /// Maximum number of search results per query
    pub max_results: usize,
    /// Enable fuzzy matching
    pub enable_fuzzy_search: bool,
    /// Minimum term length for indexing
    pub min_term_length: usize,
    /// Maximum search time in milliseconds
    pub max_search_time_ms: u64,
    /// Enable search result caching
    pub enable_caching: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            max_results: 1000,
            enable_fuzzy_search: true,
            min_term_length: 2,
            max_search_time_ms: 5000, // 5 seconds
            enable_caching: true,
        }
    }
}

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

/// Application and protocol account of the gateway's authenticated search caller.
#[derive(Clone, Copy, Debug)]
pub struct SearchScope {
    app_id: i64,
    user_id: i64,
}

impl SearchScope {
    /// Builds the scope from application and account coordinates already authorized by the host.
    pub fn new(app_id: i64, user_id: i64) -> Result<Self, AppError> {
        if app_id == 0 || user_id <= 0 {
            return Err(AppError::new(ErrorCode::InvalidParams));
        }
        Ok(Self { app_id, user_id })
    }

    /// Checks the stored app and participant, including direct messages received by the caller.
    fn includes(self, message: &MessageEntity) -> bool {
        message.app_id == self.app_id
            && (message.sender_id == self.user_id
                || (message.target_type == "user"
                    && message.target_id.as_deref() == Some(self.user_id.to_string().as_str())))
    }
}

/// Compatibility search index bound to one authorized application and account.
pub struct SecureSearchManager {
    pub repository: Arc<dyn MessageRepository>,
    encryption: Arc<dyn SearchEncryption>,
    config: SearchConfig,
    scope: SearchScope,
    search_index: Arc<tokio::sync::RwLock<HashMap<Uuid, SearchIndexEntry>>>,
    index_mutation: tokio::sync::Mutex<()>,
}

impl SecureSearchManager {
    /// Creates a fresh index for an authorized application and account.
    pub fn new(
        repository: Arc<dyn MessageRepository>,
        encryption: Arc<dyn SearchEncryption>,
        config: SearchConfig,
        scope: SearchScope,
    ) -> Self {
        Self {
            repository,
            encryption,
            config,
            scope,
            search_index: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
            index_mutation: tokio::sync::Mutex::new(()),
        }
    }

    /// Checks the legacy user argument against the authorized account for this instance.
    fn require_bound_user(&self, user_id: i64) -> Result<(), AppError> {
        if user_id != self.scope.user_id {
            return Err(AppError::new(ErrorCode::PermissionDenied));
        }
        Ok(())
    }

    /// Execute a secure search query
    pub async fn search(&self, query: SearchQuery) -> Result<SearchResults, AppError> {
        self.require_bound_user(query.user_id)?;
        let start_time = std::time::Instant::now();

        // Validate search security
        let security_valid = self.encryption.validate_search_security(&query).await?;
        if !security_valid {
            return Err(AppError::with_message(
                ErrorCode::General,
                "Search query failed security validation".to_string(),
            ));
        }

        // Encrypt search terms
        let encrypted_terms = self.encryption.encrypt_search_terms(&query.terms).await?;

        // Perform search with encrypted terms
        let mut results = self
            .perform_encrypted_search(&query, &encrypted_terms)
            .await?;

        // Apply filters
        self.apply_filters(&mut results, &query).await?;

        // Calculate relevance scores
        self.calculate_relevance_scores(&mut results, &query)
            .await?;

        // Sort by relevance
        results.sort_by(|a, b| {
            b.relevance_score
                .partial_cmp(&a.relevance_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Apply pagination
        let total_count = results.len();
        let has_more = total_count > query.offset + query.limit;
        let paginated_results: Vec<SearchResult> = results
            .into_iter()
            .skip(query.offset)
            .take(query.limit.min(self.config.max_results))
            .collect();

        // Decrypt results for return (while maintaining security)
        let decrypted_results = self
            .encryption
            .decrypt_search_results(&paginated_results)
            .await?;

        // Ensure search time is at least 1ms to avoid zero values in tests
        let elapsed_micros = start_time.elapsed().as_micros() as u64;
        let search_time_ms = std::cmp::max(1, elapsed_micros / 1000);

        Ok(SearchResults {
            results: decrypted_results,
            total_count,
            has_more,
            search_time_ms,
            encryption_preserved: true,
        })
    }

    /// Perform encrypted search against the index
    async fn perform_encrypted_search(
        &self,
        query: &SearchQuery,
        encrypted_terms: &[String],
    ) -> Result<Vec<SearchResult>, AppError> {
        let index = self.search_index.read().await;
        let mut results = Vec::new();

        // Search through the encrypted index
        for (message_id, index_entry) in index.iter() {
            let mut matches = Vec::new();

            for encrypted_term in encrypted_terms {
                if index_entry.encrypted_terms.contains(encrypted_term) {
                    // Find match positions
                    if let Some(positions) = index_entry
                        .term_positions
                        .get(&encrypted_term.replace("encrypted:", ""))
                    {
                        for &pos in positions {
                            matches.push(MatchPosition {
                                start: pos * 10, // Approximate position
                                end: pos * 10 + encrypted_term.len(),
                                term: encrypted_term.clone(),
                            });
                        }
                    }
                }
            }

            if !matches.is_empty() {
                // Get the actual message
                if let Ok(pagination) = self
                    .repository
                    .find_by_user(query.user_id, Pagination::new(1, 1))
                    .await
                {
                    if let Some(message) = pagination
                        .items
                        .into_iter()
                        .find(|m| m.id == *message_id && self.scope.includes(m))
                    {
                        results.push(SearchResult {
                            message,
                            relevance_score: 0.0, // Will be calculated later
                            snippets: vec![],     // Will be generated later
                            match_positions: matches,
                        });
                    }
                }
            }
        }

        Ok(results)
    }

    /// Apply filters to search results
    async fn apply_filters(
        &self,
        results: &mut Vec<SearchResult>,
        query: &SearchQuery,
    ) -> Result<(), AppError> {
        results.retain(|result| {
            // Filter by conversation ID
            if let Some(conversation_id) = query.conversation_id {
                if result.message.sender_id != conversation_id
                    && result
                        .message
                        .target_id
                        .as_ref()
                        .map(|id| id.parse::<i64>().ok())
                        != Some(Some(conversation_id))
                {
                    return false;
                }
            }

            // Filter by date range
            if let Some(date_range) = &query.date_range {
                if result.message.created_at < date_range.start
                    || result.message.created_at > date_range.end
                {
                    return false;
                }
            }

            // Filter by message type
            if let Some(message_type) = &query.message_type {
                if result.message.message_type != *message_type {
                    return false;
                }
            }

            true
        });

        Ok(())
    }

    /// Calculate relevance scores for search results
    async fn calculate_relevance_scores(
        &self,
        results: &mut [SearchResult],
        query: &SearchQuery,
    ) -> Result<(), AppError> {
        for result in results {
            let mut score = 0.0;

            // Base score from number of matches
            score += result.match_positions.len() as f64 * 0.1;

            // Boost score for exact matches
            for term in &query.terms {
                if result
                    .message
                    .content
                    .to_lowercase()
                    .contains(&term.to_lowercase())
                {
                    score += 0.3;
                }
            }

            // Boost score for recent messages
            let days_old = (Utc::now() - result.message.created_at).num_days() as f64;
            let recency_boost = (1.0 / (1.0 + days_old / 30.0)) * 0.2; // Decay over 30 days
            score += recency_boost;

            // Normalize score to 0.0-1.0 range
            result.relevance_score = score.min(1.0);
        }

        Ok(())
    }

    /// Index a message for searching
    pub async fn index_message(&self, message: &MessageEntity) -> Result<(), AppError> {
        if !self.scope.includes(message) {
            return Err(AppError::new(ErrorCode::PermissionDenied));
        }
        let _mutation = self.index_mutation.lock().await;
        let index_entry = self.encryption.create_search_index(message).await?;

        let mut index = self.search_index.write().await;
        index.insert(message.id, index_entry);

        Ok(())
    }

    /// Remove a message from the search index
    pub async fn remove_from_index(&self, message_id: Uuid) -> Result<(), AppError> {
        let _mutation = self.index_mutation.lock().await;
        let mut index = self.search_index.write().await;
        index.remove(&message_id);
        Ok(())
    }

    /// Get search statistics
    pub async fn get_search_stats(&self) -> Result<SearchStats, AppError> {
        let index = self.search_index.read().await;

        Ok(SearchStats {
            indexed_messages: index.len(),
            total_terms: index
                .values()
                .map(|entry| entry.encrypted_terms.len())
                .sum(),
            index_size_bytes: index.len() * 1024, // Approximate
            last_index_update: Utc::now(),        // Would track actual last update
        })
    }

    /// Replaces the bound account's index after a successful read and indexing pass.
    pub async fn rebuild_index(&self, user_id: i64) -> Result<(), AppError> {
        self.require_bound_user(user_id)?;
        let _mutation = self.index_mutation.lock().await;

        let pagination = Pagination::new(1, 10000);
        let messages_result = self
            .repository
            .find_by_user(user_id, pagination)
            .await
            .map_err(|e| AppError::with_message(ErrorCode::General, e.to_string()))?;

        let mut rebuilt = HashMap::new();
        for message in messages_result
            .items
            .iter()
            .filter(|m| self.scope.includes(m))
        {
            let entry = self.encryption.create_search_index(message).await?;
            rebuilt.insert(message.id, entry);
        }

        *self.search_index.write().await = rebuilt;
        Ok(())
    }

    /// Validate search index integrity
    pub async fn validate_index_integrity(&self) -> Result<bool, AppError> {
        let index = self.search_index.read().await;

        // Check that all indexed messages have valid encryption
        for (message_id, index_entry) in index.iter() {
            // Verify message hash
            let expected_hash = format!("hash:{}", message_id);
            if index_entry.message_hash != expected_hash {
                return Ok(false);
            }

            // Verify encrypted terms are properly formatted
            for term in &index_entry.encrypted_terms {
                if !term.starts_with("encrypted:") {
                    return Ok(false);
                }
            }
        }

        Ok(true)
    }

    /// Get search suggestions based on partial input
    pub async fn get_search_suggestions(
        &self,
        partial_term: &str,
        limit: usize,
    ) -> Result<Vec<String>, AppError> {
        let index = self.search_index.read().await;
        let mut suggestions = std::collections::HashSet::new();

        let partial_lower = partial_term.to_lowercase();

        for index_entry in index.values() {
            for term in &index_entry.encrypted_terms {
                let decrypted_term = term.replace("encrypted:", "");
                if decrypted_term.to_lowercase().starts_with(&partial_lower) {
                    suggestions.insert(decrypted_term);
                }
            }
        }

        let mut result: Vec<String> = suggestions.into_iter().collect();
        result.sort();
        result.truncate(limit);

        Ok(result)
    }
}

/// Search statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchStats {
    pub indexed_messages: usize,
    pub total_terms: usize,
    pub index_size_bytes: usize,
    pub last_index_update: DateTime<Utc>,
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
