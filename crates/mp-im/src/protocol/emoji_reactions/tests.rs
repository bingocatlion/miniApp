use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, MessagesGetCustomEmojiDocumentsRequest, MessagesGetRecentReactionsRequest,
    MessagesGetTopReactionsRequest, MessagesSearchCustomEmojiRequest,
};
use im_protocol::{ProtocolError, RpcContext};
use prost::Message;

use super::*;

/// Exercises validation and compatibility failures through the exported route entries.
#[test]
fn should_preserve_emoji_reaction_and_draft_route_validation() {
    use ApiMethodId::*;
    let expected = [
        (
            ApiMessagesGetcustomemojidocuments,
            "messages.getCustomEmojiDocuments",
            false,
            "media catalog",
        ),
        (
            ApiMessagesGetemojigroups,
            "messages.getEmojiGroups",
            false,
            "media catalog",
        ),
        (
            ApiMessagesGetemojistatusgroups,
            "messages.getEmojiStatusGroups",
            false,
            "media catalog",
        ),
        (
            ApiMessagesGetemojiprofilephotogroups,
            "messages.getEmojiProfilePhotoGroups",
            false,
            "media catalog",
        ),
        (
            ApiMessagesSearchcustomemoji,
            "messages.searchCustomEmoji",
            false,
            "media catalog",
        ),
        (
            ApiMessagesGetpeersettings,
            "messages.getPeerSettings",
            false,
            "user state query",
        ),
        (
            ApiMessagesGettopreactions,
            "messages.getTopReactions",
            false,
            "media catalog",
        ),
        (
            ApiMessagesGetrecentreactions,
            "messages.getRecentReactions",
            false,
            "media catalog",
        ),
        (
            ApiMessagesGetdefaulttagreactions,
            "messages.getDefaultTagReactions",
            false,
            "media catalog",
        ),
        (
            ApiMessagesClearalldrafts,
            "messages.clearAllDrafts",
            true,
            "user state mutation",
        ),
        (
            ApiMessagesClearrecentreactions,
            "messages.clearRecentReactions",
            true,
            "user state mutation",
        ),
    ];
    let entries = emoji_peer_settings_entries()
        .into_iter()
        .chain(reaction_draft_entries());
    for ((meta, handler), (id, name, mutating, reason)) in entries.zip(expected) {
        assert_eq!(meta.method_id, id as i32);
        assert_eq!(handler.method_id(), id as i32);
        assert_eq!(meta.name, name);
        assert_eq!(meta.mutating, mutating);
        assert!(meta.requires_auth);
        assert_eq!(meta.revoke_time_limit, None);
        assert_eq!(handler.timeout(), Duration::from_secs(10));
        let context = RpcContext::builder()
            .connection_id("emoji-reactions".into())
            .session_id(1)
            .request_id(1)
            .method_id(id as i32)
            .device_id(1)
            .app_id(Some(401))
            .user_id(Some(42))
            .build();
        assert!(matches!(
            handler.handle(&context, &[0xff]),
            Err(ProtocolError::DecodingError(_))
        ));
        let payload = match id {
            ApiMessagesGetcustomemojidocuments => MessagesGetCustomEmojiDocumentsRequest {
                document_id: vec![1],
            }
            .encode_to_vec(),
            ApiMessagesSearchcustomemoji => {
                assert!(matches!(
                    handler.handle(&context, &[]),
                    Err(ProtocolError::RpcError { code: 400, .. })
                ));
                MessagesSearchCustomEmojiRequest {
                    emoticon: "🙂".into(),
                    ..Default::default()
                }
                .encode_to_vec()
            }
            ApiMessagesGettopreactions => {
                assert!(matches!(
                    handler.handle(&context, &[]),
                    Err(ProtocolError::RpcError { code: 400, .. })
                ));
                MessagesGetTopReactionsRequest {
                    limit: 1,
                    ..Default::default()
                }
                .encode_to_vec()
            }
            ApiMessagesGetrecentreactions => {
                assert!(matches!(
                    handler.handle(&context, &[]),
                    Err(ProtocolError::RpcError { code: 400, .. })
                ));
                MessagesGetRecentReactionsRequest {
                    limit: 1,
                    ..Default::default()
                }
                .encode_to_vec()
            }
            _ => Vec::new(),
        };
        assert!(matches!(handler.handle(&context, &payload),
            Err(ProtocolError::RpcError { code: 501, message }) if message == format!("{name} {reason} is not implemented")));
    }
}
