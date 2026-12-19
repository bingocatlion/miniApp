/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-01-06 22:04:43
 * @LastEditors: Lion
 * @LastEditTime: 2026-01-06 22:04:43
 */
use crate::search::config::{MeilisearchConfig, SearchBackend};
use crate::search::error::{SearchError, SearchResult};
use crate::search::filter_builder::render_filter;
use crate::search::models::*;
use crate::search::traits::SearchEngineAdapter;
use async_trait::async_trait;
use serde_json::{json, Value};

use reqwest::Client as HttpClient;

#[cfg(feature = "search-meilisearch")]
use meilisearch_sdk::{
    client::Client,
    errors::{Error as MeilisearchError, ErrorCode, ErrorType, MeilisearchError as ErrorResponse},
    task_info::TaskInfo,
    tasks::Task,
};

mod alias;

pub struct MeilisearchAdapter {
    #[allow(dead_code)]
    config: MeilisearchConfig,
    #[cfg(feature = "search-meilisearch")]
    client: Client,
    http: HttpClient,
}

/// Preserves failure classification without exposing response payloads or connection details.
fn map_engine_error(error: MeilisearchError) -> SearchError {
    match error {
        MeilisearchError::Meilisearch(error) => map_error_response(error),
        MeilisearchError::MeilisearchCommunication(error) => SearchError::EngineApiError {
            code: error.status_code,
            message: "Meilisearch request failed".into(),
        },
        MeilisearchError::HttpError(_) => {
            SearchError::ConnectionError("Meilisearch endpoint unavailable".into())
        }
        MeilisearchError::Timeout => SearchError::TimeoutError { timeout_ms: 5_000 },
        MeilisearchError::ParseError(_) => {
            SearchError::SerializationError("invalid Meilisearch response".into())
        }
        _ => SearchError::Unknown("Meilisearch request failed".into()),
    }
}

/// Gives requests and asynchronous tasks the same sanitized failure classification.
fn map_error_response(error: ErrorResponse) -> SearchError {
    match error.error_type {
        ErrorType::Auth => {
            SearchError::AuthenticationError("Meilisearch rejected the search API key".into())
        }
        error_type => SearchError::EngineApiError {
            code: if error_type == ErrorType::InvalidRequest {
                400
            } else {
                500
            },
            message: format!("Meilisearch request failed: {:?}", error.error_code),
        },
    }
}

impl MeilisearchAdapter {
    #[cfg(feature = "search-meilisearch")]
    /// Creates the client for the configured Meilisearch endpoint.
    pub fn new(config: MeilisearchConfig) -> SearchResult<Self> {
        let client = Client::new(&config.url, Some(&config.api_key))
            .map_err(|e| SearchError::ConfigError(e.to_string()))?;
        Ok(Self {
            config,
            client,
            http: HttpClient::new(),
        })
    }

    /// Builds a request to a native endpoint using the configured timeout.
    fn native_request(
        &self,
        method: reqwest::Method,
        path: &[&str],
    ) -> SearchResult<reqwest::RequestBuilder> {
        let mut endpoint = reqwest::Url::parse(self.client.get_host())
            .map_err(|_| SearchError::ConfigError("invalid Meilisearch endpoint".into()))?;
        endpoint
            .path_segments_mut()
            .map_err(|_| SearchError::ConfigError("invalid Meilisearch endpoint path".into()))?
            .pop_if_empty()
            .extend(path.iter().copied());
        Ok(self
            .http
            .request(method, endpoint)
            .bearer_auth(&self.config.api_key)
            .timeout(std::time::Duration::from_millis(self.config.timeout_ms)))
    }

    /// Maps native HTTP failures without returning engine bodies or connection details.
    fn native_error(&self, error: reqwest::Error) -> SearchError {
        if error.is_timeout() {
            return SearchError::TimeoutError {
                timeout_ms: self.config.timeout_ms,
            };
        }
        if let Some(status) = error.status() {
            return SearchError::EngineApiError {
                code: status.as_u16(),
                message: "Meilisearch request failed".into(),
            };
        }
        if error.is_decode() {
            return SearchError::SerializationError("invalid Meilisearch response".into());
        }
        SearchError::ConnectionError("Meilisearch endpoint unavailable".into())
    }

    /// Reads native vector responses, preserving the explicit disabled-feature signal.
    async fn read_vector_response<T: serde::de::DeserializeOwned>(
        &self,
        response: reqwest::Response,
    ) -> SearchResult<Option<T>> {
        if let Err(error) = response.error_for_status_ref() {
            if response.status() == reqwest::StatusCode::BAD_REQUEST {
                let body: Value = response
                    .json()
                    .await
                    .map_err(|error| self.native_error(error))?;
                if body["code"] == "feature_not_enabled" {
                    return Ok(None);
                }
            }
            return Err(self.native_error(error));
        }
        response
            .json()
            .await
            .map(Some)
            .map_err(|error| self.native_error(error))
    }

    /// Meilisearch 1.12 can disable vector search while retaining the configured embedders.
    async fn vector_store_disabled(&self) -> SearchResult<bool> {
        use reqwest::StatusCode;
        let response = self
            .native_request(reqwest::Method::GET, &["experimental-features"])?
            .send()
            .await
            .map_err(|error| self.native_error(error))?;
        if matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            // Some versions or restricted keys expose the switch only via query execution.
            return Ok(false);
        }
        let flags: Value = response
            .error_for_status()
            .map_err(|error| self.native_error(error))?
            .json()
            .await
            .map_err(|error| self.native_error(error))?;
        Ok(flags["vectorStore"].as_bool() == Some(false))
    }

    /// Waits until a mutating index task is committed by the engine.
    async fn wait_for_task(&self, index: &str, task: TaskInfo) -> SearchResult<()> {
        match task.wait_for_completion(&self.client, None, None).await {
            Ok(Task::Succeeded { .. }) => Ok(()),
            Ok(Task::Failed { content })
                if content.error.error_code == ErrorCode::IndexAlreadyExists =>
            {
                Err(SearchError::IndexAlreadyExistsError(index.into()))
            }
            Ok(Task::Failed { content })
                if content.error.error_code == ErrorCode::IndexNotFound =>
            {
                Err(SearchError::IndexNotFoundError(index.into()))
            }
            Ok(Task::Failed { content }) => Err(map_error_response(content.error)),
            Err(error) => Err(map_engine_error(error)),
            Ok(_) => Err(SearchError::EngineApiError {
                code: 500,
                message: "could not confirm completion of Meilisearch index task".into(),
            }),
        }
    }

    /// Sends one settings patch including the locale rules absent from the SDK settings type.
    async fn apply_schema_settings(&self, schema: &IndexSchema) -> SearchResult<()> {
        let mut searchable = Vec::new();
        let mut filterable = Vec::new();
        let mut sortable = Vec::new();
        let mut localized = Vec::new();
        for field in &schema.fields {
            if field.searchable {
                searchable.push(&field.name);
                if let Some(language) = field
                    .multilingual_config
                    .as_ref()
                    .and_then(|config| config.language.as_deref())
                {
                    localized
                        .push(json!({"attributePatterns": [&field.name], "locales": [language]}));
                }
            }
            if field.filterable {
                filterable.push(&field.name);
            }
            if field.sortable || schema.default_sorting_field.as_ref() == Some(&field.name) {
                sortable.push(&field.name);
            }
        }
        let mut settings = json!({
            "searchableAttributes": searchable,
            "filterableAttributes": filterable,
            "sortableAttributes": sortable,
        });
        if !localized.is_empty() {
            settings["localizedAttributes"] = Value::Array(localized);
        }

        let mut endpoint = reqwest::Url::parse(self.client.get_host())
            .map_err(|_| SearchError::ConfigError("invalid Meilisearch endpoint".into()))?;
        endpoint
            .path_segments_mut()
            .map_err(|_| SearchError::ConfigError("invalid Meilisearch endpoint path".into()))?
            .pop_if_empty()
            .extend(["indexes", &schema.name, "settings"]);
        let task: TaskInfo = async {
            HttpClient::new()
                .patch(endpoint)
                .bearer_auth(&self.config.api_key)
                .timeout(std::time::Duration::from_millis(self.config.timeout_ms))
                .json(&settings)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
        }
        .await
        .map_err(|error: reqwest::Error| SearchError::EngineApiError {
            code: error.status().map_or(500, |status| status.as_u16()),
            message: error.without_url().to_string(),
        })?;
        self.wait_for_task(&schema.name, task).await
    }

    #[cfg(not(feature = "search-meilisearch"))]
    pub fn new(config: MeilisearchConfig) -> SearchResult<Self> {
        Ok(Self {
            config,
            http: HttpClient::new(),
        })
    }
}

#[async_trait]
impl SearchEngineAdapter for MeilisearchAdapter {
    async fn connect(&self) -> SearchResult<()> {
        self.check_health().await.map(|_| ())
    }

    #[cfg(feature = "search-meilisearch")]
    async fn check_health(&self) -> SearchResult<HealthStatus> {
        match self.client.health().await {
            Ok(health) => Ok(HealthStatus {
                healthy: health.status == "available",
                message: Some("Meilisearch is healthy".to_string()),
                latency_ms: None,
                version: None,
            }),
            Err(e) => Err(SearchError::ConnectionError(e.to_string())),
        }
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn check_health(&self) -> SearchResult<HealthStatus> {
        Ok(HealthStatus {
            healthy: false,
            message: Some("Feature disabled".into()),
            latency_ms: None,
            version: None,
        })
    }

    #[cfg(feature = "search-meilisearch")]
    /// Creates an index and returns once its schema settings are active.
    async fn create_index(&self, schema: &IndexSchema) -> SearchResult<()> {
        tracing::debug!(index = %schema.name, fields = schema.fields.len(), "create Meilisearch index");
        let task = self
            .client
            .create_index(&schema.name, Some("id"))
            .await
            .map_err(|_| SearchError::EngineApiError {
                code: 500,
                message: "Meilisearch could not enqueue index creation".into(),
            })?;
        self.wait_for_task(&schema.name, task).await?;
        let result = self.apply_schema_settings(schema).await;
        tracing::debug!(index = %schema.name, configured = result.is_ok(), "Meilisearch index settings finished");
        result
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn create_index(&self, _schema: &IndexSchema) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "create_index".into(),
            engine: "meilisearch".into(),
        })
    }

    async fn update_index(&self, _schema: &IndexSchema) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "update_index".into(),
            engine: "meilisearch".into(),
        })
    }

    #[cfg(feature = "search-meilisearch")]
    async fn delete_index(&self, name: &str) -> SearchResult<()> {
        match self.client.delete_index(name).await {
            Ok(task) => self.wait_for_task(name, task).await,
            Err(MeilisearchError::Meilisearch(error))
                if error.error_code == ErrorCode::IndexNotFound =>
            {
                Err(SearchError::IndexNotFoundError(name.into()))
            }
            Err(error) => Err(map_engine_error(error)),
        }
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn delete_index(&self, _name: &str) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "delete_index".into(),
            engine: "meilisearch".into(),
        })
    }

    async fn get_index_info(&self, _name: &str) -> SearchResult<IndexInfo> {
        Err(SearchError::UnsupportedFeature {
            feature: "get_index_info".into(),
            engine: "meilisearch".into(),
        })
    }

    async fn list_indexes(&self) -> SearchResult<Vec<IndexInfo>> {
        Err(SearchError::UnsupportedFeature {
            feature: "list_indexes".into(),
            engine: "meilisearch".into(),
        })
    }

    /// Atomically publishes the alias pointer while keeping both generation indices intact.
    async fn swap_alias(&self, alias: &str, target: &str) -> SearchResult<()> {
        self.publish_alias(alias, target).await
    }

    /// Reads the engine's persistent alias pointer.
    async fn get_alias(&self, alias: &str) -> SearchResult<Option<String>> {
        self.read_alias(alias).await
    }

    /// Reads the named embedder from the current physical index settings.
    async fn vector_dimension(&self, index: &str, field: &str) -> SearchResult<Option<usize>> {
        let response = self
            .native_request(
                reqwest::Method::GET,
                &["indexes", index, "settings", "embedders"],
            )?
            .send()
            .await
            .map_err(|error| self.native_error(error))?;
        let Some(embedders) = self.read_vector_response::<Value>(response).await? else {
            return Ok(None);
        };
        let dimension = embedders[field]["dimensions"]
            .as_u64()
            .and_then(|dimension| usize::try_from(dimension).ok())
            .filter(|dimension| *dimension > 0);
        if dimension.is_some() && self.vector_store_disabled().await? {
            return Ok(None);
        }
        Ok(dimension)
    }

    #[cfg(feature = "search-meilisearch")]
    async fn add_document(&self, index_name: &str, doc: Value) -> SearchResult<String> {
        let index = self.resolve_index(index_name).await?;
        let task = index
            .add_documents(&[doc], Some("id"))
            .await
            .map_err(map_engine_error)?;
        let uid = task.task_uid;
        self.wait_for_task(&index.uid, task).await?;
        Ok(format!("task_{uid}"))
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn add_document(&self, _index: &str, _doc: Value) -> SearchResult<String> {
        Err(SearchError::UnsupportedFeature {
            feature: "add_document".into(),
            engine: "meilisearch".into(),
        })
    }

    /// Submits all upserts in one task and returns the input ids after it succeeds.
    async fn add_documents(&self, index: &str, docs: Vec<Value>) -> SearchResult<Vec<String>> {
        if docs.is_empty() {
            return Ok(Vec::new());
        }
        let ids = docs
            .iter()
            .map(|doc| match doc.get("id") {
                Some(Value::String(id)) => Ok(id.clone()),
                Some(Value::Number(id)) => Ok(id.to_string()),
                _ => Err(SearchError::InvalidSchemaError(
                    "Meilisearch batch documents require an id".into(),
                )),
            })
            .collect::<SearchResult<Vec<_>>>()?;
        let index = self.resolve_index(index).await?;
        let task = index
            .add_documents(&docs, Some("id"))
            .await
            .map_err(map_engine_error)?;
        self.wait_for_task(&index.uid, task).await?;
        tracing::debug!(
            engine = "meilisearch",
            count = ids.len(),
            "search document batch committed"
        );
        Ok(ids)
    }

    async fn update_document(&self, index: &str, _id: &str, doc: Value) -> SearchResult<()> {
        #[cfg(feature = "search-meilisearch")]
        {
            let idx = self.resolve_index(index).await?;
            match idx.add_documents(&[doc], Some("id")).await {
                Ok(_task) => Ok(()),
                Err(e) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: e.to_string(),
                }),
            }
        }
        #[cfg(not(feature = "search-meilisearch"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "update_document".into(),
                engine: "meilisearch".into(),
            })
        }
    }

    async fn delete_document(&self, index: &str, id: &str) -> SearchResult<()> {
        self.delete_documents(index, vec![id.to_owned()]).await
    }

    /// Deletes all targeted ids in one task, including when some were already absent.
    async fn delete_documents(&self, index: &str, ids: Vec<String>) -> SearchResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let index = self.resolve_index(index).await?;
        let task = index
            .delete_documents(&ids)
            .await
            .map_err(map_engine_error)?;
        self.wait_for_task(&index.uid, task).await
    }

    #[cfg(feature = "search-meilisearch")]
    async fn get_document(&self, index_name: &str, id: &str) -> SearchResult<Value> {
        let index = self.resolve_index(index_name).await?;
        match index.get_document(id).await {
            Ok(doc) => Ok(doc),
            Err(MeilisearchError::Meilisearch(error))
                if error.error_code == ErrorCode::DocumentNotFound =>
            {
                Err(SearchError::DocumentNotFoundError {
                    index: index_name.into(),
                    id: id.into(),
                })
            }
            Err(MeilisearchError::Meilisearch(error))
                if error.error_code == ErrorCode::IndexNotFound =>
            {
                Err(SearchError::IndexNotFoundError(index_name.into()))
            }
            Err(error) => Err(map_engine_error(error)),
        }
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn get_document(&self, _index: &str, _id: &str) -> SearchResult<Value> {
        Err(SearchError::UnsupportedFeature {
            feature: "get_document".into(),
            engine: "meilisearch".into(),
        })
    }

    async fn clear_index(&self, _index: &str) -> SearchResult<()> {
        #[cfg(feature = "search-meilisearch")]
        {
            let index = self.resolve_index(_index).await?;
            match self.client.delete_index(&index.uid).await {
                Ok(_) => Ok(()),
                Err(e) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: e.to_string(),
                }),
            }
        }
        #[cfg(not(feature = "search-meilisearch"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "clear_index".into(),
                engine: "meilisearch".into(),
            })
        }
    }

    #[cfg(feature = "search-meilisearch")]
    async fn search(&self, request: &SearchRequest) -> SearchResult<SearchResponse> {
        let scoped;
        let request = if request.hybrid_search && request.vector_query.is_some() {
            scoped = request.scoped_hybrid()?;
            &scoped
        } else {
            request
        };
        let filters = render_filter(request.filters.as_ref(), SearchBackend::Meilisearch)?;
        let index = self.resolve_index(&request.index_name).await?;
        let mut query = index.search();
        let vector = request
            .vector_query
            .as_ref()
            .filter(|_| request.hybrid_search);
        let offset = (request.page - 1) * request.per_page;
        let candidate_window = vector
            .filter(|_| request.projection_ids_only)
            .map(|vector| vector.k);

        query.with_query(&request.query);
        if let Some(window) = candidate_window {
            // Meilisearch 1.12 can report one keyword hit at limit=1, then add semantic
            // hits at offset=1. Rank a fixed bounded window of IDs before slicing it.
            query
                .with_limit(window)
                .with_attributes_to_retrieve(meilisearch_sdk::search::Selectors::Some(&["id"]));
        } else {
            query.with_limit(request.per_page).with_offset(offset);
        }
        // Native ranking rules already put relevance before the dynamic sort rule.
        let sort = request
            .sort_by
            .iter()
            .flatten()
            .filter(|sort| sort.field != "_text_match")
            .map(SortBy::native)
            .collect::<SearchResult<Vec<_>>>()?;
        let sort: Vec<_> = sort.iter().map(String::as_str).collect();
        if !sort.is_empty() {
            query.with_sort(&sort);
        }

        let fields = request.search_fields();
        let attributes: Option<Vec<&str>> = fields
            .as_ref()
            .map(|fields| fields.iter().map(String::as_str).collect());
        if let Some(attributes) = attributes.as_deref() {
            query.with_attributes_to_search_on(attributes);
        }
        if let Some(filters) = filters.as_deref() {
            query.with_filter(filters);
        }

        let response: meilisearch_sdk::search::SearchResults<Value> = if let Some(vector) = vector {
            if vector.vector.is_empty() || vector.vector.iter().any(|value| !value.is_finite()) {
                return Err(SearchError::InvalidSchemaError(
                    "Meilisearch hybrid requires a finite vector".into(),
                ));
            }
            // The linked SDK supports the normal query parameters. Add the native hybrid fields on the wire.
            let mut query = serde_json::to_value(query).map_err(|_| {
                SearchError::SerializationError("could not encode Meilisearch query".into())
            })?;
            query["vector"] = json!(vector.vector);
            query["hybrid"] =
                json!({"embedder": vector.field_name, "semanticRatio": request.hybrid_weight()?});
            let response = self
                .native_request(reqwest::Method::POST, &["indexes", &index.uid, "search"])?
                .json(&query)
                .send()
                .await
                .map_err(|error| self.native_error(error))?;
            self.read_vector_response(response).await?.ok_or_else(|| {
                SearchError::UnsupportedFeature {
                    feature: "hybrid_search".into(),
                    engine: "meilisearch".into(),
                }
            })?
        } else {
            query.execute().await.map_err(map_engine_error)?
        };
        let (total_hits, skip) = if candidate_window.is_some() {
            (response.hits.len(), offset)
        } else {
            (response.estimated_total_hits.unwrap_or(0), 0)
        };
        Ok(SearchResponse {
            hits: response
                .hits
                .into_iter()
                .skip(skip)
                .take(request.per_page)
                .map(|hit| hit.result)
                .collect(),
            total_hits,
            page: request.page,
            per_page: request.per_page,
            took_ms: response.processing_time_ms as u64,
            highlights: None,
            vector_scores: None,
        })
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn search(&self, _request: &SearchRequest) -> SearchResult<SearchResponse> {
        Err(SearchError::UnsupportedFeature {
            feature: "search".into(),
            engine: "meilisearch".into(),
        })
    }

    async fn vector_search(
        &self,
        _index: &str,
        _query: &VectorQuery,
    ) -> SearchResult<SearchResponse> {
        // Use direct HTTP call to Meilisearch vector search endpoint (v1.5+)
        #[cfg(feature = "search-meilisearch")]
        {
            let http = HttpClient::new();

            // Build request body strictly per Meilisearch v1.5+ spec
            let mut body = serde_json::json!({
                "vector": _query.vector,
                "k": _query.k as u32,
                "limit": _query.k as u32,
            });

            // Add field name if it's not empty (specifies which vector field to use)
            if !_query.field_name.is_empty() {
                body["vectorField"] = json!(_query.field_name);
            }

            // Add filter if provided (must be valid Meilisearch filter syntax)
            if let Some(filter) = render_filter(_query.filter.as_ref(), SearchBackend::Meilisearch)?
            {
                body["filter"] = json!(filter);
            }

            // Add threshold/similarity threshold if provided
            if let Some(th) = _query.threshold {
                if th.is_finite() && (0.0..=1.0).contains(&th) {
                    body["attributesToRetrieve"] = json!(["*"]); // Ensure we get the score
                                                                 // Note: threshold filtering may need to be done client-side
                                                                 // as Meilisearch returns scores that can be filtered
                }
            }

            let index = self.resolve_index(_index).await?;
            let url = format!("{}/indexes/{}/search", self.config.url, index.uid);
            let mut req = http.post(&url).header("Content-Type", "application/json");
            if !self.config.api_key.is_empty() {
                req = req.header("X-Meili-API-Key", &self.config.api_key);
            }

            let resp = req.json(&body).send().await;
            match resp {
                Ok(r) => {
                    let status = r.status();
                    let jsonv: serde_json::Value =
                        r.json().await.map_err(|e| SearchError::EngineApiError {
                            code: 500,
                            message: e.to_string(),
                        })?;
                    if !status.is_success() {
                        return Err(SearchError::EngineApiError {
                            code: status.as_u16(),
                            message: jsonv.to_string(),
                        });
                    }

                    // Extract results and apply threshold filter if needed
                    let mut hits = jsonv
                        .get("results")
                        .or_else(|| jsonv.get("hits"))
                        .and_then(|h| h.as_array())
                        .cloned()
                        .unwrap_or_default();

                    // Filter by threshold if provided (comparing _rankingScore)
                    if let Some(th) = _query.threshold {
                        hits.retain(|hit| {
                            hit.get("_rankingScore")
                                .and_then(|s| s.as_f64())
                                .map(|s| s >= th as f64)
                                .unwrap_or(true)
                        });
                    }

                    Ok(SearchResponse {
                        hits: hits.into_iter().collect(),
                        total_hits: jsonv
                            .get("nbHits")
                            .or_else(|| jsonv.get("resultsCount"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize,
                        page: 1,
                        per_page: _query.k,
                        took_ms: jsonv
                            .get("processingTimeMs")
                            .or_else(|| jsonv.get("duration"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0),
                        highlights: None,
                        vector_scores: None,
                    })
                }
                Err(e) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: e.to_string(),
                }),
            }
        }
        #[cfg(not(feature = "search-meilisearch"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "vector_search".into(),
                engine: "meilisearch".into(),
            })
        }
    }

    /// Blends keyword and vector matches in one engine request with one page and filter.
    async fn hybrid_search(&self, request: &SearchRequest) -> SearchResult<SearchResponse> {
        let mut request = request.clone();
        request.hybrid_search = true;
        if request.query.trim().is_empty() {
            request.hybrid_alpha = Some(1.0);
        }
        self.search(&request).await
    }

    fn backend_name(&self) -> &'static str {
        "meilisearch"
    }
    fn supports_vector_search(&self) -> bool {
        true
    }
    fn supports_hybrid_search(&self) -> bool {
        true
    }
}
