//! PostgreSQL manifest token lifecycle and pre-authentication lookup.

use std::num::NonZeroU16;

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use crate::{config::DistConfig, repository::RepositoryError};

use super::{device_key::DeviceScope, TenantTx};

/// A credential issued to the authenticated device and its exact expiry.
#[derive(Debug)]
pub struct IssuedManifestToken {
    pub token: OpaqueToken,
    pub expires_at: DateTime<Utc>,
}

/// Binding resolved from an active manifest credential before the tenant is known.
#[derive(Clone, Copy, Debug, Eq, PartialEq, QueryableByName)]
#[cfg_attr(feature = "redis-cache", derive(serde::Deserialize, serde::Serialize))]
pub struct ManifestTokenBinding {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    pub expires_at: DateTime<Utc>,
}

/// Authoritative states used by manifest token authentication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManifestTokenStatus {
    Active(ManifestTokenBinding),
    Missing,
    Expired,
    Revoked,
    DeviceRevoked,
    HostMismatch,
    HostSuspended,
}

/// Trusted request data obtained from the token, device, and tenant in one database snapshot.
pub struct ManifestAuthContext {
    pub binding: ManifestTokenBinding,
    pub tenant_domain: String,
    pub tenant_state: String,
    pub device_hash: [u8; 32],
    pub platform: Option<String>,
}

/// PostgreSQL persistence for manifest credentials.
pub struct ManifestTokenRepository;

/// A rotation could not authorize the presented device proof.
#[cfg(feature = "miniapp-distribution")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum ManifestRotationError {
    #[error("no active device in the host scope")]
    UnknownDevice,
    #[error("device proof is invalid")]
    InvalidProof,
    #[error(transparent)]
    Repository(#[from] RepositoryError),
}

#[cfg(feature = "miniapp-distribution")]
impl From<diesel::result::Error> for ManifestRotationError {
    /// Preserve the database error for failure classification within the server.
    fn from(value: diesel::result::Error) -> Self {
        Self::Repository(value.into())
    }
}

#[cfg(feature = "miniapp-distribution")]
#[derive(QueryableByName)]
struct RotationKey {
    #[diesel(sql_type = Nullable<Binary>)]
    public_key: Option<Vec<u8>>,
}

/// Provides the issued credential and the preceding hints to evict after commit.
#[cfg(feature = "miniapp-distribution")]
pub(crate) struct ManifestRotation {
    pub(crate) issued: IssuedManifestToken,
    #[cfg(feature = "redis-cache")]
    pub(crate) previous_digests: Vec<[u8; 32]>,
}

#[derive(QueryableByName)]
pub(crate) struct ManifestDigestRow {
    #[diesel(sql_type = Binary)]
    token_hash: Vec<u8>,
}

impl ManifestDigestRow {
    /// Validates the persisted SHA-256 width before constructing a cache identity.
    pub(crate) fn into_digest(self) -> Result<[u8; 32], RepositoryError> {
        self.token_hash
            .try_into()
            .map_err(|_| RepositoryError::Internal("invalid stored manifest digest length".into()))
    }
}

#[derive(QueryableByName)]
struct Issuance {
    #[diesel(sql_type = Nullable<Timestamptz>)]
    expires_at: Option<DateTime<Utc>>,
}

#[derive(QueryableByName)]
struct Lookup {
    #[diesel(embed)]
    binding: ManifestTokenBinding,
    #[diesel(sql_type = Text)]
    status: String,
}

impl Lookup {
    /// Decode only the closed set of status values defined by the PostgreSQL lookup.
    fn status(&self) -> Result<ManifestTokenStatus, RepositoryError> {
        Ok(match self.status.as_str() {
            "revoked" => ManifestTokenStatus::Revoked,
            "expired" => ManifestTokenStatus::Expired,
            "device_revoked" => ManifestTokenStatus::DeviceRevoked,
            "host_suspended" => ManifestTokenStatus::HostSuspended,
            "host_mismatch" => ManifestTokenStatus::HostMismatch,
            "active" => ManifestTokenStatus::Active(self.binding),
            _ => {
                return Err(RepositoryError::Internal(
                    "unexpected manifest token status".into(),
                ))
            }
        })
    }
}

#[derive(QueryableByName)]
struct ContextLookup {
    #[diesel(embed)]
    lookup: Lookup,
    #[diesel(embed)]
    context: RequestContext,
}

#[derive(QueryableByName)]
struct RequestContext {
    #[diesel(sql_type = Nullable<Text>)]
    tenant_domain: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    tenant_state: Option<String>,
    #[diesel(sql_type = Nullable<Binary>)]
    device_hash: Option<Vec<u8>>,
    #[diesel(sql_type = Nullable<Text>)]
    platform: Option<String>,
}

impl RequestContext {
    /// Converts the current database projection to trusted request context.
    fn bind(
        self,
        binding: ManifestTokenBinding,
    ) -> Result<Option<ManifestAuthContext>, RepositoryError> {
        let (Some(tenant_domain), Some(tenant_state), Some(device_hash)) =
            (self.tenant_domain, self.tenant_state, self.device_hash)
        else {
            return Ok(None);
        };
        let device_hash = device_hash
            .try_into()
            .map_err(|_| RepositoryError::Internal("invalid manifest device hash length".into()))?;
        Ok(Some(ManifestAuthContext {
            binding,
            tenant_domain,
            tenant_state,
            device_hash,
            platform: self.platform,
        }))
    }
}

impl ManifestTokenRepository {
    /// Resolve a single credential by digest before opening a tenant transaction.
    pub fn lookup(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<ManifestTokenStatus, RepositoryError> {
        let row = diesel::sql_query("SELECT * FROM mp_dist.lookup_manifest_token($1, $2)")
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .get_result::<Lookup>(conn)
            .optional()?;
        let status = match row {
            None => ManifestTokenStatus::Missing,
            Some(row) => row.status()?,
        };
        tracing::debug!(
            found = !matches!(status, ManifestTokenStatus::Missing),
            active = matches!(status, ManifestTokenStatus::Active(_)),
            "manifest token lookup"
        );
        Ok(status)
    }

    /// Resolve an authenticated request context without granting table access before RLS is known.
    pub fn lookup_context(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<Result<ManifestAuthContext, ManifestTokenStatus>, RepositoryError> {
        let row = diesel::sql_query("SELECT * FROM mp_dist.lookup_manifest_context($1, $2)")
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .get_result::<ContextLookup>(conn)
            .optional()?;
        let Some(row) = row else {
            return Ok(Err(ManifestTokenStatus::Missing));
        };
        let status = row.lookup.status()?;
        let ManifestTokenStatus::Active(binding) = status else {
            return Ok(Err(status));
        };
        Ok(row
            .context
            .bind(binding)?
            .ok_or(ManifestTokenStatus::HostMismatch))
    }

    /// Confirms a cached binding without resolving the identity twice on the active path.
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    pub(crate) fn confirm_context(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        binding: ManifestTokenBinding,
        now: DateTime<Utc>,
    ) -> Result<Option<ManifestAuthContext>, RepositoryError> {
        let row = diesel::sql_query(
            "SELECT * FROM mp_dist.confirm_manifest_context($1, $2, $3, $4, $5, $6)",
        )
        .bind::<Binary, _>(digest.as_slice())
        .bind::<SqlUuid, _>(binding.tenant_id)
        .bind::<SqlUuid, _>(binding.host_app_id)
        .bind::<SqlUuid, _>(binding.device_key_id)
        .bind::<Timestamptz, _>(binding.expires_at)
        .bind::<Timestamptz, _>(now)
        .get_result::<RequestContext>(conn)
        .optional()?;
        match row {
            Some(context) => context.bind(binding),
            None => Ok(None),
        }
    }

    /// Mark an active token as used at most once per minute across serving processes.
    pub fn mark_used(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        TenantTx::run(conn, tenant_id, |conn| {
            diesel::sql_query(
                "UPDATE mp_dist.manifest_token SET last_used_at = $3
                  WHERE tenant_id = $1 AND token_hash = $2 AND revoked_at IS NULL AND expires_at > $3
                    AND (last_used_at IS NULL OR last_used_at <= $3 - interval '60 seconds')",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
            Ok(())
        })
    }

    /// Revoke existing manifest credentials of the scoped host for revocation chain R8.
    pub fn revoke_for_host(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<usize, RepositoryError> {
        Self::revoke(conn, tenant_id, host_app_id, None, now)
    }

    /// Revoke credentials when the specified device is revoked or replaces its public key.
    pub fn revoke_for_device(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<usize, RepositoryError> {
        Self::revoke(conn, tenant_id, host_app_id, Some(device_key_id), now)
    }

    /// Preserve revocation timestamps and use the caller's transaction for device state changes.
    fn revoke(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        device_key_id: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<usize, RepositoryError> {
        let count = TenantTx::run(conn, tenant_id, |conn| {
            let count = diesel::sql_query(
                "UPDATE mp_dist.manifest_token SET revoked_at = $4
                  WHERE tenant_id = $1 AND host_app_id = $2
                    AND ($3::uuid IS NULL OR device_key_id = $3) AND revoked_at IS NULL",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<Nullable<SqlUuid>, _>(device_key_id)
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
            Ok(count)
        })?;
        tracing::debug!(%tenant_id, %host_app_id, ?device_key_id, count, "manifest tokens revoked");
        Ok(count)
    }

    /// Atomically issue a new token and shorten the previous token's remaining lifetime.
    pub fn rotate(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<IssuedManifestToken, RepositoryError> {
        Self::write_token(
            conn,
            DeviceScope {
                tenant_id,
                host_app_id,
            },
            device_key_id,
            now,
            DistConfig::MANIFEST_TOKEN_TTL_DAYS,
            Some(DistConfig::MANIFEST_TOKEN_OVERLAP_DAYS),
        )
    }

    /// Verify the current public key under the same locks that protect rotation.
    #[cfg(feature = "miniapp-distribution")]
    pub(crate) fn rotate_verified(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        now: DateTime<Utc>,
        ttl_days: NonZeroU16,
        overlap_days: u16,
        verify: impl FnOnce(&[u8; 32]) -> bool,
    ) -> Result<ManifestRotation, ManifestRotationError> {
        TenantTx::run_with(conn, scope.tenant_id, |conn| {
            let key = diesel::sql_query(
                "SELECT mp_dist.lock_manifest_rotation_device($1, $2, $3) AS public_key",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .get_result::<RotationKey>(conn)?
            .public_key
            .ok_or(ManifestRotationError::UnknownDevice)?;
            let key = key.try_into().map_err(|_| {
                RepositoryError::Internal("invalid manifest rotation key length".into())
            })?;
            if !verify(&key) {
                return Err(ManifestRotationError::InvalidProof);
            }
            #[cfg(feature = "redis-cache")]
            let previous_digests = Self::find_live_digests(conn, scope, device_key_id, now)?;
            let issued = Self::write_token(
                conn,
                scope,
                device_key_id,
                now,
                ttl_days,
                Some(overlap_days),
            )?;
            Ok(ManifestRotation {
                issued,
                #[cfg(feature = "redis-cache")]
                previous_digests,
            })
        })
    }

    /// Collects cache identities while the verified device is locked.
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    fn find_live_digests(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Vec<[u8; 32]>, RepositoryError> {
        diesel::sql_query(
            "SELECT token_hash FROM mp_dist.manifest_token
             WHERE tenant_id = $1 AND host_app_id = $2 AND device_key_id = $3
               AND revoked_at IS NULL AND expires_at > $4",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<SqlUuid, _>(scope.host_app_id)
        .bind::<SqlUuid, _>(device_key_id)
        .bind::<Timestamptz, _>(now)
        .load::<ManifestDigestRow>(conn)?
        .into_iter()
        .map(ManifestDigestRow::into_digest)
        .collect()
    }

    /// Issue a 30-day credential for an active device bound to the given host and tenant.
    /// When used inside device registration, return the token only after the outer transaction commits.
    pub fn issue(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        device_key_id: Uuid,
        issued_at: DateTime<Utc>,
    ) -> Result<IssuedManifestToken, RepositoryError> {
        Self::issue_with_ttl(
            conn,
            DeviceScope {
                tenant_id,
                host_app_id,
            },
            device_key_id,
            issued_at,
            DistConfig::MANIFEST_TOKEN_TTL_DAYS,
        )
    }

    /// Issues a credential inside the active device's tenant with the selected lifetime.
    pub(crate) fn issue_with_ttl(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        issued_at: DateTime<Utc>,
        ttl_days: NonZeroU16,
    ) -> Result<IssuedManifestToken, RepositoryError> {
        Self::write_token(conn, scope, device_key_id, issued_at, ttl_days, None)
    }

    /// Generate a secret locally and send only its digest to a scoped issuance function.
    fn write_token(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        issued_at: DateTime<Utc>,
        ttl_days: NonZeroU16,
        overlap_days: Option<u16>,
    ) -> Result<IssuedManifestToken, RepositoryError> {
        let DeviceScope {
            tenant_id,
            host_app_id,
        } = scope;
        let token = OpaqueToken::generate(TokenPrefix::Manifest)
            .map_err(|error| RepositoryError::Internal(error.to_string()))?;
        let digest = token.hash();
        let query = |sql| {
            diesel::sql_query(sql)
                .bind::<SqlUuid, _>(tenant_id)
                .bind::<SqlUuid, _>(host_app_id)
                .bind::<SqlUuid, _>(device_key_id)
                .bind::<Binary, _>(digest.as_slice())
                .bind::<Timestamptz, _>(issued_at)
                .bind::<Integer, _>(i32::from(ttl_days.get()))
        };
        let expiry = TenantTx::run(conn, tenant_id, |conn| {
            let issuance: Issuance = match overlap_days {
                Some(days) => query("SELECT mp_dist.rotate_manifest_token($1, $2, $3, $4, $5, $6, $7) AS expires_at")
                    .bind::<Integer, _>(i32::from(days))
                    .get_result(conn)?,
                None => query("SELECT mp_dist.issue_manifest_token($1, $2, $3, $4, $5, $6) AS expires_at")
                    .get_result(conn)?,
            };
            issuance
                .expires_at
                .ok_or_else(|| RepositoryError::NotFound("active manifest device".into()))
        });
        tracing::debug!(%tenant_id, %host_app_id, %device_key_id, issued = expiry.is_ok(), "manifest token issuance");
        Ok(IssuedManifestToken {
            token,
            expires_at: expiry?,
        })
    }
}
