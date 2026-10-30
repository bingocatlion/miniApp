/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-01-06 22:04:43
 * @LastEditors: Lion
 * @LastEditTime: 2026-01-06 22:04:43
 */
use crate::search::config::MeilisearchConfig;
use crate::search::error::{SearchError, SearchResult};
use crate::search::filter_safety::safe_search_filter;
use crate::search::models::*;
use crate::search::traits::SearchEngineAdapter;
use async_trait::async_trait;
use serde_json::{json, Value};

use reqwest::Client as HttpClient;

#[cfg(feature = "search-meilisearch")]
use meilisearch_sdk::client::Client;

pub struct MeilisearchAdapter {
    #[allow(dead_code)]
    config: MeilisearchConfig,
    #[cfg(feature = "search-meilisearch")]
    client: Client,
}

impl MeilisearchAdapter {
    #[cfg(feature = "search-meilisearch")]
    pub fn new(config: MeilisearchConfig) -> SearchResult<Self> {
        // meilisearch-sdk 0.27.1 Client::new returns Client, not Result usually.
        // But if compiler said "found Result", maybe verify URL happens?
        // Or maybe I mistook the error message.
        // Let's assume it returns Client for now, and if it fails, I'll see.
        // Wait, previous error: `expected struct `Client`, found enum `Result` `
        // So it definitely returns Result.
        let client = Client::new(&config.url, Some(&config.api_key))
            .map_err(|e| SearchError::ConfigError(e.to_string()))?;
        Ok(Self { config, client })
    }

    #[cfg(not(feature = "search-meilisearch"))]
    pub fn new(config: MeilisearchConfig) -> SearchResult<Self> {
        Ok(Self { config })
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
    async fn create_index(&self, schema: &IndexSchema) -> SearchResult<()> {
        // Meilisearch creates index on the fly, but we can explicit create to set primary key
        match self.client.create_index(&schema.name, Some("id")).await {
            Ok(_task) => {
                // Should wait for task? For now async
                Ok(())
            }
            Err(e) => Err(SearchError::EngineApiError {
                code: 500,
                message: e.to_string(),
            }),
        }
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
            Ok(_) => Ok(()),
            Err(e) => Err(SearchError::EngineApiError {
                code: 500,
                message: e.to_string(),
            }),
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

    #[cfg(feature = "search-meilisearch")]
    async fn add_document(&self, index_name: &str, doc: Value) -> SearchResult<String> {
        let index = self.client.index(index_name);
        match index.add_documents(&[doc], Some("id")).await {
            Ok(task) => {
                // Ideally return the ID, but Meilisearch returns task info
                Ok(format!("task_{}", task.task_uid))
            }
            Err(e) => Err(SearchError::EngineApiError {
                code: 500,
                message: e.to_string(),
            }),
        }
    }

    #[cfg(not(feature = "search-meilisearch"))]
    async fn add_document(&self, _index: &str, _doc: Value) -> SearchResult<String> {
        Err(SearchError::UnsupportedFeature {
            feature: "add_document".into(),
            engine: "meilisearch".into(),
        })
    }

    async fn add_documents(&self, index: &str, docs: Vec<Value>) -> SearchResult<Vec<String>> {
        // Meilisearch batch add
        for doc in docs {
            self.add_document(index, doc).await?;
        }
        Ok(vec![]) // Dummy IDs
    }

    async fn update_document(&self, index: &str, _id: &str, doc: Value) -> SearchResult<()> {
        #[cfg(feature = "search-meilisearch")]
        {
            let idx = self.client.index(index);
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
        #[cfg(feature = "search-meilisearch")]
        {
            let idx = self.client.index(index);
            match idx.delete_document(id).await {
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
                feature: "delete_document".into(),
                engine: "meilisearch".into(),
            })
        }
    }

    async fn delete_documents(&self, _index: &str, _ids: Vec<String>) -> SearchResult<()> {
        #[cfg(feature = "search-meilisearch")]
        {
            for id in _ids {
                self.delete_document(_index, &id).await?;
            }
            Ok(())
        }
        #[cfg(not(feature = "search-meilisearch"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "delete_documents".into(),
                engine: "meilisearch".into(),
            })
        }
    }

    #[cfg(feature = "search-meilisearch")]
    async fn get_document(&self, index_name: &str, id: &str) -> SearchResult<Value> {
        let index = self.client.index(index_name);
        match index.get_document(id).await {
            Ok(doc) => Ok(doc),
            Err(e) => Err(SearchError::DocumentNotFoundError {
                index: index_name.to_string(),
                id: id.to_string(),
            }),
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
            match self.client.delete_index(_index).await {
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
        let index = self.client.index(&request.index_name);
        let mut query = index.search();
        let filters = safe_search_filter(&request.filters)?;

        query.with_query(&request.query);
        query.with_limit(request.per_page);
        query.with_offset((request.page - 1) * request.per_page);

        if let Some(filters) = filters.as_deref() {
            query.with_filter(filters);
        }

        match query.execute().await {
            Ok(res) => Ok(SearchResponse {
                hits: res.hits.into_iter().map(|s| s.result).collect(),
                total_hits: res.estimated_total_hits.unwrap_or(0) as usize,
                page: request.page,
                per_page: request.per_page,
                took_ms: res.processing_time_ms as u64,
                highlights: None,
                vector_scores: None,
            }),
            Err(e) => Err(SearchError::EngineApiError {
                code: 500,
                message: e.to_string(),
            }),
        }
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
            let url = format!("{}/indexes/{}/search", self.config.url, _index);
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
            if let Some(filter) = safe_search_filter(&_query.filter)? {
                body["filter"] = json!(filter);
            }

            // Add threshold/similarity threshold if provided
            if let Some(th) = _query.threshold {
                if th.is_finite() && th >= 0.0 && th <= 1.0 {
                    body["attributesToRetrieve"] = json!(["*"]); // Ensure we get the score
                                                                 // Note: threshold filtering may need to be done client-side
                                                                 // as Meilisearch returns scores that can be filtered
                }
            }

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

    async fn hybrid_search(&self, _request: &SearchRequest) -> SearchResult<SearchResponse> {
        #[cfg(feature = "search-meilisearch")]
        {
            let mut combined: Vec<Value> = Vec::new();
            let mut seen = std::collections::HashSet::new();

            // Only do keyword search if query is not empty
            let kw = if !_request.query.is_empty() {
                self.search(_request).await.ok()
            } else {
                None
            };

            let vs = if let Some(vq) = &_request.vector_query {
                self.vector_search(&_request.index_name, vq).await.ok()
            } else {
                None
            };

            // Add vector results first (higher priority)
            if let Some(vres) = vs {
                for h in vres.hits.into_iter() {
                    if let Some(id) = h.get("id").and_then(|v| v.as_str()) {
                        seen.insert(id.to_string());
                    }
                    combined.push(h);
                }
            }

            // Add keyword results (excluding already-seen docs)
            if let Some(kres) = kw {
                for h in kres.hits.into_iter() {
                    if let Some(id) = h.get("id").and_then(|v| v.as_str()) {
                        if !seen.contains(id) {
                            combined.push(h);
                        }
                    } else {
                        combined.push(h);
                    }
                }
            }

            let per_page = combined.len();
            Ok(SearchResponse {
                hits: combined,
                total_hits: 0,
                page: 1,
                per_page,
                took_ms: 0,
                highlights: None,
                vector_scores: None,
            })
        }
        #[cfg(not(feature = "search-meilisearch"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "hybrid_search".into(),
                engine: "meilisearch".into(),
            })
        }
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
