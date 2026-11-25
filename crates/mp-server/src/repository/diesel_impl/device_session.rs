//! Issuance and authority checks for platform device sessions.

use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{Binary, Nullable, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use super::{device_key::DeviceScope, TenantTx};
use crate::repository::RepositoryError;

/// Device and public key observed by the verified proof of possession.
pub struct DeviceSessionProof<'a> {
    pub device_key_id: Uuid,
    pub public_key: &'a [u8; 32],
    pub host_session_id: Option<Uuid>,
}

/// New device session sent to an authenticated device after commit.
#[derive(Debug)]
pub struct IssuedDeviceSession {
    pub token: OpaqueToken,
    pub expires_at: DateTime<Utc>,
}

/// Authenticated session context read from authoritative state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, QueryableByName)]
pub struct DeviceSessionBinding {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub user_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub host_session_id: Option<Uuid>,
    #[diesel(sql_type = Timestamptz)]
    pub created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    pub expires_at: DateTime<Utc>,
}

/// PostgreSQL repository for partitioned device sessions.
pub struct DeviceSessionRepository;

impl DeviceSessionRepository {
    /// Issues a 24-hour session for a device whose proof is still current.
    /// An enclosing transaction must commit before the caller exposes the credential.
    pub fn issue(
        conn: &mut PgConnection,
        scope: DeviceScope,
        proof: DeviceSessionProof<'_>,
        now: DateTime<Utc>,
    ) -> Result<IssuedDeviceSession, RepositoryError> {
        let expires_at = now
            .checked_add_signed(Duration::hours(24))
            .ok_or_else(|| RepositoryError::Validation("device session expiry overflow".into()))?;
        let token = OpaqueToken::generate(TokenPrefix::DeviceSession)
            .map_err(|error| RepositoryError::Internal(error.to_string()))?;
        let digest = token.hash();
        let inserted = TenantTx::run(conn, scope.tenant_id, |conn| {
            let rows = diesel::sql_query(
                "WITH eligible AS (
                    SELECT d.id, d.user_id
                    FROM mp_auth.device_key d
                    JOIN mp_identity.host_app h ON h.id = d.host_app_id AND h.tenant_id = d.tenant_id
                    JOIN public.tenants t ON t.id = d.tenant_id
                    LEFT JOIN mp_auth.mp_user u ON u.id = d.user_id AND u.tenant_id = d.tenant_id
                    WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.id = $3 AND d.public_key = $4
                      AND d.state = 'active' AND h.state = 'active' AND t.state = 'active'
                      AND (d.user_id IS NULL OR (u.state = 'active' AND (u.source = 'native' OR u.host_app_id = h.id)))
                      AND ($5::uuid IS NULL OR (u.source = 'host' AND EXISTS (
                           SELECT 1 FROM mp_dist.host_session hs
                           WHERE hs.id = $5 AND hs.tenant_id = d.tenant_id AND hs.host_app_id = h.id
                             AND hs.user_id = d.user_id AND hs.expires_at > $7)))
                    FOR SHARE OF d
                 ) INSERT INTO mp_auth.device_session
                     (token_hash, tenant_id, device_key_id, user_id, host_session_id, expires_at, created_at)
                 SELECT $6, $1, id, user_id, $5, $8, $7 FROM eligible",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(proof.device_key_id)
            .bind::<Binary, _>(proof.public_key.as_slice())
            .bind::<Nullable<SqlUuid>, _>(proof.host_session_id)
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .bind::<Timestamptz, _>(expires_at)
            .execute(conn)?;
            Ok(rows == 1)
        })?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id, inserted, "platform device session issuance resolved");
        if !inserted {
            return Err(RepositoryError::NotFound(
                "eligible device session binding".into(),
            ));
        }
        Ok(IssuedDeviceSession { token, expires_at })
    }

    /// Looks up a presented credential before tenant scope is known.
    pub fn lookup(
        conn: &mut PgConnection,
        presented: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<DeviceSessionBinding>, RepositoryError> {
        let Some(digest) = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, presented)
        else {
            return Ok(None);
        };
        Self::lookup_digest(conn, &digest, now)
    }

    /// Resolves a prevalidated bearer digest against current session authority.
    pub fn lookup_digest(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<Option<DeviceSessionBinding>, RepositoryError> {
        let rows = diesel::sql_query("SELECT * FROM mp_auth.resolve_device_session($1, $2)")
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .load::<DeviceSessionBinding>(conn)?;
        let active = match rows.as_slice() {
            [binding] => Some(*binding),
            _ => None,
        };
        tracing::debug!(
            active = active.is_some(),
            "platform device session lookup resolved"
        );
        Ok(active)
    }
}
