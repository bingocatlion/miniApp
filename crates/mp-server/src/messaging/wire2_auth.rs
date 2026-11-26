//! Backend wire2 session authentication glue (ADR-0019, wire2-spec §11/§14).
//!
//! * [`BackendSessionAuthenticator`] verifies the access token carried in msg3 `ClientAuth` (or a
//!   `wire.Authenticate` REQUEST) with the gateway [`AuthService`] — JWT signature/expiry plus the durable,
//!   revocable authorization session — and re-validates resumed identities against the same store.
//! * [`Wire2Gateway`] owns one `Wire2SessionAuth` per `ProtocolServer`. Nodes with the IM PostgreSQL pool
//!   share detached envelope v2 sessions.
//!
//! The device ↔ Noise static key binding, the PENDING_AUTH allowlist and resume rules are enforced by
//! `im_protocol::server::session_auth` / `im_protocol::wire2` (one implementation for every server role).

use crate::repository::AuthSessionScope;
use crate::services::AuthService;
use im_protocol::server::session_auth::{
    AuthFuture, AuthenticatedIdentity, SessionAuthenticator, Wire2SessionAuth,
};
use im_protocol::wire2::auth::credentials_rejected;
use im_protocol::wire2::control::{error_code, Status};
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

#[cfg(all(feature = "im", feature = "diesel-backend"))]
pub(super) mod postgres_resume;

/// Verifies gateway JWTs for wire2 channels.
pub struct BackendSessionAuthenticator {
    auth_service: Option<Arc<AuthService>>,
}

impl BackendSessionAuthenticator {
    /// Authenticator over the gateway auth service (`None` rejects every credential, fail closed).
    pub fn new(auth_service: Option<Arc<AuthService>>) -> Self {
        Self { auth_service }
    }
}

/// Status for an auth store outage (retryable; never the internal cause).
fn auth_unavailable() -> Status {
    Status {
        code: error_code::UNAVAILABLE,
        safe_message: "AUTH_SESSION_SERVICE_UNAVAILABLE".to_string(),
        retryable: true,
        retry_after_ms: 1_000,
        ..Default::default()
    }
}

/// Identity of verified claims (`None` when a claim is malformed).
pub fn identity_from_claims(
    claims: &crate::services::auth::Claims,
) -> Option<AuthenticatedIdentity> {
    let user_id = claims.sub.parse::<i64>().ok().filter(|id| *id > 0)?;
    Uuid::parse_str(&claims.auth_session_id)
        .ok()
        .filter(|id| !id.is_nil())?;
    Some(AuthenticatedIdentity {
        user_id,
        device_id: claims.device_id,
        session_id: claims.protocol_session_id,
        app_id: claims.app_id,
        auth_session_id: claims.auth_session_id.clone(),
        tenant_id: claims.tenant_id.clone(),
        account_ref: format!("acct_{user_id}"),
        session_expires_at_us: claims.exp.saturating_mul(1_000_000),
    })
}

/// Authorization session scope of an identity (`None` when ids are malformed).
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

/// Extracts the scope bound by the server on a negotiated v2 connection.
#[cfg(all(feature = "im", feature = "diesel-backend"))]
pub(super) fn envelope_scope_of_connection(
    context: &im_protocol::server::ConnectionContext,
) -> Option<AuthSessionScope> {
    if !context.message_envelope_v2() {
        return None;
    }
    Some(AuthSessionScope {
        tenant_id: Uuid::parse_str(context.tenant_id.as_deref()?).ok()?,
        app_id: context.app_id?,
        user_id: context.user_id?,
        device_id: context.device_id,
        protocol_session_id: context.session_id,
        auth_session_id: Uuid::parse_str(context.auth_session_id.as_deref()?).ok()?,
    })
}

impl SessionAuthenticator for BackendSessionAuthenticator {
    fn verify_access_token<'a>(
        &'a self,
        access_token: &'a str,
    ) -> AuthFuture<'a, AuthenticatedIdentity> {
        Box::pin(async move {
            let Some(auth_service) = &self.auth_service else {
                tracing::warn!(
                    "wire2 credential presented before the gateway auth service was initialized"
                );
                return Err(auth_unavailable());
            };
            match auth_service
                .validate_active_access_token(access_token)
                .await
            {
                Ok(claims) => identity_from_claims(&claims).ok_or_else(credentials_rejected),
                Err(crate::errors::ErrorCode::ServiceUnavailable) => Err(auth_unavailable()),
                Err(error) => {
                    tracing::debug!("wire2 access token rejected: {:?}", error);
                    Err(credentials_rejected())
                }
            }
        })
    }

    fn revalidate<'a>(&'a self, identity: &'a AuthenticatedIdentity) -> AuthFuture<'a, ()> {
        Box::pin(async move {
            let (Some(auth_service), Some(scope)) = (&self.auth_service, scope_of(identity)) else {
                return Err(credentials_rejected());
            };
            match auth_service.validate_active_scope(&scope).await {
                Ok(()) => Ok(()),
                Err(crate::errors::ErrorCode::ServiceUnavailable) => Err(auth_unavailable()),
                Err(_) => Err(credentials_rejected()),
            }
        })
    }
}

/// Per-`ProtocolServer` wire2 authentication state (lazily bound to the gateway auth service).
#[derive(Default)]
pub struct Wire2Gateway {
    auth: OnceLock<Arc<Wire2SessionAuth>>,
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    shared_resume: Option<Arc<postgres_resume::PostgresResumeStore>>,
}

impl Wire2Gateway {
    /// Configures shared v2 resume before the gateway starts handling sockets.
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    pub(super) fn set_resume_pool(&mut self, pool: crate::db::DbPool) {
        self.shared_resume = Some(Arc::new(postgres_resume::PostgresResumeStore(pool)));
    }

    /// The shared orchestrator, created on first use with `auth_service`.
    pub fn session_auth(&self, auth_service: Option<Arc<AuthService>>) -> Arc<Wire2SessionAuth> {
        Arc::clone(self.auth.get_or_init(|| {
            let auth =
                Wire2SessionAuth::new(Arc::new(BackendSessionAuthenticator::new(auth_service)));
            #[cfg(all(feature = "im", feature = "diesel-backend"))]
            let auth = if let Some(store) = &self.shared_resume {
                auth.with_shared_resume(store.clone())
            } else {
                auth
            };
            Arc::new(auth)
        }))
    }
}

impl std::fmt::Debug for Wire2Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wire2Gateway")
            .field("initialized", &self.auth.get().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::auth::Claims;

    fn claims(sub: &str, auth_session_id: &str) -> Claims {
        Claims {
            sub: sub.to_string(),
            tenant_id: Uuid::from_u128(7).to_string(),
            app_id: 3,
            device_id: 44,
            protocol_session_id: 55,
            auth_session_id: auth_session_id.to_string(),
            exp: 2_000_000_000,
            iat: 1,
            token_type: "access".to_string(),
        }
    }

    #[test]
    fn claims_map_to_an_identity_and_back_to_the_scope() {
        let session = Uuid::from_u128(9).to_string();
        let identity = identity_from_claims(&claims("12", &session)).expect("valid claims");
        assert_eq!(
            (
                identity.user_id,
                identity.device_id,
                identity.session_id,
                identity.app_id
            ),
            (12, 44, 55, 3)
        );
        assert_eq!(identity.account_ref, "acct_12");
        assert_eq!(identity.session_expires_at_us, 2_000_000_000_000_000);
        let scope = scope_of(&identity).unwrap();
        assert_eq!(
            (scope.user_id, scope.device_id, scope.protocol_session_id),
            (12, 44, 55)
        );
    }

    #[test]
    fn malformed_claims_never_become_identities() {
        let session = Uuid::from_u128(9).to_string();
        assert!(identity_from_claims(&claims("x", &session)).is_none());
        assert!(identity_from_claims(&claims("0", &session)).is_none());
        assert!(identity_from_claims(&claims("12", "not-a-uuid")).is_none());
        assert!(identity_from_claims(&claims("12", &Uuid::nil().to_string())).is_none());
        let mut bad = identity_from_claims(&claims("12", &session)).unwrap();
        bad.tenant_id = "nope".into();
        assert!(scope_of(&bad).is_none());
    }

    #[tokio::test]
    async fn without_an_auth_service_credentials_fail_closed() {
        let auth = BackendSessionAuthenticator::new(None);
        let status = auth.verify_access_token("anything").await.unwrap_err();
        assert_eq!(status.code, error_code::UNAVAILABLE);
        assert!(status.retryable);
        let identity =
            identity_from_claims(&claims("12", &Uuid::from_u128(9).to_string())).unwrap();
        assert!(auth.revalidate(&identity).await.is_err());
    }

    #[tokio::test]
    async fn invalid_tokens_are_rejected_without_internal_detail() {
        let auth = BackendSessionAuthenticator::new(Some(Arc::new(AuthService::new())));
        let status = auth.verify_access_token("not.a.jwt").await.unwrap_err();
        assert_eq!(status.code, error_code::AUTH_REQUIRED);
        assert_eq!(
            status.safe_message,
            im_protocol::wire2::auth::CREDENTIALS_REJECTED
        );
    }

    #[test]
    fn the_gateway_shares_one_orchestrator() {
        let gateway = Wire2Gateway::default();
        let a = gateway.session_auth(None);
        let b = gateway.session_auth(None);
        assert!(Arc::ptr_eq(&a, &b), "one resume store per node");
        assert!(format!("{gateway:?}").contains("true"));
    }
}
