/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-01-06 22:04:43
 * @LastEditors: Lion
 * @LastEditTime: 2026-01-06 22:04:43
 */
use crate::search::config::{
    MeilisearchConfig, MultilingualConfig, SearchBackend, SearchConfig, TypesenseConfig,
    VectorConfig,
};
use crate::search::embedding::traits::EmbeddingProvider;
use crate::search::error::{SearchError, SearchResult};
use crate::search::models::{
    HealthStatus, IndexInfo, IndexSchema, SearchRequest, SearchResponse, VectorQuery,
};
use crate::search::traits::SearchEngineAdapter;
use serde_json::Value;

pub struct SearchClient {
    #[allow(dead_code)]
    config: SearchConfig,
    adapter: Box<dyn SearchEngineAdapter>,
    embedding_provider: Option<Box<dyn EmbeddingProvider>>,
}

const PROJECTION_EMBEDDING: &str = "embedding";
const PROJECTION_SEMANTIC_WEIGHT: f32 = 0.3;
// Stable across pages of the same query and bounded independently of the HTTP limit.
const PROJECTION_NEIGHBORS: usize = 1_000;

impl SearchClient {
    /// Builds the selected runtime client without opening a network connection.
    pub async fn configured(
        mut config: SearchConfig,
        backend: SearchBackend,
        url_override: Option<&str>,
        key_override: Option<&str>,
    ) -> SearchResult<Self> {
        config.default_engine = backend;
        let vector = VectorConfig {
            enabled: false,
            default_dimension: 0,
            hnsw: None,
        };
        let multilingual = MultilingualConfig {
            default_language: "en".into(),
            supported_languages: ["zh", "en", "ja"].map(str::to_owned).to_vec(),
        };
        match backend {
            SearchBackend::Typesense => {
                let engine = config.typesense.get_or_insert(TypesenseConfig {
                    nodes: Vec::new(),
                    api_key: String::new(),
                    connection_timeout_ms: 2_000,
                    vector,
                    multilingual,
                });
                if let Some(url) = url_override {
                    engine.nodes = vec![url.into()];
                }
                if engine.nodes.is_empty() {
                    return Err(Self::invalid_endpoint());
                }
                for node in &mut engine.nodes {
                    *node = Self::validated_endpoint(node)?;
                }
                Self::apply_key(&mut engine.api_key, key_override)?;
            }
            SearchBackend::Meilisearch => {
                let engine = config.meilisearch.get_or_insert(MeilisearchConfig {
                    url: String::new(),
                    api_key: String::new(),
                    timeout_ms: 2_000,
                    vector,
                    multilingual,
                });
                engine.url = Self::validated_endpoint(url_override.unwrap_or(&engine.url))?;
                Self::apply_key(&mut engine.api_key, key_override)?;
            }
        }
        Self::new(config).await
    }

    /// Normalizes an HTTP endpoint before handing it to the engine SDK.
    fn validated_endpoint(url: &str) -> SearchResult<String> {
        let url = reqwest::Url::parse(url)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .ok_or_else(Self::invalid_endpoint)?;
        Ok(url.as_str().trim_end_matches('/').to_owned())
    }

    /// Creates an endpoint error safe to include in startup output.
    fn invalid_endpoint() -> SearchError {
        SearchError::ConfigError(
            "SEARCH_URL must be an HTTP(S) base URL without credentials, a query, or a fragment"
                .into(),
        )
    }

    /// Validates the effective HTTP header and applies the explicit key if present.
    fn apply_key(api_key: &mut String, key_override: Option<&str>) -> SearchResult<()> {
        let key = key_override.unwrap_or(api_key);
        if key.trim().is_empty() || reqwest::header::HeaderValue::from_str(key).is_err() {
            return Err(SearchError::ConfigError(
                "SEARCH_API_KEY must be a nonempty HTTP header value".into(),
            ));
        }
        if let Some(key) = key_override {
            *api_key = key.into();
        }
        Ok(())
    }

    pub async fn new(config: SearchConfig) -> SearchResult<Self> {
        let adapter: Box<dyn SearchEngineAdapter> = match config.default_engine {
            #[cfg(feature = "search-typesense")]
            crate::search::config::SearchBackend::Typesense => {
                if let Some(conf) = &config.typesense {
                    Box::new(crate::search::typesense_impl::TypesenseAdapter::new(
                        conf.clone(),
                    )?)
                } else {
                    return Err(SearchError::ConfigError("Typesense config missing".into()));
                }
            }
            #[cfg(feature = "search-meilisearch")]
            crate::search::config::SearchBackend::Meilisearch => {
                if let Some(conf) = &config.meilisearch {
                    Box::new(crate::search::meilisearch_impl::MeilisearchAdapter::new(
                        conf.clone(),
                    )?)
                } else {
                    return Err(SearchError::ConfigError(
                        "Meilisearch config missing".into(),
                    ));
                }
            }
            #[allow(unreachable_patterns)]
            _ => {
                return Err(SearchError::ConfigError(
                    "Selected backend not enabled".into(),
                ))
            }
        };

        // Initialize embedding provider based on configuration
        let embedding_provider = if let Some(embedding_config) = &config.embedding {
            Some(Self::create_embedding_provider(embedding_config).await?)
        } else {
            None
        };

        Ok(Self {
            config,
            adapter,
            embedding_provider,
        })
    }

    /// Create embedding provider based on backend selection
    async fn create_embedding_provider(
        config: &crate::search::config::EmbeddingConfig,
    ) -> SearchResult<Box<dyn EmbeddingProvider>> {
        use crate::search::config::EmbeddingBackend;

        match config.backend {
            #[cfg(feature = "search-embedding-openai")]
            EmbeddingBackend::OpenAI => {
                let openai_config = config
                    .openai
                    .as_ref()
                    .ok_or_else(|| SearchError::ConfigError("OpenAI config missing".into()))?;
                let provider = crate::search::embedding::openai::OpenAiEmbeddingProvider::new(
                    openai_config.api_key.clone(),
                    openai_config.model.clone(),
                );
                Ok(Box::new(provider))
            }
            EmbeddingBackend::LocalHttp => {
                let local_config = config
                    .local_http
                    .as_ref()
                    .ok_or_else(|| SearchError::ConfigError("LocalHttp config missing".into()))?;
                let provider = crate::search::embedding::local::LocalHttpEmbeddingProvider::new(
                    &local_config.url,
                    local_config.timeout_ms,
                )?;
                Ok(Box::new(provider))
            }
            #[allow(unreachable_patterns)]
            _ => Err(SearchError::ConfigError(
                "Selected embedding backend not enabled".into(),
            )),
        }
    }

    /// Name of the active search backend adapter (e.g. "meilisearch", "typesense").
    pub fn backend_name(&self) -> &'static str {
        let name = self.adapter.backend_name();
        tracing::debug!(backend = name, "search client backend_name");
        name
    }

    pub fn with_embedding(mut self, provider: Box<dyn EmbeddingProvider>) -> Self {
        self.embedding_provider = Some(provider);
        self
    }

    // Proxy methods to adapter
    pub async fn connect(&self) -> SearchResult<()> {
        self.adapter.connect().await
    }
    pub async fn check_health(&self) -> SearchResult<HealthStatus> {
        self.adapter.check_health().await
    }

    pub async fn create_index(&self, schema: &IndexSchema) -> SearchResult<()> {
        self.adapter.create_index(schema).await
    }
    pub async fn update_index(&self, schema: &IndexSchema) -> SearchResult<()> {
        self.adapter.update_index(schema).await
    }
    pub async fn delete_index(&self, name: &str) -> SearchResult<()> {
        self.adapter.delete_index(name).await
    }
    pub async fn get_index_info(&self, name: &str) -> SearchResult<IndexInfo> {
        self.adapter.get_index_info(name).await
    }
    pub async fn list_indexes(&self) -> SearchResult<Vec<IndexInfo>> {
        self.adapter.list_indexes().await
    }

    /// Publishes the given physical index under a stable alias.
    pub async fn swap_alias(&self, alias: &str, target: &str) -> SearchResult<()> {
        self.adapter.swap_alias(alias, target).await
    }

    /// Returns the physical target of an alias when it exists.
    pub async fn get_alias(&self, alias: &str) -> SearchResult<Option<String>> {
        self.adapter.get_alias(alias).await
    }

    pub async fn add_document(&self, index: &str, doc: Value) -> SearchResult<String> {
        self.adapter.add_document(index, doc).await
    }
    pub async fn add_documents(&self, index: &str, docs: Vec<Value>) -> SearchResult<Vec<String>> {
        self.adapter.add_documents(index, docs).await
    }
    pub async fn update_document(&self, index: &str, id: &str, doc: Value) -> SearchResult<()> {
        self.adapter.update_document(index, id, doc).await
    }
    pub async fn delete_document(&self, index: &str, id: &str) -> SearchResult<()> {
        self.adapter.delete_document(index, id).await
    }
    pub async fn delete_documents(&self, index: &str, ids: Vec<String>) -> SearchResult<()> {
        self.adapter.delete_documents(index, ids).await
    }
    pub async fn get_document(&self, index: &str, id: &str) -> SearchResult<Value> {
        self.adapter.get_document(index, id).await
    }
    pub async fn clear_index(&self, index: &str) -> SearchResult<()> {
        self.adapter.clear_index(index).await
    }

    pub async fn search(&self, request: &SearchRequest) -> SearchResult<SearchResponse> {
        self.adapter.search(request).await
    }

    pub async fn vector_search(
        &self,
        index: &str,
        query: &VectorQuery,
    ) -> SearchResult<SearchResponse> {
        self.adapter.vector_search(index, query).await
    }

    pub async fn hybrid_search(&self, request: &SearchRequest) -> SearchResult<SearchResponse> {
        self.adapter.hybrid_search(request).await
    }

    /// Runs a native hybrid query when the current projection and provider support it.
    pub(crate) async fn search_vector_projection(
        &self,
        request: &SearchRequest,
    ) -> SearchResult<SearchResponse> {
        let Some(provider) = self
            .embedding_provider
            .as_ref()
            .filter(|_| self.adapter.supports_hybrid_search())
        else {
            return self.search(request).await;
        };
        let Some(index) = self.get_alias(&request.index_name).await? else {
            return self.search(request).await;
        };
        let mut query = request.clone();
        // Keep capability discovery and the search on the same physical generation.
        query.index_name = index;
        let Some(dimension) = self
            .adapter
            .vector_dimension(&query.index_name, PROJECTION_EMBEDDING)
            .await?
        else {
            return self.search(&query).await;
        };
        let vector = provider.embed_text(&query.query).await?;
        if vector.len() != dimension {
            return Err(SearchError::VectorDimensionMismatch {
                expected: dimension,
                actual: vector.len(),
            });
        }
        query.vector_query = Some(VectorQuery::new(
            PROJECTION_EMBEDDING,
            vector,
            PROJECTION_NEIGHBORS,
        ));
        query.hybrid_alpha = Some(PROJECTION_SEMANTIC_WEIGHT);
        query.projection_ids_only = true;
        match self.hybrid_search(&query).await {
            // The instance switch can change between capability detection and execution.
            Err(SearchError::UnsupportedFeature { .. }) => {
                query.hybrid_search = false;
                query.vector_query = None;
                self.search(&query).await
            }
            result => result,
        }
    }

    pub async fn add_document_with_embedding(
        &self,
        index: &str,
        mut doc: Value,
        text_fields: &[&str],
        vector_field_name: &str,
    ) -> SearchResult<String> {
        if let Some(provider) = &self.embedding_provider {
            // Collect text from fields
            let mut text_content = String::new();
            for &field in text_fields {
                if let Some(val) = doc.get(field) {
                    if let Some(s) = val.as_str() {
                        text_content.push_str(s);
                        text_content.push(' ');
                    }
                }
            }

            if !text_content.trim().is_empty() {
                let vector = provider.embed_text(&text_content).await?;
                // Add to document (need to handle helper to insert vector)
                if let Some(obj) = doc.as_object_mut() {
                    obj.insert(
                        vector_field_name.to_string(),
                        serde_json::to_value(vector)
                            .map_err(|e| SearchError::SerializationError(e.to_string()))?,
                    );
                }
            }
        }
        self.adapter.add_document(index, doc).await
    }
}
