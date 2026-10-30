//! HS_INIT prologue TLVs (wire2-spec §4.2).
//!
//! The prologue bytes are exactly the HS_INIT header extension: `u8 tag | u16 len | value` TLVs in strictly
//! ascending tag order, each present exactly once. They are mixed into the Noise handshake hash, so any
//! tampering with the plaintext preamble (including a suite/version downgrade) makes msg1 fail to decrypt.

use super::reason::{WireError, WireReason, WireResult};

/// `protocol_id` value.
pub const PROTOCOL_ID: &str = "agentbase.rpc";
/// The only Noise suite of wire 2.0.
pub const NOISE_SUITE: &str = "Noise_XK_25519_ChaChaPoly_SHA256";
/// `client_build` ceiling in bytes.
pub const MAX_CLIENT_BUILD: usize = 128;

/// Prologue TLV tags.
pub mod tags {
    /// ASCII `agentbase.rpc`.
    pub const PROTOCOL_ID: u8 = 0x01;
    /// One byte, 0x02.
    pub const WIRE_MAJOR: u8 = 0x02;
    /// ASCII suite name.
    pub const NOISE_SUITE: u8 = 0x03;
    /// `app_…` ref.
    pub const APP_REF: u8 = 0x04;
    /// 8-byte server key id.
    pub const SERVER_KEY_ID: u8 = 0x05;
    /// UTF-8 build string.
    pub const CLIENT_BUILD: u8 = 0x06;
    /// `wss` | `tls`.
    pub const TRANSPORT: u8 = 0x07;
}

/// Bearer named in the prologue; must match the actual transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransportKind {
    /// WebSocket over TLS (default for Web and native).
    Wss,
    /// Raw TCP+TLS profile (disabled by default).
    Tls,
}

impl TransportKind {
    /// Prologue spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            TransportKind::Wss => "wss",
            TransportKind::Tls => "tls",
        }
    }
}

/// Parsed prologue. `protocol_id`, `wire_major` and `noise_suite` are fixed and validated on parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prologue {
    /// Application ref (`app_…`).
    pub app_ref: String,
    /// Server static key id selected by the client.
    pub server_key_id: [u8; 8],
    /// Client build string (logging / risk control only).
    pub client_build: String,
    /// Bearer.
    pub transport: TransportKind,
}

impl Prologue {
    /// Encode the canonical TLV sequence.
    pub fn encode(&self) -> WireResult<Vec<u8>> {
        if self.app_ref.is_empty() || self.app_ref.len() > u16::MAX as usize {
            return Err(err(WireReason::WireHeaderExtInvalid, "app_ref"));
        }
        if self.client_build.len() > MAX_CLIENT_BUILD {
            return Err(err(
                WireReason::WireHeaderExtInvalid,
                "client_build > 128 bytes",
            ));
        }
        let mut out = Vec::with_capacity(96 + self.app_ref.len() + self.client_build.len());
        let mut tlv = |tag: u8, value: &[u8]| {
            out.push(tag);
            out.extend_from_slice(&(value.len() as u16).to_be_bytes());
            out.extend_from_slice(value);
        };
        tlv(tags::PROTOCOL_ID, PROTOCOL_ID.as_bytes());
        tlv(tags::WIRE_MAJOR, &[super::frame::WIRE_MAJOR]);
        tlv(tags::NOISE_SUITE, NOISE_SUITE.as_bytes());
        tlv(tags::APP_REF, self.app_ref.as_bytes());
        tlv(tags::SERVER_KEY_ID, &self.server_key_id);
        tlv(tags::CLIENT_BUILD, self.client_build.as_bytes());
        tlv(tags::TRANSPORT, self.transport.as_str().as_bytes());
        if out.len() > super::frame::MAX_HEADER_EXT {
            return Err(err(
                WireReason::WireHeaderExtInvalid,
                "prologue > 1024 bytes",
            ));
        }
        Ok(out)
    }

    /// Parse and validate TLVs (canonical order, all present, known values).
    pub fn parse(ext: &[u8]) -> WireResult<Prologue> {
        let mut values: [Option<&[u8]>; 8] = [None; 8];
        let (mut off, mut last) = (0usize, 0u8);
        while off < ext.len() {
            if off + 3 > ext.len() {
                return Err(err(WireReason::WireHeaderExtInvalid, "truncated TLV"));
            }
            let tag = ext[off];
            let len = u16::from_be_bytes([ext[off + 1], ext[off + 2]]) as usize;
            if off + 3 + len > ext.len() {
                return Err(err(WireReason::WireHeaderExtInvalid, "TLV overruns"));
            }
            if !(tags::PROTOCOL_ID..=tags::TRANSPORT).contains(&tag) || tag <= last {
                return Err(err(
                    WireReason::WireHeaderExtInvalid,
                    format!("tag 0x{tag:02x} unknown/out of order"),
                ));
            }
            values[tag as usize] = Some(&ext[off + 3..off + 3 + len]);
            last = tag;
            off += 3 + len;
        }
        let get = |tag: u8, name: &str| {
            values[tag as usize]
                .ok_or_else(|| err(WireReason::WireHeaderExtInvalid, format!("missing {name}")))
        };
        let utf8 = |bytes: &[u8], name: &str| {
            std::str::from_utf8(bytes).map(str::to_string).map_err(|_| {
                err(
                    WireReason::WireHeaderExtInvalid,
                    format!("{name} not UTF-8"),
                )
            })
        };
        let protocol_id = get(tags::PROTOCOL_ID, "protocol_id")?;
        let wire_major = get(tags::WIRE_MAJOR, "wire_major")?;
        let suite = get(tags::NOISE_SUITE, "noise_suite")?;
        let app_ref = utf8(get(tags::APP_REF, "app_ref")?, "app_ref")?;
        let key_id = get(tags::SERVER_KEY_ID, "server_key_id")?;
        let client_build = utf8(get(tags::CLIENT_BUILD, "client_build")?, "client_build")?;
        let transport = get(tags::TRANSPORT, "transport")?;
        if protocol_id != PROTOCOL_ID.as_bytes() {
            return Err(err(WireReason::WireHeaderExtInvalid, "protocol_id"));
        }
        if wire_major != [super::frame::WIRE_MAJOR] {
            return Err(err(
                WireReason::WireVersionUnsupported,
                "prologue wire_major",
            ));
        }
        if suite != NOISE_SUITE.as_bytes() {
            return Err(err(
                WireReason::HsSuiteUnsupported,
                String::from_utf8_lossy(suite).into_owned(),
            ));
        }
        let server_key_id: [u8; 8] = key_id.try_into().map_err(|_| {
            err(
                WireReason::WireHeaderExtInvalid,
                "server_key_id must be 8 bytes",
            )
        })?;
        if client_build.len() > MAX_CLIENT_BUILD {
            return Err(err(
                WireReason::WireHeaderExtInvalid,
                "client_build > 128 bytes",
            ));
        }
        let transport = match transport {
            b"wss" => TransportKind::Wss,
            b"tls" => TransportKind::Tls,
            _ => return Err(err(WireReason::WireHeaderExtInvalid, "transport")),
        };
        if app_ref.is_empty() {
            return Err(err(WireReason::WireHeaderExtInvalid, "app_ref"));
        }
        Ok(Prologue {
            app_ref,
            server_key_id,
            client_build,
            transport,
        })
    }
}

fn err(reason: WireReason, detail: impl Into<String>) -> WireError {
    WireError::new(reason, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Prologue {
        Prologue {
            app_ref: "app_01test".into(),
            server_key_id: [1, 2, 3, 4, 5, 6, 7, 8],
            client_build: "ab-sdk-rust/0.1.0".into(),
            transport: TransportKind::Tls,
        }
    }

    #[test]
    fn prologue_round_trips() {
        let p = sample();
        assert_eq!(Prologue::parse(&p.encode().unwrap()).unwrap(), p);
    }

    #[test]
    fn prologue_rejects_missing_duplicate_and_oversized_fields() {
        let ext = sample().encode().unwrap();
        // drop the last TLV (transport)
        let cut = ext.len() - (3 + 3);
        assert_eq!(
            Prologue::parse(&ext[..cut]).unwrap_err().reason,
            WireReason::WireHeaderExtInvalid
        );
        // duplicate tag 0x01 (out of order)
        let mut dup = ext.clone();
        dup.extend_from_slice(&[0x01, 0x00, 0x00]);
        assert_eq!(
            Prologue::parse(&dup).unwrap_err().reason,
            WireReason::WireHeaderExtInvalid
        );
        let mut long = sample();
        long.client_build = "x".repeat(129);
        assert_eq!(
            long.encode().unwrap_err().reason,
            WireReason::WireHeaderExtInvalid
        );
    }
}
