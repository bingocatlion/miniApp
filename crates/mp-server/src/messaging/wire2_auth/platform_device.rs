//! Verifies platform IM credentials against the shared OAuth authority.

use std::{sync::Arc, time::Duration};

use im_protocol::server::session_auth::{
    AuthFuture, AuthenticatedIdentity, PlatformChannelBinding, SessionAuthenticator,
};
use im_protocol::wire2::{auth::credentials_rejected, control::Status};
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};

use crate::repository::diesel_impl::device_session::PlatformWire2SessionProbe;
use crate::{
    db::DbPool,
    repository::{
        diesel_impl::device_session::{DeviceSessionRepository, PlatformWire2DeviceAuthority},
        RepositoryError,
    },
    services::im_credentials::{
        PlatformImClaims, DEFAULT_IM_CREDENTIAL_TTL, IM_AUDIENCE, IM_JWT_TYPE,
    },
    worker::Clock,
};

use super::{auth_unavailable, scope_of, Wire2EnvelopePolicy};

/// Validates independently signed IM JWTs and checks their live platform sessions.
#[derive(Clone)]
pub struct PlatformSessionAuthenticator {
    pool: DbPool,
    decoding_key: Arc<DecodingKey>,
    clock: Arc<dyn Clock>,
    application_policy: Option<Arc<Wire2EnvelopePolicy>>,
}

impl std::fmt::Debug for PlatformSessionAuthenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformSessionAuthenticator")
            .finish_non_exhaustive()
    }
}

impl PlatformSessionAuthenticator {
    /// Rechecks a bounded group of live identities using one database checkout per batch.
    pub(in crate::messaging) async fn inactive_online_positions(
        &self,
        identities: Vec<AuthenticatedIdentity>,
    ) -> Result<Vec<usize>, RepositoryError> {
        let now = self.clock.now();
        let pool = self.pool.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut inactive = Vec::new();
            let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
            for (slot, identity) in identities.iter().enumerate() {
                let (Some(scope), Some(binding)) = (scope_of(identity), identity.platform_binding)
                else {
                    inactive.push(slot);
                    continue;
                };
                if identity.session_expires_at_us <= now.timestamp_micros()
                    || scope.validate().is_err()
                {
                    inactive.push(slot);
                    continue;
                }
                groups
                    .entry(scope.tenant_id)
                    .or_default()
                    .push(PlatformWire2SessionProbe {
                        slot: slot as i32,
                        session_id: scope.auth_session_id,
                        device_session_id: binding.device_auth_session_id,
                        app_id: scope.app_id,
                        user_id: scope.user_id,
                        device_id: scope.device_id,
                    });
            }
            if !groups.is_empty() {
                let mut conn = pool
                    .get_timeout(Duration::from_secs(1))
                    .map_err(RepositoryError::from)?;
                for (tenant_id, probes) in groups {
                    let positions = DeviceSessionRepository::read_inactive_platform_wire2_sessions(
                        &mut conn, tenant_id, &probes, now,
                    )?;
                    inactive.extend(positions.into_iter().map(|slot| slot as usize));
                }
            }
            Ok(inactive)
        });
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .map_err(|_| RepositoryError::Connection("online IM authority timeout".into()))?
            .map_err(|_| RepositoryError::Internal("online IM authority task failed".into()))?
    }

    /// Installs the same signing secret and authoritative store used by the OAuth issuer.
    pub fn new(pool: DbPool, secret: &[u8; 32], clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            decoding_key: Arc::new(DecodingKey::from_secret(secret)),
            clock,
            application_policy: None,
        }
    }

    /// Shares the verifier with the exact host scopes configured for one Wire2 gateway.
    pub(super) fn with_application_policy(&self, policy: Option<Arc<Wire2EnvelopePolicy>>) -> Self {
        Self {
            application_policy: policy,
            ..self.clone()
        }
    }

    /// Verifies the signature, audience, signed Noise binding and current device authority.
    async fn verify(&self, token: &str) -> Result<AuthenticatedIdentity, Status> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_audience(&[IM_AUDIENCE]);
        // The gateway validates the token against its injected UTC clock with no expiry grace.
        validation.validate_exp = false;
        let data = decode::<PlatformImClaims>(token, &self.decoding_key, &validation)
            .map_err(|_| credentials_rejected())?;
        if data.header.typ.as_deref() != Some(IM_JWT_TYPE) {
            return Err(credentials_rejected());
        }
        let claims = data.claims;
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

    /// Bounds the database check and maps failures to the retryable Wire2 status.
    async fn read_authority(
        &self,
        identity: &AuthenticatedIdentity,
    ) -> Result<PlatformWire2DeviceAuthority, Status> {
        let scope = scope_of(identity).ok_or_else(credentials_rejected)?;
        let binding = identity.platform_binding.ok_or_else(credentials_rejected)?;
        self.read_scoped_authority(
            scope,
            binding.device_auth_session_id,
            identity.session_expires_at_us,
        )
        .await
    }

    /// Revalidates the channel authority at the point where a platform RPC uses it.
    pub(in crate::messaging) async fn read_scoped_authority(
        &self,
        scope: crate::repository::AuthSessionScope,
        device_session_id: Option<uuid::Uuid>,
        expires_at_us: i64,
    ) -> Result<PlatformWire2DeviceAuthority, Status> {
        let now = self.clock.now();
        if expires_at_us <= now.timestamp_micros() {
            return Err(credentials_rejected());
        }
        scope.validate().map_err(|_| credentials_rejected())?;
        let pool = self.pool.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get_timeout(Duration::from_secs(1))
                .map_err(RepositoryError::from)?;
            DeviceSessionRepository::read_platform_wire2_authority(
                &mut conn,
                &scope,
                device_session_id,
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

#[async_trait::async_trait]
impl crate::services::device_token_endpoint_outbox_dispatcher::PlatformPushOwnerActivity
    for PlatformSessionAuthenticator
{
    /// Rechecks the host account's device session in the platform identity store.
    async fn is_active(
        &self,
        scope: &crate::repository::DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let now = self.clock.now();
        let pool = self.pool.clone();
        let scope = scope.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get_timeout(Duration::from_secs(1))?;
            DeviceSessionRepository::has_active_platform_push_owner(&mut conn, &scope, now)
        });
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .map_err(|_| {
                RepositoryError::Connection("platform push owner lookup timed out".into())
            })?
            .map_err(|_| RepositoryError::Internal("platform push owner lookup failed".into()))?
    }
}

impl SessionAuthenticator for PlatformSessionAuthenticator {
    /// Verifies only independently issued platform IM tokens on a configured gateway.
    fn verify_access_token<'a>(&'a self, token: &'a str) -> AuthFuture<'a, AuthenticatedIdentity> {
        Box::pin(self.verify(token))
    }

    /// Validates the host scope even if the client omitted the envelope capability.
    fn verify_application_binding(
        &self,
        app_ref: &str,
        identity: &AuthenticatedIdentity,
        _envelope_v2: bool,
    ) -> Result<(), Status> {
        self.application_policy
            .as_ref()
            .filter(|policy| policy.matches_identity(app_ref, identity))
            .map(|_| ())
            .ok_or_else(credentials_rejected)
    }

    /// Revalidates the exact platform authorization held by a detached connection.
    fn revalidate<'a>(&'a self, identity: &'a AuthenticatedIdentity) -> AuthFuture<'a, ()> {
        Box::pin(async move { self.read_authority(identity).await.map(|_| ()) })
    }

    /// Allows a new bearer only for the same live OAuth client, device and Noise key.
    fn verify_platform_rotation<'a>(
        &'a self,
        bound: &'a AuthenticatedIdentity,
        candidate: &'a AuthenticatedIdentity,
    ) -> AuthFuture<'a, ()> {
        Box::pin(async move {
            let previous = scope_of(bound).ok_or_else(credentials_rejected)?;
            let next = scope_of(candidate).ok_or_else(credentials_rejected)?;
            let (Some(old_binding), Some(next_binding)) =
                (bound.platform_binding, candidate.platform_binding)
            else {
                return Err(credentials_rejected());
            };
            let (Some(old_device), Some(next_device)) = (
                old_binding.device_auth_session_id,
                next_binding.device_auth_session_id,
            ) else {
                return Err(credentials_rejected());
            };
            let now = self.clock.now();
            if old_binding.noise_key_hash != next_binding.noise_key_hash
                || bound.session_expires_at_us <= now.timestamp_micros()
                || candidate.session_expires_at_us <= now.timestamp_micros()
            {
                return Err(credentials_rejected());
            }
            let pool = self.pool.clone();
            let task = tokio::task::spawn_blocking(move || {
                let mut conn = pool
                    .get_timeout(Duration::from_secs(1))
                    .map_err(RepositoryError::from)?;
                DeviceSessionRepository::can_rotate_wire2_user_session(
                    &mut conn,
                    &next,
                    previous.auth_session_id,
                    old_device,
                    next_device,
                    now,
                )
            });
            let allowed = tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .map_err(|_| auth_unavailable())?
                .map_err(|_| auth_unavailable())?
                .map_err(|_| auth_unavailable())?;
            if allowed {
                Ok(())
            } else {
                Err(credentials_rejected())
            }
        })
    }
}
