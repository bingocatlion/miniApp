#![cfg(feature = "diesel-backend")]

use mp_dist::DiminaVersion;
use mp_server::{
    repository::diesel_impl::release_snapshot::{
        ListingState, MiniAppState, ReleaseSlot, ReleaseSnapshot, TenantState,
    },
    services::launch_check::{decide_launch, LaunchAction, LaunchDecision, LaunchDenialReason},
};
use rstest::rstest;
use uuid::Uuid;

struct Case {
    tenant: TenantState,
    app: Option<MiniAppState>,
    listing: ListingState,
    bound: bool,
    stable_min: Option<u64>,
    reported: Option<u64>,
    expected: LaunchDecision,
}

/// Describes one denial and its required local installation action.
const fn denied(reason: LaunchDenialReason, action: LaunchAction) -> LaunchDecision {
    LaunchDecision::Denied { reason, action }
}

const BASE: Case = Case {
    tenant: TenantState::Active,
    app: Some(MiniAppState::Active),
    listing: ListingState::Listed,
    bound: true,
    stable_min: None,
    reported: Some(2),
    expected: LaunchDecision::Allowed,
};

/// Exercises the launch decision table with the same rollout data as the manifest service.
#[rstest]
#[case::eligible(BASE)]
#[case::tenant_suspended_before_missing_app(Case {
    tenant: TenantState::Suspended, app: None,
    expected: denied(LaunchDenialReason::Suspended, LaunchAction::Keep), ..BASE
})]
#[case::app_suspended_before_offline_listing(Case {
    app: Some(MiniAppState::Suspended), listing: ListingState::PlatformOffline,
    expected: denied(LaunchDenialReason::Suspended, LaunchAction::Keep), ..BASE
})]
#[case::absent(Case {
    app: None, expected: denied(LaunchDenialReason::Delisted, LaunchAction::Uninstall), ..BASE
})]
#[case::tombstoned(Case {
    app: Some(MiniAppState::Tombstoned), expected: denied(LaunchDenialReason::Delisted, LaunchAction::Uninstall), ..BASE
})]
#[case::tenant_offline(Case {
    listing: ListingState::TenantOffline, expected: denied(LaunchDenialReason::Delisted, LaunchAction::Uninstall), ..BASE
})]
#[case::platform_offline(Case {
    listing: ListingState::PlatformOffline, expected: denied(LaunchDenialReason::Delisted, LaunchAction::Uninstall), ..BASE
})]
#[case::delisted(Case {
    listing: ListingState::Delisted, expected: denied(LaunchDenialReason::Delisted, LaunchAction::Keep), ..BASE
})]
#[case::unlisted(Case {
    listing: ListingState::Unlisted, expected: denied(LaunchDenialReason::Delisted, LaunchAction::Keep), ..BASE
})]
#[case::unbound_before_version(Case {
    bound: false, reported: Some(1),
    expected: denied(LaunchDenialReason::HostNotBound, LaunchAction::Keep), ..BASE
})]
#[case::runtime_too_old(Case {
    reported: Some(1), expected: denied(LaunchDenialReason::DiminaTooOld, LaunchAction::Keep), ..BASE
})]
#[case::stable_fallback(Case { stable_min: Some(1), reported: Some(1), ..BASE })]
#[case::stable_also_too_old(Case {
    stable_min: Some(2), reported: Some(1),
    expected: denied(LaunchDenialReason::DiminaTooOld, LaunchAction::Keep), ..BASE
})]
#[case::unknown_runtime(Case { reported: None, ..BASE })]
fn should_apply_the_ordered_launch_rules(#[case] case: Case) {
    // given
    let host = Uuid::now_v7();
    let slot = |version_code, minimum| ReleaseSlot {
        entry_path: "pages/index".into(),
        version_code,
        version_name: "2.0.0".into(),
        storage_key: "fixture.zip".into(),
        sha256: "0".repeat(64),
        size: 100,
        ratio: 100,
        min_dimina: Some(DiminaVersion::new(minimum, 0, 0)),
    };
    let snapshot = case.app.map(|state| ReleaseSnapshot {
        tenant_id: Uuid::now_v7(),
        miniapp_id: Uuid::now_v7(),
        state,
        listing: case.listing,
        tenant_state: TenantState::Suspended,
        default_locale: "en-US".into(),
        stable: case.stable_min.map(|min| slot(1, min)),
        candidate: Some(slot(2, 2)),
        host_ids: case.bound.then_some(host).into_iter().collect(),
        i18n_names: Default::default(),
        default_name: "Launch fixture".into(),
        capabilities: Vec::new(),
        approved_scopes: Vec::new(),
    });
    let reported = case.reported.map(|major| DiminaVersion::new(major, 0, 0));

    // when
    let decision = decide_launch(
        case.tenant,
        snapshot.as_ref(),
        host,
        &[0; 32],
        reported.as_ref(),
    );

    // then
    assert_eq!(decision, case.expected);
}
