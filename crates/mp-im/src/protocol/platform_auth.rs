//! Platform IM credential verification backed by the migrated OAuth authority.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use diesel::{
    r2d2::{ConnectionManager, Pool},
    PgConnection,
};
use im_protocol::server::session_auth::{
    AuthFuture, AuthenticatedIdentity, PlatformChannelBinding, SessionAuthenticator,
};
use im_protocol::wire2::{auth::credentials_rejected, control::Status};
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{auth_unavailable, Wire2EnvelopePolicy};

mod postgres;
use postgres::{PlatformWire2DeviceAuthority, PlatformWire2SessionProbe};

type PgPool = Pool<ConnectionManager<PgConnection>>;

pub const IM_AUDIENCE: &str = "mp-im";
pub const IM_JWT_TYPE: &str = "mp-im+jwt";
pub const DEFAULT_IM_CREDENTIAL_TTL: i64 = 900;

/// The signed IM identity and exact underlying platform session, independent of core login JWTs.
#[derive(Debug, Serialize, Deserialize)]
pub struct PlatformImClaims {
    pub aud: String,
    pub sub: String,
    pub tenant_id: Uuid,
    pub host_app_id: Uuid,
    pub device_key_id: Uuid,
    pub app_id: i64,
    pub device_id: i64,
    pub noise_key_hash: [u8; 32],
    pub auth_session_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_auth_session_id: Option<Uuid>,
    pub jti: Uuid,
    pub iat: i64,
    pub exp: i64,
}

/// Exact authorization identity already bound to the Wire2 connection.
pub struct PlatformSessionScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: Uuid,
}

impl PlatformSessionScope {
    /// Validates the numeric protocol scope before contacting storage.
    fn is_valid(&self) -> bool {
        self.app_id > 0
            && self.user_id > 0
            && self.device_id > 0
            && self.protocol_session_id > 0
            && !self.auth_session_id.is_nil()
    }
}

/// Parses the exact authority referenced by a verified identity.
fn scope_of(identity: &AuthenticatedIdentity) -> Option<PlatformSessionScope> {
    Some(PlatformSessionScope {
        tenant_id: Uuid::parse_str(&identity.tenant_id).ok()?,
        app_id: identity.app_id,
        user_id: identity.user_id,
        device_id: identity.device_id,
        protocol_session_id: identity.session_id,
        auth_session_id: Uuid::parse_str(&identity.auth_session_id).ok()?,
    })
}

/// Validates the JWT signature, audience, type and signed claim bounds against the supplied clock.
fn decode_platform_im_claims(
    token: &str,
    key: &DecodingKey,
    now: i64,
) -> Result<PlatformImClaims, Status> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_audience(&[IM_AUDIENCE]);
    // The gateway validates the token against its injected UTC clock with no expiry grace.
    validation.validate_exp = false;
    let data =
        decode::<PlatformImClaims>(token, key, &validation).map_err(|_| credentials_rejected())?;
    if data.header.typ.as_deref() != Some(IM_JWT_TYPE) {
        return Err(credentials_rejected());
    }
    let claims = data.claims;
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
    Ok(claims)
}

/// Validates independently signed IM JWTs and checks their live platform sessions.
#[derive(Clone)]
pub struct PlatformSessionAuthenticator {
    pool: PgPool,
    decoding_key: Arc<DecodingKey>,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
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
    pub async fn inactive_online_positions(
        &self,
        identities: Vec<AuthenticatedIdentity>,
    ) -> Result<Vec<usize>, Status> {
        let now = (self.clock)();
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
                if identity.session_expires_at_us <= now.timestamp_micros() || !scope.is_valid() {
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
                    .map_err(|_| auth_unavailable())?;
                for (tenant_id, probes) in groups {
                    let positions = postgres::read_inactive_platform_wire2_sessions(
                        &mut conn, tenant_id, &probes, now,
                    )
                    .map_err(|_| auth_unavailable())?;
                    inactive.extend(positions.into_iter().map(|slot| slot as usize));
                }
            }
            Ok(inactive)
        });
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .map_err(|_| auth_unavailable())?
            .map_err(|_| auth_unavailable())?
    }

    /// Installs the same signing secret and authoritative store used by the OAuth issuer.
    pub fn new(
        pool: PgPool,
        secret: &[u8; 32],
        clock: impl Fn() -> DateTime<Utc> + Send + Sync + 'static,
    ) -> Self {
        Self {
            pool,
            decoding_key: Arc::new(DecodingKey::from_secret(secret)),
            clock: Arc::new(clock),
            application_policy: None,
        }
    }

    /// Shares the platform database with services that persist the verified session's state.
    pub fn postgres_pool(&self) -> &PgPool {
        &self.pool
    }

    /// Shares the verifier with the exact host scopes configured for one Wire2 gateway.
    pub fn with_application_policy(&self, policy: Option<Arc<Wire2EnvelopePolicy>>) -> Self {
        Self {
            application_policy: policy,
            ..self.clone()
        }
    }

    /// Verifies the signature, audience, signed Noise binding and current device authority.
    async fn verify(&self, token: &str) -> Result<AuthenticatedIdentity, Status> {
        let claims =
            decode_platform_im_claims(token, &self.decoding_key, (self.clock)().timestamp())?;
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

    /// Checks the exact live authorization used by an already authenticated RPC.
    pub async fn check_scoped_authority(
        &self,
        scope: PlatformSessionScope,
        device_session_id: Option<Uuid>,
        expires_at_us: i64,
    ) -> Result<(), Status> {
        self.read_scoped_authority(scope, device_session_id, expires_at_us)
            .await
            .map(|_| ())
    }

    /// Checks whether a registered device remains active for push delivery.
    pub async fn has_active_push_owner(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Result<bool, Status> {
        let now = (self.clock)();
        let pool = self.pool.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get_timeout(Duration::from_secs(1))
                .map_err(|_| auth_unavailable())?;
            postgres::has_active_platform_push_owner(
                &mut conn, tenant_id, app_id, user_id, device_id, now,
            )
            .map_err(|_| auth_unavailable())
        });
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .map_err(|_| auth_unavailable())?
            .map_err(|_| auth_unavailable())?
    }

    /// Revalidates the channel authority at the point where a platform RPC uses it.
    async fn read_scoped_authority(
        &self,
        scope: PlatformSessionScope,
        device_session_id: Option<uuid::Uuid>,
        expires_at_us: i64,
    ) -> Result<PlatformWire2DeviceAuthority, Status> {
        let now = (self.clock)();
        if expires_at_us <= now.timestamp_micros() {
            return Err(credentials_rejected());
        }
        if !scope.is_valid() {
            return Err(credentials_rejected());
        }
        let pool = self.pool.clone();
        let task = tokio::task::spawn_blocking(move || {
            let mut conn = pool
                .get_timeout(Duration::from_secs(1))
                .map_err(|_| auth_unavailable())?;
            postgres::read_platform_wire2_authority(&mut conn, &scope, device_session_id, now)
                .map_err(|_| auth_unavailable())
        });
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .map_err(|_| auth_unavailable())?
            .map_err(|_| auth_unavailable())??
            .ok_or_else(credentials_rejected)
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
            let now = (self.clock)();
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
                    .map_err(|_| auth_unavailable())?;
                postgres::can_rotate_wire2_user_session(
                    &mut conn,
                    &next,
                    previous.auth_session_id,
                    old_device,
                    next_device,
                    now,
                )
                .map_err(|_| auth_unavailable())
            });
            let allowed = tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .map_err(|_| auth_unavailable())?
                .map_err(|_| auth_unavailable())??;
            if allowed {
                Ok(())
            } else {
                Err(credentials_rejected())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::wire2::control::error_code;
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};

    /// A correctly signed credential expires at its exact deadline, independent of wall time.
    #[test]
    fn should_expire_the_signed_im_credential_at_the_gateway_clock_deadline() {
        let key = [14; 32];
        let mut header = Header::new(Algorithm::HS256);
        header.typ = Some(IM_JWT_TYPE.into());
        let claims = PlatformImClaims {
            aud: IM_AUDIENCE.into(),
            sub: "42".into(),
            tenant_id: Uuid::new_v4(),
            host_app_id: Uuid::new_v4(),
            device_key_id: Uuid::new_v4(),
            app_id: 3,
            device_id: 5,
            noise_key_hash: [17; 32],
            auth_session_id: Uuid::new_v4(),
            device_auth_session_id: None,
            jti: Uuid::new_v4(),
            iat: 100,
            exp: 150,
        };
        let token = encode(&header, &claims, &EncodingKey::from_secret(&key)).unwrap();
        let decoding = DecodingKey::from_secret(&key);
        assert_eq!(
            decode_platform_im_claims(&token, &decoding, 149)
                .unwrap()
                .auth_session_id,
            claims.auth_session_id,
        );
        assert_eq!(
            decode_platform_im_claims(&token, &decoding, 150)
                .unwrap_err()
                .code,
            error_code::AUTH_REQUIRED,
        );
    }
}
