//! 集群故障转移协调器
//!
//! 当心跳任务检测到节点 Dead 后，由故障转移协调器执行：
//! 1. 将 Dead 节点拥有的分片重新分配给存活节点
//! 2. 更新分片映射表
//! 3. 通知相关组件（consumer、push 等）重新加载分片

use std::sync::Arc;

use log::{error, info, warn};

use super::registry::{
    ClusterNodeInfo, ClusterRegistry, NodeStatus, ShardAssignment, SharedClusterRegistry,
};

/// 故障转移策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverStrategy {
    /// 均匀分配：将故障节点的分片平均分配到所有存活节点。
    RoundRobin,
    /// 最少负载：优先分配到拥有最少分片的节点。
    LeastLoaded,
}

impl Default for FailoverStrategy {
    fn default() -> Self {
        Self::LeastLoaded
    }
}

/// 故障转移事件（通知上层系统）。
#[derive(Debug, Clone)]
pub struct FailoverEvent {
    /// 故障节点 ID。
    pub failed_node_id: u64,
    /// 被重新分配的分片列表 `(shard_id, new_owner)`。
    pub reassigned: Vec<(u32, u64)>,
}

/// 故障转移协调器。
#[derive(Debug, Clone)]
pub struct FailoverCoordinator {
    registry: SharedClusterRegistry,
    strategy: FailoverStrategy,
    local_node_id: u64,
}

impl FailoverCoordinator {
    /// 创建故障转移协调器。
    pub fn new(
        registry: SharedClusterRegistry,
        strategy: FailoverStrategy,
        local_node_id: u64,
    ) -> Self {
        Self {
            registry,
            strategy,
            local_node_id,
        }
    }

    /// 处理节点故障：将故障节点的分片重新分配。
    ///
    /// 返回 `FailoverEvent`，描述哪些分片被重分配到了哪些节点。
    /// 如果没有存活节点可用于接管，返回 `None`。
    pub fn handle_node_failure(&self, failed_node_id: u64) -> Option<FailoverEvent> {
        // 获取故障节点信息
        let failed_node = match self.registry.get_node(failed_node_id) {
            Some(n) => n,
            None => {
                warn!("Failover: node {} not found in registry", failed_node_id);
                return None;
            }
        };

        let orphaned_shards = failed_node.owned_shards.clone();
        if orphaned_shards.is_empty() {
            info!(
                "Failover: node {} has no owned shards, nothing to reassign",
                failed_node_id
            );
            return Some(FailoverEvent {
                failed_node_id,
                reassigned: Vec::new(),
            });
        }

        // 获取可用的存活节点（排除故障节点本身）
        let alive_nodes: Vec<ClusterNodeInfo> = self
            .registry
            .list_alive_nodes()
            .into_iter()
            .filter(|n| n.node_id != failed_node_id)
            .collect();

        if alive_nodes.is_empty() {
            error!(
                "Failover: no alive nodes available to take over {} shards from node {}",
                orphaned_shards.len(),
                failed_node_id
            );
            return None;
        }

        // 根据策略分配
        let assignments = match self.strategy {
            FailoverStrategy::RoundRobin => self.assign_round_robin(&orphaned_shards, &alive_nodes),
            FailoverStrategy::LeastLoaded => {
                self.assign_least_loaded(&orphaned_shards, &alive_nodes)
            }
        };

        // 提交分配到注册中心
        let shard_assignments: Vec<ShardAssignment> = assignments
            .iter()
            .map(|&(shard_id, node_id)| ShardAssignment {
                shard_id,
                node_id,
                is_primary: true,
            })
            .collect();

        self.registry.assign_shards(&shard_assignments);

        // 标记故障节点为 Dead
        self.registry
            .set_node_status(failed_node_id, NodeStatus::Dead);

        info!(
            "Failover complete: node {} -> {} shards reassigned to {} nodes",
            failed_node_id,
            assignments.len(),
            alive_nodes.len()
        );

        for &(shard_id, new_owner) in &assignments {
            info!("  shard {} -> node {}", shard_id, new_owner);
        }

        Some(FailoverEvent {
            failed_node_id,
            reassigned: assignments,
        })
    }

    /// 优雅下线：将即将离开的节点的分片迁移出去。
    pub fn handle_graceful_leave(&self, leaving_node_id: u64) -> Option<FailoverEvent> {
        self.registry
            .set_node_status(leaving_node_id, NodeStatus::Leaving);
        self.handle_node_failure(leaving_node_id)
    }

    // ---- 内部分配策略 ----

    fn assign_round_robin(
        &self,
        shards: &[u32],
        alive_nodes: &[ClusterNodeInfo],
    ) -> Vec<(u32, u64)> {
        shards
            .iter()
            .enumerate()
            .map(|(i, &shard_id)| {
                let target = &alive_nodes[i % alive_nodes.len()];
                (shard_id, target.node_id)
            })
            .collect()
    }

    fn assign_least_loaded(
        &self,
        shards: &[u32],
        alive_nodes: &[ClusterNodeInfo],
    ) -> Vec<(u32, u64)> {
        // 统计每个节点当前拥有的分片数
        let mut load: Vec<(u64, usize)> = alive_nodes
            .iter()
            .map(|n| (n.node_id, n.owned_shards.len()))
            .collect();

        let mut result = Vec::with_capacity(shards.len());

        for &shard_id in shards {
            // 找到负载最小的节点
            load.sort_by_key(|&(_, count)| count);
            let target = load[0].0;
            load[0].1 += 1;
            result.push((shard_id, target));
        }

        result
    }
}
