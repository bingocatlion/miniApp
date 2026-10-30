//! wire2 authentication glue (wire2-spec §4.4, §11): the PENDING_AUTH method allowlist enforced by the wire
//! layer, the device ↔ Noise static key binding, `wire.Authenticate` payload helpers and SESSION builders.
//!
//! Sans-IO: adapters (the backend WebSocket actor, `MessageServer::handle_connection`) verify credentials with
//! their own token service and use these helpers so that every server role applies the same rules:
//!
//! * a channel that has not left PENDING_AUTH may only call [`PENDING_AUTH_METHODS`] (the catalog
//!   `authExemptions` `im.Register`, `im.Login`, `auth.ExchangeHostToken`, `auth.RefreshSession`, plus the wire
//!   control method `wire.Authenticate`); anything else gets a non-fatal `ERROR REQ_AUTH_REQUIRED`;
//! * a verified credential is only accepted when the device id it names equals the device id derived from the
//!   Noise static key proven in msg3 ([`check_device_binding`]); a mismatch never authenticates the channel.

use super::control::{
    error_code, session_state, AuthenticateRequest, AuthenticateResponse, SessionState, Status,
};
use super::endpoint::device_id_for_static_key;
use super::message::{Fields, WireMessage};
use super::reason::{WireError, WireReason, WireResult};
use crate::protocol::ApiMethodId;
use prost::Message as _;

/// `wire.Authenticate` (agentbase-native wire control method, methods.json `0x00010001`).
pub const WIRE_AUTHENTICATE_METHOD_ID: u32 = 0x0001_0001;
/// `auth.ExchangeHostToken` (agentbase-native, methods.json `0x00100001`).
pub const AUTH_EXCHANGE_HOST_TOKEN_METHOD_ID: u32 = 0x0010_0001;

/// Methods a PENDING_AUTH channel may call (methods.json `auth: pending-allowed`, wire2-spec §11).
pub const PENDING_AUTH_METHODS: [u32; 5] = [
    ApiMethodId::ApiAuthRegister as i32 as u32, // im.Register (Uk 100)
    ApiMethodId::ApiAuthLogin as i32 as u32,    // im.Login (Uk 101)
    ApiMethodId::ApiAuthRefreshToken as i32 as u32, // auth.RefreshSession (Uk 103)
    AUTH_EXCHANGE_HOST_TOKEN_METHOD_ID,
    WIRE_AUTHENTICATE_METHOD_ID,
];

/// Safe message of the status returned when a credential names another device than the Noise static key.
pub const DEVICE_KEY_MISMATCH: &str = "DEVICE_KEY_MISMATCH";
/// Safe message of the status returned when a credential is missing, invalid, expired or revoked.
pub const CREDENTIALS_REJECTED: &str = "CREDENTIALS_REJECTED";

/// Whether a PENDING_AUTH channel may call `method_id`.
pub fn pending_auth_allows(method_id: u32) -> bool {
    PENDING_AUTH_METHODS.contains(&method_id)
}

/// Check that a verified credential's device id is the device whose Noise static key completed msg3.
///
/// Returns the `Status` to report (code `PERMISSION_DENIED`, safe message [`DEVICE_KEY_MISMATCH`]) when the ids
/// differ or the claimed id is not positive.
pub fn check_device_binding(
    claimed_device_id: i64,
    client_static: &[u8; 32],
) -> Result<(), Status> {
    let derived = device_id_for_static_key(client_static);
    if claimed_device_id > 0 && claimed_device_id == derived {
        return Ok(());
    }
    tracing::warn!(target: "im_protocol::wire2", claimed_device_id, derived_device_id = derived, "credential device does not match the Noise static key");
    Err(Status {
        code: error_code::PERMISSION_DENIED,
        safe_message: DEVICE_KEY_MISMATCH.to_string(),
        ..Default::default()
    })
}

/// Status for a rejected credential (`AUTH_REQUIRED`, never the internal cause).
pub fn credentials_rejected() -> Status {
    Status {
        code: error_code::AUTH_REQUIRED,
        safe_message: CREDENTIALS_REJECTED.to_string(),
        ..Default::default()
    }
}

/// SESSION message with `state` and `body`.
pub fn session_message(state: u8, body: &SessionState) -> WireMessage {
    WireMessage::new(Fields::Session { state }, body.encode_to_vec())
}

/// SESSION(PENDING_AUTH) optionally carrying the reason a credential was not accepted.
pub fn pending_auth_message(device_ref: &str, reason: Option<Status>) -> WireMessage {
    session_message(
        session_state::PENDING_AUTH,
        &SessionState {
            device_ref: device_ref.to_string(),
            reason,
            ..Default::default()
        },
    )
}

/// Decode the SESSION body of a message (`None` for other kinds or an undecodable body).
pub fn decode_session_state(message: &WireMessage) -> Option<(u8, SessionState)> {
    let Fields::Session { state } = message.fields else {
        return None;
    };
    SessionState::decode(message.body.as_slice())
        .ok()
        .map(|s| (state, s))
}

/// Decode a `wire.Authenticate` REQUEST; `REQ_PAYLOAD_INVALID` (non-fatal) when the body does not decode.
pub fn decode_authenticate_request(
    message: &WireMessage,
) -> WireResult<(u64, AuthenticateRequest)> {
    match message.fields {
        Fields::Request {
            request_id,
            method_id,
            ..
        } if method_id == WIRE_AUTHENTICATE_METHOD_ID => {
            let request = AuthenticateRequest::decode(message.body.as_slice()).map_err(|e| {
                WireError::new(
                    WireReason::ReqPayloadInvalid,
                    format!("AuthenticateRequest: {e}"),
                )
            })?;
            Ok((request_id, request))
        }
        _ => Err(WireError::new(
            WireReason::ReqPayloadInvalid,
            "not a wire.Authenticate REQUEST",
        )),
    }
}

/// `wire.Authenticate` REQUEST (client side).
pub fn authenticate_request_message(
    wire_request_id: u64,
    access_token: &str,
    device_ref: &str,
    deadline_ms: u32,
) -> WireMessage {
    WireMessage::new(
        Fields::Request {
            request_id: wire_request_id,
            method_id: WIRE_AUTHENTICATE_METHOD_ID,
            deadline_ms,
        },
        AuthenticateRequest {
            access_token: access_token.to_string(),
            device_ref: device_ref.to_string(),
        }
        .encode_to_vec(),
    )
}

/// `wire.Authenticate` RESPONSE.
pub fn authenticate_response_message(
    wire_request_id: u64,
    response: &AuthenticateResponse,
) -> WireMessage {
    WireMessage::new(
        Fields::Response {
            request_id: wire_request_id,
            method_id: WIRE_AUTHENTICATE_METHOD_ID,
        },
        response.encode_to_vec(),
    )
}

/// `wire.Authenticate` ERROR carrying `status`.
pub fn authenticate_error_message(wire_request_id: u64, status: &Status) -> WireMessage {
    WireMessage::new(
        Fields::Error {
            request_id: wire_request_id,
            method_id: WIRE_AUTHENTICATE_METHOD_ID,
        },
        status.encode_to_vec(),
    )
}

/// Opaque device ref used in SESSION bodies for a Uk numeric device id.
pub fn device_ref(device_id: i64) -> String {
    format!("dev_{device_id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire2::keys::x25519_public;
    use crate::wire2::message::MessageLimits;

    fn methods_json() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/agent-base/detailed-design/wire/methods.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("read methods.json"))
            .expect("methods json")
    }

    #[test]
    fn pending_auth_allowlist_equals_the_methods_json_pending_allowed_set() {
        let methods = methods_json();
        let mut expected: Vec<u32> = methods["methods"]
            .as_array()
            .expect("methods")
            .iter()
            .filter(|m| m["auth"] == "pending-allowed")
            .map(|m| m["methodId"].as_u64().expect("methodId") as u32)
            .collect();
        expected.sort_unstable();
        let mut actual = PENDING_AUTH_METHODS.to_vec();
        actual.sort_unstable();
        assert_eq!(
            actual, expected,
            "wire allowlist must follow methods.json (wire2-spec §11)"
        );
        for id in expected {
            assert!(
                pending_auth_allows(id),
                "0x{id:08x} must be allowed before authentication"
            );
        }
    }

    #[test]
    fn pending_auth_rejects_every_other_method() {
        for id in [
            ApiMethodId::ApiAuthImportwebtokenauthorization as i32 as u32,
            ApiMethodId::ApiMessagesSendmessage as i32 as u32,
            ApiMethodId::ApiAuthLogout as i32 as u32,
            0x0012_0005, // media.GetFilePart left the allowlist in catalog baseline.7
            0x0040_0003, // host.SubscribeInvocation
            1,
            u32::MAX,
        ] {
            assert!(
                !pending_auth_allows(id),
                "0x{id:08x} must require authentication"
            );
        }
    }

    #[test]
    fn device_binding_accepts_only_the_static_key_device() {
        let key = x25519_public(&[0x33; 32]);
        let device = device_id_for_static_key(&key);
        assert!(check_device_binding(device, &key).is_ok());
        for claimed in [device ^ 1, 0, -device, 2001] {
            let status =
                check_device_binding(claimed, &key).expect_err("mismatch must be rejected");
            assert_eq!(status.code, error_code::PERMISSION_DENIED);
            assert_eq!(status.safe_message, DEVICE_KEY_MISMATCH);
        }
        let other = x25519_public(&[0x34; 32]);
        assert!(
            check_device_binding(device, &other).is_err(),
            "another key never matches"
        );
    }

    #[test]
    fn authenticate_request_round_trips_and_rejects_other_methods() {
        let m = authenticate_request_message(7, "TEST-ONLY-token", "dev_1", 5_000);
        let decoded = WireMessage::decode(&m.encode().unwrap(), &MessageLimits::PENDING_AUTH)
            .unwrap()
            .message;
        let (id, req) = decode_authenticate_request(&decoded).unwrap();
        assert_eq!(
            (id, req.access_token.as_str(), req.device_ref.as_str()),
            (7, "TEST-ONLY-token", "dev_1")
        );
        let other = WireMessage::new(
            Fields::Request {
                request_id: 8,
                method_id: 101,
                deadline_ms: 0,
            },
            Vec::new(),
        );
        assert_eq!(
            decode_authenticate_request(&other).unwrap_err().reason,
            WireReason::ReqPayloadInvalid
        );
        let garbage = WireMessage::new(
            Fields::Request {
                request_id: 9,
                method_id: WIRE_AUTHENTICATE_METHOD_ID,
                deadline_ms: 0,
            },
            vec![0xff, 0xff],
        );
        assert_eq!(
            decode_authenticate_request(&garbage).unwrap_err().reason,
            WireReason::ReqPayloadInvalid
        );
    }

    #[test]
    fn session_builders_carry_state_and_reason() {
        let m = pending_auth_message("dev_9", Some(credentials_rejected()));
        let (state, body) = decode_session_state(&m).unwrap();
        assert_eq!(state, session_state::PENDING_AUTH);
        assert_eq!(body.device_ref, "dev_9");
        assert_eq!(body.reason.unwrap().code, error_code::AUTH_REQUIRED);
        assert!(decode_session_state(&WireMessage::new(Fields::Rekey, Vec::new())).is_none());
        assert_eq!(device_ref(42), "dev_42");
    }
}
