//! Exercises the common contract against each isolated Redis topology.

#[path = "contract/cache.rs"]
mod contract;

use mp_infra::{
    cache::{CacheClient, CacheKeyspace},
    redis_runtime::RedisConfig,
};

/// Run the same workload through the configured topology and inspect the data nodes.
async fn exercise(config: RedisConfig, nodes: &[&str]) {
    let prefix = format!("mp:test:cache-contract:{}:", uuid::Uuid::new_v4());
    let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    let cache = CacheClient::from_topology(config, keys).unwrap();
    contract::exercise(cache, &prefix, nodes).await;
}

/// Run the cache contract against a standalone server.
#[tokio::test]
async fn standalone_cache_contract() {
    let url = fixture_url("MP_TEST_REDIS_URL");
    exercise(RedisConfig::standalone(&url), &[&url]).await;
}

/// Run the same cache contract through Sentinel discovery.
#[tokio::test]
async fn sentinel_cache_contract() {
    let data = fixture_url("MP_TEST_REDIS_URL");
    let sentinel = fixture_url("MP_TEST_REDIS_SENTINEL_URL");
    exercise(RedisConfig::sentinel("mymaster", vec![sentinel]), &[&data]).await;
}

/// Run the same contract against a cluster, seeded from a single primary.
#[tokio::test]
async fn cluster_cache_contract() {
    let cluster = fixture_url("MP_TEST_REDIS_CLUSTER_NODES");
    let nodes: Vec<_> = cluster.split(',').collect();
    assert_eq!(nodes.len(), 3, "the fixture must span three primaries");
    exercise(RedisConfig::cluster(vec![nodes[0].to_owned()]), &nodes).await;
}

/// Require an isolated endpoint for each topology so a missing fixture fails the test.
fn fixture_url(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing isolated fixture {name}"))
}
