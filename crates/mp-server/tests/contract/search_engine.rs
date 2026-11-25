//! Transport-independent contracts for the live search adapters.

use mp_server::search::{
    error::SearchError,
    filter_builder::{AllowedField, FilterBuilder},
    models::{FieldDefinition, FieldType, IndexSchema, SearchRequest, VectorQuery},
    schema::projection_schema,
    traits::SearchEngineAdapter,
};
use mp_server::search_index::IndexKind;
use serde_json::json;
use uuid::Uuid;

/// Exercise the same lifecycle, queries and mutations through the selected adapter factory.
pub async fn run_search_engine_contract(
    factory: impl FnOnce() -> Box<dyn SearchEngineAdapter>,
    expected_backend: &str,
) {
    let adapter = factory();
    assert_eq!(adapter.backend_name(), expected_backend);
    assert!(
        adapter.check_health().await.unwrap().healthy,
        "{expected_backend}"
    );
    let adapter = adapter.as_ref();
    assert_index_deletion_receipt(adapter).await;
    assert_native_tenant_filter(adapter).await;
    assert_native_language_fields(adapter).await;
    assert_alias_follows_generation(adapter).await;
    assert_idempotent_projection_batches(adapter).await;
}

/// Creates a document index for the shared adapter behavior contracts.
pub async fn create_title_index(adapter: &dyn SearchEngineAdapter, name: &str) {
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
    assert_eq!(adapter.get_alias(&alias).await.unwrap(), Some(next.clone()));
    adapter.delete_index(&previous).await.unwrap();
    adapter.delete_index(&next).await.unwrap();
}

/// Replaying a projection replaces documents and repeated deletes succeed.
async fn assert_idempotent_projection_batches(adapter: &dyn SearchEngineAdapter) {
    let ids = vec!["first".to_owned(), "second".to_owned()];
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
