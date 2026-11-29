//! Process configuration contracts for the separately built Wire2 gateway.

use std::process::Command;

/// A missing mounted signing key fails before any listener can accept traffic.
#[test]
fn gateway_requires_a_mounted_im_signing_key() {
    let output = Command::new(env!("CARGO_BIN_EXE_mp-im-gateway"))
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("IM_JWT_KEY_FILE"), "{stderr}");
}
