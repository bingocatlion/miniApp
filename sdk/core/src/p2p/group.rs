use crate::errors::Result;
use crate::p2p::{
    P2pDeviceTarget, P2pE2eeBridge, P2pFanoutPlanner, P2pFanoutTask, P2pRouteCandidate,
};
use std::sync::Arc;

impl P2pFanoutPlanner {
    /// Plan a group P2P message as one task per member device.
    pub async fn plan_group_message(
        &self,
        group_id: impl Into<String>,
        sender_device: P2pDeviceTarget,
        target_devices: Vec<P2pDeviceTarget>,
        plaintext_payload: Vec<u8>,
        route_candidate: P2pRouteCandidate,
    ) -> Result<Vec<P2pFanoutTask>> {
        self.plan_tasks(
            Some(group_id.into()),
            sender_device,
            target_devices,
            plaintext_payload,
            route_candidate,
        )
        .await
    }
}

/// Dedicated group planner constructor for callers that want a group facade.
pub fn create_group_fanout_planner(e2ee: Arc<dyn P2pE2eeBridge>) -> P2pFanoutPlanner {
    P2pFanoutPlanner::new(e2ee)
}
