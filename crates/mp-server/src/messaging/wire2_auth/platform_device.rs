//! Verifies platform IM credentials against the shared OAuth authority.

use std::{sync::Arc, time::Duration};

use im_protocol::server::session_auth::{AuthenticatedIdentity, PlatformChannelBinding};
use im_protocol::wire2::{auth::credentials_rejected, control::Status};
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};

use crate::{
    db::DbPool,
    repository::{
        diesel_impl::device_session::{DeviceSessionRepository, PlatformWire2DeviceAuthority},
        RepositoryError,
    },
    services::im_credentials::{PlatformImClaims, DEFAULT_IM_CREDENTIAL_TTL, IM_AUDIENCE},
    worker::Clock,
};

use super::{auth_unavailable, scope_of};

/// Validates independently signed IM JWTs and checks their live platform sessions.
pub struct PlatformSessionAuthenticator {
    pool: DbPool,
    decoding_key: DecodingKey,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for PlatformSessionAuthenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformSessionAuthenticator")
            .finish_non_exhaustive()
    }
}

impl PlatformSessionAuthenticator {
    /// Installs the same signing secret and authoritative store used by the OAuth issuer.
    pub fn new(pool: DbPool, secret: &[u8; 32], clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            decoding_key: DecodingKey::from_secret(secret),
            clock,
        }
    }

    /// Verifies the signature, audience, signed Noise binding and current device authority.
    pub(super) async fn verify(&self, token: &str) -> Result<AuthenticatedIdentity, Status> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_audience(&[IM_AUDIENCE]);
        // The gateway validates the token against its injected UTC clock with no expiry grace.
        validation.validate_exp = false;
        let claims = decode::<PlatformImClaims>(token, &self.decoding_key, &validation)
            .map_err(|_| credentials_rejected())?
            .claims;
        let now = self.clock.now().timestamp();
        if claims.exp <= now
            || claims.iat > now.saturating_add(5)
            || claims.exp <= claims.iat
            || claims.exp.saturating_sub(claims.iat) > DEFAULT_IM_CREDENTIAL_TTL
            || claims.jti.is_nil()
            || claims.auth_session_id.is_nil()
            || claims
                .device_auth_session_id
                .is_some_and(|id| id.is_nil() || id == claims.auth_session_id)
            || claims.tenant_id.is_nil()
            || claims.host_app_id.is_nil()
            || claims.device_key_id.is_nil()
            || claims.app_id <= 0
            || claims.device_id <= 0
        {
            return Err(credentials_rejected());
        }
        let user_id = claims
            .sub
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(credentials_rejected)?;
        let mut session_bytes = [0; 8];
        session_bytes.copy_from_slice(&claims.auth_session_id.as_bytes()[8..]);
        let session_id = (i64::from_be_bytes(session_bytes) & i64::MAX).max(1);
        let mut identity = AuthenticatedIdentity {
            user_id,
            device_id: claims.device_id,
            platform_binding: Some(PlatformChannelBinding {
                noise_key_hash: claims.noise_key_hash,
                device_auth_session_id: claims.device_auth_session_id,
            }),
            session_id,
            app_id: claims.app_id,
            auth_session_id: claims.auth_session_id.to_string(),
            tenant_id: claims.tenant_id.to_string(),
            account_ref: format!("acct_{user_id}"),
            session_expires_at_us: claims.exp.saturating_mul(1_000_000),
        };
        let authority = self.read_authority(&identity).await?;
        if authority.host_app_id != claims.host_app_id
            || authority.device_key_id != claims.device_key_id
        {
            return Err(credentials_rejected());
        }
        identity.session_expires_at_us = identity
            .session_expires_at_us
            .min(authority.expires_at.timestamp_micros());
        Ok(identity)
    }

    /// Revalidates the exact authorization scope before a detached connection resumes.
    pub(super) async fn revalidate(&self, identity: &AuthenticatedIdentity) -> Result<(), Status> {
        self.read_authority(identity).await.map(|_| ())
    }

    /// Bounds the database check and maps failures to the retryable Wire2 status.
    async fn read_authority(
        &self,
        identity: &AuthenticatedIdentity,
    ) -> Result<PlatformWire2DeviceAuthority, Status> {
        let now = self.clock.now();
        if identity.session_expires_at_us <= now.timestamp_micros() {
            return Err(credentials_rejected());
        }
        let scope = scope_of(identity).ok_or_else(credentials_rejected)?;
        scope.validate().map_err(|_| credentials_rejected())?;
        let binding = identity.platform_binding.ok_or_else(credentials_rejected)?;
        let pool = self.pool.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get_timeout(Duration::from_secs(1))
                .map_err(RepositoryError::from)?;
            DeviceSessionRepository::read_platform_wire2_authority(
                &mut conn,
                &scope,
                binding.device_auth_session_id,
                now,
            )
        });
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .map_err(|_| auth_unavailable())?
            .map_err(|_| auth_unavailable())?
            .map_err(|_| auth_unavailable())?
            .ok_or_else(credentials_rejected)
    }
}
