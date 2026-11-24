//! Leased search delivery against PostgreSQL, Redis and native search.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    net::TcpListener,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use actix_web::{dev::Server, http::StatusCode, web, App, HttpRequest, HttpResponse, HttpServer};
use diesel::{
    sql_query,
    sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid},
    QueryableByName, RunQueryDsl,
};
use mp_server::{
    db::DbConnection,
    monitoring::{self, SystemMetrics},
    search::{
        client::SearchClient, config::SearchBackend, error::SearchError, indexer::SearchIndexer,
        schema::projection_schema,
    },
    search_index::IndexKind,
    worker::{Worker, WorkerCtx},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const PREFIX: &str = "mp_indexer_contract_";

/// Creates a separate queue and lease for each scenario.
fn fixture(name: &str) -> WorkerCtx {
    let pool = pg_test_db::fresh_pool(name, 3);
    sql_query(
        "INSERT INTO mp_platform.worker_lease(name, holder, expires_at, fencing)
       VALUES ('search_indexer', 'contract', now() + interval '5 minutes', 1)",
    )
    .execute(&mut pool.get().unwrap())
    .unwrap();
    WorkerCtx {
        pool,
        name: "search_indexer",
        domain: "search",
        holder: "contract".into(),
        fencing: 1,
        cancel: CancellationToken::new(),
    }
}

/// Opens the explicitly supplied loopback Typesense or Meilisearch fixture.
async fn engine(name: &str, backend: SearchBackend) -> Arc<SearchClient> {
    let (url, key) = endpoint(name);
    engine_at(&url, &key, backend).await
}

/// Resolves only explicitly supplied loopback fixture endpoints.
fn endpoint(name: &str) -> (String, String) {
    let url = std::env::var(format!("MP_TEST_{name}_URL")).expect("search fixture URL");
    assert_eq!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let key = std::env::var(format!("MP_TEST_{name}_API_KEY")).expect("search fixture key");
    (url, key)
}

/// Configures the same client used by the process worker.
async fn engine_at(url: &str, key: &str, backend: SearchBackend) -> Arc<SearchClient> {
    Arc::new(
        SearchClient::configured(Default::default(), backend, Some(url), Some(key))
            .await
            .unwrap(),
    )
}

/// Opens the explicitly supplied loopback Redis fixture.
fn redis_fixture() -> redis::Client {
    let url = std::env::var("MP_TEST_REDIS_URL").expect("redis fixture URL");
    assert_eq!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    redis::Client::open(url).unwrap()
}

/// Seeds a due outbox message with a controlled generation.
fn enqueue(conn: &mut DbConnection, tenant: Uuid, doc: Uuid, op: &str, generation: i64) {
    sql_query(
        "INSERT INTO mp_search.search_outbox(tenant_id,index,doc_id,op,generation)
               VALUES ($1,'orgs',$2,$3,$4)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(doc.to_string())
    .bind::<Text, _>(op)
    .bind::<BigInt, _>(generation)
    .execute(conn)
    .unwrap();
}

/// Seeds two versioned documents and applies a delete plus an older update.
async fn assert_generation_delivery(engine: Arc<SearchClient>, ctx: WorkerCtx) {
    let redis = redis_fixture();
    let tenant = Uuid::new_v4();
    let removed = Uuid::new_v4();
    let newer = Uuid::new_v4();
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let schema = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&schema).await.unwrap();
    engine.swap_alias(&alias, &schema.name).await.unwrap();
    let documents = [(removed, 4), (newer, 9)]
        .into_iter()
        .map(|(id, generation)| {
            json!({
                "id": id, "tenant_id": tenant, "org_ref": "org_test", "name": "Keep current data",
                "owner_name": "Owner", "state": "active", "updated_at": 1, "generation": generation,
            })
        })
        .collect();
    engine.add_documents(&alias, documents).await.unwrap();
    {
        let mut conn = ctx.pool.get().unwrap();
        for (doc, op, generation) in [
            (removed, "upsert", 5),
            (removed, "delete", 7),
            (removed, "upsert", 6),
            (newer, "upsert", 8),
        ] {
            enqueue(&mut conn, tenant, doc, op, generation);
        }
    }
    let worker = SearchIndexer::new(engine.clone(), redis.clone(), PREFIX.into(), Vec::new());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 4);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    assert!(matches!(
        engine.get_document(&alias, &removed.to_string()).await,
        Err(SearchError::DocumentNotFoundError { .. })
    ));
    let doc = engine
        .get_document(&alias, &newer.to_string())
        .await
        .unwrap();
    assert_eq!(doc["generation"], 9);
    let mut conn = redis.get_multiplexed_async_connection().await.unwrap();
    let key = format!("mp:search:tomb:{alias}:{removed}");
    let generation: i64 = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut conn)
        .await
        .unwrap();
    let ttl: i64 = redis::cmd("TTL")
        .arg(&key)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert_eq!(generation, 7);
    assert!((86_390..=86_400).contains(&ttl), "{ttl}");
}

/// Proxies the disposable engine and counts only document delete requests.
fn observed_typesense() -> (String, String, Arc<AtomicUsize>, Server) {
    let (upstream, key) = endpoint("TYPESENSE");
    let deletes = Arc::new(AtomicUsize::new(0));
    let recorded = deletes.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let client = reqwest::Client::new();
    let server = HttpServer::new(move || {
        let upstream = upstream.clone();
        let recorded = recorded.clone();
        let client = client.clone();
        App::new().default_service(web::to(move |req: HttpRequest, body: web::Bytes| {
            let recorded = recorded.clone();
            let upstream = upstream.clone();
            let client = client.clone();
            async move {
                if req.method() == "DELETE" && req.path().contains("/documents/") {
                    recorded.fetch_add(1, Ordering::Relaxed);
                }
                let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes()).unwrap();
                let mut forwarded = client
                    .request(method, format!("{upstream}{}", req.uri()))
                    .body(body);
                for header in ["x-typesense-api-key", "content-type"] {
                    if let Some(value) = req.headers().get(header) {
                        forwarded = forwarded.header(header, value.to_str().unwrap());
                    }
                }
                let response = forwarded.send().await.unwrap();
                HttpResponse::build(StatusCode::from_u16(response.status().as_u16()).unwrap())
                    .body(response.bytes().await.unwrap())
            }
        }))
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    (url, key, deletes, server)
}

/// Confirms one native delete in the coalesced batch and preserves newer documents.
#[actix_web::test]
async fn should_coalesce_and_preserve_newer_typesense_generation() {
    let (url, key, deletes, server) = observed_typesense();
    let handle = server.handle();
    let server = actix_web::rt::spawn(server);
    assert_generation_delivery(
        engine_at(&url, &key, SearchBackend::Typesense).await,
        fixture("search_indexer_typesense"),
    )
    .await;
    assert_eq!(deletes.load(Ordering::Relaxed), 1);
    handle.stop(true).await;
    server.await.unwrap().unwrap();
}

/// Exercises the same worker behavior through native Meilisearch task acknowledgements.
#[cfg(feature = "search-meilisearch")]
#[tokio::test]
async fn should_coalesce_and_preserve_newer_meilisearch_generation() {
    assert_generation_delivery(
        engine("MEILISEARCH", SearchBackend::Meilisearch).await,
        fixture("search_indexer_meilisearch"),
    )
    .await;
}

#[derive(QueryableByName)]
struct QueueState {
    #[diesel(sql_type = BigInt)]
    pending: i64,
    #[diesel(sql_type = BigInt)]
    attempted: i64,
    #[diesel(sql_type = BigInt)]
    delayed: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    watermark: Option<i64>,
}

/// Reads the attempts and checkpoint committed by the real worker.
fn state(conn: &mut DbConnection) -> QueueState {
    sql_query(
        "SELECT count(*) FILTER (WHERE processed_at IS NULL) AS pending,
         count(*) FILTER (WHERE attempts > 0) AS attempted,
         count(*) FILTER (WHERE next_attempt_at > now()) AS delayed,
         (SELECT max(watermark) FROM mp_search.index_state) AS watermark
         FROM mp_search.search_outbox",
    )
    .get_result(conn)
    .unwrap()
}

/// Persists a real source batch accrued during an outage.
fn seed_source(conn: &mut DbConnection, tenant: Uuid) -> Vec<(Uuid, String)> {
    sql_query("INSERT INTO public.tenants(id,name,domain) VALUES ($1,'Indexer','indexer.test')")
        .bind::<SqlUuid, _>(tenant)
        .execute(conn)
        .unwrap();
    sql_query(
        "INSERT INTO public.users(id,tenant_id,username,email,password_hash,real_name)
        VALUES (840001,$1,'worker-owner','owner@indexer.test','fixture-only','Worker Owner')",
    )
    .bind::<SqlUuid, _>(tenant)
    .execute(conn)
    .unwrap();
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = SqlUuid)]
        id: Uuid,
        #[diesel(sql_type = Text)]
        name: String,
    }
    sql_query(
        "INSERT INTO mp_developer.developer_org(id,tenant_id,org_ref,name,owner_user_id,state)
        SELECT gen_random_uuid(), $1, 'org_indexer_' || n, 'Recovered organization ' || n, 840001,'active'
        FROM generate_series(1,100) n RETURNING id, name",
    )
    .bind::<SqlUuid, _>(tenant)
    .load::<Row>(conn)
    .unwrap()
    .into_iter()
    .map(|row| (row.id, row.name))
    .collect()
}

/// Replays all 100 due rows after an unreachable engine returns while preserving attempts.
#[tokio::test]
async fn should_durably_recover_a_real_engine_outage_without_attempts() {
    let ctx = fixture("search_indexer_outage");
    let tenant = Uuid::new_v4();
    let ids = {
        let mut conn = ctx.pool.get().unwrap();
        let ids = seed_source(&mut conn, tenant);
        for (id, _) in &ids {
            enqueue(&mut conn, tenant, *id, "upsert", 10);
        }
        sql_query("UPDATE mp_search.search_outbox
            SET created_at = now() - interval '10 minutes', next_attempt_at = now() - interval '10 minutes'")
            .execute(&mut conn).unwrap();
        ids
    };
    let redis = redis_fixture();
    let outage = engine_at(
        "http://127.0.0.1:1",
        "fixture-key",
        SearchBackend::Typesense,
    )
    .await;
    let worker = SearchIndexer::new(outage, redis.clone(), PREFIX.into(), Vec::new());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 100);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    {
        let mut conn = ctx.pool.get().unwrap();
        let after = state(&mut conn);
        assert_eq!(
            (
                after.pending,
                after.attempted,
                after.delayed,
                after.watermark
            ),
            (100, 0, 100, None)
        );
        sql_query("UPDATE mp_search.search_outbox SET next_attempt_at = now()")
            .execute(&mut conn)
            .unwrap();
    }

    let healthy = engine("TYPESENSE", SearchBackend::Typesense).await;
    let alias = IndexKind::Orgs.alias(PREFIX, tenant);
    // Simulate the prior attempt creating the collection before publishing its alias.
    let schema = projection_schema(IndexKind::Orgs, PREFIX, tenant, 0, &[]).unwrap();
    healthy.create_index(&schema).await.unwrap();
    let worker = SearchIndexer::new(healthy.clone(), redis, PREFIX.into(), Vec::new());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 100);
    assert_eq!(healthy.get_alias(&alias).await.unwrap(), Some(schema.name));
    let after = state(&mut ctx.pool.get().unwrap());
    assert_eq!(
        (after.pending, after.attempted, after.watermark),
        (0, 0, Some(100))
    );
    for (id, name) in &ids {
        let doc = healthy.get_document(&alias, &id.to_string()).await.unwrap();
        assert_eq!(doc["generation"], 10);
        assert_eq!(doc["name"], *name);
    }

    let removed = ids[0].0;
    enqueue(&mut ctx.pool.get().unwrap(), tenant, removed, "delete", 11);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    enqueue(&mut ctx.pool.get().unwrap(), tenant, removed, "upsert", 10);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert!(matches!(
        healthy.get_document(&alias, &removed.to_string()).await,
        Err(SearchError::DocumentNotFoundError { .. })
    ));
    assert_eq!(state(&mut ctx.pool.get().unwrap()).pending, 0);
}

/// Exports a dead-letter count after the transition is committed, including across later ticks.
#[actix_web::test]
async fn should_count_committed_dead_letters() {
    let ctx = fixture("search_indexer_dead");
    sql_query(
        "INSERT INTO mp_search.search_outbox(tenant_id,index,doc_id,op,generation,attempts)
               VALUES (gen_random_uuid(),'orgs','invalid-document-id','upsert',1,9)",
    )
    .execute(&mut ctx.pool.get().unwrap())
    .unwrap();
    let engine = engine("TYPESENSE", SearchBackend::Typesense).await;
    let worker = SearchIndexer::new(engine, redis_fixture(), PREFIX.into(), Vec::new());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(worker.tick(&ctx).await.unwrap(), 0);
    let after = state(&mut ctx.pool.get().unwrap());
    assert_eq!(
        (after.pending, after.attempted, after.watermark),
        (0, 1, None)
    );

    let app = actix_web::test::init_service(
        App::new()
            .app_data(web::Data::new(SystemMetrics::default()))
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics")),
    )
    .await;
    let response = actix_web::test::call_and_read_body(
        &app,
        actix_web::test::TestRequest::get()
            .uri("/metrics")
            .to_request(),
    )
    .await;
    assert!(std::str::from_utf8(&response)
        .unwrap()
        .lines()
        .any(|line| line == "mp_search_dead_total 1"));
}
