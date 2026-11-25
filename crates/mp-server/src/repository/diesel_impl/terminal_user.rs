//! Tenant-scoped state transitions for terminal users.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::TenantTx;
use crate::repository::RepositoryError;

/// Target state of an authenticated terminal-user administration request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalUserState {
    Active,
    Banned,
    Deleted,
}

impl TerminalUserState {
    /// Returns the database label allowed by the terminal-user state constraint.
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Banned => "banned",
            Self::Deleted => "deleted",
        }
    }

    /// Supplies the R2 reason for states that remove account access.
    fn revocation_reason(self) -> Option<&'static str> {
        match self {
            Self::Active => None,
            Self::Banned => Some("user_banned"),
            Self::Deleted => Some("user_deleted"),
        }
    }
}

/// State transitions shared by terminal-user administration and deletion.
pub struct TerminalUserRepository;

#[derive(QueryableByName)]
struct CurrentUserState {
    #[diesel(sql_type = Text)]
    state: String,
}

impl TerminalUserRepository {
    /// Updates a scoped user and synchronously revokes R2 credentials for ban or delete.
    pub fn transition(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        user_id: Uuid,
        target: TerminalUserState,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let result = TenantTx::run(conn, tenant_id, |conn| {
            let current = diesel::sql_query(
                "SELECT state FROM mp_auth.mp_user WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(user_id)
            .get_result::<CurrentUserState>(conn)
            .optional()?
            .ok_or_else(|| RepositoryError::NotFound("terminal user in tenant scope".into()))?;
            if current.state == target.as_str() {
                return Ok(false);
            }
            if current.state == TerminalUserState::Deleted.as_str() {
                return Err(RepositoryError::Validation(
                    "deleted terminal user cannot change state".into(),
                ));
            }
            diesel::sql_query(
                "UPDATE mp_auth.mp_user
                 SET state = $3, deleted_at = CASE WHEN $3 = 'deleted' THEN $4 END,
                     revision = revision + 1
                 WHERE tenant_id = $1 AND id = $2",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(user_id)
            .bind::<Text, _>(target.as_str())
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
            if let Some(reason) = target.revocation_reason() {
                revoke_user_credentials(conn, tenant_id, user_id, reason, now)?;
            }
            Ok(true)
        });
        tracing::debug!(%tenant_id, state = target.as_str(),
            changed = matches!(result, Ok(true)), "terminal user state transition resolved");
        result
    }
}

/// Invalidates existing user authority and records the completed revocation in the caller's transaction.
fn revoke_user_credentials(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    reason: &'static str,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    // Take device locks in the same order across users, including devices with still-live
    // credentials for a previous binding. R4 takes a device lock before invalidating its tokens.
    diesel::sql_query(
        "SELECT d.id FROM mp_auth.device_key d
         WHERE d.tenant_id = $1 AND (d.user_id = $2 OR d.id IN (
             SELECT device_key_id FROM mp_auth.device_session
             WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL
             UNION
             SELECT device_key_id FROM mp_auth.refresh_family
             WHERE tenant_id = $1 AND user_id = $2
         )) ORDER BY d.id FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_auth.device_key SET user_id = NULL, bound_host_session_id = NULL
         WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .execute(conn)?;
    diesel::sql_query("SELECT mp_auth.delete_disabled_user_host_sessions($1, $2)")
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<SqlUuid, _>(user_id)
        .execute(conn)?;
    diesel::sql_query(
        "WITH revoked_consents AS (
            UPDATE mp_auth.consent SET revoked_at = $4, revoked_by = $3
             WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL
         ), revoked_families AS (
            UPDATE mp_auth.refresh_family SET state = 'revoked', revoked_reason = $3
             WHERE tenant_id = $1 AND user_id = $2 AND state = 'active'
         ), revoked_access AS (
            UPDATE mp_auth.access_token SET revoked_at = $4
             WHERE tenant_id = $1 AND user_id = $2 AND kind = 'user' AND revoked_at IS NULL
         ), revoked_devices AS (
            UPDATE mp_auth.device_session SET revoked_at = $4
             WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL
         )
         INSERT INTO mp_auth.revocation_job (tenant_id, reason, scope, state, created_at, done_at)
         VALUES ($1, $3, jsonb_build_object('user_id', $2::uuid), 'done', $4, $4)",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(user_id)
    .bind::<Text, _>(reason)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}
