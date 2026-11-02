// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use std::sync::Arc;

use mp_sdk_core::p2p::{
    MockP2pE2eeBridge, P2pDeviceTarget, P2pFanoutPlanner, P2pRouteCandidate, P2pRouteValue,
};

#[tokio::test]
async fn private_message_fanout_creates_one_task_per_target_device() {
    let planner = P2pFanoutPlanner::new(Arc::new(MockP2pE2eeBridge::default()));
    let targets = vec![
        P2pDeviceTarget::new(7, 42, 1001),
        P2pDeviceTarget::new(7, 42, 1002),
    ];

    let tasks = planner
        .plan_private_message(
            P2pDeviceTarget::new(7, 1, 9),
            targets.clone(),
            b"hello private".to_vec(),
            P2pRouteCandidate {
                direct_available: true,
                relay_available: true,
                mailbox_allowed: true,
            },
        )
        .await
        .expect("plan private fanout");

    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].target_device, targets[0]);
    assert_eq!(tasks[1].target_device, targets[1]);
    assert_ne!(tasks[0].trace_id, tasks[1].trace_id);
    assert_ne!(tasks[0].encrypted_payload, tasks[1].encrypted_payload);
    assert!(tasks
        .iter()
        .all(|task| task.route_decision.route == P2pRouteValue::DirectP2p));
}

#[tokio::test]
async fn group_message_fanout_expands_to_ten_device_tasks() {
    let planner = P2pFanoutPlanner::new(Arc::new(MockP2pE2eeBridge::default()));
    let targets = (0..10)
        .map(|index| P2pDeviceTarget::new(7, 100 + index, 2000 + index))
        .collect::<Vec<_>>();

    let tasks = planner
        .plan_group_message(
            "p2p-group-1",
            P2pDeviceTarget::new(7, 1, 9),
            targets,
            b"hello group".to_vec(),
            P2pRouteCandidate {
                direct_available: false,
                relay_available: true,
                mailbox_allowed: true,
            },
        )
        .await
        .expect("plan group fanout");

    assert_eq!(tasks.len(), 10);
    assert!(tasks
        .iter()
        .all(|task| task.route_decision.route == P2pRouteValue::RelayP2p));

    let mut trace_ids = tasks
        .iter()
        .map(|task| task.trace_id.clone())
        .collect::<Vec<_>>();
    trace_ids.sort();
    trace_ids.dedup();
    assert_eq!(trace_ids.len(), 10);
}
