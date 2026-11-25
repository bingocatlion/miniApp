//! PostgreSQL manifest token lifecycle and pre-authentication lookup.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use crate::repository::RepositoryError;

use super::TenantTx;

/// A credential issued to the authenticated device and its exact expiry.
#[derive(Debug)]
pub struct IssuedManifestToken {
    pub token: OpaqueToken,
    pub expires_at: DateTime<Utc>,
}

/// Binding resolved from an active manifest credential before the tenant is known.
#[derive(Clone, Copy, Debug, Eq, PartialEq, QueryableByName)]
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

/// PostgreSQL persistence for manifest credentials.
pub struct ManifestTokenRepository;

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
            Some(row) => match row.status.as_str() {
                "revoked" => ManifestTokenStatus::Revoked,
                "expired" => ManifestTokenStatus::Expired,
                "device_revoked" => ManifestTokenStatus::DeviceRevoked,
                "host_suspended" => ManifestTokenStatus::HostSuspended,
                "host_mismatch" => ManifestTokenStatus::HostMismatch,
                "active" => ManifestTokenStatus::Active(row.binding),
                _ => {
                    return Err(RepositoryError::Internal(
                        "unexpected manifest token status".into(),
                    ))
                }
            },
        };
        tracing::debug!(
            found = !matches!(status, ManifestTokenStatus::Missing),
            active = matches!(status, ManifestTokenStatus::Active(_)),
            "manifest token lookup"
        );
        Ok(status)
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
            tenant_id,
            host_app_id,
            device_key_id,
            now,
            "SELECT mp_dist.rotate_manifest_token($1, $2, $3, $4, $5) AS expires_at",
        )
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
        Self::write_token(
            conn,
            tenant_id,
            host_app_id,
            device_key_id,
            issued_at,
            "SELECT mp_dist.issue_manifest_token($1, $2, $3, $4, $5) AS expires_at",
        )
    }

    /// Generate a secret locally and send only its digest to a scoped issuance function.
    fn write_token(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        device_key_id: Uuid,
        issued_at: DateTime<Utc>,
        sql: &'static str,
    ) -> Result<IssuedManifestToken, RepositoryError> {
        let token = OpaqueToken::generate(TokenPrefix::Manifest)
            .map_err(|error| RepositoryError::Internal(error.to_string()))?;
        let expiry = TenantTx::run(conn, tenant_id, |conn| {
            diesel::sql_query(sql)
                .bind::<SqlUuid, _>(tenant_id)
                .bind::<SqlUuid, _>(host_app_id)
                .bind::<SqlUuid, _>(device_key_id)
                .bind::<Binary, _>(token.hash().as_slice())
                .bind::<Timestamptz, _>(issued_at)
                .get_result::<Issuance>(conn)?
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
