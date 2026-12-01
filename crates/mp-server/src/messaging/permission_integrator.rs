#![allow(dead_code)]

//! Platform adapter for shared compatibility message permissions.

use async_trait::async_trait;
use mp_im::routing::permission_integrator::{
    LegacySenderAuthorization, PermissionIntegrator as SharedPermissionIntegrator,
};

use crate::{messaging::models::MessageTarget, services::message_auth::MessageAuthService};

pub use mp_im::routing::permission_integrator::{
    PermissionIntegratorConfig, PermissionValidationResult, RoomAccessInfo,
};

/// Compatibility entry point with the platform's sender authorization.
pub type PermissionIntegrator = SharedPermissionIntegrator<MessageAuthService>;

#[async_trait]
impl LegacySenderAuthorization for MessageAuthService {
    /// Applies the platform policy for legacy, unscoped sending.
    async fn can_send_to_target(&self, sender_id: i64, target: &MessageTarget) -> bool {
        MessageAuthService::can_send_to_target(self, sender_id, target).await
    }
}
