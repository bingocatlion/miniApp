//! Additive current-group versions preserve exact int64 values and legacy result decoding.

use mp_im_protocol::protocol::{MessagesChatFull, MessagesGetFullChatResponse};
use prost::Message;

/// Constructs only the extension fields so the assertion exercises the production decoder's preservation.
#[derive(Clone, PartialEq, Message)]
struct GroupViewVersions {
    #[prost(int64, optional, tag = "100")]
    revision: Option<i64>,
    #[prost(int64, optional, tag = "101")]
    member_revision: Option<i64>,
}

/// A legacy client only knows the original details result.
#[derive(Clone, PartialEq, Message)]
struct LegacyGroupView {
    #[prost(message, optional, tag = "1")]
    result: Option<MessagesChatFull>,
}

/// Old frames omit the versions, explicit zero remains present, and old decoders still read result/tag1.
#[test]
fn should_keep_group_view_versions_optional_and_preserve_the_legacy_result_contract() {
    use prost_types::{field_descriptor_proto::Type, FileDescriptorSet};
    // given
    let old = LegacyGroupView {
        result: Some(MessagesChatFull::default()),
    }
    .encode_to_vec();
    let legacy = MessagesGetFullChatResponse::decode(old.as_slice()).unwrap();
    assert_eq!((legacy.revision, legacy.member_revision), (None, None));
    let response = MessagesGetFullChatResponse {
        revision: Some(0),
        member_revision: Some(0),
        ..legacy
    };
    // when
    let wire = response.encode_to_vec();
    let restored = MessagesGetFullChatResponse::decode(wire.as_slice()).unwrap();
    // then
    assert_eq!(
        (restored.revision, restored.member_revision),
        (Some(0), Some(0))
    );
    assert_eq!(
        LegacyGroupView::decode(wire.as_slice())
            .unwrap()
            .encode_to_vec(),
        old
    );
    let schema = FileDescriptorSet::decode(
        include_bytes!(concat!(env!("OUT_DIR"), "/im-protocol-descriptor.bin")).as_slice(),
    )
    .unwrap();
    let owner = schema
        .file
        .iter()
        .flat_map(|file| &file.message_type)
        .find(|message| message.name() == "MessagesGetFullChatResponse")
        .unwrap();
    for (name, tag, kind, optional) in [
        ("result", 1, Type::Message, false),
        ("revision", 100, Type::Int64, true),
        ("member_revision", 101, Type::Int64, true),
    ] {
        let field = owner
            .field
            .iter()
            .find(|field| field.name() == name)
            .unwrap();
        assert_eq!(
            (field.number(), field.r#type(), field.proto3_optional()),
            (tag, kind, optional),
            "{name}"
        );
    }
}

/// Current metadata and roster versions must survive a round trip independently above JS-safe integers.
#[test]
fn should_preserve_exact_current_group_and_member_versions_on_additive_response_fields() {
    // given
    let wire = GroupViewVersions {
        revision: Some(9007199254740993),
        member_revision: Some(9007199254740995),
    }
    .encode_to_vec();
    // when
    let response = MessagesGetFullChatResponse::decode(wire.as_slice()).unwrap();
    // then
    assert_eq!(
        response.encode_to_vec(),
        wire,
        "current group versions cannot be discarded or narrowed"
    );
    let restored = GroupViewVersions::decode(response.encode_to_vec().as_slice()).unwrap();
    assert_eq!(restored.revision, Some(9007199254740993));
    assert_eq!(restored.member_revision, Some(9007199254740995));
}
