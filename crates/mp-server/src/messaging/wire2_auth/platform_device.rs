//! Adapts the host's clock and repositories to the shared platform IM authority.

use std::sync::Arc;

use im_protocol::server::session_auth::{AuthFuture, AuthenticatedIdentity, SessionAuthenticator};
use im_protocol::wire2::control::Status;
use mp_im::protocol::{
    platform_auth::PlatformSessionAuthenticator as SharedAuthenticator, Wire2EnvelopePolicy,
};

use crate::{
    db::DbPool,
    repository::{DevicePushTokenScope, RepositoryError},
    services::device_token_endpoint_outbox_dispatcher::PlatformPushOwnerActivity,
    worker::Clock,
};

/// Adapts the platform's database and clock to the shared Wire2 gateway.
#[derive(Clone, Debug)]
pub struct PlatformSessionAuthenticator(SharedAuthenticator);

impl PlatformSessionAuthenticator {
    /// Uses the same authority database and clock as the platform issuer.
    pub fn new(pool: DbPool, secret: &[u8; 32], clock: Arc<dyn Clock>) -> Self {
        Self(SharedAuthenticator::new(pool, secret, move || clock.now()))
    }

    /// Installs the gateway's host mapping on the shared verifier.
    pub(super) fn with_application_policy(
        &self,
        policy: Option<Arc<Wire2EnvelopePolicy>>,
    ) -> SharedAuthenticator {
        self.0.with_application_policy(policy)
    }

    /// Shares the verifier with the online authorization sweep.
    pub(in crate::messaging) fn shared(&self) -> SharedAuthenticator {
        self.0.clone()
    }
}

#[async_trait::async_trait]
impl PlatformPushOwnerActivity for PlatformSessionAuthenticator {
    /// Rechecks the host account's device session before delivering an external push.
    async fn is_active(&self, scope: &DevicePushTokenScope) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.0
            .has_active_push_owner(
                scope.tenant_id,
                scope.app_id,
                scope.user_id,
                scope.device_id,
            )
            .await
            .map_err(|status| RepositoryError::Connection(status.safe_message))
    }
}

impl SessionAuthenticator for PlatformSessionAuthenticator {
    fn verify_access_token<'a>(&'a self, token: &'a str) -> AuthFuture<'a, AuthenticatedIdentity> {
        self.0.verify_access_token(token)
    }

    fn verify_application_binding(
        &self,
        app_ref: &str,
        identity: &AuthenticatedIdentity,
        envelope_v2: bool,
    ) -> Result<(), Status> {
        self.0
            .verify_application_binding(app_ref, identity, envelope_v2)
    }

    fn revalidate<'a>(&'a self, identity: &'a AuthenticatedIdentity) -> AuthFuture<'a, ()> {
        self.0.revalidate(identity)
    }

    fn verify_platform_rotation<'a>(
        &'a self,
        bound: &'a AuthenticatedIdentity,
        candidate: &'a AuthenticatedIdentity,
    ) -> AuthFuture<'a, ()> {
        self.0.verify_platform_rotation(bound, candidate)
    }
}
