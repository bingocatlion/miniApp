//! RECORD plaintext fragmentation (wire2-spec §6.1).
//!
//! Record plaintext = `u8 rflags || fragment`; rflags bit0 MORE marks that further records of the same message
//! follow, all other bits must be zero. Fragments are ≤ 65 518 bytes (65 535 − 16 tag − 1 rflags) and the
//! fragments of one message are sent back-to-back. Because rflags sit inside the AEAD plaintext, an attacker can
//! neither split nor splice messages.

use super::reason::{WireError, WireReason, WireResult};

/// ChaCha20-Poly1305 tag length.
pub const AEAD_TAG_LEN: usize = 16;
/// Largest record plaintext (rflags + fragment).
pub const MAX_RECORD_PLAINTEXT: usize = 65_535 - AEAD_TAG_LEN;
/// rflags bit: more fragments follow.
pub const RFLAG_MORE: u8 = 0x01;

/// Split a serialized message into record plaintexts of at most `max_plain` bytes (`max_plain` ≥ 2).
pub fn fragment(message: &[u8], max_plain: usize) -> Vec<Vec<u8>> {
    let chunk = max_plain.max(2) - 1;
    if message.is_empty() {
        return vec![vec![0]];
    }
    let count = message.len().div_ceil(chunk);
    message
        .chunks(chunk)
        .enumerate()
        .map(|(i, part)| {
            let mut plain = Vec::with_capacity(part.len() + 1);
            plain.push(if i + 1 < count { RFLAG_MORE } else { 0 });
            plain.extend_from_slice(part);
            plain
        })
        .collect()
}

/// Reassemble a complete list of record plaintexts (vector helper; enforces the MORE sequence).
pub fn reassemble(plains: &[Vec<u8>], max_message: usize) -> WireResult<Vec<u8>> {
    let mut r = Reassembler::new();
    for (i, plain) in plains.iter().enumerate() {
        let last = i + 1 == plains.len();
        match r.push(plain, max_message)? {
            Some(message) if last => return Ok(message),
            Some(_) => return Err(err(WireReason::MsgTruncated, "fragment sequence")),
            None if last => return Err(err(WireReason::MsgTruncated, "fragment sequence")),
            None => {}
        }
    }
    Err(err(WireReason::MsgTruncated, "no records"))
}

/// Streaming reassembler used by the session: feed decrypted record plaintexts one at a time.
#[derive(Debug, Default)]
pub struct Reassembler {
    buf: Vec<u8>,
    in_progress: bool,
}

impl Reassembler {
    /// New, empty reassembler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one record plaintext; returns a complete message when the last fragment arrives.
    pub fn push(&mut self, plain: &[u8], max_message: usize) -> WireResult<Option<Vec<u8>>> {
        let (&rflags, fragment) = plain
            .split_first()
            .ok_or_else(|| err(WireReason::MsgTruncated, "empty record"))?;
        if rflags & !RFLAG_MORE != 0 {
            return Err(err(WireReason::MsgReservedNonzero, "rflags"));
        }
        if self.buf.len() + fragment.len() > max_message {
            return Err(err(
                WireReason::MsgTooLarge,
                format!("{} > {max_message}", self.buf.len() + fragment.len()),
            ));
        }
        self.buf.extend_from_slice(fragment);
        if rflags & RFLAG_MORE != 0 {
            self.in_progress = true;
            return Ok(None);
        }
        self.in_progress = false;
        Ok(Some(std::mem::take(&mut self.buf)))
    }

    /// True while a multi-record message is incomplete.
    pub fn in_progress(&self) -> bool {
        self.in_progress
    }
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}
