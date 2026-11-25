//! Tenant-scoped PostgreSQL launch tickets.

use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    sql_query,
    sql_types::{Binary, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use crate::repository::RepositoryError;

use super::TenantTx;

/// A ticket's binding to an authenticated device and miniapp.
#[derive(Clone, Copy, Debug, Eq, PartialEq, QueryableByName)]
pub struct LaunchTicketBinding {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub miniapp_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    pub expires_at: DateTime<Utc>,
}

/// A newly issued ticket and its exact database expiry.
#[derive(Debug)]
pub struct IssuedLaunchTicket {
    pub token: OpaqueToken,
    pub binding: LaunchTicketBinding,
}

/// Stores and validates launch tickets using a tenant-scoped PostgreSQL connection.
pub struct LaunchTicketRepository;

impl LaunchTicketRepository {
    /// Issues a ticket for a launch the service has already authorized.
    pub fn issue(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<IssuedLaunchTicket, RepositoryError> {
        let expires_at = now
            .checked_add_signed(TimeDelta::hours(24))
            .ok_or_else(|| RepositoryError::Validation("launch ticket expiry overflow".into()))?;
        let token = OpaqueToken::generate(TokenPrefix::LaunchTicket)
            .map_err(|_| RepositoryError::Internal("launch ticket generation failed".into()))?;
        let digest = token.hash();
        let binding = TenantTx::run(conn, tenant_id, |conn| {
            Ok(sql_query(
                "INSERT INTO mp_dist.launch_ticket
                     (ticket_hash, tenant_id, miniapp_id, device_key_id, created_at, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 RETURNING tenant_id, miniapp_id, device_key_id, expires_at",
            )
            .bind::<Binary, _>(digest.as_slice())
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(miniapp_id)
            .bind::<SqlUuid, _>(device_key_id)
            .bind::<Timestamptz, _>(now)
            .bind::<Timestamptz, _>(expires_at)
            .get_result::<LaunchTicketBinding>(conn)?)
        })?;
        tracing::debug!(expires_at = %binding.expires_at, "launch ticket issued");
        Ok(IssuedLaunchTicket { token, binding })
    }

    /// Looks up an active ticket inside the authenticated device and tenant scope.
    pub fn lookup(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        device_key_id: Uuid,
        presented: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LaunchTicketBinding>, RepositoryError> {
        let Some(digest) = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, presented) else {
            return Ok(None);
        };
        let binding = TenantTx::run(conn, tenant_id, |conn| {
            Ok(sql_query(
                "SELECT tenant_id, miniapp_id, device_key_id, expires_at
                   FROM mp_dist.launch_ticket
                  WHERE tenant_id = $1 AND device_key_id = $2 AND ticket_hash = $3 AND expires_at > $4",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(device_key_id)
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .get_result::<LaunchTicketBinding>(conn)
            .optional()?)
        })?;
        tracing::debug!(active = binding.is_some(), "launch ticket lookup");
        Ok(binding)
    }
}
