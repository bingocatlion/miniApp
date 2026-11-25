//! Manifest release selection after tenant, listing and host checks.

use mp_dist::bucketing::{bucket, select_slot};
use mp_dist::DiminaVersion;
use uuid::Uuid;

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::release_snapshot::{
        ListingState, MiniAppState, ReleaseSlot, ReleaseSnapshot, TenantState,
    },
};

/// Apply the catalog's denial order before inspecting releases or signing links.
pub fn check_manifest_visibility(
    snapshot: &ReleaseSnapshot,
    tenant_status: &str,
    host_app_id: Uuid,
) -> Result<(), JsonApiError> {
    if tenant_status == "suspended" || snapshot.tenant_state == TenantState::Suspended {
        return Err(JsonApiError::new(ErrorCode::MiniAppDelisted));
    }
    match snapshot.state {
        MiniAppState::Suspended => return Err(JsonApiError::new(ErrorCode::MiniAppSuspended)),
        MiniAppState::Tombstoned => return Err(JsonApiError::new(ErrorCode::MiniAppNotFound)),
        MiniAppState::Draft | MiniAppState::Active => {}
    }
    match snapshot.listing {
        ListingState::Delisted | ListingState::TenantOffline | ListingState::PlatformOffline => {
            return Err(JsonApiError::new(ErrorCode::MiniAppDelisted));
        }
        ListingState::Unlisted => return Err(not_in_rollout("not_released")),
        ListingState::Listed => {}
    }
    if !snapshot.host_ids.contains(&host_app_id) {
        return Err(not_in_rollout("host_not_bound"));
    }
    Ok(())
}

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
    release.ok_or_else(|| not_in_rollout("not_in_bucket"))
}

/// Keep the selected slot when it supports the reported runtime, or try stable.
pub fn compatible_manifest_slot<'a>(
    snapshot: &'a ReleaseSnapshot,
    selected: &'a ReleaseSlot,
    reported: Option<&DiminaVersion>,
) -> Result<&'a ReleaseSlot, JsonApiError> {
    let Some((reported, minimum)) = reported.zip(selected.min_dimina.as_ref()) else {
        return Ok(selected);
    };
    if reported.cmp_precedence(minimum).is_ge() {
        return Ok(selected);
    }
    if let Some(stable) = snapshot.stable.as_ref().filter(|stable| {
        !std::ptr::eq(selected, *stable)
            && stable
                .min_dimina
                .as_ref()
                .is_none_or(|min| reported.cmp_precedence(min).is_ge())
    }) {
        return Ok(stable);
    }
    Err(
        JsonApiError::new(ErrorCode::NotInRollout).with_details(serde_json::json!({
            "reason": "dimina_too_old",
            "min_dimina": minimum,
        })),
    )
}

/// Construct a rollout denial with a non-identifying reason.
fn not_in_rollout(reason: &'static str) -> JsonApiError {
    JsonApiError::new(ErrorCode::NotInRollout).with_details(serde_json::json!({ "reason": reason }))
}
