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
struct LaunchIssueRow {
    #[diesel(sql_type = Nullable<Text>)]
    tenant_state: Option<String>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    expires_at: Option<DateTime<Utc>>,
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
        let ticket = Self::mint(now, ttl_hours);
        let (digest, expires_at) = ticket
            .as_ref()
            .ok()
            .map(|ticket| (ticket.token.hash(), ticket.expires_at))
            .unzip();
        TenantTx::run(conn, scope.tenant_id, |conn| {
            // Insert only from the locked authority row so no client round trip occurs
            // while the transaction holds the locks.
            let issued = sql_query(
                "WITH authority AS MATERIALIZED (
                     SELECT mp_dist.lock_launch_device($1, $2, $3) AS tenant_state
                 ), inserted AS (
                     INSERT INTO mp_dist.launch_ticket
                         (ticket_hash, tenant_id, miniapp_id, device_key_id, created_at, expires_at)
                     SELECT $5, $1, $4, $3, $6, $7 FROM authority
                     WHERE tenant_state = 'active' AND $5 IS NOT NULL
                     RETURNING expires_at
                 )
                 SELECT authority.tenant_state, inserted.expires_at
                 FROM authority LEFT JOIN inserted ON true",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_key_id)
            .bind::<SqlUuid, _>(miniapp_id)
            .bind::<Nullable<Binary>, _>(digest.as_ref().map(|value| value.as_slice()))
            .bind::<Timestamptz, _>(now)
            .bind::<Nullable<Timestamptz>, _>(expires_at)
            .get_result::<LaunchIssueRow>(conn)?;
            tracing::debug!(tenant_state = ?issued.tenant_state, expires_at = ?issued.expires_at,
                "launch ticket authorization completed");
            match issued.tenant_state.as_deref() {
                Some("active") => {
                    let LaunchTicket { token, .. } = ticket?;
                    let expires_at = issued.expires_at.ok_or_else(|| {
                        RepositoryError::Internal("authorized launch ticket was not stored".into())
                    })?;
                    Ok(LaunchTicketIssuance::Issued(IssuedLaunchTicket {
                        token,
                        binding: LaunchTicketBinding {
                            tenant_id: scope.tenant_id,
                            miniapp_id,
                            device_key_id,
                            expires_at,
                        },
                    }))
                }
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
        TenantTx::run(conn, tenant_id, |conn| {
            Self::insert_in_scope(
                conn,
                tenant_id,
                miniapp_id,
                device_key_id,
                now,
                DistConfig::LAUNCH_TICKET_TTL_HOURS,
            )
        })
    }

    /// Stores the ticket digest and expiry on the caller's tenant-scoped transaction.
    fn insert_in_scope(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        device_key_id: Uuid,
        now: DateTime<Utc>,
        ttl_hours: NonZeroU16,
    ) -> Result<IssuedLaunchTicket, RepositoryError> {
        let LaunchTicket { token, expires_at } = Self::mint(now, ttl_hours)?;
        let digest = token.hash();
        let binding = sql_query(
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
        .get_result::<LaunchTicketBinding>(conn)?;
        tracing::debug!(expires_at = %binding.expires_at, "launch ticket issued");
        Ok(IssuedLaunchTicket { token, binding })
    }

    /// Generates the ticket and maps credential generation failures to repository errors.
    fn mint(now: DateTime<Utc>, ttl_hours: NonZeroU16) -> Result<LaunchTicket, RepositoryError> {
        LaunchTicket::issue_with_ttl(now, ttl_hours).map_err(|error| match error {
            LaunchTicketError::ExpiryOverflow => {
                RepositoryError::Validation("launch ticket expiry overflow".into())
            }
            LaunchTicketError::RandomSourceUnavailable => {
                RepositoryError::Internal("launch ticket generation failed".into())
            }
        })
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
