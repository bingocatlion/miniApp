use mp_im_protocol::protocol::{
    message_content, message_envelope, MessagesSendRequest, SyncState, UpdatesDifference,
    UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse, UpdatesGetStateResponse,
    UpdatesState, UpdatesStateCtor,
};
use prost::Message;
use prost_types::field_descriptor_proto::{Label, Type};
use prost_types::{DescriptorProto, EnumDescriptorProto, FieldDescriptorProto, FileDescriptorSet};

const SCHEMA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/im-protocol-descriptor.bin"));

/// Only code-generation metadata is omitted from the SDK's reflection descriptors.
#[cfg(feature = "descriptor-set")]
#[test]
fn reflection_preserves_schema_without_source_info() {
    let mut full = FileDescriptorSet::decode(mp_im_protocol::PROTOCOL_DESCRIPTOR_SET).unwrap();
    assert!(full.file.iter().any(|file| file.source_code_info.is_some()));

    let reflection =
        FileDescriptorSet::decode(mp_im_protocol::PROTOCOL_REFLECTION_DESCRIPTOR_SET).unwrap();
    assert!(
        reflection
            .file
            .iter()
            .all(|file| file.source_code_info.is_none()),
        "runtime reflection includes source locations and comments"
    );
    for file in &mut full.file {
        file.source_code_info = None;
    }
    assert!(
        full == reflection,
        "runtime reflection changed the wire schema"
    );
}

/// The history descriptor retains the published schema of its messages in a much smaller bundle.
#[cfg(feature = "descriptor-set")]
#[test]
fn history_reflection_preserves_message_types_in_a_scoped_descriptor() {
    let full_bytes = mp_im_protocol::PROTOCOL_REFLECTION_DESCRIPTOR_SET;
    let history_bytes = mp_im_protocol::PROTOCOL_HISTORY_DESCRIPTOR_SET;
    assert!(
        history_bytes.len() < full_bytes.len() / 4,
        "expected a history-only bundle, got {} of {} descriptor bytes",
        history_bytes.len(),
        full_bytes.len(),
    );

    let full = FileDescriptorSet::decode(full_bytes).unwrap();
    let history = FileDescriptorSet::decode(history_bytes).unwrap();
    assert_eq!(history.file.len(), full.file.len());
    for (scoped, original) in history.file.iter().zip(&full.file) {
        assert_eq!(scoped.name, original.name);
        assert_eq!(scoped.dependency, original.dependency);
        assert!(scoped
            .message_type
            .iter()
            .all(|retained| original.message_type.contains(retained)));
        assert!(scoped
            .enum_type
            .iter()
            .all(|retained| original.enum_type.contains(retained)));
    }
    for name in [
        "StoredMessage",
        "MessageContent",
        "MessageEntity",
        "MediaContent",
    ] {
        assert_eq!(message(&history, name), message(&full, name));
    }
}

/// The response shape understood by clients before the v2 position field was added.
#[derive(Clone, PartialEq, Message)]
struct LegacyGetStateResponse {
    #[prost(message, optional, tag = "1")]
    result: Option<UpdatesState>,
}

/// Finds a top-level message in the schema used to generate the production Rust types.
fn message<'a>(schema: &'a FileDescriptorSet, name: &str) -> &'a DescriptorProto {
    schema
        .file
        .iter()
        .flat_map(|file| &file.message_type)
        .find(|message| message.name() == name)
        .unwrap_or_else(|| panic!("missing message {name}"))
}

/// Finds a top-level enum in the production schema.
fn proto_enum<'a>(schema: &'a FileDescriptorSet, name: &str) -> &'a EnumDescriptorProto {
    schema
        .file
        .iter()
        .flat_map(|file| &file.enum_type)
        .find(|proto_enum| proto_enum.name() == name)
        .unwrap_or_else(|| panic!("missing enum {name}"))
}

/// Checks field presence, tag and descriptor type.
fn field<'a>(
    message: &'a DescriptorProto,
    name: &str,
    number: i32,
    wire_type: Type,
) -> &'a FieldDescriptorProto {
    let field = message
        .field
        .iter()
        .find(|field| field.name() == name)
        .unwrap_or_else(|| panic!("missing field {}.{name}", message.name()));
    assert_eq!(field.number(), number, "{}.{name}", message.name());
    assert_eq!(field.r#type(), wire_type, "{}.{name}", message.name());
    field
}

/// Verifies compatibility-critical numbers, discriminators and cursor widths.
#[test]
fn envelope_v2_adds_wire_contract_without_retyping_legacy_cursors() {
    let schema = FileDescriptorSet::decode(SCHEMA).expect("valid production descriptor");
    let methods = proto_enum(&schema, "ApiMethodId");
    for (name, number) in [
        ("API_MESSAGES_SENDMESSAGE", 1415369050),
        ("API_UPDATES_GETSTATE", -304838614),
        ("API_MESSAGES_SEND", 820001),
        ("API_MESSAGES_GET_INBOX", 820002),
        ("API_MESSAGES_ACK_INBOX", 820003),
    ] {
        let value = methods.value.iter().find(|value| value.name() == name);
        assert_eq!(value.map(|value| value.number()), Some(number), "{name}");
    }

    let update = message(&schema, "UkUpdate");
    for (name, tag, ctor) in [
        ("update_message", 860, "UpdateMessageCtor"),
        ("update_channel_message", 861, "UpdateChannelMessageCtor"),
        ("update_qts", 862, "UpdateQtsCtor"),
        ("update_state", 863, "UpdateStateCtor"),
        (
            "update_conversation_cleared",
            864,
            "UpdateConversationClearedCtor",
        ),
    ] {
        let constructor = field(update, name, tag, Type::Message);
        assert_eq!(constructor.type_name(), format!(".im.protocol.{ctor}"));
        assert_eq!(constructor.oneof_index, Some(0));
    }

    let envelope = message(&schema, "MessageEnvelope");
    for (tag, name) in [(10, "plain"), (11, "sealed")] {
        let payload = field(envelope, name, tag, Type::Message);
        let index = payload.oneof_index.expect("payload discriminator");
        assert_eq!(envelope.oneof_decl[index as usize].name(), "payload");
    }
    let send = message(&schema, "MessagesSendRequest");
    assert_eq!(
        field(send, "envelopes", 1, Type::Message).label(),
        Label::Repeated
    );
    assert_eq!(
        field(send, "e2ee", 2, Type::Message).type_name(),
        ".im.protocol.E2eeSendContext"
    );

    let state = message(&schema, "SyncState");
    let old_state = message(&schema, "UpdatesStateCtor");
    for (name, tag, old_tag) in [("pts", 1, 1), ("seq", 2, 4), ("qts", 3, 2)] {
        field(state, name, tag, Type::Int64);
        field(old_state, name, old_tag, Type::Int32);
    }
    field(message(&schema, "MessageKey"), "conv_seq", 1, Type::Int64);
    field(
        message(&schema, "MessagesGetInboxRequest"),
        "after_qts",
        1,
        Type::Int64,
    );
    field(
        message(&schema, "MessagesGetInboxResponse"),
        "covered_qts",
        2,
        Type::Int64,
    );
    field(
        message(&schema, "MessagesAckInboxRequest"),
        "max_qts",
        1,
        Type::Int64,
    );
}

/// Locks the additive v2 dialog-list tags and the old dialog-list result.
#[test]
fn envelope_v2_dialog_list_preserves_the_legacy_result_tag() {
    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let request = message(&schema, "MessagesGetDialogsRequest");
    field(request, "limit", 6, Type::Int32);
    field(request, "cursor", 10, Type::String);
    let response = message(&schema, "MessagesGetDialogsResponse");
    assert_eq!(
        field(response, "result", 1, Type::Message).type_name(),
        ".im.protocol.MessagesDialogs"
    );
    assert_eq!(
        field(response, "state", 10, Type::Message).type_name(),
        ".im.protocol.SyncState"
    );
    let items = field(response, "items", 11, Type::Message);
    assert_eq!(items.type_name(), ".im.protocol.DialogItem");
    assert_eq!(items.label(), Label::Repeated);
    field(response, "has_more", 12, Type::Bool);
    field(response, "next_cursor", 13, Type::String);
    field(
        message(&schema, "DialogItem"),
        "top_conv_seq",
        3,
        Type::Int64,
    );
}

/// Locks the targeted dialog tags and the additive Wire2 notification selector.
#[test]
fn envelope_v2_peer_dialogs_preserve_the_legacy_result_tag() {
    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let request = message(&schema, "MessagesGetPeerDialogsRequest");
    let peers = field(request, "peers", 1, Type::Message);
    assert_eq!(peers.type_name(), ".im.protocol.InputDialogPeer");
    assert_eq!(peers.label(), Label::Repeated);
    assert!(field(request, "session_ref", 10, Type::String).proto3_optional());
    let response = message(&schema, "MessagesGetPeerDialogsResponse");
    assert_eq!(
        field(response, "result", 1, Type::Message).type_name(),
        ".im.protocol.MessagesPeerDialogs"
    );
    assert_eq!(
        field(response, "state", 10, Type::Message).type_name(),
        ".im.protocol.SyncState"
    );
    let items = field(response, "items", 11, Type::Message);
    assert_eq!(items.type_name(), ".im.protocol.DialogItem");
    assert_eq!(items.label(), Label::Repeated);
    field(response, "has_more", 12, Type::Bool);
}

/// Locks both history coordinate systems to the upstream additive wire schema.
#[test]
fn envelope_v2_history_preserves_the_legacy_peer_and_result() {
    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let request = message(&schema, "MessagesGetHistoryRequest");
    assert_eq!(
        field(request, "peer", 1, Type::Message).type_name(),
        ".im.protocol.InputPeer"
    );
    field(request, "offset_id", 2, Type::Int32);
    field(request, "limit", 5, Type::Int32);
    assert_eq!(
        field(request, "conversation", 10, Type::Message).type_name(),
        ".im.protocol.ConversationRef"
    );
    field(request, "before_conv_seq", 11, Type::Int64);
    field(request, "after_conv_seq", 12, Type::Int64);
    field(request, "around_conv_seq", 13, Type::Int64);

    let response = message(&schema, "MessagesGetHistoryResponse");
    assert_eq!(
        field(response, "result", 1, Type::Message).type_name(),
        ".im.protocol.MessagesMessages"
    );
    let messages = field(response, "messages", 10, Type::Message);
    assert_eq!(messages.type_name(), ".im.protocol.StoredMessage");
    assert_eq!(messages.label(), Label::Repeated);
    assert_eq!(
        field(response, "users", 11, Type::Message).type_name(),
        ".im.protocol.User"
    );
    assert_eq!(
        field(response, "chats", 12, Type::Message).type_name(),
        ".im.protocol.Chat"
    );
    field(response, "top_conv_seq", 13, Type::Int64);
    field(response, "e2ee_from_conv_seq", 14, Type::Int64);
}

/// Locks the private read coordinates to the additive Wire2 field numbers.
#[test]
fn envelope_v2_read_history_preserves_legacy_coordinates() {
    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let methods = proto_enum(&schema, "ApiMethodId");
    assert_eq!(
        methods
            .value
            .iter()
            .find(|value| value.name() == "API_MESSAGES_READHISTORY")
            .map(|value| value.number()),
        Some(238054714),
    );
    let request = message(&schema, "MessagesReadHistoryRequest");
    assert_eq!(
        field(request, "peer", 1, Type::Message).type_name(),
        ".im.protocol.InputPeer"
    );
    field(request, "max_id", 2, Type::Int32);
    assert_eq!(
        field(request, "conversation", 10, Type::Message).type_name(),
        ".im.protocol.ConversationRef"
    );
    field(request, "max_conv_seq", 11, Type::Int64);
    assert_eq!(
        field(request, "still_unread", 12, Type::Int32).proto3_optional,
        Some(true)
    );
    field(request, "max_hlc", 13, Type::Int64);

    for (name, legacy_max_id) in [
        ("UpdateReadHistoryInboxCtor", 4),
        ("UpdateReadHistoryOutboxCtor", 2),
    ] {
        let update = message(&schema, name);
        field(update, "max_id", legacy_max_id, Type::Int32);
        assert_eq!(
            field(update, "conversation", 10, Type::Message).type_name(),
            ".im.protocol.ConversationRef"
        );
        field(update, "max_conv_seq", 11, Type::Int64);
        field(update, "max_hlc", 12, Type::Int64);
    }
}

/// Confirms compatible bytes and the full-width read coordinates emitted by the generated types.
#[test]
fn envelope_v2_read_history_round_trips_both_coordinate_formats() {
    use mp_im_protocol::protocol::{
        input_peer, ConversationKind, ConversationRef, InputPeer, InputPeerUserCtor,
        MessagesReadHistoryRequest, UpdateReadHistoryInboxCtor, UpdateReadHistoryOutboxCtor,
    };

    #[derive(Clone, PartialEq, Message)]
    struct LegacyReadHistoryRequest {
        #[prost(message, optional, tag = "1")]
        peer: Option<InputPeer>,
        #[prost(int32, tag = "2")]
        max_id: i32,
    }

    let peer = Some(InputPeer {
        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
            user_id: 30,
            ..Default::default()
        })),
    });
    let old = LegacyReadHistoryRequest {
        peer: peer.clone(),
        max_id: 50,
    };
    let legacy = MessagesReadHistoryRequest {
        peer,
        max_id: 50,
        ..Default::default()
    };
    assert_eq!(legacy.encode_to_vec(), old.encode_to_vec());
    assert_eq!(
        MessagesReadHistoryRequest::decode(old.encode_to_vec().as_slice()).unwrap(),
        legacy
    );

    let conversation = Some(ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: 11,
        user_hi: 30,
        ..Default::default()
    });
    let position = (1_i64 << 53) + 19;
    let request = MessagesReadHistoryRequest {
        conversation: conversation.clone(),
        max_conv_seq: position,
        still_unread: Some(0),
        max_hlc: position + 1,
        ..Default::default()
    };
    assert_eq!(
        MessagesReadHistoryRequest::decode(request.encode_to_vec().as_slice()).unwrap(),
        request
    );
    assert_eq!(
        LegacyReadHistoryRequest::decode(request.encode_to_vec().as_slice()).unwrap(),
        LegacyReadHistoryRequest::default()
    );
    let inbox = UpdateReadHistoryInboxCtor {
        conversation: conversation.clone(),
        max_conv_seq: position,
        ..Default::default()
    };
    let outbox = UpdateReadHistoryOutboxCtor {
        conversation,
        max_conv_seq: position,
        ..Default::default()
    };
    assert_eq!(
        UpdateReadHistoryInboxCtor::decode(inbox.encode_to_vec().as_slice()).unwrap(),
        inbox
    );
    assert_eq!(
        UpdateReadHistoryOutboxCtor::decode(outbox.encode_to_vec().as_slice()).unwrap(),
        outbox
    );
}

/// Checks both decoding and encoding against bytes produced by the independent protoc compiler.
#[test]
fn upstream_envelope_and_legacy_state_bytes_round_trip() {
    // a352bf1 `zymi_message.proto`: canonical DM 101–102, a random_id above u32 and text "hi".
    let send_bytes = hex::decode("0a180801120608011865206618808080801052060a040a026869").unwrap();
    let request = MessagesSendRequest::decode(send_bytes.as_slice()).unwrap();
    let [envelope] = request.envelopes.as_slice() else {
        panic!("expected a one-message batch");
    };
    let conversation = envelope.conversation.as_ref().unwrap();
    assert_eq!((conversation.user_lo, conversation.user_hi), (101, 102));
    assert_eq!(envelope.random_id, 1_i64 << 32);
    let Some(message_envelope::Payload::Plain(content)) = &envelope.payload else {
        panic!("expected a plaintext envelope");
    };
    let Some(message_content::Kind::Text(text)) = &content.kind else {
        panic!("expected text content");
    };
    assert_eq!(text.text, "hi");
    assert_eq!(request.encode_to_vec(), send_bytes);

    // miniApp f51ae2a: the original UpdatesStateCtor remains a readable, identical wire body.
    let state_bytes = hex::decode("087b10041880e9f6b80620072803").unwrap();
    let state = UpdatesStateCtor::decode(state_bytes.as_slice()).unwrap();
    assert_eq!(
        (state.pts, state.qts, state.date, state.seq),
        (123, 4, 1_730_000_000, 7)
    );
    assert_eq!(state.encode_to_vec(), state_bytes);
}

/// A v2 response carries wide positions while a legacy decoder still sees its original body.
#[test]
fn envelope_v2_initial_state_preserves_legacy_body_and_wide_positions() {
    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let response = message(&schema, "UpdatesGetStateResponse");
    let legacy_field = field(response, "result", 1, Type::Message);
    assert_eq!(legacy_field.type_name(), ".im.protocol.UpdatesState");
    let extension = field(response, "sync_state", 2, Type::Message);
    assert_eq!(extension.type_name(), ".im.protocol.SyncState");
    assert_eq!(extension.label(), Label::Optional);

    let legacy = hex::decode("0a100a0e087b10041880e9f6b80620072803").unwrap();
    let parsed_legacy = UpdatesGetStateResponse::decode(legacy.as_slice()).unwrap();
    assert_eq!(parsed_legacy.encode_to_vec(), legacy);

    let high = 1_i64 << 32;
    let positions = SyncState {
        pts: high + 3,
        seq: high + 28,
        qts: high + 17,
        date: 1_730_000_000,
    };
    let mut both = legacy.clone();
    both.push(0x12);
    positions.encode_length_delimited(&mut both).unwrap();
    let decoded = UpdatesGetStateResponse::decode(both.as_slice()).unwrap();
    assert_eq!(decoded.encode_to_vec(), both);
    let legacy_client = LegacyGetStateResponse::decode(both.as_slice()).unwrap();
    assert_eq!(legacy_client.encode_to_vec(), legacy);
}

/// V2 difference cursors use an additive field in both directions.
#[test]
fn envelope_v2_difference_preserves_legacy_frames_and_wide_positions() {
    #[derive(Clone, PartialEq, Message)]
    struct LegacyDifferenceResponse {
        #[prost(message, optional, tag = "1")]
        result: Option<UpdatesDifference>,
    }

    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let request = message(&schema, "UpdatesGetDifferenceRequest");
    assert_eq!(
        field(request, "from_state", 9, Type::Message).type_name(),
        ".im.protocol.SyncState"
    );
    let response = message(&schema, "UpdatesGetDifferenceResponse");
    assert_eq!(
        field(response, "sync_state", 2, Type::Message).type_name(),
        ".im.protocol.SyncState"
    );

    let legacy_request = hex::decode("0807200128093805").unwrap();
    let request = UpdatesGetDifferenceRequest::decode(legacy_request.as_slice()).unwrap();
    assert_eq!((request.pts, request.qts, request.seq), (7, 9, 5));
    assert_eq!(request.encode_to_vec(), legacy_request);

    let high = 1_i64 << 32;
    let positions = SyncState {
        pts: high + 3,
        seq: high + 28,
        qts: high + 17,
        date: 1_730_000_000,
    };
    let mut full_request = legacy_request;
    full_request.push(0x4a);
    positions
        .encode_length_delimited(&mut full_request)
        .unwrap();
    let request = UpdatesGetDifferenceRequest::decode(full_request.as_slice()).unwrap();
    assert_eq!(request.encode_to_vec(), full_request);

    let legacy_response = vec![0x0a, 0x00];
    let response = UpdatesGetDifferenceResponse::decode(legacy_response.as_slice()).unwrap();
    assert_eq!(response.encode_to_vec(), legacy_response);
    let mut full_response = legacy_response.clone();
    full_response.push(0x12);
    positions
        .encode_length_delimited(&mut full_response)
        .unwrap();
    let response = UpdatesGetDifferenceResponse::decode(full_response.as_slice()).unwrap();
    assert_eq!(response.encode_to_vec(), full_response);
    let legacy_client = LegacyDifferenceResponse::decode(full_response.as_slice()).unwrap();
    assert_eq!(legacy_client.encode_to_vec(), legacy_response);
}

/// Verifies exact legacy bytes and full-width varints for both receipt directions and the reply.
#[test]
fn envelope_v2_read_history_pts_keep_tags_and_full_width() {
    use mp_im_protocol::protocol::{
        MessagesAffectedMessagesCtor, UpdateReadHistoryInboxCtor, UpdateReadHistoryOutboxCtor,
    };

    /// Decodes unchanged varint bytes and checks for truncation on re-encoding.
    fn verify<T: Message + Default>(tag: u32, pts_count_tag: u32) {
        for pts in [1_i64, i64::from(i32::MAX), 9_007_199_254_741_033, i64::MAX] {
            let mut bytes = Vec::new();
            prost::encoding::int64::encode(tag, &pts, &mut bytes);
            prost::encoding::int32::encode(pts_count_tag, &1, &mut bytes);
            let receipt = T::decode(bytes.as_slice()).expect("read receipt");
            assert_eq!(receipt.encode_to_vec(), bytes, "PTS {pts}");
        }
    }

    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    for (name, tag, pts_count_tag) in [
        ("UpdateReadHistoryInboxCtor", 6, 7),
        ("UpdateReadHistoryOutboxCtor", 3, 4),
        ("MessagesAffectedMessagesCtor", 1, 2),
    ] {
        let constructor = message(&schema, name);
        field(constructor, "pts", tag, Type::Int64);
        field(constructor, "pts_count", pts_count_tag, Type::Int32);
    }
    verify::<UpdateReadHistoryInboxCtor>(6, 7);
    verify::<UpdateReadHistoryOutboxCtor>(3, 4);
    verify::<MessagesAffectedMessagesCtor>(1, 2);
}

/// Verifies the source schema's additive fields for getting a sync difference.
#[test]
fn envelope_v2_sync_fields_extend_the_legacy_difference() {
    let schema = FileDescriptorSet::decode(SCHEMA).unwrap();
    let request = message(&schema, "UpdatesGetDifferenceRequest");
    field(request, "seq", 7, Type::Int64);
    assert!(field(request, "seq_limit", 8, Type::Int32).proto3_optional());
    field(request, "pts", 1, Type::Int32);
    field(request, "qts", 5, Type::Int32);

    for name in ["UpdatesDifferenceCtor", "UpdatesDifferenceSliceCtor"] {
        let payload = message(&schema, name);
        for (field_name, tag, proto_type) in [
            ("state_entries", 10, "StateEntry"),
            ("qts_entries", 11, "QtsEntry"),
            ("channel_hints", 13, "UpdateChannelTooLongCtor"),
        ] {
            let entry = field(payload, field_name, tag, Type::Message);
            assert_eq!(entry.label(), Label::Repeated);
            assert_eq!(entry.type_name(), format!(".im.protocol.{proto_type}"));
        }
        field(payload, "key_counts", 12, Type::Message);
        field(payload, "channel_hints_truncated", 14, Type::Bool);
    }
    let too_long = message(&schema, "UpdatesDifferenceTooLongCtor");
    field(too_long, "pts", 1, Type::Int32);
    field(too_long, "pts_too_long", 10, Type::Bool);
    field(too_long, "seq_too_long", 11, Type::Bool);
    field(too_long, "state", 12, Type::Message);
    field(
        message(&schema, "UpdatesStateCtor"),
        "has_im_state",
        6,
        Type::Bool,
    );
}
