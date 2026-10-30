#[cfg(all(
    test,
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod tests {
    use mp_server::search::client::SearchClient;
    use mp_server::search::config::{
        HnswConfig, MeilisearchConfig, MultilingualConfig, RetryConfig, SearchBackend,
        SearchConfig, TypesenseConfig, VectorConfig,
    };
    use mp_server::search::models::{FieldDefinition, FieldType, IndexSchema, SearchRequest};
    use serde_json::json;
    use std::time::Duration;
    use tokio::time::sleep;

    /// Throwaway Typesense of `MP_TEST_ENV_TYPESENSE=1 scripts/migrate/test-env.sh run -- ...`. A missing URL fails
    /// the test instead of reaching a developer server on 8108 or skipping (AI-TDD strict mode).
    fn typesense_url() -> String {
        std::env::var("MP_TEST_TYPESENSE_URL").expect(
            "MP_TEST_TYPESENSE_URL must point at a throwaway Typesense; run under \
             `MP_TEST_ENV_TYPESENSE=1 scripts/migrate/test-env.sh run -- ...`",
        )
    }

    fn typesense_api_key() -> String {
        std::env::var("MP_TEST_TYPESENSE_API_KEY").expect("MP_TEST_TYPESENSE_API_KEY (test-env)")
    }

    fn get_test_config() -> SearchConfig {
        SearchConfig {
            embedding: None,
            default_engine: SearchBackend::Meilisearch,
            typesense: Some(TypesenseConfig {
                nodes: vec![typesense_url()],
                api_key: typesense_api_key(),
                connection_timeout_ms: 1000,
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
            meilisearch: Some(MeilisearchConfig {
                url: "http://localhost:7700".to_string(),
                api_key: "masterKey".to_string(),
                timeout_ms: 1000,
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
        }
    }

    #[tokio::test]
    #[cfg(feature = "search-meilisearch")]
    async fn test_meilisearch_integration() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Meilisearch;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

        // Wait for container to be ready
        let mut healthy = false;
        for _ in 0..10 {
            if client
                .check_health()
                .await
                .map(|h| h.healthy)
                .unwrap_or(false)
            {
                healthy = true;
                break;
            }
            sleep(Duration::from_millis(500)).await;
        }
        assert!(healthy, "Meilisearch container not healthy");

        // Create Index
        let schema = IndexSchema {
            name: "books".to_string(),
            fields: vec![FieldDefinition {
                name: "title".to_string(),
                field_type: FieldType::String,
                searchable: true,
                filterable: false,
                sortable: false,
                optional: false,
                vector_config: None,
                multilingual_config: None,
            }],
            default_sorting_field: None,
        };
        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");

        // Add Document
        let doc = json!({
            "id": "1",
            "title": "The Rust Programming Language"
        });
        client
            .add_document("books", doc)
            .await
            .expect("Failed to add document");

        // Wait for indexing
        sleep(Duration::from_millis(1000)).await;

        // Search
        let req = SearchRequest {
            index_name: "books".to_string(),
            query: "Rust".to_string(),
            vector_query: None,
            hybrid_search: false,
            hybrid_alpha: None,
            filters: None,
            sort_by: None,
            page: 1,
            per_page: 10,
            highlight_fields: None,
            language: None,
        };

        // Retry search a few times as indexing might not be instantaneous
        let mut found = false;
        for _ in 0..5 {
            let res = client.search(&req).await.expect("Search failed");
            if res.total_hits > 0 {
                assert_eq!(res.hits.len(), 1);
                assert_eq!(res.hits[0]["title"], "The Rust Programming Language");
                found = true;
                break;
            }
            sleep(Duration::from_millis(500)).await;
        }
        assert!(found, "Document not found after indexing");

        // Cleanup
        client
            .delete_index("books")
            .await
            .expect("Failed to delete index");
    }

    #[tokio::test]
    #[cfg(feature = "search-typesense")]
    async fn test_typesense_integration() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Typesense;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

        // Wait for container to be ready
        let mut healthy = false;
        for _ in 0..10 {
            if client
                .check_health()
                .await
                .map(|h| h.healthy)
                .unwrap_or(false)
            {
                healthy = true;
                break;
            }
            sleep(Duration::from_millis(500)).await;
        }
        assert!(healthy, "Typesense container not healthy");

        // Create Index
        let schema = IndexSchema {
            name: "movies".to_string(),
            fields: vec![FieldDefinition {
                name: "title".to_string(),
                field_type: FieldType::String,
                searchable: true,
                filterable: false,
                sortable: false,
                optional: false,
                vector_config: None,
                multilingual_config: None,
            }],
            default_sorting_field: None,
        };
        // Ensure clean state
        let _ = client.delete_index("movies").await;

        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");

        // Add Document
        let doc = json!({
            "id": "1",
            "title": "Inception"
        });
        client
            .add_document("movies", doc)
            .await
            .expect("Failed to add document");

        // Wait for indexing
        sleep(Duration::from_millis(100)).await;

        // Search
        let req = SearchRequest {
            index_name: "movies".to_string(),
            query: "Inception".to_string(),
            vector_query: None,
            hybrid_search: false,
            hybrid_alpha: None,
            filters: None,
            sort_by: None,
            page: 1,
            per_page: 10,
            highlight_fields: None,
            language: None,
        };

        let res = client.search(&req).await.expect("Search failed");
        assert!(res.total_hits > 0);
        assert_eq!(res.hits[0]["title"], "Inception");

        // Cleanup
        client
            .delete_index("movies")
            .await
            .expect("Failed to delete index");
    }
}
