//! Vector-tier distribution through the production signed HTTP route and native engines.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use actix_web::{web, App, HttpServer};
use diesel::{connection::SimpleConnection, Connection, PgConnection};
use mp_server::search::{
    client::SearchClient,
    config::{SearchBackend, SearchConfig},
    models::{
        FieldDefinition, FieldType, IndexSchema, VectorAlgorithm, VectorFieldConfig, VectorMetric,
    },
    schema::projection_schema,
};
use mp_server::search_index::IndexKind;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{
    adapter_startup, manifest_fixture, pg_test_db, search_url_for, seed_host_key, start_server,
    LocalKmsEnvelope, HOST_WRAP_REF, TENANT_WRAP_REF,
};

/// The vector-only match and the keyword-only match share the signed host filter and pagination.
#[rstest::rstest]
#[case::typesense("TYPESENSE", "typesense", SearchBackend::Typesense)]
#[case::meilisearch("MEILISEARCH", "meilisearch", SearchBackend::Meilisearch)]
#[actix_web::test]
async fn should_return_keyword_and_semantic_matches_for_signed_vector_tier(
    #[case] fixture: &str,
    #[case] engine: &str,
    #[case] backend: SearchBackend,
) {
    // given
    let endpoint = std::env::var(format!("MP_TEST_{fixture}_URL")).unwrap();
    assert_eq!(
        reqwest::Url::parse(&endpoint).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let api_key = std::env::var(format!("MP_TEST_{fixture}_API_KEY")).unwrap();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let index = SearchClient::configured(
        SearchConfig::default(),
        backend,
        Some(&endpoint),
        Some(&api_key),
    )
    .await
    .unwrap();
    let (tenant, host, plan, other_host) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let role = format!("dist_hybrid_{}", Uuid::new_v4().simple());
    let initialized = adapter_startup::serving_database("dist_hybrid_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin_url.username()).unwrap();
    database.set_password(admin_url.password()).unwrap();
    let mut admin = PgConnection::establish(database.as_str()).unwrap();
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_app, mp_identity_readonly TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         INSERT INTO mp_saas.tenant_plan(id,name,search_tier) VALUES ('{plan}','Vector','vector');
         INSERT INTO public.tenants(id,name,domain,plan_id,default_locale)
           VALUES ('{tenant}','Hybrid','hybrid.example','{plan}','en-US');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','hybrid-host','Hybrid',ARRAY['web']),
                  ('{other_host}','{tenant}','other-host','Other',ARRAY['web']);"
        ))
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    std::fs::write(&kms_key, [0x26; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let (host_key, signing_key) = seed_host_key(&mut admin, &kms, host).await;
    let device = manifest_fixture::Device {
        tenant,
        host,
        id: Uuid::nil(),
    };
    let (keyword, semantic, filtered) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let prefix = "mp_hybrid_contract_";
    let locales = ["en-US".into()];
    let schema = projection_schema(IndexKind::MiniApps, prefix, tenant, 1, &locales).unwrap();
    create_vector_index(&index, schema.clone(), backend, &http, &endpoint, &api_key).await;
    let mut documents = Vec::new();
    for (id, code, title, indexed_host) in [
        (keyword, 81, "Weather forecast", host),
        (semantic, 82, "Storm warning", host),
        (filtered, 83, "Rain radar", other_host),
    ] {
        manifest_fixture::seed_manifest_release(&mut admin, &device, id, "stable", code, "4.0.0");
        let mut document = json!({
            "id": id, "tenant_id": tenant, "app_id": format!("mp_app_{code}"), "org_id": "org_fixture",
            "state": "active", "listing": "listed", "name": title, "name_en": title,
            "tags": [], "host_app_ids": [indexed_host], "updated_at": 1, "generation": 1, "launch_30d": 0,
        });
        let vector = (id != keyword).then_some([1.0, 0.0, 0.0]);
        match backend {
            SearchBackend::Typesense if vector.is_some() => document["embedding"] = json!(vector),
            SearchBackend::Typesense => (),
            SearchBackend::Meilisearch => document["_vectors"] = json!({"embedding": vector}),
        }
        documents.push(document);
    }
    let mut keyword_document = documents[0].clone();
    keyword_document.as_object_mut().unwrap().remove("_vectors");
    index.add_documents(&schema.name, documents).await.unwrap();
    index
        .swap_alias(&IndexKind::MiniApps.alias(prefix, tenant), &schema.name)
        .await
        .unwrap();

    let (embedding_url, calls, embedding_server) = serve_test_embeddings();
    let config = directory.path().join("config");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(config.join("local.toml"), format!(
        "[search.embedding]\nbackend = 'localhttp'\n[search.embedding.local_http]\nurl = '{embedding_url}'\ntimeout_ms = 1500\n"
    )).unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let (mut server, origin) = start_server(
        &http,
        directory.path(),
        database.as_str(),
        &[
            ("KMS_BACKEND", "local"),
            ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
            ("KMS_TENANT_KEY_WRAP_REF", TENANT_WRAP_REF),
            ("SEARCH_ENGINE", engine),
            ("SEARCH_URL", &endpoint),
            ("SEARCH_API_KEY", &api_key),
            ("SEARCH_INDEX_PREFIX", prefix),
        ],
    )
    .await;

    // when
    let query = |params: &[(&str, &str)]| {
        http.get(search_url_for(
            &origin,
            &host_key.host_key,
            &signing_key,
            params,
        ))
    };
    let first: Value = query(&[("q", "weather"), ("limit", "1")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // then
    assert_eq!(first["code"], 0, "{engine}: {first}");
    let cursor = first["data"]["next_cursor"]
        .as_str()
        .unwrap_or_else(|| panic!("{engine}: expected a second hybrid hit, got {first}"));
    let second: Value = query(&[("q", "weather"), ("limit", "1"), ("cursor", cursor)])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second["code"], 0, "{engine}: {second}");
    let mut versions = [first, second.clone()]
        .map(|page| page["data"]["items"][0]["versionCode"].as_u64().unwrap());
    versions.sort_unstable();
    assert_eq!(versions, [81, 82]);
    assert!(second["data"]["next_cursor"].is_null());
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "one query embedding per page"
    );

    // Meilisearch 1.12 retains index settings when the instance disables vector search.
    if backend == SearchBackend::Meilisearch {
        set_vector_store(&http, &endpoint, &api_key, false).await;
        let keyword: Value = query(&[("q", "weather"), ("limit", "1")])
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        set_vector_store(&http, &endpoint, &api_key, true).await;
        assert_eq!(keyword["code"], 0, "disabled vector store: {keyword}");
        assert_eq!(keyword["data"]["items"][0]["versionCode"], 81);
        assert!(keyword["data"]["next_cursor"].is_null());
        assert_eq!(
            calls.load(Ordering::Relaxed),
            2,
            "disabled vector store needs no embedding"
        );
    }

    // Repoint the same tenant alias to a generation whose schema supports keywords only.
    let keyword_schema =
        projection_schema(IndexKind::MiniApps, prefix, tenant, 2, &locales).unwrap();
    index.create_index(&keyword_schema).await.unwrap();
    index
        .add_documents(&keyword_schema.name, vec![keyword_document])
        .await
        .unwrap();
    index
        .swap_alias(
            &IndexKind::MiniApps.alias(prefix, tenant),
            &keyword_schema.name,
        )
        .await
        .unwrap();
    let fallback: Value = query(&[("q", "weather"), ("limit", "1")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fallback["code"], 0, "{engine}: {fallback}");
    assert_eq!(fallback["data"]["items"][0]["versionCode"], 81);
    assert!(fallback["data"]["next_cursor"].is_null());
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "a keyword generation needs no embedding request"
    );
    index.delete_index(&keyword_schema.name).await.unwrap();
    let unavailable: Value = query(&[("q", "weather")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unavailable["code"], 3501, "{engine}: {unavailable}");

    server.kill().await.unwrap();
    embedding_server.stop(false).await;
    index.delete_index(&schema.name).await.unwrap();
}

/// Provisions the vector capability on the actual fixture index.
async fn create_vector_index(
    index: &SearchClient,
    mut schema: IndexSchema,
    backend: SearchBackend,
    http: &reqwest::Client,
    endpoint: &str,
    key: &str,
) {
    if backend == SearchBackend::Typesense {
        schema.fields.push(FieldDefinition {
            name: "embedding".into(),
            field_type: FieldType::Vector,
            searchable: false,
            filterable: false,
            sortable: false,
            optional: true,
            vector_config: Some(VectorFieldConfig {
                dimension: 3,
                metric: VectorMetric::Cosine,
                algorithm: VectorAlgorithm::Hnsw,
            }),
            multilingual_config: None,
        });
    }
    index.create_index(&schema).await.unwrap();
    if backend == SearchBackend::Meilisearch {
        set_vector_store(http, endpoint, key, true).await;
        let task: meilisearch_sdk::task_info::TaskInfo = http
            .patch(format!(
                "{endpoint}/indexes/{}/settings/embedders",
                schema.name
            ))
            .bearer_auth(key)
            .json(&json!({"embedding": {"source": "userProvided", "dimensions": 3}}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let client = meilisearch_sdk::client::Client::new(endpoint, Some(key)).unwrap();
        let task = task.wait_for_completion(&client, None, None).await.unwrap();
        assert!(
            matches!(task, meilisearch_sdk::tasks::Task::Succeeded { .. }),
            "{task:?}"
        );
    }
}

/// Changes the native vector-store switch on the isolated Meilisearch instance.
async fn set_vector_store(http: &reqwest::Client, endpoint: &str, key: &str, enabled: bool) {
    http.patch(format!("{endpoint}/experimental-features"))
        .bearer_auth(key)
        .json(&json!({"vectorStore": enabled}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
}

/// Supplies deterministic query embeddings over loopback without involving a remote model.
fn serve_test_embeddings() -> (String, Arc<AtomicUsize>, actix_web::dev::ServerHandle) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/embed", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let server_calls = calls.clone();
    let server = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::from(server_calls.clone()))
            .route(
                "/embed",
                web::post().to(
                    |body: web::Json<Value>, calls: web::Data<AtomicUsize>| async move {
                        assert_eq!(body["input"], "weather");
                        calls.fetch_add(1, Ordering::Relaxed);
                        web::Json(json!({"embedding": [1.0, 0.0, 0.0]}))
                    },
                ),
            )
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    (url, calls, handle)
}
