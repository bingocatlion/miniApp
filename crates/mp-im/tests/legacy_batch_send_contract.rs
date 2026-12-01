#![cfg(feature = "server")]

use im_protocol::protocol::{
    input_media, input_peer, input_single_media, uk_update, uk_updates, InputMedia,
    InputMediaDiceCtor, InputPeer, InputPeerChannelCtor, InputSingleMedia, InputSingleMediaCtor,
    MessagesSendMultiMediaRequest, MessagesSendMultiMediaResponse, UpdateChannelTooLongCtor,
};
use im_protocol::{ProtocolResult, RpcContext};
use mp_im::routing::send::batch::{
    execute_batch_send, BatchSendHost, BatchSendPlan, BatchSendScope, LegacyBatchMethod,
};
use mp_im::routing::send::{LegacySendPeer, SendOutcome, SendTarget, WrittenUpdate};
use prost::Message;

/// Supplies persisted channel positions for an album retry.
struct RetriedAlbum;

impl BatchSendHost for RetriedAlbum {
    fn default_app_id(&self) -> i64 {
        panic!("the explicit application should be used")
    }

    fn media_recipients(
        &self,
        _scope: BatchSendScope,
        _chat_id: i64,
        _method: LegacyBatchMethod,
    ) -> ProtocolResult<Vec<i64>> {
        panic!("a channel send does not load group recipients")
    }

    fn authorize_forward_chat(&self, _scope: BatchSendScope, _chat_id: i64) -> ProtocolResult<()> {
        panic!("an album does not authorize a forward")
    }

    fn accept(&self, plan: BatchSendPlan) -> ProtocolResult<SendOutcome> {
        assert_eq!(
            (
                plan.scope.app_id,
                plan.scope.sender_id,
                plan.scope.device_id
            ),
            (411, 42, 2)
        );
        assert_eq!(plan.target, SendTarget::Channel { channel_id: 71 });
        assert_eq!(plan.message_type, "media");
        let items: Vec<_> = plan
            .messages
            .iter()
            .map(|item| (item.random_id, item.body.as_str()))
            .collect();
        assert_eq!(items, [(220, "cover"), (219, "[media]")]);
        Ok(SendOutcome::Duplicate {
            message_ids: vec![20, 21],
            date: 200,
        })
    }

    fn publish(&self, _updates: &[WrittenUpdate]) {
        panic!("a retry does not publish")
    }

    fn update_dialogs(
        &self,
        _scope: BatchSendScope,
        _destination: LegacySendPeer,
        _top_id: i64,
        _count: i32,
        _updates: &[WrittenUpdate],
    ) -> ProtocolResult<()> {
        panic!("a retry does not update dialogs")
    }

    fn audit(
        &self,
        _scope: BatchSendScope,
        destination: LegacySendPeer,
        action: &'static str,
        payload: serde_json::Value,
    ) {
        assert_eq!(destination, LegacySendPeer::Channel(71));
        assert_eq!(action, "messages.send_multi_media");
        assert_eq!(payload["media_count"], 2);
    }
}

#[test]
fn should_rebuild_channel_album_receipt_when_the_store_reports_a_retry() {
    // given
    let context = RpcContext::builder()
        .connection_id("legacy-album".into())
        .session_id(1)
        .device_id(2)
        .user_id(Some(42))
        .app_id(Some(411))
        .request_id(1)
        .method_id(1)
        .build();
    let request = MessagesSendMultiMediaRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 71,
                app_id: Some(411),
                access_hash: 0,
            })),
        }),
        multi_media: [(220, "cover"), (219, " ")]
            .into_iter()
            .map(|(random_id, caption)| InputSingleMedia {
                kind: Some(input_single_media::Kind::InputSingleMedia(
                    InputSingleMediaCtor {
                        media: Some(InputMedia {
                            kind: Some(input_media::Kind::InputMediaDice(InputMediaDiceCtor {
                                emoticon: "dice".into(),
                            })),
                        }),
                        random_id,
                        message: caption.into(),
                        entities: Vec::new(),
                    },
                )),
            })
            .collect(),
        ..Default::default()
    };

    // when
    let bytes = execute_batch_send(
        &RetriedAlbum,
        &context,
        LegacyBatchMethod::Album,
        &request.encode_to_vec(),
    )
    .unwrap();

    // then
    let response = MessagesSendMultiMediaResponse::decode(bytes.as_slice()).unwrap();
    let Some(uk_updates::Kind::Updates(updates)) = response.result.unwrap().kind else {
        panic!("expected updates receipt");
    };
    assert_eq!(updates.seq, 0);
    assert_eq!(updates.updates.len(), 1);
    assert_eq!(
        updates.updates[0].kind,
        Some(uk_update::Kind::UpdateChannelTooLong(
            UpdateChannelTooLongCtor {
                channel_id: 71,
                pts: Some(21)
            }
        ))
    );
}
