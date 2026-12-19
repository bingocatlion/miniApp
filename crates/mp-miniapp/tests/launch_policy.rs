use mp_miniapp::distribution::{
    check_manifest_visibility, compatible_manifest_slot, decide_launch, select_manifest_slot,
    DiminaVersion, LaunchDecision, ListingState, ManifestDenial, MiniAppState, ReleaseSlot,
    ReleaseSnapshot, TenantState,
};
use uuid::Uuid;

/// A host can evaluate a candidate rollout with stable fallback in the miniapp library.
#[test]
fn should_allow_launch_when_eligible_stable_supports_the_device() {
    let host = Uuid::from_u128(9);
    let slot = |version_code| ReleaseSlot {
        entry_path: "pages/index".into(),
        version_code,
        version_name: version_code.to_string(),
        storage_key: format!("{version_code}.zip"),
        sha256: "0".repeat(64),
        size: 100,
        ratio: 100,
        min_dimina: Some(DiminaVersion::new(version_code as u64, 0, 0)),
    };
    let snapshot = ReleaseSnapshot {
        tenant_id: Uuid::from_u128(1),
        miniapp_id: Uuid::from_u128(2),
        state: MiniAppState::Active,
        listing: ListingState::Listed,
        tenant_state: TenantState::Active,
        default_locale: "en-US".into(),
        stable: Some(slot(1)),
        candidate: Some(slot(2)),
        host_ids: [host].into_iter().collect(),
        i18n_names: Default::default(),
        default_name: "Launch fixture".into(),
        capabilities: Vec::new(),
        approved_scopes: Vec::new(),
    };
    let dimina = DiminaVersion::new(1, 0, 0);
    let decision = decide_launch(
        TenantState::Active,
        Some(&snapshot),
        host,
        &[3; 32],
        Some(&dimina),
    );
    assert_eq!(decision, LaunchDecision::Allowed);
    assert_eq!(check_manifest_visibility(&snapshot, host), Ok(()));
    assert_eq!(
        check_manifest_visibility(&snapshot, Uuid::from_u128(10)),
        Err(ManifestDenial::HostNotBound)
    );
    let selected = select_manifest_slot(&snapshot, &[3; 32]).unwrap();
    assert_eq!(selected.version_code, 2);
    let compatible = compatible_manifest_slot(&snapshot, selected, Some(&dimina)).unwrap();
    assert_eq!(compatible.version_code, 1);
    let unsupported = DiminaVersion::new(0, 9, 0);
    assert_eq!(
        compatible_manifest_slot(&snapshot, selected, Some(&unsupported)),
        Err(ManifestDenial::DiminaTooOld {
            minimum: DiminaVersion::new(2, 0, 0)
        }),
    );
}
