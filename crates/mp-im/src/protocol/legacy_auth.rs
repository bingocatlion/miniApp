//! Wire2 session handling backed by a host's legacy credential authority.

use std::sync::Arc;

use im_protocol::server::session_auth::{AuthFuture, AuthenticatedIdentity, SessionAuthenticator};
use im_protocol::wire2::auth::credentials_rejected;
use im_protocol::wire2::control::Status;
use uuid::Uuid;

use super::{auth_scope::AuthSessionScope, auth_unavailable, Wire2EnvelopePolicy};

/// Failures returned by the host after checking a legacy credential or session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyAuthorityError {
    /// The credential or session authority is temporarily unavailable.
    Unavailable,
    /// The requested credential or session could not be verified.
    Rejected,
}

impl LegacyAuthorityError {
    /// Converts an authority decision into a safe Wire2 status.
    fn status(self) -> Status {
        match self {
            Self::Unavailable => auth_unavailable(),
            Self::Rejected => credentials_rejected(),
        }
    }
}

/// Supplies only verified identity and live session checks to the legacy Wire2 path.
#[async_trait::async_trait]
pub trait LegacySessionAuthority: Send + Sync {
    /// Verifies an access token against the host's active session authority.
    async fn verify(
        &self,
        access_token: &str,
    ) -> Result<AuthenticatedIdentity, LegacyAuthorityError>;

    /// Revalidates the same session after a reconnect or lifecycle check.
    async fn revalidate(&self, scope: &AuthSessionScope) -> Result<(), LegacyAuthorityError>;
}

/// Applies the Wire2 session contract to a host-provided legacy authority.
pub struct LegacySessionAuthenticator {
    authority: Option<Arc<dyn LegacySessionAuthority>>,
    policy: Option<Arc<Wire2EnvelopePolicy>>,
}

impl LegacySessionAuthenticator {
    /// Injects the host authority and the negotiated v2 application policy.
    pub fn new(
        authority: Option<Arc<dyn LegacySessionAuthority>>,
        policy: Option<Arc<Wire2EnvelopePolicy>>,
    ) -> Self {
        Self { authority, policy }
    }
}

/// Converts a verified identity back into the exact scope checked by the authority.
pub fn scope_of(identity: &AuthenticatedIdentity) -> Option<AuthSessionScope> {
    Some(AuthSessionScope {
        tenant_id: Uuid::parse_str(&identity.tenant_id).ok()?,
        app_id: identity.app_id,
        user_id: identity.user_id,
        device_id: identity.device_id,
        protocol_session_id: identity.session_id,
        auth_session_id: Uuid::parse_str(&identity.auth_session_id).ok()?,
    })
}

impl SessionAuthenticator for LegacySessionAuthenticator {
    /// Rejects requests received before the authority has been configured.
    fn verify_access_token<'a>(
        &'a self,
        access_token: &'a str,
    ) -> AuthFuture<'a, AuthenticatedIdentity> {
        Box::pin(async move {
            let Some(authority) = &self.authority else {
                tracing::warn!("Wire2 legacy credential received before authority initialization");
                return Err(auth_unavailable());
            };
            authority
                .verify(access_token)
                .await
                .map_err(LegacyAuthorityError::status)
        })
    }

    /// Applies the negotiated v2 application binding before accepting an identity.
    fn verify_application_binding(
        &self,
        app_ref: &str,
        identity: &AuthenticatedIdentity,
        envelope_v2: bool,
    ) -> Result<(), Status> {
        if envelope_v2
            && self
                .policy
                .as_ref()
                .is_some_and(|policy| !policy.matches_identity(app_ref, identity))
        {
            return Err(credentials_rejected());
        }
        Ok(())
    }

    /// Rechecks a legacy identity with the authority that owns its session.
    fn revalidate<'a>(&'a self, identity: &'a AuthenticatedIdentity) -> AuthFuture<'a, ()> {
        Box::pin(async move {
            if identity.platform_binding.is_some() {
                return Err(auth_unavailable());
            }
            let (Some(authority), Some(scope)) = (&self.authority, scope_of(identity)) else {
                return Err(credentials_rejected());
            };
            authority
                .revalidate(&scope)
                .await
                .map_err(LegacyAuthorityError::status)
        })
    }
}
