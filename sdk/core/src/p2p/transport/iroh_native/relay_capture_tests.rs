use super::*;
use crate::device_session::DeviceSigner;
use crate::p2p::P2pEndpointInfo;
use ed25519_dalek::{Signer, SigningKey};
use iroh::{RelayMap, RelayMode, RelayUrl};
use mp_kernel::{
    device_certificate::{
        signing_key_id, DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION,
    },
    ids::PublicIdKind,
};
use std::{
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
    sync::Mutex as CaptureLock,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

const MARKER: &[u8] = b"F5-RELAY-SYNTHETIC-PAYLOAD-0079";
const CAPTURE_LIMIT: usize = 256 * 1024;
type Captures = Arc<CaptureLock<Vec<Vec<u8>>>>;

struct RelaySigner(SigningKey);

#[async_trait]
impl DeviceSigner for RelaySigner {
    /// Returns the certified device public key for the local replayable fixture.
    fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Signs the actual proof transcript exchanged over the relay.
    async fn sign(&self, message: &[u8]) -> crate::SdkResult<[u8; 64]> {
        Ok(self.0.sign(message).to_bytes())
    }
}

/// Starts one certificate-authenticated SDK carrier with the loopback relay as its only path.
async fn relay_peer(issuer: &SigningKey, relay: RelayUrl, device: u8) -> IrohNativeP2pTransport {
    let issuer_key = issuer.verifying_key().to_bytes();
    let signer = Arc::new(RelaySigner(SigningKey::from_bytes(&[device; 32])));
    let now = crate::time::utc_now().timestamp();
    let id = u128::from(device);
    let payload = DeviceCertificatePayload::from_claims(DeviceCertificateClaims {
        version: DEVICE_CERTIFICATE_VERSION,
        serial: [device; 16],
        tenant_ref: PublicIdKind::Tenant.encode(1),
        host_ref: PublicIdKind::Host.encode(7),
        device_key_ref: PublicIdKind::DeviceKey.encode(id),
        user_ref: PublicIdKind::EndUser.encode(id),
        public_key: signer.public_key(),
        not_before: now - 5,
        not_after: now + 300,
        kid: signing_key_id(&issuer_key),
    })
    .unwrap();
    let signature = issuer.sign(&payload.signing_input()).to_bytes();
    let certificate = SignedDeviceCertificate { payload, signature }
        .encode()
        .unwrap();
    let identity = P2pCertificateIdentity::new(certificate, signer, vec![issuer_key]).unwrap();
    let transport = IrohNativeP2pTransport::with_certificate_identity(identity);
    transport
        .start_endpoint(
            Endpoint::builder(presets::Minimal)
                .clear_ip_transports()
                .relay_mode(RelayMode::Custom(RelayMap::from(relay))),
        )
        .await
        .unwrap();
    let endpoint = transport.endpoint.lock().as_ref().unwrap().clone();
    timeout(Duration::from_secs(12), endpoint.online())
        .await
        .expect("relay must register the endpoint");
    assert_eq!(endpoint.addr().ip_addrs().count(), 0);
    transport
}

/// Records unmasked server-to-client frames received from the actual HTTP relay.
async fn forward_relay(
    socket: TcpStream,
    upstream: SocketAddrV4,
    captures: Captures,
    index: usize,
) -> io::Result<()> {
    let (mut client_read, mut client_write) = socket.into_split();
    let (mut relay_read, mut relay_write) = TcpStream::connect(upstream).await?.into_split();
    tokio::try_join!(
        async {
            tokio::io::copy(&mut client_read, &mut relay_write).await?;
            relay_write.shutdown().await
        },
        async {
            let mut bytes = [0; 4096];
            loop {
                let len = relay_read.read(&mut bytes).await?;
                if len == 0 {
                    return client_write.shutdown().await;
                }
                {
                    let mut streams = captures.lock().unwrap();
                    let capture = &mut streams[index];
                    if capture.len() + len > CAPTURE_LIMIT {
                        return Err(io::Error::other("test relay capture exceeds limit"));
                    }
                    capture.extend_from_slice(&bytes[..len]);
                }
                client_write.write_all(&bytes[..len]).await?;
            }
        }
    )?;
    Ok(())
}

/// Forwards TCP unchanged and records one independent capture per relay client.
async fn capture_relay(listener: TcpListener, upstream: SocketAddrV4, captures: Captures) {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (socket, _) = accepted.unwrap();
                let index = {
                    let mut streams = captures.lock().unwrap();
                    let index = streams.len();
                    streams.push(Vec::new());
                    index
                };
                tasks.spawn(forward_relay(socket, upstream, captures.clone(), index));
            }
            Some(joined) = tasks.join_next() => {
                joined.unwrap().unwrap();
            }
        }
    }
}

/// Verifies a real relay-only QUIC transfer and exports the captured wire bytes on request.
#[tokio::test]
#[ignore = "requires a dedicated loopback Iroh relay started in HTTP development mode"]
async fn should_hide_certified_payload_from_the_iroh_relay() {
    let upstream: SocketAddrV4 = std::env::var("MP_TEST_IROH_RELAY_ADDR")
        .expect("set MP_TEST_IROH_RELAY_ADDR to the dedicated test relay")
        .parse()
        .unwrap();
    assert!(
        upstream.ip().is_loopback(),
        "use an isolated loopback relay"
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let relay: RelayUrl = format!("http://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let captures = Captures::default();
    let observer = tokio::spawn(capture_relay(listener, upstream, captures.clone()));
    let issuer = SigningKey::from_bytes(&[81; 32]);
    let (left, right) = tokio::join!(
        relay_peer(&issuer, relay.clone(), 1),
        relay_peer(&issuer, relay, 2)
    );
    let peer = P2pDevicePeer {
        app_id: 7,
        account_id: 2,
        device_id: 2,
        endpoint: P2pEndpointInfo {
            endpoint_id: right.endpoint_id().unwrap(),
            endpoint_ticket: right.endpoint_addr().unwrap(),
            relay_url: String::new(),
            direct_addrs: Vec::new(),
            updated_at: 0,
            web_relay_only: false,
        },
        device_name: "relay-fixture".into(),
        platform: "native".into(),
    };
    let envelope = P2pTransportEnvelope {
        version: 1,
        app_id: 7,
        trace_id: "F5-RELAY-MESSAGE-TRACE-0079".into(),
        sender_account_id: 1,
        sender_device_id: 1,
        target_account_id: 2,
        target_device_id: 2,
        payload_type: 1,
        route: 2,
        encrypted_payload: MARKER.iter().copied().cycle().take(1024).collect(),
        encrypted_file_refs: Vec::new(),
        created_at: 0,
        ttl_seconds: 60,
    };
    let ack = timeout(
        Duration::from_secs(15),
        left.send_envelope(&peer, envelope.clone()),
    )
    .await
    .expect("relay-only transfer should finish")
    .unwrap();
    assert!(ack.success);
    assert_eq!(ack.trace_id, envelope.trace_id);
    timeout(Duration::from_secs(5), async {
        while right.inbound_envelopes().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("target should receive the fixture");
    assert_eq!(right.inbound_envelopes(), vec![envelope.clone()]);
    let (left_result, right_result) = tokio::join!(left.stop(), right.stop());
    left_result.unwrap();
    right_result.unwrap();
    observer.abort();
    assert!(observer.await.unwrap_err().is_cancelled());

    let streams = captures.lock().unwrap();
    let streams = streams
        .iter()
        .filter(|stream| stream.starts_with(b"HTTP/1.1 101"))
        .collect::<Vec<_>>();
    assert!(
        streams.len() >= 2,
        "both endpoints must use the WebSocket relay"
    );
    let bytes = streams.iter().map(|stream| stream.len()).sum::<usize>();
    let mut frame_bytes = 0;
    for stream in &streams {
        let header_end = stream
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .unwrap();
        let header = std::str::from_utf8(&stream[..header_end]).unwrap();
        assert!(!header
            .to_ascii_lowercase()
            .contains("sec-websocket-extensions:"));
        let frames = &stream[header_end + 4..];
        assert!(frames.len() >= 2 && frames[1] & 0x80 == 0);
        frame_bytes += frames.len();
        for token in [MARKER, envelope.trace_id.as_bytes()] {
            assert!(!frames.windows(token.len()).any(|window| window == token));
        }
    }
    assert!(frame_bytes > envelope.encrypted_payload.len());
    if let Some(directory) = std::env::var_os("MP_TEST_IROH_RELAY_CAPTURE_DIR").map(PathBuf::from) {
        std::fs::create_dir_all(&directory).unwrap();
        for (index, stream) in streams.iter().enumerate() {
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(directory.join(format!("relay-to-peer-{index}.bin")))
                .unwrap()
                .write_all(stream)
                .unwrap();
        }
    }
    println!(
        "IROH_RELAY_CAPTURE_PASS streams={} wire_bytes={bytes} payload_bytes=1024 marker_visible=0",
        streams.len()
    );
}
