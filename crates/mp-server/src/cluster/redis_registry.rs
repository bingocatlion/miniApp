#![allow(dead_code)]

//! Redis 集群注册中心实现（G-10）
//!
//! 通过 Redis Hash 存储节点信息与分片映射，实现多节点共享视图。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use log::{debug, info, warn};
use redis::Commands;
use serde::{Deserialize, Serialize};

use super::registry::{ClusterNodeInfo, ClusterRegistry, NodeStatus, ShardAssignment};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RedisNodeRecord {
    node_id: u64,
    address: String,
    status: String,
    owned_shards: Vec<u32>,
    last_heartbeat_ms: i64,
    started_at_ms: i64,
    metadata: HashMap<String, String>,
}

impl RedisNodeRecord {
    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn from_node(info: ClusterNodeInfo) -> Self {
        let now_ms = Self::now_ms();
        let elapsed_hb = info.last_heartbeat.elapsed().as_millis() as i64;
        let elapsed_started = info.started_at.elapsed().as_millis() as i64;

        Self {
            node_id: info.node_id,
            address: info.address,
            status: info.status.as_str().to_string(),
            owned_shards: info.owned_shards,
            last_heartbeat_ms: now_ms.saturating_sub(elapsed_hb),
            started_at_ms: now_ms.saturating_sub(elapsed_started),
            metadata: info.metadata,
        }
    }

    fn to_node(&self) -> ClusterNodeInfo {
        let now_ms = Self::now_ms();
        let hb_elapsed_ms = now_ms.saturating_sub(self.last_heartbeat_ms).max(0) as u64;
        let started_elapsed_ms = now_ms.saturating_sub(self.started_at_ms).max(0) as u64;

        ClusterNodeInfo {
            node_id: self.node_id,
            address: self.address.clone(),
            status: NodeStatus::from_str_name(&self.status).unwrap_or(NodeStatus::Suspect),
            owned_shards: self.owned_shards.clone(),
            last_heartbeat: Instant::now()
                .checked_sub(Duration::from_millis(hb_elapsed_ms))
                .unwrap_or_else(Instant::now),
            started_at: Instant::now()
                .checked_sub(Duration::from_millis(started_elapsed_ms))
                .unwrap_or_else(Instant::now),
            metadata: self.metadata.clone(),
        }
    }
}

pub struct RedisClusterRegistry {
    conn: Mutex<redis::Connection>,
    local_node_id: u64,
    total_shards: u32,
    nodes_key: String,
    shards_key: String,
}

impl std::fmt::Debug for RedisClusterRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisClusterRegistry")
            .field("local_node_id", &self.local_node_id)
            .field("total_shards", &self.total_shards)
            .field("nodes_key", &self.nodes_key)
            .field("shards_key", &self.shards_key)
            .finish()
    }
}

impl RedisClusterRegistry {
    pub fn new(
        redis_url: &str,
        redis_prefix: &str,
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
    ) -> Result<Self, String> {
        let client = redis::Client::open(redis_url).map_err(|e| e.to_string())?;
        let conn = client.get_connection().map_err(|e| e.to_string())?;

        let registry = Self {
            conn: Mutex::new(conn),
            local_node_id,
            total_shards,
            nodes_key: format!("{}:nodes", redis_prefix),
            shards_key: format!("{}:shards", redis_prefix),
        };

        let mut local = ClusterNodeInfo::new(local_node_id, local_address);
        local.status = NodeStatus::Alive;
        registry.register_node(local);

        // 如果分片映射为空，初始化为本节点全量拥有（冷启动可用）。
        if registry.shard_map().is_empty() {
            let assignments: Vec<ShardAssignment> = (0..total_shards)
                .map(|shard_id| ShardAssignment {
                    shard_id,
                    node_id: local_node_id,
                    is_primary: true,
                })
                .collect();
            registry.assign_shards(&assignments);
        }

        info!(
            "RedisClusterRegistry initialized: node_id={}, total_shards={}, prefix={}",
            local_node_id, total_shards, redis_prefix
        );

        Ok(registry)
    }

    pub fn from_env(
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
    ) -> Result<Self, String> {
        let redis_url = std::env::var("REDIS_URL")
            .or_else(|_| std::env::var("CLUSTER_REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());
        let prefix =
            std::env::var("CLUSTER_REDIS_PREFIX").unwrap_or_else(|_| "uakweb:cluster".to_string());
        Self::new(
            &redis_url,
            &prefix,
            local_node_id,
            local_address,
            total_shards,
        )
    }

    fn save_node(&self, node: &ClusterNodeInfo) {
        let field = node.node_id.to_string();
        let record = RedisNodeRecord::from_node(node.clone());
        if let Ok(payload) = serde_json::to_string(&record) {
            if let Ok(mut conn) = self.conn.lock() {
                let result: redis::RedisResult<usize> = conn.hset(&self.nodes_key, field, payload);
                if let Err(e) = result {
                    warn!("RedisClusterRegistry save_node failed: {}", e);
                }
            }
        }
    }

    fn load_node(&self, node_id: u64) -> Option<ClusterNodeInfo> {
        let field = node_id.to_string();
        let mut conn = self.conn.lock().ok()?;
        let payload: Option<String> = conn.hget(&self.nodes_key, field).ok()?;
        let payload = payload?;
        serde_json::from_str::<RedisNodeRecord>(&payload)
            .ok()
            .map(|rec| rec.to_node())
    }

    fn load_all_nodes(&self) -> Vec<ClusterNodeInfo> {
        let mut conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        let entries: HashMap<String, String> = match conn.hgetall(&self.nodes_key) {
            Ok(v) => v,
            Err(e) => {
                warn!("RedisClusterRegistry load_all_nodes failed: {}", e);
                return Vec::new();
            }
        };

        entries
            .values()
            .filter_map(|payload| serde_json::from_str::<RedisNodeRecord>(payload).ok())
            .map(|rec| rec.to_node())
            .collect()
    }

    fn replace_all_nodes(&self, nodes: &[ClusterNodeInfo]) {
        if let Ok(mut conn) = self.conn.lock() {
            let _: redis::RedisResult<usize> = conn.del(&self.nodes_key);
            for node in nodes {
                let field = node.node_id.to_string();
                if let Ok(payload) =
                    serde_json::to_string(&RedisNodeRecord::from_node(node.clone()))
                {
                    let _: redis::RedisResult<usize> = conn.hset(&self.nodes_key, field, payload);
                }
            }
        }
    }

    fn sync_owned_shards_from_map(&self) {
        let shard_map = self.shard_map();
        let mut nodes = self.load_all_nodes();

        let mut owned: HashMap<u64, Vec<u32>> = HashMap::new();
        for assignment in shard_map {
            if assignment.is_primary {
                owned
                    .entry(assignment.node_id)
                    .or_default()
                    .push(assignment.shard_id);
            }
        }

        for node in &mut nodes {
            node.owned_shards = owned.remove(&node.node_id).unwrap_or_default();
        }

        self.replace_all_nodes(&nodes);
    }

    pub fn local_node_id(&self) -> u64 {
        self.local_node_id
    }

    pub fn total_shards(&self) -> u32 {
        self.total_shards
    }
}

impl ClusterRegistry for RedisClusterRegistry {
    fn register_node(&self, mut info: ClusterNodeInfo) {
        info.last_heartbeat = Instant::now();
        if matches!(info.status, NodeStatus::Joining) {
            info.status = NodeStatus::Alive;
        }
        self.save_node(&info);
        debug!("RedisClusterRegistry register_node: {}", info.node_id);
    }

    fn unregister_node(&self, node_id: u64) {
        if let Ok(mut conn) = self.conn.lock() {
            let _: redis::RedisResult<usize> = conn.hdel(&self.nodes_key, node_id.to_string());

            let shard_map: HashMap<String, String> =
                conn.hgetall(&self.shards_key).unwrap_or_default();
            let owned_fields: Vec<String> = shard_map
                .iter()
                .filter_map(|(shard, owner)| {
                    if owner.parse::<u64>().ok() == Some(node_id) {
                        Some(shard.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for shard in owned_fields {
                let _: redis::RedisResult<usize> = conn.hdel(&self.shards_key, shard);
            }
        }

        info!("RedisClusterRegistry unregister_node: {}", node_id);
    }

    fn heartbeat(&self, node_id: u64) -> bool {
        let mut node = match self.load_node(node_id) {
            Some(n) => n,
            None => return false,
        };

        let old = node.status;
        node.last_heartbeat = Instant::now();
        if matches!(old, NodeStatus::Suspect | NodeStatus::Dead) {
            node.status = NodeStatus::Alive;
        }
        self.save_node(&node);
        true
    }

    fn set_node_status(&self, node_id: u64, status: NodeStatus) {
        if let Some(mut node) = self.load_node(node_id) {
            if node.status != status {
                node.status = status;
                self.save_node(&node);
            }
        }
    }

    fn get_node(&self, node_id: u64) -> Option<ClusterNodeInfo> {
        self.load_node(node_id)
    }

    fn list_nodes(&self) -> Vec<ClusterNodeInfo> {
        self.load_all_nodes()
    }

    fn get_node_for_shard(&self, shard_id: u32) -> Option<u64> {
        let mut conn = self.conn.lock().ok()?;
        let owner: Option<String> = conn.hget(&self.shards_key, shard_id.to_string()).ok()?;
        owner.and_then(|s| s.parse::<u64>().ok())
    }

    fn assign_shards(&self, assignments: &[ShardAssignment]) {
        if let Ok(mut conn) = self.conn.lock() {
            for assignment in assignments {
                if assignment.is_primary {
                    let _: redis::RedisResult<usize> = conn.hset(
                        &self.shards_key,
                        assignment.shard_id.to_string(),
                        assignment.node_id.to_string(),
                    );
                }
            }
        }

        self.sync_owned_shards_from_map();
        debug!("RedisClusterRegistry assign_shards: {}", assignments.len());
    }

    fn shard_map(&self) -> Vec<ShardAssignment> {
        let mut conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        let map: HashMap<String, String> = conn.hgetall(&self.shards_key).unwrap_or_default();
        map.into_iter()
            .filter_map(|(shard, owner)| {
                let shard_id = shard.parse::<u32>().ok()?;
                let node_id = owner.parse::<u64>().ok()?;
                Some(ShardAssignment {
                    shard_id,
                    node_id,
                    is_primary: true,
                })
            })
            .collect()
    }

    fn check_health(
        &self,
        heartbeat_timeout: Duration,
        dead_timeout: Duration,
    ) -> Vec<(u64, NodeStatus)> {
        let mut changes = Vec::new();
        let mut nodes = self.load_all_nodes();

        for node in &mut nodes {
            if matches!(node.status, NodeStatus::Dead | NodeStatus::Leaving) {
                continue;
            }

            let elapsed = node.last_heartbeat.elapsed();
            if elapsed > dead_timeout && node.status != NodeStatus::Dead {
                node.status = NodeStatus::Dead;
                changes.push((node.node_id, NodeStatus::Dead));
            } else if elapsed > heartbeat_timeout && node.status == NodeStatus::Alive {
                node.status = NodeStatus::Suspect;
                changes.push((node.node_id, NodeStatus::Suspect));
            }
        }

        if !changes.is_empty() {
            self.replace_all_nodes(&nodes);
        }

        changes
    }
}
