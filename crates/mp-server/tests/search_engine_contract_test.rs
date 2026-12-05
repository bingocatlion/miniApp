//! Run the shared search contracts with either live backend.

#[path = "contract/search_engine.rs"]
mod contract;
#[cfg(all(feature = "diesel-backend", feature = "search-meilisearch"))]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;
#[cfg(all(feature = "diesel-backend", feature = "search-meilisearch"))]
#[path = "contract/search_generation.rs"]
mod search_generation;

#[cfg(feature = "search-meilisearch")]
use std::time::Duration;

#[cfg(feature = "search-meilisearch")]
use mp_server::search::{config::MeilisearchConfig, meilisearch_impl::MeilisearchAdapter};
use mp_server::search::{
    config::{MultilingualConfig, SearchBackend, TypesenseConfig, VectorConfig},
    error::SearchError,
    schema::projection_schema,
    traits::SearchEngineAdapter,
    typesense_impl::TypesenseAdapter,
};
use mp_server::search_index::IndexKind;
use reqwest::{Client, Url};
use rstest::rstest;
use serde_json::{json, Value};
use uuid::Uuid;

use contract::create_title_index;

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

/// Create the selected adapter against an explicit URL and key.
fn adapter(backend: SearchBackend, url: &str, key: &str) -> Box<dyn SearchEngineAdapter> {
    match backend {
        SearchBackend::Typesense => Box::new(typesense_adapter(url, key)),
        #[cfg(feature = "search-meilisearch")]
        SearchBackend::Meilisearch => Box::new(meilisearch_adapter(url, key)),
        #[cfg(not(feature = "search-meilisearch"))]
        SearchBackend::Meilisearch => panic!("Meilisearch is not enabled"),
    }
}

/// Return the fixture environment prefix and backend label from a single selection.
fn engine_names(backend: SearchBackend) -> (&'static str, &'static str) {
    match backend {
        SearchBackend::Typesense => ("TYPESENSE", "typesense"),
        SearchBackend::Meilisearch => ("MEILISEARCH", "meilisearch"),
    }
}

/// Both fixtures run exactly the same trait operations.
#[rstest]
#[case::typesense(SearchBackend::Typesense)]
#[cfg_attr(
    feature = "search-meilisearch",
    case::meilisearch(SearchBackend::Meilisearch)
)]
#[tokio::test]
async fn should_pass_the_shared_search_engine_contract(#[case] backend: SearchBackend) {
    let (env, name) = engine_names(backend);
    let (url, key) = fixture(env);
    contract::run_search_engine_contract(|| adapter(backend, &url, &key), name).await;
}

/// The dual-engine fixture also provisions the worker's PostgreSQL and Redis dependencies.
#[cfg(all(feature = "diesel-backend", feature = "search-meilisearch"))]
#[rstest]
#[case::typesense(SearchBackend::Typesense)]
#[case::meilisearch(SearchBackend::Meilisearch)]
#[tokio::test]
async fn should_reject_stale_generations_and_preserve_deletions(#[case] backend: SearchBackend) {
    use mp_server::search::{client::SearchClient, config::SearchConfig};
    use std::sync::Arc;

    let (env, name) = engine_names(backend);
    let (url, key) = fixture(env);
    let client = Arc::new(
        SearchClient::configured(SearchConfig::default(), backend, Some(&url), Some(&key))
            .await
            .unwrap(),
    );
    let context = search_generation::generation_context(&format!("search_matrix_{name}"));
    search_generation::assert_generation_delivery(client, context, "mp_search_matrix_").await;
}

/// Both live engines enforce the tenant alias and organization filter for console projections.
#[cfg(all(feature = "diesel-backend", feature = "search-meilisearch"))]
#[rstest]
#[case::typesense(SearchBackend::Typesense)]
#[case::meilisearch(SearchBackend::Meilisearch)]
#[tokio::test]
async fn should_search_the_selected_console_index_and_authorized_orgs(
    #[case] backend: SearchBackend,
) {
    use mp_server::search::{
        client::SearchClient,
        config::SearchConfig,
        filter_builder::{AllowedField, FilterBuilder},
        models::SearchRequest,
        query::MiniAppSearch,
    };
    use std::sync::Arc;

    let (env, _) = engine_names(backend);
    let (url, key) = fixture(env);
    let client = Arc::new(
        SearchClient::configured(SearchConfig::default(), backend, Some(&url), Some(&key))
            .await
            .unwrap(),
    );
    let pool = pg_test_db::fresh_pool("console_index_matrix", 1);
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let member = Uuid::new_v4();
    let nonmember = Uuid::new_v4();
    let prefix = "mp_console_scope_";
    let service = MiniAppSearch::with_engine(prefix, client.clone());
    for kind in [IndexKind::MiniApps, IndexKind::Versions, IndexKind::Orgs] {
        let mut physical = Vec::new();
        for (target, id) in [(tenant, "own"), (other_tenant, "foreign")] {
            let schema = projection_schema(kind, prefix, target, 0, &["en-US".into()]).unwrap();
            client.create_index(&schema).await.unwrap();
            let documents: Vec<_> = [(member, id), (nonmember, "other-org")].into_iter().map(|(org, id)| {
                let mut row = json!({"id":id, "tenant_id":target, "state":"active", "updated_at":1, "generation":1});
                let fields = match kind {
                    IndexKind::MiniApps => json!({"app_id":id,"org_id":org,"name":"Weather", "name_en":"Weather", "listing":"listed", "tags":[], "host_app_ids":[], "launch_30d":0}),
                    IndexKind::Versions => json!({"app_id":id,"org_id":org,"app_name":"Weather", "miniapp_id":id,"version_name":"Draft", "submitted_by":1}),
                    IndexKind::Orgs => json!({"org_ref":format!("mp_org_{id}"), "name":"Weather", "owner_name":"Fixture"}),
                };
                row.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
                row
            }).collect();
            client.add_documents(&schema.name, documents).await.unwrap();
            client
                .swap_alias(&kind.alias(prefix, target), &schema.name)
                .await
                .unwrap();
            physical.push(schema.name);
        }
        let filter = FilterBuilder::new(tenant);
        let request = SearchRequest::new("foreign", "Weather").with_filter(filter.clone());
        let page = service.console_index(&pool, kind, &request).await.unwrap();
        assert!(!page.fallback, "{backend:?} {kind:?}");
        assert_eq!(page.result.hits.len(), 2, "{backend:?} {kind:?}");
        assert!(page
            .result
            .hits
            .iter()
            .all(|hit| hit["tenant_id"] == tenant.to_string() && hit["id"] != "foreign"));
        if kind != IndexKind::Orgs {
            let scope = filter
                .and_any_of(AllowedField::OrgId, &[&member.to_string()])
                .unwrap();
            let request = request.clone().with_filter(scope);
            let page = service.console_index(&pool, kind, &request).await.unwrap();
            assert!(!page.fallback, "{backend:?} {kind:?}");
            assert_eq!(page.result.hits.len(), 1, "{backend:?} {kind:?}");
            assert_eq!(page.result.hits[0]["id"], "own");
        }
        if kind == IndexKind::Versions {
            let mut legacy = projection_schema(kind, prefix, tenant, 99, &[]).unwrap();
            legacy
                .fields
                .retain(|field| !matches!(field.name.as_str(), "org_id" | "version_code"));
            client.create_index(&legacy).await.unwrap();
            client
                .add_documents(
                    &legacy.name,
                    vec![json!({
                        "id":"legacy", "tenant_id":tenant, "miniapp_id":"app", "app_id":"app",
                        "app_name":"Weather", "version_name":"Released", "state":"active",
                        "updated_at":1, "generation":1, "submitted_by":1,
                    })],
                )
                .await
                .unwrap();
            let alias = kind.alias(prefix, tenant);
            client.swap_alias(&alias, &legacy.name).await.unwrap();
            let page = service.console_index(&pool, kind, &request).await.unwrap();
            assert!(
                page.fallback,
                "{backend:?} should use PostgreSQL for a legacy version document"
            );
            client.swap_alias(&alias, &physical[0]).await.unwrap();
            let page = service.console_index(&pool, kind, &request).await.unwrap();
            assert!(
                !page.fallback,
                "{backend:?} should resume indexed queries after alias replacement"
            );
            assert_eq!(page.result.hits.len(), 2);
            client.delete_index(&legacy.name).await.unwrap();
        }
        for index in physical {
            client.delete_index(&index).await.unwrap();
        }
    }
}

/// Healthy distribution searches route via the verified tenant alias and advance pages.
#[cfg(feature = "diesel-backend")]
#[tokio::test]
async fn should_page_distribution_search_on_the_verified_tenant_alias() {
    use mp_server::search::{client::SearchClient, config::SearchConfig, query::MiniAppSearch};
    use mp_server::search::{filter_builder::FilterBuilder, models::SearchRequest};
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

        let service = MiniAppSearch::with_engine(prefix, client.clone());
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
        let response = mp_server::monitoring::SystemMetrics::default()
            .metrics_endpoint()
            .await;
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        let expected = format!(
            "mp_search_queries_total{{surface=\"dist\",engine=\"{}\",fallback=\"false\"}} 2",
            client.backend_name()
        );
        assert!(
            std::str::from_utf8(&body)
                .unwrap()
                .lines()
                .any(|line| line == expected),
            "missing {expected}"
        );
        client.delete_index(&schema.name).await.unwrap();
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
#[rstest]
#[case::typesense(SearchBackend::Typesense)]
#[cfg_attr(
    feature = "search-meilisearch",
    case::meilisearch(SearchBackend::Meilisearch)
)]
#[tokio::test]
async fn should_report_engine_outage_when_reading_a_document(#[case] backend: SearchBackend) {
    let adapter = adapter(backend, "http://127.0.0.1:1", "fixture-key");
    assert!(
        matches!(
            adapter.get_document("documents", "first").await,
            Err(SearchError::ConnectionError(_))
        ),
        "{}",
        adapter.backend_name()
    );
}

/// The configured readiness probe reaches each selected native engine.
#[rstest]
#[case::typesense(SearchBackend::Typesense)]
#[cfg_attr(
    feature = "search-meilisearch",
    case::meilisearch(SearchBackend::Meilisearch)
)]
#[tokio::test]
async fn should_report_the_configured_native_search_engine_healthy(#[case] backend: SearchBackend) {
    use mp_server::config::{adapters, AppConfig};
    use mp_server::health::{self, HealthProbes};
    use mp_server::roles::RoleSet;
    use mp_server::startup::search_readiness_probe;
    use std::sync::Arc;

    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config");
    let role = RoleSet::parse("api").unwrap();
    let (env, name) = engine_names(backend);
    let (url, key) = fixture(env);
    let vars = [
        ("STORAGE_BACKEND".into(), "local".into()),
        ("SEARCH_ENGINE".into(), name.into()),
        ("SEARCH_URL".into(), url),
        ("SEARCH_API_KEY".into(), key),
    ]
    .into_iter()
    .collect();
    let config = AppConfig::load_from(&directory, &vars).unwrap();
    let selected = adapters::validate(&config, &role).unwrap().search.unwrap();
    assert_eq!(selected, backend);
    let client = config.search.client(selected).await.unwrap();
    let probe = search_readiness_probe(Some(Arc::new(client)));
    let ready = health::evaluate(&HealthProbes(vec![probe])).await;
    assert!(ready.ready, "{name}");
    assert_eq!(ready.body["checks"]["search"]["status"], "ok", "{name}");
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
