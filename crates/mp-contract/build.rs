use std::{env, fs};

/// Embeds the same contract release identity in native, WASM, and server artifacts.
fn main() {
    let catalog_path = "../../docs/contracts/catalog.json";
    println!("cargo:rerun-if-changed={catalog_path}");
    println!("cargo:rerun-if-env-changed=MP_CONTRACT_RELEASE_ID");
    let raw = fs::read_to_string(catalog_path).expect("read API contract catalog");
    let catalog: serde_json::Value =
        serde_json::from_str(&raw).expect("parse API contract catalog");
    let hash = catalog["contract_hash"]
        .as_str()
        .expect("contract catalog hash");
    let release_id = env::var("MP_CONTRACT_RELEASE_ID")
        .ok()
        .filter(|release_id| !release_id.trim().is_empty())
        .unwrap_or_else(|| format!("dev-{hash}"));
    assert!(
        release_id.ends_with(&format!("-{hash}")),
        "MP_CONTRACT_RELEASE_ID must end with the catalog contract hash {hash}"
    );
    println!("cargo:rustc-env=MP_CONTRACT_RELEASE_ID={release_id}");
}
