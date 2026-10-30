//! Uk profile of wire2: how the existing Uk envelope (`ApiRequest` / `ApiResponse` / `UkUpdates`) and its numeric
//! ids ride on wire2 messages (ADR-0019 "方法号决策变更": numbers and serialization unchanged).
//!
//! | wire2 message | fixed fields | body |
//! |---|---|---|
//! | REQUEST | `request_id` (per-connection u64), `method_id` = `ApiMethodId` as u32, `deadline_ms` | `ApiRequest` (its `method_id` must equal the header) |
//! | RESPONSE | `request_id`, `method_id` | `ApiResponse` (business errors stay inside `ApiResponse.error`) |
//! | ERROR | `request_id`, `method_id` | `Status` (wire-level request errors only) |
//! | PUSH | `push_seq` (session), `update_id` = `UkConstructorId` of the `UkUpdates` variant | `UkUpdates` |

use super::control::Status;
use super::message::{Fields, WireMessage};
use super::reason::{WireError, WireReason, WireResult};
use crate::protocol::{
    uk_updates, ApiMethodId, ApiRequest, ApiResponse, UkConstructorId, UkUpdates,
};
use prost::Message as _;

/// u32 wire view of an i32 Uk id.
pub fn wire_id(id: i32) -> u32 {
    id as u32
}

/// i32 Uk view of a u32 wire id.
pub fn uk_id(id: u32) -> i32 {
    id as i32
}

/// Whether a method body may be compressed: credential-bearing methods never are (wire2-spec §7, CRIME-class
/// side channels). Covers every `auth.*` method, the custom auth range 100–104 and device registration.
pub fn method_allows_compression(method_id: i32) -> bool {
    match ApiMethodId::try_from(method_id) {
        Ok(m) => {
            let name = m.as_str_name();
            !(name.starts_with("API_AUTH_")
                || name.starts_with("API_UK_AUTH_")
                || name == "API_ACCOUNT_REGISTERDEVICE")
        }
        Err(_) => true,
    }
}

/// REQUEST carrying an `ApiRequest`.
pub fn request_message(
    wire_request_id: u64,
    request: &ApiRequest,
    deadline_ms: u32,
) -> WireMessage {
    WireMessage::new(
        Fields::Request {
            request_id: wire_request_id,
            method_id: wire_id(request.method_id),
            deadline_ms,
        },
        request.encode_to_vec(),
    )
}

/// Decode the `ApiRequest` of a REQUEST; `REQ_PAYLOAD_INVALID` (non-fatal) when the body does not decode or its
/// `method_id` differs from the header.
pub fn decode_request(message: &WireMessage) -> WireResult<(u64, ApiRequest)> {
    let Fields::Request {
        request_id,
        method_id,
        ..
    } = message.fields
    else {
        return Err(WireError::new(
            WireReason::WireUnexpectedFrame,
            "not a REQUEST",
        ));
    };
    let request = ApiRequest::decode(message.body.as_slice())
        .map_err(|e| WireError::new(WireReason::ReqPayloadInvalid, format!("ApiRequest: {e}")))?;
    if wire_id(request.method_id) != method_id {
        return Err(WireError::new(
            WireReason::ReqPayloadInvalid,
            "ApiRequest.method_id differs from the REQUEST header",
        ));
    }
    Ok((request_id, request))
}

/// RESPONSE carrying an `ApiResponse`.
pub fn response_message(
    wire_request_id: u64,
    method_id: i32,
    response: &ApiResponse,
) -> WireMessage {
    WireMessage::new(
        Fields::Response {
            request_id: wire_request_id,
            method_id: wire_id(method_id),
        },
        response.encode_to_vec(),
    )
}

/// Decode the `ApiResponse` of a RESPONSE.
pub fn decode_response(message: &WireMessage) -> WireResult<ApiResponse> {
    ApiResponse::decode(message.body.as_slice())
        .map_err(|e| WireError::new(WireReason::MsgInvalidField, format!("ApiResponse: {e}")))
}

/// Decode the `Status` of an ERROR (or GOAWAY/SESSION reason).
pub fn decode_status(message: &WireMessage) -> Option<Status> {
    Status::decode(message.body.as_slice()).ok()
}

/// `UkConstructorId` of the `UkUpdates` variant (PUSH `update_id`).
pub fn updates_constructor(updates: &UkUpdates) -> i32 {
    use uk_updates::Kind;
    let c = match updates.kind {
        Some(Kind::UpdatesTooLong(_)) => UkConstructorId::UkConstructorUpdatestoolong,
        Some(Kind::UpdateShortMessage(_)) => UkConstructorId::UkConstructorUpdateshortmessage,
        Some(Kind::UpdateShortChatMessage(_)) => {
            UkConstructorId::UkConstructorUpdateshortchatmessage
        }
        Some(Kind::UpdateShort(_)) => UkConstructorId::UkConstructorUpdateshort,
        Some(Kind::UpdatesCombined(_)) => UkConstructorId::UkConstructorUpdatescombined,
        Some(Kind::Updates(_)) | None => UkConstructorId::UkConstructorUpdates,
        Some(Kind::UpdateShortSentMessage(_)) => {
            UkConstructorId::UkConstructorUpdateshortsentmessage
        }
    };
    c as i32
}

/// Unsequenced PUSH (push_seq 0; the sealing session numbers it) carrying `UkUpdates`.
pub fn push_message(updates: &UkUpdates) -> WireMessage {
    WireMessage::new(
        Fields::Push {
            push_seq: 0,
            update_id: wire_id(updates_constructor(updates)),
        },
        updates.encode_to_vec(),
    )
}

/// Serialized unsequenced PUSH for registry sinks ([`super::channel::SealingConnection`]).
pub fn push_bytes(updates: &UkUpdates) -> WireResult<Vec<u8>> {
    push_message(updates).encode_unchecked_fields()
}

/// Ignorable PUSH extension (0x80–0xFF range, wire2-spec §6.2) carrying the Uk L1 delivery `msg_id` (i64 BE)
/// that the client acknowledges with the business RPC `messages.msgsAck` (transport delivery is PUSH_ACK).
pub const EXT_UK_MSG_ID: u8 = 0x81;

/// Serialized unsequenced PUSH carrying `UkUpdates` and the L1 delivery `msg_id` extension.
pub fn push_bytes_with_msg_id(updates: &UkUpdates, msg_id: i64) -> WireResult<Vec<u8>> {
    let mut m = push_message(updates);
    m.ext.push(super::message::Ext {
        ext_type: EXT_UK_MSG_ID,
        value: msg_id.to_be_bytes().to_vec(),
    });
    m.encode_unchecked_fields()
}

/// L1 delivery `msg_id` of a PUSH, if present.
pub fn push_msg_id(message: &WireMessage) -> Option<i64> {
    message
        .ext
        .iter()
        .find(|e| e.ext_type == EXT_UK_MSG_ID)
        .and_then(|e| <[u8; 8]>::try_from(e.value.as_slice()).ok())
        .map(i64::from_be_bytes)
}

/// Decode a serialized PUSH as handed to a registry sink (`push_seq` may still be 0, i.e. unsequenced).
pub fn decode_serialized_push(bytes: &[u8]) -> WireResult<WireMessage> {
    if bytes.first() != Some(&(super::message::MessageKind::Push as u8)) || bytes.len() < 16 {
        return Err(WireError::new(
            WireReason::MsgInvalidField,
            "not a serialized PUSH",
        ));
    }
    let mut probe = bytes.to_vec();
    let unsequenced = probe[4..12] == [0u8; 8];
    if unsequenced {
        probe[4..12].copy_from_slice(&1u64.to_be_bytes());
    }
    let mut message =
        WireMessage::decode(&probe, &super::message::MessageLimits::AUTHENTICATED)?.message;
    if unsequenced {
        if let Fields::Push { push_seq, .. } = &mut message.fields {
            *push_seq = 0;
        }
    }
    Ok(message)
}

/// Diagnostic view of a serialized PUSH in the pre-wire2 container shape (`Message.message_id` = L1 msg_id,
/// payload = `UkUpdates`). For tests/inspection of registry sinks only; it has no wire meaning.
pub fn push_container_view(bytes: &[u8]) -> WireResult<crate::protocol::MessageContainer> {
    message_container_view(&decode_serialized_push(bytes)?)
}

/// Diagnostic container view of an opened PUSH or RESPONSE message (tests/inspection only; no wire meaning):
/// PUSH → `Message{message_id: L1 msg_id, payload: UkUpdates}`, RESPONSE → `Message{payload: ApiResponse}`.
pub fn message_container_view(
    message: &WireMessage,
) -> WireResult<crate::protocol::MessageContainer> {
    if let Fields::Response { .. } = message.fields {
        let response = decode_response(message)?;
        return Ok(crate::protocol::MessageContainer {
            messages: vec![crate::protocol::Message {
                message_id: response.request_id,
                constructor_id: crate::constants::api::API_RESPONSE,
                payload: Some(crate::protocol::message::Payload::ApiResponse(response)),
                ..Default::default()
            }],
            message_count: 1,
            ..Default::default()
        });
    }
    let updates = decode_push(message)?;
    let message = message.clone();
    Ok(crate::protocol::MessageContainer {
        messages: vec![crate::protocol::Message {
            message_id: push_msg_id(&message).unwrap_or_default(),
            constructor_id: crate::constants::update::UPDATE_LIST,
            payload: Some(crate::protocol::message::Payload::UkUpdates(updates)),
            ..Default::default()
        }],
        message_count: 1,
        ..Default::default()
    })
}

/// Decode the `UkUpdates` of a PUSH.
pub fn decode_push(message: &WireMessage) -> WireResult<UkUpdates> {
    UkUpdates::decode(message.body.as_slice())
        .map_err(|e| WireError::new(WireReason::MsgInvalidField, format!("UkUpdates: {e}")))
}

/// `ApiResponse` failure built from an ERROR status (so pending callbacks complete with the catalog code).
pub fn response_from_status(api_request_id: i64, status: &Status) -> ApiResponse {
    use crate::protocol::{api_response, ApiError};
    ApiResponse {
        request_id: api_request_id,
        success: false,
        result: Some(api_response::Result::Error(ApiError {
            code: status.code,
            message: status.safe_message.clone(),
            details: String::new(),
        })),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire2::message::MessageLimits;

    #[test]
    fn uk_method_ids_ride_as_u32_two_complement() {
        assert_eq!(
            wire_id(ApiMethodId::ApiMessagesSendmessage as i32),
            0x545c_d15a
        );
        assert_eq!(
            wire_id(ApiMethodId::ApiMessagesGetdialogs as i32),
            0xa0f4_cb4f
        );
        assert_eq!(
            uk_id(0xa0f4_cb4f),
            ApiMethodId::ApiMessagesGetdialogs as i32
        );
    }

    #[test]
    fn request_round_trips_and_rejects_header_mismatch() {
        let req = ApiRequest {
            request_id: 77,
            method_id: ApiMethodId::ApiMessagesSendmessage as i32,
            params: vec![1, 2],
            ..Default::default()
        };
        let msg = request_message(3, &req, 15_000);
        let back = WireMessage::decode(&msg.encode().unwrap(), &MessageLimits::AUTHENTICATED)
            .unwrap()
            .message;
        assert_eq!(decode_request(&back).unwrap(), (3, req.clone()));
        let mut forged = back.clone();
        forged.fields = Fields::Request {
            request_id: 3,
            method_id: wire_id(ApiMethodId::ApiAuthLogin as i32),
            deadline_ms: 0,
        };
        assert_eq!(
            decode_request(&forged).unwrap_err().reason,
            WireReason::ReqPayloadInvalid
        );
    }

    #[test]
    fn credential_methods_are_never_compressed() {
        assert!(!method_allows_compression(ApiMethodId::ApiAuthLogin as i32));
        assert!(!method_allows_compression(
            ApiMethodId::ApiAuthRegister as i32
        ));
        assert!(!method_allows_compression(
            ApiMethodId::ApiAuthSignin as i32
        ));
        assert!(!method_allows_compression(
            ApiMethodId::ApiAccountRegisterdevice as i32
        ));
        assert!(method_allows_compression(
            ApiMethodId::ApiMessagesSendmessage as i32
        ));
    }

    #[test]
    fn push_uses_the_updates_constructor_and_is_unsequenced() {
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(Default::default())),
        };
        let m = push_message(&updates);
        assert_eq!(
            m.fields,
            Fields::Push {
                push_seq: 0,
                update_id: 0x74ae_4240
            }
        );
        assert_eq!(decode_push(&m).unwrap(), updates);
        assert!(m.encode().is_err(), "push_seq 0 is never valid on the wire");
        assert!(push_bytes(&updates).is_ok());
        let with_id = push_bytes_with_msg_id(&updates, 4_096).unwrap();
        let mut probe = with_id.clone();
        probe[4..12].copy_from_slice(&1u64.to_be_bytes());
        let decoded = WireMessage::decode(&probe, &MessageLimits::AUTHENTICATED)
            .unwrap()
            .message;
        assert_eq!(push_msg_id(&decoded), Some(4_096));
        assert_eq!(push_msg_id(&m), None);
        let view = push_container_view(&with_id).unwrap();
        assert_eq!(view.messages[0].message_id, 4_096);
        assert!(decode_serialized_push(b"{}").is_err());
    }
}
