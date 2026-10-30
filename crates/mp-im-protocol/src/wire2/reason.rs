//! wire2 reason registry (wire2-spec §10).
//!
//! Every wire2 decoder and state machine fails with a [`WireError`] carrying one [`WireReason`]. The
//! registry mirrors `scripts/dd/wire-ref/frame.mjs` `REASONS` byte-for-byte: u16 code, catalog error code
//! and whether the reason is connection-fatal. Fatal reasons close the connection (after `HS_REJECT` during
//! the handshake or `GOAWAY` afterwards); non-fatal `REQ_*` reasons only produce a per-request `ERROR`.

use std::fmt;

/// One wire2 close/reject/error reason (wire2-spec §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WireReason {
    /// Outer magic is not 0xAB57.
    WireBadMagic,
    /// Input starts with the retired legacy `MCAV` v1 header; never parsed further.
    WireLegacyMcav,
    /// Frame header / prologue `wire_major` is not 2.
    WireVersionUnsupported,
    /// A reserved byte or reserved flag bit of the outer frame is non-zero.
    WireReservedNonzero,
    /// Unknown outer frame type.
    WireUnknownFrameType,
    /// Body length above the per-type limit (checked from the header alone).
    WireFrameTooLarge,
    /// Not enough bytes for the header/body, or a body below its minimum size.
    WireTruncated,
    /// More bytes than one frame in a message-oriented bearer.
    WireTrailingBytes,
    /// Invalid header extension (prologue TLVs) or extension on a non-HS_INIT frame.
    WireHeaderExtInvalid,
    /// A frame that is not valid in the current connection state (or a text WS message).
    WireUnexpectedFrame,
    /// Prologue names a Noise suite other than `Noise_XK_25519_ChaChaPoly_SHA256`.
    HsSuiteUnsupported,
    /// Prologue `server_key_id` is unknown, not yet active or revoked.
    HsUnknownKeyId,
    /// A Noise handshake message failed to decrypt/authenticate (includes prologue tampering).
    HsDecryptFailed,
    /// Handshake not finished within 10 s.
    HsTimeout,
    /// Handshake rate limit hit (HS_REJECT carries retry_after_ms).
    HsRateLimited,
    /// Prologue `app_ref` is unknown.
    HsAppUnknown,
    /// A RECORD failed AEAD authentication (tamper, replay, reorder, truncation).
    RecDecryptFailed,
    /// The 2^48 nonce ceiling was reached; the connection must be re-established.
    RecNonceExhausted,
    /// A reassembled message exceeds the negotiated limit.
    MsgTooLarge,
    /// A compressed body declares more than the bounded decompression budget.
    MsgDecompressLimit,
    /// COMPRESSED body is not a valid dictionary-free zstd frame with Frame_Content_Size.
    MsgCompressionInvalid,
    /// Unknown message kind.
    MsgUnknownKind,
    /// Reserved message flag/field or record flag is non-zero.
    MsgReservedNonzero,
    /// Invalid, duplicate or unknown must-understand message extension.
    MsgExtInvalid,
    /// A fixed field has an invalid value (e.g. request_id 0) or a body-less kind carries a body.
    MsgInvalidField,
    /// Message shorter than its header/fixed fields/extensions.
    MsgTruncated,
    /// A client request_id was reused or did not strictly increase.
    MsgRequestIdReused,
    /// Pending-auth channel was not authenticated in time.
    SessionAuthTimeout,
    /// The authorization session was revoked.
    SessionRevoked,
    /// The peer does not drain its outbound buffer.
    SlowConsumer,
    /// Server is draining (deploy/maintenance).
    ServerDraining,
    /// No inbound traffic for the idle timeout.
    IdleTimeout,
    /// Per-request: `max_concurrent_requests` exceeded.
    ReqConcurrencyLimit,
    /// Per-request: unknown or not negotiated method_id.
    ReqMethodUnknown,
    /// Per-request: method requires an authenticated channel.
    ReqAuthRequired,
    /// Per-request: server-side deadline budget exhausted.
    ReqDeadlineExceeded,
    /// Per-request: body does not decode / violates field constraints.
    ReqPayloadInvalid,
}

/// Static registry row: (reason, name, u16 code, catalog code, fatal).
const REGISTRY: [(WireReason, &str, u16, &str, bool); 37] = [
    (
        WireReason::WireBadMagic,
        "WIRE_BAD_MAGIC",
        0x0101,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireLegacyMcav,
        "WIRE_LEGACY_MCAV",
        0x0102,
        "WIRE_VERSION_UNSUPPORTED",
        true,
    ),
    (
        WireReason::WireVersionUnsupported,
        "WIRE_VERSION_UNSUPPORTED",
        0x0103,
        "WIRE_VERSION_UNSUPPORTED",
        true,
    ),
    (
        WireReason::WireReservedNonzero,
        "WIRE_RESERVED_NONZERO",
        0x0104,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireUnknownFrameType,
        "WIRE_UNKNOWN_FRAME_TYPE",
        0x0105,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireFrameTooLarge,
        "WIRE_FRAME_TOO_LARGE",
        0x0106,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireTruncated,
        "WIRE_TRUNCATED",
        0x0107,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireTrailingBytes,
        "WIRE_TRAILING_BYTES",
        0x0108,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireHeaderExtInvalid,
        "WIRE_HEADER_EXT_INVALID",
        0x0109,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::WireUnexpectedFrame,
        "WIRE_UNEXPECTED_FRAME",
        0x010A,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::HsSuiteUnsupported,
        "HS_SUITE_UNSUPPORTED",
        0x0201,
        "WIRE_VERSION_UNSUPPORTED",
        true,
    ),
    (
        WireReason::HsUnknownKeyId,
        "HS_UNKNOWN_KEY_ID",
        0x0202,
        "WIRE_KEY_UNKNOWN",
        true,
    ),
    (
        WireReason::HsDecryptFailed,
        "HS_DECRYPT_FAILED",
        0x0203,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::HsTimeout,
        "HS_TIMEOUT",
        0x0204,
        "UNAVAILABLE",
        true,
    ),
    (
        WireReason::HsRateLimited,
        "HS_RATE_LIMITED",
        0x0205,
        "RATE_LIMITED",
        true,
    ),
    (
        WireReason::HsAppUnknown,
        "HS_APP_UNKNOWN",
        0x0206,
        "NOT_FOUND",
        true,
    ),
    (
        WireReason::RecDecryptFailed,
        "REC_DECRYPT_FAILED",
        0x0301,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::RecNonceExhausted,
        "REC_NONCE_EXHAUSTED",
        0x0302,
        "UNAVAILABLE",
        true,
    ),
    (
        WireReason::MsgTooLarge,
        "MSG_TOO_LARGE",
        0x0303,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgDecompressLimit,
        "MSG_DECOMPRESS_LIMIT",
        0x0304,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgCompressionInvalid,
        "MSG_COMPRESSION_INVALID",
        0x0305,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgUnknownKind,
        "MSG_UNKNOWN_KIND",
        0x0306,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgReservedNonzero,
        "MSG_RESERVED_NONZERO",
        0x0307,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgExtInvalid,
        "MSG_EXT_INVALID",
        0x0308,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgInvalidField,
        "MSG_INVALID_FIELD",
        0x0309,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgTruncated,
        "MSG_TRUNCATED",
        0x030A,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::MsgRequestIdReused,
        "MSG_REQUEST_ID_REUSED",
        0x030B,
        "WIRE_PROTOCOL_VIOLATION",
        true,
    ),
    (
        WireReason::SessionAuthTimeout,
        "SESSION_AUTH_TIMEOUT",
        0x0401,
        "AUTH_REQUIRED",
        true,
    ),
    (
        WireReason::SessionRevoked,
        "SESSION_REVOKED",
        0x0402,
        "AUTH_REQUIRED",
        true,
    ),
    (
        WireReason::SlowConsumer,
        "SLOW_CONSUMER",
        0x0403,
        "UNAVAILABLE",
        true,
    ),
    (
        WireReason::ServerDraining,
        "SERVER_DRAINING",
        0x0404,
        "UNAVAILABLE",
        true,
    ),
    (
        WireReason::IdleTimeout,
        "IDLE_TIMEOUT",
        0x0405,
        "UNAVAILABLE",
        true,
    ),
    (
        WireReason::ReqConcurrencyLimit,
        "REQ_CONCURRENCY_LIMIT",
        0x0501,
        "RATE_LIMITED",
        false,
    ),
    (
        WireReason::ReqMethodUnknown,
        "REQ_METHOD_UNKNOWN",
        0x0502,
        "METHOD_NOT_SUPPORTED",
        false,
    ),
    (
        WireReason::ReqAuthRequired,
        "REQ_AUTH_REQUIRED",
        0x0503,
        "AUTH_REQUIRED",
        false,
    ),
    (
        WireReason::ReqDeadlineExceeded,
        "REQ_DEADLINE_EXCEEDED",
        0x0504,
        "UNAVAILABLE",
        false,
    ),
    (
        WireReason::ReqPayloadInvalid,
        "REQ_PAYLOAD_INVALID",
        0x0505,
        "VALIDATION_FAILED",
        false,
    ),
];

impl WireReason {
    /// All reasons in registry order.
    pub fn all() -> impl Iterator<Item = WireReason> {
        REGISTRY.iter().map(|row| row.0)
    }

    fn row(self) -> &'static (WireReason, &'static str, u16, &'static str, bool) {
        REGISTRY
            .iter()
            .find(|row| row.0 == self)
            .expect("every WireReason has a registry row")
    }

    /// Registry name, e.g. `WIRE_LEGACY_MCAV`.
    pub fn name(self) -> &'static str {
        self.row().1
    }

    /// u16 wire code carried in HS_REJECT / GOAWAY.
    pub fn code(self) -> u16 {
        self.row().2
    }

    /// Catalog error code (contracts/catalog.json `errors[].code`).
    pub fn catalog_code(self) -> &'static str {
        self.row().3
    }

    /// True when the reason closes the connection.
    pub fn is_fatal(self) -> bool {
        self.row().4
    }

    /// Reasons that the server announces with a plaintext HS_REJECT before closing (wire2-spec §4.6).
    pub fn is_handshake_rejectable(self) -> bool {
        matches!(
            self,
            WireReason::WireVersionUnsupported
                | WireReason::WireLegacyMcav
                | WireReason::HsSuiteUnsupported
                | WireReason::HsUnknownKeyId
                | WireReason::HsRateLimited
                | WireReason::HsAppUnknown
        )
    }

    /// Look a reason up by its u16 code.
    pub fn from_code(code: u16) -> Option<WireReason> {
        REGISTRY.iter().find(|row| row.2 == code).map(|row| row.0)
    }

    /// Look a reason up by its registry name.
    pub fn from_name(name: &str) -> Option<WireReason> {
        REGISTRY.iter().find(|row| row.1 == name).map(|row| row.0)
    }
}

impl fmt::Display for WireReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Error returned by every wire2 decoder and state machine. `detail` is diagnostic text only and never
/// contains key material, tokens or payload bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason} (0x{code:04x}): {detail}", code = .reason.code())]
pub struct WireError {
    /// Registry reason.
    pub reason: WireReason,
    /// Human diagnostic (safe to log).
    pub detail: String,
}

impl WireError {
    /// Build an error for `reason` with a diagnostic detail.
    pub fn new(reason: WireReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

/// Shorthand for `Result<T, WireError>`.
pub type WireResult<T> = Result<T, WireError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_codes_and_names_are_unique() {
        let mut codes: Vec<u16> = WireReason::all().map(WireReason::code).collect();
        let mut names: Vec<&str> = WireReason::all().map(WireReason::name).collect();
        codes.sort_unstable();
        codes.dedup();
        names.sort_unstable();
        names.dedup();
        assert_eq!(codes.len(), 37);
        assert_eq!(names.len(), 37);
    }

    #[test]
    fn reason_lookup_round_trips_by_code_and_name() {
        for reason in WireReason::all() {
            assert_eq!(WireReason::from_code(reason.code()), Some(reason));
            assert_eq!(WireReason::from_name(reason.name()), Some(reason));
        }
        assert_eq!(WireReason::from_code(0xFFFF), None);
        assert_eq!(WireReason::from_name("NOPE"), None);
    }

    #[test]
    fn only_request_reasons_are_non_fatal() {
        for reason in WireReason::all() {
            assert_eq!(
                reason.is_fatal(),
                !reason.name().starts_with("REQ_"),
                "{reason}"
            );
        }
    }

    #[test]
    fn legacy_mcav_maps_to_version_unsupported() {
        assert_eq!(WireReason::WireLegacyMcav.code(), 0x0102);
        assert_eq!(
            WireReason::WireLegacyMcav.catalog_code(),
            "WIRE_VERSION_UNSUPPORTED"
        );
        let err = WireError::new(WireReason::WireLegacyMcav, "legacy MCAV v1 frame");
        assert_eq!(
            err.to_string(),
            "WIRE_LEGACY_MCAV (0x0102): legacy MCAV v1 frame"
        );
    }
}
