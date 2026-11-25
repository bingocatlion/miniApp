//! Contracts for using the Redis runtime directly from the infrastructure crate.
#![cfg(feature = "redis-runtime")]

use mp_infra::redis_runtime::{RedisConfig, UnifiedRedisClient};

/// The infrastructure constructor selects a mode before any Redis endpoint is reachable.
#[test]
fn should_select_a_redis_topology_without_dialing() {
    let config = RedisConfig::standalone("redis://127.0.0.1:1");
    let client = UnifiedRedisClient::new_lazy(config).expect("offline construction");
    assert_eq!(client.mode_name(), "standalone");
}
