//! Redis 集群注册中心实现（G-10）
//!
//! 通过 Redis Hash 存储节点信息与分片映射，实现多节点共享视图。

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use log::{debug, info, warn};
use mp_infra::cache::{CacheKeyspace, CachePolicyError};
use mp_infra::redis_state::{RedisStateClient, RedisStateConnection, RedisStateError};
use serde::{Deserialize, Serialize};

use super::registry::{
    monotonic_now, ClusterNodeInfo, ClusterRegistry, InMemoryClusterRegistry, NodeStatus,
    ShardAssignment,
};

const REDIS_OPERATION_TIMEOUT: Duration = Duration::from_secs(1);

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

#[derive(Default)]
struct RegistryConnection {
    active: Option<RedisStateConnection>,
    registered: bool,
}

pub struct RedisClusterRegistry {
    client: RedisStateClient,
    connection: Mutex<RegistryConnection>,
    local: InMemoryClusterRegistry,
    nodes_key: String,
    shards_key: String,
}

impl std::fmt::Debug for RedisClusterRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisClusterRegistry")
            .field("local_node_id", &self.local_node_id())
            .field("total_shards", &self.total_shards())
            .field("nodes_key", &self.nodes_key)
            .field("shards_key", &self.shards_key)
            .finish()
    }
}

impl RedisClusterRegistry {
    /// Opens and registers immediately for callers that require Redis at construction time.
    pub fn new(
        redis_url: &str,
        redis_prefix: &str,
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
    ) -> Result<Self, String> {
        let registry = Self::configured(
            redis_url,
            redis_prefix,
            local_node_id,
            local_address,
            total_shards,
        )?;
        registry.connect()?;
        Ok(registry)
    }

    /// Keeps the local registration and Redis parameters for the life of this runtime.
    fn configured(
        redis_url: &str,
        redis_prefix: &str,
        local_node_id: u64,
        local_address: String,
        total_shards: u32,
    ) -> Result<Self, String> {
        Ok(Self {
            client: RedisStateClient::open(redis_url).map_err(|error| error.to_string())?,
            connection: Mutex::default(),
            local: InMemoryClusterRegistry::new(local_node_id, local_address, total_shards),
            nodes_key: format!("{}:nodes", redis_prefix),
            shards_key: format!("{}:shards", redis_prefix),
        })
    }

    /// Reopens the Redis connection and registers this node before exposing shared reads.
    fn connect(&self) -> Result<(), String> {
        let mut connection = self.connection.lock().map_err(|error| error.to_string())?;
        if connection.active.is_some() {
            return Ok(());
        }
        let node_id = self.local_node_id();
        let mut local = self.local.get_node(node_id).ok_or("local node stopped")?;
        // The shared shard hash is authoritative. Keep local fallback assignments out of the record.
        local.owned_shards.clear();
        let payload = serde_json::to_string(&RedisNodeRecord::from_node(local))
            .map_err(|error| error.to_string())?;
        let mut redis = self
            .client
            .connect_with_timeout(REDIS_OPERATION_TIMEOUT)
            .map_err(|error| error.to_string())?;
        let field = node_id.to_string();
        if connection.registered {
            redis
                .hash_set_if_absent(&self.nodes_key, &field, &payload)
                .map_err(|error| error.to_string())?;
        } else {
            redis
                .hash_set(&self.nodes_key, &field, &payload)
                .map_err(|error| error.to_string())?;
        }
        let fields: Vec<_> = (0..self.total_shards())
            .map(|shard| (shard.to_string(), field.clone()))
            .collect();
        redis
            .hash_initialize_if_empty(&self.shards_key, &fields)
            .map_err(|error| error.to_string())?;
        connection.registered = true;
        connection.active = Some(redis);
        info!("RedisClusterRegistry connected: node_id={}", node_id);
        Ok(())
    }

    /// Discards a broken connection so the next local heartbeat can reopen it.
    fn query<T>(
        &self,
        access: impl FnOnce(&mut RedisStateConnection) -> Result<T, RedisStateError>,
    ) -> Option<T> {
        let mut connection = self.connection.lock().ok()?;
        match access(connection.active.as_mut()?) {
            Ok(result) => Some(result),
            Err(error) => {
                connection.active = None;
                warn!("RedisClusterRegistry command failed: {}", error);
                None
            }
        }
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
        let registry = Self::configured(
            &redis_url,
            &prefix,
            local_node_id,
            local_address,
            total_shards,
        )?;
        if let Err(error) = registry.connect() {
            warn!("RedisClusterRegistry starting with a local view: {}", error);
        }
        Ok(registry)
    }

    /// Persists the supplied node when Redis is connected.
    fn save_node(&self, node: &ClusterNodeInfo) {
        let field = node.node_id.to_string();
        let record = RedisNodeRecord::from_node(node.clone());
        if let Ok(payload) = serde_json::to_string(&record) {
            self.query(|conn| conn.hash_set(&self.nodes_key, &field, &payload));
        }
    }

    /// Read one node and its CAS value. The outer option indicates Redis availability.
    fn load_node_record(&self, node_id: u64) -> Option<Option<(String, RedisNodeRecord)>> {
        let field = node_id.to_string();
        self.query(|conn| conn.hash_get(&self.nodes_key, &field))
            .map(|payload| {
                let payload = payload?;
                let record = serde_json::from_str(&payload).ok()?;
                Some((payload, record))
            })
    }

    /// Read the shared node records and their stored values.
    fn load_node_records(&self) -> Option<Vec<(String, RedisNodeRecord)>> {
        let entries = self.query(|conn| conn.hash_entries(&self.nodes_key))?;
        Some(
            entries
                .into_values()
                .filter_map(|payload| {
                    let record = serde_json::from_str(&payload).ok()?;
                    Some((payload, record))
                })
                .collect(),
        )
    }

    /// Write the node if another instance has neither changed nor removed it.
    fn replace_node_if_current(&self, expected: &str, record: &RedisNodeRecord) -> bool {
        let Ok(payload) = serde_json::to_string(record) else {
            return false;
        };
        self.query(|conn| {
            conn.hash_replace_if_current(
                &self.nodes_key,
                &record.node_id.to_string(),
                expected,
                &payload,
            )
        })
        .unwrap_or(false)
    }

    /// Retry a short node update against fresh state when another writer wins.
    fn update_existing_node(
        &self,
        node_id: u64,
        update: impl Fn(&mut RedisNodeRecord) -> bool,
    ) -> bool {
        for _ in 0..3 {
            let Some((expected, mut record)) = self.load_node_record(node_id).flatten() else {
                return false;
            };
            if !update(&mut record) || self.replace_node_if_current(&expected, &record) {
                return true;
            }
        }
        false
    }

    /// Derive node ownership from the authoritative shard mapping.
    fn owned_shards_by_node(&self) -> Option<HashMap<u64, Vec<u32>>> {
        let mut owned: HashMap<u64, Vec<u32>> = HashMap::new();
        for assignment in self.load_shard_map()? {
            owned
                .entry(assignment.node_id)
                .or_default()
                .push(assignment.shard_id);
        }
        for shards in owned.values_mut() {
            shards.sort_unstable();
        }
        Some(owned)
    }

    /// Returns the configured node identifier.
    pub fn local_node_id(&self) -> u64 {
        self.local.local_node_id()
    }

    /// Returns the configured initial shard count.
    pub fn total_shards(&self) -> u32 {
        self.local.total_shards()
    }

    /// Reads shared assignments separately from the degraded local view.
    fn load_shard_map(&self) -> Option<Vec<ShardAssignment>> {
        let map = self.query(|conn| conn.hash_entries(&self.shards_key))?;
        Some(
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
                .collect(),
        )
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
    /// Writes membership to the shared registry.
    fn register_node(&self, mut info: ClusterNodeInfo) {
        info.last_heartbeat = monotonic_now();
        if matches!(info.status, NodeStatus::Joining) {
            info.status = NodeStatus::Alive;
        }
        self.save_node(&info);
        debug!("RedisClusterRegistry register_node: {}", info.node_id);
    }

    /// Stops future local registration attempts and removes visible shared membership.
    fn unregister_node(&self, node_id: u64) {
        if node_id == self.local_node_id() {
            self.local.unregister_node(node_id);
        }
        self.query(|conn| {
            conn.hash_delete(&self.nodes_key, &node_id.to_string())?;
            let shard_map = conn.hash_entries(&self.shards_key)?;
            for (shard, owner) in shard_map {
                if owner.parse::<u64>().ok() == Some(node_id) {
                    conn.hash_delete(&self.shards_key, &shard)?;
                }
            }
            Ok(())
        });

        debug!("RedisClusterRegistry unregister requested: {}", node_id);
    }

    /// Reconnects only from the local heartbeat and maintains the degraded local view.
    fn heartbeat(&self, node_id: u64) -> bool {
        if node_id == self.local_node_id() {
            if !self.local.heartbeat(node_id) {
                return false;
            }
            if let Err(error) = self.connect() {
                debug!("RedisClusterRegistry heartbeat reconnect failed: {}", error);
                return true;
            }
        }
        self.update_existing_node(node_id, |record| {
            record.last_heartbeat_ms = record.last_heartbeat_ms.max(RedisNodeRecord::now_ms());
            if matches!(record.status(), NodeStatus::Suspect | NodeStatus::Dead) {
                record.status = NodeStatus::Alive.as_str().to_owned();
            }
            true
        })
    }

    /// Changes the status of an existing shared node.
    fn set_node_status(&self, node_id: u64, status: NodeStatus) {
        self.update_existing_node(node_id, |record| {
            if record.status() == status {
                return false;
            }
            record.status = status.as_str().to_owned();
            true
        });
    }

    /// Reads the configured local node during a Redis outage.
    fn get_node(&self, node_id: u64) -> Option<ClusterNodeInfo> {
        let Some(record) = self.load_node_record(node_id) else {
            return self.local.get_node(node_id);
        };
        let (_, record) = record?;
        let Some(mut owned) = self.owned_shards_by_node() else {
            return self.local.get_node(node_id);
        };
        Some(record.to_node(owned.remove(&node_id).unwrap_or_default()))
    }

    /// Lists shared nodes, or the local view if a shared snapshot is unavailable.
    fn list_nodes(&self) -> Vec<ClusterNodeInfo> {
        let Some(records) = self.load_node_records() else {
            return self.local.list_nodes();
        };
        let Some(mut owned) = self.owned_shards_by_node() else {
            return self.local.list_nodes();
        };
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
        let entries = self.query(|conn| conn.hash_entries(&self.nodes_key))?;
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

    /// Uses local shard ownership only while Redis cannot provide a shared answer.
    fn get_node_for_shard(&self, shard_id: u32) -> Option<u64> {
        match self.query(|conn| conn.hash_get(&self.shards_key, &shard_id.to_string())) {
            Some(owner) => owner.and_then(|value| value.parse::<u64>().ok()),
            None => self.local.get_node_for_shard(shard_id),
        }
    }

    /// Changes shared shard ownership only when the authoritative registry is connected.
    fn assign_shards(&self, assignments: &[ShardAssignment]) {
        self.query(|conn| {
            for assignment in assignments {
                if assignment.is_primary {
                    conn.hash_set(
                        &self.shards_key,
                        &assignment.shard_id.to_string(),
                        &assignment.node_id.to_string(),
                    )?;
                }
            }
            Ok(())
        });

        debug!("RedisClusterRegistry assign_shards: {}", assignments.len());
    }

    /// Returns the shared shard map or the degraded single-node view.
    fn shard_map(&self) -> Vec<ShardAssignment> {
        self.load_shard_map()
            .unwrap_or_else(|| self.local.shard_map())
    }

    /// Runs failure detection only with a shared Redis snapshot.
    fn check_health(
        &self,
        heartbeat_timeout: Duration,
        dead_timeout: Duration,
    ) -> Vec<(u64, NodeStatus)> {
        let Some(records) = self.load_node_records() else {
            return Vec::new();
        };
        self.apply_health_changes(records, heartbeat_timeout, dead_timeout)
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

        let stale = observer.load_node_records().unwrap();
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
