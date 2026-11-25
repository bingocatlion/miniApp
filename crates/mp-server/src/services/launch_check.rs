//! Distribution launch decisions derived from authenticated scope and release data.

use mp_dist::DiminaVersion;
use serde::Serialize;
use uuid::Uuid;

use crate::repository::diesel_impl::release_snapshot::{
    ListingState, MiniAppState, ReleaseSnapshot, TenantState,
};

use super::manifest_release::{compatible_manifest_slot, select_manifest_slot};

/// Business reason returned when the host must prevent a launch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchDenialReason {
    Suspended,
    Delisted,
    HostNotBound,
    DiminaTooOld,
}

/// Required treatment of the already installed miniapp.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchAction {
    Keep,
    Uninstall,
}

/// Business launch result delivered only after host and device authentication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchDecision {
    Allowed,
    Denied {
        reason: LaunchDenialReason,
        action: LaunchAction,
    },
}

/// Evaluates release eligibility using tenant state from the live authenticated request.
pub fn decide_launch(
    tenant_state: TenantState,
    snapshot: Option<&ReleaseSnapshot>,
    host_app_id: Uuid,
    device_hash: &[u8; 32],
    reported_dimina: Option<&DiminaVersion>,
) -> LaunchDecision {
    use LaunchAction::{Keep, Uninstall};
    use LaunchDenialReason::{Delisted, DiminaTooOld, HostNotBound, Suspended};

    tracing::debug!(
        ?tenant_state,
        app_state = ?snapshot.map(|app| app.state),
        listing = ?snapshot.map(|app| app.listing),
        "checking launch eligibility"
    );
    if tenant_state == TenantState::Suspended {
        return denied(Suspended, Keep);
    }
    let Some(snapshot) = snapshot else {
        return denied(Delisted, Uninstall);
    };
    match snapshot.state {
        MiniAppState::Suspended => return denied(Suspended, Keep),
        MiniAppState::Tombstoned => return denied(Delisted, Uninstall),
        MiniAppState::Draft | MiniAppState::Active => {}
    }
    match snapshot.listing {
        ListingState::TenantOffline | ListingState::PlatformOffline => {
            return denied(Delisted, Uninstall);
        }
        ListingState::Delisted | ListingState::Unlisted => return denied(Delisted, Keep),
        ListingState::Listed => {}
    }
    if !snapshot.host_ids.contains(&host_app_id) {
        return denied(HostNotBound, Keep);
    }
    if select_manifest_slot(snapshot, device_hash)
        .is_ok_and(|slot| compatible_manifest_slot(snapshot, slot, reported_dimina).is_err())
    {
        return denied(DiminaTooOld, Keep);
    }
    tracing::debug!("launch allowed");
    LaunchDecision::Allowed
}

/// Records a business denial without including device metadata.
fn denied(reason: LaunchDenialReason, action: LaunchAction) -> LaunchDecision {
    tracing::debug!(?reason, ?action, "launch denied");
    LaunchDecision::Denied { reason, action }
}
