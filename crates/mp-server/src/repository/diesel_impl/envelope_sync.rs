//! Durable first-sync state for message envelope sessions.

use diesel::sql_types::{BigInt, Bool, Uuid};
use diesel::{PgConnection, QueryableByName, RunQueryDsl};

use super::TenantTx;
use crate::repository::{AuthSessionScope, RepositoryError};

/// Reports whether the verified authorization has completed its first sync.
pub fn has_sync_baseline(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, RepositoryError> {
    with_envelope_scope(conn, scope, |tx| {
        let baseline = diesel::sql_query(
            "SELECT EXISTS (
                 SELECT 1 FROM ab_im.im_sync_sessions
                 WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
                   AND auth_session_id = $5 AND first_state_at IS NOT NULL
             ) AS ready",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<Uuid, _>(scope.auth_session_id)
        .get_result::<SyncBaseline>(tx)?;
        tracing::debug!(
            app_id = scope.app_id,
            ready = baseline.ready,
            "read IM sync baseline"
        );
        Ok(baseline.ready)
    })
}

/// Records first sync and reports whether this call established the baseline.
pub fn record_sync_baseline(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, RepositoryError> {
    with_envelope_scope(conn, scope, |tx| {
        let changed = diesel::sql_query(
            "INSERT INTO ab_im.im_sync_sessions AS session
                 (tenant_id, app_id, user_id, device_id, auth_session_id, first_state_at)
             VALUES ($1, $2, $3, $4, $5, now())
             ON CONFLICT (tenant_id, app_id, user_id, device_id, auth_session_id) DO UPDATE
             SET first_state_at = greatest(session.created_at, excluded.first_state_at),
                 last_seen_at = greatest(session.last_seen_at, excluded.last_seen_at)
             WHERE session.first_state_at IS NULL",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<Uuid, _>(scope.auth_session_id)
        .execute(tx)?;
        let established = changed == 1;
        tracing::debug!(
            app_id = scope.app_id,
            established,
            "recorded IM sync baseline"
        );
        Ok(established)
    })
}

#[derive(QueryableByName)]
struct SyncBaseline {
    #[diesel(sql_type = Bool)]
    ready: bool,
}

/// Executes envelope storage queries within the verified tenant, app and authorization scope.
pub(super) fn with_envelope_scope<T>(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    scope.validate().map_err(RepositoryError::Validation)?;
    if scope.tenant_id.is_nil() {
        return Err(RepositoryError::Validation(
            "tenant_id must not be nil".into(),
        ));
    }
    TenantTx::run_for_app(conn, scope.app_id, |tx, tenant_id| {
        if tenant_id != scope.tenant_id {
            return Err(RepositoryError::Validation("IM app scope mismatch".into()));
        }
        operation(tx)
    })
}
