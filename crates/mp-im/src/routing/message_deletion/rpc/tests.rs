use std::cell::RefCell;

use im_protocol::protocol::{
    messages_affected_messages, ApiMethodId, MessagesDeleteMessagesRequest,
    MessagesDeleteMessagesResponse,
};
use im_protocol::ProtocolError;
use prost::Message;

use super::*;

const SCOPE: DeletionScope = DeletionScope {
    app_id: 401,
    caller_id: 42,
};
const IDS: [i32; 5] = [22, 21, 23, 21, 99];

#[derive(Debug, PartialEq, Eq)]
enum Call {
    Candidates,
    Membership,
    Affected,
    Roster,
    Delete,
    Refresh,
    Update(i64, i64, Vec<i32>),
    Dialog(i64, i64, i64),
    Audit,
}

struct Store {
    calls: RefCell<Vec<Call>>,
    member: bool,
    fail_delete: bool,
}

impl Default for Store {
    /// Starts with a current member and a writable store.
    fn default() -> Self {
        Self {
            calls: RefCell::default(),
            member: true,
            fail_delete: false,
        }
    }
}

impl DeleteMessagesHost for Store {
    /// Returns a committed private row, a committed chat row and an uncommitted private row.
    fn candidates(
        &self,
        scope: DeletionScope,
        ids: &[i32],
    ) -> ProtocolResult<Vec<DeletionCandidate>> {
        assert_eq!((scope, ids), (SCOPE, IDS.as_slice()));
        self.calls.borrow_mut().push(Call::Candidates);
        Ok([
            (
                21,
                MessageDeletionPeer::Private {
                    sender: Some(42),
                    recipient: Some(71),
                },
            ),
            (22, MessageDeletionPeer::Chat(301)),
            (
                23,
                MessageDeletionPeer::Private {
                    sender: Some(42),
                    recipient: Some(73),
                },
            ),
        ]
        .into_iter()
        .map(|(protocol_id, peer)| DeletionCandidate {
            app_id: 401,
            storage_id: Uuid::from_u128(protocol_id as u128),
            protocol_id,
            peer: Some(peer),
        })
        .collect())
    }

    /// The membership decision must use the connected application and actor.
    fn is_chat_member(&self, scope: DeletionScope, chat_id: i64) -> ProtocolResult<bool> {
        assert_eq!((scope, chat_id), (SCOPE, 301));
        self.calls.borrow_mut().push(Call::Membership);
        Ok(self.member)
    }

    /// Records when the already authorized revoke fetches the roster.
    fn chat_members(&self, scope: DeletionScope, chat_id: i64) -> ProtocolResult<Vec<i64>> {
        assert_eq!((scope, chat_id), (SCOPE, 301));
        self.calls.borrow_mut().push(Call::Roster);
        Ok(vec![42, 72])
    }

    /// Captures the pre-delete snapshot request.
    fn affected_dialogs(
        &self,
        scope: DeletionScope,
        ids: &[i32],
    ) -> ProtocolResult<Vec<DialogData>> {
        assert_eq!((scope, ids), (SCOPE, IDS.as_slice()));
        self.calls.borrow_mut().push(Call::Affected);
        Ok(vec![dialog(401, Some(42), "user", 71)])
    }

    /// Checks storage coordinates and returns only the committed subset.
    fn delete_selected(&self, scope: DeletionScope, ids: &[Uuid]) -> ProtocolResult<Vec<Uuid>> {
        assert_eq!(scope, SCOPE);
        assert_eq!(ids, [21, 22, 23].map(Uuid::from_u128));
        self.calls.borrow_mut().push(Call::Delete);
        if self.fail_delete {
            return Err(ProtocolError::InternalError("storage failed".into()));
        }
        Ok([22, 21, 111].map(Uuid::from_u128).into())
    }

    /// Includes unrelated and foreign dialog changes to enforce recipient-side filtering.
    fn refresh_dialogs(
        &self,
        scope: DeletionScope,
        mut dialogs: Vec<DialogData>,
    ) -> ProtocolResult<Vec<DialogData>> {
        assert_eq!(scope, SCOPE);
        assert_eq!(dialogs.len(), 1);
        self.calls.borrow_mut().push(Call::Refresh);
        dialogs.extend([
            dialog(401, Some(71), "user", 42),
            dialog(401, None, "chat", 301),
            dialog(401, Some(73), "user", 42),
            dialog(499, Some(42), "user", 71),
        ]);
        Ok(dialogs)
    }

    /// Records per-account positions and the origin device selection.
    fn record_deletion(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        ids: &[i32],
        count: i32,
    ) -> i32 {
        assert_eq!(app_id, 401);
        assert_eq!(count as usize, ids.len());
        self.calls
            .borrow_mut()
            .push(Call::Update(user_id, device_id, ids.to_vec()));
        100 + count
    }

    /// Records the selected snapshots for each recipient.
    fn record_dialog(&self, app_id: i64, user_id: i64, device_id: i64, dialog: &DialogData) {
        assert_eq!((app_id, dialog.app_id), (401, 401));
        self.calls
            .borrow_mut()
            .push(Call::Dialog(user_id, device_id, dialog.peer_id));
    }

    /// Distinguishes accepted revocation from request rejection and storage failure.
    fn audit_revoke(&self, scope: DeletionScope, ids: &[i32]) {
        assert_eq!((scope, ids), (SCOPE, IDS.as_slice()));
        self.calls.borrow_mut().push(Call::Audit);
    }
}

/// Constructs a compatibility dialog snapshot for one conversation.
fn dialog(app_id: i64, owner_user_id: Option<i64>, peer_type: &str, peer_id: i64) -> DialogData {
    DialogData {
        app_id,
        owner_user_id,
        peer_type: peer_type.into(),
        peer_id,
        top_message: 0,
        read_inbox_max: 0,
        unread_count: 0,
        pts: 0,
        folder_id: 0,
        pinned_order: None,
        notify_settings: None,
        notify_settings_from: None,
        updated_at: 0,
    }
}

/// Exercises authorization and storage ordering before filtering and publishing committed changes.
#[test]
fn should_authorize_before_storage_and_only_publish_committed_deletions() {
    let context = RpcContext::builder()
        .connection_id("compat-delete".into())
        .session_id(1)
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesDeletemessages as i32)
        .device_id(91)
        .user_id(Some(42))
        .app_id(Some(401))
        .timestamp(1000)
        .build();
    let request = MessagesDeleteMessagesRequest {
        id: IDS.into(),
        revoke: Some(true),
    }
    .encode_to_vec();
    let host = Store {
        member: false,
        ..Store::default()
    };
    assert!(matches!(
        delete_messages(&host, &context, &request, 1120),
        Err(ProtocolError::RpcError { code: 403, .. })
    ));
    assert_eq!(*host.calls.borrow(), [Call::Candidates, Call::Membership]);

    let host = Store::default();
    assert!(matches!(delete_messages(&host, &context, &request, 1121),
        Err(ProtocolError::RpcError { code: 400, message }) if message == "MESSAGE_REVOKE_TIME_EXPIRED"));
    assert!(host.calls.borrow().is_empty());

    let host = Store {
        fail_delete: true,
        ..Store::default()
    };
    assert!(matches!(delete_messages(&host, &context, &request, 1120),
        Err(ProtocolError::InternalError(message)) if message == "storage failed"));
    assert_eq!(
        *host.calls.borrow(),
        [
            Call::Candidates,
            Call::Membership,
            Call::Affected,
            Call::Roster,
            Call::Delete
        ]
    );

    let host = Store::default();
    let bytes = delete_messages(&host, &context, &request, 1120).unwrap();
    let result = MessagesDeleteMessagesResponse::decode(bytes.as_slice())
        .unwrap()
        .result
        .unwrap();
    assert!(matches!(result.kind,
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(receipt)) if receipt.pts == 102 && receipt.pts_count == 2));
    assert_eq!(
        *host.calls.borrow(),
        [
            Call::Candidates,
            Call::Membership,
            Call::Affected,
            Call::Roster,
            Call::Delete,
            Call::Refresh,
            Call::Update(42, 91, vec![22, 21]),
            Call::Dialog(42, 91, 71),
            Call::Dialog(42, 91, 301),
            Call::Update(71, 0, vec![21]),
            Call::Dialog(71, 0, 42),
            Call::Update(72, 0, vec![22]),
            Call::Dialog(72, 0, 301),
            Call::Audit,
        ]
    );
}
