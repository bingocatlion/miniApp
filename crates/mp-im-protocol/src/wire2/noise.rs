//! Noise_XK_25519_ChaChaPoly_SHA256 handshake and transport (wire2-spec §4–§5), built on `snow`.
//!
//! ```text
//! XK:  <- s  ...  -> e, es (HS_INIT)  <- e, ee (HS_RESP)  -> s, se (HS_FINISH)
//! ```
//! After `Split()` the transport uses implicit 64-bit nonces kept by this module (not sent on the wire): each
//! direction starts at 0, the receiver accepts only the exact expected nonce (any replay, reorder, truncation or
//! tamper is a fatal `REC_DECRYPT_FAILED`), and nonces at or above 2^48 are refused (`REC_NONCE_EXHAUSTED`).
//! Rekey is Noise `Rekey()` per direction; [`RekeyPolicy`] decides when a sender must announce `REKEY`.

use super::reason::{WireError, WireReason, WireResult};
use crate::time::{Duration, Instant};

/// Noise protocol name (exactly 32 bytes, so `h` starts as the name itself).
pub const PROTOCOL_NAME: &str = "Noise_XK_25519_ChaChaPoly_SHA256";
/// Nonce ceiling: a sender at 2^48 must GOAWAY and reconnect.
pub const NONCE_LIMIT: u64 = 1 << 48;
/// X25519 key length.
pub const KEY_LEN: usize = 32;

/// When a sender must rekey (any condition, per direction since the last rekey).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RekeyPolicy {
    /// Records sent (2^20).
    pub max_records: u64,
    /// Plaintext bytes sent (1 GiB).
    pub max_bytes: u64,
    /// Time since the key was installed (60 min).
    pub max_age: Duration,
}

impl Default for RekeyPolicy {
    fn default() -> Self {
        Self {
            max_records: 1 << 20,
            max_bytes: 1 << 30,
            max_age: Duration::from_secs(60 * 60),
        }
    }
}

/// Initiator (client) side of the XK handshake.
pub struct NoiseInitiator {
    state: snow::HandshakeState,
}

/// Responder (server) side of the XK handshake.
pub struct NoiseResponder {
    state: snow::HandshakeState,
}

/// Established transport: both cipher states plus nonce counters and rekey accounting.
pub struct NoiseTransport {
    state: snow::StatelessTransportState,
    handshake_hash: Vec<u8>,
    remote_static: Option<[u8; KEY_LEN]>,
    policy: RekeyPolicy,
    send_nonce: u64,
    recv_nonce: u64,
    send_records: u64,
    send_bytes: u64,
    send_key_installed: Instant,
}

impl std::fmt::Debug for NoiseTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseTransport")
            .field("send_nonce", &self.send_nonce)
            .field("recv_nonce", &self.recv_nonce)
            .finish_non_exhaustive()
    }
}

fn params() -> snow::params::NoiseParams {
    PROTOCOL_NAME
        .parse()
        .expect("static Noise protocol name parses")
}

fn hs_err(reason: WireReason, what: &str, e: snow::Error) -> WireError {
    // snow errors never contain key material; keep only the variant for diagnostics
    err(reason, format!("{what}: {e:?}"))
}

/// Largest handshake message we produce or accept (bounded by the HS frame limit).
const HS_BUF: usize = super::frame::MAX_HANDSHAKE_BODY;

fn write_hs(state: &mut snow::HandshakeState, payload: &[u8], what: &str) -> WireResult<Vec<u8>> {
    let mut buf = vec![0u8; HS_BUF];
    let n = state
        .write_message(payload, &mut buf)
        .map_err(|e| hs_err(WireReason::WireFrameTooLarge, what, e))?;
    buf.truncate(n);
    Ok(buf)
}

fn read_hs(state: &mut snow::HandshakeState, message: &[u8], what: &str) -> WireResult<Vec<u8>> {
    if message.len() > HS_BUF {
        return Err(err(
            WireReason::WireFrameTooLarge,
            format!("{what}: {} bytes", message.len()),
        ));
    }
    let mut buf = vec![0u8; HS_BUF];
    let n = state
        .read_message(message, &mut buf)
        .map_err(|e| hs_err(WireReason::HsDecryptFailed, what, e))?;
    buf.truncate(n);
    Ok(buf)
}

fn split(
    state: snow::HandshakeState,
    policy: RekeyPolicy,
    now: Instant,
) -> WireResult<NoiseTransport> {
    let handshake_hash = state.get_handshake_hash().to_vec();
    let remote_static = state
        .get_remote_static()
        .and_then(|k| <[u8; KEY_LEN]>::try_from(k).ok());
    let state = state.into_stateless_transport_mode().map_err(|e| {
        hs_err(
            WireReason::WireUnexpectedFrame,
            "split before handshake finished",
            e,
        )
    })?;
    Ok(NoiseTransport {
        state,
        handshake_hash,
        remote_static,
        policy,
        send_nonce: 0,
        recv_nonce: 0,
        send_records: 0,
        send_bytes: 0,
        send_key_installed: now,
    })
}

impl NoiseInitiator {
    /// Start a handshake towards a pinned server static key.
    pub fn new(
        prologue: &[u8],
        local_static_private: &[u8; KEY_LEN],
        remote_static_public: &[u8; KEY_LEN],
    ) -> WireResult<Self> {
        let state = snow::Builder::new(params())
            .local_private_key(local_static_private)
            .and_then(|b| b.remote_public_key(remote_static_public))
            .and_then(|b| b.prologue(prologue))
            .and_then(|b| b.build_initiator())
            .map_err(|e| hs_err(WireReason::HsDecryptFailed, "initiator setup", e))?;
        Ok(Self { state })
    }

    /// Test-only: fixed ephemeral key (golden vectors).
    #[cfg(test)]
    pub(crate) fn new_with_ephemeral(
        prologue: &[u8],
        local_static_private: &[u8; KEY_LEN],
        remote_static_public: &[u8; KEY_LEN],
        ephemeral_private: &[u8; KEY_LEN],
    ) -> WireResult<Self> {
        let state = snow::Builder::new(params())
            .local_private_key(local_static_private)
            .and_then(|b| b.remote_public_key(remote_static_public))
            .and_then(|b| b.prologue(prologue))
            .map(|b| b.fixed_ephemeral_key_for_testing_only(ephemeral_private))
            .and_then(|b| b.build_initiator())
            .map_err(|e| hs_err(WireReason::HsDecryptFailed, "initiator setup", e))?;
        Ok(Self { state })
    }

    /// msg1 (`-> e, es`) carrying `payload`.
    pub fn write_msg1(&mut self, payload: &[u8]) -> WireResult<Vec<u8>> {
        write_hs(&mut self.state, payload, "msg1")
    }

    /// Read msg2 (`<- e, ee`) and return its payload.
    pub fn read_msg2(&mut self, message: &[u8]) -> WireResult<Vec<u8>> {
        read_hs(&mut self.state, message, "msg2")
    }

    /// msg3 (`-> s, se`) carrying `payload`.
    pub fn write_msg3(&mut self, payload: &[u8]) -> WireResult<Vec<u8>> {
        write_hs(&mut self.state, payload, "msg3")
    }

    /// Handshake hash `h`.
    pub fn handshake_hash(&self) -> Vec<u8> {
        self.state.get_handshake_hash().to_vec()
    }

    /// Split into the transport.
    pub fn into_transport(self, policy: RekeyPolicy, now: Instant) -> WireResult<NoiseTransport> {
        split(self.state, policy, now)
    }
}

impl NoiseResponder {
    /// Start a handshake with the server static private key selected by the prologue key id.
    pub fn new(prologue: &[u8], local_static_private: &[u8; KEY_LEN]) -> WireResult<Self> {
        let state = snow::Builder::new(params())
            .local_private_key(local_static_private)
            .and_then(|b| b.prologue(prologue))
            .and_then(|b| b.build_responder())
            .map_err(|e| hs_err(WireReason::HsDecryptFailed, "responder setup", e))?;
        Ok(Self { state })
    }

    /// Test-only: fixed ephemeral key (golden vectors).
    #[cfg(test)]
    pub(crate) fn new_with_ephemeral(
        prologue: &[u8],
        local_static_private: &[u8; KEY_LEN],
        ephemeral_private: &[u8; KEY_LEN],
    ) -> WireResult<Self> {
        let state = snow::Builder::new(params())
            .local_private_key(local_static_private)
            .and_then(|b| b.prologue(prologue))
            .map(|b| b.fixed_ephemeral_key_for_testing_only(ephemeral_private))
            .and_then(|b| b.build_responder())
            .map_err(|e| hs_err(WireReason::HsDecryptFailed, "responder setup", e))?;
        Ok(Self { state })
    }

    /// Read msg1 and return its payload (`HS_DECRYPT_FAILED` on prologue/key mismatch).
    pub fn read_msg1(&mut self, message: &[u8]) -> WireResult<Vec<u8>> {
        read_hs(&mut self.state, message, "msg1")
    }

    /// msg2 carrying `payload`.
    pub fn write_msg2(&mut self, payload: &[u8]) -> WireResult<Vec<u8>> {
        write_hs(&mut self.state, payload, "msg2")
    }

    /// Read msg3 and return its payload; afterwards the client static key is known.
    pub fn read_msg3(&mut self, message: &[u8]) -> WireResult<Vec<u8>> {
        read_hs(&mut self.state, message, "msg3")
    }

    /// Client static public key (after msg3).
    pub fn remote_static(&self) -> Option<[u8; KEY_LEN]> {
        self.state
            .get_remote_static()
            .and_then(|k| <[u8; KEY_LEN]>::try_from(k).ok())
    }

    /// Handshake hash `h`.
    pub fn handshake_hash(&self) -> Vec<u8> {
        self.state.get_handshake_hash().to_vec()
    }

    /// Split into the transport.
    pub fn into_transport(self, policy: RekeyPolicy, now: Instant) -> WireResult<NoiseTransport> {
        split(self.state, policy, now)
    }
}

impl NoiseTransport {
    /// Encrypt one record plaintext with the next sending nonce.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> WireResult<Vec<u8>> {
        if self.send_nonce >= NONCE_LIMIT {
            return Err(err(
                WireReason::RecNonceExhausted,
                "sending nonce reached 2^48",
            ));
        }
        if plaintext.len() > super::record::MAX_RECORD_PLAINTEXT {
            return Err(err(
                WireReason::WireFrameTooLarge,
                "record plaintext above 65519 bytes",
            ));
        }
        let mut out = vec![0u8; plaintext.len() + super::record::AEAD_TAG_LEN];
        let n = self
            .state
            .write_message(self.send_nonce, plaintext, &mut out)
            .map_err(|e| err(WireReason::RecNonceExhausted, format!("encrypt: {e:?}")))?;
        out.truncate(n);
        self.send_nonce += 1;
        self.send_records += 1;
        self.send_bytes += plaintext.len() as u64;
        Ok(out)
    }

    /// Decrypt one record with exactly the expected receiving nonce.
    pub fn decrypt(&mut self, ciphertext: &[u8]) -> WireResult<Vec<u8>> {
        if self.recv_nonce >= NONCE_LIMIT {
            return Err(err(
                WireReason::RecNonceExhausted,
                "receiving nonce reached 2^48",
            ));
        }
        if ciphertext.len() < super::record::AEAD_TAG_LEN
            || ciphertext.len() > super::frame::MAX_RECORD_BODY
        {
            return Err(err(WireReason::RecDecryptFailed, "record length"));
        }
        let mut out = vec![0u8; ciphertext.len()];
        let n = self
            .state
            .read_message(self.recv_nonce, ciphertext, &mut out)
            .map_err(|_| {
                err(
                    WireReason::RecDecryptFailed,
                    format!("AEAD failure at nonce {}", self.recv_nonce),
                )
            })?;
        out.truncate(n);
        self.recv_nonce += 1;
        Ok(out)
    }

    /// Noise `Rekey()` of the sending cipher (after sending REKEY); resets the rekey accounting.
    pub fn rekey_outgoing(&mut self, now: Instant) {
        self.state.rekey_outgoing();
        self.send_records = 0;
        self.send_bytes = 0;
        self.send_key_installed = now;
    }

    /// Noise `Rekey()` of the receiving cipher (after receiving REKEY).
    pub fn rekey_incoming(&mut self) {
        self.state.rekey_incoming();
    }

    /// Whether the sending direction must rekey before the next record.
    pub fn rekey_due(&self, now: Instant) -> bool {
        self.send_records >= self.policy.max_records
            || self.send_bytes >= self.policy.max_bytes
            || now.saturating_duration_since(self.send_key_installed) >= self.policy.max_age
    }

    /// Next sending nonce.
    pub fn sending_nonce(&self) -> u64 {
        self.send_nonce
    }

    /// Next expected receiving nonce.
    pub fn receiving_nonce(&self) -> u64 {
        self.recv_nonce
    }

    /// Handshake hash `h` of the handshake that produced this transport.
    pub fn handshake_hash(&self) -> &[u8] {
        &self.handshake_hash
    }

    /// Peer static public key when known (server side: the client device key).
    pub fn remote_static(&self) -> Option<[u8; KEY_LEN]> {
        self.remote_static
    }

    /// Test-only: jump the nonce counters (exhaustion tests).
    #[cfg(test)]
    pub(crate) fn set_nonces_for_test(&mut self, send: u64, recv: u64) {
        self.send_nonce = send;
        self.recv_nonce = recv;
    }
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}
