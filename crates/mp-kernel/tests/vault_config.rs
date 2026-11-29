//! Startup policy contracts for the optional Vault KMS adapter.
#![cfg(feature = "kms-vault")]

use mp_kernel::kms::vault::VaultTransit;

/// TLS is mandatory in release modes while developer fixtures may use literal loopback addresses.
#[test]
fn should_limit_cleartext_vault_to_development_loopback() {
    fn open(mode: &str, address: &str) -> bool {
        VaultTransit::new(mode, address, "fixture", None, None, None).is_ok()
    }

    assert!(open("staging", "https://vault.example.invalid"));
    assert!(open("development", "http://127.0.0.1:8200"));
    assert!(open("development", "http://[::1]:8200"));
    assert!(!open("staging", "http://127.0.0.1:8200"));
    assert!(!open("production", "http://[::1]:8200"));
    assert!(!open("development", "http://vault.example.invalid"));
}

/// Rejects ambiguous addresses, traversal in the mount and unusable auth headers.
#[test]
fn should_validate_vault_address_mount_and_headers() {
    let host = "https://vault.example.invalid";
    for address in [
        "https://user@vault.example.invalid",
        "https://vault.example.invalid?q=trace",
        "https://vault.example.invalid#fragment",
        "file:///run/secrets",
    ] {
        assert!(VaultTransit::new("production", address, "fixture", None, None, None).is_err());
    }
    for mount in ["/transit", "transit/../secret", "transit%2Fmain", ""] {
        assert!(VaultTransit::new("production", host, "fixture", Some(mount), None, None).is_err());
    }
    for token in ["", " ", "fixture\nmalformed"] {
        assert!(VaultTransit::new("production", host, token, None, None, None).is_err());
    }
    assert!(VaultTransit::new(
        "production",
        host,
        "fixture",
        Some("platform/transit"),
        Some("teams/im"),
        None,
    )
    .is_ok());
}
