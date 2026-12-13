//! wire2 control payloads (`agentbase.wire.v2`, wire.proto) and the wire `Status` body.
//!
//! Field numbers are frozen in the upstream `fields.lock.json` test fixture. The unit test
//! `control_field_numbers_match_wire_lock` reads that file and fails on any drift. `ClientOffer.compression` is
//! encoded unpacked to stay byte-identical with the golden vectors (proto3 decoders accept both encodings).

/// Handshake capability name for the message envelope v2 profile.
pub const MESSAGE_ENVELOPE_V2: &str = "im.envelope.v2";
/// Scoped inclusion of basic-group memberships in canonical dialog snapshots.
pub const BASIC_GROUP_DIALOGS_V1: &str = "im.dialogs.basic_groups.v1";

/// Compression algorithms (`agentbase.wire.v2.Compression`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum Compression {
    /// No compression.
    None = 0,
    /// zstd without dictionaries.
    Zstd = 1,
}

/// Noise msg1 payload: capability offer. Not forward secret and replayable — never credentials.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ClientOffer {
    /// Contract release the SDK was built against.
    #[prost(string, tag = "1")]
    pub contract_release_id: String,
    /// SDK version.
    #[prost(string, tag = "2")]
    pub sdk_version: String,
    /// Implemented capabilities (reserved ≠ supported).
    #[prost(string, repeated, tag = "3")]
    pub capabilities: Vec<String>,
    /// Receive limit (≤ 1 048 576).
    #[prost(uint32, tag = "4")]
    pub max_message_bytes: u32,
    /// Initial PUSH credit (1..1024, default 256).
    #[prost(uint32, tag = "5")]
    pub push_window: u32,
    /// Decodable compression algorithms.
    #[prost(enumeration = "Compression", repeated, packed = "false", tag = "6")]
    pub compression: Vec<i32>,
    /// web | ios | android | macos | windows | linux | ohos.
    #[prost(string, tag = "7")]
    pub platform: String,
}

/// Noise msg2 payload: server acceptance (forward secret, server-authenticated).
#[derive(Clone, PartialEq, prost::Message)]
pub struct ServerAccept {
    /// Opaque per-connection token for support/logs.
    #[prost(string, tag = "1")]
    pub connection_id: String,
    /// Selected capabilities (offer ∩ server).
    #[prost(string, repeated, tag = "2")]
    pub capabilities: Vec<String>,
    /// Lowest contract release the server still serves.
    #[prost(string, tag = "3")]
    pub min_compatible_contract_release_id: String,
    /// Authenticated message limit.
    #[prost(uint32, tag = "4")]
    pub max_message_bytes: u32,
    /// Concurrent request limit.
    #[prost(uint32, tag = "5")]
    pub max_concurrent_requests: u32,
    /// Client PING interval.
    #[prost(uint32, tag = "6")]
    pub ping_interval_ms: u32,
    /// Server idle timeout.
    #[prost(uint32, tag = "7")]
    pub idle_timeout_ms: u32,
    /// Server clock (UTC µs).
    #[prost(int64, tag = "8")]
    pub server_time_us: i64,
    /// Negotiated compression.
    #[prost(enumeration = "Compression", tag = "9")]
    pub compression: i32,
    /// Pending-auth timeout.
    #[prost(uint32, tag = "10")]
    pub pending_auth_timeout_ms: u32,
}

/// Noise msg3 payload: client authentication (forward secret, bound to the client static key).
#[derive(Clone, PartialEq, prost::Message)]
pub struct ClientAuth {
    /// Optional single-use resume token.
    #[prost(bytes = "vec", tag = "1")]
    pub resume_token: Vec<u8>,
    /// Resume point for PUSH replay.
    #[prost(uint64, tag = "2")]
    pub last_acked_push_seq: u64,
    /// Optional access token (never logged).
    #[prost(string, tag = "3")]
    pub access_token: String,
    /// Optional claimed device.
    #[prost(string, tag = "4")]
    pub device_ref: String,
}

/// SESSION body.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SessionState {
    /// Account ref.
    #[prost(string, tag = "1")]
    pub account_ref: String,
    /// Device ref.
    #[prost(string, tag = "2")]
    pub device_ref: String,
    /// Fresh single-use resume token.
    #[prost(bytes = "vec", tag = "3")]
    pub resume_token: Vec<u8>,
    /// Resume token TTL.
    #[prost(uint32, tag = "4")]
    pub resume_ttl_ms: u32,
    /// Session expiry (UTC µs).
    #[prost(int64, tag = "5")]
    pub session_expires_at_us: i64,
    /// RESUMED: first replayed push_seq.
    #[prost(uint64, tag = "6")]
    pub replay_from_push_seq: u64,
    /// RESUME_REJECTED / REVOKED reason.
    #[prost(message, optional, tag = "7")]
    pub reason: Option<Status>,
}

/// `wire.Authenticate` request (method 0x00010001).
#[derive(Clone, PartialEq, prost::Message)]
pub struct AuthenticateRequest {
    /// Access token.
    #[prost(string, tag = "1")]
    pub access_token: String,
    /// Device ref.
    #[prost(string, tag = "2")]
    pub device_ref: String,
}

/// `wire.Authenticate` response.
#[derive(Clone, PartialEq, prost::Message)]
pub struct AuthenticateResponse {
    /// Account ref.
    #[prost(string, tag = "1")]
    pub account_ref: String,
    /// Session expiry (UTC µs).
    #[prost(int64, tag = "2")]
    pub session_expires_at_us: i64,
}

/// PUSH body for stream-bearing agentbase updates (Uk pushes carry `UkUpdates` directly).
#[derive(Clone, PartialEq, prost::Message)]
pub struct PushEnvelope {
    /// Stream ref.
    #[prost(string, tag = "1")]
    pub stream_ref: String,
    /// Stream epoch.
    #[prost(int64, tag = "2")]
    pub stream_epoch: i64,
    /// pts after the update.
    #[prost(int64, tag = "3")]
    pub pts: i64,
    /// pts count of the update.
    #[prost(int64, tag = "4")]
    pub pts_count: i64,
    /// Encoded payload message.
    #[prost(bytes = "vec", tag = "5")]
    pub payload: Vec<u8>,
}

/// WAKEUP body.
#[derive(Clone, PartialEq, prost::Message)]
pub struct WakeupHint {
    /// Stream ref.
    #[prost(string, tag = "1")]
    pub stream_ref: String,
    /// Stream epoch.
    #[prost(int64, tag = "2")]
    pub stream_epoch: i64,
    /// Head pts.
    #[prost(int64, tag = "3")]
    pub head_pts: i64,
}

/// `agentbase.common.v1.StatusDetails` (details are not interpreted by the wire layer).
#[derive(Clone, PartialEq, prost::Message)]
pub struct StatusDetails {}

/// `agentbase.common.v1.Status`: ERROR / GOAWAY / SESSION reason body. `code` is a catalog `ErrorCode`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Status {
    /// `ErrorCode` value (see [`error_code`]).
    #[prost(int32, tag = "1")]
    pub code: i32,
    /// Safe, non-internal message.
    #[prost(string, tag = "2")]
    pub safe_message: String,
    /// Catalog retryable flag.
    #[prost(bool, tag = "3")]
    pub retryable: bool,
    /// Business request id (string), when known.
    #[prost(string, tag = "4")]
    pub request_id: String,
    /// Trace id.
    #[prost(string, tag = "5")]
    pub trace_id: String,
    /// Retry delay for retryable codes.
    #[prost(int64, tag = "6")]
    pub retry_after_ms: i64,
    /// Details.
    #[prost(message, optional, tag = "7")]
    pub details: Option<StatusDetails>,
}

/// SESSION state codes (wire2-spec §11).
pub mod session_state {
    /// Handshake done, waiting for authentication.
    pub const PENDING_AUTH: u8 = 1;
    /// Authenticated.
    pub const AUTHENTICATED: u8 = 2;
    /// Resumed (= authenticated).
    pub const RESUMED: u8 = 3;
    /// Resume token rejected.
    pub const RESUME_REJECTED: u8 = 4;
    /// Session revoked.
    pub const REVOKED: u8 = 5;
}

/// WAKEUP reasons (wire2-spec §17).
pub mod wakeup_reason {
    /// A persistent stream advanced.
    pub const STREAM_ADVANCED: u16 = 1;
    /// The push buffer overflowed; resync via GetDifference.
    pub const PUSH_OVERFLOW: u16 = 2;
    /// Full resync required.
    pub const RESYNC_REQUIRED: u16 = 3;
    /// A run event is available.
    pub const RUN_EVENT_AVAILABLE: u16 = 4;
}

/// Catalog `agentbase.common.v1.ErrorCode` values used by the wire layer (frozen in fields.lock.json).
pub mod error_code {
    /// AUTH_REQUIRED.
    pub const AUTH_REQUIRED: i32 = 1;
    /// PERMISSION_DENIED.
    pub const PERMISSION_DENIED: i32 = 2;
    /// NOT_FOUND.
    pub const NOT_FOUND: i32 = 3;
    /// VALIDATION_FAILED.
    pub const VALIDATION_FAILED: i32 = 4;
    /// RATE_LIMITED.
    pub const RATE_LIMITED: i32 = 7;
    /// UNAVAILABLE.
    pub const UNAVAILABLE: i32 = 8;
    /// METHOD_NOT_SUPPORTED.
    pub const METHOD_NOT_SUPPORTED: i32 = 12;
    /// PRINCIPAL_KIND_NOT_ENABLED.
    pub const PRINCIPAL_KIND_NOT_ENABLED: i32 = 132;
    /// BOT_HOP_LIMIT_EXCEEDED.
    pub const BOT_HOP_LIMIT_EXCEEDED: i32 = 134;
    /// WIRE_PROTOCOL_VIOLATION.
    pub const WIRE_PROTOCOL_VIOLATION: i32 = 141;
    /// WIRE_VERSION_UNSUPPORTED.
    pub const WIRE_VERSION_UNSUPPORTED: i32 = 142;
    /// WIRE_KEY_UNKNOWN.
    pub const WIRE_KEY_UNKNOWN: i32 = 143;

    /// Numeric value of a catalog code name used by the wire reason registry.
    pub fn from_catalog(name: &str) -> Option<i32> {
        Some(match name {
            "AUTH_REQUIRED" => AUTH_REQUIRED,
            "PERMISSION_DENIED" => PERMISSION_DENIED,
            "NOT_FOUND" => NOT_FOUND,
            "VALIDATION_FAILED" => VALIDATION_FAILED,
            "RATE_LIMITED" => RATE_LIMITED,
            "UNAVAILABLE" => UNAVAILABLE,
            "METHOD_NOT_SUPPORTED" => METHOD_NOT_SUPPORTED,
            "PRINCIPAL_KIND_NOT_ENABLED" => PRINCIPAL_KIND_NOT_ENABLED,
            "BOT_HOP_LIMIT_EXCEEDED" => BOT_HOP_LIMIT_EXCEEDED,
            "WIRE_PROTOCOL_VIOLATION" => WIRE_PROTOCOL_VIOLATION,
            "WIRE_VERSION_UNSUPPORTED" => WIRE_VERSION_UNSUPPORTED,
            "WIRE_KEY_UNKNOWN" => WIRE_KEY_UNKNOWN,
            _ => return None,
        })
    }
}

impl Status {
    /// Status for a wire reason (safe message = reason name; never internal causes).
    pub fn for_reason(reason: super::reason::WireReason) -> Status {
        Status {
            code: error_code::from_catalog(reason.catalog_code()).unwrap_or(0),
            safe_message: reason.name().to_string(),
            retryable: matches!(
                reason.catalog_code(),
                "UNAVAILABLE" | "RATE_LIMITED" | "WIRE_KEY_UNKNOWN"
            ),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Loads upstream field and error-number assignments for the wire2 contract tests.
    fn lock() -> serde_json::Value {
        serde_json::from_str(include_str!("../../tests/fixtures/wire2/fields.lock.json"))
            .expect("lock json")
    }

    fn locked_fields(lock: &serde_json::Value, name: &str) -> BTreeMap<String, u64> {
        lock["messages"][name]["fields"]
            .as_object()
            .unwrap_or_else(|| panic!("{name} not locked"))
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().expect("number")))
            .collect()
    }

    fn fields(pairs: &[(&str, u64)]) -> BTreeMap<String, u64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn control_field_numbers_match_wire_lock() {
        let lock = lock();
        let expect: [(&str, &[(&str, u64)]); 9] = [
            (
                "agentbase.wire.v2.ClientOffer",
                &[
                    ("contract_release_id", 1),
                    ("sdk_version", 2),
                    ("capabilities", 3),
                    ("max_message_bytes", 4),
                    ("push_window", 5),
                    ("compression", 6),
                    ("platform", 7),
                ],
            ),
            (
                "agentbase.wire.v2.ServerAccept",
                &[
                    ("connection_id", 1),
                    ("capabilities", 2),
                    ("min_compatible_contract_release_id", 3),
                    ("max_message_bytes", 4),
                    ("max_concurrent_requests", 5),
                    ("ping_interval_ms", 6),
                    ("idle_timeout_ms", 7),
                    ("server_time_us", 8),
                    ("compression", 9),
                    ("pending_auth_timeout_ms", 10),
                ],
            ),
            (
                "agentbase.wire.v2.ClientAuth",
                &[
                    ("resume_token", 1),
                    ("last_acked_push_seq", 2),
                    ("access_token", 3),
                    ("device_ref", 4),
                ],
            ),
            (
                "agentbase.wire.v2.SessionState",
                &[
                    ("account_ref", 1),
                    ("device_ref", 2),
                    ("resume_token", 3),
                    ("resume_ttl_ms", 4),
                    ("session_expires_at_us", 5),
                    ("replay_from_push_seq", 6),
                    ("reason", 7),
                ],
            ),
            (
                "agentbase.wire.v2.AuthenticateRequest",
                &[("access_token", 1), ("device_ref", 2)],
            ),
            (
                "agentbase.wire.v2.AuthenticateResponse",
                &[("account_ref", 1), ("session_expires_at_us", 2)],
            ),
            (
                "agentbase.wire.v2.PushEnvelope",
                &[
                    ("stream_ref", 1),
                    ("stream_epoch", 2),
                    ("pts", 3),
                    ("pts_count", 4),
                    ("payload", 5),
                ],
            ),
            (
                "agentbase.wire.v2.WakeupHint",
                &[("stream_ref", 1), ("stream_epoch", 2), ("head_pts", 3)],
            ),
            (
                "agentbase.common.v1.Status",
                &[
                    ("code", 1),
                    ("safe_message", 2),
                    ("retryable", 3),
                    ("request_id", 4),
                    ("trace_id", 5),
                    ("retry_after_ms", 6),
                    ("details", 7),
                ],
            ),
        ];
        for (name, want) in expect {
            assert_eq!(locked_fields(&lock, name), fields(want), "{name}");
        }
        let compression = &lock["enums"]["agentbase.wire.v2.Compression"];
        assert_eq!(compression["COMPRESSION_NONE"], 0);
        assert_eq!(compression["COMPRESSION_ZSTD"], 1);
    }

    #[test]
    fn client_offer_compression_packing_follows_the_wire_proto_decision() {
        // P2-WIRE item 6: decided unpacked; wire.proto must declare it so every generated SDK matches the vectors.
        let proto = include_str!("../../tests/fixtures/wire2/wire.proto");
        let line = proto
            .lines()
            .find(|l| l.contains("Compression compression = 6"))
            .expect("ClientOffer.compression");
        assert!(
            line.contains("[packed = false]"),
            "wire.proto must declare `[packed = false]`: {line}"
        );

        use prost::Message as _;
        let offer = ClientOffer {
            compression: vec![Compression::Zstd as i32, Compression::None as i32],
            ..Default::default()
        };
        assert_eq!(
            offer.encode_to_vec(),
            vec![0x30, 0x01, 0x30, 0x00],
            "one tag 0x30 per element (unpacked)"
        );
        let packed = [0x32, 0x02, 0x01, 0x00];
        assert_eq!(
            ClientOffer::decode(packed.as_slice()).unwrap().compression,
            vec![1, 0],
            "decoders accept the packed form"
        );
    }

    #[test]
    fn error_codes_match_wire_lock() {
        let lock = lock();
        let codes = &lock["enums"]["agentbase.common.v1.ErrorCode"];
        for name in [
            "AUTH_REQUIRED",
            "PERMISSION_DENIED",
            "NOT_FOUND",
            "VALIDATION_FAILED",
            "RATE_LIMITED",
            "UNAVAILABLE",
            "METHOD_NOT_SUPPORTED",
            "PRINCIPAL_KIND_NOT_ENABLED",
            "BOT_HOP_LIMIT_EXCEEDED",
            "WIRE_PROTOCOL_VIOLATION",
            "WIRE_VERSION_UNSUPPORTED",
            "WIRE_KEY_UNKNOWN",
        ] {
            assert_eq!(
                codes[format!("ERROR_CODE_{name}")].as_i64(),
                error_code::from_catalog(name).map(i64::from),
                "{name}"
            );
        }
        assert_eq!(error_code::from_catalog("NOPE"), None);
    }

    #[test]
    fn every_wire_reason_maps_to_a_known_error_code() {
        for reason in super::super::reason::WireReason::all() {
            let status = Status::for_reason(reason);
            assert!(status.code > 0, "{reason}");
            assert_eq!(status.safe_message, reason.name());
        }
    }
}
