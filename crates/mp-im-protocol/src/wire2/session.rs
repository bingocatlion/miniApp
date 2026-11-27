//! Sans-IO wire2 sessions (wire2-spec §4–§6, §11–§13).
//!
//! * [`ClientHandshake`] / [`ServerHandshake`] drive the three Noise XK frames and produce an
//!   [`EstablishedSession`].
//! * [`EstablishedSession`] seals messages into RECORD frames (fragmentation, rekey announcements, nonce
//!   ceiling, compression only when negotiated) and opens RECORD frames back into messages (exact-nonce AEAD,
//!   reassembly, direction checks, strictly increasing request ids, concurrency limit, keepalive echo, PUSH
//!   sequencing/window). Any fatal error poisons the session: every later call fails with the same reason.
//!
//! No I/O happens here; adapters ([`super::channel`], `MessageClient`, `MessageServer`, the backend WebSocket
//! actor) move the returned frames. Callers must send frames in the order they are returned and must not
//! interleave frames of two `seal`/`open` calls (hold one send lock per connection around call + send).

use super::compress;
use super::control::{self, ClientAuth, ClientOffer, Compression, ServerAccept, Status};
use super::frame::{self, FrameLimits, FrameType};
use super::keys::{PinnedServerKey, ServerKeySet};
use super::message::{Fields, MessageKind, MessageLimits, WireMessage};
use super::noise::{NoiseInitiator, NoiseResponder, NoiseTransport, RekeyPolicy, KEY_LEN};
use super::prologue::{Prologue, TransportKind};
use super::reason::{WireError, WireReason, WireResult};
use super::record::{self, Reassembler};
use crate::time::{Duration, Instant};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

/// Protocol defaults (wire2-spec §6, §12, §13).
pub mod defaults {
    /// Client PING interval without outbound traffic.
    pub const PING_INTERVAL_MS: u32 = 25_000;
    /// Single PONG timeout (does not close by itself).
    pub const PONG_TIMEOUT_MS: u32 = 10_000;
    /// Client declares the connection dead after this long without inbound records.
    pub const CLIENT_DEAD_AFTER_MS: u32 = 75_000;
    /// Server idle timeout (GOAWAY IDLE_TIMEOUT).
    pub const SERVER_IDLE_TIMEOUT_MS: u32 = 90_000;
    /// Pending-auth timeout (SESSION_AUTH_TIMEOUT).
    pub const PENDING_AUTH_TIMEOUT_MS: u32 = 60_000;
    /// Handshake timeout (HS_TIMEOUT).
    pub const HANDSHAKE_TIMEOUT_MS: u32 = 10_000;
    /// Concurrent requests on an authenticated channel.
    pub const MAX_CONCURRENT_REQUESTS: u32 = 64;
    /// Concurrent requests on a pending-auth channel.
    pub const PENDING_MAX_CONCURRENT_REQUESTS: u32 = 4;
    /// Default PUSH credit.
    pub const PUSH_WINDOW: u32 = 256;
    /// Largest PUSH credit a client may request.
    pub const MAX_PUSH_WINDOW: u32 = 1_024;
    /// Server buffer once the window is full (messages).
    pub const PUSH_BUFFER_MESSAGES: usize = 1_024;
    /// Server buffer once the window is full (bytes).
    pub const PUSH_BUFFER_BYTES: usize = 4 * 1024 * 1024;
    /// Client acks after this many pushes ...
    pub const PUSH_ACK_EVERY: u64 = 32;
    /// ... or this long after the first unacked push.
    pub const PUSH_ACK_MAX_DELAY_MS: u64 = 500;
}

/// Which end of the connection a session belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Initiator (SDK).
    Client,
    /// Responder (Edge).
    Server,
}

/// Session shared between an inbound handler and outbound sinks of one connection.
pub type SharedSession = Arc<crate::lock::Mutex<EstablishedSession>>;

/// Result of [`EstablishedSession::open`].
#[derive(Debug, Default)]
pub struct Opened {
    /// Messages for the application (REKEY and auto-answered PINGs are consumed).
    pub messages: Vec<WireMessage>,
    /// Frames the session produced in response (PONG, per-request ERROR, released PUSHes); send them now, in
    /// order, before any other frame.
    pub outbound: Vec<Vec<u8>>,
}

/// Server push state carried from a detached connection into a resumed one (wire2-spec §14): the push counter
/// continues and every PUSH the client has not acknowledged is replayed with its original `push_seq`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushResumeState {
    /// Next `push_seq` the logical session will assign.
    pub next_push_seq: u64,
    /// Highest `push_seq` the client acknowledged on the detached connection.
    pub peer_acked_push_seq: u64,
    /// Sent but unacknowledged PUSHes as `(push_seq, unsequenced serialized message)`, ascending.
    pub unacked: Vec<(u64, Vec<u8>)>,
    /// PUSHes still buffered behind the window (unsequenced serialized messages), in order.
    pub buffered: Vec<Vec<u8>>,
}

impl PushResumeState {
    /// First `push_seq` a resume with `last_acked_push_seq` replays; `None` when the client claims an ack beyond
    /// what was ever sent (the resume is then rejected).
    pub fn replay_from(&self, last_acked_push_seq: u64) -> Option<u64> {
        let sent = self.next_push_seq.saturating_sub(1);
        (last_acked_push_seq <= sent).then(|| last_acked_push_seq.max(self.peer_acked_push_seq) + 1)
    }
}

/// An established wire2 session (after `Split()`).
pub struct EstablishedSession {
    role: Role,
    transport: NoiseTransport,
    reassembler: Reassembler,
    authenticated: bool,
    compression: bool,
    capabilities: Vec<String>,
    max_concurrent: u32,
    pending_max_concurrent: u32,
    closed: Option<WireError>,
    last_inbound: Instant,
    // client side
    next_request_id: u64,
    highest_push_seq: u64,
    acked_push_seq_sent: u64,
    first_unacked_at: Option<Instant>,
    // server side
    unavailable_methods: &'static [u32],
    last_request_id: u64,
    inflight: BTreeSet<u64>,
    cancelled: BTreeSet<u64>,
    streaming: BTreeSet<u64>,
    unacked_pushes: VecDeque<(u64, Vec<u8>)>,
    next_push_seq: u64,
    peer_acked_push_seq: u64,
    push_window: u32,
    push_buffer: VecDeque<Vec<u8>>,
    push_buffer_bytes: usize,
}

impl std::fmt::Debug for EstablishedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EstablishedSession")
            .field("role", &self.role)
            .field("authenticated", &self.authenticated)
            .field("closed", &self.closed)
            .field("transport", &self.transport)
            .finish_non_exhaustive()
    }
}

impl EstablishedSession {
    fn new(
        role: Role,
        transport: NoiseTransport,
        compression: bool,
        push_window: u32,
        max_concurrent: u32,
        capabilities: Vec<String>,
        now: Instant,
    ) -> Self {
        Self {
            role,
            transport,
            reassembler: Reassembler::new(),
            authenticated: false,
            compression,
            capabilities,
            max_concurrent,
            pending_max_concurrent: defaults::PENDING_MAX_CONCURRENT_REQUESTS,
            closed: None,
            last_inbound: now,
            next_request_id: 1,
            highest_push_seq: 0,
            acked_push_seq_sent: 0,
            first_unacked_at: None,
            unavailable_methods: &[],
            last_request_id: 0,
            inflight: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            streaming: BTreeSet::new(),
            unacked_pushes: VecDeque::new(),
            next_push_seq: 1,
            peer_acked_push_seq: 0,
            push_window: push_window.clamp(1, defaults::MAX_PUSH_WINDOW),
            push_buffer: VecDeque::new(),
            push_buffer_bytes: 0,
        }
    }

    /// Role of this end.
    pub fn role(&self) -> Role {
        self.role
    }

    /// Whether the channel left PENDING_AUTH.
    pub fn is_authenticated(&self) -> bool {
        self.authenticated
    }

    /// Mark the channel authenticated (raises the message limit to 1 MiB and the concurrency limit).
    pub fn set_authenticated(&mut self, authenticated: bool) {
        self.authenticated = authenticated;
    }

    /// Records the server's unavailable request methods before it admits application frames.
    pub(super) fn set_unavailable_methods(&mut self, methods: &'static [u32]) {
        self.unavailable_methods = methods;
    }

    /// Whether zstd was negotiated.
    pub fn compression_negotiated(&self) -> bool {
        self.compression
    }

    /// Return whether this connection's handshake selected the capability.
    pub(super) fn has_capability(&self, name: &str) -> bool {
        self.capabilities
            .iter()
            .any(|capability| capability == name)
    }

    /// Current inbound message limits.
    pub fn limits(&self) -> MessageLimits {
        if self.authenticated {
            MessageLimits::AUTHENTICATED
        } else {
            MessageLimits::PENDING_AUTH
        }
    }

    /// Fatal error that closed the session, if any.
    pub fn closed(&self) -> Option<&WireError> {
        self.closed.as_ref()
    }

    /// Client static public key (server side) / server static key (client side).
    pub fn remote_static(&self) -> Option<[u8; KEY_LEN]> {
        self.transport.remote_static()
    }

    /// Handshake hash (channel binding for higher layers).
    pub fn handshake_hash(&self) -> &[u8] {
        self.transport.handshake_hash()
    }

    /// Time of the last successfully opened record.
    pub fn last_inbound(&self) -> Instant {
        self.last_inbound
    }

    /// Client: allocate the next request id (strictly increasing from 1 per connection).
    pub fn next_request_id(&mut self) -> u64 {
        let id = self.next_request_id;
        self.next_request_id += 1;
        id
    }

    /// Server: number of requests waiting for a RESPONSE/ERROR.
    pub fn inflight_requests(&self) -> usize {
        self.inflight.len()
    }

    /// Client: highest push_seq received (the resume point sent in msg3 `last_acked_push_seq`).
    pub fn highest_push_seq(&self) -> u64 {
        self.highest_push_seq
    }

    /// Client: highest push_seq already acknowledged with PUSH_ACK.
    pub fn acked_push_seq_sent(&self) -> u64 {
        self.acked_push_seq_sent
    }

    /// Server: highest push_seq the client acknowledged.
    pub fn peer_acked_push_seq(&self) -> u64 {
        self.peer_acked_push_seq
    }

    /// Server: PUSHes buffered because the client's window is full.
    pub fn buffered_pushes(&self) -> usize {
        self.push_buffer.len()
    }

    /// Seal one message into RECORD frames (empty when a PUSH was buffered behind the window or a response to a
    /// cancelled request was dropped). Compresses when negotiated; use [`Self::seal_with`] to forbid it.
    pub fn seal(&mut self, message: &WireMessage) -> WireResult<Vec<Vec<u8>>> {
        self.seal_inner(message, self.compression, Instant::now())
    }

    /// Seal with explicit compression permission (credential-bearing methods pass `false`, wire2-spec §7).
    pub fn seal_with(
        &mut self,
        message: &WireMessage,
        allow_compression: bool,
    ) -> WireResult<Vec<Vec<u8>>> {
        self.seal_inner(
            message,
            self.compression && allow_compression,
            Instant::now(),
        )
    }

    /// Seal an already serialized message (registry sinks). A PUSH with `push_seq` 0 is numbered here.
    pub fn seal_bytes(&mut self, encoded: &[u8]) -> WireResult<Vec<Vec<u8>>> {
        self.check_open()?;
        let decoded = WireMessage::decode(encoded, &MessageLimits::AUTHENTICATED).or_else(|e| {
            match (encoded.first(), e.reason) {
                // an unsequenced PUSH (push_seq 0) is valid input for the sealing layer only
                (Some(&k), WireReason::MsgInvalidField) if k == MessageKind::Push as u8 => {
                    let mut probe = encoded.to_vec();
                    probe[4..12].copy_from_slice(&1u64.to_be_bytes());
                    WireMessage::decode(&probe, &MessageLimits::AUTHENTICATED).map(|mut d| {
                        if let Fields::Push { push_seq, .. } = &mut d.message.fields {
                            *push_seq = 0;
                        }
                        d
                    })
                }
                _ => Err(e),
            }
        })?;
        let compress = self.compression && decoded.compressed;
        self.seal_inner(&decoded.message, compress, Instant::now())
    }

    /// Seal at an explicit instant (rekey age tests).
    pub fn seal_at(&mut self, message: &WireMessage, now: Instant) -> WireResult<Vec<Vec<u8>>> {
        self.seal_inner(message, self.compression, now)
    }

    fn check_open(&self) -> WireResult<()> {
        match &self.closed {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn poison(&mut self, e: WireError) -> WireError {
        if e.reason.is_fatal() && self.closed.is_none() {
            tracing::warn!(target: "im_protocol::wire2", reason = %e.reason, detail = %e.detail, "wire2 session closed");
            self.closed = Some(e.clone());
        }
        e
    }

    fn seal_inner(
        &mut self,
        message: &WireMessage,
        compress: bool,
        now: Instant,
    ) -> WireResult<Vec<Vec<u8>>> {
        self.check_open()?;
        if self.role == Role::Server {
            match message.fields {
                Fields::Push { push_seq: 0, .. } => return self.seal_push(message, compress, now),
                Fields::Push { .. } => {
                    return Err(err(
                        WireReason::MsgInvalidField,
                        "server pushes are numbered by the session (push_seq 0)",
                    ))
                }
                Fields::Response { request_id, .. } | Fields::Error { request_id, .. }
                    if request_id != 0 =>
                {
                    // a RESPONSE completes a unary request; a server-stream stays open until END_STREAM or ERROR
                    let completes = message.kind() == MessageKind::Error
                        || message.end_stream
                        || !self.streaming.contains(&request_id);
                    if self.cancelled.contains(&request_id) {
                        if completes {
                            self.cancelled.remove(&request_id);
                            self.streaming.remove(&request_id);
                        }
                        tracing::debug!(target: "im_protocol::wire2", request_id, "dropping response to a cancelled request");
                        return Ok(Vec::new());
                    }
                    if completes {
                        self.inflight.remove(&request_id);
                        self.streaming.remove(&request_id);
                    }
                }
                _ => {}
            }
        }
        let encoded = message.encode_with(compress && message.kind().has_body())?;
        self.seal_encoded(&encoded, now)
    }

    /// Fragment + encrypt one serialized message, announcing REKEY first when the policy requires it.
    fn seal_encoded(&mut self, encoded: &[u8], now: Instant) -> WireResult<Vec<Vec<u8>>> {
        let mut frames = Vec::new();
        if self.transport.rekey_due(now) {
            let rekey = WireMessage::new(Fields::Rekey, Vec::new()).encode()?;
            frames.push(
                self.encrypt_record(&record::fragment(&rekey, record::MAX_RECORD_PLAINTEXT)[0])?,
            );
            self.transport.rekey_outgoing(now);
            tracing::debug!(target: "im_protocol::wire2", role = ?self.role, "sending key rotated (REKEY)");
        }
        for plain in record::fragment(encoded, record::MAX_RECORD_PLAINTEXT) {
            frames.push(self.encrypt_record(&plain)?);
        }
        Ok(frames)
    }

    fn encrypt_record(&mut self, plain: &[u8]) -> WireResult<Vec<u8>> {
        let ct = self.transport.encrypt(plain).map_err(|e| self.poison(e))?;
        frame::encode_frame(FrameType::Record, &[], &ct)
    }

    fn push_in_flight(&self) -> u64 {
        (self.next_push_seq - 1).saturating_sub(self.peer_acked_push_seq)
    }

    fn seal_push(
        &mut self,
        message: &WireMessage,
        compress: bool,
        now: Instant,
    ) -> WireResult<Vec<Vec<u8>>> {
        let unsequenced = message.encode_unsequenced(compress)?;
        if self.push_buffer.is_empty() && self.push_in_flight() < u64::from(self.push_window) {
            return self.send_sequenced(unsequenced, now);
        }
        if self.push_buffer.len() >= defaults::PUSH_BUFFER_MESSAGES
            || self.push_buffer_bytes + unsequenced.len() > defaults::PUSH_BUFFER_BYTES
        {
            // overflow: drop the buffer and tell the client to resync from persistent updates (wire2-spec §13)
            tracing::warn!(target: "im_protocol::wire2", buffered = self.push_buffer.len(), "push buffer overflow; sending WAKEUP(PUSH_OVERFLOW)");
            self.push_buffer.clear();
            self.push_buffer_bytes = 0;
            let wakeup = WireMessage::new(
                Fields::Wakeup {
                    reason: control::wakeup_reason::PUSH_OVERFLOW,
                },
                Vec::new(),
            )
            .encode()?;
            return self.seal_encoded(&wakeup, now);
        }
        self.push_buffer_bytes += unsequenced.len();
        self.push_buffer.push_back(unsequenced);
        Ok(Vec::new())
    }

    fn send_sequenced(&mut self, unsequenced: Vec<u8>, now: Instant) -> WireResult<Vec<Vec<u8>>> {
        let seq = self.next_push_seq;
        self.next_push_seq += 1;
        self.send_numbered(seq, unsequenced, now)
    }

    /// Seal a PUSH with an explicit `push_seq` and keep it until acknowledged (resume replay).
    fn send_numbered(
        &mut self,
        seq: u64,
        unsequenced: Vec<u8>,
        now: Instant,
    ) -> WireResult<Vec<Vec<u8>>> {
        let mut numbered = unsequenced.clone();
        numbered[super::message::MSG_HEADER_LEN..super::message::MSG_HEADER_LEN + 8]
            .copy_from_slice(&seq.to_be_bytes());
        self.unacked_pushes.push_back((seq, unsequenced));
        self.seal_encoded(&numbered, now)
    }

    fn release_pushes(&mut self, now: Instant) -> WireResult<Vec<Vec<u8>>> {
        let mut frames = Vec::new();
        while self.push_in_flight() < u64::from(self.push_window) {
            let Some(next) = self.push_buffer.pop_front() else {
                break;
            };
            self.push_buffer_bytes -= next.len();
            frames.extend(self.send_sequenced(next, now)?);
        }
        Ok(frames)
    }

    /// Open one inbound frame.
    pub fn open(&mut self, frame_bytes: &[u8]) -> WireResult<Opened> {
        self.check_open()?;
        let now = Instant::now();
        self.open_inner(frame_bytes, now)
            .map_err(|e| self.poison(e))
    }

    fn open_inner(&mut self, frame_bytes: &[u8], now: Instant) -> WireResult<Opened> {
        let frame = frame::decode_frame(frame_bytes, &FrameLimits::default())?;
        if frame.frame_type != FrameType::Record {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                format!("{:?} after the handshake", frame.frame_type),
            ));
        }
        let plain = self.transport.decrypt(&frame.body)?;
        self.last_inbound = now;
        let limits = self.limits();
        let mut opened = Opened::default();
        let Some(bytes) = self.reassembler.push(&plain, limits.max_message)? else {
            return Ok(opened);
        };
        let message = WireMessage::decode(&bytes, &limits)?.message;
        let kind = message.kind();
        if !inbound_allowed(self.role, kind) {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                format!("{} not allowed towards the {:?}", kind.name(), self.role),
            ));
        }
        match message.fields {
            Fields::Rekey => {
                self.transport.rekey_incoming();
                tracing::debug!(target: "im_protocol::wire2", role = ?self.role, "receiving key rotated (REKEY)");
            }
            Fields::Ping {
                ping_id,
                sent_at_us,
            } => {
                let pong = WireMessage::new(
                    Fields::Pong {
                        ping_id,
                        sent_at_us,
                    },
                    Vec::new(),
                )
                .encode()?;
                opened.outbound.extend(self.seal_encoded(&pong, now)?);
            }
            Fields::Request {
                request_id,
                method_id,
                ..
            } => {
                if request_id <= self.last_request_id {
                    return Err(err(
                        WireReason::MsgRequestIdReused,
                        format!("request_id {request_id} <= {}", self.last_request_id),
                    ));
                }
                self.last_request_id = request_id;
                let limit = if self.authenticated {
                    self.max_concurrent
                } else {
                    self.pending_max_concurrent
                };
                if self.unavailable_methods.contains(&method_id) {
                    let error =
                        request_error(request_id, method_id, WireReason::ReqMethodUnknown, 0)
                            .encode()?;
                    opened.outbound.extend(self.seal_encoded(&error, now)?);
                } else if !self.authenticated && !super::auth::pending_auth_allows(method_id) {
                    // wire2-spec §11: a PENDING_AUTH channel only reaches the allowlisted methods
                    tracing::debug!(target: "im_protocol::wire2", request_id, method_id, "REQ_AUTH_REQUIRED on a pending channel");
                    let e = request_error(request_id, method_id, WireReason::ReqAuthRequired, 0)
                        .encode()?;
                    opened.outbound.extend(self.seal_encoded(&e, now)?);
                } else if self.inflight.len() >= limit as usize {
                    let e = request_error(
                        request_id,
                        method_id,
                        WireReason::ReqConcurrencyLimit,
                        1_000,
                    )
                    .encode()?;
                    opened.outbound.extend(self.seal_encoded(&e, now)?);
                } else {
                    self.inflight.insert(request_id);
                    opened.messages.push(message);
                }
            }
            Fields::Cancel { request_id } => {
                if self.inflight.remove(&request_id) {
                    self.cancelled.insert(request_id);
                }
                opened.messages.push(message);
            }
            Fields::PushAck { acked_push_seq } => {
                if acked_push_seq >= self.next_push_seq {
                    return Err(err(
                        WireReason::MsgInvalidField,
                        format!(
                            "PUSH_ACK {acked_push_seq} beyond sent {}",
                            self.next_push_seq - 1
                        ),
                    ));
                }
                self.peer_acked_push_seq = self.peer_acked_push_seq.max(acked_push_seq);
                while self
                    .unacked_pushes
                    .front()
                    .is_some_and(|(seq, _)| *seq <= self.peer_acked_push_seq)
                {
                    self.unacked_pushes.pop_front();
                }
                opened.outbound.extend(self.release_pushes(now)?);
            }
            Fields::Push { push_seq, .. } => {
                if push_seq > self.highest_push_seq {
                    self.highest_push_seq = push_seq;
                }
                if self.first_unacked_at.is_none() {
                    self.first_unacked_at = Some(now);
                }
                opened.messages.push(message);
            }
            _ => opened.messages.push(message),
        }
        Ok(opened)
    }

    /// Client: a cumulative PUSH_ACK when one is due (32 pushes or 500 ms), else `None`.
    pub fn push_ack_due(&mut self, now: Instant) -> Option<WireMessage> {
        let unacked = self
            .highest_push_seq
            .saturating_sub(self.acked_push_seq_sent);
        if unacked == 0 {
            return None;
        }
        let waited = self
            .first_unacked_at
            .map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
        if unacked < defaults::PUSH_ACK_EVERY
            && waited < Duration::from_millis(defaults::PUSH_ACK_MAX_DELAY_MS)
        {
            return None;
        }
        self.acked_push_seq_sent = self.highest_push_seq;
        self.first_unacked_at = None;
        Some(WireMessage::new(
            Fields::PushAck {
                acked_push_seq: self.highest_push_seq,
            },
            Vec::new(),
        ))
    }

    /// Server: snapshot of the push state for [`super::resume::ResumeStore::detach`].
    pub fn push_resume_state(&self) -> PushResumeState {
        PushResumeState {
            next_push_seq: self.next_push_seq,
            peer_acked_push_seq: self.peer_acked_push_seq,
            unacked: self.unacked_pushes.iter().cloned().collect(),
            buffered: self.push_buffer.iter().cloned().collect(),
        }
    }

    /// Server: continue a resumed logical session. Restores the push counter, replays every PUSH with
    /// `push_seq > last_acked_push_seq` (original numbers, in order) and re-queues the buffered ones. Returns the
    /// first replayed `push_seq` (`SessionState.replay_from_push_seq`) and the frames to send after the SESSION.
    pub fn resume_pushes(
        &mut self,
        state: PushResumeState,
        last_acked_push_seq: u64,
    ) -> WireResult<(u64, Vec<Vec<u8>>)> {
        self.check_open()?;
        let sent = state.next_push_seq.saturating_sub(1);
        if last_acked_push_seq > sent {
            // a local refusal (→ RESUME_REJECTED), not a reason to poison the new session
            return Err(err(
                WireReason::MsgInvalidField,
                format!("resume ack {last_acked_push_seq} beyond sent {sent}"),
            ));
        }
        let acked = last_acked_push_seq.max(state.peer_acked_push_seq);
        self.next_push_seq = state.next_push_seq.max(1);
        self.peer_acked_push_seq = acked;
        self.unacked_pushes.clear();
        self.push_buffer.clear();
        self.push_buffer_bytes = 0;
        let now = Instant::now();
        let mut frames = Vec::new();
        for (seq, unsequenced) in state.unacked.into_iter().filter(|(seq, _)| *seq > acked) {
            frames.extend(self.send_numbered(seq, unsequenced, now)?);
        }
        for unsequenced in state.buffered {
            self.push_buffer_bytes += unsequenced.len();
            self.push_buffer.push_back(unsequenced);
        }
        frames.extend(self.release_pushes(now)?);
        tracing::debug!(target: "im_protocol::wire2", replay_from = acked + 1, replayed = frames.len(), "push state resumed");
        Ok((acked + 1, frames))
    }

    /// Server: mark an in-flight request as a server-stream: RESPONSEs without END_STREAM keep it open until a
    /// RESPONSE with END_STREAM or an ERROR completes it (wire2-spec §6.3).
    pub fn begin_stream(&mut self, request_id: u64) -> WireResult<()> {
        self.check_open()?;
        if !self.inflight.contains(&request_id) {
            return Err(err(
                WireReason::MsgInvalidField,
                format!("request {request_id} is not in flight"),
            ));
        }
        self.streaming.insert(request_id);
        Ok(())
    }

    /// Test-only: access the transport (nonce exhaustion tests).
    #[cfg(test)]
    pub(crate) fn transport_mut(&mut self) -> &mut NoiseTransport {
        &mut self.transport
    }
}

/// Client handshake configuration.
#[derive(Clone)]
pub struct ClientHandshakeConfig {
    /// Pinned server key (from the signed key-set or trusted SDK config).
    pub server_key: PinnedServerKey,
    /// Application ref for the prologue.
    pub app_ref: String,
    /// Client build string (≤ 128 bytes).
    pub client_build: String,
    /// Bearer.
    pub transport: TransportKind,
    /// Device Noise static private key (ADR-0003).
    pub client_static_private: [u8; KEY_LEN],
    /// Capability offer (msg1; no credentials).
    pub offer: ClientOffer,
    /// Rekey policy.
    pub rekey: RekeyPolicy,
}

impl std::fmt::Debug for ClientHandshakeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientHandshakeConfig")
            .field("server_key_id", &hex::encode(self.server_key.key_id))
            .field("app_ref", &self.app_ref)
            .field("transport", &self.transport)
            .finish_non_exhaustive()
    }
}

/// Outcome of a completed client handshake.
#[derive(Debug)]
pub struct ClientHandshakeDone {
    /// HS_FINISH frame to send.
    pub finish_frame: Vec<u8>,
    /// Server parameters.
    pub accept: ServerAccept,
    /// The session (send HS_FINISH before sealing anything).
    pub session: EstablishedSession,
}

/// Client (initiator) handshake state machine.
pub struct ClientHandshake {
    config: ClientHandshakeConfig,
    noise: Option<NoiseInitiator>,
    started: bool,
    prologue: Vec<u8>,
}

impl ClientHandshake {
    /// Prepare a handshake.
    pub fn new(config: ClientHandshakeConfig) -> WireResult<Self> {
        let prologue = Prologue {
            app_ref: config.app_ref.clone(),
            server_key_id: config.server_key.key_id,
            client_build: config.client_build.clone(),
            transport: config.transport,
        }
        .encode()?;
        let noise = NoiseInitiator::new(
            &prologue,
            &config.client_static_private,
            &config.server_key.public,
        )?;
        Ok(Self {
            config,
            noise: Some(noise),
            started: false,
            prologue,
        })
    }

    /// HS_INIT frame (prologue TLVs + msg1).
    pub fn start(&mut self) -> WireResult<Vec<u8>> {
        use prost::Message as _;
        if self.started {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                "handshake already started",
            ));
        }
        let noise = self
            .noise
            .as_mut()
            .ok_or_else(|| err(WireReason::WireUnexpectedFrame, "handshake finished"))?;
        let msg1 = noise.write_msg1(&self.config.offer.encode_to_vec())?;
        self.started = true;
        frame::encode_frame(FrameType::HsInit, &self.prologue, &msg1)
    }

    /// Handle the server's HS_RESP (or HS_REJECT) and produce HS_FINISH carrying `auth`.
    pub fn on_response(
        &mut self,
        frame_bytes: &[u8],
        auth: &ClientAuth,
    ) -> WireResult<ClientHandshakeDone> {
        use prost::Message as _;
        if !self.started || self.noise.is_none() {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                "no handshake in progress",
            ));
        }
        let frame = frame::decode_frame(frame_bytes, &FrameLimits::default())?;
        match frame.frame_type {
            FrameType::HsReject => {
                // unauthenticated advisory: report it, never downgrade because of it (wire2-spec §4.6)
                let reject = frame::decode_reject(&frame.body)?;
                let reason = reject.reason.unwrap_or(WireReason::WireUnexpectedFrame);
                self.noise = None;
                return Err(err(
                    reason,
                    format!(
                        "server rejected handshake (advisory, retry_after_ms={})",
                        reject.retry_after_ms
                    ),
                ));
            }
            FrameType::HsResp => {}
            other => {
                return Err(err(
                    WireReason::WireUnexpectedFrame,
                    format!("{other:?} instead of HS_RESP"),
                ))
            }
        }
        let mut noise = self.noise.take().expect("checked above");
        let payload = noise.read_msg2(&frame.body)?;
        let accept = ServerAccept::decode(payload.as_slice())
            .map_err(|e| err(WireReason::HsDecryptFailed, format!("ServerAccept: {e}")))?;
        let zstd = accept.compression == Compression::Zstd as i32;
        if zstd
            && !self
                .config
                .offer
                .compression
                .contains(&(Compression::Zstd as i32))
        {
            return Err(err(
                WireReason::MsgCompressionInvalid,
                "server selected zstd that was not offered",
            ));
        }
        let msg3 = noise.write_msg3(&auth.encode_to_vec())?;
        let finish_frame = frame::encode_frame(FrameType::HsFinish, &[], &msg3)?;
        let transport = noise.into_transport(self.config.rekey, Instant::now())?;
        let session = EstablishedSession::new(
            Role::Client,
            transport,
            zstd,
            defaults::PUSH_WINDOW,
            defaults::MAX_CONCURRENT_REQUESTS,
            accept.capabilities.clone(),
            Instant::now(),
        );
        tracing::info!(target: "im_protocol::wire2", server_key_id = %hex::encode(self.config.server_key.key_id), compression = zstd, "wire2 client handshake complete");
        Ok(ClientHandshakeDone {
            finish_frame,
            accept,
            session,
        })
    }
}

/// Server admission policy for HS_INIT (app check, capability selection, limits).
pub trait AcceptPolicy: Send + Sync {
    /// Decide on a client offer; `Err(HsAppUnknown | HsRateLimited | …)` rejects with HS_REJECT.
    fn accept(&self, prologue: &Prologue, offer: &ClientOffer) -> WireResult<ServerAccept>;
}

/// Default policy: any app, capability intersection with `capabilities`, zstd when both sides can, spec limits.
#[derive(Debug, Clone, Default)]
pub struct DefaultAcceptPolicy {
    /// Server-supported capability names.
    pub capabilities: Vec<String>,
    /// Allowed app refs (`None` = any).
    pub apps: Option<Vec<String>>,
    /// Lowest contract release still served.
    pub min_compatible_contract_release_id: String,
}

impl AcceptPolicy for DefaultAcceptPolicy {
    fn accept(&self, prologue: &Prologue, offer: &ClientOffer) -> WireResult<ServerAccept> {
        if let Some(apps) = &self.apps {
            if !apps.iter().any(|a| a == &prologue.app_ref) {
                return Err(err(
                    WireReason::HsAppUnknown,
                    "app_ref not served by this edge",
                ));
            }
        }
        let capabilities = offer
            .capabilities
            .iter()
            .filter(|c| self.capabilities.contains(c))
            .cloned()
            .collect();
        let zstd =
            compress::zstd_available() && offer.compression.contains(&(Compression::Zstd as i32));
        let max_message = MessageLimits::AUTHENTICATED.max_message as u32;
        let server_time_us = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as i64)
            .unwrap_or_default();
        Ok(ServerAccept {
            connection_id: random_connection_id(),
            capabilities,
            min_compatible_contract_release_id: self.min_compatible_contract_release_id.clone(),
            max_message_bytes: if offer.max_message_bytes == 0 {
                max_message
            } else {
                offer.max_message_bytes.min(max_message)
            },
            max_concurrent_requests: defaults::MAX_CONCURRENT_REQUESTS,
            ping_interval_ms: defaults::PING_INTERVAL_MS,
            idle_timeout_ms: defaults::SERVER_IDLE_TIMEOUT_MS,
            server_time_us,
            compression: if zstd {
                Compression::Zstd as i32
            } else {
                Compression::None as i32
            },
            pending_auth_timeout_ms: defaults::PENDING_AUTH_TIMEOUT_MS,
        })
    }
}

/// 16 random bytes as hex: an opaque support/log token, not a resource ref.
fn random_connection_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    format!("wcn-{}", hex::encode(b))
}

/// What the server learned from HS_INIT.
#[derive(Debug, Clone)]
pub struct ServerInit {
    /// Validated prologue.
    pub prologue: Prologue,
    /// Client offer (msg1 payload).
    pub offer: ClientOffer,
}

/// Outcome of a completed server handshake.
#[derive(Debug)]
pub struct ServerHandshakeDone {
    /// msg3 payload.
    pub auth: ClientAuth,
    /// Client static public key (device Noise key).
    pub client_static: [u8; KEY_LEN],
    /// The session (PENDING_AUTH until the caller authenticates it).
    pub session: EstablishedSession,
}

/// Server (responder) handshake state machine.
pub struct ServerHandshake {
    keys: Arc<ServerKeySet>,
    transport: TransportKind,
    rekey: RekeyPolicy,
    noise: Option<NoiseResponder>,
    init: Option<ServerInit>,
    accept: Option<ServerAccept>,
}

impl ServerHandshake {
    /// New handshake for one connection on `transport`.
    pub fn new(keys: Arc<ServerKeySet>, transport: TransportKind, rekey: RekeyPolicy) -> Self {
        Self {
            keys,
            transport,
            rekey,
            noise: None,
            init: None,
            accept: None,
        }
    }

    /// Validate HS_INIT (frame, prologue, key id) and read msg1.
    pub fn on_init(&mut self, frame_bytes: &[u8], now_us: i64) -> WireResult<ServerInit> {
        use prost::Message as _;
        if self.noise.is_some() || self.init.is_some() {
            return Err(err(WireReason::WireUnexpectedFrame, "second HS_INIT"));
        }
        let frame = frame::decode_frame(frame_bytes, &FrameLimits::default())?;
        if frame.frame_type != FrameType::HsInit {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                format!("{:?} before HS_INIT", frame.frame_type),
            ));
        }
        let prologue = Prologue::parse(&frame.ext)?;
        if prologue.transport != self.transport {
            return Err(err(
                WireReason::WireHeaderExtInvalid,
                "prologue transport does not match the bearer",
            ));
        }
        let key = self
            .keys
            .lookup_for_handshake(&prologue.server_key_id, now_us)?;
        let mut noise = NoiseResponder::new(&frame.ext, key.private())?;
        let payload = noise.read_msg1(&frame.body)?;
        let offer = ClientOffer::decode(payload.as_slice())
            .map_err(|e| err(WireReason::HsDecryptFailed, format!("ClientOffer: {e}")))?;
        tracing::debug!(target: "im_protocol::wire2", app_ref = %prologue.app_ref, key_id = %hex::encode(prologue.server_key_id), client_build = %prologue.client_build, "wire2 HS_INIT accepted");
        self.noise = Some(noise);
        let init = ServerInit { prologue, offer };
        self.init = Some(init.clone());
        Ok(init)
    }

    /// HS_RESP frame carrying `accept`.
    pub fn respond(&mut self, accept: &ServerAccept) -> WireResult<Vec<u8>> {
        use prost::Message as _;
        if self.init.is_none() || self.accept.is_some() {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                "respond outside the HS_INIT state",
            ));
        }
        let noise = self
            .noise
            .as_mut()
            .ok_or_else(|| err(WireReason::WireUnexpectedFrame, "no responder"))?;
        let msg2 = noise.write_msg2(&accept.encode_to_vec())?;
        self.accept = Some(accept.clone());
        frame::encode_frame(FrameType::HsResp, &[], &msg2)
    }

    /// Prologue `app_ref` of the accepted HS_INIT (resume tokens are bound to it).
    pub fn app_ref(&self) -> Option<&str> {
        self.init.as_ref().map(|i| i.prologue.app_ref.as_str())
    }

    /// Read HS_FINISH and produce the session.
    pub fn on_finish(&mut self, frame_bytes: &[u8]) -> WireResult<ServerHandshakeDone> {
        use prost::Message as _;
        let (Some(accept), Some(init)) = (self.accept.clone(), self.init.clone()) else {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                "HS_FINISH before HS_RESP",
            ));
        };
        let frame = frame::decode_frame(frame_bytes, &FrameLimits::default())?;
        if frame.frame_type != FrameType::HsFinish {
            return Err(err(
                WireReason::WireUnexpectedFrame,
                format!("{:?} instead of HS_FINISH", frame.frame_type),
            ));
        }
        let mut noise = self
            .noise
            .take()
            .ok_or_else(|| err(WireReason::WireUnexpectedFrame, "no responder"))?;
        let payload = noise.read_msg3(&frame.body)?;
        let auth = ClientAuth::decode(payload.as_slice())
            .map_err(|e| err(WireReason::HsDecryptFailed, format!("ClientAuth: {e}")))?;
        let client_static = noise
            .remote_static()
            .ok_or_else(|| err(WireReason::HsDecryptFailed, "no client static key"))?;
        let transport = noise.into_transport(self.rekey, Instant::now())?;
        let push_window = if init.offer.push_window == 0 {
            defaults::PUSH_WINDOW
        } else {
            init.offer.push_window
        };
        let max_concurrent = if accept.max_concurrent_requests == 0 {
            defaults::MAX_CONCURRENT_REQUESTS
        } else {
            accept.max_concurrent_requests
        };
        let session = EstablishedSession::new(
            Role::Server,
            transport,
            accept.compression == Compression::Zstd as i32,
            push_window,
            max_concurrent,
            accept.capabilities,
            Instant::now(),
        );
        tracing::info!(target: "im_protocol::wire2", app_ref = %init.prologue.app_ref, push_window, "wire2 server handshake complete");
        Ok(ServerHandshakeDone {
            auth,
            client_static,
            session,
        })
    }
}

/// Which kinds a role may receive (wire2-spec §6.3 direction column).
fn inbound_allowed(role: Role, kind: MessageKind) -> bool {
    use MessageKind::*;
    match role {
        Role::Server => matches!(kind, Request | Cancel | PushAck | Ping | Pong | Rekey),
        Role::Client => matches!(
            kind,
            Response | Error | Push | Ping | Pong | Wakeup | Goaway | Rekey | Session
        ),
    }
}

/// HS_REJECT frame to send before closing when `error` is a handshake-rejectable reason.
pub fn reject_for(error: &WireError, retry_after_ms: u32) -> Option<Vec<u8>> {
    error
        .reason
        .is_handshake_rejectable()
        .then(|| frame::reject_frame(error.reason, retry_after_ms))
}

/// GOAWAY message for a fatal reason.
pub fn goaway(reason: WireReason, reconnect_after_ms: u32, last_request_id: u64) -> WireMessage {
    use prost::Message as _;
    WireMessage::new(
        Fields::Goaway {
            code: reason.code(),
            reconnect_after_ms,
            last_request_id,
        },
        Status::for_reason(reason).encode_to_vec(),
    )
}

/// Per-request ERROR message for a non-fatal reason.
pub fn request_error(
    request_id: u64,
    method_id: u32,
    reason: WireReason,
    retry_after_ms: i64,
) -> WireMessage {
    use prost::Message as _;
    let mut status = Status::for_reason(reason);
    status.retry_after_ms = retry_after_ms;
    WireMessage::new(
        Fields::Error {
            request_id,
            method_id,
        },
        status.encode_to_vec(),
    )
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}
