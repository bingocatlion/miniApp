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
    #[ignore = "slow: calls the paid OpenAI embeddings API; needs a real OPENAI_API_KEY, run with --ignored"]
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
    #[ignore = "slow: calls the paid OpenAI embeddings API; needs a real OPENAI_API_KEY, run with --ignored"]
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

    /// One-shot local HTTP embedding service: answers the next request with `body` and returns the request text.
    #[cfg(feature = "search-embedding-openai")]
    async fn serve_once(body: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock embedding service");
        let url = format!("http://{}/embed", listener.local_addr().expect("addr"));
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = socket.read(&mut buf).await.expect("read request");
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if rest.len() >= len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            String::from_utf8_lossy(&request).into_owned()
        });
        (url, handle)
    }

    #[tokio::test]
    #[cfg(feature = "search-embedding-openai")]
    async fn test_local_embed_text_integration() {
        use mp_server::search::embedding::local::LocalHttpEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        // Upstream called a service on localhost:5000 and asserted nothing; a mock service makes it a real test.
        let (url, request) = serve_once(r#"{"embedding":[0.25,-0.5,1.0]}"#).await;
        let provider = LocalHttpEmbeddingProvider::new(&url, 2_000).expect("local provider config");

        let embedding = provider.embed_text("test text").await.expect("embed text");
        assert_eq!(embedding, vec![0.25, -0.5, 1.0]);
        assert!(request
            .await
            .expect("mock service")
            .contains(r#""input":"test text""#));
    }

    #[tokio::test]
    #[cfg(feature = "search-embedding-openai")]
    async fn test_local_embed_batch_integration() {
        use mp_server::search::embedding::local::LocalHttpEmbeddingProvider;
        use mp_server::search::embedding::traits::EmbeddingProvider;

        let (url, request) = serve_once(r#"{"embeddings":[[1.0,2.0],[3.0,4.0]]}"#).await;
        let provider = LocalHttpEmbeddingProvider::new(&url, 2_000).expect("local provider config");

        let texts = vec!["text 1".to_string(), "text 2".to_string()];
        let embeddings = provider.embed_batch(&texts).await.expect("embed batch");
        assert_eq!(embeddings, vec![vec![1.0, 2.0], vec![3.0, 4.0]]);
        assert!(request
            .await
            .expect("mock service")
            .contains(r#""input":["text 1","text 2"]"#));
    }

    // ============================================================================
    // SearchClient with Embedding Tests
    // ============================================================================

    #[tokio::test]
    // Builds a Meilisearch-backed client: needs that backend compiled in, not only the OpenAI provider.
    #[cfg(all(feature = "search-embedding-openai", feature = "search-meilisearch"))]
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
