//! Tenant-scoped state transitions for terminal users.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{
    revocation::{RevocationCause, RevocationChain},
    TenantTx,
};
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
    fn revocation_cause(self, user_id: Uuid) -> Option<RevocationCause> {
        match self {
            Self::Active => None,
            Self::Banned => Some(RevocationCause::UserBanned { user_id }),
            Self::Deleted => Some(RevocationCause::UserDeleted { user_id }),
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
            if let Some(cause) = target.revocation_cause(user_id) {
                RevocationChain::execute(conn, tenant_id, cause, now)?;
            }
            Ok(true)
        });
        tracing::debug!(%tenant_id, state = target.as_str(),
            changed = matches!(result, Ok(true)), "terminal user state transition resolved");
        result
    }
}
