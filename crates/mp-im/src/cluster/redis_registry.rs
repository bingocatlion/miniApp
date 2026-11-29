//! Redis 集群注册中心实现（G-10）
//!
//! 通过 Redis Hash 存储节点信息与分片映射，实现多节点共享视图。

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use log::{debug, info, warn};
use mp_infra::cache::{CacheKeyspace, CachePolicyError};
use mp_infra::redis_state::{RedisStateClient, RedisStateConnection};
use serde::{Deserialize, Serialize};

use super::registry::{
    monotonic_now, ClusterNodeInfo, ClusterRegistry, NodeStatus, ShardAssignment,
};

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
        let now = monotonic_now();
        let elapsed_hb = now
            .saturating_duration_since(info.last_heartbeat)
            .as_millis() as i64;
        let elapsed_started = now.saturating_duration_since(info.started_at).as_millis() as i64;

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

    fn to_node(&self, owned_shards: Vec<u32>) -> ClusterNodeInfo {
        let now_ms = Self::now_ms();
        let now = monotonic_now();
        let hb_elapsed_ms = now_ms.saturating_sub(self.last_heartbeat_ms).max(0) as u64;
        let started_elapsed_ms = now_ms.saturating_sub(self.started_at_ms).max(0) as u64;

        ClusterNodeInfo {
            node_id: self.node_id,
            address: self.address.clone(),
            status: self.status(),
            owned_shards,
            last_heartbeat: now
                .checked_sub(Duration::from_millis(hb_elapsed_ms))
                .unwrap_or(now),
            started_at: now
                .checked_sub(Duration::from_millis(started_elapsed_ms))
                .unwrap_or(now),
            metadata: self.metadata.clone(),
        }
    }

    /// Decodes the status, treating an unknown persisted value as suspect.
    fn status(&self) -> NodeStatus {
        NodeStatus::from_str_name(&self.status).unwrap_or(NodeStatus::Suspect)
    }
}

pub struct RedisClusterRegistry {
    conn: Mutex<RedisStateConnection>,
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
        let client = RedisStateClient::open(redis_url).map_err(|e| e.to_string())?;
        let conn = client.connect().map_err(|e| e.to_string())?;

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

    /// Opens the deployment's IM cluster namespace or an explicit physical prefix.
    pub fn from_env(
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
    ) -> Result<Self, String> {
        Self::from_env_with_keyspace(
            local_node_id,
            local_address,
            total_shards,
            CacheKeyspace::from_env,
        )
    }

    /// Opens the registry using the host's shared keyspace unless a physical override is set.
    pub(super) fn from_env_with_keyspace(
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
        cache_keyspace: impl FnOnce() -> Result<CacheKeyspace, CachePolicyError>,
    ) -> Result<Self, String> {
        let redis_url = std::env::var("REDIS_URL")
            .or_else(|_| std::env::var("CLUSTER_REDIS_URL"))
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());
        let prefix = match std::env::var("CLUSTER_REDIS_PREFIX") {
            Ok(prefix) => prefix,
            Err(_) => cache_keyspace()
                .and_then(|keyspace| keyspace.key("mp:im:cluster"))
                .map_err(|error| error.to_string())?
                .as_str()
                .to_owned(),
        };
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
                let result = conn.hash_set(&self.nodes_key, &field, &payload);
                if let Err(e) = result {
                    warn!("RedisClusterRegistry save_node failed: {}", e);
                }
            }
        }
    }

    /// Read one node together with the exact Redis value used to fence updates.
    fn load_node_record(&self, node_id: u64) -> Option<(String, RedisNodeRecord)> {
        let field = node_id.to_string();
        let mut conn = self.conn.lock().ok()?;
        let payload: Option<String> = conn.hash_get(&self.nodes_key, &field).ok()?;
        let payload = payload?;
        let record = serde_json::from_str(&payload).ok()?;
        Some((payload, record))
    }

    /// Read the shared node records and their stored values.
    fn load_node_records(&self) -> Vec<(String, RedisNodeRecord)> {
        let mut conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        let entries: HashMap<String, String> = match conn.hash_entries(&self.nodes_key) {
            Ok(v) => v,
            Err(e) => {
                warn!("RedisClusterRegistry load_all_nodes failed: {}", e);
                return Vec::new();
            }
        };

        entries
            .into_values()
            .filter_map(|payload| {
                let record = serde_json::from_str(&payload).ok()?;
                Some((payload, record))
            })
            .collect()
    }

    /// Write the node if another instance has neither changed nor removed it.
    fn replace_node_if_current(&self, expected: &str, record: &RedisNodeRecord) -> bool {
        let Ok(payload) = serde_json::to_string(record) else {
            return false;
        };
        let Ok(mut conn) = self.conn.lock() else {
            return false;
        };
        match conn.hash_replace_if_current(
            &self.nodes_key,
            &record.node_id.to_string(),
            expected,
            &payload,
        ) {
            Ok(updated) => updated,
            Err(error) => {
                warn!("RedisClusterRegistry node update failed: {}", error);
                false
            }
        }
    }

    /// Retry a short node update against fresh state when another writer wins.
    fn update_existing_node(
        &self,
        node_id: u64,
        update: impl Fn(&mut RedisNodeRecord) -> bool,
    ) -> bool {
        for _ in 0..3 {
            let Some((expected, mut record)) = self.load_node_record(node_id) else {
                return false;
            };
            if !update(&mut record) || self.replace_node_if_current(&expected, &record) {
                return true;
            }
        }
        false
    }

    /// Derive node ownership from the authoritative shard mapping.
    fn owned_shards_by_node(&self) -> HashMap<u64, Vec<u32>> {
        let mut owned: HashMap<u64, Vec<u32>> = HashMap::new();
        for assignment in self.shard_map() {
            owned
                .entry(assignment.node_id)
                .or_default()
                .push(assignment.shard_id);
        }
        for shards in owned.values_mut() {
            shards.sort_unstable();
        }
        owned
    }

    pub fn local_node_id(&self) -> u64 {
        self.local_node_id
    }

    pub fn total_shards(&self) -> u32 {
        self.total_shards
    }

    /// Report health transitions only when the polled record is still current.
    fn apply_health_changes(
        &self,
        records: Vec<(String, RedisNodeRecord)>,
        heartbeat_timeout: Duration,
        dead_timeout: Duration,
    ) -> Vec<(u64, NodeStatus)> {
        let mut changes = Vec::new();
        let now_ms = RedisNodeRecord::now_ms();

        for (expected, mut record) in records {
            let elapsed_ms = now_ms.saturating_sub(record.last_heartbeat_ms).max(0) as u64;
            let Some(status) = record.status().after_missing_heartbeat(
                Duration::from_millis(elapsed_ms),
                heartbeat_timeout,
                dead_timeout,
            ) else {
                continue;
            };
            record.status = status.as_str().to_owned();
            if self.replace_node_if_current(&expected, &record) {
                debug!(
                    "RedisClusterRegistry health: {} -> {}",
                    record.node_id,
                    status.as_str()
                );
                changes.push((record.node_id, status));
            }
        }
        changes
    }
}

impl ClusterRegistry for RedisClusterRegistry {
    fn register_node(&self, mut info: ClusterNodeInfo) {
        info.last_heartbeat = monotonic_now();
        if matches!(info.status, NodeStatus::Joining) {
            info.status = NodeStatus::Alive;
        }
        self.save_node(&info);
        debug!("RedisClusterRegistry register_node: {}", info.node_id);
    }

    fn unregister_node(&self, node_id: u64) {
        if let Ok(mut conn) = self.conn.lock() {
            let _ = conn.hash_delete(&self.nodes_key, &node_id.to_string());

            let shard_map: HashMap<String, String> =
                conn.hash_entries(&self.shards_key).unwrap_or_default();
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
                let _ = conn.hash_delete(&self.shards_key, &shard);
            }
        }

        info!("RedisClusterRegistry unregister_node: {}", node_id);
    }

    fn heartbeat(&self, node_id: u64) -> bool {
        self.update_existing_node(node_id, |record| {
            record.last_heartbeat_ms = record.last_heartbeat_ms.max(RedisNodeRecord::now_ms());
            if matches!(record.status(), NodeStatus::Suspect | NodeStatus::Dead) {
                record.status = NodeStatus::Alive.as_str().to_owned();
            }
            true
        })
    }

    fn set_node_status(&self, node_id: u64, status: NodeStatus) {
        self.update_existing_node(node_id, |record| {
            if record.status() == status {
                return false;
            }
            record.status = status.as_str().to_owned();
            true
        });
    }

    fn get_node(&self, node_id: u64) -> Option<ClusterNodeInfo> {
        let (_, record) = self.load_node_record(node_id)?;
        let shards = self
            .owned_shards_by_node()
            .remove(&node_id)
            .unwrap_or_default();
        Some(record.to_node(shards))
    }

    fn list_nodes(&self) -> Vec<ClusterNodeInfo> {
        let records = self.load_node_records();
        let mut owned = self.owned_shards_by_node();
        records
            .into_iter()
            .map(|(_, record)| {
                let shards = owned.remove(&record.node_id).unwrap_or_default();
                record.to_node(shards)
            })
            .collect()
    }

    /// Uses a single Redis snapshot and rejects unreadable membership.
    fn push_presence_members(&self) -> Option<HashSet<u64>> {
        let entries: HashMap<String, String> =
            self.conn.lock().ok()?.hash_entries(&self.nodes_key).ok()?;
        let mut members = HashSet::with_capacity(entries.len());
        for (key, value) in entries {
            let record: RedisNodeRecord = serde_json::from_str(&value).ok()?;
            if key.parse::<u64>().ok()? != record.node_id {
                return None;
            }
            if record.status() != NodeStatus::Dead {
                members.insert(record.node_id);
            }
        }
        Some(members)
    }

    fn get_node_for_shard(&self, shard_id: u32) -> Option<u64> {
        let mut conn = self.conn.lock().ok()?;
        let owner: Option<String> = conn
            .hash_get(&self.shards_key, &shard_id.to_string())
            .ok()?;
        owner.and_then(|s| s.parse::<u64>().ok())
    }

    fn assign_shards(&self, assignments: &[ShardAssignment]) {
        if let Ok(mut conn) = self.conn.lock() {
            for assignment in assignments {
                if assignment.is_primary {
                    let _ = conn.hash_set(
                        &self.shards_key,
                        &assignment.shard_id.to_string(),
                        &assignment.node_id.to_string(),
                    );
                }
            }
        }

        debug!("RedisClusterRegistry assign_shards: {}", assignments.len());
    }

    fn shard_map(&self) -> Vec<ShardAssignment> {
        let mut conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        let map: HashMap<String, String> = conn.hash_entries(&self.shards_key).unwrap_or_default();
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
        self.apply_health_changes(self.load_node_records(), heartbeat_timeout, dead_timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A delayed observer cannot undo heartbeats, joins or departures on another instance.
    #[test]
    #[ignore = "requires isolated Redis at MP_TEST_REDIS_URL"]
    fn should_preserve_concurrent_node_changes_when_health_snapshot_is_stale() {
        let url = std::env::var("MP_TEST_REDIS_URL").expect("Redis fixture URL");
        let prefix = format!("mp:im:cluster:{}", uuid::Uuid::new_v4());
        let observer = RedisClusterRegistry::new(&url, &prefix, 10, "observer".into(), 4)
            .expect("observer Redis connection");
        let peer = RedisClusterRegistry::new(&url, &prefix, 20, "peer".into(), 4)
            .expect("peer Redis connection");
        for node_id in [20, 30, 40] {
            let mut node = ClusterNodeInfo::new(node_id, "stale".into());
            node.status = NodeStatus::Alive;
            node.last_heartbeat = monotonic_now() - Duration::from_secs(180);
            peer.save_node(&node);
        }

        let stale = observer.load_node_records();
        assert!(peer.heartbeat(20));
        peer.unregister_node(30);
        peer.register_node(ClusterNodeInfo::new(50, "joined".into()));
        peer.assign_shards(&[ShardAssignment {
            shard_id: 2,
            node_id: 20,
            is_primary: true,
        }]);
        let changes =
            observer.apply_health_changes(stale, Duration::from_secs(90), Duration::from_secs(150));

        assert_eq!(peer.get_node(20).unwrap().status, NodeStatus::Alive);
        assert!(peer.get_node(30).is_none());
        assert_eq!(peer.get_node(50).unwrap().status, NodeStatus::Alive);
        assert_eq!(changes, vec![(40, NodeStatus::Dead)]);
        assert_eq!(peer.get_node(40).unwrap().status, NodeStatus::Dead);
        assert_eq!(observer.get_node_for_shard(2), Some(20));
        assert_eq!(observer.get_node(20).unwrap().owned_shards, vec![2]);
        assert_eq!(observer.get_node(10).unwrap().owned_shards, vec![0, 1, 3]);
        assert_eq!(
            observer
                .list_nodes()
                .into_iter()
                .find(|node| node.node_id == 20)
                .unwrap()
                .owned_shards,
            vec![2],
        );
    }
}
