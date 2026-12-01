#![cfg(feature = "server")]

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use mp_im::routing::secure_search::{
    SearchConfig, SearchEncryption, SearchIndexEntry, SearchMessage, SearchQuery, SearchReader,
    SearchResult, SearchScope, SecureSearchManager,
};
use uuid::Uuid;

/// An embedding host's record with a private-message recipient.
#[derive(Clone)]
struct Record {
    id: Uuid,
    app_id: i64,
    created_at: DateTime<Utc>,
    content: &'static str,
}

impl SearchMessage for Record {
    fn id(&self) -> Uuid {
        self.id
    }
    fn app_id(&self) -> i64 {
        self.app_id
    }
    fn sender_id(&self) -> i64 {
        8
    }
    fn target_type(&self) -> &str {
        "user"
    }
    fn target_id(&self) -> Option<&str> {
        Some("7")
    }
    fn message_type(&self) -> &str {
        "text"
    }
    fn content(&self) -> &str {
        self.content
    }
    fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }
}

/// Reports scope and validation failures independently of the platform's error types.
#[derive(Debug, PartialEq, Eq)]
enum SearchError {
    Scope,
    Validation,
}

/// Supplies stored rows in order, even when they span multiple applications.
struct Reader(Vec<Record>);

#[async_trait]
impl SearchReader for Reader {
    type Message = Record;
    type Error = SearchError;

    async fn read_first_page(
        &self,
        user_id: i64,
        page_size: u32,
    ) -> Result<Vec<Record>, SearchError> {
        assert_eq!(user_id, 7);
        Ok(self.0.iter().take(page_size as usize).cloned().collect())
    }

    fn scope_denied(&self) -> SearchError {
        SearchError::Scope
    }
    fn validation_failed(&self) -> SearchError {
        SearchError::Validation
    }
}

/// Models the compatibility term representation for testing the injected provider.
struct FixtureEncryption;

#[async_trait]
impl SearchEncryption<Record, SearchError> for FixtureEncryption {
    async fn encrypt_search_terms(&self, terms: &[String]) -> Result<Vec<String>, SearchError> {
        Ok(terms
            .iter()
            .map(|term| format!("encrypted:{term}"))
            .collect())
    }

    async fn decrypt_search_results(
        &self,
        results: &[SearchResult<Record>],
    ) -> Result<Vec<SearchResult<Record>>, SearchError> {
        Ok(results.to_vec())
    }

    async fn validate_search_security(&self, _query: &SearchQuery) -> Result<bool, SearchError> {
        Ok(true)
    }

    async fn create_search_index(&self, message: &Record) -> Result<SearchIndexEntry, SearchError> {
        let term = message.content.to_owned();
        Ok(SearchIndexEntry {
            message_id: message.id,
            encrypted_terms: vec![format!("encrypted:{term}")],
            term_positions: HashMap::from([(term, vec![0])]),
            message_hash: format!("hash:{}", message.id),
            created_at: message.created_at,
        })
    }
}

/// A standalone host can search incoming private messages within its authorized scope.
#[tokio::test]
async fn should_keep_search_and_suggestions_in_the_embedders_scope() {
    let local = Record {
        id: Uuid::new_v4(),
        app_id: 1,
        created_at: Utc::now(),
        content: "orbit",
    };
    let foreign = Record {
        id: Uuid::new_v4(),
        app_id: 2,
        content: "orchard",
        ..local.clone()
    };
    let manager = SecureSearchManager::new(
        Arc::new(Reader(vec![local.clone(), foreign.clone()])),
        Arc::new(FixtureEncryption),
        SearchConfig::default(),
        SearchScope::new(1, 7).unwrap(),
    );

    assert_eq!(
        manager.index_message(&foreign).await,
        Err(SearchError::Scope)
    );
    manager.rebuild_index(7).await.unwrap();
    assert_eq!(
        manager.get_search_suggestions("or", 10).await.unwrap(),
        ["orbit"]
    );

    let page = manager
        .search(SearchQuery {
            terms: vec!["orbit".into()],
            user_id: 7,
            conversation_id: None,
            date_range: None,
            message_type: None,
            limit: 10,
            offset: 0,
        })
        .await
        .unwrap();
    assert_eq!(page.total_count, 1);
    assert_eq!(page.results[0].message.id, local.id);
    assert!(manager.validate_index_integrity().await.unwrap());
}
