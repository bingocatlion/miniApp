use mp_im_protocol::protocol::{
    message_content, message_envelope, ApiMethodId, ConversationKind, ConversationRef,
    MessageContent, MessageEnvelope, MessagesSendRequest, TextContent,
};
use prost::Message;

/// Encodes a plaintext DM batch and reads it back with the shared v2 schema.
fn main() -> Result<(), prost::DecodeError> {
    let request = MessagesSendRequest {
        envelopes: vec![MessageEnvelope {
            version: 1,
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: 101,
                user_hi: 102,
                ..Default::default()
            }),
            random_id: 4_294_967_296,
            payload: Some(message_envelope::Payload::Plain(MessageContent {
                kind: Some(message_content::Kind::Text(TextContent {
                    text: "你好".into(),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        }],
        ..Default::default()
    };

    let body = request.encode_to_vec();
    assert_eq!(MessagesSendRequest::decode(body.as_slice())?, request);
    println!(
        "method={} bytes={}",
        ApiMethodId::ApiMessagesSend as i32,
        body.len()
    );
    Ok(())
}
