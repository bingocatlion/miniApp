//! wire2 L3 message envelope (wire2-spec §6).
//!
//! A message is the reassembled plaintext of one or more RECORDs:
//! `kind u8 | mflags u8 | ext_len u16 | fixed fields (by kind) | ext TLVs | body`, all big-endian.
//! `mflags` bit0 COMPRESSED (body is one bounded zstd frame), bit1 END_STREAM (RESPONSE only); other bits must
//! be zero. Extensions are `u8 type | u16 len | value`; 0x01–0x7F must be understood, 0x80–0xFF may be ignored.

use super::compress;
use super::reason::{WireError, WireReason, WireResult};

/// Message header length (kind, mflags, ext_len).
pub const MSG_HEADER_LEN: usize = 4;
/// mflags bit: body is a zstd frame.
pub const FLAG_COMPRESSED: u8 = 0x01;
/// mflags bit: last RESPONSE of a server stream.
pub const FLAG_END_STREAM: u8 = 0x02;
/// Binary W3C traceparent extension.
pub const EXT_TRACEPARENT: u8 = 0x01;
/// ASCII tracestate extension.
pub const EXT_TRACESTATE: u8 = 0x02;

/// Size limits applied while decoding/decompressing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageLimits {
    /// Reassembled message ceiling (1 MiB authenticated, 64 KiB pending-auth).
    pub max_message: usize,
    /// Absolute decompressed body ceiling (4 MiB).
    pub max_decompressed: usize,
    /// Decompressed ≤ ratio × compressed ...
    pub max_ratio: usize,
    /// ... except bodies may always expand to this floor (64 KiB).
    pub ratio_floor: usize,
    /// Extension area ceiling.
    pub max_ext: usize,
    /// Senders compress only bodies of at least this size.
    pub compress_threshold: usize,
}

impl MessageLimits {
    /// Limits of an authenticated channel.
    pub const AUTHENTICATED: MessageLimits = MessageLimits {
        max_message: 1_048_576,
        max_decompressed: 4_194_304,
        max_ratio: 16,
        ratio_floor: 65_536,
        max_ext: 512,
        compress_threshold: 1_024,
    };
    /// Limits of a pending-auth channel (64 KiB messages).
    pub const PENDING_AUTH: MessageLimits = MessageLimits {
        max_message: 65_536,
        ..MessageLimits::AUTHENTICATED
    };
}

impl Default for MessageLimits {
    fn default() -> Self {
        MessageLimits::AUTHENTICATED
    }
}

/// Message kind (wire2-spec §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MessageKind {
    /// c→s RPC request.
    Request = 1,
    /// s→c RPC response.
    Response = 2,
    /// s→c per-request or connection-level error (`Status` body).
    Error = 3,
    /// c→s best-effort cancel.
    Cancel = 4,
    /// s→c push update.
    Push = 5,
    /// c→s cumulative push ack.
    PushAck = 6,
    /// Keepalive probe.
    Ping = 7,
    /// Keepalive answer.
    Pong = 8,
    /// s→c content-free hint.
    Wakeup = 9,
    /// s→c drain/close notice.
    Goaway = 10,
    /// Sender switched its sending key (Noise `Rekey()`).
    Rekey = 11,
    /// s→c session state change.
    Session = 12,
}

impl MessageKind {
    /// Parse the kind byte.
    pub fn from_u8(value: u8) -> Option<MessageKind> {
        use MessageKind::*;
        Some(match value {
            1 => Request,
            2 => Response,
            3 => Error,
            4 => Cancel,
            5 => Push,
            6 => PushAck,
            7 => Ping,
            8 => Pong,
            9 => Wakeup,
            10 => Goaway,
            11 => Rekey,
            12 => Session,
            _ => return None,
        })
    }

    /// Registry spelling (`REQUEST`, `PUSH_ACK`, ...).
    pub fn name(self) -> &'static str {
        use MessageKind::*;
        match self {
            Request => "REQUEST",
            Response => "RESPONSE",
            Error => "ERROR",
            Cancel => "CANCEL",
            Push => "PUSH",
            PushAck => "PUSH_ACK",
            Ping => "PING",
            Pong => "PONG",
            Wakeup => "WAKEUP",
            Goaway => "GOAWAY",
            Rekey => "REKEY",
            Session => "SESSION",
        }
    }

    /// Whether the kind may carry a body.
    pub fn has_body(self) -> bool {
        use MessageKind::*;
        matches!(
            self,
            Request | Response | Error | Push | Wakeup | Goaway | Session
        )
    }

    /// Length of the fixed fields.
    fn fixed_len(self) -> usize {
        use MessageKind::*;
        match self {
            Request => 16,
            Response | Error => 12,
            Cancel | PushAck => 8,
            Push => 12,
            Ping | Pong => 16,
            Wakeup => 4,
            Goaway => 16,
            Rekey => 0,
            Session => 4,
        }
    }
}

/// Fixed fields of each kind. Reserved fields are always zero on the wire and therefore not represented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fields {
    /// `request_id u64, method_id u32, deadline_ms u32`.
    Request {
        request_id: u64,
        method_id: u32,
        deadline_ms: u32,
    },
    /// `request_id u64, method_id u32`.
    Response { request_id: u64, method_id: u32 },
    /// `request_id u64, method_id u32` (request_id 0 = connection level).
    Error { request_id: u64, method_id: u32 },
    /// `request_id u64`.
    Cancel { request_id: u64 },
    /// `push_seq u64, update_id u32`.
    Push { push_seq: u64, update_id: u32 },
    /// `acked_push_seq u64` (cumulative).
    PushAck { acked_push_seq: u64 },
    /// `ping_id u64, sent_at_us i64`.
    Ping { ping_id: u64, sent_at_us: i64 },
    /// `ping_id u64, sent_at_us i64` (echo).
    Pong { ping_id: u64, sent_at_us: i64 },
    /// `reason u16, reserved u16 = 0`.
    Wakeup { reason: u16 },
    /// `code u16, reserved u16 = 0, reconnect_after_ms u32, last_request_id u64`.
    Goaway {
        code: u16,
        reconnect_after_ms: u32,
        last_request_id: u64,
    },
    /// No fixed fields.
    Rekey,
    /// `state u8, reserved u8 = 0, reserved u16 = 0`.
    Session { state: u8 },
}

impl Fields {
    /// Kind of these fields.
    pub fn kind(&self) -> MessageKind {
        match self {
            Fields::Request { .. } => MessageKind::Request,
            Fields::Response { .. } => MessageKind::Response,
            Fields::Error { .. } => MessageKind::Error,
            Fields::Cancel { .. } => MessageKind::Cancel,
            Fields::Push { .. } => MessageKind::Push,
            Fields::PushAck { .. } => MessageKind::PushAck,
            Fields::Ping { .. } => MessageKind::Ping,
            Fields::Pong { .. } => MessageKind::Pong,
            Fields::Wakeup { .. } => MessageKind::Wakeup,
            Fields::Goaway { .. } => MessageKind::Goaway,
            Fields::Rekey => MessageKind::Rekey,
            Fields::Session { .. } => MessageKind::Session,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match *self {
            Fields::Request {
                request_id,
                method_id,
                deadline_ms,
            } => {
                out.extend_from_slice(&request_id.to_be_bytes());
                out.extend_from_slice(&method_id.to_be_bytes());
                out.extend_from_slice(&deadline_ms.to_be_bytes());
            }
            Fields::Response {
                request_id,
                method_id,
            }
            | Fields::Error {
                request_id,
                method_id,
            } => {
                out.extend_from_slice(&request_id.to_be_bytes());
                out.extend_from_slice(&method_id.to_be_bytes());
            }
            Fields::Cancel { request_id } => out.extend_from_slice(&request_id.to_be_bytes()),
            Fields::Push {
                push_seq,
                update_id,
            } => {
                out.extend_from_slice(&push_seq.to_be_bytes());
                out.extend_from_slice(&update_id.to_be_bytes());
            }
            Fields::PushAck { acked_push_seq } => {
                out.extend_from_slice(&acked_push_seq.to_be_bytes())
            }
            Fields::Ping {
                ping_id,
                sent_at_us,
            }
            | Fields::Pong {
                ping_id,
                sent_at_us,
            } => {
                out.extend_from_slice(&ping_id.to_be_bytes());
                out.extend_from_slice(&sent_at_us.to_be_bytes());
            }
            Fields::Wakeup { reason } => {
                out.extend_from_slice(&reason.to_be_bytes());
                out.extend_from_slice(&0u16.to_be_bytes());
            }
            Fields::Goaway {
                code,
                reconnect_after_ms,
                last_request_id,
            } => {
                out.extend_from_slice(&code.to_be_bytes());
                out.extend_from_slice(&0u16.to_be_bytes());
                out.extend_from_slice(&reconnect_after_ms.to_be_bytes());
                out.extend_from_slice(&last_request_id.to_be_bytes());
            }
            Fields::Rekey => {}
            Fields::Session { state } => out.extend_from_slice(&[state, 0, 0, 0]),
        }
    }

    /// Parse fixed fields (`b` holds exactly `kind.fixed_len()` bytes) and reject non-zero reserved fields.
    fn read(kind: MessageKind, b: &[u8]) -> WireResult<Fields> {
        let u16_at = |o: usize| u16::from_be_bytes([b[o], b[o + 1]]);
        let u32_at = |o: usize| u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let u64_at = |o: usize| u64::from_be_bytes(b[o..o + 8].try_into().expect("8 bytes"));
        let reserved = |nonzero: bool, name: &str| {
            if nonzero {
                Err(err(WireReason::MsgReservedNonzero, name.to_string()))
            } else {
                Ok(())
            }
        };
        Ok(match kind {
            MessageKind::Request => Fields::Request {
                request_id: u64_at(0),
                method_id: u32_at(8),
                deadline_ms: u32_at(12),
            },
            MessageKind::Response => Fields::Response {
                request_id: u64_at(0),
                method_id: u32_at(8),
            },
            MessageKind::Error => Fields::Error {
                request_id: u64_at(0),
                method_id: u32_at(8),
            },
            MessageKind::Cancel => Fields::Cancel {
                request_id: u64_at(0),
            },
            MessageKind::Push => Fields::Push {
                push_seq: u64_at(0),
                update_id: u32_at(8),
            },
            MessageKind::PushAck => Fields::PushAck {
                acked_push_seq: u64_at(0),
            },
            MessageKind::Ping => Fields::Ping {
                ping_id: u64_at(0),
                sent_at_us: u64_at(8) as i64,
            },
            MessageKind::Pong => Fields::Pong {
                ping_id: u64_at(0),
                sent_at_us: u64_at(8) as i64,
            },
            MessageKind::Wakeup => {
                reserved(u16_at(2) != 0, "reserved")?;
                Fields::Wakeup { reason: u16_at(0) }
            }
            MessageKind::Goaway => {
                reserved(u16_at(2) != 0, "reserved")?;
                Fields::Goaway {
                    code: u16_at(0),
                    reconnect_after_ms: u32_at(4),
                    last_request_id: u64_at(8),
                }
            }
            MessageKind::Rekey => Fields::Rekey,
            MessageKind::Session => {
                reserved(b[1] != 0, "reserved")?;
                reserved(u16_at(2) != 0, "reserved2")?;
                Fields::Session { state: b[0] }
            }
        })
    }

    /// Fixed-field value rules shared by encoder and decoder.
    fn validate(&self) -> WireResult<()> {
        match *self {
            Fields::Request { request_id: 0, .. }
            | Fields::Response { request_id: 0, .. }
            | Fields::Cancel { request_id: 0 } => {
                Err(err(WireReason::MsgInvalidField, "request_id 0"))
            }
            Fields::Request { method_id: 0, .. } => {
                Err(err(WireReason::MsgInvalidField, "method_id 0"))
            }
            Fields::Push { push_seq: 0, .. } => Err(err(WireReason::MsgInvalidField, "push_seq 0")),
            _ => Ok(()),
        }
    }
}

/// One message extension TLV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ext {
    /// Extension type (0x01–0x7F must-understand, 0x80–0xFF ignorable).
    pub ext_type: u8,
    /// Value bytes.
    pub value: Vec<u8>,
}

/// One L3 message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireMessage {
    /// Kind and fixed fields.
    pub fields: Fields,
    /// END_STREAM flag (RESPONSE only).
    pub end_stream: bool,
    /// Extensions in wire order.
    pub ext: Vec<Ext>,
    /// Body (protobuf), uncompressed.
    pub body: Vec<u8>,
}

/// Result of [`WireMessage::decode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedMessage {
    /// The message with an uncompressed body.
    pub message: WireMessage,
    /// Whether the body travelled zstd-compressed.
    pub compressed: bool,
}

impl WireMessage {
    /// Message without extensions.
    pub fn new(fields: Fields, body: Vec<u8>) -> Self {
        Self {
            fields,
            end_stream: false,
            ext: Vec::new(),
            body,
        }
    }

    /// Kind of the message.
    pub fn kind(&self) -> MessageKind {
        self.fields.kind()
    }

    /// Serialize without compression; validates flags, extensions and body policy.
    pub fn encode(&self) -> WireResult<Vec<u8>> {
        self.encode_with(false)
    }

    /// Serialize with zstd when it shrinks the body within the receiver's Wire2 expansion budget.
    pub fn encode_with(&self, compress: bool) -> WireResult<Vec<u8>> {
        self.encode_inner(compress, true)
    }

    /// Serialize without validating fixed-field values (used for the internal unsequenced PUSH, `push_seq` 0,
    /// which the sealing layer numbers before encryption; never valid on the wire).
    pub(crate) fn encode_unchecked_fields(&self) -> WireResult<Vec<u8>> {
        self.encode_inner(false, false)
    }

    /// Like [`Self::encode_unchecked_fields`] with optional compression (sealing layer only).
    pub(crate) fn encode_unsequenced(&self, compress: bool) -> WireResult<Vec<u8>> {
        self.encode_inner(compress, false)
    }

    fn encode_inner(&self, compress: bool, check_fields: bool) -> WireResult<Vec<u8>> {
        let kind = self.kind();
        if check_fields {
            self.fields.validate()?;
        }
        if self.end_stream && kind != MessageKind::Response {
            return Err(err(
                WireReason::MsgReservedNonzero,
                "END_STREAM outside RESPONSE",
            ));
        }
        if !kind.has_body() && !self.body.is_empty() {
            return Err(err(
                WireReason::MsgInvalidField,
                format!("{} carries no body", kind.name()),
            ));
        }
        let mut ext_bytes = Vec::new();
        for (i, e) in self.ext.iter().enumerate() {
            validate_ext(e.ext_type, &e.value)?;
            if self.ext[..i].iter().any(|p| p.ext_type == e.ext_type) {
                return Err(err(WireReason::MsgExtInvalid, "duplicate ext"));
            }
            ext_bytes.push(e.ext_type);
            ext_bytes.extend_from_slice(&(e.value.len() as u16).to_be_bytes());
            ext_bytes.extend_from_slice(&e.value);
        }
        if ext_bytes.len() > MessageLimits::AUTHENTICATED.max_ext {
            return Err(err(
                WireReason::MsgExtInvalid,
                format!("ext_len {}", ext_bytes.len()),
            ));
        }
        let mut flags = if self.end_stream { FLAG_END_STREAM } else { 0 };
        let compressed_body = if compress
            && self.body.len() >= MessageLimits::AUTHENTICATED.compress_threshold
        {
            compress::compress_body(&self.body).filter(|frame| {
                self.body.len() as u64
                    <= compress::allowed_decompressed(frame.len(), &MessageLimits::AUTHENTICATED)
            })
        } else {
            None
        };
        if compressed_body.is_some() {
            flags |= FLAG_COMPRESSED;
        }
        let body = compressed_body.as_deref().unwrap_or(&self.body);
        let mut out =
            Vec::with_capacity(MSG_HEADER_LEN + kind.fixed_len() + ext_bytes.len() + body.len());
        out.push(kind as u8);
        out.push(flags);
        out.extend_from_slice(&(ext_bytes.len() as u16).to_be_bytes());
        self.fields.write(&mut out);
        out.extend_from_slice(&ext_bytes);
        out.extend_from_slice(body);
        Ok(out)
    }

    /// Decode one reassembled message under `limits`.
    pub fn decode(input: &[u8], limits: &MessageLimits) -> WireResult<DecodedMessage> {
        if input.len() > limits.max_message {
            return Err(err(
                WireReason::MsgTooLarge,
                format!("{} > {}", input.len(), limits.max_message),
            ));
        }
        if input.len() < MSG_HEADER_LEN {
            return Err(err(WireReason::MsgTruncated, "header"));
        }
        let kind = MessageKind::from_u8(input[0])
            .ok_or_else(|| err(WireReason::MsgUnknownKind, format!("kind {}", input[0])))?;
        let flags = input[1];
        let allowed = FLAG_COMPRESSED
            | if kind == MessageKind::Response {
                FLAG_END_STREAM
            } else {
                0
            };
        if flags & !allowed != 0 {
            return Err(err(
                WireReason::MsgReservedNonzero,
                format!("mflags 0x{flags:02x}"),
            ));
        }
        let ext_len = u16::from_be_bytes([input[2], input[3]]) as usize;
        if ext_len > limits.max_ext {
            return Err(err(WireReason::MsgExtInvalid, format!("ext_len {ext_len}")));
        }
        let fixed = kind.fixed_len();
        if input.len() < MSG_HEADER_LEN + fixed + ext_len {
            return Err(err(WireReason::MsgTruncated, "fixed fields/ext"));
        }
        let fields = Fields::read(kind, &input[MSG_HEADER_LEN..MSG_HEADER_LEN + fixed])?;
        fields.validate()?;
        let mut off = MSG_HEADER_LEN + fixed;
        let ext_end = off + ext_len;
        let mut ext: Vec<Ext> = Vec::new();
        while off < ext_end {
            if off + 3 > ext_end {
                return Err(err(WireReason::MsgExtInvalid, "truncated TLV"));
            }
            let ext_type = input[off];
            let len = u16::from_be_bytes([input[off + 1], input[off + 2]]) as usize;
            if off + 3 + len > ext_end {
                return Err(err(WireReason::MsgExtInvalid, "TLV overruns"));
            }
            let value = &input[off + 3..off + 3 + len];
            validate_ext(ext_type, value)?;
            if ext.iter().any(|e| e.ext_type == ext_type) {
                return Err(err(WireReason::MsgExtInvalid, "duplicate ext"));
            }
            ext.push(Ext {
                ext_type,
                value: value.to_vec(),
            });
            off += 3 + len;
        }
        let raw_body = &input[off..];
        let compressed = flags & FLAG_COMPRESSED != 0;
        if !kind.has_body() && (!raw_body.is_empty() || compressed) {
            return Err(err(
                WireReason::MsgInvalidField,
                format!("{} carries no body", kind.name()),
            ));
        }
        let body = if compressed {
            compress::bounded_decompress(raw_body, limits)?
        } else {
            raw_body.to_vec()
        };
        Ok(DecodedMessage {
            message: WireMessage {
                fields,
                end_stream: flags & FLAG_END_STREAM != 0,
                ext,
                body,
            },
            compressed,
        })
    }
}

/// Extension value rules (traceparent 26 bytes version 00; tracestate ≤ 256; unknown 0x01–0x7F rejected).
fn validate_ext(ext_type: u8, value: &[u8]) -> WireResult<()> {
    match ext_type {
        EXT_TRACEPARENT if value.len() != 26 || value[0] != 0 => Err(err(
            WireReason::MsgExtInvalid,
            "traceparent must be 26 bytes, version 00",
        )),
        EXT_TRACESTATE if value.len() > 256 => {
            Err(err(WireReason::MsgExtInvalid, "tracestate > 256"))
        }
        EXT_TRACEPARENT | EXT_TRACESTATE => Ok(()),
        t if t < 0x80 => Err(err(
            WireReason::MsgExtInvalid,
            format!("unknown must-understand ext 0x{t:02x}"),
        )),
        _ if value.len() > u16::MAX as usize => {
            Err(err(WireReason::MsgExtInvalid, "ext value too long"))
        }
        _ => Ok(()),
    }
}

/// Binary traceparent extension: `version 00 | trace-id 16 | parent-id 8 | flags 1` (26 bytes).
pub fn traceparent_ext(trace_id: [u8; 16], parent_id: [u8; 8], sampled: bool) -> Ext {
    let mut value = Vec::with_capacity(26);
    value.push(0);
    value.extend_from_slice(&trace_id);
    value.extend_from_slice(&parent_id);
    value.push(u8::from(sampled));
    Ext {
        ext_type: EXT_TRACEPARENT,
        value,
    }
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// A normal binary file range remains readable without changing the decoder's expansion limit.
    #[test]
    fn should_serialize_a_highly_compressible_file_range_within_the_peer_budget() {
        let message = WireMessage::new(
            Fields::Response {
                request_id: 1,
                method_id: crate::protocol::ApiMethodId::ApiFileDownload as u32,
            },
            vec![0x37; 256 * 1024],
        );
        let encoded = message.encode_with(true).unwrap();
        let decoded = WireMessage::decode(&encoded, &MessageLimits::AUTHENTICATED).unwrap();
        assert!(!decoded.compressed);
        assert_eq!(decoded.message.body, message.body);
    }
}
