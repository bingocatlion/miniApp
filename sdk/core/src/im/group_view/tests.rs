//! Pure protocol/transport boundary tests; no filesystem, clock or network access.

use super::*;
use crate::{
    errors::{Result as RpcResult, SdkError as RpcError},
    wire2_config::EnvelopeSyncScope,
};
use async_trait::async_trait;
use im_protocol::{
    protocol::{
        chat, chat_admin_rights, chat_full, chat_participant, chat_participants,
        messages_chat_full, ApiMethodId, Chat, ChatAdminRights, ChatAdminRightsCtor, ChatCtor,
        ChatFull, ChatFullCtor, ChatParticipant, ChatParticipantAdminCtor,
        ChatParticipantCreatorCtor, ChatParticipantCtor, ChatParticipants, ChatParticipantsCtor,
        ConversationKind, MessagesChatFull, MessagesChatFullCtor, MessagesGetFullChatRequest,
        MessagesGetFullChatResponse,
    },
    wire2::control::MESSAGE_ENVELOPE_V2,
};
use prost::Message;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

const CREATOR: i64 = 9007199254740993;
const ADMIN: i64 = 9007199254740994;
const MEMBER: i64 = 9007199254740995;
const GROUP: i64 = 9007199254741993;
const REVISION: i64 = 9007199254742993;
const MEMBER_REVISION: i64 = 9007199254743993;

/// One awaited response and request capture at the service boundary.
struct Transport {
    scope: Option<EnvelopeSyncScope>,
    v2: bool,
    reply: Vec<u8>,
    error: Option<RpcError>,
    replied: AtomicBool,
    change_on_reply: bool,
    after_scope: Option<EnvelopeSyncScope>,
    after_v2: Option<bool>,
    calls: Mutex<Vec<(i32, Vec<u8>)>>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for Transport {
    /// Models the negotiated capability, not a client-side feature flag.
    fn has_negotiated_capability(&self, capability: &str) -> bool {
        let v2 = if self.replied.load(Ordering::SeqCst) {
            self.after_v2.unwrap_or(self.v2)
        } else {
            self.v2
        };
        v2 && capability == MESSAGE_ENVELOPE_V2
    }
    /// Supplies the current synthetic verified identity.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        if self.change_on_reply && self.replied.load(Ordering::SeqCst) {
            self.after_scope.clone()
        } else {
            self.scope.clone()
        }
    }
    /// Correlation identifiers must never be used as the current view response.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> RpcResult<i64> {
        panic!("awaited response required")
    }
    /// Captures the real request shape and returns only the boundary fixture.
    async fn call_with_response(&self, method: i32, payload: Vec<u8>) -> RpcResult<Vec<u8>> {
        self.calls.lock().unwrap().push((method, payload));
        self.replied.store(true, Ordering::SeqCst);
        match &self.error {
            Some(error) => Err(error.clone()),
            None => Ok(self.reply.clone()),
        }
    }
}

/// Builds a complete v2 response with incompatible legacy counter values on purpose.
fn response(caller: i64) -> MessagesGetFullChatResponse {
    let admin_rights = (caller == ADMIN).then(|| ChatAdminRights {
        kind: Some(chat_admin_rights::Kind::ChatAdminRights(
            ChatAdminRightsCtor {
                invite_users: Some(true),
                change_info: Some(true),
                ..Default::default()
            },
        )),
    });
    MessagesGetFullChatResponse {
        revision: Some(REVISION),
        member_revision: Some(MEMBER_REVISION),
        result: Some(MessagesChatFull {
            kind: Some(messages_chat_full::Kind::MessagesChatFull(
                MessagesChatFullCtor {
                    chats: vec![Chat {
                        kind: Some(chat::Kind::Chat(ChatCtor {
                            id: GROUP,
                            app_id: Some(901),
                            title: "当前项目组".into(),
                            date: 1700000000,
                            participants_count: 3,
                            creator: Some(caller == CREATOR),
                            admin_rights,
                            version: 7,
                            ..Default::default()
                        })),
                    }],
                    full_chat: Some(ChatFull {
                        kind: Some(chat_full::Kind::ChatFull(ChatFullCtor {
                            id: GROUP,
                            about: "来自当前查询的资料".into(),
                            participants: Some(ChatParticipants {
                                kind: Some(chat_participants::Kind::ChatParticipants(
                                    ChatParticipantsCtor {
                                        chat_id: GROUP,
                                        version: 11,
                                        participants: vec![
                                            ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipant(
                                                        ChatParticipantCtor {
                                                            user_id: MEMBER,
                                                            inviter_id: 9007199254740888,
                                                            date: 1700000102,
                                                        },
                                                    ),
                                                ),
                                            },
                                            ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipantCreator(
                                                        ChatParticipantCreatorCtor {
                                                            user_id: CREATOR,
                                                        },
                                                    ),
                                                ),
                                            },
                                            ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipantAdmin(
                                                        ChatParticipantAdminCtor {
                                                            user_id: ADMIN,
                                                            inviter_id: CREATOR,
                                                            date: 1700000101,
                                                        },
                                                    ),
                                                ),
                                            },
                                        ],
                                    },
                                )),
                            }),
                            ..Default::default()
                        })),
                    }),
                    ..Default::default()
                },
            )),
        }),
    }
}

/// Constructs one synthetic service response for the selected caller.
fn transport(caller: i64) -> Transport {
    Transport {
        scope: Some(EnvelopeSyncScope {
            app_id: 901,
            account_ref: format!("acct_{caller}"),
            device_ref: "device_current_group_fixture".into(),
        }),
        v2: true,
        reply: response(caller).encode_to_vec(),
        error: None,
        replied: AtomicBool::new(false),
        change_on_reply: false,
        after_scope: None,
        after_v2: None,
        calls: Mutex::new(vec![]),
    }
}

/// Accesses the known fixture envelope for explicit response mutations.
fn body(response: &mut MessagesGetFullChatResponse) -> &mut MessagesChatFullCtor {
    let Some(messages_chat_full::Kind::MessagesChatFull(body)) = response
        .result
        .as_mut()
        .and_then(|value| value.kind.as_mut())
    else {
        panic!("fixture body missing")
    };
    body
}

/// Accesses the primary synthetic group summary, never production selection logic.
fn summary(response: &mut MessagesGetFullChatResponse) -> &mut ChatCtor {
    let Some(chat::Kind::Chat(summary)) = body(response).chats[0].kind.as_mut() else {
        panic!("fixture summary missing")
    };
    summary
}

/// Accesses the synthetic full group for explicit malformed-response cases.
fn full(response: &mut MessagesGetFullChatResponse) -> &mut ChatFullCtor {
    let Some(chat_full::Kind::ChatFull(full)) = body(response)
        .full_chat
        .as_mut()
        .and_then(|value| value.kind.as_mut())
    else {
        panic!("fixture full group missing")
    };
    full
}

/// Accesses the synthetic roster for explicit identity and role mutations.
fn roster(response: &mut MessagesGetFullChatResponse) -> &mut ChatParticipantsCtor {
    let Some(chat_participants::Kind::ChatParticipants(roster)) = full(response)
        .participants
        .as_mut()
        .and_then(|value| value.kind.as_mut())
    else {
        panic!("fixture roster missing")
    };
    roster
}

/// Full i64 counters and current roles must survive independently of legacy int32 values.
#[tokio::test]
async fn should_fetch_current_group_with_exact_independent_versions_and_current_roles() {
    // given
    let transport = transport(ADMIN);
    // when
    let view = fetch_current_group(&transport, GROUP).await.unwrap();
    // then
    assert_eq!(view.app_id, 901);
    assert_eq!(view.caller_id, ADMIN);
    assert_eq!(
        view.conversation,
        ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: GROUP,
            user_lo: 0,
            user_hi: 0
        }
    );
    assert_eq!(view.title, "当前项目组");
    assert_eq!(view.about, "来自当前查询的资料");
    assert_eq!(view.revision, REVISION);
    assert_eq!(view.member_revision, MEMBER_REVISION);
    assert_eq!(view.created_at_seconds, 1700000000);
    assert_eq!(view.self_role, GroupMemberRole::Admin);
    assert_eq!(view.admin_rights.unwrap().invite_users, Some(true));
    assert_eq!(view.default_banned_rights, None);
    assert_eq!(
        view.members,
        vec![
            GroupMember {
                user_id: CREATOR,
                role: GroupMemberRole::Creator,
                inviter_id: None,
                joined_at_seconds: None
            },
            GroupMember {
                user_id: ADMIN,
                role: GroupMemberRole::Admin,
                inviter_id: Some(CREATOR),
                joined_at_seconds: Some(1700000101)
            },
            GroupMember {
                user_id: MEMBER,
                role: GroupMemberRole::Member,
                inviter_id: Some(9007199254740888),
                joined_at_seconds: Some(1700000102)
            },
        ]
    );
    let calls = transport.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesGetfullchat as i32);
    assert_eq!(
        MessagesGetFullChatRequest::decode(calls[0].1.as_slice())
            .unwrap()
            .chat_id,
        GROUP
    );
}

/// Invalid scope and unnegotiated capabilities must be rejected before any group request leaves.
#[tokio::test]
async fn should_refuse_unverified_group_scope_before_any_network_request() {
    // given
    let mut cases = vec![];
    let mut value = transport(ADMIN);
    value.v2 = false;
    cases.push(("v2 missing", value));
    let mut value = transport(ADMIN);
    value.scope = None;
    cases.push(("scope missing", value));
    let mut value = transport(ADMIN);
    value.scope.as_mut().unwrap().app_id = 0;
    cases.push(("app invalid", value));
    let mut value = transport(ADMIN);
    value.scope.as_mut().unwrap().account_ref = "acct_0".into();
    cases.push(("account invalid", value));
    let mut value = transport(ADMIN);
    value.scope.as_mut().unwrap().device_ref.clear();
    cases.push(("device missing", value));
    // when / then
    for (case, transport) in cases {
        assert!(
            matches!(
                fetch_current_group(&transport, GROUP).await,
                Err(SdkError {
                    diagnostic: crate::SdkErrorKind::AuthenticationError(_),
                    ..
                })
            ),
            "case {case}"
        );
        assert!(
            transport.calls.lock().unwrap().is_empty(),
            "case {case} sent a request"
        );
    }
}

/// Invalid group identities must not reach a perfectly valid authenticated connection.
#[tokio::test]
async fn should_reject_nonpositive_group_ids_before_any_network_request() {
    // given / when / then
    for group_id in [0, -1, i64::MIN] {
        let transport = transport(ADMIN);
        assert!(
            matches!(
                fetch_current_group(&transport, group_id).await,
                Err(SdkError {
                    diagnostic: crate::SdkErrorKind::InvalidInput(_),
                    ..
                })
            ),
            "case {group_id}"
        );
        assert!(
            transport.calls.lock().unwrap().is_empty(),
            "case {group_id} sent a request"
        );
    }
}

/// Related summary objects cannot replace the requested application's group metadata.
#[tokio::test]
async fn should_select_the_requested_group_without_using_related_or_foreign_summary_fields() {
    // given / when / then
    for (other_group, other_app) in [(GROUP + 1, 901), (GROUP, 902)] {
        let mut response = response(ADMIN);
        let content = body(&mut response);
        let mut unrelated = content.chats[0].clone();
        let Some(chat::Kind::Chat(summary)) = unrelated.kind.as_mut() else {
            panic!("fixture summary missing")
        };
        summary.id = other_group;
        summary.app_id = Some(other_app);
        summary.title = "无关群资料不应混入".into();
        content.chats.insert(0, unrelated);
        let mut transport = transport(ADMIN);
        transport.reply = response.encode_to_vec();
        let view = fetch_current_group(&transport, GROUP).await.unwrap();
        assert_eq!(view.title, "当前项目组");
        assert_eq!(view.app_id, 901);
        assert_eq!(view.conversation.id, GROUP);
    }
}

/// Missing versions cannot be inferred from legacy fields; zero and full i64 values stay distinct.
#[tokio::test]
async fn should_keep_explicit_zero_versions_and_reject_missing_or_negative_versions() {
    // given / when / then
    for (revision, member_revision) in [(0, 0), (i64::MAX, i64::MAX)] {
        let mut response = response(ADMIN);
        response.revision = Some(revision);
        response.member_revision = Some(member_revision);
        let mut transport = transport(ADMIN);
        transport.reply = response.encode_to_vec();
        let view = fetch_current_group(&transport, GROUP).await.unwrap();
        assert_eq!(
            (view.revision, view.member_revision),
            (revision, member_revision)
        );
    }
    for (case, revision, member_revision) in [
        ("metadata absent", None, Some(MEMBER_REVISION)),
        ("roster absent", Some(REVISION), None),
        ("legacy response", None, None),
        ("metadata negative", Some(-1), Some(MEMBER_REVISION)),
        ("roster negative", Some(REVISION), Some(-1)),
        ("metadata minimum", Some(i64::MIN), Some(MEMBER_REVISION)),
    ] {
        let mut response = response(ADMIN);
        response.revision = revision;
        response.member_revision = member_revision;
        let mut transport = transport(ADMIN);
        transport.reply = response.encode_to_vec();
        assert!(
            matches!(fetch_current_group(&transport,GROUP).await,Err(SdkError { diagnostic: crate::SdkErrorKind::SerializationError(message), .. }) if message=="invalid current group view"),
            "case {case}"
        );
    }
}

/// A current snapshot cannot combine conflicting references, metadata, identities or roles.
#[tokio::test]
async fn should_reject_inconsistent_or_unavailable_current_group_snapshots() {
    // given
    type Change = fn(&mut MessagesGetFullChatResponse);
    let cases: Vec<(&str, i64, Change)> = vec![
        ("full group mismatch", ADMIN, |value| {
            full(value).id = GROUP + 1
        }),
        ("roster group mismatch", ADMIN, |value| {
            roster(value).chat_id = GROUP + 1
        }),
        ("summary group mismatch", ADMIN, |value| {
            summary(value).id = GROUP + 1
        }),
        ("summary app mismatch", ADMIN, |value| {
            summary(value).app_id = Some(902)
        }),
        ("summary app absent", ADMIN, |value| {
            summary(value).app_id = None
        }),
        ("ambiguous summary", ADMIN, |value| {
            let mut duplicate = body(value).chats[0].clone();
            let Some(chat::Kind::Chat(row)) = duplicate.kind.as_mut() else {
                panic!("fixture summary missing")
            };
            row.title = "冲突的另一份资料".into();
            body(value).chats.push(duplicate);
        }),
        ("count mismatch", ADMIN, |value| {
            summary(value).participants_count = 2
        }),
        ("negative count", ADMIN, |value| {
            summary(value).participants_count = -1
        }),
        ("empty roster", ADMIN, |value| {
            roster(value).participants.clear();
            summary(value).participants_count = 0;
        }),
        ("roster too large", ADMIN, |value| {
            for user_id in 1..=198 {
                roster(value).participants.push(ChatParticipant {
                    kind: Some(chat_participant::Kind::ChatParticipant(
                        ChatParticipantCtor {
                            user_id,
                            inviter_id: CREATOR,
                            date: 1,
                        },
                    )),
                });
            }
            summary(value).participants_count = 201;
        }),
        ("duplicate member", ADMIN, |value| {
            let duplicate = roster(value).participants[0].clone();
            roster(value).participants.push(duplicate);
            summary(value).participants_count = 4;
        }),
        ("duplicate creator", ADMIN, |value| {
            roster(value).participants[0].kind =
                Some(chat_participant::Kind::ChatParticipantCreator(
                    ChatParticipantCreatorCtor { user_id: MEMBER },
                ))
        }),
        ("caller missing", ADMIN, |value| {
            roster(value).participants.remove(2);
            summary(value).participants_count = 2;
        }),
        ("member id zero", ADMIN, |value| {
            let Some(chat_participant::Kind::ChatParticipant(member)) =
                roster(value).participants[0].kind.as_mut()
            else {
                panic!("fixture member missing")
            };
            member.user_id = 0;
        }),
        ("member id negative", ADMIN, |value| {
            let Some(chat_participant::Kind::ChatParticipant(member)) =
                roster(value).participants[0].kind.as_mut()
            else {
                panic!("fixture member missing")
            };
            member.user_id = -1;
        }),
        ("inviter zero", ADMIN, |value| {
            let Some(chat_participant::Kind::ChatParticipant(member)) =
                roster(value).participants[0].kind.as_mut()
            else {
                panic!("fixture member missing")
            };
            member.inviter_id = 0;
        }),
        ("admin inviter negative", ADMIN, |value| {
            let Some(chat_participant::Kind::ChatParticipantAdmin(member)) =
                roster(value).participants[2].kind.as_mut()
            else {
                panic!("fixture admin missing")
            };
            member.inviter_id = -1;
        }),
        ("unknown member kind", ADMIN, |value| {
            roster(value).participants[0].kind = None
        }),
        ("creator flag contradicts role", ADMIN, |value| {
            summary(value).creator = Some(true)
        }),
        ("member carries admin rights", MEMBER, |value| {
            summary(value).admin_rights = Some(ChatAdminRights {
                kind: Some(chat_admin_rights::Kind::ChatAdminRights(
                    ChatAdminRightsCtor {
                        invite_users: Some(true),
                        ..Default::default()
                    },
                )),
            })
        }),
        ("broken admin rights", ADMIN, |value| {
            summary(value).admin_rights = Some(ChatAdminRights::default())
        }),
        ("broken default restrictions", ADMIN, |value| {
            summary(value).default_banned_rights =
                Some(im_protocol::protocol::ChatBannedRights::default())
        }),
        ("caller left", ADMIN, |value| {
            summary(value).left = Some(true)
        }),
        ("group deactivated", ADMIN, |value| {
            summary(value).deactivated = Some(true)
        }),
        ("group migrated", ADMIN, |value| {
            summary(value).migrated_to = Some(im_protocol::protocol::InputChannel::default())
        }),
        ("title absent", ADMIN, |value| summary(value).title.clear()),
        ("title blank", ADMIN, |value| {
            summary(value).title = " \n ".into()
        }),
        ("title contains NUL", ADMIN, |value| {
            summary(value).title = "私有标题\0不可回显".into()
        }),
        ("title too long", ADMIN, |value| {
            summary(value).title = "群".repeat(256)
        }),
        ("body absent", ADMIN, |value| value.result = None),
        ("body kind absent", ADMIN, |value| {
            value.result.as_mut().unwrap().kind = None
        }),
        ("summary absent", ADMIN, |value| body(value).chats.clear()),
        ("summary kind absent", ADMIN, |value| {
            body(value).chats[0].kind = None
        }),
        ("full absent", ADMIN, |value| body(value).full_chat = None),
        ("full kind absent", ADMIN, |value| {
            body(value).full_chat.as_mut().unwrap().kind = None
        }),
        ("roster absent", ADMIN, |value| {
            full(value).participants = None
        }),
        ("roster kind absent", ADMIN, |value| {
            full(value).participants.as_mut().unwrap().kind = None
        }),
    ];
    // when / then
    for (case, caller, change) in cases {
        let mut response = response(caller);
        change(&mut response);
        let mut transport = transport(caller);
        transport.reply = response.encode_to_vec();
        assert!(
            matches!(fetch_current_group(&transport,GROUP).await,Err(SdkError { diagnostic: crate::SdkErrorKind::SerializationError(message), .. }) if message=="invalid current group view"),
            "case {case}"
        );
    }
}

/// Neither successful views nor old RPC denials may cross a binding change during the await.
#[tokio::test]
async fn should_discard_any_old_group_outcome_when_identity_or_capability_changes_during_rpc() {
    // given
    let mut cases = vec![];
    for dimension in ["account", "app", "device", "missing"] {
        let mut value = transport(ADMIN);
        value.change_on_reply = true;
        let mut changed = value.scope.clone().unwrap();
        match dimension {
            "account" => changed.account_ref = format!("acct_{MEMBER}"),
            "app" => changed.app_id = 902,
            "device" => changed.device_ref = "device_replaced".into(),
            _ => {}
        }
        value.after_scope = if dimension == "missing" {
            None
        } else {
            Some(changed)
        };
        cases.push((dimension, value));
    }
    let mut value = transport(ADMIN);
    value.after_v2 = Some(false);
    cases.push(("capability lost", value));
    let mut value = transport(ADMIN);
    value.change_on_reply = true;
    let mut changed = value.scope.clone().unwrap();
    changed.account_ref = format!("acct_{MEMBER}");
    value.after_scope = Some(changed);
    value.error = Some(RpcError::api_failure(404, "GROUP_NOT_AVAILABLE".into()));
    cases.push(("old account denial", value));
    // when / then
    for (case, transport) in cases {
        assert!(
            matches!(
                fetch_current_group(&transport, GROUP).await,
                Err(SdkError {
                    diagnostic: crate::SdkErrorKind::AuthenticationError(_),
                    ..
                })
            ),
            "case {case}"
        );
        assert_eq!(transport.calls.lock().unwrap().len(), 1, "case {case}");
    }
}

/// Valid full snapshots preserve wire values at exact limits and do not invent a missing creator.
#[tokio::test]
async fn should_accept_exact_roster_limits_and_preserve_role_specific_wire_metadata() {
    // given: a creator can be the only remaining member.
    let mut packet = response(CREATOR);
    roster(&mut packet).participants.retain(|value| {
        matches!(
            value.kind,
            Some(chat_participant::Kind::ChatParticipantCreator(_))
        )
    });
    summary(&mut packet).participants_count = 1;
    summary(&mut packet).title = "  保留服务端标题  ".into();
    let mut owner = transport(CREATOR);
    owner.reply = packet.encode_to_vec();
    // when / then
    let view = fetch_current_group(&owner, GROUP).await.unwrap();
    assert_eq!(view.members.len(), 1);
    assert_eq!(view.self_role, GroupMemberRole::Creator);
    assert_eq!(view.title, "  保留服务端标题  ");
    assert_eq!(view.admin_rights, None);
    assert_eq!(view.members[0].joined_at_seconds, None);

    // given: two current members remain after the historical creator left.
    let mut packet = response(MEMBER);
    roster(&mut packet).participants.remove(1);
    summary(&mut packet).participants_count = 2;
    let mut ordinary = transport(MEMBER);
    ordinary.reply = packet.encode_to_vec();
    // when / then
    let view = fetch_current_group(&ordinary, GROUP).await.unwrap();
    assert_eq!(view.self_role, GroupMemberRole::Member);
    assert_eq!(view.admin_rights, None);
    assert_eq!(view.members.len(), 2);
    assert!(view
        .members
        .iter()
        .all(|member| member.role != GroupMemberRole::Creator));

    // given: maximum basic-group roster and title with signed compatibility timestamps.
    let mut packet = response(ADMIN);
    for user_id in 1..=197 {
        roster(&mut packet).participants.push(ChatParticipant {
            kind: Some(chat_participant::Kind::ChatParticipant(
                ChatParticipantCtor {
                    user_id,
                    inviter_id: CREATOR,
                    date: 1,
                },
            )),
        });
    }
    summary(&mut packet).participants_count = 200;
    summary(&mut packet).title = "群".repeat(255);
    summary(&mut packet).date = i32::MIN;
    if let Some(chat_participant::Kind::ChatParticipant(member)) =
        roster(&mut packet).participants[0].kind.as_mut()
    {
        member.date = i32::MAX;
    }
    if let Some(chat_participant::Kind::ChatParticipantAdmin(member)) =
        roster(&mut packet).participants[2].kind.as_mut()
    {
        member.date = 0;
    }
    summary(&mut packet).default_banned_rights = Some(im_protocol::protocol::ChatBannedRights {
        kind: Some(
            im_protocol::protocol::chat_banned_rights::Kind::ChatBannedRights(
                im_protocol::protocol::ChatBannedRightsCtor {
                    send_messages: Some(true),
                    until_date: 0,
                    ..Default::default()
                },
            ),
        ),
    });
    let mut maximum = transport(ADMIN);
    maximum.reply = packet.encode_to_vec();
    // when / then
    let view = fetch_current_group(&maximum, GROUP).await.unwrap();
    assert_eq!(view.members.len(), 200);
    assert_eq!(view.title, "群".repeat(255));
    assert_eq!(view.created_at_seconds, i64::from(i32::MIN));
    assert_eq!(
        view.members
            .iter()
            .find(|member| member.user_id == ADMIN)
            .unwrap()
            .joined_at_seconds,
        Some(0)
    );
    assert_eq!(
        view.members
            .iter()
            .find(|member| member.user_id == MEMBER)
            .unwrap()
            .joined_at_seconds,
        Some(i64::from(i32::MAX))
    );
    let restrictions = view.default_banned_rights.unwrap();
    assert_eq!(restrictions.send_messages, Some(true));
    assert_eq!(restrictions.until_date, 0);
}

/// Server denials and temporary failures stay errors instead of becoming an old or empty view.
#[tokio::test]
async fn should_preserve_rpc_error_codes_without_manufacturing_a_group_view() {
    // given / when / then
    for code in [401, 403, 404, 428, 429, 500, 503] {
        let mut transport = transport(ADMIN);
        transport.error = Some(RpcError::api_failure(
            code,
            "GROUP_VIEW_FIXTURE_FAILURE".into(),
        ));
        assert!(
            matches!(fetch_current_group(&transport,GROUP).await,Err(SdkError { diagnostic: crate::SdkErrorKind::Api { code:actual, message }, .. }) if actual==code && message=="GROUP_VIEW_FIXTURE_FAILURE"),
            "case {code}"
        );
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
    }
}

/// Invalid wire bytes expose one bounded error without copying an untrusted payload.
#[tokio::test]
async fn should_reject_empty_or_malformed_wire_without_exposing_response_bytes() {
    // given / when / then: existing decode and projection behavior is characterized.
    for bytes in [
        Vec::new(),
        vec![0xff],
        vec![0x0a, 0xff],
        b"private-fixture-metadata".to_vec(),
    ] {
        let mut transport = transport(ADMIN);
        transport.reply = bytes;
        assert!(matches!(fetch_current_group(&transport, GROUP).await,
            Err(SdkError { diagnostic: crate::SdkErrorKind::SerializationError(message), .. }) if message == "invalid current group view"));
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
    }
}
