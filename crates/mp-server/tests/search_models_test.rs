#[cfg(all(
    test,
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod tests {
    use mp_server::search::error::SearchError;
    use mp_server::search::filter_builder::{AllowedField, FilterBuilder};
    use mp_server::search::models::{
        FieldDefinition, FieldType, IndexSchema, SearchRequest, VectorAlgorithm, VectorFieldConfig,
        VectorMetric, VectorQuery,
    };
    use uuid::Uuid;

    // ============================================================================
    // Error Type Tests
    // ============================================================================

    #[test]
    fn test_search_error_connection_error() {
        let err = SearchError::ConnectionError("Connection refused".to_string());
        assert_eq!(err.to_string(), "Connection failed: Connection refused");
    }

    #[test]
    fn test_search_error_vector_dimension_mismatch() {
        let err = SearchError::VectorDimensionMismatch {
            expected: 768,
            actual: 512,
        };
        assert_eq!(
            err.to_string(),
            "Vector dimension mismatch: expected 768, got 512"
        );
    }

    #[test]
    fn test_search_error_embedding_error() {
        let err = SearchError::EmbeddingError {
            provider: "openai".to_string(),
            message: "Rate limit exceeded".to_string(),
        };
        assert_eq!(
            err.to_string(),
            "Embedding error: openai - Rate limit exceeded"
        );
    }

    // ============================================================================
    // Index Schema Tests
    // ============================================================================

    #[test]
    fn test_index_schema_creation() {
        let schema = IndexSchema {
            name: "products".to_string(),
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
            default_sorting_field: Some("id".to_string()),
        };

        assert_eq!(schema.name, "products");
        assert_eq!(schema.fields.len(), 2);
        assert_eq!(schema.default_sorting_field, Some("id".to_string()));
    }

    #[test]
    fn test_index_schema_with_vector_field() {
        let schema = IndexSchema {
            name: "embeddings".to_string(),
            fields: vec![
                FieldDefinition {
                    name: "text".to_string(),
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

        assert_eq!(schema.fields.len(), 2);
        let embed_field = &schema.fields[1];
        assert_eq!(embed_field.field_type, FieldType::Vector);
        assert!(embed_field.vector_config.is_some());
        let vec_config = embed_field.vector_config.as_ref().unwrap();
        assert_eq!(vec_config.dimension, 768);
    }

    // ============================================================================
    // Vector Query Tests
    // ============================================================================

    #[test]
    fn test_vector_query_creation() {
        let filter = FilterBuilder::new(Uuid::from_u128(1))
            .and_eq(AllowedField::Category, "electronics")
            .unwrap();
        let mut query = VectorQuery::new("embedding", vec![0.1, 0.2, 0.3], 5).with_filter(filter);
        query.threshold = Some(0.8);

        assert_eq!(query.field_name, "embedding");
        assert_eq!(query.vector.len(), 3);
        assert_eq!(query.k, 5);
        assert!(query.filter().is_some());
        assert!(query.threshold.is_some());
    }

    #[test]
    fn test_vector_query_without_filter() {
        let query = VectorQuery::new("vector", vec![0.5; 768], 10);

        assert_eq!(query.vector.len(), 768);
        assert_eq!(query.k, 10);
        assert!(query.filter().is_none());
        assert!(query.threshold.is_none());
    }

    // ============================================================================
    // Search Request Tests
    // ============================================================================

    #[test]
    fn test_search_request_keyword() {
        let req = SearchRequest::new("books", "rust programming");

        assert_eq!(req.index_name, "books");
        assert_eq!(req.query, "rust programming");
        assert!(!req.hybrid_search);
    }

    #[test]
    fn test_search_request_with_vector_query() {
        let filter = FilterBuilder::new(Uuid::from_u128(1))
            .and_eq(AllowedField::Category, "electronics")
            .unwrap();
        let mut req = SearchRequest::new("products", "laptop").with_filter(filter);
        let mut vector = VectorQuery::new("embedding", vec![0.1; 768], 20);
        vector.threshold = Some(0.7);
        req.vector_query = Some(vector);
        req.hybrid_search = true;
        req.hybrid_alpha = Some(0.6);
        req.per_page = 20;
        req.highlight_fields = Some(vec!["description".into()]);
        req.language = Some("en".into());

        assert!(req.vector_query.is_some());
        assert!(req.hybrid_search);
        assert_eq!(req.hybrid_alpha, Some(0.6));
        assert!(req.filter().is_some());
    }

    // ============================================================================
    // Serialization Tests
    // ============================================================================

    #[test]
    fn test_vector_metric_serialization() {
        let metrics = vec![
            VectorMetric::Cosine,
            VectorMetric::DotProduct,
            VectorMetric::Euclidean,
        ];

        for metric in metrics {
            let json = serde_json::to_value(&metric).unwrap();
            assert!(json.is_string(), "Metric should serialize to string");
        }
    }

    #[test]
    fn test_search_request_serialization() {
        let req = SearchRequest::new("test", "test query");

        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["index_name"], "test");
        assert_eq!(json["query"], "test query");
        assert_eq!(json["page"], 1);
    }

    #[test]
    fn test_search_request_with_vector_query_serialization() {
        let mut req = SearchRequest::new("vec_test", "query");
        let mut vector = VectorQuery::new("emb", vec![0.1, 0.2], 5);
        vector.threshold = Some(0.5);
        req.vector_query = Some(vector);
        req.hybrid_search = true;
        req.hybrid_alpha = Some(0.5);

        let json = serde_json::to_value(&req).unwrap();
        assert!(json["vector_query"].is_object());
        assert_eq!(json["vector_query"]["k"], 5);
        assert_eq!(json["vector_query"]["threshold"], 0.5);
    }

    /// Raw and structured wire data cannot establish a trusted tenant binding.
    #[test]
    fn rejects_wire_supplied_search_filters() {
        let clean = serde_json::to_value(SearchRequest::new("test", "query")).unwrap();
        let round_trip = serde_json::from_value::<SearchRequest>(clean.clone()).unwrap();
        assert!(round_trip.filter().is_none());
        let mut raw = clean;
        raw["filters"] = serde_json::json!("tenant_id:=other");
        assert!(serde_json::from_value::<SearchRequest>(raw).is_err());

        let scoped =
            SearchRequest::new("test", "query").with_filter(FilterBuilder::new(Uuid::from_u128(1)));
        let encoded = serde_json::to_value(scoped).unwrap();
        assert!(serde_json::from_value::<SearchRequest>(encoded).is_err());
    }

    // ============================================================================
    // Field Type Tests
    // ============================================================================

    #[test]
    fn test_field_types() {
        let types = vec![
            FieldType::String,
            FieldType::Int32,
            FieldType::Int64,
            FieldType::Float,
            FieldType::Bool,
            FieldType::StringArray,
            FieldType::Vector,
        ];

        for field_type in types {
            let json = serde_json::to_value(&field_type).unwrap();
            assert!(json.is_string(), "FieldType should serialize to string");
        }
    }

    #[test]
    fn test_field_definition_with_various_types() {
        let fields = vec![
            ("id", FieldType::String),
            ("age", FieldType::Int32),
            ("price", FieldType::Float),
            ("active", FieldType::Bool),
            ("tags", FieldType::StringArray),
            ("embedding", FieldType::Vector),
        ];

        for (name, ftype) in fields {
            let field = FieldDefinition {
                name: name.to_string(),
                field_type: ftype,
                searchable: true,
                filterable: false,
                sortable: false,
                optional: false,
                vector_config: None,
                multilingual_config: None,
            };

            assert_eq!(field.name, name);
            let json = serde_json::to_value(&field).unwrap();
            assert!(json["name"].is_string());
        }
    }

    // ============================================================================
    // Config Tests
    // ============================================================================

    #[test]
    fn test_vector_config() {
        use mp_server::search::config::VectorConfig;

        let config = VectorConfig {
            enabled: true,
            default_dimension: 768,
            hnsw: None,
        };

        assert!(config.enabled);
        assert_eq!(config.default_dimension, 768);
    }

    #[test]
    fn test_search_config_serialization() {
        use mp_server::search::config::{
            MeilisearchConfig, MultilingualConfig, RetryConfig, SearchBackend, SearchConfig,
            VectorConfig,
        };

        let config = SearchConfig {
            embedding: None,
            default_engine: SearchBackend::Meilisearch,
            typesense: None,
            meilisearch: Some(MeilisearchConfig {
                url: "http://localhost:7700".to_string(),
                api_key: "key".to_string(),
                timeout_ms: 5000,
                vector: VectorConfig {
                    enabled: true,
                    default_dimension: 768,
                    hnsw: None,
                },
                multilingual: MultilingualConfig {
                    default_language: "en".to_string(),
                    supported_languages: vec!["en".to_string(), "zh".to_string()],
                },
            }),
            retry: RetryConfig {
                max_attempts: 3,
                initial_backoff_ms: 100,
                max_backoff_ms: 1000,
            },
        };

        let json = serde_json::to_value(&config).unwrap();
        assert!(json["meilisearch"].is_object());
        assert_eq!(json["retry"]["max_attempts"], 3);
    }
}
