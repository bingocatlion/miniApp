/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-01-06 22:04:43
 * @LastEditors: Lion
 * @LastEditTime: 2026-01-06 22:04:43
 */
use crate::search::error::{SearchError, SearchResult};
use crate::search::models::{
    HealthStatus, IndexInfo, IndexSchema, SearchRequest, SearchResponse, VectorQuery,
};
use async_trait::async_trait;
use serde_json::Value;

#[async_trait]
pub trait SearchEngineAdapter: Send + Sync {
    // Connection Management
    async fn connect(&self) -> SearchResult<()>;
    async fn check_health(&self) -> SearchResult<HealthStatus>;

    // Index Management
    async fn create_index(&self, schema: &IndexSchema) -> SearchResult<()>;
    async fn update_index(&self, schema: &IndexSchema) -> SearchResult<()>;
    async fn delete_index(&self, name: &str) -> SearchResult<()>;
    async fn get_index_info(&self, name: &str) -> SearchResult<IndexInfo>;
    async fn list_indexes(&self) -> SearchResult<Vec<IndexInfo>>;

    /// Points the stable alias to an existing physical index.
    async fn swap_alias(&self, _alias: &str, _target: &str) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "swap_alias".into(),
            engine: self.backend_name().into(),
        })
    }

    /// Looks up the index behind an alias, returning `None` when it is absent.
    async fn get_alias(&self, _alias: &str) -> SearchResult<Option<String>> {
        Err(SearchError::UnsupportedFeature {
            feature: "get_alias".into(),
            engine: self.backend_name().into(),
        })
    }

    /// Reads the dimension of a named vector field on a physical index.
    async fn vector_dimension(&self, _index: &str, _field: &str) -> SearchResult<Option<usize>> {
        Ok(None)
    }

    // Document Operations
    async fn add_document(&self, index: &str, doc: Value) -> SearchResult<String>;
    async fn add_documents(&self, index: &str, docs: Vec<Value>) -> SearchResult<Vec<String>>;
    async fn update_document(&self, index: &str, id: &str, doc: Value) -> SearchResult<()>;
    async fn delete_document(&self, index: &str, id: &str) -> SearchResult<()>;
    async fn delete_documents(&self, index: &str, ids: Vec<String>) -> SearchResult<()>;
    async fn get_document(&self, index: &str, id: &str) -> SearchResult<Value>;
    async fn clear_index(&self, index: &str) -> SearchResult<()>;

    // Search Operations
    async fn search(&self, request: &SearchRequest) -> SearchResult<SearchResponse>;
    async fn vector_search(&self, index: &str, query: &VectorQuery)
        -> SearchResult<SearchResponse>;
    async fn hybrid_search(&self, request: &SearchRequest) -> SearchResult<SearchResponse>;

    // Metadata
    fn backend_name(&self) -> &'static str;
    fn supports_vector_search(&self) -> bool;
    fn supports_hybrid_search(&self) -> bool;
}
