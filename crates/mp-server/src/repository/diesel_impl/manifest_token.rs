//! Tenant-scoped manifest token issuance.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Nullable, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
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

/// PostgreSQL persistence for manifest credentials.
pub struct ManifestTokenRepository;

#[derive(QueryableByName)]
struct Issuance {
    #[diesel(sql_type = Nullable<Timestamptz>)]
    expires_at: Option<DateTime<Utc>>,
}

impl ManifestTokenRepository {
    /// Issue a 30-day credential for an active device bound to the given host and tenant.
    /// When used inside device registration, return the token only after the outer transaction commits.
    pub fn issue(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        host_app_id: Uuid,
        device_key_id: Uuid,
        issued_at: DateTime<Utc>,
    ) -> Result<IssuedManifestToken, RepositoryError> {
        let token = OpaqueToken::generate(TokenPrefix::Manifest)
            .map_err(|error| RepositoryError::Internal(error.to_string()))?;
        let row = TenantTx::run(conn, tenant_id, |conn| {
            let row = diesel::sql_query(
                "SELECT mp_dist.issue_manifest_token($1, $2, $3, $4, $5) AS expires_at",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .bind::<Binary, _>(token.hash().as_slice())
            .bind::<Timestamptz, _>(issued_at)
            .get_result::<Issuance>(conn)?;
            Ok(row)
        })?;
        tracing::debug!(%tenant_id, %host_app_id, %device_key_id, issued = row.expires_at.is_some(), "manifest token issuance");
        let expires_at = row
            .expires_at
            .ok_or_else(|| RepositoryError::NotFound("active manifest device".into()))?;
        Ok(IssuedManifestToken { token, expires_at })
    }
}
