//! SDK P2P is kept but disabled by default (user decision 2026-10-27).
//!
//! These checks pin the gate: `p2p` is an opt-in cargo feature, `p2p-iroh` implies it,
//! and the default build compiles without the P2P module (checked by `cargo check` in CI/notes).

/// Reads `[features]` from this crate's manifest (no TOML dependency needed for these lines).
fn manifest_feature_line(name: &str) -> Option<String> {
    let manifest = include_str!("../Cargo.toml");
    manifest
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(&format!("{name} =")))
        .map(str::to_string)
}

#[test]
fn p2p_is_not_a_default_feature() {
    let default = manifest_feature_line("default").expect("default feature line");
    assert!(
        !default.contains("p2p"),
        "p2p must stay off by default: {default}"
    );
    assert!(
        manifest_feature_line("p2p").is_some(),
        "p2p feature must exist"
    );
}

#[test]
fn p2p_iroh_implies_p2p() {
    let iroh = manifest_feature_line("p2p-iroh").expect("p2p-iroh feature line");
    assert!(iroh.contains("\"p2p\""), "p2p-iroh must enable p2p: {iroh}");
}
