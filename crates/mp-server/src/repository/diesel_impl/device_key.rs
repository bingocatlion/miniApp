//! Tenant-scoped platform device identity persistence.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{
    manifest_token::{IssuedManifestToken, ManifestTokenRepository},
    TenantTx,
};
use crate::repository::RepositoryError;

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
        TenantTx::run(conn, scope.tenant_id, |conn| {
            // Lock host before device, matching manifest issuance and rotation.
            if !lock_active_host(conn, scope)? {
                return Err(RepositoryError::NotFound(
                    "active host in tenant scope".into(),
                ));
            }
            let device_key_id = match Self::register(conn, scope, registration, now) {
                Ok(id) => id,
                Err(RepositoryError::AlreadyExists(_)) => {
                    let id = Self::replace_public_key(conn, scope, registration, now)?;
                    Self::revoke_credentials(conn, scope, id, now)?;
                    id
                }
                Err(error) => return Err(error),
            };
            let manifest = ManifestTokenRepository::issue(
                conn,
                scope.tenant_id,
                scope.host_app_id,
                device_key_id,
                now,
            )?;
            Ok(RegisteredDevice {
                device_key_id,
                manifest,
            })
        })
    }

    /// Revokes the scoped device and its credential family in one transaction.
    pub fn revoke(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let revoked = TenantTx::run(conn, scope.tenant_id, |conn| {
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
                return Ok(false);
            }
            Self::revoke_credentials(conn, scope, device_key_id, now)?;
            Ok(true)
        })?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            %device_key_id, revoked, "platform device revocation resolved");
        Ok(revoked)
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

    /// Revokes the credential family and writes its completion record under the caller's device lock.
    fn revoke_credentials(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        diesel::sql_query("SELECT mp_auth.revoke_device_manifest_credentials($1, $2, $3, $4)")
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
        diesel::sql_query(
            "WITH families AS MATERIALIZED (
                SELECT id FROM mp_auth.refresh_family WHERE tenant_id = $1 AND device_key_id = $2
             ), revoked_families AS (
                UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = 'device_revoked'
                WHERE tenant_id = $1 AND id IN (SELECT id FROM families) AND state = 'active'
             ), revoked_access AS (
                UPDATE mp_auth.access_token SET revoked_at = $3
                WHERE tenant_id = $1 AND refresh_family_id IN (SELECT id FROM families) AND revoked_at IS NULL
             ), revoked_sessions AS (
                UPDATE mp_auth.device_session SET revoked_at = $3
                WHERE tenant_id = $1 AND device_key_id = $2 AND revoked_at IS NULL
             ) INSERT INTO mp_auth.revocation_job (tenant_id, reason, scope, state, created_at, done_at)
               VALUES ($1, 'device_revoked', jsonb_build_object('device_key_id', $2::uuid), 'done', $3, $3)",
        )
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<SqlUuid, _>(device_key_id)
        .bind::<Timestamptz, _>(now)
        .execute(conn)?;
        Ok(())
    }
}
