//! `__mp` envelope parsing (`ext-bridge-protocol.md` §3, §8).

use crate::error::FfiError;
use serde_json::Value;

/// Maximum serialized `data` size (512 KB); larger → 1001 `payload_too_large`.
pub const MAX_PAYLOAD_BYTES: usize = 512 * 1024;

/// Current host bridge version.
pub const BRIDGE_VERSION: u64 = 1;
/// Oldest JS shell bridge version still accepted.
pub const MIN_BRIDGE_VERSION: u64 = 1;

/// The parsed `__mp` envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// JS shell bridge version.
    pub v: u64,
    /// appId the mini program claims.
    pub app_id: String,
    /// Launch ticket `mplt_…`.
    pub ticket: String,
    /// Request id (UUIDv7) used as `request_id` in fail bodies.
    pub rid: Option<String>,
}

/// Best-effort `__mp.rid` extraction for fail bodies when full parsing failed.
pub fn peek_rid(data_json: &str) -> Option<String> {
    serde_json::from_str::<Value>(data_json)
        .ok()?
        .get("__mp")?
        .get("rid")?
        .as_str()
        .map(str::to_owned)
}

/// Parses `data_json` into the envelope and the full data object.
///
/// Order: size (1001 payload_too_large) → JSON object (1001 invalid_json) → `__mp` with
/// `v`/`appId`/`ticket` (1001 fields) → version (9014 when `v` < min).
pub fn parse(data_json: &str) -> Result<(Envelope, Value), FfiError> {
    if data_json.len() > MAX_PAYLOAD_BYTES {
        return Err(FfiError::invalid_with_reason("payload_too_large"));
    }
    let data: Value = serde_json::from_str(data_json)
        .map_err(|_| FfiError::invalid_with_reason("invalid_json"))?;
    if !data.is_object() {
        return Err(FfiError::invalid_with_reason("invalid_json"));
    }
    let mp = data.get("__mp").and_then(Value::as_object);
    let Some(mp) = mp else {
        return Err(FfiError::invalid_params(&["__mp"]));
    };
    let v = mp.get("v").and_then(Value::as_u64);
    let app_id = mp
        .get("appId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let ticket = mp
        .get("ticket")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let mut missing = Vec::new();
    if v.is_none() {
        missing.push("__mp.v");
    }
    if app_id.is_none() {
        missing.push("__mp.appId");
    }
    if ticket.is_none() {
        missing.push("__mp.ticket");
    }
    if !missing.is_empty() {
        return Err(FfiError::invalid_params(&missing));
    }
    let v = v.unwrap_or_default();
    if v < MIN_BRIDGE_VERSION {
        return Err(FfiError::bridge_too_old());
    }
    let envelope = Envelope {
        v,
        app_id: app_id.unwrap_or_default().to_owned(),
        ticket: ticket.unwrap_or_default().to_owned(),
        rid: mp.get("rid").and_then(Value::as_str).map(str::to_owned),
    };
    Ok((envelope, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(e: FfiError) -> Value {
        e.details.expect("details")["fields"].clone()
    }

    #[test]
    fn parses_full_envelope() {
        let (env, _) =
            parse(r#"{"__mp":{"v":1,"appId":"mp_app_a","ticket":"mplt_x","rid":"r1"},"k":1}"#)
                .expect("ok");
        assert_eq!(env.app_id, "mp_app_a");
        assert_eq!(env.rid.as_deref(), Some("r1"));
    }

    #[test]
    fn rejects_oversize_before_parsing() {
        let big = "x".repeat(MAX_PAYLOAD_BYTES + 1);
        let e = parse(&big).expect_err("too large");
        assert_eq!(e.details.expect("d")["reason"], "payload_too_large");
    }

    #[test]
    fn rejects_non_object_and_bad_json() {
        assert_eq!(parse("[1]").expect_err("arr").code, 1001);
        assert_eq!(parse("{").expect_err("bad").code, 1001);
    }

    #[test]
    fn missing_envelope_fields_are_listed() {
        assert_eq!(
            fields(parse("{}").expect_err("no mp")),
            serde_json::json!(["__mp"])
        );
        assert_eq!(
            fields(parse(r#"{"__mp":{"v":1}}"#).expect_err("partial")),
            serde_json::json!(["__mp.appId", "__mp.ticket"])
        );
    }

    #[test]
    fn version_zero_is_too_old() {
        let e = parse(r#"{"__mp":{"v":0,"appId":"a","ticket":"t"}}"#).expect_err("old");
        assert_eq!(e.code, 9014);
    }

    #[test]
    fn peek_rid_is_best_effort() {
        assert_eq!(peek_rid(r#"{"__mp":{"rid":"r9"}}"#).as_deref(), Some("r9"));
        assert_eq!(peek_rid("nope"), None);
    }
}
