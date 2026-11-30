//! 集群运行时管理（G-10/G-11/G-13）
//!
//! 负责：
//! 1) 选择并初始化集群注册中心（内存/Redis）
//! 2) 启动分布式心跳任务
//! 3) 监听 Dead 事件并触发故障转移

use std::sync::Arc;

use log::{info, warn};
use tokio::sync::watch;

use super::failover::{FailoverCoordinator, FailoverStrategy};
use super::heartbeat::{HeartbeatConfig, HeartbeatTask};
use super::registry::{InMemoryClusterRegistry, NodeStatus, SharedClusterRegistry};

#[cfg(feature = "redis-cache")]
use super::redis_registry::RedisClusterRegistry;
#[cfg(feature = "redis-cache")]
use mp_infra::cache::{CacheKeyspace, CachePolicyError};

#[derive(Debug)]
pub struct ClusterRuntime {
    pub registry: SharedClusterRegistry,
    heartbeat_shutdown: watch::Sender<()>,
    pub local_node_id: u64,
}

impl ClusterRuntime {
    /// Starts a cluster using the deployment environment for its registry.
    pub fn start(
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
        heartbeat_interval_seconds: i32,
        heartbeat_timeout_multiplier: i32,
    ) -> Self {
        Self::start_configured(
            local_node_id,
            local_address,
            total_shards,
            heartbeat_interval_seconds,
            heartbeat_timeout_multiplier,
            #[cfg(feature = "redis-cache")]
            CacheKeyspace::from_env,
        )
    }

    /// Starts a cluster with the host's keyspace resolver when Redis is enabled.
    pub fn start_configured(
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
        heartbeat_interval_seconds: i32,
        heartbeat_timeout_multiplier: i32,
        #[cfg(feature = "redis-cache")] cache_keyspace: impl FnOnce() -> Result<
            CacheKeyspace,
            CachePolicyError,
        >,
    ) -> Self {
        let registry = build_registry(
            local_node_id,
            local_address,
            total_shards,
            #[cfg(feature = "redis-cache")]
            cache_keyspace,
        );

        let hb_config = HeartbeatConfig::from_updates_config(
            heartbeat_interval_seconds,
            heartbeat_timeout_multiplier,
        );

        let failover = Arc::new(FailoverCoordinator::new(
            registry.clone(),
            FailoverStrategy::LeastLoaded,
            local_node_id,
        ));

        let task = HeartbeatTask::new(hb_config, registry.clone(), local_node_id)
            .with_on_status_change({
                let failover = failover.clone();
                move |change| {
                    if change.new_status == NodeStatus::Dead {
                        if let Some(event) = failover.handle_node_failure(change.node_id) {
                            info!(
                                "Cluster failover event: failed_node={} reassigned_shards={}",
                                event.failed_node_id,
                                event.reassigned.len()
                            );
                        }
                    }
                }
            });

        let heartbeat_shutdown = task.spawn();

        info!(
            "ClusterRuntime started: node_id={}, total_shards={}",
            local_node_id, total_shards
        );

        Self {
            registry,
            heartbeat_shutdown,
            local_node_id,
        }
    }

    /// Stops the heartbeat and removes the local node from the registry.
    pub fn stop(&self) {
        let _ = self.heartbeat_shutdown.send(());
        self.registry.unregister_node(self.local_node_id);
        info!("ClusterRuntime stopped: node_id={}", self.local_node_id);
    }
}

/// Selects the deployment registry. A configured Redis registry can recover after startup.
fn build_registry(
    local_node_id: u64,
    local_address: String,
    total_shards: u32,
    #[cfg(feature = "redis-cache")] cache_keyspace: impl FnOnce() -> Result<
        CacheKeyspace,
        CachePolicyError,
    >,
) -> SharedClusterRegistry {
    let default_backend = if cfg!(feature = "redis-cache") {
        "redis"
    } else {
        "inmemory"
    };
    let backend = std::env::var("CLUSTER_REGISTRY_BACKEND")
        .unwrap_or_else(|_| default_backend.to_owned())
        .to_lowercase();

    if backend == "redis" {
        #[cfg(feature = "redis-cache")]
        {
            match RedisClusterRegistry::from_env_with_keyspace(
                local_node_id,
                local_address.clone(),
                total_shards,
                cache_keyspace,
            ) {
                Ok(registry) => {
                    info!("Cluster registry backend: redis");
                    return Arc::new(registry);
                }
                Err(e) => {
                    warn!(
                        "Invalid Redis cluster configuration, fallback to inmemory: {}",
                        e
                    );
                }
            }
        }

        #[cfg(not(feature = "redis-cache"))]
        {
            warn!(
                "CLUSTER_REGISTRY_BACKEND=redis ignored because binary was built without redis-cache feature"
            );
        }
    }

    info!("Cluster registry backend: inmemory");
    Arc::new(InMemoryClusterRegistry::new(
        local_node_id,
        local_address,
        total_shards,
    ))
}
