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

/// Requests RS256's explicit Vault parameters and rejects a signature for another key version.
#[tokio::test]
async fn should_request_pinned_rsa_pkcs1v15_signatures() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use serde_json::{json, Value};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        time::Duration,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let vault = VaultTransit::new("development", &origin, "fixture", None, None, None).unwrap();
    let stub = std::thread::spawn(move || {
        for response_version in [7, 8] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), "POST /v1/transit/sign/issuer-rsa HTTP/1.1");
            let mut length = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                if name.eq_ignore_ascii_case("content-length") {
                    length = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut body = vec![0; length.unwrap()];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "input": STANDARD.encode(b"jwt-header.claims"), "key_version": 7,
                    "hash_algorithm": "sha2-256", "signature_algorithm": "pkcs1v15",
                })
            );
            let signature = STANDARD.encode([0x23; 256]);
            let response =
                json!({"data":{"signature":format!("vault:v{response_version}:{signature}")}})
                    .to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
        }
    });
    assert_eq!(
        vault
            .sign_rs256("issuer-rsa", 7, b"jwt-header.claims")
            .await
            .unwrap(),
        vec![0x23; 256]
    );
    assert!(vault
        .sign_rs256("issuer-rsa", 7, b"jwt-header.claims")
        .await
        .is_err());
    stub.join().unwrap();
}
