//! Verifies the real provider request and refusal to follow redirects over loopback TLS.

use super::*;
use crate::push::test_http::{read_request, Request as CapturedRequest};
use ring::agreement;
use std::{
    fs::File,
    io::{BufReader, Write},
    net::TcpListener,
    process::Command,
    sync::{mpsc, Arc},
    thread,
};

const HOST: &str = "push.fixture.test";

/// Uses an ephemeral TLS certificate and the same certificate validation as production.
#[tokio::test]
async fn posts_encrypted_web_push_to_tls_provider_and_does_not_follow_redirect() {
    let directory = tempfile::tempdir().unwrap();
    let certificate = directory.path().join("certificate.pem");
    let key = directory.path().join("key.pem");
    let openssl = Command::new("openssl")
        .args([
            "req",
            "-new",
            "-x509",
            "-nodes",
            "-newkey",
            "rsa:2048",
            "-days",
            "1",
            "-batch",
            "-subj",
            "/CN=push.fixture.test",
            "-addext",
            "subjectAltName=DNS:push.fixture.test",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-out",
        ])
        .arg(&certificate)
        .arg("-keyout")
        .arg(&key)
        .output()
        .unwrap();
    assert!(
        openssl.status.success(),
        "could not issue local push service certificate"
    );

    let certificate_chain =
        rustls_pemfile::certs(&mut BufReader::new(File::open(&certificate).unwrap()))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
    let private_key = rustls_pemfile::private_key(&mut BufReader::new(File::open(&key).unwrap()))
        .unwrap()
        .unwrap();
    let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certificate_chain, private_key)
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("https://{HOST}:{}", address.port());
    let (requests, received) = mpsc::channel::<CapturedRequest>();
    let replies = [
        "201 Created\r\n",
        "410 Gone\r\n",
        "429 Too Many Requests\r\n",
        "307 Temporary Redirect\r\nLocation: /must-not-follow\r\n",
    ];
    let fixture = thread::spawn(move || {
        let tls = Arc::new(tls);
        for reply in replies {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let connection = rustls::ServerConnection::new(tls.clone()).unwrap();
            let mut stream = rustls::StreamOwned::new(connection, socket);
            requests.send(read_request(&mut stream)).unwrap();
            write!(
                stream,
                "HTTP/1.1 {reply}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            stream.flush().unwrap();
        }
    });

    let random = SystemRandom::new();
    let signing_key = signature::EcdsaKeyPair::generate_pkcs8(
        &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        &random,
    )
    .unwrap();
    let receiver =
        agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &random).unwrap();
    let receiver_key = URL_SAFE_NO_PAD.encode(receiver.compute_public_key().unwrap().as_ref());
    let auth = URL_SAFE_NO_PAD.encode([7; 16]);
    let subscription =
        WebPushSubscription::new(&format!("{origin}/subscription"), &receiver_key, &auth).unwrap();
    let mut transport =
        WebPushTransport::new(signing_key.as_ref(), "mailto:im@example.test", &[&origin]).unwrap();
    let ca = reqwest::Certificate::from_pem(&std::fs::read(certificate).unwrap()).unwrap();
    transport.client = push_client(
        Client::builder()
            .no_proxy()
            .resolve(HOST, address)
            .add_root_certificate(ca),
    )
    .unwrap();

    let payload = b"web-im-background-alert";
    for outcome in [
        WebPushOutcome::Accepted,
        WebPushOutcome::ExpiredSubscription,
        WebPushOutcome::Retry,
        WebPushOutcome::Rejected,
    ] {
        assert_eq!(
            transport
                .send(&subscription, payload, 1_790_000_000)
                .await
                .unwrap(),
            outcome
        );
        let captured = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(captured.method, "POST");
        assert_eq!(captured.path, "/subscription");
        let headers = captured.headers.to_ascii_lowercase();
        assert!(headers.contains("authorization: vapid t="));
        assert!(headers.contains("content-encoding: aes128gcm"));
        assert!(headers.contains("ttl: 60"));
        assert_eq!(captured.body.len(), 86 + payload.len() + 1 + 16);
        assert!(!captured
            .body
            .windows(payload.len())
            .any(|window| window == payload));
    }
    fixture.join().unwrap();
}
