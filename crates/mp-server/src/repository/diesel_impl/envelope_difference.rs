//! Platform repository compatibility for message envelope difference.

use diesel::PgConnection;
use mp_im::envelope::difference as shared;

use crate::repository::{AuthSessionScope, RepositoryError};
use crate::updates::config::UpdatesConfig;
use im_protocol::protocol::SyncState;

pub use shared::{
    EnvelopeDifferenceLimits, EnvelopeDifferenceRead, EnvelopePositions, EnvelopeQueue,
};

/// Reads all v2 difference queues against one authorized PostgreSQL snapshot.
pub fn read_envelope_difference(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    from: &SyncState,
    limits: EnvelopeDifferenceLimits,
    config: &UpdatesConfig,
) -> Result<EnvelopeDifferenceRead, RepositoryError> {
    Ok(shared::read_envelope_difference(
        conn, scope, from, limits, config,
    )?)
}
