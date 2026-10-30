//! 分片路由器
//!
//! 基于 `ClusterRegistry` 的分片→节点路由，提供本地/远程判定能力。

use std::sync::Arc;

use log::debug;

use super::registry::{ClusterRegistry, SharedClusterRegistry};

/// 分片路由器。
///
/// 封装分片 ID 计算和节点路由逻辑，供 consumer、manager 等模块使用。
#[derive(Debug, Clone)]
pub struct ShardRouter {
    registry: SharedClusterRegistry,
    local_node_id: u64,
    total_shards: u32,
}

impl ShardRouter {
    /// 创建分片路由器。
    pub fn new(registry: SharedClusterRegistry, local_node_id: u64, total_shards: u32) -> Self {
        Self {
            registry,
            local_node_id,
            total_shards,
        }
    }

    /// 获取总分片数。
    pub fn total_shards(&self) -> u32 {
        self.total_shards
    }

    /// 获取本节点 ID。
    pub fn local_node_id(&self) -> u64 {
        self.local_node_id
    }

    /// 判断分片 ID 是否由本节点负责。
    pub fn is_local(&self, shard_id: u32) -> bool {
        self.registry
            .get_node_for_shard(shard_id)
            .map(|node_id| node_id == self.local_node_id)
            .unwrap_or(true) // 找不到映射时默认本地处理
    }

    /// 获取负责指定分片的节点 ID。
    pub fn route_shard(&self, shard_id: u32) -> Option<u64> {
        self.registry.get_node_for_shard(shard_id)
    }

    /// 获取负责指定分片的节点地址。
    pub fn route_shard_address(&self, shard_id: u32) -> Option<String> {
        let node_id = self.registry.get_node_for_shard(shard_id)?;
        self.registry.get_node(node_id).map(|n| n.address.clone())
    }

    /// 列出本节点拥有的所有分片 ID。
    pub fn local_shards(&self) -> Vec<u32> {
        self.registry
            .shard_map()
            .into_iter()
            .filter(|a| a.node_id == self.local_node_id && a.is_primary)
            .map(|a| a.shard_id)
            .collect()
    }

    /// 使用与 `UpdatePartitionKey::shard_id()` 相同的算法计算分片 ID。
    ///
    /// 对 `(app_id, user_id)` 执行 `wrapping_mul(31) % total_shards`。
    pub fn compute_shard_id(&self, app_id: i64, user_id: i64) -> u32 {
        let hash = (app_id as u64)
            .wrapping_mul(31)
            .wrapping_add(user_id as u64);
        (hash % self.total_shards as u64) as u32
    }

    /// 判断 `(app_id, user_id)` 是否由本节点处理。
    pub fn is_local_partition(&self, app_id: i64, user_id: i64) -> bool {
        let shard_id = self.compute_shard_id(app_id, user_id);
        self.is_local(shard_id)
    }

    /// 获取底层注册中心引用。
    pub fn registry(&self) -> &dyn ClusterRegistry {
        self.registry.as_ref()
    }

    /// 获取底层注册中心的 Arc 引用。
    pub fn registry_arc(&self) -> SharedClusterRegistry {
        Arc::clone(&self.registry)
    }
}

#[cfg(test)]
mod shard_router_tests {
    use super::*;
    use crate::cluster::InMemoryClusterRegistry;

    fn make_router(total_shards: u32) -> ShardRouter {
        let registry = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://localhost:8080".to_string(),
            total_shards,
        ));
        ShardRouter::new(registry, 0, total_shards)
    }

    #[test]
    fn single_shard_always_local() {
        let router = make_router(1);
        assert!(router.is_local(0));
        assert!(router.is_local_partition(1, 1));
        assert!(router.is_local_partition(100, 200));
    }

    #[test]
    fn multi_shard_all_local_in_single_node() {
        let router = make_router(16);
        // 单节点模式，所有分片都在本地
        for shard in 0..16 {
            assert!(router.is_local(shard));
        }
    }

    #[test]
    fn compute_shard_id_deterministic() {
        let router = make_router(8);
        let s1 = router.compute_shard_id(1, 100);
        let s2 = router.compute_shard_id(1, 100);
        assert_eq!(s1, s2);
        assert!(s1 < 8);
    }

    #[test]
    fn local_shards_returns_all_in_single_node() {
        let router = make_router(4);
        let mut shards = router.local_shards();
        shards.sort();
        assert_eq!(shards, vec![0, 1, 2, 3]);
    }

    #[test]
    fn route_shard_returns_local_node() {
        let router = make_router(4);
        for shard in 0..4 {
            assert_eq!(router.route_shard(shard), Some(0));
        }
    }

    #[test]
    fn route_shard_address_returns_local_address() {
        let router = make_router(2);
        let addr = router.route_shard_address(0);
        assert_eq!(addr.as_deref(), Some("http://localhost:8080"));
    }
}
