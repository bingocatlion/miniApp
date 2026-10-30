use crate::search::error::SearchResult;
use async_trait::async_trait;

#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    async fn embed_text(&self, text: &str) -> SearchResult<Vec<f32>>;
    async fn embed_batch(&self, texts: &[String]) -> SearchResult<Vec<Vec<f32>>>;
    fn supported_models(&self) -> Vec<String>;
    fn default_dimension(&self) -> usize;
}
#[cfg(test)]
mod tests {
    use super::*;

    // Mock implementation for testing the trait
    struct MockEmbeddingProvider {
        dimension: usize,
    }

    #[async_trait]
    impl EmbeddingProvider for MockEmbeddingProvider {
        async fn embed_text(&self, _text: &str) -> SearchResult<Vec<f32>> {
            Ok(vec![0.5; self.dimension])
        }

        async fn embed_batch(&self, texts: &[String]) -> SearchResult<Vec<Vec<f32>>> {
            Ok(texts.iter().map(|_| vec![0.5; self.dimension]).collect())
        }

        fn supported_models(&self) -> Vec<String> {
            vec!["test-model".to_string()]
        }

        fn default_dimension(&self) -> usize {
            self.dimension
        }
    }

    #[test]
    fn test_embedding_provider_trait_mock() {
        let provider = MockEmbeddingProvider { dimension: 384 };
        assert_eq!(provider.default_dimension(), 384);
        assert!(!provider.supported_models().is_empty());
    }

    #[tokio::test]
    async fn test_mock_embed_text() {
        let provider = MockEmbeddingProvider { dimension: 384 };
        let result = provider.embed_text("test").await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 384);
    }

    #[tokio::test]
    async fn test_mock_embed_batch() {
        let provider = MockEmbeddingProvider { dimension: 768 };
        let texts = vec!["a".to_string(), "b".to_string()];
        let result = provider.embed_batch(&texts).await;
        assert!(result.is_ok());
        let embeddings = result.unwrap();
        assert_eq!(embeddings.len(), 2);
        assert_eq!(embeddings[0].len(), 768);
    }

    #[tokio::test]
    async fn test_mock_embed_text_empty() {
        let provider = MockEmbeddingProvider { dimension: 384 };
        let result = provider.embed_text("").await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 384);
    }

    #[tokio::test]
    async fn test_mock_embed_batch_empty() {
        let provider = MockEmbeddingProvider { dimension: 384 };
        let texts: Vec<String> = vec![];
        let result = provider.embed_batch(&texts).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn test_mock_embed_batch_single_item() {
        let provider = MockEmbeddingProvider { dimension: 512 };
        let texts = vec!["single text".to_string()];
        let result = provider.embed_batch(&texts).await;
        assert!(result.is_ok());
        let embeddings = result.unwrap();
        assert_eq!(embeddings.len(), 1);
        assert_eq!(embeddings[0].len(), 512);
    }

    #[cfg(feature = "search-embedding-openai")]
    #[test]
    fn test_openai_embedding_provider_creation() {
        use crate::search::embedding::openai::OpenAiEmbeddingProvider;

        let provider = OpenAiEmbeddingProvider::new(
            "test-key".to_string(),
            "text-embedding-3-small".to_string(),
        );

        assert_eq!(provider.default_dimension(), 1536);

        let models = provider.supported_models();
        assert!(models.contains(&"text-embedding-3-small".to_string()));
        assert!(models.contains(&"text-embedding-ada-002".to_string()));
    }
}
