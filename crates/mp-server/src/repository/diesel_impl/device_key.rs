//! Tenant-scoped platform device identity persistence.

use std::num::NonZeroU16;

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{
    manifest_token::{IssuedManifestToken, ManifestTokenRepository},
    revocation::{RevocationCause, RevocationChain, RevocationOutcome, RevokedCredentialDigests},
    TenantTx,
};
use crate::{config::DistConfig, repository::RepositoryError};

/// Host scope resolved from a verified host request.
#[derive(Clone, Copy)]
pub struct DeviceScope {
    pub tenant_id: Uuid,
    pub host_app_id: Uuid,
}

/// Validated device metadata and its already-derived identifier.
#[derive(Clone, Copy)]
pub struct DeviceRegistration<'a> {
    pub device_hash: &'a [u8; 32],
    pub public_key: &'a [u8; 32],
    pub platform: &'a str,
    pub sdk_version: &'a str,
}

/// A registered device and the manifest credential issued in the same transaction.
pub struct RegisteredDevice {
    pub device_key_id: Uuid,
    pub manifest: IssuedManifestToken,
}

/// PostgreSQL repository for platform device keys.
pub struct DeviceKeyRepository;

#[derive(QueryableByName)]
struct RegistrationResult {
    #[diesel(sql_type = Bool)]
    host_found: bool,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    device_id: Option<Uuid>,
}

#[derive(QueryableByName)]
struct HostAuthority {
    #[diesel(sql_type = Bool)]
    active: bool,
}

#[derive(QueryableByName)]
struct LaunchDeviceHash {
    #[diesel(sql_type = Nullable<Binary>)]
    device_hash: Option<Vec<u8>>,
}

#[derive(QueryableByName)]
struct UpdatedDevice {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

/// Locks the active tenant and host while a scoped identity write is in progress.
pub(super) fn lock_active_host(
    conn: &mut PgConnection,
    scope: DeviceScope,
) -> Result<bool, RepositoryError> {
    let authority =
        diesel::sql_query("SELECT mp_auth.lock_device_registration_host($1, $2) AS active")
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .get_result::<HostAuthority>(conn)?;
    Ok(authority.active)
}

impl DeviceKeyRepository {
    /// Reads the rollout hash for an active device and host under distribution authority.
    pub fn launch_device_hash(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
    ) -> Result<Option<[u8; 32]>, RepositoryError> {
        let row = TenantTx::run(conn, scope.tenant_id, |conn| {
            Ok(diesel::sql_query(
                "SELECT mp_dist.read_launch_device_hash($1, $2, $3) AS device_hash",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .get_result::<LaunchDeviceHash>(conn)?)
        })?;
        tracing::debug!(
            found = row.device_hash.is_some(),
            "launch device scope resolved"
        );
        row.device_hash
            .map(|hash| {
                hash.try_into().map_err(|_| {
                    RepositoryError::Internal("invalid launch device hash length".into())
                })
            })
            .transpose()
    }

    /// Checks for an active device inside the authenticated tenant and host.
    pub fn is_active(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
    ) -> Result<bool, RepositoryError> {
        let active = TenantTx::run(conn, scope.tenant_id, |conn| {
            let row = diesel::sql_query(
                "SELECT EXISTS (
                   SELECT 1 FROM mp_auth.device_key
                   WHERE tenant_id = $1 AND host_app_id = $2 AND id = $3 AND state = 'active'
                 ) AS active",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .get_result::<HostAuthority>(conn)?;
            Ok(row.active)
        })?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            %device_key_id, active, "platform device authority resolved");
        Ok(active)
    }

    /// Registers a device and issues its manifest token as one database operation.
    pub fn register_and_issue(
        conn: &mut PgConnection,
        scope: DeviceScope,
        registration: DeviceRegistration<'_>,
        now: DateTime<Utc>,
    ) -> Result<RegisteredDevice, RepositoryError> {
        Self::register_and_issue_with_ttl(
            conn,
            scope,
            registration,
            now,
            DistConfig::MANIFEST_TOKEN_TTL_DAYS,
        )
        .map(|(registered, _)| registered)
    }

    /// Applies the configured lifetime and collects invalidations in the registration transaction.
    pub(crate) fn register_and_issue_with_ttl(
        conn: &mut PgConnection,
        scope: DeviceScope,
        registration: DeviceRegistration<'_>,
        now: DateTime<Utc>,
        ttl_days: NonZeroU16,
    ) -> Result<(RegisteredDevice, RevokedCredentialDigests), RepositoryError> {
        TenantTx::run(conn, scope.tenant_id, |conn| {
            // Lock host before device, matching manifest issuance and rotation.
            if !lock_active_host(conn, scope)? {
                return Err(RepositoryError::NotFound(
                    "active host in tenant scope".into(),
                ));
            }
            let (device_key_id, revoked_credentials) =
                match Self::register(conn, scope, registration, now) {
                    Ok(id) => (id, RevokedCredentialDigests::default()),
                    Err(RepositoryError::AlreadyExists(_)) => {
                        let id = Self::replace_public_key(conn, scope, registration, now)?;
                        let outcome = RevocationChain::execute_with_effects(
                            conn,
                            scope.tenant_id,
                            RevocationCause::DeviceRevoked {
                                host_app_id: scope.host_app_id,
                                device_key_id: id,
                            },
                            now,
                        )?;
                        (id, outcome.digests)
                    }
                    Err(error) => return Err(error),
                };
            let manifest =
                ManifestTokenRepository::issue_with_ttl(conn, scope, device_key_id, now, ttl_days)?;
            Ok((
                RegisteredDevice {
                    device_key_id,
                    manifest,
                },
                revoked_credentials,
            ))
        })
    }

    /// Applies the database-only revocation within the caller's transaction boundary.
    /// Serving callers use `DeviceRevocationService` for post-commit cache eviction.
    pub fn revoke(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        Ok(Self::revoke_with_effects(conn, scope, device_key_id, now)?.changed)
    }

    /// Returns only the credential digests affected by the scoped R4 transaction.
    pub(crate) fn revoke_with_effects(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<RevocationOutcome, RepositoryError> {
        let outcome = TenantTx::run(conn, scope.tenant_id, |conn| {
            // Lock the authority row before taking a fresh snapshot of its credentials.
            let changed = diesel::sql_query(
                "UPDATE mp_auth.device_key SET state = 'revoked'
                 WHERE tenant_id = $1 AND host_app_id = $2 AND id = $3 AND state = 'active'",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .execute(conn)?;
            if changed == 0 {
                return Ok(RevocationOutcome {
                    changed: false,
                    digests: RevokedCredentialDigests::default(),
                });
            }
            RevocationChain::execute_with_effects(
                conn,
                scope.tenant_id,
                RevocationCause::DeviceRevoked {
                    host_app_id: scope.host_app_id,
                    device_key_id,
                },
                now,
            )
        })?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            %device_key_id, revoked = outcome.changed, "platform device revocation resolved");
        Ok(outcome)
    }

    /// Creates a device or refreshes metadata for the same active public key.
    pub fn register(
        conn: &mut PgConnection,
        scope: DeviceScope,
        registration: DeviceRegistration<'_>,
        now: DateTime<Utc>,
    ) -> Result<Uuid, RepositoryError> {
        let row = TenantTx::run(conn, scope.tenant_id, |conn| {
            let row = diesel::sql_query(
                "WITH host AS (
                    SELECT id FROM mp_identity.host_app
                    WHERE tenant_id = $1 AND id = $2 AND state = 'active'
                 ), registered AS (
                    INSERT INTO mp_auth.device_key AS existing
                        (tenant_id, host_app_id, device_hash, public_key, platform, sdk_version, last_seen_at)
                    SELECT $1, id, $3, $4, $5, $6, $7 FROM host
                    ON CONFLICT (host_app_id, device_hash) DO UPDATE SET
                        platform = CASE WHEN greatest(existing.last_seen_at, excluded.last_seen_at) = excluded.last_seen_at
                                        THEN excluded.platform ELSE existing.platform END,
                        sdk_version = CASE WHEN greatest(existing.last_seen_at, excluded.last_seen_at) = excluded.last_seen_at
                                           THEN excluded.sdk_version ELSE existing.sdk_version END,
                        last_seen_at = greatest(existing.last_seen_at, excluded.last_seen_at)
                    WHERE existing.tenant_id = excluded.tenant_id
                      AND existing.state = 'active' AND existing.public_key = excluded.public_key
                    RETURNING id
                 ) SELECT EXISTS (SELECT 1 FROM host) AS host_found,
                          (SELECT id FROM registered) AS device_id",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<Binary, _>(registration.device_hash.as_slice())
            .bind::<Binary, _>(registration.public_key.as_slice())
            .bind::<Text, _>(registration.platform)
            .bind::<Text, _>(registration.sdk_version)
            .bind::<Timestamptz, _>(now)
            .get_result::<RegistrationResult>(conn)?;
            Ok(row)
        })?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            host_found = row.host_found, registered = row.device_id.is_some(), "platform device registration resolved");
        if !row.host_found {
            return Err(RepositoryError::NotFound(
                "active host in tenant scope".into(),
            ));
        }
        row.device_id.ok_or_else(|| {
            RepositoryError::AlreadyExists("device key requires explicit replacement".into())
        })
    }

    /// Replaces a different public key in place and returns the ID of the locked device.
    fn replace_public_key(
        conn: &mut PgConnection,
        scope: DeviceScope,
        registration: DeviceRegistration<'_>,
        now: DateTime<Utc>,
    ) -> Result<Uuid, RepositoryError> {
        let changed = diesel::sql_query(
            "UPDATE mp_auth.device_key
             SET public_key = $4, state = 'active', user_id = NULL, bound_host_session_id = NULL,
                 platform = CASE WHEN greatest(last_seen_at, $7) = $7 THEN $5 ELSE platform END,
                 sdk_version = CASE WHEN greatest(last_seen_at, $7) = $7 THEN $6 ELSE sdk_version END,
                 last_seen_at = greatest(last_seen_at, $7)
             WHERE tenant_id = $1 AND host_app_id = $2 AND device_hash = $3 AND public_key <> $4
             RETURNING id",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<SqlUuid, _>(scope.host_app_id)
        .bind::<Binary, _>(registration.device_hash.as_slice())
        .bind::<Binary, _>(registration.public_key.as_slice())
        .bind::<Text, _>(registration.platform)
        .bind::<Text, _>(registration.sdk_version)
        .bind::<Timestamptz, _>(now)
        .get_result::<UpdatedDevice>(conn)
        .optional()?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            replaced = changed.is_some(), "platform device key replacement resolved");
        changed
            .map(|row| row.id)
            .ok_or_else(|| RepositoryError::NotFound("replaceable device in host scope".into()))
    }
}
