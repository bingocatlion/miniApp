//! wire2 outer frame layer (wire2-spec §3).
//!
//! Fixed 12-byte big-endian header: `magic u16 = 0xAB57 | version u8 = 2 | type u8 | flags u8 = 0 |
//! reserved u8 = 0 | header_len u16 | body_len u32`, then `header_len` bytes of extension (HS_INIT prologue
//! TLVs only) and `body_len` bytes of body. The header is validated *before* any body is buffered, so a peer
//! can never make the reader wait for an unchecked length (upstream gap G6). Inputs starting with the retired
//! `MCAV` magic are rejected with `WIRE_LEGACY_MCAV` and never parsed further.

use super::prologue::Prologue;
use super::reason::{WireError, WireReason, WireResult};

/// Outer magic.
pub const MAGIC: u16 = 0xAB57;
/// wire_major carried in the header and the prologue.
pub const WIRE_MAJOR: u8 = 2;
/// Fixed header length.
pub const HEADER_LEN: usize = 12;
/// Retired legacy `MCAV` v1 magic (always rejected).
pub const LEGACY_MCAV_MAGIC: u32 = 0x4D43_4156;
/// RECORD body ceiling = Noise transport message limit (ciphertext incl. 16-byte tag).
pub const MAX_RECORD_BODY: usize = 65_535;
/// Handshake frame body ceiling.
pub const MAX_HANDSHAKE_BODY: usize = 4_096;
/// HS_INIT header extension ceiling.
pub const MAX_HEADER_EXT: usize = 1_024;

/// Outer frame type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FrameType {
    /// Noise msg1 + prologue TLVs (client → server).
    HsInit = 0x01,
    /// Noise msg2 (server → client).
    HsResp = 0x02,
    /// Noise msg3 (client → server).
    HsFinish = 0x03,
    /// Plaintext, unauthenticated reject hint (server → client).
    HsReject = 0x04,
    /// Noise transport message (both directions).
    Record = 0x10,
}

impl FrameType {
    /// Parse the type byte.
    pub fn from_u8(value: u8) -> Option<FrameType> {
        match value {
            0x01 => Some(FrameType::HsInit),
            0x02 => Some(FrameType::HsResp),
            0x03 => Some(FrameType::HsFinish),
            0x04 => Some(FrameType::HsReject),
            0x10 => Some(FrameType::Record),
            _ => None,
        }
    }

    /// Minimum body length of the type (e(32)+tag(16); s(48)+tag(16); tag(16)).
    pub fn min_body(self) -> usize {
        match self {
            FrameType::HsInit | FrameType::HsResp => 48,
            FrameType::HsFinish => 64,
            FrameType::Record => 16,
            FrameType::HsReject => 0,
        }
    }
}

/// Frame-size limits (defaults = wire2-spec §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameLimits {
    /// RECORD body ceiling.
    pub max_record_body: usize,
    /// Handshake body ceiling.
    pub max_handshake_body: usize,
    /// HS_INIT extension ceiling.
    pub max_header_ext: usize,
}

impl Default for FrameLimits {
    fn default() -> Self {
        Self {
            max_record_body: MAX_RECORD_BODY,
            max_handshake_body: MAX_HANDSHAKE_BODY,
            max_header_ext: MAX_HEADER_EXT,
        }
    }
}

/// A validated fixed header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    /// Frame type.
    pub frame_type: FrameType,
    /// Extension length.
    pub ext_len: usize,
    /// Body length.
    pub body_len: usize,
}

impl FrameHeader {
    /// Total frame length (header + extension + body).
    pub fn total_len(&self) -> usize {
        HEADER_LEN + self.ext_len + self.body_len
    }
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Frame type.
    pub frame_type: FrameType,
    /// Header extension (HS_INIT prologue TLVs; empty otherwise).
    pub ext: Vec<u8>,
    /// Body.
    pub body: Vec<u8>,
}

/// Validate the fixed header from `buf` (which may hold only the header). Never looks at the body.
pub fn validate_header(buf: &[u8], limits: &FrameLimits) -> WireResult<FrameHeader> {
    if buf.len() >= 4 && u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) == LEGACY_MCAV_MAGIC {
        return Err(err(WireReason::WireLegacyMcav, "legacy MCAV v1 frame"));
    }
    if buf.len() < 2 {
        return Err(err(WireReason::WireTruncated, "shorter than magic"));
    }
    let magic = u16::from_be_bytes([buf[0], buf[1]]);
    if magic != MAGIC {
        return Err(err(WireReason::WireBadMagic, format!("0x{magic:04x}")));
    }
    if buf.len() < HEADER_LEN {
        return Err(err(
            WireReason::WireTruncated,
            format!("header {}/{HEADER_LEN}", buf.len()),
        ));
    }
    let (version, type_byte, flags, reserved) = (buf[2], buf[3], buf[4], buf[5]);
    if version != WIRE_MAJOR {
        return Err(err(
            WireReason::WireVersionUnsupported,
            format!("wire_major {version}"),
        ));
    }
    let frame_type = FrameType::from_u8(type_byte).ok_or_else(|| {
        err(
            WireReason::WireUnknownFrameType,
            format!("type 0x{type_byte:02x}"),
        )
    })?;
    if reserved != 0 {
        return Err(err(WireReason::WireReservedNonzero, "reserved byte"));
    }
    if flags != 0 {
        return Err(err(
            WireReason::WireReservedNonzero,
            format!("flags 0x{flags:02x}"),
        ));
    }
    let ext_len = u16::from_be_bytes([buf[6], buf[7]]) as usize;
    let body_len = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let ext_ok = if frame_type == FrameType::HsInit {
        ext_len <= limits.max_header_ext
    } else {
        ext_len == 0
    };
    if !ext_ok {
        return Err(err(
            WireReason::WireHeaderExtInvalid,
            format!("header_len {ext_len} for type 0x{type_byte:02x}"),
        ));
    }
    let max_body = if frame_type == FrameType::Record {
        limits.max_record_body
    } else {
        limits.max_handshake_body
    };
    if body_len > max_body {
        return Err(err(
            WireReason::WireFrameTooLarge,
            format!("body {body_len} > {max_body}"),
        ));
    }
    if body_len < frame_type.min_body() {
        return Err(err(
            WireReason::WireTruncated,
            format!("body {body_len} < minimum {}", frame_type.min_body()),
        ));
    }
    Ok(FrameHeader {
        frame_type,
        ext_len,
        body_len,
    })
}

/// Decode exactly one complete frame (one WebSocket binary message). HS_INIT prologue TLVs and HS_REJECT
/// bodies are validated too.
pub fn decode_frame(buf: &[u8], limits: &FrameLimits) -> WireResult<Frame> {
    let header = validate_header(buf, limits)?;
    let total = header.total_len();
    if buf.len() < total {
        return Err(err(
            WireReason::WireTruncated,
            format!("frame {}/{total}", buf.len()),
        ));
    }
    if buf.len() > total {
        return Err(err(
            WireReason::WireTrailingBytes,
            format!("{} extra bytes", buf.len() - total),
        ));
    }
    let ext = buf[HEADER_LEN..HEADER_LEN + header.ext_len].to_vec();
    let body = buf[HEADER_LEN + header.ext_len..total].to_vec();
    match header.frame_type {
        FrameType::HsInit => {
            Prologue::parse(&ext)?;
        }
        FrameType::HsReject => {
            decode_reject(&body)?;
        }
        _ => {}
    }
    Ok(Frame {
        frame_type: header.frame_type,
        ext,
        body,
    })
}

/// Stream helper (raw TCP+TLS profile): full frame length once the header is complete, `None` while more
/// header bytes are needed. Invalid magic is rejected as soon as two bytes are available.
pub fn frame_length(buf: &[u8], limits: &FrameLimits) -> WireResult<Option<usize>> {
    if buf.len() < HEADER_LEN {
        let legacy = buf.len() >= 4
            && u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) == LEGACY_MCAV_MAGIC;
        if legacy || (buf.len() >= 2 && u16::from_be_bytes([buf[0], buf[1]]) != MAGIC) {
            validate_header(buf, limits)?;
        }
        return Ok(None);
    }
    Ok(Some(validate_header(buf, limits)?.total_len()))
}

/// Encode one frame; fails when the result would violate the default limits.
pub fn encode_frame(frame_type: FrameType, ext: &[u8], body: &[u8]) -> WireResult<Vec<u8>> {
    if ext.len() > u16::MAX as usize || body.len() > u32::MAX as usize {
        return Err(err(WireReason::WireFrameTooLarge, "length field overflow"));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + ext.len() + body.len());
    out.extend_from_slice(&MAGIC.to_be_bytes());
    out.push(WIRE_MAJOR);
    out.push(frame_type as u8);
    out.push(0);
    out.push(0);
    out.extend_from_slice(&(ext.len() as u16).to_be_bytes());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(ext);
    out.extend_from_slice(body);
    validate_header(&out, &FrameLimits::default())?;
    Ok(out)
}

/// Decoded HS_REJECT body: `u16 reason | u32 retry_after_ms | u8 n | n × u8 supported wire majors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectBody {
    /// Raw reason code.
    pub code: u16,
    /// Registry reason when the code is known.
    pub reason: Option<WireReason>,
    /// Advisory retry delay.
    pub retry_after_ms: u32,
    /// Advisory list of wire majors the server speaks (never used to downgrade).
    pub supported_majors: Vec<u8>,
}

/// Encode an HS_REJECT body.
pub fn encode_reject(reason: WireReason, retry_after_ms: u32, supported_majors: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 + supported_majors.len());
    out.extend_from_slice(&reason.code().to_be_bytes());
    out.extend_from_slice(&retry_after_ms.to_be_bytes());
    out.push(supported_majors.len().min(255) as u8);
    out.extend_from_slice(&supported_majors[..supported_majors.len().min(255)]);
    out
}

/// Decode and validate an HS_REJECT body (length must be exact).
pub fn decode_reject(body: &[u8]) -> WireResult<RejectBody> {
    if body.len() < 7 || body.len() != 7 + body[6] as usize {
        return Err(err(WireReason::WireTruncated, "HS_REJECT body"));
    }
    let code = u16::from_be_bytes([body[0], body[1]]);
    Ok(RejectBody {
        code,
        reason: WireReason::from_code(code),
        retry_after_ms: u32::from_be_bytes([body[2], body[3], body[4], body[5]]),
        supported_majors: body[7..].to_vec(),
    })
}

/// Build a complete HS_REJECT frame for `reason` (advertises wire_major 2 only).
pub fn reject_frame(reason: WireReason, retry_after_ms: u32) -> Vec<u8> {
    let body = encode_reject(reason, retry_after_ms, &[WIRE_MAJOR]);
    encode_frame(FrameType::HsReject, &[], &body).expect("HS_REJECT frame is always within limits")
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}
