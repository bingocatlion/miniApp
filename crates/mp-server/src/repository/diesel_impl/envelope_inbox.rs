//! Platform repository compatibility for message envelope inbox.

use diesel::PgConnection;
use mp_im::envelope::inbox as shared;

use crate::repository::{AuthSessionScope, RepositoryError};

pub use shared::DeviceInboxPage;

/// Reads a device inbox from the exact tenant, app, user and device scope.
pub fn read_device_inbox(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    after_qts: i64,
    limit: i32,
) -> Result<DeviceInboxPage, RepositoryError> {
    Ok(shared::read_device_inbox(conn, scope, after_qts, limit)?)
}

/// Confirms device inbox entries through a cursor already delivered on this connection.
pub fn ack_device_inbox(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    max_qts: i64,
    delivered_qts: Option<i64>,
) -> Result<i32, RepositoryError> {
    Ok(shared::ack_device_inbox(
        conn,
        scope,
        max_qts,
        delivered_qts,
    )?)
}
