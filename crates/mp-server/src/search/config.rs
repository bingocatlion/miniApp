/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-01-06 22:04:43
 * @LastEditors: Lion
 * @LastEditTime: 2026-01-06 22:04:43
 */
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct SearchConfig {
    pub default_engine: SearchBackend,
    pub typesense: Option<TypesenseConfig>,
    pub meilisearch: Option<MeilisearchConfig>,
    pub embedding: Option<EmbeddingConfig>,
    pub retry: RetryConfig,
}

impl Default for SearchConfig {
    /// Supplies the existing defaults for omitted client settings.
    fn default() -> Self {
        Self {
            default_engine: SearchBackend::Meilisearch,
            typesense: None,
            meilisearch: None,
            embedding: None,
            retry: RetryConfig {
                max_attempts: 3,
                initial_backoff_ms: 100,
                max_backoff_ms: 400,
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TypesenseConfig {
    pub nodes: Vec<String>,
    pub api_key: String,
    pub connection_timeout_ms: u64,
    pub vector: VectorConfig,
    pub multilingual: MultilingualConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MeilisearchConfig {
    pub url: String,
    pub api_key: String,
    pub timeout_ms: u64,
    pub vector: VectorConfig,
    pub multilingual: MultilingualConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VectorConfig {
    pub enabled: bool,
    pub default_dimension: usize,
    pub hnsw: Option<HnswConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HnswConfig {
    pub ef_construction: usize,
    pub m: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MultilingualConfig {
    pub default_language: String,
    pub supported_languages: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchBackend {
    Typesense,
    Meilisearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EmbeddingBackend {
    #[cfg(feature = "search-embedding-openai")]
    OpenAI,
    LocalHttp,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EmbeddingConfig {
    pub backend: EmbeddingBackend,
    #[cfg(feature = "search-embedding-openai")]
    pub openai: Option<OpenAIEmbeddingConfig>,
    pub local_http: Option<LocalHttpEmbeddingConfig>,
}

#[cfg(feature = "search-embedding-openai")]
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OpenAIEmbeddingConfig {
    pub api_key: String,
    pub model: String,
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LocalHttpEmbeddingConfig {
    pub url: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RetryConfig {
    pub max_attempts: u32,
    pub initial_backoff_ms: u64,
    pub max_backoff_ms: u64,
}
