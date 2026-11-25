//! Manifest guards (P2-WIRE item 8): the retired AES-IGE layer left an `aes` feature/dependency behind; wire2
//! never uses AES, so neither mp-im-protocol nor its consumers may enable or depend on it.

use std::path::PathBuf;

/// Loads a manifest relative to the current workspace.
fn repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Non-comment lines of a TOML file.
fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

#[test]
fn im_protocol_has_no_aes_feature_or_dependency() {
    for line in lines(include_str!("../Cargo.toml")) {
        assert!(
            !line.starts_with("aes ") && !line.starts_with("aes="),
            "im-protocol still declares `{line}`"
        );
        assert!(
            !line.contains("\"aes\"") && !line.contains("dep:aes"),
            "im-protocol feature still references aes: `{line}`"
        );
    }
}

#[test]
fn protocol_consumers_do_not_enable_the_removed_aes_feature() {
    for manifest in [
        "crates/mp-server/Cargo.toml",
        "sdk/core/Cargo.toml",
        "sdk/bindings-ffi/Cargo.toml",
        "sdk/bindings-wasm/Cargo.toml",
    ] {
        for line in lines(&repo_file(manifest)) {
            if line.starts_with("im-protocol") || line.starts_with("mp-im-protocol") {
                assert!(
                    !line.contains("\"aes\""),
                    "{manifest} enables im-protocol/aes: `{line}`"
                );
            }
        }
    }
}
