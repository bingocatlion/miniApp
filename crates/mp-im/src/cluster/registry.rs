//! 集群节点注册中心
//!
//! 定义 `ClusterRegistry` trait 以及内存实现 `InMemoryClusterRegistry`。
//! 每个节点启动时向注册中心注册自己，并通过定期心跳保持活跃状态。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use log::{debug, info, warn};

/// Uses the same monotonic clock as the heartbeat scheduler.
pub(super) fn monotonic_now() -> Instant {
    tokio::time::Instant::now().into_std()
}

// ---------------------------------------------------------------------------
// 核心类型
// ---------------------------------------------------------------------------

/// 节点运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeStatus {
    /// 正常服务。
    Alive,
    /// 心跳超时，疑似离线。
    Suspect,
    /// 确认离线，已触发故障转移。
    Dead,
    /// 节点正在加入集群（分片数据同步中）。
    Joining,
    /// 节点正在优雅退出。
    Leaving,
}

impl NodeStatus {
    /// Applies the configured deadlines to a missing heartbeat.
    pub(super) fn after_missing_heartbeat(
        self,
        elapsed: Duration,
        suspect_timeout: Duration,
        dead_timeout: Duration,
    ) -> Option<Self> {
        match self {
            Self::Dead | Self::Leaving => None,
            _ if elapsed >= dead_timeout => Some(Self::Dead),
            Self::Alive if elapsed >= suspect_timeout => Some(Self::Suspect),
            _ => None,
        }
    }

    /// 转为可序列化字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeStatus::Alive => "alive",
            NodeStatus::Suspect => "suspect",
            NodeStatus::Dead => "dead",
            NodeStatus::Joining => "joining",
            NodeStatus::Leaving => "leaving",
        }
    }

    /// 从字符串解析。
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "alive" => Some(NodeStatus::Alive),
            "suspect" => Some(NodeStatus::Suspect),
            "dead" => Some(NodeStatus::Dead),
            "joining" => Some(NodeStatus::Joining),
            "leaving" => Some(NodeStatus::Leaving),
            _ => None,
        }
    }
}

/// 分片分配信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardAssignment {
    /// 分片 ID。
    pub shard_id: u32,
    /// 拥有此分片的节点 ID。
    pub node_id: u64,
    /// 是否为主副本（true）还是只读副本（false）。
    pub is_primary: bool,
}

/// 集群节点信息。
#[derive(Debug, Clone)]
pub struct ClusterNodeInfo {
    /// 全局唯一节点标识（配置文件中的 `cluster_node_id`）。
    pub node_id: u64,
    /// 节点对外可达的地址（如 `http://10.0.0.1:8080`）。
    pub address: String,
    /// 当前状态。
    pub status: NodeStatus,
    /// 该节点拥有（主分片）的分片 ID 列表。
    pub owned_shards: Vec<u32>,
    /// 最近一次心跳的时间。
    pub last_heartbeat: Instant,
    /// 节点启动时间（单调时钟）。
    pub started_at: Instant,
    /// 额外元数据（版本号、区域、标签等）。
    pub metadata: HashMap<String, String>,
}

impl ClusterNodeInfo {
    /// 创建新的节点信息。
    pub fn new(node_id: u64, address: String) -> Self {
        let now = monotonic_now();
        Self {
            node_id,
            address,
            status: NodeStatus::Joining,
            owned_shards: Vec::new(),
            last_heartbeat: now,
            started_at: now,
            metadata: HashMap::new(),
        }
    }

    /// 节点是否可服务请求。
    pub fn is_available(&self) -> bool {
        matches!(self.status, NodeStatus::Alive)
    }

    /// 心跳距今是否已超时。
    pub fn is_heartbeat_expired(&self, timeout: Duration) -> bool {
        monotonic_now().saturating_duration_since(self.last_heartbeat) >= timeout
    }
}

// ---------------------------------------------------------------------------
// ClusterRegistry trait
// ---------------------------------------------------------------------------

/// 集群注册中心 trait。
///
/// 负责节点的注册、心跳更新、状态查询以及分片→节点路由。
/// 单机模式下使用 `InMemoryClusterRegistry`。
/// 集群模式下可实现基于 Redis/etcd 的分布式版本。
pub trait ClusterRegistry: Send + Sync + std::fmt::Debug {
    // ---- 节点生命周期 ----

    /// 注册新节点（或更新已有节点信息）。
    fn register_node(&self, info: ClusterNodeInfo);

    /// 移除节点。
    fn unregister_node(&self, node_id: u64);

    /// 更新节点心跳，返回 `true` 如果节点存在。
    fn heartbeat(&self, node_id: u64) -> bool;

    /// 设置节点状态。
    fn set_node_status(&self, node_id: u64, status: NodeStatus);

    // ---- 查询 ----

    /// 获取某节点的信息。
    fn get_node(&self, node_id: u64) -> Option<ClusterNodeInfo>;

    /// 列出所有已注册的节点。
    fn list_nodes(&self) -> Vec<ClusterNodeInfo>;

    /// Nodes that might still own an update connection, from a shared membership view.
    fn push_presence_members(&self) -> Option<HashSet<u64>> {
        None
    }

    /// 列出所有 Alive 状态的节点。
    fn list_alive_nodes(&self) -> Vec<ClusterNodeInfo> {
        self.list_nodes()
            .into_iter()
            .filter(|n| n.status == NodeStatus::Alive)
            .collect()
    }

    /// 返回当前集群中存活节点数量。
    fn alive_count(&self) -> usize {
        self.list_alive_nodes().len()
    }

    // ---- 分片映射 ----

    /// 查询某分片应由哪个节点处理（主副本）。
    fn get_node_for_shard(&self, shard_id: u32) -> Option<u64>;

    /// 批量设置分片→节点映射。
    fn assign_shards(&self, assignments: &[ShardAssignment]);

    /// 获取完整的分片映射表。
    fn shard_map(&self) -> Vec<ShardAssignment>;

    // ---- 故障检测 ----

    /// 检查所有节点心跳，将超时节点标记为 Suspect/Dead。
    /// 返回状态发生变化的节点列表。
    fn check_health(
        &self,
        heartbeat_timeout: Duration,
        dead_timeout: Duration,
    ) -> Vec<(u64, NodeStatus)>;
}

/// `ClusterRegistry` 的共享指针类型。
pub type SharedClusterRegistry = Arc<dyn ClusterRegistry>;

// ---------------------------------------------------------------------------
// InMemoryClusterRegistry
// ---------------------------------------------------------------------------

/// 基于 `DashMap` 的内存集群注册中心。
///
/// 适用于单机模式和开发/测试环境。
/// 所有数据存储在内存中，不持久化、不跨进程同步。
#[derive(Debug)]
pub struct InMemoryClusterRegistry {
    /// 节点 ID → 节点信息。
    nodes: DashMap<u64, ClusterNodeInfo>,
    /// 分片 ID → (主节点 ID, 是否主副本)。
    shard_map: DashMap<u32, u64>,
    /// 本节点 ID（方便快速判断是否为本机）。
    local_node_id: u64,
    /// 总分片数。
    total_shards: u32,
}

impl InMemoryClusterRegistry {
    /// 创建新的内存注册中心。
    ///
    /// # 参数
    /// - `local_node_id`: 本节点 ID
    /// - `local_address`: 本节点地址
    /// - `total_shards`: 集群总分片数
    pub fn new(local_node_id: u64, local_address: String, total_shards: u32) -> Self {
        let registry = Self {
            nodes: DashMap::new(),
            shard_map: DashMap::new(),
            local_node_id,
            total_shards,
        };

        // 自动注册本节点并分配所有分片（单机模式）
        let mut local = ClusterNodeInfo::new(local_node_id, local_address);
        local.status = NodeStatus::Alive;
        local.owned_shards = (0..total_shards).collect();
        registry.nodes.insert(local_node_id, local);

        for shard_id in 0..total_shards {
            registry.shard_map.insert(shard_id, local_node_id);
        }

        info!(
            "InMemoryClusterRegistry initialized: node_id={}, total_shards={}",
            local_node_id, total_shards
        );

        registry
    }

    /// 获取本节点 ID。
    pub fn local_node_id(&self) -> u64 {
        self.local_node_id
    }

    /// 获取总分片数。
    pub fn total_shards(&self) -> u32 {
        self.total_shards
    }

    /// 判断某分片是否由本节点负责。
    pub fn is_local_shard(&self, shard_id: u32) -> bool {
        self.shard_map
            .get(&shard_id)
            .map(|v| *v == self.local_node_id)
            .unwrap_or(false)
    }
}

impl ClusterRegistry for InMemoryClusterRegistry {
    fn register_node(&self, info: ClusterNodeInfo) {
        let node_id = info.node_id;
        debug!("Registering node {} (address={})", node_id, info.address);
        self.nodes.insert(node_id, info);
    }

    fn unregister_node(&self, node_id: u64) {
        info!("Unregistering node {}", node_id);
        self.nodes.remove(&node_id);
        // 清理该节点拥有的分片映射
        self.shard_map.retain(|_, owner| *owner != node_id);
    }

    fn heartbeat(&self, node_id: u64) -> bool {
        if let Some(mut entry) = self.nodes.get_mut(&node_id) {
            entry.last_heartbeat = monotonic_now();
            if entry.status == NodeStatus::Suspect {
                info!("Node {} recovered from suspect to alive", node_id);
                entry.status = NodeStatus::Alive;
            }
            debug!("Heartbeat received from node {}", node_id);
            true
        } else {
            warn!("Heartbeat from unknown node {}", node_id);
            false
        }
    }

    fn set_node_status(&self, node_id: u64, status: NodeStatus) {
        if let Some(mut entry) = self.nodes.get_mut(&node_id) {
            let old = entry.status;
            entry.status = status;
            if old != status {
                info!(
                    "Node {} status changed: {} -> {}",
                    node_id,
                    old.as_str(),
                    status.as_str()
                );
            }
        }
    }

    fn get_node(&self, node_id: u64) -> Option<ClusterNodeInfo> {
        self.nodes.get(&node_id).map(|v| v.clone())
    }

    fn list_nodes(&self) -> Vec<ClusterNodeInfo> {
        self.nodes
            .iter()
            .map(|entry| entry.value().clone())
            .collect()
    }

    fn get_node_for_shard(&self, shard_id: u32) -> Option<u64> {
        self.shard_map.get(&shard_id).map(|v| *v)
    }

    fn assign_shards(&self, assignments: &[ShardAssignment]) {
        for assignment in assignments {
            if assignment.is_primary {
                // 从旧 owner 的 owned_shards 中移除此分片
                if let Some(old_owner) = self.shard_map.get(&assignment.shard_id) {
                    let old_node_id = *old_owner;
                    if old_node_id != assignment.node_id {
                        if let Some(mut old_node) = self.nodes.get_mut(&old_node_id) {
                            old_node.owned_shards.retain(|s| *s != assignment.shard_id);
                        }
                    }
                }
                self.shard_map
                    .insert(assignment.shard_id, assignment.node_id);
            }
            // 更新新节点的 owned_shards
            if let Some(mut node) = self.nodes.get_mut(&assignment.node_id) {
                if assignment.is_primary && !node.owned_shards.contains(&assignment.shard_id) {
                    node.owned_shards.push(assignment.shard_id);
                }
            }
        }
        debug!("Shard assignments updated: {} entries", assignments.len());
    }

    fn shard_map(&self) -> Vec<ShardAssignment> {
        self.shard_map
            .iter()
            .map(|entry| ShardAssignment {
                shard_id: *entry.key(),
                node_id: *entry.value(),
                is_primary: true,
            })
            .collect()
    }

    fn check_health(
        &self,
        heartbeat_timeout: Duration,
        dead_timeout: Duration,
    ) -> Vec<(u64, NodeStatus)> {
        let now = monotonic_now();
        let mut changes = Vec::new();

        for mut entry in self.nodes.iter_mut() {
            let node = entry.value_mut();
            let elapsed = now.saturating_duration_since(node.last_heartbeat);
            if let Some(status) =
                node.status
                    .after_missing_heartbeat(elapsed, heartbeat_timeout, dead_timeout)
            {
                warn!(
                    "Node {} changed from {} to {} after {:?} without a heartbeat",
                    node.node_id,
                    node.status.as_str(),
                    status.as_str(),
                    elapsed
                );
                node.status = status;
                changes.push((node.node_id, status));
            }
        }

        changes
    }
}
