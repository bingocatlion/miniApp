//! Maps the miniapp manifest policies to the host's HTTP error contract.

use mp_miniapp::distribution::{self, DiminaVersion, ManifestDenial, ReleaseSlot, ReleaseSnapshot};
use serde_json::json;
use uuid::Uuid;

use crate::errors::{ErrorCode, JsonApiError};

/// Applies app visibility and host binding checks after live tenant authorization.
pub fn check_manifest_visibility(
    snapshot: &ReleaseSnapshot,
    host_app_id: Uuid,
) -> Result<(), JsonApiError> {
    distribution::check_manifest_visibility(snapshot, host_app_id).map_err(manifest_error)
}

/// Resolves the rollout release and maps any denial to the HTTP contract.
pub fn select_manifest_slot<'a>(
    snapshot: &'a ReleaseSnapshot,
    device_hash: &[u8; 32],
) -> Result<&'a ReleaseSlot, JsonApiError> {
    distribution::select_manifest_slot(snapshot, device_hash).map_err(manifest_error)
}

/// Finds a compatible release or reports the selected release's minimum runtime.
pub fn compatible_manifest_slot<'a>(
    snapshot: &'a ReleaseSnapshot,
    selected: &'a ReleaseSlot,
    reported: Option<&DiminaVersion>,
) -> Result<&'a ReleaseSlot, JsonApiError> {
    distribution::compatible_manifest_slot(snapshot, selected, reported).map_err(manifest_error)
}

/// Preserves existing error codes and details at the transport boundary.
fn manifest_error(denial: ManifestDenial) -> JsonApiError {
    match denial {
        ManifestDenial::Suspended => JsonApiError::new(ErrorCode::MiniAppSuspended),
        ManifestDenial::NotFound => JsonApiError::new(ErrorCode::MiniAppNotFound),
        ManifestDenial::Delisted => JsonApiError::new(ErrorCode::MiniAppDelisted),
        ManifestDenial::NotReleased => not_in_rollout("not_released"),
        ManifestDenial::HostNotBound => not_in_rollout("host_not_bound"),
        ManifestDenial::NotInBucket => not_in_rollout("not_in_bucket"),
        ManifestDenial::DiminaTooOld { minimum } => JsonApiError::new(ErrorCode::NotInRollout)
            .with_details(json!({"reason": "dimina_too_old", "min_dimina": minimum})),
    }
}

/// Constructs a rollout denial with a non-identifying reason.
fn not_in_rollout(reason: &'static str) -> JsonApiError {
    JsonApiError::new(ErrorCode::NotInRollout).with_details(json!({"reason": reason}))
}
