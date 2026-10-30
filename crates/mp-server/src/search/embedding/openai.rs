use crate::search::embedding::traits::EmbeddingProvider;
use crate::search::error::{SearchError, SearchResult};
use async_trait::async_trait;
use serde_json::json;

pub struct OpenAiEmbeddingProvider {
    #[allow(dead_code)]
    api_key: String,
    #[allow(dead_code)]
    model: String,
}

impl OpenAiEmbeddingProvider {
    pub fn new(api_key: String, model: String) -> Self {
        Self { api_key, model }
    }
}

#[async_trait]
impl EmbeddingProvider for OpenAiEmbeddingProvider {
    async fn embed_text(&self, text: &str) -> SearchResult<Vec<f32>> {
        let client = reqwest::Client::new();
        let url = "https://api.openai.com/v1/embeddings";
        let body = json!({"model": self.model, "input": text});
        let resp = client
            .post(url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| SearchError::EmbeddingError {
                provider: "openai".into(),
                message: e.to_string(),
            })?;

        if !resp.status().is_success() {
            let s = resp.text().await.unwrap_or_default();
            return Err(SearchError::EmbeddingError {
                provider: "openai".into(),
                message: s,
            });
        }

        let j: serde_json::Value = resp.json().await.map_err(|e| SearchError::EmbeddingError {
            provider: "openai".into(),
            message: e.to_string(),
        })?;
        let emb = j
            .get("data")
            .and_then(|d| d.get(0))
            .and_then(|o| o.get("embedding"));
        if let Some(arr) = emb.and_then(|v| v.as_array()) {
            let v: Vec<f32> = arr
                .iter()
                .filter_map(|n| n.as_f64().map(|f| f as f32))
                .collect();
            Ok(v)
        } else {
            Err(SearchError::EmbeddingError {
                provider: "openai".into(),
                message: "missing embedding in response".into(),
            })
        }
    }

    async fn embed_batch(&self, texts: &[String]) -> SearchResult<Vec<Vec<f32>>> {
        let client = reqwest::Client::new();
        let url = "https://api.openai.com/v1/embeddings";
        let body = json!({"model": self.model, "input": texts});
        let resp = client
            .post(url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| SearchError::EmbeddingError {
                provider: "openai".into(),
                message: e.to_string(),
            })?;

        if !resp.status().is_success() {
            let s = resp.text().await.unwrap_or_default();
            return Err(SearchError::EmbeddingError {
                provider: "openai".into(),
                message: s,
            });
        }

        let j: serde_json::Value = resp.json().await.map_err(|e| SearchError::EmbeddingError {
            provider: "openai".into(),
            message: e.to_string(),
        })?;
        let data = j
            .get("data")
            .and_then(|d| d.as_array())
            .ok_or(SearchError::EmbeddingError {
                provider: "openai".into(),
                message: "missing data".into(),
            })?;
        let mut out = Vec::new();
        for item in data.iter() {
            if let Some(arr) = item.get("embedding").and_then(|v| v.as_array()) {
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
        vec![
            "text-embedding-ada-002".to_string(),
            "text-embedding-3-small".to_string(),
        ]
    }

    fn default_dimension(&self) -> usize {
        1536
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_openai_embedding_provider_creation() {
        let provider = OpenAiEmbeddingProvider::new(
            "test-key".to_string(),
            "text-embedding-3-small".to_string(),
        );

        // OpenAI provider default dimension
        assert_eq!(provider.default_dimension(), 1536);

        let models = provider.supported_models();
        assert!(models.contains(&"text-embedding-3-small".to_string()));
        assert!(models.contains(&"text-embedding-ada-002".to_string()));
    }

    #[test]
    fn test_openai_supported_models() {
        let provider = OpenAiEmbeddingProvider::new(
            "test-key".to_string(),
            "text-embedding-3-small".to_string(),
        );

        let models = provider.supported_models();
        assert_eq!(models.len(), 2);
        assert!(models.contains(&"text-embedding-3-small".to_string()));
    }
}
