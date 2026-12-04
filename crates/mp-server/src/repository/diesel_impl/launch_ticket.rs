//! Tenant-scoped PostgreSQL launch tickets.

use std::num::NonZeroU16;

use chrono::{DateTime, Utc};
use diesel::{
    sql_query,
    sql_types::{Binary, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::OpaqueToken;
use mp_miniapp::launch_ticket::{LaunchTicket, LaunchTicketError};
use uuid::Uuid;

use crate::{config::DistConfig, repository::RepositoryError};

use super::{device_key::DeviceScope, TenantTx};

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

/// Result of trying to issue a ticket while rechecking the authenticated authority.
#[derive(Debug)]
pub enum LaunchTicketIssuance {
    Issued(IssuedLaunchTicket),
    TenantSuspended,
    DeviceUnknown,
}

#[derive(QueryableByName)]
struct LaunchAuthority {
    #[diesel(sql_type = Nullable<Text>)]
    tenant_state: Option<String>,
}

/// Stores and validates launch tickets using a tenant-scoped PostgreSQL connection.
pub struct LaunchTicketRepository;

impl LaunchTicketRepository {
    /// Issues only while the tenant, host and device still permit a launch.
    pub fn issue_for_device(
        conn: &mut PgConnection,
        scope: DeviceScope,
        miniapp_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<LaunchTicketIssuance, RepositoryError> {
        Self::issue_for_device_with_ttl(
            conn,
            scope,
            miniapp_id,
            device_key_id,
            now,
            DistConfig::LAUNCH_TICKET_TTL_HOURS,
        )
    }

    /// Applies the ticket lifetime only after locking the verified device's current authority.
    pub(crate) fn issue_for_device_with_ttl(
        conn: &mut PgConnection,
        scope: DeviceScope,
        miniapp_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
        ttl_hours: NonZeroU16,
    ) -> Result<LaunchTicketIssuance, RepositoryError> {
        TenantTx::run(conn, scope.tenant_id, |conn| {
            let authority =
                sql_query("SELECT mp_dist.lock_launch_device($1, $2, $3) AS tenant_state")
                    .bind::<SqlUuid, _>(scope.tenant_id)
                    .bind::<SqlUuid, _>(scope.host_app_id)
                    .bind::<SqlUuid, _>(device_key_id)
                    .get_result::<LaunchAuthority>(conn)?;
            tracing::debug!(tenant_state = ?authority.tenant_state, "launch ticket authority locked");
            match authority.tenant_state.as_deref() {
                Some("active") => Self::issue_with_ttl(
                    conn,
                    scope.tenant_id,
                    miniapp_id,
                    device_key_id,
                    now,
                    ttl_hours,
                )
                .map(LaunchTicketIssuance::Issued),
                Some("suspended") => Ok(LaunchTicketIssuance::TenantSuspended),
                _ => Ok(LaunchTicketIssuance::DeviceUnknown),
            }
        })
    }

    /// Issues a ticket for a launch the service has already authorized.
    pub fn issue(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<IssuedLaunchTicket, RepositoryError> {
        Self::issue_with_ttl(
            conn,
            tenant_id,
            miniapp_id,
            device_key_id,
            now,
            DistConfig::LAUNCH_TICKET_TTL_HOURS,
        )
    }

    /// Stores the digest and the expiry derived from the selected ticket lifetime.
    fn issue_with_ttl(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
        ttl_hours: NonZeroU16,
    ) -> Result<IssuedLaunchTicket, RepositoryError> {
        let LaunchTicket { token, expires_at } = LaunchTicket::issue_with_ttl(now, ttl_hours)
            .map_err(|error| match error {
                LaunchTicketError::ExpiryOverflow => {
                    RepositoryError::Validation("launch ticket expiry overflow".into())
                }
                LaunchTicketError::RandomSourceUnavailable => {
                    RepositoryError::Internal("launch ticket generation failed".into())
                }
            })?;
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
        let Some(digest) = LaunchTicket::presented_hash(presented) else {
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
