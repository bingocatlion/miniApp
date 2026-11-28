//! Parses the authorization and event parameters carried by a bridge request.

use serde::Deserialize;
use serde_json::{Map, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{BridgeError, Rejection};

/// Maximum serialized UTF-8 size of an invocation.
const MAX_BYTES: usize = 512 * 1024;
/// Oldest supported JavaScript shell version.
const MIN_VERSION: u64 = 1;

#[derive(Deserialize)]
struct WireRequest {
    #[serde(rename = "__mp")]
    metadata: Option<WireMetadata>,
    #[serde(flatten)]
    parameters: Map<String, Value>,
}

#[derive(Deserialize)]
struct WireMetadata {
    v: Option<Value>,
    #[serde(rename = "appId")]
    app_id: Option<Value>,
    ticket: Option<Value>,
    rid: Option<Value>,
}

/// Wire metadata is separated from event parameters before dispatch.
pub(super) struct Envelope {
    pub(super) version: u64,
    pub(super) app_id: String,
    pub(super) ticket: Zeroizing<String>,
    pub(super) request_id: Uuid,
    pub(super) parameters: Map<String, Value>,
}

/// Parses the bounded wire object, preserving only a valid v7 ID in local failures.
pub(super) fn parse(data_json: &str) -> Result<Envelope, BridgeError> {
    if data_json.len() > MAX_BYTES {
        return Err(BridgeError::new(Rejection::TooLarge, None));
    }
    let raw: WireRequest = serde_json::from_str(data_json)
        .map_err(|_| BridgeError::new(Rejection::InvalidJson, None))?;
    let metadata = raw
        .metadata
        .ok_or_else(|| BridgeError::rejected_ticket(None))?;
    let request_id = metadata.rid.as_ref().and_then(parse_request_id);
    let Some(Value::String(ticket)) = metadata
        .ticket
        .filter(|ticket| ticket.as_str().is_some_and(|ticket| !ticket.is_empty()))
    else {
        return Err(BridgeError::rejected_ticket(request_id));
    };
    let ticket = Zeroizing::new(ticket);
    let version = metadata
        .v
        .and_then(|version| version.as_u64())
        .ok_or_else(|| BridgeError::new(Rejection::InvalidField("__mp.v"), request_id))?;
    let Some(Value::String(app_id)) = metadata
        .app_id
        .filter(|app| app.as_str().is_some_and(|app| !app.is_empty()))
    else {
        return Err(BridgeError::new(
            Rejection::InvalidField("__mp.appId"),
            request_id,
        ));
    };
    let request_id =
        request_id.ok_or_else(|| BridgeError::new(Rejection::InvalidField("__mp.rid"), None))?;
    if version < MIN_VERSION {
        return Err(BridgeError::new(Rejection::BridgeTooOld, Some(request_id)));
    }
    if raw.parameters.keys().any(|key| !is_snake_case(key)) {
        return Err(BridgeError::new(Rejection::ParameterCase, Some(request_id)));
    }
    Ok(Envelope {
        version,
        app_id,
        ticket,
        request_id,
        parameters: raw.parameters,
    })
}

/// Accepts only a UUIDv7 correlation ID, which can be echoed without leaking request data.
fn parse_request_id(value: &Value) -> Option<Uuid> {
    Uuid::parse_str(value.as_str()?)
        .ok()
        .filter(|id| id.get_version_num() == 7)
}

/// Validates protocol field names, leaving nested event values to their payload schemas.
fn is_snake_case(key: &str) -> bool {
    key.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    const RID: &str = "019b0a00-0000-7000-8000-000000000042";

    /// BR-02 rejects missing launch authority even on the first bridge call.
    #[test]
    fn should_reject_a_bridge_request_without_a_ticket() {
        for input in ["{}", r#"{"__mp":{"v":1,"appId":"mp_app_a"}}"#] {
            let error = parse(input).err().unwrap();
            assert_eq!(error.error_code(), 1302);
            assert_eq!(
                error.to_failure_body("MPUpdate.watch")["details"]["reason"],
                "ticket_mismatch"
            );
        }
    }

    /// The maximum is measured in UTF-8 bytes and is inclusive.
    #[test]
    fn should_bound_bridge_payload_size_in_bytes_before_parsing() {
        let prefix =
            format!(r#"{{"__mp":{{"v":1,"appId":"a","ticket":"t","rid":"{RID}"}},"text":""#);
        let suffix = "\"}";
        let text_bytes = MAX_BYTES - prefix.len() - suffix.len();
        let mut data = format!(
            "{prefix}{}{suffix}",
            "中".repeat(text_bytes / 3) + &"x".repeat(text_bytes % 3)
        );
        assert_eq!(data.len(), MAX_BYTES);
        assert!(parse(&data).is_ok());
        data.push(' ');
        assert_eq!(parse(&data).err().unwrap().rejection, Rejection::TooLarge);
    }

    /// Ambiguous authority fields and non-object JSON never reach the ticket lookup.
    #[test]
    fn should_reject_invalid_json_and_duplicate_authority_fields() {
        for data in [
            "{",
            "[]",
            r#"{"__mp":{},"__mp":{}}"#,
            r#"{"__mp":{"ticket":"a","ticket":"b"}}"#,
        ] {
            assert_eq!(parse(data).err().unwrap().rejection, Rejection::InvalidJson);
        }
    }

    /// Future shells retain their version, and only protocol field names are checked.
    #[test]
    fn should_preserve_opaque_event_values_and_require_a_v7_request_id() {
        let data = format!(
            r#"{{"__mp":{{"v":2,"appId":"a","ticket":"t","rid":"{RID}"}},"event_props":{{"displayName":"example"}}}}"#
        );
        let envelope = parse(&data).ok().unwrap();
        assert_eq!(envelope.version, 2);
        assert_eq!(envelope.request_id.to_string(), RID);
        assert_eq!(envelope.parameters.len(), 1);
        assert_eq!(envelope.parameters["event_props"]["displayName"], "example");
        assert_eq!(
            parse(&data.replace("event_props", "eventProps"))
                .err()
                .unwrap()
                .rejection,
            Rejection::ParameterCase,
        );
        assert_eq!(
            parse(&data.replace("\"v\":2", "\"v\":0"))
                .err()
                .unwrap()
                .error_code(),
            9014,
        );
        assert_eq!(
            parse(&data.replace(RID, "019b0a00-0000-4000-8000-000000000042"))
                .err()
                .unwrap()
                .rejection,
            Rejection::InvalidField("__mp.rid"),
        );
    }
}
