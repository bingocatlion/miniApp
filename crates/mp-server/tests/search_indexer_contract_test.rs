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
    sql_types::{BigInt, Bool, Nullable, Text, Uuid as SqlUuid},
    QueryableByName, RunQueryDsl,
};
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_server::{
    db::DbConnection,
    monitoring::{self, SystemMetrics},
    search::{
        client::SearchClient,
        config::SearchBackend,
        error::SearchError,
        indexer::SearchIndexer,
        rebuild::{request_rebuild, SearchRebuilder},
        schema::projection_schema,
    },
    search_index::IndexKind,
    worker::{Worker, WorkerCtx},
};
use serde_json::json;
use tokio::sync::Notify;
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

/// Resolves the explicitly supplied loopback Redis fixture.
fn redis_fixture_url() -> String {
    let url = std::env::var("MP_TEST_REDIS_URL").expect("redis fixture URL");
    assert_eq!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    url
}

/// Opens a cache client in the test deployment's keyspace.
fn cache_at(url: &str) -> CacheClient {
    CacheClient::open(url, CacheKeyspace::new("staging", None).unwrap()).unwrap()
}

/// Uses the namespaced cache connection shared by both search workers.
fn redis_fixture() -> CacheClient {
    cache_at(&redis_fixture_url())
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
    let mut conn = redis::Client::open(redis_fixture_url())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let key = format!("mp:staging:search:tomb:{alias}:{removed}");
    let generation: Option<i64> = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut conn)
        .await
        .unwrap();
    let ttl: i64 = redis::cmd("TTL")
        .arg(&key)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        generation,
        Some(7),
        "the worker must use the configured cache keyspace"
    );
    assert!((86_390..=86_400).contains(&ttl), "{ttl}");
    let unscoped: bool = redis::cmd("EXISTS")
        .arg(format!("mp:search:tomb:{alias}:{removed}"))
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!(!unscoped);
}

struct ImportGate {
    path: String,
    method: &'static str,
    reject: bool,
    on_match: usize,
    after_forwarding: bool,
    arrived: Notify,
    release: Notify,
    imports: AtomicUsize,
}

/// Proxies the disposable engine and optionally pauses the first import into the staged index.
fn observed_typesense(gates: Vec<Arc<ImportGate>>) -> (String, String, Arc<AtomicUsize>, Server) {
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
        let gates = gates.clone();
        App::new().default_service(web::to(move |req: HttpRequest, body: web::Bytes| {
            let recorded = recorded.clone();
            let upstream = upstream.clone();
            let client = client.clone();
            let gates = gates.clone();
            async move {
                if req.method() == "DELETE" && req.path().contains("/documents/") {
                    recorded.fetch_add(1, Ordering::Relaxed);
                }
                let gate = gates.into_iter().find(|gate| {
                    req.method() == gate.method
                        && req.path() == gate.path
                        && gate.imports.fetch_add(1, Ordering::Relaxed) == gate.on_match
                });
                if let Some(gate) = gate.as_ref().filter(|gate| !gate.after_forwarding) {
                    gate.arrived.notify_one();
                    if gate.reject {
                        return HttpResponse::ServiceUnavailable().finish();
                    }
                    gate.release.notified().await;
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
                if let Some(gate) = gate.filter(|gate| gate.after_forwarding) {
                    assert!(response.status().is_success());
                    gate.arrived.notify_one();
                    return HttpResponse::BadGateway().finish();
                }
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
    let (url, key, deletes, server) = observed_typesense(vec![]);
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

/// Seeds a tenant, an owner and the rebuild lease next to the regular indexer lease.
fn rebuild_fixture(tenant: Uuid) -> (WorkerCtx, WorkerCtx) {
    let indexer = fixture("search_rebuild_native");
    let mut rebuild = indexer.clone();
    rebuild.name = "search_rebuild";
    let mut conn = indexer.pool.get().unwrap();
    sql_query(
        "INSERT INTO mp_platform.worker_lease(name, holder, expires_at, fencing)
         VALUES ('search_rebuild', 'contract', now() + interval '5 minutes', 1)",
    )
    .execute(&mut conn)
    .unwrap();
    sql_query(
        "INSERT INTO public.tenants (id, name, domain) VALUES ($1, 'Rebuild', 'rebuild.test')",
    )
    .bind::<SqlUuid, _>(tenant)
    .execute(&mut conn)
    .unwrap();
    sql_query(
        "INSERT INTO public.users (id, tenant_id, username, email, password_hash)
         VALUES (7, $1, 'owner', 'owner@rebuild.test', 'fixture-only')",
    )
    .bind::<SqlUuid, _>(tenant)
    .execute(&mut conn)
    .unwrap();
    (indexer, rebuild)
}

/// Stores one organization as the source of a projected document.
fn add_org(conn: &mut DbConnection, tenant: Uuid, n: u32) {
    sql_query(
        "INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id)
         VALUES ($1, $2, $3, $4, 7)",
    )
    .bind::<SqlUuid, _>(Uuid::from_u128(u128::from(n)))
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(format!("org_rebuild_{n}"))
    .bind::<Text, _>(format!("Org {n}"))
    .execute(conn)
    .unwrap();
}

/// Publishes a complete rebuild while the old alias serves concurrent additions and deletions.
#[actix_web::test]
async fn should_publish_a_rebuild_during_fifty_adds_and_ten_deletes() {
    let tenant = Uuid::new_v4();
    let kind = IndexKind::Orgs;
    let (active_ctx, rebuild_ctx) = rebuild_fixture(tenant);
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("TYPESENSE", SearchBackend::Typesense).await;
    let schema = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&schema).await.unwrap();
    engine.swap_alias(&alias, &schema.name).await.unwrap();
    {
        let mut conn = active_ctx.pool.get().unwrap();
        request_rebuild(&mut conn, tenant, kind).unwrap();
        for n in 1..=16 {
            add_org(&mut conn, tenant, n);
            if n <= 15 {
                enqueue(
                    &mut conn,
                    tenant,
                    Uuid::from_u128(u128::from(n)),
                    "upsert",
                    i64::from(n),
                );
            }
        }
    }
    let redis = redis_fixture();
    let mut connection = redis.connect().await.unwrap();
    connection
        .set(
            &format!("mp:search:tomb:{alias}:{}", Uuid::from_u128(16)),
            b"50",
            Some(86_400),
        )
        .await
        .unwrap();
    let indexer = SearchIndexer::new(engine.clone(), redis.clone(), PREFIX.into(), Vec::new());
    assert_eq!(indexer.tick(&active_ctx).await.unwrap(), 15);

    let staged = kind.physical_name(PREFIX, tenant, 1);
    let gate = Arc::new(ImportGate {
        path: format!("/collections/{staged}/documents/import"),
        method: "POST",
        reject: false,
        on_match: 0,
        after_forwarding: false,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let (url, key, _, server) = observed_typesense(vec![gate.clone()]);
    let handle = server.handle();
    let server = actix_web::rt::spawn(server);
    let rebuilding = SearchRebuilder::new(
        engine_at(&url, &key, SearchBackend::Typesense).await,
        redis,
        PREFIX.into(),
        Vec::new(),
    );
    let verify = rebuild_ctx.clone();
    let mut build = tokio::spawn(async move { rebuilding.tick(&rebuild_ctx).await });
    tokio::select! {
        result = &mut build => panic!("rebuild ended before the first import: {result:?}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(20), gate.arrived.notified()) => {
            result.expect("staging import did not arrive");
        }
    }
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(schema.name.as_str())
    );
    assert_eq!(
        engine
            .get_document(&alias, &Uuid::from_u128(1).to_string())
            .await
            .unwrap()["name"],
        "Org 1"
    );
    {
        let mut conn = active_ctx.pool.get().unwrap();
        for n in 1..=10u32 {
            let id = Uuid::from_u128(u128::from(n));
            sql_query("UPDATE mp_developer.developer_org SET state = 'tombstoned' WHERE id = $1")
                .bind::<SqlUuid, _>(id)
                .execute(&mut conn)
                .unwrap();
            enqueue(&mut conn, tenant, id, "delete", 100 + i64::from(n));
        }
        for n in 21..=70u32 {
            add_org(&mut conn, tenant, n);
            enqueue(
                &mut conn,
                tenant,
                Uuid::from_u128(u128::from(n)),
                "upsert",
                100 + i64::from(n),
            );
        }
    }
    assert_eq!(indexer.tick(&active_ctx).await.unwrap(), 60);
    gate.release.notify_one();
    assert_eq!(build.await.unwrap().unwrap(), 1);
    let state = publication_state(&verify, tenant);
    assert_eq!((state.applied_generation, state.watermark), (1, 75));
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(staged.as_str())
    );
    for n in (1..=10).chain([16]) {
        assert!(matches!(
            engine
                .get_document(&alias, &Uuid::from_u128(n).to_string())
                .await,
            Err(SearchError::DocumentNotFoundError { .. })
        ));
    }
    for n in (11..=15).chain(21..=70) {
        let doc = engine
            .get_document(&alias, &Uuid::from_u128(n).to_string())
            .await
            .unwrap();
        assert_eq!(doc["name"], format!("Org {n}"));
    }
    handle.stop(true).await;
    server.await.unwrap().unwrap();
}

/// A failed physical import removes its staging index and leaves the published alias intact.
#[actix_web::test]
async fn should_discard_staged_index_when_the_engine_rejects_an_import() {
    let tenant = Uuid::new_v4();
    let (_, ctx) = rebuild_fixture(tenant);
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("TYPESENSE", SearchBackend::Typesense).await;
    let old = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&old).await.unwrap();
    engine.swap_alias(&alias, &old.name).await.unwrap();
    {
        let mut conn = ctx.pool.get().unwrap();
        for n in 1..=2 {
            add_org(&mut conn, tenant, n);
        }
    }
    let staged = kind.physical_name(PREFIX, tenant, 1);
    let gate = Arc::new(ImportGate {
        path: format!("/collections/{staged}/documents/import"),
        method: "POST",
        reject: true,
        on_match: 0,
        after_forwarding: false,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let (url, key, _, server) = observed_typesense(vec![gate.clone()]);
    let handle = server.handle();
    let server = actix_web::rt::spawn(server);
    let rebuilding = SearchRebuilder::new(
        engine_at(&url, &key, SearchBackend::Typesense).await,
        redis_fixture(),
        PREFIX.into(),
        Vec::new(),
    );
    assert!(rebuilding.prepare(&ctx, tenant, kind, 1).await.is_err());
    assert_eq!(gate.imports.load(Ordering::Relaxed), 1);
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(old.name.as_str())
    );
    let response = reqwest::Client::new()
        .get(format!("{url}/collections/{staged}"))
        .header("X-TYPESENSE-API-KEY", key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
    handle.stop(true).await;
    server.await.unwrap().unwrap();
}

#[derive(QueryableByName)]
struct RebuildReceipt {
    #[diesel(sql_type = BigInt)]
    applied_generation: i64,
    #[diesel(sql_type = BigInt)]
    watermark: i64,
    #[diesel(sql_type = Bool)]
    retired_for_one_day: bool,
}

/// The leased worker excludes normal delivery during cutover, replays again, and retires safely.
#[actix_web::test]
async fn should_publish_replay_and_retain_the_previous_generation() {
    let tenant = Uuid::new_v4();
    let (active, rebuild) = rebuild_fixture(tenant);
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("TYPESENSE", SearchBackend::Typesense).await;
    let old = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&old).await.unwrap();
    engine.swap_alias(&alias, &old.name).await.unwrap();
    {
        let mut conn = active.pool.get().unwrap();
        add_org(&mut conn, tenant, 1);
        enqueue(&mut conn, tenant, Uuid::from_u128(1), "upsert", 1);
        request_rebuild(&mut conn, tenant, kind).unwrap();
    }
    let indexer = SearchIndexer::new(engine.clone(), redis_fixture(), PREFIX.into(), Vec::new());
    assert_eq!(indexer.tick(&active).await.unwrap(), 1);
    let gate = Arc::new(ImportGate {
        path: format!("/aliases/{alias}"),
        method: "PUT",
        reject: false,
        on_match: 0,
        after_forwarding: false,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let (url, key, _, server) = observed_typesense(vec![gate.clone()]);
    let handle = server.handle();
    let server = actix_web::rt::spawn(server);
    let worker = Arc::new(SearchRebuilder::new(
        engine_at(&url, &key, SearchBackend::Typesense).await,
        redis_fixture(),
        PREFIX.into(),
        Vec::new(),
    ));
    let (worker_task, ctx) = (worker.clone(), rebuild.clone());
    let mut tick = tokio::spawn(async move { worker_task.tick(&ctx).await });
    tokio::select! {
        result = &mut tick => panic!("rebuild ended before publication: {result:?}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(20), gate.arrived.notified()) => {
            result.expect("alias update did not arrive");
        }
    }
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(old.name.as_str())
    );
    {
        let mut conn = active.pool.get().unwrap();
        add_org(&mut conn, tenant, 2);
        enqueue(&mut conn, tenant, Uuid::from_u128(2), "upsert", 2);
    }
    assert_eq!(indexer.tick(&active).await.unwrap(), 1);
    assert!(matches!(
        engine
            .get_document(&old.name, &Uuid::from_u128(2).to_string())
            .await,
        Err(SearchError::DocumentNotFoundError { .. })
    ));
    gate.release.notify_one();
    assert_eq!(tick.await.unwrap().unwrap(), 1);
    let staged = kind.physical_name(PREFIX, tenant, 1);
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(staged.as_str())
    );
    assert_eq!(
        engine
            .get_document(&alias, &Uuid::from_u128(2).to_string())
            .await
            .unwrap()["generation"],
        2
    );
    let receipt = sql_query(
        "SELECT s.applied_generation, s.watermark,
                r.delete_after BETWEEN now() + interval '23 hours 59 minutes' AND now() + interval '24 hours'
                  AS retired_for_one_day
         FROM mp_search.index_state s
         JOIN mp_search.retired_index r USING (tenant_id, index) WHERE s.tenant_id = $1 AND r.generation = 0",
    )
    .bind::<SqlUuid, _>(tenant)
    .get_result::<RebuildReceipt>(&mut active.pool.get().unwrap())
    .unwrap();
    assert_eq!((receipt.applied_generation, receipt.watermark), (1, 2));
    assert!(receipt.retired_for_one_day);
    assert_eq!(worker.tick(&rebuild).await.unwrap(), 0);
    assert!(engine
        .get_document(&old.name, &Uuid::from_u128(1).to_string())
        .await
        .is_ok());
    sql_query("UPDATE mp_search.retired_index SET delete_after = now() - interval '1 second'")
        .execute(&mut active.pool.get().unwrap())
        .unwrap();
    assert_eq!(worker.tick(&rebuild).await.unwrap(), 1);
    let response = reqwest::Client::new()
        .get(format!("{url}/collections/{}", old.name))
        .header("X-TYPESENSE-API-KEY", key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(staged.as_str())
    );
    handle.stop(true).await;
    server.await.unwrap().unwrap();
}

#[derive(QueryableByName)]
struct PublicationState {
    #[diesel(sql_type = BigInt)]
    applied_generation: i64,
    #[diesel(sql_type = BigInt)]
    watermark: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    switch_generation: Option<i64>,
    #[diesel(sql_type = Bool)]
    switch_rollback: bool,
    #[diesel(sql_type = Nullable<Text>)]
    last_rebuild_error: Option<String>,
}

/// Reads the committed publication receipt after a tick.
fn publication_state(ctx: &WorkerCtx, tenant: Uuid) -> PublicationState {
    sql_query(
        "SELECT applied_generation, watermark, switch_generation, switch_rollback, last_rebuild_error
         FROM mp_search.index_state WHERE tenant_id = $1 AND index = 'orgs'",
    )
    .bind::<SqlUuid, _>(tenant)
    .get_result(&mut ctx.pool.get().unwrap())
    .unwrap()
}

/// Rejects replay after the alias has changed and verifies rollback before allowing retry.
#[actix_web::test]
async fn should_restore_old_alias_after_post_switch_replay_fails() {
    let tenant = Uuid::new_v4();
    let (active, ctx) = rebuild_fixture(tenant);
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("TYPESENSE", SearchBackend::Typesense).await;
    let old = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&old).await.unwrap();
    engine.swap_alias(&alias, &old.name).await.unwrap();
    {
        let mut conn = active.pool.get().unwrap();
        add_org(&mut conn, tenant, 1);
        add_org(&mut conn, tenant, 2);
        enqueue(&mut conn, tenant, Uuid::from_u128(1), "upsert", 1);
        request_rebuild(&mut conn, tenant, kind).unwrap();
    }
    let indexer = SearchIndexer::new(engine.clone(), redis_fixture(), PREFIX.into(), Vec::new());
    assert_eq!(indexer.tick(&active).await.unwrap(), 1);
    let gate = Arc::new(ImportGate {
        path: format!("/aliases/{alias}"),
        method: "PUT",
        reject: false,
        on_match: 0,
        after_forwarding: false,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let replacement = kind.physical_name(PREFIX, tenant, 1);
    let rejection = Arc::new(ImportGate {
        path: format!("/collections/{replacement}/documents/import"),
        method: "POST",
        reject: true,
        on_match: 1,
        after_forwarding: false,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let lost_rollback = Arc::new(ImportGate {
        path: format!("/aliases/{alias}"),
        method: "PUT",
        reject: true,
        on_match: 0,
        after_forwarding: true,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let (url, key, _, server) =
        observed_typesense(vec![gate.clone(), rejection.clone(), lost_rollback]);
    let handle = server.handle();
    let server = actix_web::rt::spawn(server);
    let worker = Arc::new(SearchRebuilder::new(
        engine_at(&url, &key, SearchBackend::Typesense).await,
        redis_fixture(),
        PREFIX.into(),
        Vec::new(),
    ));
    let (worker_task, worker_ctx) = (worker.clone(), ctx.clone());
    let mut tick = tokio::spawn(async move { worker_task.tick(&worker_ctx).await });
    tokio::select! {
        result = &mut tick => panic!("rebuild ended before publication: {result:?}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(20), gate.arrived.notified()) => {
            result.expect("alias update did not arrive");
        }
    }
    {
        let mut conn = active.pool.get().unwrap();
        for n in 3..=4u32 {
            add_org(&mut conn, tenant, n);
            enqueue(
                &mut conn,
                tenant,
                Uuid::from_u128(u128::from(n)),
                "upsert",
                i64::from(n),
            );
        }
    }
    gate.release.notify_one();
    assert!(tick.await.unwrap().is_err());
    assert_eq!(rejection.imports.load(Ordering::Relaxed), 2);
    assert_eq!(
        gate.imports.load(Ordering::Relaxed),
        2,
        "switch plus rollback"
    );
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(old.name.as_str())
    );
    let state = publication_state(&ctx, tenant);
    assert_eq!((state.applied_generation, state.watermark), (0, 1));
    assert_eq!(state.switch_generation, Some(1));
    assert!(state.switch_rollback);
    assert!(state.last_rebuild_error.is_some());
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    let response = reqwest::Client::new()
        .get(format!("{url}/collections/{replacement}"))
        .header("X-TYPESENSE-API-KEY", key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
    let state = publication_state(&ctx, tenant);
    assert_eq!((state.applied_generation, state.watermark), (0, 1));
    assert!(state.switch_generation.is_none());
    assert!(!state.switch_rollback);
    assert!(state.last_rebuild_error.is_some());

    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    let state = publication_state(&ctx, tenant);
    assert_eq!((state.applied_generation, state.watermark), (1, 3));
    assert!(state.last_rebuild_error.is_none());
    handle.stop(true).await;
    server.await.unwrap().unwrap();
}

/// An unknown swap receipt keeps its journal and preserves the possible active index.
#[actix_web::test]
async fn should_reconcile_an_alias_swap_with_a_lost_receipt() {
    let tenant = Uuid::new_v4();
    let (active, ctx) = rebuild_fixture(tenant);
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("TYPESENSE", SearchBackend::Typesense).await;
    let old = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&old).await.unwrap();
    engine.swap_alias(&alias, &old.name).await.unwrap();
    request_rebuild(&mut active.pool.get().unwrap(), tenant, kind).unwrap();
    let gate = Arc::new(ImportGate {
        path: format!("/aliases/{alias}"),
        method: "PUT",
        reject: true,
        on_match: 0,
        after_forwarding: true,
        arrived: Notify::new(),
        release: Notify::new(),
        imports: AtomicUsize::new(0),
    });
    let (url, key, _, server) = observed_typesense(vec![gate]);
    let handle = server.handle();
    let server = actix_web::rt::spawn(server);
    let worker = SearchRebuilder::new(
        engine_at(&url, &key, SearchBackend::Typesense).await,
        redis_fixture(),
        PREFIX.into(),
        Vec::new(),
    );
    assert!(worker.tick(&ctx).await.is_err());
    let replacement = kind.physical_name(PREFIX, tenant, 1);
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(replacement.as_str())
    );
    assert_eq!(publication_state(&ctx, tenant).switch_generation, Some(1));
    {
        let mut conn = active.pool.get().unwrap();
        add_org(&mut conn, tenant, 1);
        enqueue(&mut conn, tenant, Uuid::from_u128(1), "upsert", 1);
    }
    let indexer = SearchIndexer::new(engine.clone(), redis_fixture(), PREFIX.into(), Vec::new());
    assert_eq!(indexer.tick(&active).await.unwrap(), 1);
    assert!(matches!(
        engine
            .get_document(&alias, &Uuid::from_u128(1).to_string())
            .await,
        Err(SearchError::DocumentNotFoundError { .. })
    ));
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(publication_state(&ctx, tenant).applied_generation, 1);
    assert_eq!(
        engine
            .get_document(&alias, &Uuid::from_u128(1).to_string())
            .await
            .unwrap()["name"],
        "Org 1"
    );
    handle.stop(true).await;
    server.await.unwrap().unwrap();
}

/// Resumes from a Meilisearch alias already switched by a worker that lost its database receipt.
#[cfg(feature = "search-meilisearch")]
#[tokio::test]
async fn should_resume_a_published_meilisearch_generation_from_the_journal() {
    let tenant = Uuid::new_v4();
    let (_, ctx) = rebuild_fixture(tenant);
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("MEILISEARCH", SearchBackend::Meilisearch).await;
    let worker = SearchRebuilder::new(engine.clone(), redis_fixture(), PREFIX.into(), Vec::new());
    let old = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&old).await.unwrap();
    engine.swap_alias(&alias, &old.name).await.unwrap();
    request_rebuild(&mut ctx.pool.get().unwrap(), tenant, kind).unwrap();
    assert_eq!(worker.prepare(&ctx, tenant, kind, 1).await.unwrap(), 0);
    sql_query("UPDATE mp_search.index_state SET switch_generation = 1, switch_previous = 0, switch_checkpoint = 0 WHERE tenant_id = $1")
        .bind::<SqlUuid, _>(tenant).execute(&mut ctx.pool.get().unwrap()).unwrap();
    let replacement = kind.physical_name(PREFIX, tenant, 1);
    engine.swap_alias(&alias, &replacement).await.unwrap();
    {
        let mut conn = ctx.pool.get().unwrap();
        add_org(&mut conn, tenant, 1);
        enqueue(&mut conn, tenant, Uuid::from_u128(1), "upsert", 1);
    }
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    let state = publication_state(&ctx, tenant);
    assert_eq!((state.applied_generation, state.watermark), (1, 1));
    assert!(state.switch_generation.is_none());
    assert!(state.last_rebuild_error.is_none());
    assert_eq!(
        engine
            .get_document(&alias, &Uuid::from_u128(1).to_string())
            .await
            .unwrap()["name"],
        "Org 1"
    );
    request_rebuild(&mut ctx.pool.get().unwrap(), tenant, kind).unwrap();
    assert_eq!(worker.tick(&ctx).await.unwrap(), 1);
    assert_eq!(publication_state(&ctx, tenant).applied_generation, 2);
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(kind.physical_name(PREFIX, tenant, 2).as_str())
    );
    assert_eq!(
        engine
            .get_document(&alias, &Uuid::from_u128(1).to_string())
            .await
            .unwrap()["name"],
        "Org 1"
    );
}

/// Retries an interrupted replacement and rejects an attempt to replace a published generation.
#[cfg(feature = "search-meilisearch")]
#[tokio::test]
async fn should_rebuild_stale_meilisearch_staging_without_mutating_the_active_index() {
    let tenant = Uuid::new_v4();
    let (_, ctx) = rebuild_fixture(tenant);
    let kind = IndexKind::Orgs;
    let alias = kind.alias(PREFIX, tenant);
    let engine = engine("MEILISEARCH", SearchBackend::Meilisearch).await;
    let old = projection_schema(kind, PREFIX, tenant, 0, &[]).unwrap();
    engine.create_index(&old).await.unwrap();
    engine.swap_alias(&alias, &old.name).await.unwrap();
    let replacement = projection_schema(kind, PREFIX, tenant, 1, &[]).unwrap();
    engine.create_index(&replacement).await.unwrap();
    let orphan = Uuid::from_u128(99);
    engine
        .add_documents(
            &replacement.name,
            vec![json!({
                "id": orphan, "name": "Partial rebuild data", "generation": 1,
            })],
        )
        .await
        .unwrap();
    add_org(&mut ctx.pool.get().unwrap(), tenant, 1);
    let rebuilding =
        SearchRebuilder::new(engine.clone(), redis_fixture(), PREFIX.into(), Vec::new());
    assert_eq!(rebuilding.prepare(&ctx, tenant, kind, 1).await.unwrap(), 0);
    assert_eq!(
        engine.get_alias(&alias).await.unwrap().as_deref(),
        Some(old.name.as_str())
    );
    let doc_id = Uuid::from_u128(1).to_string();
    assert_eq!(
        engine
            .get_document(&replacement.name, &doc_id)
            .await
            .unwrap()["name"],
        "Org 1"
    );
    assert!(matches!(
        engine
            .get_document(&replacement.name, &orphan.to_string())
            .await,
        Err(SearchError::DocumentNotFoundError { .. })
    ));
    engine.swap_alias(&alias, &replacement.name).await.unwrap();
    assert!(rebuilding.prepare(&ctx, tenant, kind, 1).await.is_err());
    assert_eq!(
        engine.get_document(&alias, &doc_id).await.unwrap()["name"],
        "Org 1"
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let redis_url = format!("redis://{}", listener.local_addr().unwrap());
    drop(listener);
    let unavailable = SearchRebuilder::new(
        engine.clone(),
        cache_at(&redis_url),
        PREFIX.into(),
        Vec::new(),
    );
    assert!(unavailable.prepare(&ctx, tenant, kind, 2).await.is_err());
    let next = kind.physical_name(PREFIX, tenant, 2);
    assert!(matches!(
        engine.get_document(&next, &doc_id).await,
        Err(SearchError::IndexNotFoundError(_))
    ));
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
