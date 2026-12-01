#![cfg(feature = "server")]

use im_protocol::protocol::{
    input_peer, peer, send_message_action, uk_update, ApiMethodId, InputPeer, InputPeerChannelCtor,
    MessagesSetTypingRequest, MessagesSetTypingResponse, SendMessageAction,
    SendMessageTypingActionCtor,
};
use im_protocol::RpcContext;
use mp_im::protocol::typing::legacy::{handle_set_typing, TypingRecipientPage, TypingRoom};
use prost::Message;

/// A full page without eligible targets does not prevent reaching later recipients.
#[test]
fn should_page_and_deduplicate_channel_typing_recipients_in_the_active_app() {
    let context = RpcContext::builder()
        .connection_id("channel-typing-contract".into())
        .session_id(1)
        .app_id(Some(7))
        .user_id(Some(42))
        .device_id(9)
        .request_id(11)
        .method_id(ApiMethodId::ApiMessagesSettyping as i32)
        .build();
    let request = MessagesSetTypingRequest {
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 15,
                access_hash: 0,
                app_id: None,
            })),
        }),
        top_msg_id: Some(6),
        action: Some(SendMessageAction {
            kind: Some(send_message_action::Kind::SendMessageTypingAction(
                SendMessageTypingActionCtor {},
            )),
        }),
    };
    let mut pages = Vec::new();
    let mut deliveries = Vec::new();
    let response = handle_set_typing(
        &context,
        &request.encode_to_vec(),
        || panic!("the active application should take precedence"),
        |room, page, limit| {
            assert_eq!((room, limit), (TypingRoom::Channel(15), 200));
            pages.push(page);
            let (user_ids, scanned) = match page {
                1 => (Vec::new(), 200),
                2 => (vec![42, 99, 99], 3),
                _ => panic!("membership was already exhausted"),
            };
            Ok(TypingRecipientPage {
                user_ids,
                scanned,
                total: 203,
            })
        },
        |app, user, device, update| {
            let Some(uk_update::Kind::UpdateChannelUserTyping(update)) = update.kind else {
                panic!("expected a channel typing signal");
            };
            let Some(peer::Kind::PeerUser(sender)) = update.from_id.and_then(|peer| peer.kind)
            else {
                panic!("expected the authenticated sender");
            };
            assert_eq!((sender.user_id, sender.app_id), (42, Some(7)));
            assert_eq!((update.channel_id, update.top_msg_id), (15, Some(6)));
            assert_eq!(update.action, request.action);
            deliveries.push((app, user, device));
        },
    )
    .unwrap();

    assert!(
        MessagesSetTypingResponse::decode(response.as_slice())
            .unwrap()
            .result
    );
    assert_eq!(pages, [1, 2]);
    assert_eq!(deliveries, [(7, 99, 9)]);
}
