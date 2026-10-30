use crate::search::embedding::traits::EmbeddingProvider;
use crate::search::error::{SearchError, SearchResult};
use async_trait::async_trait;
use serde_json::json;

pub struct LocalHttpEmbeddingProvider {
    endpoint: String,
    timeout_ms: u64,
}

impl LocalHttpEmbeddingProvider {
    pub fn new(endpoint: &str, timeout_ms: u64) -> SearchResult<Self> {
        Ok(Self {
            endpoint: endpoint.to_string(),
            timeout_ms,
        })
    }
}

#[async_trait]
impl EmbeddingProvider for LocalHttpEmbeddingProvider {
    async fn embed_text(&self, text: &str) -> SearchResult<Vec<f32>> {
        let client = reqwest::Client::new();
        let timeout = std::time::Duration::from_millis(self.timeout_ms);

        let resp = tokio::time::timeout(
            timeout,
            client
                .post(&self.endpoint)
                .json(&json!({"input": text}))
                .send(),
        )
        .await
        .map_err(|_| SearchError::TimeoutError {
            timeout_ms: self.timeout_ms,
        })?
        .map_err(|e| SearchError::EmbeddingError {
            provider: "local_http".into(),
            message: e.to_string(),
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let s = resp.text().await.unwrap_or_default();
            return Err(SearchError::EmbeddingError {
                provider: "local_http".into(),
                message: format!("HTTP {}: {}", status, s),
            });
        }

        let j: serde_json::Value = resp.json().await.map_err(|e| SearchError::EmbeddingError {
            provider: "local_http".into(),
            message: e.to_string(),
        })?;

        if let Some(arr) = j.get("embedding").and_then(|v| v.as_array()) {
            let v: Vec<f32> = arr
                .iter()
                .filter_map(|n| n.as_f64().map(|f| f as f32))
                .collect();
            Ok(v)
        } else {
            Err(SearchError::EmbeddingError {
                provider: "local_http".into(),
                message: "missing embedding in response".into(),
            })
        }
    }

    async fn embed_batch(&self, texts: &[String]) -> SearchResult<Vec<Vec<f32>>> {
        let client = reqwest::Client::new();
        let timeout = std::time::Duration::from_millis(self.timeout_ms);

        let resp = tokio::time::timeout(
            timeout,
            client
                .post(&self.endpoint)
                .json(&json!({"input": texts}))
                .send(),
        )
        .await
        .map_err(|_| SearchError::TimeoutError {
            timeout_ms: self.timeout_ms,
        })?
        .map_err(|e| SearchError::EmbeddingError {
            provider: "local_http".into(),
            message: e.to_string(),
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let s = resp.text().await.unwrap_or_default();
            return Err(SearchError::EmbeddingError {
                provider: "local_http".into(),
                message: format!("HTTP {}: {}", status, s),
            });
        }

        let j: serde_json::Value = resp.json().await.map_err(|e| SearchError::EmbeddingError {
            provider: "local_http".into(),
            message: e.to_string(),
        })?;

        let data =
            j.get("embeddings")
                .and_then(|v| v.as_array())
                .ok_or(SearchError::EmbeddingError {
                    provider: "local_http".into(),
                    message: "missing embeddings in response".into(),
                })?;

        let mut out = Vec::new();
        for item in data.iter() {
            if let Some(arr) = item.as_array() {
                let v: Vec<f32> = arr
                    .iter()
                    .filter_map(|n| n.as_f64().map(|f| f as f32))
                    .collect();
                out.push(v);
            }
        }
        Ok(out)
    }

    fn supported_models(&self) -> Vec<String> {
        vec!["local_http".to_string()]
    }

    fn default_dimension(&self) -> usize {
        768 // Default dimension for local HTTP endpoint
    }
}
