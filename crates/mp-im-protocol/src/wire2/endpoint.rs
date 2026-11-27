//! Connection-level sans-IO endpoints: one object per connection that drives the handshake and then the
//! established session, plus the per-connection [`SessionHandle`] that serializes outbound frames.
//!
//! ```text
//! client: ClientEndpoint::connect ──HS_INIT──▶ ServerEndpoint::on_frame ──HS_RESP──▶ ClientEndpoint::on_frame
//!         ──HS_FINISH──▶ ServerEndpoint::on_frame (Established) ⇄ RECORD frames ⇄ Messages
//! ```
//!
//! Frame-ordering rule: every frame produced by one session (handshake replies, sealed messages, auto replies
//! returned by `open`) must reach the bearer in production order. Adapters therefore hold
//! [`SessionHandle::send_lock`] across "produce frames + enqueue them" (see [`super::channel`]).

use super::control::ClientOffer;
use super::control::{ClientAuth, ServerAccept};
use super::keys::ServerKeySet;
use super::message::WireMessage;
use super::noise::RekeyPolicy;
use super::prologue::{Prologue, TransportKind};
use super::reason::{WireError, WireReason, WireResult};
use super::session::{
    reject_for, AcceptPolicy, ClientHandshake, ClientHandshakeConfig, EstablishedSession, Opened,
    ServerHandshake, SharedSession,
};
use std::sync::Arc;

/// Domain label of [`device_id_for_static_key`].
pub const DEVICE_ID_LABEL: &[u8] = b"agentbase.wire2.device_id";

/// Stable positive device id derived from a device Noise static public key (both ends compute the same value;
/// the Uk dispatch layer keeps using i64 device ids).
pub fn device_id_for_static_key(public: &[u8; 32]) -> i64 {
    use sha2::{Digest, Sha256};
    let d = Sha256::new()
        .chain_update(DEVICE_ID_LABEL)
        .chain_update(public)
        .finalize();
    let id = i64::from_be_bytes(d[..8].try_into().expect("8 bytes")) & i64::MAX;
    if id == 0 {
        1
    } else {
        id
    }
}

/// SHA-256 of a static public key (logged / bound instead of the key itself).
pub fn static_key_hash(public: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(public).into()
}

/// Shared session plus the per-connection send lock.
#[derive(Clone)]
pub struct SessionHandle {
    /// The established session (sync mutex; never held across `.await`).
    pub session: SharedSession,
    /// Serializes "produce frames + enqueue them" for this connection.
    pub send_lock: Arc<futures::lock::Mutex<()>>,
}

impl std::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionHandle").finish_non_exhaustive()
    }
}

impl SessionHandle {
    /// Wrap a freshly established session.
    pub fn new(session: EstablishedSession) -> Self {
        Self {
            session: Arc::new(crate::lock::Mutex::new(session)),
            send_lock: Arc::new(futures::lock::Mutex::new(())),
        }
    }

    /// Seal one message (caller must hold `send_lock` while enqueueing the result).
    pub fn seal(&self, message: &WireMessage) -> WireResult<Vec<Vec<u8>>> {
        self.session.lock().seal(message)
    }

    /// Seal with explicit compression permission.
    pub fn seal_with(
        &self,
        message: &WireMessage,
        allow_compression: bool,
    ) -> WireResult<Vec<Vec<u8>>> {
        self.session.lock().seal_with(message, allow_compression)
    }

    /// Open one inbound frame (caller must hold `send_lock` while enqueueing `outbound`).
    pub fn open(&self, frame: &[u8]) -> WireResult<Opened> {
        self.session.lock().open(frame)
    }

    /// Mark the channel authenticated.
    pub fn set_authenticated(&self, authenticated: bool) {
        self.session.lock().set_authenticated(authenticated);
    }

    /// Marks methods that the serving gateway does not offer on this channel.
    pub fn set_unavailable_methods(&self, methods: &'static [u32]) {
        self.session.lock().set_unavailable_methods(methods);
    }

    /// Whether the capability was selected for this connection's wire2 handshake.
    pub fn has_capability(&self, name: &str) -> bool {
        self.session.lock().has_capability(name)
    }

    /// Fatal error that closed the session, if any.
    pub fn closed(&self) -> Option<WireError> {
        self.session.lock().closed().cloned()
    }
}

/// Client event.
#[derive(Debug)]
pub enum ClientEvent {
    /// Handshake complete (HS_FINISH is in the returned frames).
    Established(ServerAccept),
    /// Application messages.
    Messages(Vec<WireMessage>),
}

enum ClientState {
    Handshaking(Box<ClientHandshake>, ClientAuth),
    Established(SessionHandle),
    Closed(WireError),
}

/// Client endpoint of one connection.
pub struct ClientEndpoint {
    state: ClientState,
}

impl std::fmt::Debug for ClientEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.state {
            ClientState::Handshaking(..) => "handshaking",
            ClientState::Established(_) => "established",
            ClientState::Closed(_) => "closed",
        };
        f.debug_struct("ClientEndpoint")
            .field("state", &state)
            .finish()
    }
}

impl ClientEndpoint {
    /// Start a handshake; returns the endpoint and the HS_INIT frame to send.
    pub fn connect(config: ClientHandshakeConfig, auth: ClientAuth) -> WireResult<(Self, Vec<u8>)> {
        let mut hs = ClientHandshake::new(config)?;
        let init = hs.start()?;
        Ok((
            Self {
                state: ClientState::Handshaking(Box::new(hs), auth),
            },
            init,
        ))
    }

    /// Feed one inbound frame; returns the event and frames to send (in order).
    pub fn on_frame(&mut self, frame: &[u8]) -> WireResult<(ClientEvent, Vec<Vec<u8>>)> {
        match &mut self.state {
            ClientState::Closed(e) => Err(e.clone()),
            ClientState::Handshaking(hs, auth) => match hs.on_response(frame, auth) {
                Ok(done) => {
                    self.state = ClientState::Established(SessionHandle::new(done.session));
                    Ok((
                        ClientEvent::Established(done.accept),
                        vec![done.finish_frame],
                    ))
                }
                Err(e) => {
                    self.state = ClientState::Closed(e.clone());
                    Err(e)
                }
            },
            ClientState::Established(handle) => {
                let opened = handle.open(frame)?;
                Ok((ClientEvent::Messages(opened.messages), opened.outbound))
            }
        }
    }

    /// Session handle once established.
    pub fn session(&self) -> Option<SessionHandle> {
        match &self.state {
            ClientState::Established(h) => Some(h.clone()),
            _ => None,
        }
    }
}

/// Server event.
#[derive(Debug)]
pub enum ServerEvent {
    /// HS_INIT accepted; HS_RESP is in the returned frames.
    Offered {
        /// Validated prologue.
        prologue: Prologue,
        /// Client offer.
        offer: ClientOffer,
    },
    /// Handshake complete; the channel is PENDING_AUTH.
    Established {
        /// msg3 payload.
        auth: ClientAuth,
        /// Device Noise static public key.
        client_static: [u8; 32],
        /// Device id derived from the static key.
        device_id: i64,
        /// Prologue `app_ref` the handshake was bound to (resume tokens are bound to it).
        app_ref: String,
        /// Session handle (also available via [`ServerEndpoint::session`]).
        session: SessionHandle,
    },
    /// Application messages.
    Messages(Vec<WireMessage>),
}

enum ServerState {
    AwaitInit(Box<ServerHandshake>),
    AwaitFinish(Box<ServerHandshake>),
    Established(SessionHandle),
    Closed(WireError),
}

/// Failure of [`ServerEndpoint::on_frame`]: the error plus an optional HS_REJECT frame to send before closing.
#[derive(Debug, Clone)]
pub struct ServerFailure {
    /// The wire error (fatal unless `REQ_*`).
    pub error: WireError,
    /// Plaintext HS_REJECT to send first (handshake-rejectable reasons only).
    pub reject_frame: Option<Vec<u8>>,
}

impl From<ServerFailure> for WireError {
    fn from(f: ServerFailure) -> Self {
        f.error
    }
}

impl From<ServerFailure> for crate::error::ProtocolError {
    fn from(f: ServerFailure) -> Self {
        crate::error::ProtocolError::Wire(f.error)
    }
}

/// Server endpoint of one connection.
pub struct ServerEndpoint {
    policy: Arc<dyn AcceptPolicy>,
    state: ServerState,
}

impl ServerEndpoint {
    /// New endpoint for a connection on `transport`.
    pub fn new(
        keys: Arc<ServerKeySet>,
        policy: Arc<dyn AcceptPolicy>,
        transport: TransportKind,
        rekey: RekeyPolicy,
    ) -> Self {
        Self {
            policy,
            state: ServerState::AwaitInit(Box::new(ServerHandshake::new(keys, transport, rekey))),
        }
    }

    /// Whether the handshake completed.
    pub fn is_established(&self) -> bool {
        matches!(self.state, ServerState::Established(_))
    }

    /// Session handle once established.
    pub fn session(&self) -> Option<SessionHandle> {
        match &self.state {
            ServerState::Established(h) => Some(h.clone()),
            _ => None,
        }
    }

    /// Fatal error that closed the endpoint, if any.
    pub fn closed(&self) -> Option<WireError> {
        match &self.state {
            ServerState::Closed(e) => Some(e.clone()),
            ServerState::Established(h) => h.closed(),
            _ => None,
        }
    }

    /// Feed one inbound frame at `now_us` (UTC µs, for key validity windows).
    pub fn on_frame(
        &mut self,
        frame: &[u8],
        now_us: i64,
    ) -> Result<(ServerEvent, Vec<Vec<u8>>), ServerFailure> {
        let state = std::mem::replace(
            &mut self.state,
            ServerState::Closed(WireError::new(
                WireReason::WireUnexpectedFrame,
                "endpoint busy",
            )),
        );
        let (next, result) = match state {
            ServerState::Closed(e) => (ServerState::Closed(e.clone()), Err(e)),
            ServerState::AwaitInit(mut hs) => {
                let step = hs.on_init(frame, now_us).and_then(|init| {
                    let accept = self.policy.accept(&init.prologue, &init.offer)?;
                    let resp = hs.respond(&accept)?;
                    Ok((
                        ServerEvent::Offered {
                            prologue: init.prologue,
                            offer: init.offer,
                        },
                        vec![resp],
                    ))
                });
                match step {
                    Ok(ok) => (ServerState::AwaitFinish(hs), Ok(ok)),
                    Err(e) => (ServerState::Closed(e.clone()), Err(e)),
                }
            }
            ServerState::AwaitFinish(mut hs) => match hs
                .on_finish(frame)
                .map(|done| (hs.app_ref().unwrap_or_default().to_string(), done))
            {
                Ok((app_ref, done)) => {
                    let handle = SessionHandle::new(done.session);
                    let device_id = device_id_for_static_key(&done.client_static);
                    let event = ServerEvent::Established {
                        auth: done.auth,
                        client_static: done.client_static,
                        device_id,
                        app_ref,
                        session: handle.clone(),
                    };
                    (ServerState::Established(handle), Ok((event, Vec::new())))
                }
                Err(e) => (ServerState::Closed(e.clone()), Err(e)),
            },
            ServerState::Established(handle) => {
                let r = handle
                    .open(frame)
                    .map(|o| (ServerEvent::Messages(o.messages), o.outbound));
                (ServerState::Established(handle), r)
            }
        };
        self.state = next;
        result.map_err(|error| {
            let reject_frame = reject_for(&error, 0);
            ServerFailure {
                error,
                reject_frame,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    //! Connection-level endpoint glue (P2-WIRE item 10: written RED-first, negative cases included).
    use super::*;
    use crate::wire2::frame::{self, FrameType};
    use crate::wire2::keys::{x25519_public, PinnedServerKey};
    use crate::wire2::session::DefaultAcceptPolicy;

    const SERVER: [u8; 32] = [0x71; 32];
    const CLIENT: [u8; 32] = [0x72; 32];
    const NOW: i64 = 1_800_000_000_000_000;

    fn server() -> ServerEndpoint {
        let keys = Arc::new(ServerKeySet::single_active(SERVER, NOW - 1));
        ServerEndpoint::new(
            keys,
            Arc::new(DefaultAcceptPolicy::default()),
            TransportKind::Wss,
            RekeyPolicy::default(),
        )
    }

    fn client() -> (ClientEndpoint, Vec<u8>) {
        let cfg = ClientHandshakeConfig {
            server_key: PinnedServerKey::from_public(x25519_public(&SERVER)),
            app_ref: "app_endpoint_test".into(),
            client_build: "endpoint-tests".into(),
            transport: TransportKind::Wss,
            client_static_private: CLIENT,
            offer: ClientOffer::default(),
            rekey: RekeyPolicy::default(),
        };
        ClientEndpoint::connect(
            cfg,
            ClientAuth {
                access_token: "TEST-ONLY".into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    /// Runs the handshake; returns both endpoints and the server's Established event.
    fn established() -> (ClientEndpoint, ServerEndpoint, ServerEvent) {
        let (mut c, init) = client();
        let mut s = server();
        let (_, resp) = s.on_frame(&init, NOW).unwrap();
        let (_, fin) = c.on_frame(&resp[0]).unwrap();
        let (event, out) = s.on_frame(&fin[0], NOW).unwrap();
        assert!(out.is_empty());
        (c, s, event)
    }

    #[test]
    fn established_event_reports_device_identity_and_app_ref() {
        let (c, s, event) = established();
        match event {
            ServerEvent::Established {
                auth,
                client_static,
                device_id,
                app_ref,
                ..
            } => {
                assert_eq!(client_static, x25519_public(&CLIENT));
                assert_eq!(device_id, device_id_for_static_key(&client_static));
                assert_eq!(
                    app_ref, "app_endpoint_test",
                    "the prologue app_ref travels with the identity (resume binding)"
                );
                assert_eq!(auth.access_token, "TEST-ONLY");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(s.is_established() && s.session().is_some() && c.session().is_some());
        assert!(s.closed().is_none());
    }

    #[test]
    fn device_ids_are_positive_and_key_specific() {
        for seed in 0u8..32 {
            let id = device_id_for_static_key(&x25519_public(&[seed; 32]));
            assert!(id > 0, "seed {seed}");
        }
        assert_ne!(
            device_id_for_static_key(&[1; 32]),
            device_id_for_static_key(&[2; 32])
        );
        assert_eq!(static_key_hash(&[1; 32]).len(), 32);
    }

    #[test]
    fn server_endpoint_stays_closed_with_the_first_error() {
        let mut s = server();
        let finish = frame::encode_frame(FrameType::HsFinish, &[], &[0; 64]).unwrap();
        let first = s.on_frame(&finish, NOW).unwrap_err();
        assert_eq!(first.error.reason, WireReason::WireUnexpectedFrame);
        assert!(
            first.reject_frame.is_none(),
            "non-rejectable reasons send no HS_REJECT"
        );
        let (_, init) = client();
        let again = s.on_frame(&init, NOW).unwrap_err();
        assert_eq!(
            again.error, first.error,
            "a closed endpoint never restarts a handshake"
        );
        assert_eq!(s.closed(), Some(first.error));
        assert!(s.session().is_none() && !s.is_established());
    }

    #[test]
    fn server_endpoint_rejects_a_second_hs_init_after_the_first() {
        let (_c, init) = client();
        let mut s = server();
        s.on_frame(&init, NOW).unwrap();
        assert_eq!(
            s.on_frame(&init, NOW).unwrap_err().error.reason,
            WireReason::WireUnexpectedFrame
        );
    }

    #[test]
    fn mcav_input_gets_an_hs_reject_frame() {
        let mut s = server();
        let mcav = hex::decode("4d4341560001000000000004000000040000000100000000").unwrap();
        let f = s.on_frame(&mcav, NOW).unwrap_err();
        assert_eq!(f.error.reason, WireReason::WireLegacyMcav);
        let reject = frame::decode_frame(
            f.reject_frame.as_ref().expect("HS_REJECT"),
            &Default::default(),
        )
        .unwrap();
        assert_eq!(reject.frame_type, FrameType::HsReject);
        let pe: crate::error::ProtocolError = f.into();
        assert!(matches!(
            pe,
            crate::error::ProtocolError::Wire(WireError {
                reason: WireReason::WireLegacyMcav,
                ..
            })
        ));
    }

    #[test]
    fn client_endpoint_rejects_handshake_frames_after_establishment_and_stays_closed_on_failure() {
        let (mut c, _s, _) = established();
        let resp = frame::encode_frame(FrameType::HsResp, &[], &[0; 48]).unwrap();
        assert_eq!(
            c.on_frame(&resp).unwrap_err().reason,
            WireReason::WireUnexpectedFrame
        );

        let (mut fresh, _init) = client();
        assert!(fresh.session().is_none(), "no session before HS_RESP");
        let record = frame::encode_frame(FrameType::Record, &[], &[0; 16]).unwrap();
        let first = fresh.on_frame(&record).unwrap_err();
        assert_eq!(first.reason, WireReason::WireUnexpectedFrame);
        assert_eq!(
            fresh.on_frame(&resp).unwrap_err(),
            first,
            "closed client endpoints keep the first error"
        );
        assert!(format!("{fresh:?}").contains("closed"));
    }

    #[test]
    fn records_flow_both_ways_after_establishment() {
        let (mut c, mut s, _) = established();
        let handle = s.session().unwrap();
        handle.set_authenticated(true);
        let ping = crate::wire2::WireMessage::new(
            crate::wire2::Fields::Ping {
                ping_id: 1,
                sent_at_us: 2,
            },
            vec![],
        );
        let frames = c.session().unwrap().seal(&ping).unwrap();
        let (event, out) = s.on_frame(&frames[0], NOW).unwrap();
        assert!(
            matches!(event, ServerEvent::Messages(ref m) if m.is_empty()),
            "PING is answered by the session"
        );
        let (event, _) = c.on_frame(&out[0]).unwrap();
        assert!(matches!(event, ClientEvent::Messages(ref m) if m.len() == 1));
        assert!(format!("{handle:?}").contains("SessionHandle"));
    }
}
