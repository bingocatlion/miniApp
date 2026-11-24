//! Live search-engine contracts. Meilisearch uses the same checks when enabled.

#[cfg(feature = "search-meilisearch")]
use std::time::Duration;

#[cfg(feature = "search-meilisearch")]
use mp_server::search::{config::MeilisearchConfig, meilisearch_impl::MeilisearchAdapter};
use mp_server::search::{
    config::{MultilingualConfig, TypesenseConfig, VectorConfig},
    error::SearchError,
    filter_builder::{AllowedField, FilterBuilder},
    models::{FieldDefinition, FieldType, IndexSchema, SearchRequest, VectorQuery},
    schema::projection_schema,
    traits::SearchEngineAdapter,
    typesense_impl::TypesenseAdapter,
};
use mp_server::search_index::IndexKind;
use reqwest::{Client, Url};
use serde_json::{json, Value};
use uuid::Uuid;

const LOCALES: [&str; 4] = ["zh-CN", "en-US", "ja-JP", "en-GB"];

const PROJECTIONS: [(IndexKind, &str, &str, &str); 3] = [
    (IndexKind::MiniApps, "name_ja", "listing", "launch_30d"),
    (
        IndexKind::Versions,
        "app_name",
        "miniapp_id",
        "submitted_at",
    ),
    (IndexKind::Orgs, "company", "state", "updated_at"),
];

/// Loads an explicitly selected loopback fixture with its throwaway credentials.
fn fixture(engine: &str) -> (String, String) {
    let url = std::env::var(format!("MP_TEST_{engine}_URL")).expect("missing search fixture URL");
    let endpoint = Url::parse(&url).expect("valid search fixture URL");
    assert_eq!(endpoint.host_str(), Some("127.0.0.1"), "loopback only");
    let key = std::env::var(format!("MP_TEST_{engine}_API_KEY")).expect("missing fixture key");
    (url, key)
}

/// Creates a document index for the shared adapter behavior contracts.
async fn create_title_index(adapter: &dyn SearchEngineAdapter, name: &str) {
    let schema = IndexSchema {
        name: name.into(),
        fields: vec![FieldDefinition {
            name: "title".into(),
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
    adapter.create_index(&schema).await.unwrap();
}

/// Confirms native deletion before a physical name can be reused.
async fn assert_index_deletion_receipt(adapter: &dyn SearchEngineAdapter) {
    let name = format!("mp_delete_receipt_{}", Uuid::new_v4().simple());
    create_title_index(adapter, &name).await;
    adapter
        .add_documents(&name, vec![json!({"id": "receipt", "title": "staged"})])
        .await
        .unwrap();
    adapter.delete_index(&name).await.unwrap();
    assert!(matches!(
        adapter.get_document(&name, "receipt").await,
        Err(SearchError::DocumentNotFoundError { .. } | SearchError::IndexNotFoundError(_))
    ));
    assert!(
        matches!(
            adapter.delete_index(&name).await,
            Err(SearchError::IndexNotFoundError(_))
        ),
        "{} must report an absent physical index",
        adapter.backend_name()
    );
    create_title_index(adapter, &name).await;
    adapter.delete_index(&name).await.unwrap();
}

/// Validates physical cleanup and repeatable index creation on each native adapter.
#[tokio::test]
async fn should_confirm_physical_index_deletion_and_report_missing_index() {
    let (url, key) = fixture("TYPESENSE");
    assert_index_deletion_receipt(&typesense_adapter(&url, &key)).await;
    #[cfg(feature = "search-meilisearch")]
    {
        let (url, key) = fixture("MEILISEARCH");
        assert_index_deletion_receipt(&meilisearch_adapter(&url, &key)).await;
    }
}

/// Queries intentionally mixed fixture rows and verifies the engine applies both clauses.
async fn assert_native_tenant_filter(adapter: &dyn SearchEngineAdapter) {
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let name = format!("mp_filter_contract_{}", tenant.simple());
    let schema = IndexSchema {
        name: name.clone(),
        fields: [
            ("title", true, false),
            ("tenant_id", false, true),
            ("category", false, true),
        ]
        .map(|(field, searchable, filterable)| FieldDefinition {
            name: field.into(),
            field_type: FieldType::String,
            searchable,
            filterable,
            sortable: false,
            optional: false,
            vector_config: None,
            multilingual_config: None,
        })
        .to_vec(),
        default_sorting_field: None,
    };
    adapter.create_index(&schema).await.unwrap();
    adapter.add_documents(&name, vec![
        json!({"id": "selected", "tenant_id": tenant, "category": "dev-tools", "title": "Shared title"}),
        json!({"id": "other_tenant", "tenant_id": other, "category": "dev-tools", "title": "Shared title"}),
        json!({"id": "other_category", "tenant_id": tenant, "category": "docs", "title": "Shared title"}),
    ]).await.unwrap();

    let attempt =
        FilterBuilder::new(tenant).and_eq(AllowedField::Category, "x && tenant_id:=other");
    assert_eq!(attempt.unwrap_err().code(), 1001);

    let filter = FilterBuilder::new(tenant)
        .and_eq(AllowedField::Category, "dev-tools")
        .unwrap();
    let mut request = SearchRequest::new(&name, "Shared").with_filter(filter);
    let result = adapter.search(&request).await.unwrap();
    assert_eq!(
        result
            .hits
            .iter()
            .map(|hit| hit["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["selected"]
    );

    let members = FilterBuilder::new(tenant)
        .and_any_of(AllowedField::Category, &["dev-tools", "docs"])
        .unwrap();
    let membership = SearchRequest::new(&name, "Shared").with_filter(members);
    let found = adapter.search(&membership).await.unwrap();
    let mut ids: Vec<_> = found
        .hits
        .iter()
        .map(|hit| hit["id"].as_str().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["other_category", "selected"]);

    request.vector_query =
        Some(VectorQuery::new("embedding", vec![0.1], 1).with_filter(FilterBuilder::new(other)));
    let error = adapter
        .hybrid_search(&request)
        .await
        .expect_err("conflicting scopes must fail before querying");
    assert!(matches!(error, SearchError::InvalidFilter));
    assert_eq!(mp_server::errors::ErrorCode::from(&error).code(), 1001);
    adapter.delete_index(&name).await.unwrap();
}

/// Uses the same tenant and category isolation assertions against each real engine.
#[tokio::test]
async fn should_scope_native_search_to_the_selected_tenant_and_category() {
    let (url, key) = fixture("TYPESENSE");
    assert_native_tenant_filter(&typesense_adapter(&url, &key)).await;
    #[cfg(feature = "search-meilisearch")]
    {
        let (url, key) = fixture("MEILISEARCH");
        assert_native_tenant_filter(&meilisearch_adapter(&url, &key)).await;
    }
}

/// Healthy distribution searches route via the verified tenant alias and advance pages.
#[cfg(feature = "diesel-backend")]
#[tokio::test]
async fn should_page_distribution_search_on_the_verified_tenant_alias() {
    use mp_server::search::{
        client::SearchClient,
        config::{SearchBackend, SearchConfig},
        query::MiniAppSearch,
    };
    use std::sync::Arc;

    for (name, backend) in [
        ("TYPESENSE", SearchBackend::Typesense),
        #[cfg(feature = "search-meilisearch")]
        ("MEILISEARCH", SearchBackend::Meilisearch),
    ] {
        let (url, key) = fixture(name);
        let client = Arc::new(
            SearchClient::configured(SearchConfig::default(), backend, Some(&url), Some(&key))
                .await
                .unwrap(),
        );
        let tenant = Uuid::new_v4();
        let prefix = "mp_surface_contract_";
        let locales = ["en-US".into()];
        let alias = IndexKind::MiniApps.alias(prefix, tenant);
        let schema = projection_schema(IndexKind::MiniApps, prefix, tenant, 0, &locales).unwrap();
        client.create_index(&schema).await.unwrap();
        client
            .add_documents(
                &schema.name,
                ["first", "second"]
                    .map(|id| {
                        json!({
                            "id": id, "tenant_id": tenant, "app_id": id, "org_id": "org_fixture",
                            "state": "active", "listing": "listed", "name": "Weather overview",
                            "name_en": "Weather overview", "tags": [], "host_app_ids": [],
                            "updated_at": 1, "generation": 1, "launch_30d": 0,
                        })
                    })
                    .to_vec(),
            )
            .await
            .unwrap();
        client.swap_alias(&alias, &schema.name).await.unwrap();

        let service = MiniAppSearch::with_engine(prefix, client);
        let mut request = SearchRequest::new("untrusted-index", "  Weather  ")
            .with_filter(FilterBuilder::new(tenant))
            .with_localized_fields("en-US", &locales)
            .unwrap();
        request.per_page = 1;
        let first = service.distribution(&request).await.unwrap();
        request.page = 2;
        let second = service.distribution(&request).await.unwrap();
        assert_eq!(first.hits.len(), 1, "{backend:?}");
        assert_eq!(second.hits.len(), 1, "{backend:?}");
        assert_eq!(second.page, 2, "{backend:?}");
        assert_ne!(first.hits[0]["id"], second.hits[0]["id"], "{backend:?}");
    }
}

/// Distinguishes localized fields by putting the same Japanese term in two different fields.
async fn assert_native_language_fields(adapter: &dyn SearchEngineAdapter) {
    let tenant = Uuid::new_v4();
    let locales = ["en-US", "ja-JP", "zh-CN"].map(str::to_owned);
    let schema = projection_schema(
        IndexKind::MiniApps,
        "mp_language_contract_",
        tenant,
        0,
        &locales,
    )
    .unwrap();
    adapter.create_index(&schema).await.unwrap();
    let documents = [
        ("japanese", "name_ja", "天気予報"),
        ("other_locale", "name_zh", "天気予報"),
        ("default_locale", "name_en", "Reference 123"),
    ]
    .into_iter()
    .map(|(id, field, text)| {
        let mut document = json!({
            "id": id, "tenant_id": tenant, "app_id": id, "org_id": "org_fixture",
            "state": "active", "listing": "listed", "name": "Weather overview",
            "tags": [], "host_app_ids": [], "updated_at": 1, "generation": 1, "launch_30d": 0,
        });
        document[field] = json!(text);
        document
    })
    .collect();
    adapter
        .add_documents(&schema.name, documents)
        .await
        .unwrap();
    let mut request = SearchRequest::new(&schema.name, "天気")
        .with_filter(FilterBuilder::new(tenant))
        .with_localized_fields("en-US", &locales)
        .unwrap();

    for (query, language, expected) in [
        ("天気", None, "japanese"),
        ("天気", Some("zh-CN"), "other_locale"),
        ("123", None, "default_locale"),
    ] {
        request.query = query.into();
        request.language = language.map(str::to_owned);
        let result = adapter.search(&request).await.unwrap();
        let ids = result
            .hits
            .iter()
            .map(|hit| hit["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, [expected], "{} for {query}", adapter.backend_name());
    }
    adapter.delete_index(&schema.name).await.unwrap();
}

/// Verifies detection, explicit preference and tenant default on both actual engines.
#[tokio::test]
async fn should_select_japanese_search_field_when_language_is_omitted() {
    let (url, key) = fixture("TYPESENSE");
    assert_native_language_fields(&typesense_adapter(&url, &key)).await;
    #[cfg(feature = "search-meilisearch")]
    {
        let (url, key) = fixture("MEILISEARCH");
        assert_native_language_fields(&meilisearch_adapter(&url, &key)).await;
    }
}

/// Ensures reads and writes through a stable alias follow an atomic generation change.
async fn assert_alias_follows_generation(adapter: &dyn SearchEngineAdapter) {
    let kind = IndexKind::MiniApps;
    let tenant = Uuid::new_v4();
    let alias = kind.alias("mp_test_", tenant);
    let previous = kind.physical_name("mp_test_", tenant, 0);
    let next = kind.physical_name("mp_test_", tenant, 1);
    assert_eq!(adapter.get_alias(&alias).await.unwrap(), None);

    for name in [&previous, &next] {
        create_title_index(adapter, name).await;
    }

    adapter.swap_alias(&alias, &previous).await.unwrap();
    assert_eq!(
        adapter.get_alias(&alias).await.unwrap(),
        Some(previous.clone())
    );
    adapter
        .add_document(&alias, json!({"id": "test_doc", "title": "before"}))
        .await
        .unwrap();
    adapter
        .add_document(&next, json!({"id": "test_doc", "title": "after"}))
        .await
        .unwrap();
    assert_eq!(
        adapter.get_document(&alias, "test_doc").await.unwrap()["title"],
        "before"
    );

    adapter.swap_alias(&alias, &next).await.unwrap();
    adapter.swap_alias(&alias, &next).await.unwrap();
    assert_eq!(adapter.get_alias(&alias).await.unwrap(), Some(next.clone()));
    assert_eq!(
        adapter.get_document(&alias, "test_doc").await.unwrap()["title"],
        "after"
    );
    assert_eq!(
        adapter.get_document(&previous, "test_doc").await.unwrap()["title"],
        "before"
    );
    let request = SearchRequest::new(alias.clone(), "after");
    let response = adapter.search(&request).await.unwrap();
    assert_eq!(response.hits[0]["title"], "after");

    let missing = kind.physical_name("mp_test_", tenant, 2);
    assert!(adapter.swap_alias(&alias, &missing).await.is_err());
    assert_eq!(adapter.get_alias(&alias).await.unwrap(), Some(next));
}

/// Verifies that replaying a projection replaces documents and repeated deletes succeed.
#[tokio::test]
async fn should_commit_idempotent_document_batches_for_projection() {
    let (typesense_url, typesense_key) = fixture("TYPESENSE");
    #[cfg(feature = "search-meilisearch")]
    let (meili_url, meili_key) = fixture("MEILISEARCH");
    let typesense = typesense_adapter(&typesense_url, &typesense_key);
    #[cfg(feature = "search-meilisearch")]
    let meilisearch = meilisearch_adapter(&meili_url, &meili_key);
    let adapters: &[&dyn SearchEngineAdapter] = &[
        &typesense,
        #[cfg(feature = "search-meilisearch")]
        &meilisearch,
    ];
    let ids = vec!["first".to_owned(), "second".to_owned()];
    for &adapter in adapters {
        let name = format!("projection_{}", Uuid::new_v4().simple());
        create_title_index(adapter, &name).await;
        for title in ["old", "current"] {
            let docs = ids
                .iter()
                .map(|id| json!({"id": id, "title": title}))
                .collect();
            assert_eq!(
                adapter.add_documents(&name, docs).await.unwrap(),
                ids,
                "{}",
                adapter.backend_name()
            );
        }
        for id in &ids {
            assert_eq!(
                adapter.get_document(&name, id).await.unwrap()["title"],
                "current"
            );
        }
        for _ in 0..2 {
            adapter.delete_documents(&name, ids.clone()).await.unwrap();
            for id in &ids {
                assert!(matches!(
                    adapter.get_document(&name, id).await,
                    Err(SearchError::DocumentNotFoundError { .. })
                ));
            }
        }
        adapter.delete_index(&name).await.unwrap();
    }
}

/// Confirms that a partial Typesense import is surfaced without exposing document content.
#[tokio::test]
async fn should_report_typesense_row_errors_even_with_a_successful_http_status() {
    let (url, key) = fixture("TYPESENSE");
    let adapter = typesense_adapter(&url, &key);
    let name = format!("projection_{}", Uuid::new_v4().simple());
    create_title_index(&adapter, &name).await;

    let error = adapter
        .add_documents(
            &name,
            vec![
                json!({"id": "good", "title": "accepted"}),
                json!({"id": "bad", "private_field": "fixture-doc-value"}),
            ],
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        SearchError::EngineApiError { code: 400, .. }
    ));
    assert!(!error.to_string().contains("fixture-doc-value"));
    assert_eq!(
        adapter.get_document(&name, "good").await.unwrap()["title"],
        "accepted"
    );
    assert!(matches!(
        adapter.get_document(&name, "bad").await,
        Err(SearchError::DocumentNotFoundError { .. })
    ));
    adapter.delete_index(&name).await.unwrap();
}

/// A failed connection stays distinct from a genuinely missing document.
#[tokio::test]
async fn should_report_engine_outage_when_reading_a_document() {
    let endpoint = "http://127.0.0.1:1";
    let typesense = typesense_adapter(endpoint, "fixture-key");
    #[cfg(feature = "search-meilisearch")]
    let meilisearch = meilisearch_adapter(endpoint, "fixture-key");
    let adapters: &[&dyn SearchEngineAdapter] = &[
        &typesense,
        #[cfg(feature = "search-meilisearch")]
        &meilisearch,
    ];
    for &adapter in adapters {
        assert!(
            matches!(
                adapter.get_document("documents", "first").await,
                Err(SearchError::ConnectionError(_))
            ),
            "{}",
            adapter.backend_name()
        );
    }
}

/// Verifies that native Typesense collection aliases point to the requested generation.
#[tokio::test]
async fn should_swap_the_typesense_alias_to_a_new_generation() {
    let (url, api_key) = fixture("TYPESENSE");
    let adapter = typesense_adapter(&url, &api_key);
    assert_alias_follows_generation(&adapter).await;
}

/// Runs the same generation-switch contract against the native Meilisearch server.
#[cfg(feature = "search-meilisearch")]
#[tokio::test]
async fn should_swap_the_meilisearch_alias_to_a_new_generation() {
    let (url, api_key) = fixture("MEILISEARCH");
    let adapter = meilisearch_adapter(&url, &api_key);
    assert_alias_follows_generation(&adapter).await;
}

/// The configured readiness probe reaches each selected native engine.
#[tokio::test]
async fn should_report_the_configured_native_search_engine_healthy() {
    use mp_server::config::{adapters, AppConfig};
    use mp_server::health::{self, HealthProbes};
    use mp_server::roles::RoleSet;
    use mp_server::startup::search_readiness_probe;
    use std::sync::Arc;

    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config");
    let role = RoleSet::parse("api").unwrap();
    for engine in [
        "TYPESENSE",
        #[cfg(feature = "search-meilisearch")]
        "MEILISEARCH",
    ] {
        let (url, key) = fixture(engine);
        let env = [
            ("SEARCH_ENGINE".into(), engine.to_lowercase()),
            ("SEARCH_URL".into(), url),
            ("SEARCH_API_KEY".into(), key),
        ]
        .into_iter()
        .collect();
        let config = AppConfig::load_from(&directory, &env).unwrap();
        let backend = adapters::validate(&config, &role).unwrap().search.unwrap();
        let client = config.search.client(backend).await.unwrap();
        let probe = search_readiness_probe(Some(Arc::new(client)));
        let ready = health::evaluate(&HealthProbes(vec![probe])).await;
        assert!(ready.ready, "{engine}");
        assert_eq!(ready.body["checks"]["search"]["status"], "ok", "{engine}");
    }
}

/// Builds the native Typesense adapter used by projection contracts.
fn typesense_adapter(url: &str, api_key: &str) -> TypesenseAdapter {
    TypesenseAdapter::new(TypesenseConfig {
        nodes: vec![url.to_owned()],
        api_key: api_key.to_owned(),
        connection_timeout_ms: 2000,
        vector: VectorConfig {
            enabled: false,
            default_dimension: 768,
            hnsw: None,
        },
        multilingual: MultilingualConfig {
            default_language: "en".into(),
            supported_languages: Vec::new(),
        },
    })
    .unwrap()
}

/// Verifies the collection schema the Typesense server actually registered.
#[tokio::test]
async fn should_create_three_projection_schemas_in_typesense() {
    let (url, api_key) = fixture("TYPESENSE");
    let adapter = typesense_adapter(&url, &api_key);
    let locales = LOCALES.map(str::to_owned);
    let tenant_id = Uuid::new_v4();
    let http = Client::new();
    for (kind, searchable, filterable, sortable) in PROJECTIONS {
        let name = kind.physical_name("mp_test_", tenant_id, 0);
        let schema = projection_schema(kind, "mp_test_", tenant_id, 0, &locales).unwrap();
        assert_eq!(schema.name, name);
        adapter.create_index(&schema).await.unwrap();
        let response = http
            .get(format!("{url}/collections/{name}"))
            .header("X-TYPESENSE-API-KEY", &api_key)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let fields = response["fields"].as_array().unwrap();
        let field = |name: &str| {
            fields
                .iter()
                .find(|field| field["name"] == name)
                .unwrap_or_else(|| panic!("missing Typesense field {name}"))
        };
        assert_eq!(field(searchable)["index"], true);
        assert_eq!(field(filterable)["facet"], true);
        assert_eq!(field("tenant_id")["facet"], true);
        assert_eq!(field("generation")["type"], "int64");
        assert_eq!(field(sortable)["sort"], true);
        if kind == IndexKind::MiniApps {
            assert_eq!(field("name_ja")["locale"], "ja");
            assert_eq!(field("description_zh")["locale"], "zh");
            assert_eq!(field("name_en")["optional"], true);
            assert_eq!(
                fields
                    .iter()
                    .filter(|value| value["name"] == "name_en")
                    .count(),
                1
            );
        }
        adapter.delete_index(&name).await.unwrap();
    }
}

/// Builds the native Meilisearch adapter used by projection contracts.
#[cfg(feature = "search-meilisearch")]
fn meilisearch_adapter(url: &str, api_key: &str) -> MeilisearchAdapter {
    MeilisearchAdapter::new(MeilisearchConfig {
        url: url.to_owned(),
        api_key: api_key.to_owned(),
        timeout_ms: 2000,
        vector: VectorConfig {
            enabled: false,
            default_dimension: 768,
            hnsw: None,
        },
        multilingual: MultilingualConfig {
            default_language: "en".into(),
            supported_languages: Vec::new(),
        },
    })
    .unwrap()
}

/// Verifies that creating an index applies settings on the Meilisearch server.
#[cfg(feature = "search-meilisearch")]
#[tokio::test]
async fn should_create_three_projection_schemas_in_meilisearch() {
    let (url, api_key) = fixture("MEILISEARCH");
    let adapter = meilisearch_adapter(&url, &api_key);
    let locales = LOCALES.map(str::to_owned);
    let tenant_id = Uuid::new_v4();
    let http = Client::new();
    for (kind, searchable, filterable, sortable) in PROJECTIONS {
        let schema = projection_schema(kind, "mp_test_", tenant_id, 0, &locales).unwrap();
        adapter.create_index(&schema).await.unwrap();
        let settings = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = http
                    .get(format!("{url}/indexes/{}/settings", schema.name))
                    .bearer_auth(&api_key)
                    .send()
                    .await
                    .unwrap();
                if response.status() != reqwest::StatusCode::NOT_FOUND {
                    break response
                        .error_for_status()
                        .unwrap()
                        .json::<Value>()
                        .await
                        .unwrap();
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("Meilisearch index exists after creation");
        for (setting, expected) in [
            ("searchableAttributes", searchable),
            ("filterableAttributes", filterable),
            ("filterableAttributes", "tenant_id"),
            ("filterableAttributes", "generation"),
            ("sortableAttributes", sortable),
        ] {
            assert!(
                settings[setting]
                    .as_array()
                    .unwrap()
                    .contains(&json!(expected)),
                "missing {setting} entry {expected}"
            );
        }
        if kind == IndexKind::MiniApps {
            let localized = settings["localizedAttributes"].as_array().unwrap();
            assert!(
                localized.contains(&json!({"attributePatterns": ["name_ja"], "locales": ["jpn"]}))
            );
            assert!(localized
                .contains(&json!({"attributePatterns": ["description_zh"], "locales": ["zho"]})));
            assert_eq!(localized.len(), 6);
        }
        adapter.delete_index(&schema.name).await.unwrap();
    }
}
