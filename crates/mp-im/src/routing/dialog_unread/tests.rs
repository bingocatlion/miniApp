use std::cell::RefCell;

use im_protocol::protocol::{
    input_peer, ApiMethodId, InputDialogPeerCtor, InputPeerChatCtor, InputPeerUserCtor,
    MessagesGetDialogUnreadMarksRequest, MessagesMarkDialogUnreadRequest,
};

use super::*;

const SCOPE: DialogUnreadScope = DialogUnreadScope {
    app_id: 401,
    user_id: 42,
};

#[derive(Default)]
struct Marks {
    calls: RefCell<Vec<&'static str>>,
    fail_write: bool,
}

impl DialogUnreadMarkHost for Marks {
    /// A positive application on the connection takes precedence.
    fn default_app_id(&self) -> i64 {
        panic!("should use the connected application")
    }

    /// The parent and selected peer must use the same application as storage.
    fn authorize_peer(&self, scope: DialogUnreadScope, peer: &Peer) -> ProtocolResult<()> {
        assert_eq!(scope, SCOPE);
        match &peer.kind {
            Some(peer::Kind::PeerUser(user)) => {
                assert_eq!(user.app_id, Some(scope.app_id));
                self.calls.borrow_mut().push("user");
            }
            Some(peer::Kind::PeerChat(chat)) => {
                assert_eq!(chat.app_id, Some(scope.app_id));
                self.calls.borrow_mut().push("chat");
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "participant required".into(),
                });
            }
            _ => panic!("unexpected unread peer"),
        }
        Ok(())
    }

    /// Includes duplicate, stale, malformed and folder keys in storage order.
    fn list_marks(&self, scope: DialogUnreadScope) -> ProtocolResult<Vec<String>> {
        assert_eq!(scope, SCOPE);
        self.calls.borrow_mut().push("list");
        Ok([
            dialog_unread_mark_rule_variant(DialogUnreadMarkKey::Folder(3)),
            dialog_unread_mark_rule_variant(DialogUnreadMarkKey::Chat(71)),
            dialog_unread_mark_rule_variant(DialogUnreadMarkKey::User(43)),
            dialog_unread_mark_rule_variant(DialogUnreadMarkKey::User(43)),
            "invalid".into(),
        ]
        .into())
    }

    /// Captures the exact key and state written by the shared handler.
    fn set_mark(
        &self,
        scope: DialogUnreadScope,
        variant: &str,
        unread: bool,
    ) -> ProtocolResult<()> {
        assert_eq!(scope, SCOPE);
        assert_eq!(
            variant,
            dialog_unread_mark_rule_variant(DialogUnreadMarkKey::User(43))
        );
        assert!(unread);
        self.calls.borrow_mut().push("set");
        if self.fail_write {
            return Err(ProtocolError::InternalError("write failed".into()));
        }
        Ok(())
    }
}

/// Builds a context whose authenticated scope differs from the legacy default.
fn context(method: ApiMethodId) -> RpcContext {
    RpcContext::builder()
        .connection_id("unread-test".into())
        .session_id(1)
        .request_id(2)
        .method_id(method as i32)
        .device_id(3)
        .user_id(Some(SCOPE.user_id))
        .app_id(Some(SCOPE.app_id))
        .build()
}

/// Exercises lookup and write through the same authenticated scope and peer policy.
#[test]
fn should_apply_and_list_only_authorized_unread_marks_in_the_connected_app() {
    let host = Marks::default();
    let user = InputPeer {
        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
            user_id: 43,
            ..Default::default()
        })),
    };
    let request = MessagesMarkDialogUnreadRequest {
        peer: Some(InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                InputDialogPeerCtor {
                    peer: Some(user.clone()),
                },
            )),
        }),
        parent_peer: Some(user.clone()),
        ..Default::default()
    };
    let ctx = context(ApiMethodId::ApiMessagesMarkdialogunread);
    let encoded = request.encode_to_vec();
    let response = mark_dialog_unread(&host, &ctx, &encoded, |scope, update| {
        assert_eq!(scope, SCOPE);
        assert_eq!(
            update,
            unread_mark_update(DialogUnreadMarkKey::User(43), true, Some(401))
        );
        host.calls.borrow_mut().push("publish");
    })
    .unwrap();
    assert!(
        MessagesMarkDialogUnreadResponse::decode(response.as_slice())
            .unwrap()
            .result
    );
    assert_eq!(*host.calls.borrow(), ["user", "user", "set", "publish"]);

    let failed = Marks {
        fail_write: true,
        ..Marks::default()
    };
    let error = mark_dialog_unread(&failed, &ctx, &encoded, |_, _| {
        panic!("failed storage should not publish")
    })
    .unwrap_err();
    assert!(matches!(error, ProtocolError::InternalError(message) if message == "write failed"));
    assert_eq!(*failed.calls.borrow(), ["user", "user", "set"]);

    let read = context(ApiMethodId::ApiMessagesGetdialogunreadmarks);
    host.calls.borrow_mut().clear();
    let response = get_dialog_unread_marks(&host, &read, &[]).unwrap();
    assert_eq!(
        MessagesGetDialogUnreadMarksResponse::decode(response.as_slice())
            .unwrap()
            .result,
        [
            dialog_unread_mark_key_to_dialog_peer(DialogUnreadMarkKey::User(43), Some(401)),
            dialog_unread_mark_key_to_dialog_peer(DialogUnreadMarkKey::Folder(3), Some(401)),
        ]
    );
    assert_eq!(*host.calls.borrow(), ["list", "user", "chat"]);

    host.calls.borrow_mut().clear();
    let query = MessagesGetDialogUnreadMarksRequest {
        parent_peer: Some(user),
    };
    let response = get_dialog_unread_marks(&host, &read, &query.encode_to_vec()).unwrap();
    assert_eq!(
        MessagesGetDialogUnreadMarksResponse::decode(response.as_slice())
            .unwrap()
            .result,
        [dialog_unread_mark_key_to_dialog_peer(
            DialogUnreadMarkKey::User(43),
            Some(401)
        )]
    );
    assert_eq!(*host.calls.borrow(), ["user", "list", "user"]);

    host.calls.borrow_mut().clear();
    let forbidden = MessagesGetDialogUnreadMarksRequest {
        parent_peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: 71,
                app_id: Some(401),
            })),
        }),
    };
    let error = get_dialog_unread_marks(&host, &read, &forbidden.encode_to_vec()).unwrap_err();
    assert!(matches!(error, ProtocolError::RpcError { code: 403, .. }));
    assert_eq!(*host.calls.borrow(), ["chat"]);
}
