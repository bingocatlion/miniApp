//! Platform repository compatibility for message envelope sync.

use diesel::PgConnection;
use mp_im::envelope::sync as shared;

use crate::repository::{AuthSessionScope, RepositoryError};
use crate::updates::config::UpdatesConfig;

pub(crate) use shared::SyncSessionKey;
pub(super) use shared::{
    has_sync_baseline_in_scope, read_sync_positions_in_scope, with_envelope_scope,
};
pub use shared::{AccountPtsDifference, AccountStateDifference, InitialSyncPositions};

/// Reads a bounded page of persistent account updates for a verified authorization.
pub fn read_account_pts(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    after_pts: i64,
    limit: Option<i32>,
    config: &UpdatesConfig,
) -> Result<AccountPtsDifference, RepositoryError> {
    Ok(shared::read_account_pts(
        conn, scope, after_pts, limit, config,
    )?)
}

/// Reads account-scoped state changes through one captured sequence head.
pub fn read_account_state(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    after_seq: i64,
    limit: Option<i32>,
) -> Result<AccountStateDifference, RepositoryError> {
    Ok(shared::read_account_state(conn, scope, after_seq, limit)?)
}

/// Establishes the authorization baseline and reads its device and account positions.
pub fn begin_envelope_sync(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<InitialSyncPositions, RepositoryError> {
    Ok(shared::begin_envelope_sync(conn, scope)?)
}

/// Releases the held job only once this authorization has received an enqueued first-sync response.
pub(crate) fn release_device_ready(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), RepositoryError> {
    Ok(shared::release_device_ready(conn, scope)?)
}

/// Reports whether the verified authorization has completed its first sync.
pub fn has_sync_baseline(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, RepositoryError> {
    Ok(shared::has_sync_baseline(conn, scope)?)
}

/// Creates the authorization's sync session on first authentication.
pub(crate) fn record_sync_authentication(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), RepositoryError> {
    Ok(shared::record_sync_authentication(conn, scope)?)
}

/// Refreshes a verified authorization's activity when first selected as a main connection.
pub(crate) fn refresh_main_connection_activity(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), RepositoryError> {
    Ok(shared::refresh_main_connection_activity(conn, scope)?)
}

/// Refreshes the stale online sessions in one tenant-scoped batch.
pub(crate) fn refresh_online_sync_activity(
    conn: &mut PgConnection,
    tenant_id: uuid::Uuid,
    app_id: i64,
    keys: &[SyncSessionKey],
) -> Result<(), RepositoryError> {
    Ok(shared::refresh_online_sync_activity(
        conn, tenant_id, app_id, keys,
    )?)
}

/// Records first sync and reports whether this call established the baseline.
pub fn record_sync_baseline(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, RepositoryError> {
    Ok(shared::record_sync_baseline(conn, scope)?)
}
