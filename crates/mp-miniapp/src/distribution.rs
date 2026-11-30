//! Manifest and launch policies for a miniapp release snapshot.

use std::collections::{HashMap, HashSet};

use mp_dist::bucketing::{bucket, select_slot};
pub use mp_dist::{DiminaVersion, ReleaseSlot};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Miniapp state used by manifest and launch decisions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MiniAppState {
    Draft,
    Active,
    Suspended,
    Tombstoned,
}

/// Tenant state carried by the same scoped snapshot.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TenantState {
    Pending,
    Active,
    Suspended,
    Tombstoned,
}

/// Listing state used by manifest and launch decisions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingState {
    Unlisted,
    Listed,
    Delisted,
    TenantOffline,
    PlatformOffline,
}

/// All fields needed to evaluate a miniapp's manifest and launch state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReleaseSnapshot {
    pub tenant_id: Uuid,
    pub miniapp_id: Uuid,
    pub state: MiniAppState,
    pub listing: ListingState,
    pub tenant_state: TenantState,
    pub default_locale: String,
    pub stable: Option<ReleaseSlot>,
    pub candidate: Option<ReleaseSlot>,
    pub host_ids: HashSet<Uuid>,
    pub i18n_names: HashMap<String, String>,
    pub default_name: String,
    pub capabilities: Vec<String>,
    pub approved_scopes: Vec<String>,
}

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

/// Reasons a miniapp cannot deliver the manifest or a compatible release slot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManifestDenial {
    Suspended,
    NotFound,
    Delisted,
    NotReleased,
    HostNotBound,
    NotInBucket,
    DiminaTooOld { minimum: DiminaVersion },
}

/// Applies app visibility and host binding checks after live tenant authorization.
pub fn check_manifest_visibility(
    snapshot: &ReleaseSnapshot,
    host_app_id: Uuid,
) -> Result<(), ManifestDenial> {
    match snapshot.state {
        MiniAppState::Suspended => return Err(ManifestDenial::Suspended),
        MiniAppState::Tombstoned => return Err(ManifestDenial::NotFound),
        MiniAppState::Draft | MiniAppState::Active => {}
    }
    match snapshot.listing {
        ListingState::Delisted | ListingState::TenantOffline | ListingState::PlatformOffline => {
            return Err(ManifestDenial::Delisted);
        }
        ListingState::Unlisted => return Err(ManifestDenial::NotReleased),
        ListingState::Listed => {}
    }
    if !snapshot.host_ids.contains(&host_app_id) {
        return Err(ManifestDenial::HostNotBound);
    }
    Ok(())
}

/// Resolve a release from an already eligible application snapshot.
pub fn select_manifest_slot<'a>(
    snapshot: &'a ReleaseSnapshot,
    device_hash: &[u8; 32],
) -> Result<&'a ReleaseSlot, ManifestDenial> {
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
    release.ok_or(ManifestDenial::NotInBucket)
}

/// Keep the selected slot when it supports the reported runtime, or try stable.
pub fn compatible_manifest_slot<'a>(
    snapshot: &'a ReleaseSnapshot,
    selected: &'a ReleaseSlot,
    reported: Option<&DiminaVersion>,
) -> Result<&'a ReleaseSlot, ManifestDenial> {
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
    Err(ManifestDenial::DiminaTooOld {
        minimum: minimum.clone(),
    })
}
