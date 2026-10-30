//! 分片在线扩容协调器
//!
//! 在不停服的情况下增加集群分片数量，并执行分片重分配。
//! 扩容流程：
//! 1. 注册新分片到注册中心（状态为 Joining）
//! 2. 计算新旧分片映射差异，确定需要迁移的分片
//! 3. 按 least-loaded 策略分配新增分片到存活节点
//! 4. 调用方可根据 `ExpansionPlan` 触发数据迁移
//! 5. 数据迁移完成后确认扩容完成，切换到新分片总数

use log::{debug, info, warn};
use std::collections::HashMap;

use super::registry::{ClusterNodeInfo, ClusterRegistry, NodeStatus, ShardAssignment};

/// 分片扩容计划。
#[derive(Debug, Clone)]
pub struct ExpansionPlan {
    /// 扩容前分片总数。
    pub old_total_shards: u32,
    /// 扩容后分片总数。
    pub new_total_shards: u32,
    /// 新增分片的分配方案：(shard_id, 分配到的 node_id)。
    pub new_shard_assignments: Vec<(u32, u64)>,
    /// 需要从旧分片迁移数据的映射：old_shard_id → new_shard_id。
    ///
    /// 扩容后某些 partition key 的 `shard_id(new_total)` 变化，
    /// 需要将数据从旧分片搬到新分片。
    pub data_migration_map: HashMap<u32, Vec<u32>>,
}

/// 分片扩容协调器。
#[derive(Debug)]
pub struct ShardExpansionCoordinator<'a> {
    registry: &'a dyn ClusterRegistry,
}

impl<'a> ShardExpansionCoordinator<'a> {
    pub fn new(registry: &'a dyn ClusterRegistry) -> Self {
        Self { registry }
    }

    /// 生成扩容计划。
    ///
    /// # 参数
    /// - `old_total`: 当前分片数
    /// - `new_total`: 目标分片数（必须 > old_total）
    ///
    /// # 返回
    /// - `None`: 如果 `new_total <= old_total` 或无存活节点。
    /// - `Some(ExpansionPlan)`: 扩容计划。
    pub fn plan_expansion(&self, old_total: u32, new_total: u32) -> Option<ExpansionPlan> {
        if new_total <= old_total {
            warn!(
                "expansion requires new_total > old_total: old={}, new={}",
                old_total, new_total
            );
            return None;
        }

        let alive_nodes = self.registry.list_alive_nodes();
        if alive_nodes.is_empty() {
            warn!("no alive nodes available for expansion");
            return None;
        }

        // 计算新增分片的分配（least-loaded 策略）
        let new_shard_assignments = self.assign_new_shards(old_total, new_total, &alive_nodes);

        // 计算数据迁移映射
        let data_migration_map = Self::compute_migration_map(old_total, new_total);

        info!(
            "expansion plan generated: old={}, new={}, new_shards={}, migrations={}",
            old_total,
            new_total,
            new_shard_assignments.len(),
            data_migration_map.len()
        );

        Some(ExpansionPlan {
            old_total_shards: old_total,
            new_total_shards: new_total,
            new_shard_assignments,
            data_migration_map,
        })
    }

    /// 执行扩容计划：将新分片分配到注册中心。
    ///
    /// 调用后新分片立即生效（分片路由会查找注册中心的映射）。
    /// 注意：数据迁移需要由调用方单独完成。
    pub fn apply_expansion(&self, plan: &ExpansionPlan) {
        let assignments: Vec<ShardAssignment> = plan
            .new_shard_assignments
            .iter()
            .map(|&(shard_id, node_id)| ShardAssignment {
                shard_id,
                node_id,
                is_primary: true,
            })
            .collect();

        self.registry.assign_shards(&assignments);

        info!(
            "expansion applied to registry: new_total={}, assigned={}",
            plan.new_total_shards,
            assignments.len()
        );
    }

    /// 按 least-loaded 策略分配新增分片。
    fn assign_new_shards(
        &self,
        old_total: u32,
        new_total: u32,
        alive_nodes: &[ClusterNodeInfo],
    ) -> Vec<(u32, u64)> {
        // 统计各节点当前负载
        let mut load_map: HashMap<u64, usize> = alive_nodes
            .iter()
            .map(|n| (n.node_id, n.owned_shards.len()))
            .collect();

        let mut assignments = Vec::with_capacity((new_total - old_total) as usize);

        for shard_id in old_total..new_total {
            // 找到负载最轻的节点
            let (&lightest_node, load) = load_map
                .iter_mut()
                .min_by_key(|(_, load)| **load)
                .expect("alive_nodes is not empty");

            assignments.push((shard_id, lightest_node));
            *load += 1;

            debug!(
                "new shard assigned to node: shard_id={}, node_id={}",
                shard_id, lightest_node
            );
        }

        assignments
    }

    /// 计算扩容后的数据迁移映射。
    ///
    /// 当分片总数从 `old_total` 变为 `new_total` 时，部分 partition key 的
    /// `hash % total` 结果会变化。此方法返回 old_shard → [new_shards] 映射，
    /// 表示哪些旧分片中的数据可能需要迁移到这些新分片。
    ///
    /// 只有新增分片（`>= old_total`）才会是迁移目标。
    fn compute_migration_map(old_total: u32, new_total: u32) -> HashMap<u32, Vec<u32>> {
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();

        // 对每个新分片，确定哪些旧分片可能产出数据
        for new_shard in old_total..new_total {
            // new_shard 的 partition 来自：hash % new_total == new_shard
            // 等价于 hash = new_shard + k * new_total (k >= 0)
            // 原来 hash 属于旧分片 hash % old_total
            //
            // 遍历合理范围内的 hash 值来找所有关联的旧分片
            let mut sources = Vec::new();
            // 检查哪些旧分片会有数据需要移到新分片
            for old_shard in 0..old_total {
                // 如果存在某个 hash 使得 hash % old_total == old_shard
                // 且 hash % new_total == new_shard，则 old_shard 是 new_shard 的数据源
                //
                // 只需在 [0, lcm(old_total, new_total)) 内搜索
                let lcm = lcm_u32(old_total, new_total);
                let mut found = false;
                // 检查 old_shard, old_shard + old_total, ..., < lcm
                let mut hash = old_shard;
                while hash < lcm {
                    if hash % new_total == new_shard {
                        found = true;
                        break;
                    }
                    hash += old_total;
                }
                if found && !sources.contains(&old_shard) {
                    sources.push(old_shard);
                }
            }

            if !sources.is_empty() {
                map.insert(new_shard, sources);
            }
        }

        map
    }
}

/// 计算两个 u32 的最小公倍数。
fn lcm_u32(a: u32, b: u32) -> u32 {
    if a == 0 || b == 0 {
        return 0;
    }
    a / gcd_u32(a, b) * b
}

/// 计算两个 u32 的最大公约数。
fn gcd_u32(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::InMemoryClusterRegistry;
    use std::sync::Arc;

    fn setup_registry(total_shards: u32, node_count: u32) -> Arc<InMemoryClusterRegistry> {
        let registry = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://node0:8080".to_string(),
            total_shards,
        ));
        for i in 1..node_count {
            let mut info = ClusterNodeInfo::new(i as u64, format!("http://node{i}:8080"));
            info.status = NodeStatus::Alive;
            registry.register_node(info);
        }
        registry
    }

    #[test]
    fn plan_expansion_rejects_shrink() {
        let registry = setup_registry(4, 2);
        let coord = ShardExpansionCoordinator::new(registry.as_ref());
        assert!(coord.plan_expansion(4, 4).is_none());
        assert!(coord.plan_expansion(4, 2).is_none());
    }

    #[test]
    fn plan_expansion_generates_new_shard_assignments() {
        let registry = setup_registry(4, 2);
        let coord = ShardExpansionCoordinator::new(registry.as_ref());
        let plan = coord.plan_expansion(4, 8).unwrap();

        assert_eq!(plan.old_total_shards, 4);
        assert_eq!(plan.new_total_shards, 8);
        assert_eq!(plan.new_shard_assignments.len(), 4);

        // 所有新分片 ID 都在 [4, 8) 范围内
        for (shard_id, _) in &plan.new_shard_assignments {
            assert!(*shard_id >= 4 && *shard_id < 8);
        }
    }

    #[test]
    fn plan_expansion_least_loaded_distributes_evenly() {
        let registry = setup_registry(2, 2);
        let coord = ShardExpansionCoordinator::new(registry.as_ref());

        // 节点 0 有 2 个分片 (0, 1)，节点 1 有 0 个
        // 新增 4 个分片应优先分给节点 1
        let plan = coord.plan_expansion(2, 6).unwrap();

        let mut node0_count = 0u32;
        let mut node1_count = 0u32;
        for (_, node_id) in &plan.new_shard_assignments {
            if *node_id == 0 {
                node0_count += 1;
            } else {
                node1_count += 1;
            }
        }
        // 节点 1 应该至少得到 2 个新分片（追平到 2:2 后各分 1 个）
        assert!(node1_count >= 2, "node1 got {node1_count}, expected >= 2");
    }

    #[test]
    fn apply_expansion_updates_registry() {
        let registry = setup_registry(4, 2);
        let coord = ShardExpansionCoordinator::new(registry.as_ref());
        let plan = coord.plan_expansion(4, 6).unwrap();

        coord.apply_expansion(&plan);

        // 新分片应在 shard_map 中有映射
        assert!(registry.get_node_for_shard(4).is_some());
        assert!(registry.get_node_for_shard(5).is_some());
    }

    #[test]
    fn compute_migration_map_identifies_sources() {
        // 4 → 8 扩容
        let map = ShardExpansionCoordinator::compute_migration_map(4, 8);

        // 新分片 4 的数据来源：hash % 8 == 4 的 hash，在旧方案中 hash % 4 == 0
        // 所以新分片 4 从旧分片 0 迁移
        assert!(map.contains_key(&4));
        assert!(map[&4].contains(&0));
    }

    #[test]
    fn compute_migration_map_doubling_is_clean() {
        // 倍增扩容 (2 → 4): 每个新分片恰好有一个源
        let map = ShardExpansionCoordinator::compute_migration_map(2, 4);
        assert_eq!(map.len(), 2);
        assert!(map.contains_key(&2));
        assert!(map.contains_key(&3));
    }

    #[test]
    fn gcd_and_lcm_correctness() {
        assert_eq!(super::gcd_u32(12, 8), 4);
        assert_eq!(super::lcm_u32(4, 6), 12);
        assert_eq!(super::lcm_u32(3, 5), 15);
        assert_eq!(super::lcm_u32(0, 5), 0);
    }

    #[test]
    fn plan_expansion_no_alive_nodes_returns_none() {
        let registry = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://node0:8080".to_string(),
            4,
        ));
        // 将唯一节点设为 Dead
        registry.set_node_status(0, NodeStatus::Dead);

        let coord = ShardExpansionCoordinator::new(registry.as_ref());
        assert!(coord.plan_expansion(4, 8).is_none());
    }
}
