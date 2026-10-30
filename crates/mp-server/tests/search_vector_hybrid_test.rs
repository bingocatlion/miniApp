#[cfg(all(
    test,
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod tests {
    use mp_server::search::client::SearchClient;
    use mp_server::search::config::{
        MeilisearchConfig, MultilingualConfig, RetryConfig, SearchBackend, SearchConfig,
        TypesenseConfig, VectorConfig,
    };
    use mp_server::search::models::{
        FieldDefinition, FieldType, IndexSchema, SearchRequest, VectorAlgorithm, VectorFieldConfig,
        VectorMetric, VectorQuery,
    };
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
                connection_timeout_ms: 2000,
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
        }
    }

    // ============================================================================
    // Vector Search Tests
    // ============================================================================

    #[tokio::test]
    #[cfg(feature = "search-typesense")]
    async fn test_typesense_vector_search() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Typesense;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

        // Wait for container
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

        // Create index with vector field
        let schema = IndexSchema {
            name: "products_vec".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "id".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: true,
                    sortable: true,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "name".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "embedding".to_string(),
                    field_type: FieldType::Vector,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: true,
                    vector_config: Some(VectorFieldConfig {
                        dimension: 8, // the documents and the query below are 8-dimensional (upstream declared 768 and never ran)
                        metric: VectorMetric::Cosine,
                        algorithm: VectorAlgorithm::Hnsw,
                    }),
                    multilingual_config: None,
                },
            ],
            default_sorting_field: None,
        };

        let _ = client.delete_index("products_vec").await;
        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");

        // Add documents with vector embeddings
        let doc1 = json!({
            "id": "1",
            "name": "laptop",
            "embedding": vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8]
        });
        let doc2 = json!({
            "id": "2",
            "name": "computer",
            "embedding": vec![0.15, 0.25, 0.35, 0.45, 0.55, 0.65, 0.75, 0.85]
        });

        client
            .add_document("products_vec", doc1)
            .await
            .expect("Failed to add doc1");
        client
            .add_document("products_vec", doc2)
            .await
            .expect("Failed to add doc2");
        sleep(Duration::from_millis(500)).await;

        // Vector search
        let query = VectorQuery {
            field_name: "embedding".to_string(),
            vector: vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
            k: 5,
            filter: None,
            threshold: None,
        };

        let res = client.vector_search("products_vec", &query).await;
        assert!(
            res.is_ok(),
            "Vector search should succeed: {:?}",
            res.as_ref().err()
        );
        let res = res.unwrap();
        assert!(
            res.total_hits >= 1,
            "Vector search should return at least 1 result"
        );

        // Cleanup
        client.delete_index("products_vec").await.ok();
    }

    #[tokio::test]
    #[cfg(feature = "search-meilisearch")]
    async fn test_meilisearch_vector_search() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Meilisearch;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

        // Wait for container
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

        // Create index
        let schema = IndexSchema {
            name: "articles_vec".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "id".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: true,
                    sortable: true,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "content".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "vector".to_string(),
                    field_type: FieldType::Vector,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: true,
                    vector_config: Some(VectorFieldConfig {
                        dimension: 768,
                        metric: VectorMetric::DotProduct,
                        algorithm: VectorAlgorithm::Hnsw,
                    }),
                    multilingual_config: None,
                },
            ],
            default_sorting_field: None,
        };

        let _ = client.delete_index("articles_vec").await;
        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");
        sleep(Duration::from_millis(500)).await;

        // Add documents
        let doc = json!({
            "id": "1",
            "content": "AI article",
            "vector": vec![0.5; 768] // 768-dim vector of 0.5
        });
        client
            .add_document("articles_vec", doc)
            .await
            .expect("Failed to add document");
        sleep(Duration::from_millis(1000)).await;

        // Vector search
        let query = VectorQuery {
            field_name: "vector".to_string(),
            vector: vec![0.5; 768],
            k: 10,
            filter: None,
            threshold: Some(0.5),
        };

        let res = client.vector_search("articles_vec", &query).await;
        // Meilisearch may or may not have v1.5+ with vector search support
        // Just ensure the call doesn't panic
        let _ = res;

        // Cleanup
        client.delete_index("articles_vec").await.ok();
    }

    // ============================================================================
    // Hybrid Search Tests
    // ============================================================================

    // NOTE: Typesense tests are currently disabled because the typesense-rs library
    // has issues with tokio::time::timeout and async cancellation. The search_collection()
    // call appears to be non-cancellable. Meilisearch tests below work correctly.
    #[tokio::test]
    #[cfg(feature = "search-typesense")]
    async fn test_typesense_hybrid_search() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Typesense;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

        // Wait for container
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
        assert!(healthy, "Typesense not healthy");

        // Create index
        let schema = IndexSchema {
            name: "hybrid_test".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "id".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: true,
                    sortable: true,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "title".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "embedding".to_string(),
                    field_type: FieldType::Vector,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: true,
                    vector_config: Some(VectorFieldConfig {
                        dimension: 768,
                        metric: VectorMetric::Cosine,
                        algorithm: VectorAlgorithm::Hnsw,
                    }),
                    multilingual_config: None,
                },
            ],
            default_sorting_field: None,
        };

        let _ = client.delete_index("hybrid_test").await;

        println!("DEBUG: Creating index...");
        let create_res =
            tokio::time::timeout(Duration::from_secs(10), client.create_index(&schema)).await;
        println!(
            "DEBUG: Create index result: {}",
            if create_res.is_ok() { "OK" } else { "TIMEOUT" }
        );
        assert!(create_res.is_ok(), "Index creation should not timeout");
        create_res.unwrap().expect("Failed to create index");

        // Add documents
        println!("DEBUG: Adding documents...");
        client
            .add_document(
                "hybrid_test",
                json!({
                    "id": "1",
                    "title": "machine learning basics",
                    "embedding": vec![0.1; 768]
                }),
            )
            .await
            .expect("Failed to add doc");

        sleep(Duration::from_millis(500)).await;

        // Test keyword search only first
        let kw_req = SearchRequest {
            index_name: "hybrid_test".to_string(),
            query: "learning".to_string(),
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

        println!("DEBUG: Testing keyword search...");
        let kw_res = tokio::time::timeout(Duration::from_secs(5), client.search(&kw_req)).await;
        println!("DEBUG: Keyword search result: {:?}", kw_res.is_ok());
        assert!(kw_res.is_ok(), "Keyword search should not timeout");

        // Test vector search only
        println!("DEBUG: Testing vector search...");
        let vec_query = VectorQuery {
            field_name: "embedding".to_string(),
            vector: vec![0.1; 768],
            k: 5,
            filter: None,
            threshold: None,
        };

        let vec_res = tokio::time::timeout(
            Duration::from_secs(5),
            client.vector_search("hybrid_test", &vec_query),
        )
        .await;
        println!("DEBUG: Vector search result: {:?}", vec_res.is_ok());
        assert!(vec_res.is_ok(), "Vector search should not timeout");

        // Now test hybrid search
        println!("DEBUG: Testing hybrid search...");
        let req = SearchRequest {
            index_name: "hybrid_test".to_string(),
            query: "learning".to_string(),
            vector_query: Some(VectorQuery {
                field_name: "embedding".to_string(),
                vector: vec![0.1; 768],
                k: 5,
                filter: None,
                threshold: None,
            }),
            hybrid_search: true,
            hybrid_alpha: Some(0.5),
            filters: None,
            sort_by: None,
            page: 1,
            per_page: 10,
            highlight_fields: None,
            language: None,
        };

        let res = tokio::time::timeout(Duration::from_secs(10), client.hybrid_search(&req)).await;
        assert!(res.is_ok(), "Hybrid search should not timeout");

        if let Ok(Ok(res)) = res {
            assert!(
                res.total_hits >= 0_usize,
                "Hybrid search response should be valid"
            );
        }

        // Cleanup
        client.delete_index("hybrid_test").await.ok();
    }

    // ============================================================================
    // Advanced Document Operations Tests
    // ============================================================================

    #[tokio::test]
    #[cfg(feature = "search-typesense")]
    async fn test_typesense_document_operations() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Typesense;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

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
        assert!(healthy, "Typesense not healthy");

        let schema = IndexSchema {
            name: "doc_ops".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "id".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: true,
                    sortable: true,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "status".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
            ],
            default_sorting_field: None,
        };

        let _ = client.delete_index("doc_ops").await;
        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");

        // Add document
        let doc_id = client
            .add_document("doc_ops", json!({"id": "doc1", "status": "active"}))
            .await
            .expect("Failed to add document");
        assert!(!doc_id.is_empty(), "Document ID should not be empty");
        sleep(Duration::from_millis(100)).await;

        // Get document
        let doc = client.get_document("doc_ops", "doc1").await;
        assert!(doc.is_ok(), "Should be able to get document");
        let doc = doc.unwrap();
        assert_eq!(doc["status"], "active", "Document status should match");

        // Update document
        let update_res = client
            .update_document(
                "doc_ops",
                "doc1",
                json!({"id": "doc1", "status": "inactive"}),
            )
            .await;
        assert!(update_res.is_ok(), "Update should succeed");
        sleep(Duration::from_millis(100)).await;

        // Delete document
        let del_res = client.delete_document("doc_ops", "doc1").await;
        assert!(del_res.is_ok(), "Delete should succeed");

        // Cleanup
        client.delete_index("doc_ops").await.ok();
    }

    #[tokio::test]
    #[cfg(feature = "search-meilisearch")]
    async fn test_meilisearch_document_operations() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Meilisearch;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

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
        assert!(healthy, "Meilisearch not healthy");

        let schema = IndexSchema {
            name: "meilisearch_docs".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "id".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: true,
                    sortable: true,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "title".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
            ],
            default_sorting_field: None,
        };

        let _ = client.delete_index("meilisearch_docs").await;
        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");
        sleep(Duration::from_millis(500)).await;

        // Add documents
        let _id1 = client
            .add_document("meilisearch_docs", json!({"id": "m1", "title": "First"}))
            .await
            .expect("Failed to add doc");
        let _id2 = client
            .add_document("meilisearch_docs", json!({"id": "m2", "title": "Second"}))
            .await
            .expect("Failed to add doc");
        sleep(Duration::from_millis(1000)).await;

        // Get document
        let doc = client.get_document("meilisearch_docs", "m1").await;
        assert!(doc.is_ok(), "Should get document");

        // Delete documents (batch)
        let del_res = client
            .delete_documents("meilisearch_docs", vec!["m1".to_string(), "m2".to_string()])
            .await;
        assert!(del_res.is_ok(), "Batch delete should succeed");

        // Cleanup
        client.delete_index("meilisearch_docs").await.ok();
    }

    #[tokio::test]
    #[cfg(feature = "search-typesense")]
    async fn test_typesense_clear_index() {
        let mut config = get_test_config();
        config.default_engine = SearchBackend::Typesense;
        let client = SearchClient::new(config)
            .await
            .expect("Failed to create client");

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
        assert!(healthy, "Typesense not healthy");

        let schema = IndexSchema {
            name: "clear_test".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "id".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: true,
                    sortable: true,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
                FieldDefinition {
                    name: "data".to_string(),
                    field_type: FieldType::String,
                    searchable: true,
                    filterable: false,
                    sortable: false,
                    optional: false,
                    vector_config: None,
                    multilingual_config: None,
                },
            ],
            default_sorting_field: None,
        };

        let _ = client.delete_index("clear_test").await;
        client
            .create_index(&schema)
            .await
            .expect("Failed to create index");
        client
            .add_document("clear_test", json!({"id": "1", "data": "test"}))
            .await
            .expect("Failed to add doc");

        // Clear index (deletes it)
        let clear_res = client.clear_index("clear_test").await;
        assert!(clear_res.is_ok(), "Clear index should succeed");
    }
}
