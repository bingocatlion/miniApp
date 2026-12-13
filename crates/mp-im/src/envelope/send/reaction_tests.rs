//! Contracts for authenticated canonical plain reactions.

use super::*;
use im_protocol::protocol::{MessageContent, MessageRelation, ReactionContent};

/// Any viewer entitled to the original can react using its full committed key.
#[test]
fn should_prepare_a_reaction_to_another_authors_full_width_message_key() {
    let viewer = 9_007_199_254_740_993;
    let scope = AuthSessionScope {
        tenant_id: uuid::Uuid::from_u128(1),
        app_id: 91,
        user_id: viewer,
        device_id: 5,
        protocol_session_id: 7,
        auth_session_id: uuid::Uuid::from_u128(2),
    };
    let target = MessageKey {
        conv_seq: viewer + 5,
        author_user_id: viewer + 1,
        random_id: -viewer,
    };
    let request = MessagesSendRequest {
        envelopes: vec![MessageEnvelope {
            version: 1,
            random_id: 27,
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: viewer,
                user_hi: viewer + 1,
                ..Default::default()
            }),
            relation: Some(MessageRelation {
                kind: RelationKind::Reaction as i32,
                target: Some(target.clone()),
            }),
            payload: Some(message_envelope::Payload::Plain(MessageContent {
                kind: Some(message_content::Kind::Reaction(ReactionContent {
                    emoji: "👍".into(),
                    remove: false,
                })),
                ..Default::default()
            })),
            ..Default::default()
        }],
        ..Default::default()
    };

    let batch = PlainBatch::prepare(&scope, request).expect("viewer reaction must reach storage");

    let envelope = &batch.messages[0].envelope;
    assert_eq!(envelope.sender_user_id, viewer);
    assert_eq!(
        envelope.relation.as_ref().unwrap().target.as_ref(),
        Some(&target)
    );
    assert_ne!(envelope.random_id, target.random_id);
}
