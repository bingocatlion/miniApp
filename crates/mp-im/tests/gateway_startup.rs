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

/// Invalid host bindings fail as configuration errors without echoing the configured value.
#[test]
fn should_reject_duplicate_host_references_before_opening_gateway_dependencies() {
    // given
    use std::io::Write;
    let mut signing_key = tempfile::NamedTempFile::new().unwrap();
    signing_key.write_all(&[0x41; 32]).unwrap();
    let bindings = r#"[
        {"app_ref":"fixture_duplicate_host","app_id":9,"tenant_id":"00000000-0000-0000-0000-000000000001"},
        {"app_ref":"fixture_duplicate_host","app_id":10,"tenant_id":"00000000-0000-0000-0000-000000000002"}
    ]"#;

    // when
    let output = Command::new(env!("CARGO_BIN_EXE_mp-im-gateway"))
        .env_clear()
        .env("IM_JWT_KEY_FILE", signing_key.path())
        .env("MP_WIRE2_ENVELOPE_V2_HOSTS", bindings)
        .output()
        .unwrap();

    // then
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("MP_WIRE2_ENVELOPE_V2_HOSTS"), "{stderr}");
    assert!(
        stderr.contains("duplicate Wire2 envelope application reference"),
        "{stderr}"
    );
    assert!(!stderr.contains("fixture_duplicate_host"));
}
