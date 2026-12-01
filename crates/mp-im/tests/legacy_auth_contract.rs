#![cfg(feature = "server")]

use std::sync::Arc;

use im_protocol::server::session_auth::{AuthenticatedIdentity, SessionAuthenticator};
use im_protocol::server::ServerKeyManager;
use im_protocol::wire2::control::error_code;
use im_protocol::wire2::ServerKeySet;
use mp_im::protocol::auth_scope::AuthSessionScope;
use mp_im::protocol::legacy_auth::{
    LegacyAuthorityError, LegacySessionAuthenticator, LegacySessionAuthority,
};
use mp_im::protocol::{Wire2EnvelopeHost, Wire2Gateway};
use uuid::Uuid;

struct Authority {
    scope: AuthSessionScope,
}

#[async_trait::async_trait]
impl LegacySessionAuthority for Authority {
    /// Simulates the host authority without relying on a platform server.
    async fn verify(
        &self,
        access_token: &str,
    ) -> Result<AuthenticatedIdentity, LegacyAuthorityError> {
        match access_token {
            "valid-fixture" => Ok(AuthenticatedIdentity {
                tenant_id: self.scope.tenant_id.to_string(),
                app_id: self.scope.app_id,
                user_id: self.scope.user_id,
                device_id: self.scope.device_id,
                session_id: self.scope.protocol_session_id,
                auth_session_id: self.scope.auth_session_id.to_string(),
                platform_binding: None,
                account_ref: "acct_12".into(),
                session_expires_at_us: 2_000_000_000_000_000,
            }),
            "unavailable-fixture" => Err(LegacyAuthorityError::Unavailable),
            _ => Err(LegacyAuthorityError::Rejected),
        }
    }

    /// Accepts only the original active session coordinates.
    async fn revalidate(&self, scope: &AuthSessionScope) -> Result<(), LegacyAuthorityError> {
        if scope == &self.scope {
            Ok(())
        } else {
            Err(LegacyAuthorityError::Rejected)
        }
    }
}

/// The portable gateway verifies and rechecks one exact session over the host's authority.
#[tokio::test]
async fn should_verify_a_legacy_credential_and_revalidate_only_the_bound_session() {
    let scope = AuthSessionScope {
        tenant_id: Uuid::from_u128(7),
        app_id: 3,
        user_id: 12,
        device_id: 44,
        protocol_session_id: 55,
        auth_session_id: Uuid::from_u128(9),
    };
    let mut gateway = Wire2Gateway::default();
    let keys = ServerKeyManager::new(ServerKeySet::single_active([0x4c; 32], 1));
    gateway
        .install_envelope_policy(
            &[Wire2EnvelopeHost {
                app_ref: "legacy-fixture".into(),
                app_id: scope.app_id,
                tenant_id: scope.tenant_id,
            }],
            &keys,
        )
        .unwrap();
    let mut selected = None;
    gateway.session_auth(|policy| {
        let verifier = Arc::new(LegacySessionAuthenticator::new(
            Some(Arc::new(Authority { scope })),
            policy,
        ));
        selected = Some(Arc::clone(&verifier));
        verifier
    });
    let verifier = selected.unwrap();
    let mut identity = verifier.verify_access_token("valid-fixture").await.unwrap();
    verifier
        .verify_application_binding("legacy-fixture", &identity, true)
        .unwrap();
    let error = verifier
        .verify_application_binding("another-fixture", &identity, true)
        .unwrap_err();
    assert_eq!(error.code, error_code::AUTH_REQUIRED);
    verifier.revalidate(&identity).await.unwrap();

    identity.auth_session_id = Uuid::from_u128(10).to_string();
    let error = verifier.revalidate(&identity).await.unwrap_err();
    assert_eq!(error.code, error_code::AUTH_REQUIRED);
    assert_eq!(
        error.safe_message,
        im_protocol::wire2::auth::CREDENTIALS_REJECTED
    );

    let error = verifier
        .verify_access_token("unavailable-fixture")
        .await
        .unwrap_err();
    assert_eq!(error.code, error_code::UNAVAILABLE);
    assert!(error.retryable);
}
