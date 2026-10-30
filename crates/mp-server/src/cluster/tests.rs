//! 集群模块单元测试

#[cfg(test)]
mod registry_tests {
    use std::thread;
    use std::time::Duration;

    use crate::cluster::{
        ClusterNodeInfo, ClusterRegistry, InMemoryClusterRegistry, NodeStatus, ShardAssignment,
    };

    fn make_registry() -> InMemoryClusterRegistry {
        InMemoryClusterRegistry::new(0, "http://node0:8080".to_string(), 4)
    }

    #[test]
    fn new_registry_has_local_node_alive() {
        let reg = make_registry();
        let node = reg.get_node(0).unwrap();
        assert_eq!(node.status, NodeStatus::Alive);
        assert_eq!(node.address, "http://node0:8080");
        assert_eq!(node.owned_shards, vec![0, 1, 2, 3]);
    }

    #[test]
    fn register_second_node() {
        let reg = make_registry();
        let node1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        reg.register_node(node1);

        assert_eq!(reg.list_nodes().len(), 2);
        let n1 = reg.get_node(1).unwrap();
        assert_eq!(n1.status, NodeStatus::Joining);
    }

    #[test]
    fn unregister_cleans_shard_map() {
        let reg = make_registry();
        let mut node1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        node1.status = NodeStatus::Alive;
        reg.register_node(node1);

        // 将分片 2 分配给节点 1
        reg.assign_shards(&[ShardAssignment {
            shard_id: 2,
            node_id: 1,
            is_primary: true,
        }]);
        assert_eq!(reg.get_node_for_shard(2), Some(1));

        // 移除节点 1
        reg.unregister_node(1);
        assert!(reg.get_node(1).is_none());
        assert_eq!(reg.get_node_for_shard(2), None);
    }

    #[test]
    fn heartbeat_updates_timestamp_and_recovers_suspect() {
        let reg = make_registry();
        reg.set_node_status(0, NodeStatus::Suspect);

        let accepted = reg.heartbeat(0);
        assert!(accepted);

        let node = reg.get_node(0).unwrap();
        assert_eq!(node.status, NodeStatus::Alive);
    }

    #[test]
    fn heartbeat_unknown_node_returns_false() {
        let reg = make_registry();
        assert!(!reg.heartbeat(999));
    }

    #[test]
    fn assign_shards_updates_mapping() {
        let reg = make_registry();
        let mut node1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        node1.status = NodeStatus::Alive;
        reg.register_node(node1);

        reg.assign_shards(&[
            ShardAssignment {
                shard_id: 2,
                node_id: 1,
                is_primary: true,
            },
            ShardAssignment {
                shard_id: 3,
                node_id: 1,
                is_primary: true,
            },
        ]);

        assert_eq!(reg.get_node_for_shard(2), Some(1));
        assert_eq!(reg.get_node_for_shard(3), Some(1));
        assert_eq!(reg.get_node_for_shard(0), Some(0)); // 未变

        let n1 = reg.get_node(1).unwrap();
        assert!(n1.owned_shards.contains(&2));
        assert!(n1.owned_shards.contains(&3));
    }

    #[test]
    fn check_health_marks_suspect_then_dead() {
        let reg = make_registry();
        let mut node1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        node1.status = NodeStatus::Alive;
        reg.register_node(node1);

        // 等待一小段时间让心跳过期
        thread::sleep(Duration::from_millis(50));

        // 使用极短的超时来触发
        let changes = reg.check_health(
            Duration::from_millis(10), // suspect timeout
            Duration::from_millis(40), // dead timeout
        );

        // 节点 1 应变为 Suspect 或 Dead（取决于 sleep 精度）
        assert!(!changes.is_empty());
        let n1_change = changes.iter().find(|(id, _)| *id == 1);
        assert!(n1_change.is_some());

        // 节点 0 也可能被标记（因为也没有更新心跳）
    }

    #[test]
    fn list_alive_nodes_filters() {
        let reg = make_registry();
        let mut node1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        node1.status = NodeStatus::Dead;
        reg.register_node(node1);

        let alive = reg.list_alive_nodes();
        assert_eq!(alive.len(), 1);
        assert_eq!(alive[0].node_id, 0);
    }

    #[test]
    fn is_local_shard_single_node() {
        let reg = make_registry();
        for shard in 0..4 {
            assert!(reg.is_local_shard(shard));
        }
    }

    #[test]
    fn node_status_roundtrip() {
        let cases = vec![
            NodeStatus::Alive,
            NodeStatus::Suspect,
            NodeStatus::Dead,
            NodeStatus::Joining,
            NodeStatus::Leaving,
        ];
        for status in cases {
            let name = status.as_str();
            let parsed = NodeStatus::from_str_name(name);
            assert_eq!(parsed, Some(status));
        }
        assert_eq!(NodeStatus::from_str_name("invalid"), None);
    }

    #[test]
    fn shard_map_returns_all_assignments() {
        let reg = make_registry();
        let map = reg.shard_map();
        assert_eq!(map.len(), 4);
        for a in &map {
            assert_eq!(a.node_id, 0);
            assert!(a.is_primary);
        }
    }

    #[test]
    fn set_node_status_updates() {
        let reg = make_registry();
        reg.set_node_status(0, NodeStatus::Leaving);
        let node = reg.get_node(0).unwrap();
        assert_eq!(node.status, NodeStatus::Leaving);
    }
}

#[cfg(test)]
mod heartbeat_tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;

    use crate::cluster::heartbeat::{HeartbeatConfig, HeartbeatTask, NodeStatusChange};
    use crate::cluster::{ClusterNodeInfo, ClusterRegistry, InMemoryClusterRegistry, NodeStatus};

    #[tokio::test]
    async fn heartbeat_config_from_updates_config() {
        let config = HeartbeatConfig::from_updates_config(30, 3);
        assert_eq!(config.interval, Duration::from_secs(30));
        assert_eq!(config.suspect_timeout, Duration::from_secs(90));
        assert_eq!(config.dead_timeout, Duration::from_secs(150));
    }

    #[tokio::test]
    async fn heartbeat_config_clamps_minimum() {
        let config = HeartbeatConfig::from_updates_config(0, 1);
        assert_eq!(config.interval, Duration::from_secs(1));
        assert_eq!(config.suspect_timeout, Duration::from_secs(2));
        assert_eq!(config.dead_timeout, Duration::from_secs(4));
    }

    #[tokio::test]
    async fn heartbeat_task_spawn_and_shutdown() {
        let registry = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://localhost:8080".to_string(),
            1,
        ));

        let config = HeartbeatConfig {
            interval: Duration::from_millis(20),
            suspect_timeout: Duration::from_millis(60),
            dead_timeout: Duration::from_millis(100),
        };

        let task = HeartbeatTask::new(config, registry.clone(), 0);
        let shutdown = task.spawn();

        // 让它运行几个 tick
        tokio::time::sleep(Duration::from_millis(80)).await;

        // 优雅关闭
        drop(shutdown);
        tokio::time::sleep(Duration::from_millis(30)).await;

        // 节点应该仍然 alive
        let node = registry.get_node(0).unwrap();
        assert_eq!(node.status, NodeStatus::Alive);
    }

    #[tokio::test]
    async fn heartbeat_detects_dead_node_callback() {
        let registry = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://localhost:8080".to_string(),
            2,
        ));

        // 添加一个"远端节点"但不给它发心跳
        let mut remote = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        remote.status = NodeStatus::Alive;
        registry.register_node(remote);

        let changes_count = Arc::new(AtomicUsize::new(0));
        let cc = Arc::clone(&changes_count);

        let config = HeartbeatConfig {
            interval: Duration::from_millis(20),
            suspect_timeout: Duration::from_millis(30),
            dead_timeout: Duration::from_millis(60),
        };

        let task = HeartbeatTask::new(config, registry.clone(), 0).with_on_status_change(
            move |change: NodeStatusChange| {
                if change.node_id == 1 {
                    cc.fetch_add(1, Ordering::SeqCst);
                }
            },
        );

        let shutdown = task.spawn();

        // 等足够的时间让节点 1 被标记
        tokio::time::sleep(Duration::from_millis(120)).await;

        drop(shutdown);
        tokio::time::sleep(Duration::from_millis(30)).await;

        // 节点 1 应该至少被标记为 suspect 或 dead
        let count = changes_count.load(Ordering::SeqCst);
        assert!(
            count >= 1,
            "Expected at least 1 status change, got {}",
            count
        );

        let node1 = registry.get_node(1).unwrap();
        assert!(
            matches!(node1.status, NodeStatus::Suspect | NodeStatus::Dead),
            "Expected suspect or dead, got {:?}",
            node1.status
        );
    }
}

#[cfg(test)]
mod failover_tests {
    use std::sync::Arc;

    use crate::cluster::{
        ClusterNodeInfo, ClusterRegistry, FailoverCoordinator, FailoverStrategy,
        InMemoryClusterRegistry, NodeStatus, ShardAssignment,
    };

    fn make_3_node_registry() -> Arc<InMemoryClusterRegistry> {
        let reg = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://node0:8080".to_string(),
            6,
        ));

        let mut n1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        n1.status = NodeStatus::Alive;
        reg.register_node(n1);

        let mut n2 = ClusterNodeInfo::new(2, "http://node2:8080".to_string());
        n2.status = NodeStatus::Alive;
        reg.register_node(n2);

        reg.assign_shards(&[
            ShardAssignment {
                shard_id: 0,
                node_id: 0,
                is_primary: true,
            },
            ShardAssignment {
                shard_id: 1,
                node_id: 0,
                is_primary: true,
            },
            ShardAssignment {
                shard_id: 2,
                node_id: 1,
                is_primary: true,
            },
            ShardAssignment {
                shard_id: 3,
                node_id: 1,
                is_primary: true,
            },
            ShardAssignment {
                shard_id: 4,
                node_id: 2,
                is_primary: true,
            },
            ShardAssignment {
                shard_id: 5,
                node_id: 2,
                is_primary: true,
            },
        ]);

        reg
    }

    #[test]
    fn failover_round_robin_distributes_evenly() {
        let reg = make_3_node_registry();
        let coordinator = FailoverCoordinator::new(reg.clone(), FailoverStrategy::RoundRobin, 0);

        let event = coordinator.handle_node_failure(1).unwrap();
        assert_eq!(event.failed_node_id, 1);
        assert_eq!(event.reassigned.len(), 2);

        for (shard_id, new_owner) in &event.reassigned {
            assert!(
                *new_owner == 0 || *new_owner == 2,
                "shard {} assigned to unexpected node {}",
                shard_id,
                new_owner
            );
        }

        let n1 = reg.get_node(1).unwrap();
        assert_eq!(n1.status, NodeStatus::Dead);
    }

    #[test]
    fn failover_least_loaded_prefers_lightest() {
        let reg = make_3_node_registry();
        let coordinator = FailoverCoordinator::new(reg.clone(), FailoverStrategy::LeastLoaded, 0);

        let event = coordinator.handle_node_failure(1).unwrap();
        assert_eq!(event.reassigned.len(), 2);

        let to_node0: Vec<_> = event.reassigned.iter().filter(|(_, n)| *n == 0).collect();
        let to_node2: Vec<_> = event.reassigned.iter().filter(|(_, n)| *n == 2).collect();
        assert_eq!(to_node0.len(), 1);
        assert_eq!(to_node2.len(), 1);
    }

    #[test]
    fn failover_no_alive_nodes_returns_none() {
        let reg = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://node0:8080".to_string(),
            2,
        ));
        reg.set_node_status(0, NodeStatus::Dead);

        let mut n1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        n1.status = NodeStatus::Dead;
        n1.owned_shards = vec![0, 1];
        reg.register_node(n1);

        let coordinator = FailoverCoordinator::new(reg.clone(), FailoverStrategy::LeastLoaded, 0);
        assert!(coordinator.handle_node_failure(1).is_none());
    }

    #[test]
    fn failover_unknown_node_returns_none() {
        let reg = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://node0:8080".to_string(),
            2,
        ));
        let coordinator = FailoverCoordinator::new(reg.clone(), FailoverStrategy::LeastLoaded, 0);
        assert!(coordinator.handle_node_failure(999).is_none());
    }

    #[test]
    fn failover_graceful_leave() {
        let reg = make_3_node_registry();
        let coordinator = FailoverCoordinator::new(reg.clone(), FailoverStrategy::LeastLoaded, 0);

        let event = coordinator.handle_graceful_leave(2).unwrap();
        assert_eq!(event.failed_node_id, 2);
        assert_eq!(event.reassigned.len(), 2);

        let n2 = reg.get_node(2).unwrap();
        assert_eq!(n2.status, NodeStatus::Dead);
    }

    #[test]
    fn failover_no_shards_returns_empty_event() {
        let reg = Arc::new(InMemoryClusterRegistry::new(
            0,
            "http://node0:8080".to_string(),
            2,
        ));

        let mut n1 = ClusterNodeInfo::new(1, "http://node1:8080".to_string());
        n1.status = NodeStatus::Alive;
        n1.owned_shards = Vec::new();
        reg.register_node(n1);

        let coordinator = FailoverCoordinator::new(reg.clone(), FailoverStrategy::RoundRobin, 0);

        let event = coordinator.handle_node_failure(1).unwrap();
        assert!(event.reassigned.is_empty());
    }
}
