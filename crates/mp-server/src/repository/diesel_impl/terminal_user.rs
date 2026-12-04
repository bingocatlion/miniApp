//! Tenant-scoped state transitions for terminal users.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{
    revocation::{RevocationCause, RevocationChain, RevokedCredentialDigests},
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
    /// Updates a scoped user and revokes R2 credentials within a database transaction.
    /// Use the terminal-user service when the caller owns the post-commit cache invalidation.
    pub fn transition(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        user_id: Uuid,
        target: TerminalUserState,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        Self::transition_with_effects(conn, tenant_id, user_id, target, now)
            .map(|(changed, _)| changed)
    }

    /// Returns exact cache digests for the terminal-user service to evict after commit.
    pub(crate) fn transition_with_effects(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        user_id: Uuid,
        target: TerminalUserState,
        now: DateTime<Utc>,
    ) -> Result<(bool, RevokedCredentialDigests), RepositoryError> {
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
                return Ok((false, RevokedCredentialDigests::default()));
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
            let revoked = match target.revocation_cause(user_id) {
                Some(cause) => {
                    RevocationChain::execute_with_effects(conn, tenant_id, cause, now)?.digests
                }
                None => RevokedCredentialDigests::default(),
            };
            Ok((true, revoked))
        });
        tracing::debug!(%tenant_id, state = target.as_str(),
            changed = matches!(result, Ok((true, _))), "terminal user state transition resolved");
        result
    }
}
