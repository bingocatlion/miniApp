//! 集群管理模块
//!
//! 提供节点发现、心跳检测、分片路由、故障转移等集群核心功能。
//! 单机模式下使用 `InMemoryClusterRegistry`（始终返回本节点）。
//! 集群模式下可扩展为 Redis / etcd 等远程实现。

mod failover;
mod heartbeat;
#[cfg(feature = "redis-cache")]
mod redis_registry;
mod registry;
mod runtime;
pub mod shard_expansion;
mod shard_router;

pub use failover::{FailoverCoordinator, FailoverEvent, FailoverStrategy};
pub use heartbeat::{HeartbeatConfig, HeartbeatTask, NodeStatusChange};
#[cfg(feature = "redis-cache")]
pub use redis_registry::RedisClusterRegistry;
pub use registry::{
    ClusterNodeInfo, ClusterRegistry, InMemoryClusterRegistry, NodeStatus, ShardAssignment,
    SharedClusterRegistry,
};
pub use runtime::ClusterRuntime;
pub use shard_expansion::{ExpansionPlan, ShardExpansionCoordinator};
pub use shard_router::ShardRouter;

#[cfg(test)]
mod tests;
