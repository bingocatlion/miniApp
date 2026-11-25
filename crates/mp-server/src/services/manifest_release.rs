//! Manifest release selection after tenant, listing and host checks.

use mp_dist::bucketing::{bucket, select_slot};

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::release_snapshot::{ReleaseSlot, ReleaseSnapshot},
};

/// Resolve a release from an already eligible application snapshot.
pub fn select_manifest_slot<'a>(
    snapshot: &'a ReleaseSnapshot,
    device_hash: &[u8; 32],
) -> Result<&'a ReleaseSlot, JsonApiError> {
    let bucket = bucket(device_hash, snapshot.miniapp_id);
    let release = select_slot(
        snapshot.stable.as_ref(),
        snapshot.candidate.as_ref(),
        bucket,
    );
    tracing::debug!(
        miniapp_id = %snapshot.miniapp_id,
        bucket,
        version_code = ?release.map(|slot| slot.version_code),
        "selected manifest release slot"
    );
    release.ok_or_else(|| {
        JsonApiError::new(ErrorCode::NotInRollout)
            .with_details(serde_json::json!({ "reason": "not_in_bucket" }))
    })
}
