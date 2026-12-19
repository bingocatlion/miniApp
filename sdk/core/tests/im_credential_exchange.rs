//! The SDK sends platform credentials and the device-bound Noise proof over HTTP.

#![cfg(all(feature = "im", not(target_arch = "wasm32")))]

use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier};
use im_protocol::wire2::keys::x25519_public;
use mp_kernel::{
    ids::{OpaqueToken, TokenPrefix},
    im_device_proof::signing_input,
};
use mp_sdk_core::im::credentials::ImCredentialProvider;

/// Rejects an expected gateway URL with an unsafe scheme or extra routing components.
#[test]
fn should_reject_invalid_expected_gateway_before_exchange() {
    for endpoint in [
        "ws://im.example.test/ws",
        "wss://alice@im.example.test/ws",
        "wss://im.example.test/ws?redirect=other",
        "wss://im.example.test/ws#fragment",
    ] {
        let result = ImCredentialProvider::new("https://auth.example.test")
            .unwrap()
            .with_expected_gateway(endpoint.parse().unwrap());
        assert!(matches!(
            result,
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Config(_),
                ..
            })
        ));
    }
}

/// Reads the credential request headers from a short-lived loopback connection.
fn read_headers(socket: &mut std::net::TcpStream) -> String {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let count = socket.read(&mut buffer).unwrap();
        assert!(count > 0 && request.len() < 8192);
        request.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8(request).unwrap()
}

/// Exercise actual HTTP for the user Bearer flow and check the resulting Noise handshake inputs.
#[tokio::test]
async fn should_pair_bearer_with_signed_device_session() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let signer = SigningKey::from_bytes(&[0x27; 32]);
    let noise = [0x46; 32];
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_headers(&mut socket);
        let body = serde_json::json!({
            "code": 0,
            "data": {
                "endpoint": "wss://im.example.test/ws",
                "expires_in": 900,
                "im_app_id": "42",
                "im_user_id": "314",
                "im_device_id": "27",
                "protocol_token": "fixture-protocol-token",
                "server_static_key": hex::encode([0x55; 32]),
                "wire_major": "2"
            }
        })
        .to_string();
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        request
    });
    let credentials = ImCredentialProvider::new(&origin)
        .unwrap()
        .exchange(device.expose(), Some(access.expose()), &noise, |payload| {
            std::future::ready(Ok(signer.sign(&payload).to_bytes()))
        })
        .await
        .unwrap();
    let request = peer.join().unwrap();
    assert!(request.starts_with("POST /oauth2/im:credentials HTTP/1.1\r\n"));
    let header = |name: &str| {
        request
            .lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .unwrap()
            .1
    };
    assert_eq!(header("x-sdk-version"), env!("CARGO_PKG_VERSION"));
    assert!(header("authorization") == format!("Bearer {}", access.expose()));
    assert!(header("x-device-session") == device.expose());
    assert_eq!(
        header("x-wire2-device-key"),
        hex::encode(x25519_public(&noise))
    );
    let proof = hex::decode(header("x-wire2-device-proof")).unwrap();
    signer
        .verifying_key()
        .verify(
            &signing_input(&device.hash(), &x25519_public(&noise)),
            &Signature::from_slice(&proof).unwrap(),
        )
        .unwrap();
    assert_eq!(credentials.refresh_after(), Duration::from_secs(780));
    let wire = credentials.wire_client_config("demo-host");
    assert_eq!(wire.app_ref, "demo-host");
    assert_eq!(wire.server_key.public, [0x55; 32]);
    assert!(wire.static_private_key == Some(noise));
    assert!(wire.access_token.as_deref() == Some("fixture-protocol-token"));
}

/// Even a temporary redirect cannot forward the bound device session to another origin.
#[tokio::test]
async fn should_stop_when_auth_redirects() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirected = TcpListener::bind("127.0.0.1:0").unwrap();
    redirected.set_nonblocking(true).unwrap();
    let location = format!("http://{}/other", redirected.local_addr().unwrap());
    let provider =
        ImCredentialProvider::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_headers(&mut socket);
        assert!(request
            .lines()
            .any(|line| line.starts_with("authorization: Device ")));
        assert!(!request
            .lines()
            .any(|line| line.starts_with("x-device-session:")));
        write!(
            socket,
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ).unwrap();
    });
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let key = SigningKey::from_bytes(&[0x27; 32]);
    let res = provider
        .exchange(device.expose(), None, &[0x46; 32], |input| {
            std::future::ready(Ok(key.sign(&input).to_bytes()))
        })
        .await;
    assert!(
        matches!(res, Err(mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Network(message), .. }) if message.contains("HTTP 307"))
    );
    assert!(
        matches!(redirected.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    peer.join().unwrap();
}

/// A standard OAuth rejection survives the IM exchange and the host error conversion.
#[tokio::test]
async fn should_preserve_oauth_failure_during_im_credential_exchange() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        assert!(read_headers(&mut socket).starts_with("POST /oauth2/im:credentials HTTP/1.1\r\n"));
        let body = r#"{"error":"slow_down","error_description":"wait before retrying",
            "request_id":"fixture-im-request"}"#;
        write!(socket, "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let key = SigningKey::from_bytes(&[0x27; 32]);
    let result = ImCredentialProvider::new(&origin)
        .unwrap()
        .exchange(device.expose(), None, &[0x46; 32], |input| {
            std::future::ready(Ok(key.sign(&input).to_bytes()))
        })
        .await;
    peer.join().unwrap();

    let error = mp_sdk_core::SdkError::from(result.err().unwrap());
    let failure = error.as_platform_error().unwrap();
    assert_eq!(failure.code, 1005);
    assert_eq!(failure.retry_class, mp_sdk_core::RetryClass::R2);
    assert_eq!(failure.request_id.as_deref(), Some("fixture-im-request"));
    assert!(error.is_retryable());
}
