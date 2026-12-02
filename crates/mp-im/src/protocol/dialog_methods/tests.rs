use std::{cell::Cell, time::Duration};

use im_protocol::protocol::{
    input_dialog_peer, input_peer, peer, ApiMethodId, InputDialogPeer, InputDialogPeerCtor,
    InputDialogPeerFolderCtor, InputPeer, InputPeerChatCtor, MessagesReadDiscussionRequest,
    MessagesToggleSavedDialogPinRequest,
};
use im_protocol::{ProtocolError, RpcContext};
use prost::Message;
use uuid::Uuid;

use super::{filter_entries, saved_pin_entries};
use crate::protocol::read_state::handle_read_discussion;

/// Exercises the shared registration metadata and rejection order of compatible dialog routes.
#[test]
fn should_preserve_compatibility_dialog_metadata_validation_and_rejections() {
    use ApiMethodId::*;
    let expected = [
        (ApiMessagesGetdialogfilters, "getDialogFilters", false),
        (
            ApiMessagesGetsuggesteddialogfilters,
            "getSuggestedDialogFilters",
            false,
        ),
        (ApiMessagesUpdatedialogfilter, "updateDialogFilter", true),
        (
            ApiMessagesUpdatedialogfiltersorder,
            "updateDialogFiltersOrder",
            true,
        ),
        (
            ApiMessagesToggledialogfiltertags,
            "toggleDialogFilterTags",
            true,
        ),
        (
            ApiMessagesGetpinnedsaveddialogs,
            "getPinnedSavedDialogs",
            false,
        ),
        (
            ApiMessagesTogglesaveddialogpin,
            "toggleSavedDialogPin",
            true,
        ),
        (
            ApiMessagesReorderpinnedsaveddialogs,
            "reorderPinnedSavedDialogs",
            true,
        ),
    ];
    let tenant = Uuid::from_u128(17);
    let context = |id: ApiMethodId, user_id| {
        RpcContext::builder()
            .connection_id("shared-dialogs".into())
            .session_id(1)
            .request_id(1)
            .device_id(2)
            .method_id(id as i32)
            .app_id(Some(401))
            .tenant_id(Some(tenant.to_string()))
            .user_id(user_id)
            .build()
    };
    let chat = InputPeer {
        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id: 611,
            app_id: None,
        })),
    };
    let dialog_peer = InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(chat.clone()),
            },
        )),
    };
    let folder = InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeerFolder(
            InputDialogPeerFolderCtor { folder_id: 1 },
        )),
    };

    let entries = filter_entries().into_iter().chain(saved_pin_entries());
    for ((meta, handler), (id, name, mutating)) in entries.zip(expected) {
        assert_eq!(meta.method_id, id as i32);
        assert_eq!(handler.method_id(), id as i32);
        assert_eq!(meta.name, format!("messages.{name}"));
        assert_eq!(meta.mutating, mutating);
        assert!(meta.requires_auth);
        assert_eq!(meta.revoke_time_limit, None);
        assert_eq!(handler.timeout(), Duration::from_secs(10));
        assert!(matches!(
            handler.handle(&context(id, None), &[0x80]),
            Err(ProtocolError::DecodingError(_))
        ));
        assert!(matches!(
            handler.handle(&context(id, None), &[]),
            Err(ProtocolError::AuthenticationFailed(message)) if message == "missing user_id"
        ));
        let caller = context(id, Some(42));
        let payload = if id == ApiMessagesTogglesaveddialogpin {
            let invalid_toggle = MessagesToggleSavedDialogPinRequest {
                peer: Some(folder.clone()),
                pinned: Some(true),
            };
            assert!(matches!(
                handler.handle(&caller, &invalid_toggle.encode_to_vec()),
                Err(ProtocolError::RpcError { code: 400, message })
                    if message == "folder peer is not supported for saved dialog pin"
            ));
            MessagesToggleSavedDialogPinRequest {
                peer: Some(dialog_peer.clone()),
                pinned: Some(true),
            }
            .encode_to_vec()
        } else {
            Vec::new()
        };
        let operation = if mutating { "mutation" } else { "query" };
        assert!(matches!(
            handler.handle(&caller, &payload),
            Err(ProtocolError::RpcError { code: 501, message })
                if message == format!("messages.{name} user state {operation} is not implemented")
        ));
    }

    let caller = context(ApiMessagesReaddiscussion, Some(42));
    assert!(matches!(
        handle_read_discussion(
            &caller,
            &[0x80],
            |_| Err(ProtocolError::AuthenticationFailed("unmapped app".into())),
            |_, _| panic!("must validate the tenant before resolving the peer"),
        ),
        Err(ProtocolError::AuthenticationFailed(message)) if message == "unmapped app"
    ));
    let scope_checked = Cell::new(false);
    let request = MessagesReadDiscussionRequest {
        peer: Some(chat),
        msg_id: 88,
        read_max_id: 89,
    };
    assert!(matches!(
        handle_read_discussion(
            &caller,
            &request.encode_to_vec(),
            |scope| {
                assert_eq!((scope.tenant_id, scope.app_id, scope.caller_id), (tenant, 401, 42));
                scope_checked.set(true);
                Ok(())
            },
            |scope, resolved| {
                assert!(scope_checked.get());
                assert_eq!(scope.app_id, 401);
                assert!(matches!(
                    resolved.kind.as_ref(),
                    Some(peer::Kind::PeerChat(chat))
                        if chat.chat_id == 611 && chat.app_id == Some(401)
                ));
                Ok(())
            },
        ),
        Err(ProtocolError::RpcError { code: 501, message })
            if message == "messages.readDiscussion user state mutation is not implemented"
    ));
}
