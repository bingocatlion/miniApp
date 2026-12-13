//! Device management scoped to a verified native account and host.

use super::{
    Binary, DateTime, DeviceSessionBinding, DeviceSessionRepository, Nullable, PgConnection,
    QueryableByName, RedactedBind, RepositoryError, RunQueryDsl, SqlUuid, TenantTx, Text,
    Timestamptz, Utc, Uuid,
};

#[derive(QueryableByName)]
pub(crate) struct ManagedDevice {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    #[diesel(sql_type = Nullable<Text>)]
    pub platform: Option<String>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub last_seen_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Timestamptz)]
    pub updated_at: DateTime<Utc>,
}

pub(crate) enum ManagedDeviceLogout {
    Revoked,
    Inactive,
    Unavailable,
    Stale,
}

/// Selects devices bound to the current native account in the current host.
const SCOPED_DEVICES: &str = "
    SELECT d.id, d.platform, d.last_seen_at, d.updated_at FROM mp_auth.device_key d
    JOIN mp_identity.host_app h ON h.tenant_id = d.tenant_id AND h.id = d.host_app_id
    JOIN mp_auth.mp_user u ON u.tenant_id = d.tenant_id AND u.id = d.user_id
    WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.user_id = $3
      AND d.state = 'active' AND d.bound_host_session_id IS NULL
      AND h.user_source = 'native' AND u.source = 'native'";

impl DeviceSessionRepository {
    /// Reads the device rows and revalidates the presented credential in the same statement snapshot.
    pub(crate) fn list_managed_devices(
        conn: &mut PgConnection,
        binding: DeviceSessionBinding,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<Option<Vec<ManagedDevice>>, RepositoryError> {
        TenantTx::run(conn, binding.tenant_id, |conn| {
            let rows = diesel::sql_query(format!(
                "{SCOPED_DEVICES} AND EXISTS (
                    SELECT 1 FROM mp_auth.resolve_device_session($4, $5) AS actor
                    WHERE actor.tenant_id = $1 AND actor.host_app_id = $2 AND actor.user_id = $3
                      AND actor.host_session_id IS NULL AND actor.device_key_id = $6
                 ) ORDER BY (d.id = $6) DESC, d.last_seen_at DESC NULLS LAST, d.id"
            ))
            .bind::<SqlUuid, _>(binding.tenant_id)
            .bind::<SqlUuid, _>(binding.host_app_id)
            .bind::<Nullable<SqlUuid>, _>(binding.user_id)
            .bind::<Binary, _>(RedactedBind(digest.as_slice()))
            .bind::<Timestamptz, _>(now)
            .bind::<SqlUuid, _>(binding.device_key_id)
            .load::<ManagedDevice>(conn)?;
            Ok(rows
                .first()
                .is_some_and(|row| row.id == binding.device_key_id)
                .then_some(rows))
        })
    }

    /// Locks the caller and target in ID order to serialize with login and concurrent revocation.
    pub(crate) fn logout_managed_device(
        conn: &mut PgConnection,
        binding: DeviceSessionBinding,
        digest: &[u8; 32],
        device_id: Uuid,
        revision: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<ManagedDeviceLogout, RepositoryError> {
        let Some(user_id) = binding
            .user_id
            .filter(|_| binding.host_session_id.is_none())
        else {
            return Ok(ManagedDeviceLogout::Inactive);
        };
        if device_id == binding.device_key_id {
            return Ok(ManagedDeviceLogout::Unavailable);
        }
        TenantTx::run(conn, binding.tenant_id, |conn| {
            let rows = diesel::sql_query(format!(
                "{SCOPED_DEVICES} AND d.id IN ($4, $5) ORDER BY d.id FOR NO KEY UPDATE OF d"
            ))
            .bind::<SqlUuid, _>(binding.tenant_id)
            .bind::<SqlUuid, _>(binding.host_app_id)
            .bind::<SqlUuid, _>(user_id)
            .bind::<SqlUuid, _>(binding.device_key_id)
            .bind::<SqlUuid, _>(device_id)
            .load::<ManagedDevice>(conn)?;
            if !rows.iter().any(|row| row.id == binding.device_key_id)
                || Self::lookup_digest(conn, digest, now)? != Some(binding)
            {
                return Ok(ManagedDeviceLogout::Inactive);
            }
            let Some(device) = rows.iter().find(|row| row.id == device_id) else {
                return Ok(ManagedDeviceLogout::Unavailable);
            };
            if device.updated_at != revision {
                return Ok(ManagedDeviceLogout::Stale);
            }
            Self::retire_native_device(conn, binding, user_id, device_id, now)?;
            Ok(ManagedDeviceLogout::Revoked)
        })
    }
}
