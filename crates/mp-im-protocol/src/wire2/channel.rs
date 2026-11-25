//! Async adapters between wire2 endpoints and [`crate::transport::Connection`] bearers.
//!
//! A `Connection` carries exactly one wire2 frame per `send`/`receive` (one WebSocket binary message). For byte
//! streams (raw TCP+TLS profile) [`FrameAccumulator`] cuts frames header-first.

use super::control::{ClientAuth, ServerAccept};
use super::endpoint::{
    ClientEndpoint, ClientEvent, ServerEndpoint, ServerEvent, ServerFailure, SessionHandle,
};
use super::frame::{self, FrameLimits};
use super::reason::{WireError, WireReason, WireResult};
use super::session::ClientHandshakeConfig;
use crate::error::{ProtocolError, ProtocolResult};
use crate::transport::connection::Connection;
use async_trait::async_trait;

/// Send frames in order.
pub async fn send_frames<C: Connection + ?Sized>(
    conn: &mut C,
    frames: Vec<Vec<u8>>,
) -> ProtocolResult<()> {
    for f in frames {
        conn.send(&f).await?;
    }
    Ok(())
}

/// Client handshake over a bearer: sends HS_INIT, waits for HS_RESP/HS_REJECT, sends HS_FINISH.
pub async fn client_handshake<C: Connection + ?Sized>(
    conn: &mut C,
    config: ClientHandshakeConfig,
    auth: ClientAuth,
) -> ProtocolResult<(ClientEndpoint, ServerAccept)> {
    let (mut endpoint, init) = ClientEndpoint::connect(config, auth)?;
    conn.send(&init).await?;
    loop {
        let bytes = conn.receive().await?;
        reject_text_control(&bytes)?;
        let (event, frames) = endpoint.on_frame(&bytes)?;
        send_frames(conn, frames).await?;
        if let ClientEvent::Established(accept) = event {
            return Ok((endpoint, accept));
        }
    }
}

/// Outcome of [`server_handshake`].
pub struct AcceptedConnection {
    /// Endpoint (established).
    pub endpoint: ServerEndpoint,
    /// msg3 payload.
    pub auth: ClientAuth,
    /// Device Noise static key.
    pub client_static: [u8; 32],
    /// Derived device id.
    pub device_id: i64,
    /// Prologue app_ref.
    pub app_ref: String,
    /// Session handle.
    pub session: SessionHandle,
}

/// Server handshake over a bearer. On a rejectable failure the HS_REJECT is sent before returning the error.
pub async fn server_handshake<C: Connection + ?Sized>(
    conn: &mut C,
    mut endpoint: ServerEndpoint,
) -> ProtocolResult<AcceptedConnection> {
    loop {
        let bytes = conn.receive().await?;
        if let Err(error) = reject_text_control(&bytes) {
            return Err(error.into());
        }
        match endpoint.on_frame(&bytes, now_us()) {
            Ok((
                ServerEvent::Established {
                    auth,
                    client_static,
                    device_id,
                    app_ref,
                    session,
                },
                frames,
            )) => {
                send_frames(conn, frames).await?;
                return Ok(AcceptedConnection {
                    endpoint,
                    auth,
                    client_static,
                    device_id,
                    app_ref,
                    session,
                });
            }
            Ok((_, frames)) => send_frames(conn, frames).await?,
            Err(ServerFailure {
                error,
                reject_frame,
            }) => {
                if let Some(f) = reject_frame {
                    // advisory and unauthenticated; best effort before closing
                    if let Err(e) = conn.send(&f).await {
                        tracing::debug!(target: "im_protocol::wire2", error = %e, "HS_REJECT not delivered");
                    }
                }
                return Err(error.into());
            }
        }
    }
}

/// Current UTC time in microseconds.
pub fn now_us() -> i64 {
    crate::time::SystemTime::now()
        .duration_since(crate::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or_default()
}

/// True for JSON text (`{…}` / `[…]`); wire2 frames start with 0xAB, so such input is never protocol.
pub fn is_text_control(bytes: &[u8]) -> bool {
    matches!(bytes.first(), Some(b'{') | Some(b'['))
}

/// wire2-spec §2: text (JSON control) on a wire2 channel is a protocol violation (`WIRE_UNEXPECTED_FRAME`), never
/// skipped. Bearers that can tell text from binary messages close with this reason directly.
pub fn reject_text_control(bytes: &[u8]) -> WireResult<()> {
    if is_text_control(bytes) {
        tracing::warn!(target: "im_protocol::wire2", bytes = bytes.len(), "JSON text on a wire2 channel");
        return Err(WireError::new(
            WireReason::WireUnexpectedFrame,
            "text frame on a wire2 channel",
        ));
    }
    Ok(())
}

/// Marker for outbound sinks that seal everything they are given (registry type guard). Implemented by
/// [`SealingConnection`]; test capture sinks may opt in explicitly to observe the serialized messages.
pub trait SecureSink: Connection {
    /// Return whether the outbound sink's own wire2 session selected the capability.
    fn has_capability(&self, _name: &str) -> bool {
        false
    }
}

impl<C: Connection> SecureSink for SealingConnection<C> {
    /// Read the capability selected for this sink's session.
    fn has_capability(&self, name: &str) -> bool {
        self.handle.has_capability(name)
    }
}

/// Registry sink: serialized wire2 messages written to it are sealed with the connection's session (under the
/// send lock) and forwarded as RECORD frames to the bearer. Nothing is ever written unsealed.
pub struct SealingConnection<C: Connection> {
    inner: C,
    handle: SessionHandle,
}

impl<C: Connection> SealingConnection<C> {
    /// Wrap the outbound half of a bearer.
    pub fn new(inner: C, handle: SessionHandle) -> Self {
        Self { inner, handle }
    }

    /// Session handle.
    pub fn handle(&self) -> &SessionHandle {
        &self.handle
    }
}

#[async_trait]
impl<C: Connection> Connection for SealingConnection<C> {
    fn unregister_online_context_on_receive_end(&self) -> bool {
        self.inner.unregister_online_context_on_receive_end()
    }

    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        let _order = self.handle.send_lock.lock().await;
        let frames = self.handle.session.lock().seal_bytes(data)?;
        send_frames(&mut self.inner, frames).await
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "SealingConnection is send-only".to_string(),
        ))
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        self.inner.close().await
    }

    fn is_connected(&self) -> bool {
        self.inner.is_connected() && self.handle.closed().is_none()
    }

    fn connection_id(&self) -> String {
        self.inner.connection_id()
    }

    fn remote_addr(&self) -> Option<String> {
        self.inner.remote_addr()
    }
}

/// Byte-stream framer (raw TCP+TLS profile): validates each header before buffering its body.
#[derive(Debug, Default)]
pub struct FrameAccumulator {
    buf: Vec<u8>,
}

impl FrameAccumulator {
    /// New accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append received bytes.
    pub fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Next complete frame, `None` when more bytes are needed; header errors are fatal.
    pub fn next_frame(&mut self) -> WireResult<Option<Vec<u8>>> {
        match frame::frame_length(&self.buf, &FrameLimits::default())? {
            Some(total) if self.buf.len() >= total => Ok(Some(self.buf.drain(..total).collect())),
            _ => Ok(None),
        }
    }
}

/// Convert a session error into the reason code a caller reports on close.
pub fn close_reason(err: &ProtocolError) -> WireReason {
    match err {
        ProtocolError::Wire(WireError { reason, .. }) => *reason,
        _ => WireReason::WireUnexpectedFrame,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire2::control::ClientOffer;
    use crate::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
    use crate::wire2::message::{Fields, WireMessage};
    use crate::wire2::noise::RekeyPolicy;
    use crate::wire2::prologue::TransportKind;
    use crate::wire2::session::DefaultAcceptPolicy;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    /// In-memory bearer pair: one frame per message.
    struct Pipe {
        tx: mpsc::UnboundedSender<Vec<u8>>,
        rx: mpsc::UnboundedReceiver<Vec<u8>>,
        id: &'static str,
    }

    fn pipe() -> (Pipe, Pipe) {
        let (a_tx, a_rx) = mpsc::unbounded_channel();
        let (b_tx, b_rx) = mpsc::unbounded_channel();
        (
            Pipe {
                tx: a_tx,
                rx: b_rx,
                id: "client",
            },
            Pipe {
                tx: b_tx,
                rx: a_rx,
                id: "server",
            },
        )
    }

    #[async_trait]
    impl Connection for Pipe {
        async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
            self.tx
                .send(data.to_vec())
                .map_err(|_| ProtocolError::InternalError("closed".into()))
        }
        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            self.rx
                .recv()
                .await
                .ok_or_else(|| ProtocolError::InternalError("closed".into()))
        }
        async fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn connection_id(&self) -> String {
            self.id.into()
        }
        fn remote_addr(&self) -> Option<String> {
            None
        }
    }

    fn client_cfg(server_priv: [u8; 32]) -> ClientHandshakeConfig {
        ClientHandshakeConfig {
            server_key: PinnedServerKey::from_public(x25519_public(&server_priv)),
            app_ref: "app_test".into(),
            client_build: "test".into(),
            transport: TransportKind::Wss,
            client_static_private: [5; 32],
            offer: ClientOffer {
                push_window: 8,
                ..Default::default()
            },
            rekey: RekeyPolicy::default(),
        }
    }

    #[tokio::test]
    async fn handshake_over_a_bearer_and_sealing_sink_delivers_pushes() {
        let (mut c, mut s) = pipe();
        let keys = Arc::new(ServerKeySet::single_active([4; 32], now_us() - 1));
        let endpoint = ServerEndpoint::new(
            keys,
            Arc::new(DefaultAcceptPolicy::default()),
            TransportKind::Wss,
            RekeyPolicy::default(),
        );
        let server = tokio::spawn(async move { (server_handshake(&mut s, endpoint).await, s) });
        let (mut client, _accept) =
            client_handshake(&mut c, client_cfg([4; 32]), ClientAuth::default())
                .await
                .unwrap();
        let (accepted, s) = server.await.unwrap();
        let accepted = accepted.unwrap();
        assert_eq!(
            accepted.device_id,
            super::super::endpoint::device_id_for_static_key(&x25519_public(&[5; 32]))
        );

        let mut sink = SealingConnection::new(s, accepted.session.clone());
        let push = WireMessage::new(
            Fields::Push {
                push_seq: 0,
                update_id: 0x1f2b_0afd,
            },
            b"updates".to_vec(),
        );
        sink.send(&push.encode_unchecked_fields().unwrap())
            .await
            .unwrap();
        let frame = c.receive().await.unwrap();
        assert_eq!(
            frame[..2],
            [0xAB, 0x57],
            "only sealed wire2 RECORDs leave the sink"
        );
        match client.on_frame(&frame).unwrap().0 {
            ClientEvent::Messages(m) => assert_eq!(
                m[0].fields,
                Fields::Push {
                    push_seq: 1,
                    update_id: 0x1f2b_0afd
                }
            ),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn rejected_handshake_sends_hs_reject_before_failing() {
        let (mut c, mut s) = pipe();
        let keys = Arc::new(ServerKeySet::single_active([4; 32], now_us() - 1));
        let endpoint = ServerEndpoint::new(
            keys,
            Arc::new(DefaultAcceptPolicy::default()),
            TransportKind::Wss,
            RekeyPolicy::default(),
        );
        let server =
            tokio::spawn(async move { server_handshake(&mut s, endpoint).await.map(|_| ()) });
        let err = client_handshake(&mut c, client_cfg([6; 32]), ClientAuth::default())
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                ProtocolError::Wire(WireError {
                    reason: WireReason::HsUnknownKeyId,
                    ..
                })
            ),
            "{err}"
        );
        let server_err = server.await.unwrap().unwrap_err();
        assert_eq!(close_reason(&server_err), WireReason::HsUnknownKeyId);
    }

    // --- P2-WIRE item 10: negative cases for the bearer glue (RED first) -------------------------------------

    fn server_endpoint(key: [u8; 32]) -> ServerEndpoint {
        let keys = Arc::new(ServerKeySet::single_active(key, now_us() - 1));
        ServerEndpoint::new(
            keys,
            Arc::new(DefaultAcceptPolicy::default()),
            TransportKind::Wss,
            RekeyPolicy::default(),
        )
    }

    #[tokio::test]
    async fn client_handshake_fails_on_json_text_instead_of_ignoring_it() {
        // wire2-spec §2: text WS messages are never protocol input; a gateway that interleaves JSON control text is
        // a protocol violation, not something to skip.
        let (mut c, mut s) = pipe();
        let server = tokio::spawn(async move {
            let _init = s.receive().await.unwrap();
            s.send(br#"{"type":"auth_success"}"#).await.unwrap();
            s
        });
        let err = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client_handshake(&mut c, client_cfg([4; 32]), ClientAuth::default()),
        )
        .await
        .expect("text must fail the handshake instead of being skipped")
        .unwrap_err();
        assert_eq!(close_reason(&err), WireReason::WireUnexpectedFrame, "{err}");
        let _ = server.await;
    }

    #[tokio::test]
    async fn server_handshake_rejects_text_and_records_before_hs_init() {
        for first in [
            br#"{"type":"auth"}"#.to_vec(),
            frame::encode_frame(frame::FrameType::Record, &[], &[0; 16]).unwrap(),
        ] {
            let (mut c, mut s) = pipe();
            c.send(&first).await.unwrap();
            let err = server_handshake(&mut s, server_endpoint([4; 32]))
                .await
                .err()
                .expect("must fail");
            assert!(
                matches!(
                    close_reason(&err),
                    WireReason::WireUnexpectedFrame | WireReason::WireBadMagic
                ),
                "first frame {:02x?}: {err}",
                &first[..4]
            );
            assert!(
                c.rx.try_recv().is_err(),
                "no HS_REJECT for non-rejectable reasons (nothing leaks before close)"
            );
        }
    }

    #[tokio::test]
    async fn server_handshake_surfaces_a_peer_that_disappears_mid_handshake() {
        let (mut c, mut s) = pipe();
        let (_endpoint, init) =
            ClientEndpoint::connect(client_cfg([4; 32]), ClientAuth::default()).unwrap();
        c.send(&init).await.unwrap();
        drop(c);
        let err = server_handshake(&mut s, server_endpoint([4; 32]))
            .await
            .err()
            .expect("closed bearer");
        assert!(matches!(err, ProtocolError::InternalError(_)), "{err}");
    }

    #[tokio::test]
    async fn client_handshake_against_another_server_key_fails_closed() {
        // the server holds key [4; 32] but the client pins the public key of [6; 32] under the right key id is
        // impossible (key_id is derived); simulate a MITM that answers with its own HS_RESP for the pinned id
        let (mut c, mut s) = pipe();
        let mitm = tokio::spawn(async move {
            let init = s.receive().await.unwrap();
            // replay the client's own HS_INIT as an HS_RESP-shaped frame: AEAD with the wrong keys must fail
            let body = frame::decode_frame(&init, &FrameLimits::default())
                .unwrap()
                .body;
            s.send(&frame::encode_frame(frame::FrameType::HsResp, &[], &body).unwrap())
                .await
                .unwrap();
            s
        });
        let err = client_handshake(&mut c, client_cfg([4; 32]), ClientAuth::default())
            .await
            .unwrap_err();
        assert_eq!(close_reason(&err), WireReason::HsDecryptFailed, "{err}");
        let _ = mitm.await;
    }

    #[tokio::test]
    async fn sealing_connection_never_forwards_unsealable_input_and_is_send_only() {
        let (c, s) = pipe();
        let (mut client, mut server) = (c, s);
        let server_task = tokio::spawn(async move {
            let accepted = server_handshake(&mut server, server_endpoint([4; 32]))
                .await
                .unwrap();
            (accepted, server)
        });
        let _ = client_handshake(&mut client, client_cfg([4; 32]), ClientAuth::default())
            .await
            .unwrap();
        let (accepted, server) = server_task.await.unwrap();
        let mut sink = SealingConnection::new(server, accepted.session.clone());
        assert!(
            sink.send(b"not a wire2 message").await.is_err(),
            "garbage is refused"
        );
        assert!(sink.send(&[]).await.is_err(), "empty input is refused");
        assert!(client.rx.try_recv().is_err(), "nothing reached the bearer");
        assert!(
            matches!(sink.receive().await, Err(ProtocolError::InternalError(_))),
            "send-only"
        );
        assert!(sink.is_connected());
        assert_eq!(sink.connection_id(), "server");
        // a poisoned session makes the sink report disconnected
        let _ = accepted
            .session
            .open(&frame::encode_frame(frame::FrameType::Record, &[], &[0; 32]).unwrap());
        assert!(
            !sink.is_connected(),
            "fatal session errors disconnect the sink"
        );
        assert!(sink
            .send(
                &WireMessage::new(
                    Fields::Push {
                        push_seq: 0,
                        update_id: 1
                    },
                    vec![]
                )
                .encode_unchecked_fields()
                .unwrap()
            )
            .await
            .is_err());
    }

    #[test]
    fn frame_accumulator_rejects_oversized_headers_before_buffering_bodies() {
        let mut header = frame::encode_frame(frame::FrameType::Record, &[], &[0; 16]).unwrap()
            [..frame::HEADER_LEN]
            .to_vec();
        header[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        let mut acc = FrameAccumulator::new();
        acc.extend(&header);
        assert_eq!(
            acc.next_frame().unwrap_err().reason,
            WireReason::WireFrameTooLarge,
            "decided from 12 header bytes"
        );
        let mut text = FrameAccumulator::new();
        text.extend(br#"{"type":"auth"}"#);
        assert_eq!(
            text.next_frame().unwrap_err().reason,
            WireReason::WireBadMagic
        );
    }

    #[test]
    fn close_reason_maps_non_wire_errors_to_unexpected_frame() {
        assert_eq!(
            close_reason(&ProtocolError::InternalError("x".into())),
            WireReason::WireUnexpectedFrame
        );
        assert_eq!(
            close_reason(&WireError::new(WireReason::HsTimeout, "t").into()),
            WireReason::HsTimeout
        );
    }

    #[test]
    fn frame_accumulator_cuts_frames_header_first() {
        let f1 = frame::encode_frame(frame::FrameType::Record, &[], &[1; 16]).unwrap();
        let f2 = frame::encode_frame(frame::FrameType::Record, &[], &[2; 20]).unwrap();
        let mut acc = FrameAccumulator::new();
        let all = [f1.clone(), f2.clone()].concat();
        acc.extend(&all[..5]);
        assert_eq!(acc.next_frame().unwrap(), None);
        acc.extend(&all[5..]);
        assert_eq!(acc.next_frame().unwrap(), Some(f1));
        assert_eq!(acc.next_frame().unwrap(), Some(f2));
        assert_eq!(acc.next_frame().unwrap(), None);
        let mut bad = FrameAccumulator::new();
        bad.extend(b"MCAV\0\x01\0\0");
        assert_eq!(
            bad.next_frame().unwrap_err().reason,
            WireReason::WireLegacyMcav
        );
    }
}
