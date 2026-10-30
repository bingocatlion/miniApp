#[cfg(all(
    test,
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod tests {
    // ============================================================================
    // OpenAI Embedding Provider Tests
    // ============================================================================

    #[test]
    fn test_openai_provider_config() {
        #[cfg(feature = "search-embedding-openai")]
        {
            use mp_server::search::embedding::openai::OpenAiEmbeddingProvider;
            use mp_server::search::embedding::traits::EmbeddingProvider;

            let provider = OpenAiEmbeddingProvider::new(
                "test-key".to_string(),
                "text-embedding-ada-002".to_string(),
            );

            assert_eq!(provider.supported_models()[0], "text-embedding-ada-002");
            assert_eq!(provider.default_dimension(), 1536);
        }
    }

    #[test]
    fn test_openai_provider_model_support() {
        #[cfg(feature = "search-embedding-openai")]
        {
            use mp_server::search::embedding::openai::OpenAiEmbeddingProvider;
            use mp_server::search::embedding::traits::EmbeddingProvider;

            let provider = OpenAiEmbeddingProvider::new(
                "key".to_string(),
                "text-embedding-3-small".to_string(),
            );

            let models = provider.supported_models();
            assert!(models.contains(&"text-embedding-ada-002".to_string()));
            assert!(models.contains(&"text-embedding-3-small".to_string()));
        }
    }

    #[tokio::test]
    #[ignore] // Requires real OpenAI API key
    #[cfg(feature = "search-embedding-openai")]
    async fn test_openai_embed_text_integration() {
        use mp_server::search::embedding::openai::OpenAiEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        let api_key = std::env::var("OPENAI_API_KEY").expect("OPENAI_API_KEY not set");
        let provider = OpenAiEmbeddingProvider::new(api_key, "text-embedding-ada-002".to_string());

        let result = provider.embed_text("hello world").await;
        assert!(result.is_ok(), "Should successfully embed text");
        let embedding = result.unwrap();
        assert_eq!(
            embedding.len(),
            1536,
            "Ada-002 should return 1536-dim embeddings"
        );
        // All values should be floats
        for val in embedding.iter() {
            assert!(val.is_finite(), "Embedding values should be finite");
        }
    }

    #[tokio::test]
    #[ignore] // Requires real OpenAI API key
    #[cfg(feature = "search-embedding-openai")]
    async fn test_openai_embed_batch_integration() {
        use mp_server::search::embedding::openai::OpenAiEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        let api_key = std::env::var("OPENAI_API_KEY").expect("OPENAI_API_KEY not set");
        let provider = OpenAiEmbeddingProvider::new(api_key, "text-embedding-ada-002".to_string());

        let texts = vec!["hello world".to_string(), "rust programming".to_string()];
        let result = provider.embed_batch(&texts).await;
        assert!(result.is_ok(), "Should successfully embed batch");
        let embeddings = result.unwrap();
        assert_eq!(embeddings.len(), 2, "Should return 2 embeddings");
        assert_eq!(
            embeddings[0].len(),
            1536,
            "Each embedding should be 1536-dim"
        );
    }

    // ============================================================================
    // Local Embedding Provider Tests
    // ============================================================================

    #[test]
    fn test_local_provider_config() {
        use mp_server::search::embedding::local::LocalHttpEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        let provider = LocalHttpEmbeddingProvider::new("http://localhost:5000/embed", 2_000)
            .expect("local provider config");

        // Provider renamed upstream to LocalHttpEmbeddingProvider; its model id is "local_http".
        assert_eq!(provider.supported_models()[0], "local_http");
        assert_eq!(provider.default_dimension(), 768);
    }

    #[tokio::test]
    #[ignore] // Requires local embedding service running
    #[cfg(feature = "search-embedding-openai")]
    async fn test_local_embed_text_integration() {
        use mp_server::search::embedding::local::LocalHttpEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        let provider = LocalHttpEmbeddingProvider::new("http://localhost:5000/embed", 2_000)
            .expect("local provider config");

        // Assuming local service returns JSON with "embedding" field
        let result = provider.embed_text("test text").await;
        // This will fail if service is not running, but shouldn't panic
        let _ = result;
    }

    #[tokio::test]
    #[ignore] // Requires local embedding service running
    #[cfg(feature = "search-embedding-openai")]
    async fn test_local_embed_batch_integration() {
        use mp_server::search::embedding::local::LocalHttpEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        let provider = LocalHttpEmbeddingProvider::new("http://localhost:5000/embed", 2_000)
            .expect("local provider config");

        let texts = vec!["text 1".to_string(), "text 2".to_string()];
        let result = provider.embed_batch(&texts).await;
        // This will fail if service is not running, but shouldn't panic
        let _ = result;
    }

    // ============================================================================
    // SearchClient with Embedding Tests
    // ============================================================================

    #[tokio::test]
    #[cfg(feature = "search-embedding-openai")]
    async fn test_search_client_with_embedding() {
        use mp_server::search::client::SearchClient;
        use mp_server::search::config::{
            MeilisearchConfig, MultilingualConfig, RetryConfig, SearchBackend, SearchConfig,
            VectorConfig,
        };
        use mp_server::search::embedding::openai::OpenAiEmbeddingProvider;

        let config = SearchConfig {
            embedding: None,
            default_engine: SearchBackend::Meilisearch,
            typesense: None,
            meilisearch: Some(MeilisearchConfig {
                url: "http://localhost:7700".to_string(),
                api_key: "masterKey".to_string(),
                timeout_ms: 2000,
                vector: VectorConfig {
                    enabled: true,
                    default_dimension: 768,
                    hnsw: None,
                },
                multilingual: MultilingualConfig {
                    default_language: "en".into(),
                    supported_languages: vec![],
                },
            }),
            retry: RetryConfig {
                max_attempts: 1,
                initial_backoff_ms: 10,
                max_backoff_ms: 10,
            },
        };

        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

        // Add embedding provider (this won't actually call OpenAI without real key)
        let embedding_provider = OpenAiEmbeddingProvider::new(
            "fake-key".to_string(),
            "text-embedding-ada-002".to_string(),
        );
        let client_with_embedding = client.with_embedding(Box::new(embedding_provider));

        // The client should now have embedding provider attached
        // Further operations would use it for document embedding
        assert_eq!(client_with_embedding.backend_name(), "meilisearch");
    }
}
