use crate::errors::Result;
use crate::p2p::{
    P2pDeviceTarget, P2pE2eeBridge, P2pRouteCandidate, P2pRouteDecision, P2pRoutePlanner,
};
use std::sync::Arc;
use uuid::Uuid;

/// One device-level P2P send task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pFanoutTask {
    pub trace_id: String,
    pub sender_device: P2pDeviceTarget,
    pub target_device: P2pDeviceTarget,
    pub encrypted_payload: Vec<u8>,
    pub route_decision: P2pRouteDecision,
    pub group_id: Option<String>,
}

/// Plans private and group P2P message fan-out.
pub struct P2pFanoutPlanner {
    e2ee: Arc<dyn P2pE2eeBridge>,
    route_planner: P2pRoutePlanner,
}

impl P2pFanoutPlanner {
    /// Create a fan-out planner with an E2EE bridge.
    pub fn new(e2ee: Arc<dyn P2pE2eeBridge>) -> Self {
        Self {
            e2ee,
            route_planner: P2pRoutePlanner,
        }
    }

    /// Plan a private P2P message as one task per target device.
    pub async fn plan_private_message(
        &self,
        sender_device: P2pDeviceTarget,
        target_devices: Vec<P2pDeviceTarget>,
        plaintext_payload: Vec<u8>,
        route_candidate: P2pRouteCandidate,
    ) -> Result<Vec<P2pFanoutTask>> {
        self.plan_tasks(
            None,
            sender_device,
            target_devices,
            plaintext_payload,
            route_candidate,
        )
        .await
    }

    pub(crate) async fn plan_tasks(
        &self,
        group_id: Option<String>,
        sender_device: P2pDeviceTarget,
        target_devices: Vec<P2pDeviceTarget>,
        plaintext_payload: Vec<u8>,
        route_candidate: P2pRouteCandidate,
    ) -> Result<Vec<P2pFanoutTask>> {
        let mut tasks = Vec::with_capacity(target_devices.len());
        for target_device in target_devices {
            let encrypted_payload = self
                .e2ee
                .encrypt_for_device(&target_device, &plaintext_payload)
                .await?;
            tasks.push(P2pFanoutTask {
                trace_id: Uuid::new_v4().to_string(),
                sender_device: sender_device.clone(),
                target_device,
                encrypted_payload,
                route_decision: self.route_planner.plan(route_candidate),
                group_id: group_id.clone(),
            });
        }
        Ok(tasks)
    }
}
