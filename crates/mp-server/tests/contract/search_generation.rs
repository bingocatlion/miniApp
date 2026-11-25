//! Shared worker contract for old generations and durable projectable state.

use std::sync::Arc;

use diesel::{
    sql_query,
    sql_types::{BigInt, Text, Uuid as SqlUuid},
    RunQueryDsl,
};
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_server::{
    db::DbConnection,
    search::{
        client::SearchClient, error::SearchError, indexer::SearchIndexer, schema::projection_schema,
    },
    search_index::IndexKind,
    worker::{Worker, WorkerCtx},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::pg_test_db;

/// Creates a separate queue and lease for each scenario.
pub fn generation_context(name: &str) -> WorkerCtx {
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

/// Resolves the explicitly supplied loopback Redis fixture.
pub fn redis_fixture_url() -> String {
    let url = std::env::var("MP_TEST_REDIS_URL").expect("redis fixture URL");
    assert_eq!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    url
}

/// Opens a cache client in the test deployment's keyspace.
pub fn cache_at(url: &str) -> CacheClient {
    CacheClient::open(url, CacheKeyspace::new("staging", None).unwrap()).unwrap()
}

/// Uses the namespaced cache connection shared by both search workers.
pub fn redis_fixture() -> CacheClient {
    cache_at(&redis_fixture_url())
}

/// Seeds a due outbox message with a controlled generation.
pub fn enqueue(conn: &mut DbConnection, tenant: Uuid, doc: Uuid, op: &str, generation: i64) {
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
pub async fn assert_generation_delivery(engine: Arc<SearchClient>, ctx: WorkerCtx, prefix: &str) {
    let redis = redis_fixture();
    let tenant = Uuid::new_v4();
    let removed = Uuid::new_v4();
    let newer = Uuid::new_v4();
    let kind = IndexKind::Orgs;
    let alias = kind.alias(prefix, tenant);
    let schema = projection_schema(kind, prefix, tenant, 0, &[]).unwrap();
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
    let worker = SearchIndexer::new(engine.clone(), redis.clone(), prefix.into(), Vec::new());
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
    let mut conn = mp_infra::redis_state::RedisStateClient::open(&redis_fixture_url())
        .unwrap()
        .connect()
        .unwrap();
    let key = format!("mp:staging:search:tomb:{alias}:{removed}");
    let generation = conn.get_integer(&key).unwrap();
    let ttl = conn.ttl(&key).unwrap();
    assert_eq!(
        generation,
        Some(7),
        "the worker must use the configured cache keyspace"
    );
    assert!((86_390..=86_400).contains(&ttl), "{ttl}");
    let unscoped = conn
        .exists(&format!("mp:search:tomb:{alias}:{removed}"))
        .unwrap();
    assert!(!unscoped);
    engine.delete_index(&schema.name).await.unwrap();
}
