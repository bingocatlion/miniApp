//! Existing member methods retain their legacy wire shapes alongside stable operations.

use prost::Message;

/// Pins member operation tags and explicit presence without requiring generated new fields.
#[test]
fn should_keep_stable_group_member_fields_additive_and_explicit() {
    use prost_types::{field_descriptor_proto::Type, FileDescriptorSet};

    // given
    let descriptor = FileDescriptorSet::decode(
        include_bytes!(concat!(env!("OUT_DIR"), "/im-protocol-descriptor.bin")).as_slice(),
    )
    .unwrap();

    // when / then
    for (name, fields) in [
        (
            "MessagesAddChatUserRequest",
            &[
                ("chat_id", 1, Type::Int64, false),
                ("user_id", 2, Type::Message, false),
                ("fwd_limit", 3, Type::Int32, false),
                ("operation_id", 100, Type::String, true),
            ][..],
        ),
        (
            "MessagesDeleteChatUserRequest",
            &[
                ("revoke_history", 1, Type::Bool, true),
                ("chat_id", 2, Type::Int64, false),
                ("user_id", 3, Type::Message, false),
                ("operation_id", 100, Type::String, true),
            ][..],
        ),
        (
            "MessagesDeleteChatUserResponse",
            &[
                ("result", 1, Type::Message, false),
                ("conversation", 100, Type::Message, false),
                ("replayed", 101, Type::Bool, true),
                ("changed", 102, Type::Bool, true),
                ("member_revision", 103, Type::Int64, true),
            ][..],
        ),
        (
            "MessagesAddChatUserResponse",
            &[
                ("result", 1, Type::Message, false),
                ("conversation", 100, Type::Message, false),
                ("replayed", 101, Type::Bool, true),
                ("changed", 102, Type::Bool, true),
                ("member_revision", 103, Type::Int64, true),
            ][..],
        ),
    ] {
        let message = descriptor
            .file
            .iter()
            .flat_map(|file| &file.message_type)
            .find(|message| message.name() == name)
            .unwrap();
        for &(field_name, tag, wire_type, optional) in fields {
            let field = message
                .field
                .iter()
                .find(|field| field.name() == field_name)
                .unwrap_or_else(|| {
                    panic!("missing stable member operation field {name}.{field_name}")
                });
            assert_eq!(
                (field.number(), field.r#type(), field.proto3_optional()),
                (tag, wire_type, optional),
                "{name}.{field_name}"
            );
            if field_name == "conversation" {
                assert_eq!(field.type_name(), ".im.protocol.ConversationRef");
            }
        }
    }
}
