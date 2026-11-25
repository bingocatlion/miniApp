//! Exercises the common cache contract against an isolated Redis fixture.

#[path = "contract/cache.rs"]
mod contract;

use mp_infra::cache::{CacheClient, CacheKeyspace};

/// Run the cache contract with a standalone Redis fixture.
#[tokio::test]
async fn standalone_cache_contract() {
    let url = std::env::var("MP_TEST_REDIS_URL").expect("run with an isolated Redis fixture");
    let prefix = format!("mp:test:cache-contract:{}:", uuid::Uuid::new_v4());
    let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    contract::exercise(
        CacheClient::open(&url, keys).unwrap(),
        &prefix,
        &[url.as_str()],
    )
    .await;
}
