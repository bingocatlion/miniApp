//! Tenant-scoped platform device identity persistence.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::TenantTx;
use crate::repository::RepositoryError;

/// Host scope resolved from a verified host request.
#[derive(Clone, Copy)]
pub struct DeviceScope {
    pub tenant_id: Uuid,
    pub host_app_id: Uuid,
}

/// Validated device metadata and its already-derived identifier.
pub struct DeviceRegistration<'a> {
    pub device_hash: &'a [u8; 32],
    pub public_key: &'a [u8; 32],
    pub platform: &'a str,
    pub sdk_version: &'a str,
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

impl DeviceKeyRepository {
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
}
