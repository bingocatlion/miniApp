//! 心跳后台任务
//!
//! 定期向注册中心发送本节点心跳，并检查其他节点的健康状态。
//! 当检测到节点 Dead 时产生回调事件供上层处理（如故障转移）。

use std::sync::Arc;
use std::time::Duration;

use log::{debug, info, warn};
use tokio::sync::watch;

use super::registry::{ClusterRegistry, NodeStatus, SharedClusterRegistry};

/// 节点状态变更事件。
#[derive(Debug, Clone)]
pub struct NodeStatusChange {
    /// 发生变更的节点 ID。
    pub node_id: u64,
    /// 变更后的状态。
    pub new_status: NodeStatus,
}

/// 心跳任务配置。
#[derive(Debug, Clone)]
pub struct HeartbeatConfig {
    /// 心跳发送间隔。
    pub interval: Duration,
    /// 心跳超时（超过此时间标记为 Suspect）。
    pub suspect_timeout: Duration,
    /// 死亡超时（超过此时间标记为 Dead）。
    pub dead_timeout: Duration,
}

impl Default for HeartbeatConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            suspect_timeout: Duration::from_secs(90), // 3x interval
            dead_timeout: Duration::from_secs(150),   // 5x interval
        }
    }
}

impl HeartbeatConfig {
    /// 从 UpdatesConfig 的集群参数构建。
    pub fn from_updates_config(
        heartbeat_interval_seconds: i32,
        heartbeat_timeout_multiplier: i32,
    ) -> Self {
        let interval = Duration::from_secs(heartbeat_interval_seconds.max(1) as u64);
        let suspect = interval * heartbeat_timeout_multiplier.max(2) as u32;
        let dead = interval * (heartbeat_timeout_multiplier.max(2) as u32 + 2);
        Self {
            interval,
            suspect_timeout: suspect,
            dead_timeout: dead,
        }
    }
}

/// 心跳后台任务句柄。
///
/// 负责定期发送本节点心跳、检测其他节点状态。
/// 通过 `shutdown` 信号优雅终止。
pub struct HeartbeatTask {
    config: HeartbeatConfig,
    registry: SharedClusterRegistry,
    local_node_id: u64,
    /// 状态变更回调（可选，用于触发故障转移等操作）。
    on_status_change: Option<Arc<dyn Fn(NodeStatusChange) + Send + Sync>>,
}

impl std::fmt::Debug for HeartbeatTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeartbeatTask")
            .field("config", &self.config)
            .field("local_node_id", &self.local_node_id)
            .field("has_on_status_change", &self.on_status_change.is_some())
            .finish()
    }
}

impl HeartbeatTask {
    /// 创建心跳任务。
    pub fn new(
        config: HeartbeatConfig,
        registry: SharedClusterRegistry,
        local_node_id: u64,
    ) -> Self {
        Self {
            config,
            registry,
            local_node_id,
            on_status_change: None,
        }
    }

    /// 设置节点状态变更回调。
    pub fn with_on_status_change<F>(mut self, callback: F) -> Self
    where
        F: Fn(NodeStatusChange) + Send + Sync + 'static,
    {
        self.on_status_change = Some(Arc::new(callback));
        self
    }

    /// 启动心跳循环（返回 shutdown 发送端）。
    ///
    /// 调用方可以通过 `tx.send(())` 来终止心跳任务。
    pub fn spawn(self) -> watch::Sender<()> {
        let (shutdown_tx, shutdown_rx) = watch::channel(());

        let local_node_id = self.local_node_id;
        let interval = self.config.interval;

        tokio::spawn(async move {
            self.run(shutdown_rx).await;
        });

        info!(
            "HeartbeatTask started: node_id={}, interval={:?}",
            local_node_id, interval
        );

        shutdown_tx
    }

    /// 心跳主循环。
    async fn run(self, mut shutdown_rx: watch::Receiver<()>) {
        let mut interval = tokio::time::interval(self.config.interval);
        // 第一次立即触发
        interval.tick().await;

        loop {
            tokio::select! {
                _ = interval.tick() => {
                    self.tick();
                }
                _ = shutdown_rx.changed() => {
                    info!("HeartbeatTask shutting down (node_id={})", self.local_node_id);
                    break;
                }
            }
        }
    }

    /// 单次心跳逻辑：发送本节点心跳 + 检测其他节点健康。
    fn tick(&self) {
        // 1. 发送自己的心跳
        let accepted = self.registry.heartbeat(self.local_node_id);
        if !accepted {
            warn!(
                "HeartbeatTask: local node {} not found in registry, re-registering",
                self.local_node_id
            );
        }

        // 2. 检查所有节点健康
        let changes = self
            .registry
            .check_health(self.config.suspect_timeout, self.config.dead_timeout);

        // 3. 通知状态变更
        for (node_id, new_status) in changes {
            if let Some(ref cb) = self.on_status_change {
                cb(NodeStatusChange {
                    node_id,
                    new_status,
                });
            }
        }

        debug!(
            "HeartbeatTask tick: node_id={}, alive_count={}",
            self.local_node_id,
            self.registry.alive_count()
        );
    }
}
