//! Incremental Wire2 group-operation fields preserve the existing protobuf method and legacy fields.

use mp_im_protocol::protocol::{
    messages_invited_users, ConversationKind, ConversationRef, MessagesCreateChatRequest,
    MessagesCreateChatResponse, MessagesInvitedUsers, MessagesInvitedUsersCtor,
};
use prost::Message;

/// Locks additive field tags/types and the absence semantics of legacy requests and responses.
#[test]
fn should_keep_group_operation_extensions_optional_without_changing_legacy_field_numbers() {
    use prost_types::{field_descriptor_proto::Type, FileDescriptorSet};
    let schema = FileDescriptorSet::decode(
        include_bytes!(concat!(env!("OUT_DIR"), "/im-protocol-descriptor.bin")).as_slice(),
    )
    .unwrap();
    let messages: Vec<_> = schema
        .file
        .iter()
        .flat_map(|file| &file.message_type)
        .collect();
    let request = messages
        .iter()
        .find(|message| message.name() == "MessagesCreateChatRequest")
        .unwrap();
    let response = messages
        .iter()
        .find(|message| message.name() == "MessagesCreateChatResponse")
        .unwrap();
    for (owner, name, tag, kind, optional) in [
        (request, "users", 1, Type::Message, false),
        (request, "title", 2, Type::String, false),
        (request, "ttl_period", 3, Type::Int32, true),
        (request, "operation_id", 100, Type::String, true),
        (response, "result", 1, Type::Message, false),
        (response, "conversation", 100, Type::Message, false),
        (response, "replayed", 101, Type::Bool, true),
    ] {
        let field = owner
            .field
            .iter()
            .find(|field| field.name() == name)
            .unwrap();
        assert_eq!(
            (field.number(), field.r#type(), field.proto3_optional()),
            (tag, kind, optional),
            "{}.{name}",
            owner.name()
        );
    }
    assert_eq!(
        response
            .field
            .iter()
            .find(|field| field.name() == "conversation")
            .unwrap()
            .type_name(),
        ".im.protocol.ConversationRef"
    );
    let legacy = MessagesCreateChatRequest::decode([0x12, 1, b'x'].as_slice()).unwrap();
    assert_eq!(legacy.operation_id, None);
    assert_eq!(legacy.title, "x");
    let legacy = MessagesCreateChatResponse::decode([].as_slice()).unwrap();
    assert_eq!(legacy.conversation, None);
    assert_eq!(legacy.replayed, None);
    let created = MessagesCreateChatResponse {
        replayed: Some(false),
        ..Default::default()
    };
    assert_eq!(
        MessagesCreateChatResponse::decode(created.encode_to_vec().as_slice())
            .unwrap()
            .replayed,
        Some(false)
    );
}

/// A client-owned operation key must survive request decoding and re-encoding across a connection retry.
#[test]
fn should_preserve_the_stable_group_operation_key_on_its_incremental_wire_tag() {
    let legacy = MessagesCreateChatRequest {
        title: "稳定创建".into(),
        ttl_period: Some(120),
        ..Default::default()
    }
    .encode_to_vec();
    let operation = "018f20d5-f600-7000-8000-000000000042";
    let mut wire = legacy;
    wire.extend_from_slice(&[0xa2, 0x06, operation.len() as u8]); // tag 100, length-delimited
    wire.extend_from_slice(operation.as_bytes());
    let decoded = MessagesCreateChatRequest::decode(wire.as_slice()).unwrap();
    assert_eq!(decoded.title, "稳定创建");
    assert_eq!(decoded.ttl_period, Some(120));
    assert_eq!(
        decoded.encode_to_vec(),
        wire,
        "operation key cannot be dropped during retry serialization"
    );
}

/// The response's original tag remains readable by clients that know no Wire2 group extensions.
#[derive(Clone, PartialEq, Message)]
struct LegacyCreateChatResponse {
    #[prost(message, optional, tag = "1")]
    result: Option<MessagesInvitedUsers>,
}

/// An explicit full-width group reference and replay marker survive a response retry without replacing result.
#[test]
fn should_preserve_the_original_group_reference_and_replay_marker_alongside_the_legacy_result() {
    let result = MessagesInvitedUsers {
        kind: Some(messages_invited_users::Kind::MessagesInvitedUsers(
            MessagesInvitedUsersCtor {
                updates: None,
                missing_invitees: Vec::new(),
            },
        )),
    };
    let legacy = MessagesCreateChatResponse {
        result: Some(result.clone()),
        ..Default::default()
    }
    .encode_to_vec();
    let reference = ConversationRef {
        kind: ConversationKind::Chat as i32,
        id: 9007199254740993,
        user_lo: 0,
        user_hi: 0,
    }
    .encode_to_vec();
    let mut wire = legacy.clone();
    wire.extend_from_slice(&[0xa2, 0x06, reference.len() as u8]);
    wire.extend_from_slice(&reference);
    wire.extend_from_slice(&[0xa8, 0x06, 1]); // tag 101, replayed = true
    let decoded = MessagesCreateChatResponse::decode(wire.as_slice()).unwrap();
    assert_eq!(decoded.result, Some(result));
    assert_eq!(
        decoded.encode_to_vec(),
        wire,
        "stable group reference and replay status must not be discarded"
    );
    let old = LegacyCreateChatResponse::decode(wire.as_slice()).unwrap();
    assert_eq!(
        old.encode_to_vec(),
        legacy,
        "old clients still read the original result tag"
    );
}
