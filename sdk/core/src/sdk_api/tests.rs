//! Unit tests for `sdk_api` (moved out of the inline `mod tests` in `sdk_api.rs`; Phase 2 refactor, no behavior change).

use super::{
    current_unix_seconds, SdkApi, SdkAuthorization, SdkChannelMemberRole, SdkChannelMembersFilter,
    SdkChatMemberRole, SdkHoleMetricsSnapshot, SdkReactionInput, SdkRetentionPolicy,
    PEER_TYPE_CHANNEL, PEER_TYPE_CHAT, PEER_TYPE_USER,
};
use crate::dialog_id::{DialogId, PeerType as DialogPeerType};
use crate::errors::Result as SdkResult;
use crate::errors::SdkError;
use crate::group_channel_session::SessionRpcTransport;
#[cfg(not(target_arch = "wasm32"))]
use crate::updates::native_storage::RusqliteUpdatesStorage;
use crate::updates::persistent_request::PersistentRequestManager;
use crate::updates::PendingRequest;
use crate::updates::{
    LocalDialog, LocalMessage, PendingRequestStatus, UpdatesConfig, UpdatesStorage,
};
use crate::SdkErrorKind;
use async_trait::async_trait;
use im_protocol::protocol::{
    account_authorizations, account_privacy_rules, auth_sent_code, authorization,
    channel_participant, channel_participants_filter, channels_channel_participants, chat,
    chat_admin_rights, chat_banned_rights, chat_full, chat_participant, chat_participants, contact,
    contacts_blocked, contacts_contacts, contacts_found, contacts_imported_contacts, dialog,
    draft_message, forum_topic, imported_contact, input_channel, input_check_password_srp,
    input_dialog_peer, input_notify_peer, input_peer, input_peer_notify_settings,
    input_privacy_key, input_privacy_rule, input_user, messages_chat_full, messages_forum_topics,
    messages_invited_users, messages_peer_dialogs, peer, peer_blocked, send_message_action,
    uk_message, uk_update, uk_updates, user, user_status, users_user_full, AccountAuthorizations,
    AccountAuthorizationsCtor, AccountGetAuthorizationsRequest, AccountGetAuthorizationsResponse,
    AccountGetNotifySettingsRequest, AccountGetNotifySettingsResponse, AccountGetPrivacyRequest,
    AccountGetPrivacyResponse, AccountPrivacyRules, AccountPrivacyRulesCtor,
    AccountResetAuthorizationRequest, AccountResetAuthorizationResponse,
    AccountResetNotifySettingsRequest, AccountResetNotifySettingsResponse,
    AccountSetPrivacyRequest, AccountSetPrivacyResponse, AccountUpdateNotifySettingsRequest,
    AccountUpdateNotifySettingsResponse, ApiMethodId, AuthAuthorization, AuthCancelCodeRequest,
    AuthCancelCodeResponse, AuthCheckPasswordRequest, AuthCheckPasswordResponse, AuthLogOutRequest,
    AuthLogOutResponse, AuthLoggedOut, AuthResendCodeRequest, AuthResendCodeResponse,
    AuthResetAuthorizationsRequest, AuthResetAuthorizationsResponse, AuthSendCodeRequest,
    AuthSendCodeResponse, AuthSentCode, AuthSentCodeCtor, AuthSignInRequest, AuthSignInResponse,
    AuthSignUpRequest, AuthSignUpResponse, Authorization, AuthorizationCtor, ChannelCtor,
    ChannelFullCtor, ChannelParticipant, ChannelParticipantAdminCtor, ChannelParticipantBannedCtor,
    ChannelsCreateChannelRequest, ChannelsCreateChannelResponse, ChannelsDeleteMessagesRequest,
    ChannelsEditAdminRequest, ChannelsEditAdminResponse, ChannelsEditBannedRequest,
    ChannelsEditBannedResponse, ChannelsEditTitleRequest, ChannelsEditTitleResponse,
    ChannelsGetFullChannelRequest, ChannelsGetFullChannelResponse, ChannelsGetParticipantsRequest,
    ChannelsGetParticipantsResponse, ChannelsJoinChannelRequest, ChannelsJoinChannelResponse,
    ChannelsLeaveChannelRequest, ChannelsLeaveChannelResponse, ChannelsReadHistoryRequest,
    ChannelsToggleForumRequest, ChannelsToggleForumResponse, ChannelsToggleSlowModeRequest,
    ChannelsToggleSlowModeResponse, ChatAdminRights, ChatAdminRightsCtor, ChatBannedRights,
    ChatBannedRightsCtor, ChatCtor, ChatFull, ChatFullCtor, ChatParticipant,
    ChatParticipantAdminCtor, ChatParticipantCreatorCtor, ChatParticipantCtor, ChatParticipants,
    ChatParticipantsCtor, Contact, ContactCtor, ContactsBlockRequest, ContactsBlockResponse,
    ContactsBlocked, ContactsBlockedCtor, ContactsFound, ContactsFoundCtor,
    ContactsGetBlockedRequest, ContactsGetBlockedResponse, ContactsGetContactsRequest,
    ContactsGetContactsResponse, ContactsImportContactsRequest, ContactsImportContactsResponse,
    ContactsImportedContacts, ContactsImportedContactsCtor, ContactsSearchRequest,
    ContactsSearchResponse, ContactsUnblockRequest, ContactsUnblockResponse, Dialog, DialogCtor,
    DraftMessage, DraftMessageCtor, ImportedContact, ImportedContactCtor, InputChatPhoto,
    InputChatPhotoEmptyCtor, InputContact, InputDialogPeer, InputDialogPeerCtor,
    InputNotifyPeerCtor, InputPeerNotifySettings, InputPeerNotifySettingsCtor,
    InputPhoneContactCtor, InputPrivacyKey, InputPrivacyKeyStatusTimestampCtor, InputPrivacyRule,
    InputPrivacyValueAllowAllCtor, MessagesAddChatUserRequest, MessagesAddChatUserResponse,
    MessagesChatFull, MessagesChatFullCtor, MessagesCreateChatRequest, MessagesCreateChatResponse,
    MessagesCreateForumTopicRequest, MessagesCreateForumTopicResponse,
    MessagesDeleteChatUserRequest, MessagesDeleteChatUserResponse,
    MessagesDeleteTopicHistoryRequest, MessagesDeleteTopicHistoryResponse,
    MessagesEditChatAboutRequest, MessagesEditChatAboutResponse, MessagesEditChatPhotoRequest,
    MessagesEditChatPhotoResponse, MessagesEditChatTitleRequest, MessagesEditChatTitleResponse,
    MessagesEditForumTopicRequest, MessagesEditForumTopicResponse, MessagesEditMessageRequest,
    MessagesForumTopics, MessagesForwardMessagesRequest, MessagesGetForumTopicsByIdRequest,
    MessagesGetForumTopicsByIdResponse, MessagesGetForumTopicsRequest,
    MessagesGetForumTopicsResponse, MessagesGetFullChatRequest, MessagesGetFullChatResponse,
    MessagesGetPeerDialogsRequest, MessagesGetPeerDialogsResponse, MessagesInvitedUsers,
    MessagesInvitedUsersCtor, MessagesPeerDialogs, MessagesPeerDialogsCtor,
    MessagesReadHistoryRequest, MessagesSendMessageRequest, MessagesSetTypingRequest,
    MessagesUpdatePinnedForumTopicRequest, MessagesUpdatePinnedForumTopicResponse, Peer,
    PeerBlocked, PeerBlockedCtor, PeerNotifySettings, PeerUserCtor, UkMessage, UkUpdate, UkUpdates,
    UpdatesCtor, UpdatesDifference, UpdatesDifferenceCtor, UpdatesGetDifferenceResponse,
    UpdatesState, UpdatesStateCtor, User, UserCtor, UserFull, UserStatus, UserStatusOnlineCtor,
    UsersGetFullUserRequest, UsersGetFullUserResponse, UsersGetUsersRequest, UsersGetUsersResponse,
    UsersUserFull, UsersUserFullCtor,
};
use prost::Message;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

struct MockRpcTransport {
    always_fail: bool,
    remaining_failures: Mutex<usize>,
    calls: Mutex<Vec<(i32, Vec<u8>)>>,
    responses: Mutex<HashMap<i32, VecDeque<Vec<u8>>>>,
    response_gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
    authenticated_scope: Mutex<Option<crate::wire2_config::EnvelopeSyncScope>>,
}

impl MockRpcTransport {
    fn success() -> Self {
        Self {
            always_fail: false,
            remaining_failures: Mutex::new(0),
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(HashMap::new()),
            response_gate: Mutex::new(None),
            authenticated_scope: Mutex::new(None),
        }
    }

    fn failing() -> Self {
        Self {
            always_fail: true,
            remaining_failures: Mutex::new(0),
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(HashMap::new()),
            response_gate: Mutex::new(None),
            authenticated_scope: Mutex::new(None),
        }
    }

    fn fail_n_then_success(times: usize) -> Self {
        Self {
            always_fail: false,
            remaining_failures: Mutex::new(times),
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(HashMap::new()),
            response_gate: Mutex::new(None),
            authenticated_scope: Mutex::new(None),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.lock().expect("mock rpc calls lock").len()
    }

    fn calls_snapshot(&self) -> Vec<(i32, Vec<u8>)> {
        self.calls.lock().expect("mock rpc calls lock").clone()
    }

    fn enqueue_response(&self, method_id: i32, payload: Vec<u8>) {
        let mut responses = self.responses.lock().expect("mock rpc responses lock");
        responses.entry(method_id).or_default().push_back(payload);
    }

    fn block_next_response_until(&self, gate: Arc<tokio::sync::Notify>) {
        *self.response_gate.lock().expect("mock rpc gate lock") = Some(gate);
    }
}

#[async_trait(?Send)]
impl SessionRpcTransport for MockRpcTransport {
    fn envelope_sync_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        self.authenticated_scope.lock().unwrap().clone()
    }

    async fn call(&self, method_id: i32, payload: Vec<u8>) -> SdkResult<i64> {
        let mut calls = self.calls.lock().expect("mock rpc calls lock");
        calls.push((method_id, payload));
        if self.always_fail {
            return Err(SdkError::network("mock rpc failed"));
        }
        let mut remaining = self
            .remaining_failures
            .lock()
            .expect("mock rpc remaining lock");
        if *remaining > 0 {
            *remaining -= 1;
            return Err(SdkError::network("mock rpc failed"));
        }
        Ok(calls.len() as i64)
    }

    async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> SdkResult<Vec<u8>> {
        {
            let mut calls = self.calls.lock().expect("mock rpc calls lock");
            calls.push((method_id, payload));
        }
        if self.always_fail {
            return Err(SdkError::network("mock rpc failed"));
        }
        let mut remaining = self
            .remaining_failures
            .lock()
            .expect("mock rpc remaining lock");
        if *remaining > 0 {
            *remaining -= 1;
            return Err(SdkError::network("mock rpc failed"));
        }
        drop(remaining);
        let gate = self
            .response_gate
            .lock()
            .expect("mock rpc gate lock")
            .take();
        if let Some(gate) = gate {
            gate.notified().await;
        }

        let mut responses = self.responses.lock().expect("mock rpc responses lock");
        responses
            .get_mut(&method_id)
            .and_then(|queue| queue.pop_front())
            .ok_or_else(|| {
                SdkError::InternalError(format!(
                    "mock rpc missing response payload for method_id={}",
                    method_id
                ))
            })
    }
}

struct RejectedModerationReportTransport;

#[async_trait(?Send)]
impl SessionRpcTransport for RejectedModerationReportTransport {
    async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> SdkResult<i64> {
        Ok(1)
    }

    async fn call_with_response(&self, _method_id: i32, _payload: Vec<u8>) -> SdkResult<Vec<u8>> {
        Err(SdkError::api_failure(
            501,
            "moderation reporting is not implemented".into(),
        ))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn temp_db_path(test_name: &str) -> String {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    format!(
        "{}/mp_sdk_api_{}_{}_{}.db",
        std::env::temp_dir().display(),
        test_name,
        std::process::id(),
        nonce
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn build_wired_api(
    test_name: &str,
    always_fail_rpc: bool,
) -> (SdkApi, Arc<dyn UpdatesStorage>, String) {
    let db_path = temp_db_path(test_name);
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = if always_fail_rpc {
        Arc::new(MockRpcTransport::failing())
    } else {
        Arc::new(MockRpcTransport::success())
    };
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);
    (api, storage, db_path)
}

#[cfg(not(target_arch = "wasm32"))]
fn build_wired_api_with_rpc(
    test_name: &str,
    rpc_impl: Arc<MockRpcTransport>,
) -> (
    SdkApi,
    Arc<dyn UpdatesStorage>,
    String,
    Arc<MockRpcTransport>,
) {
    let db_path = temp_db_path(test_name);
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);
    (api, storage, db_path, rpc_impl)
}

#[cfg(not(target_arch = "wasm32"))]
fn build_runtime_api_with_rpc(
    test_name: &str,
    rpc_impl: Arc<MockRpcTransport>,
) -> (
    SdkApi,
    Arc<dyn UpdatesStorage>,
    String,
    Arc<MockRpcTransport>,
) {
    let db_path = temp_db_path(test_name);
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
    let api = SdkApi::with_updates_runtime(storage.clone(), rpc, &UpdatesConfig::default());
    (api, storage, db_path, rpc_impl)
}

#[cfg(not(target_arch = "wasm32"))]
async fn load_pending_by_id(
    storage: &Arc<dyn UpdatesStorage>,
    local_request_id: i64,
) -> PendingRequest {
    storage
        .get_pending_requests()
        .await
        .expect("load pending requests")
        .into_iter()
        .find(|item| item.local_request_id == local_request_id)
        .expect("pending request should exist")
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn moderation_report_calls_surface_backend_not_implemented_errors() {
    let storage_impl = Arc::new(
        RusqliteUpdatesStorage::open(temp_db_path("moderation_report_501").as_str())
            .expect("open sqlite storage"),
    );
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(RejectedModerationReportTransport);
    let api = SdkApi::with_updates_runtime(storage, rpc, &UpdatesConfig::default()).with_app_id(7);

    let spam_error = api
        .report_channel_spam(101, 202, 303, &[404])
        .await
        .unwrap_err();
    assert!(matches!(
        spam_error.diagnostic,
        SdkErrorKind::Api { code: 501, .. }
    ));

    let false_positive_error = api
        .report_channel_antispam_false_positive(101, 202, 404)
        .await
        .unwrap_err();
    assert!(matches!(
        false_positive_error.diagnostic,
        SdkErrorKind::Api { code: 501, .. }
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_use_configured_transport_when_setting_authorization_ttl() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountSetauthorizationttl as i32,
        im_protocol::protocol::AccountSetAuthorizationTtlResponse { result: true }.encode_to_vec(),
    );
    let (api, _, db_path, rpc_impl) = build_runtime_api_with_rpc("authorization_ttl", rpc_impl);

    assert!(api
        .account_set_authorization_ttl(30)
        .await
        .expect("configured transport should return the protocol Bool response"));
    assert_eq!(
        rpc_impl.calls_snapshot(),
        vec![(
            ApiMethodId::ApiAccountSetauthorizationttl as i32,
            vec![0x08, 30]
        )]
    );

    std::fs::remove_file(db_path).expect("remove test database");
}

fn sample_local_message(peer_type: i32, peer_id: i64, message_id: i64, text: &str) -> LocalMessage {
    LocalMessage {
        app_id: 0,
        message_id,
        peer_type,
        peer_id,
        from_id_type: PEER_TYPE_USER,
        from_id: 42,
        date: 1_700_000_000 + message_id,
        message_text: Some(text.to_string()),
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: None,
        entities_data: None,
        reply_markup_data: None,
        is_outgoing: false,
        is_mentioned: false,
        is_media_unread: false,
        is_silent: false,
        is_post: false,
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: false,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: None,
        ttl_period: None,
        reactions_data: None,
        replies_data: None,
        action_type: None,
        action_data: None,
        local_request_id: None,
        pending_request_status: None,
        raw_data: None,
        created_at: 1_700_000_000 + message_id,
    }
}

fn sample_local_dialog(peer_type: i32, peer_id: i64) -> LocalDialog {
    LocalDialog {
        app_id: 0,
        peer_type,
        peer_id,
        top_message: 0,
        read_inbox_max: 0,
        read_outbox_max: 0,
        unread_count: 5,
        unread_mentions: 0,
        unread_reactions: 0,
        pts: 0,
        folder_id: 0,
        ttl_period: None,
        has_draft: false,
        pinned_order: 0,
        is_pinned: false,
        is_unread_mark: false,
        notify_mute_until: None,
        notify_settings: None,
        updated_at: 1_700_000_000,
    }
}

fn sample_input_media() -> im_protocol::protocol::InputMedia {
    im_protocol::protocol::InputMedia {
        kind: Some(im_protocol::protocol::input_media::Kind::InputMediaEmpty(
            im_protocol::protocol::InputMediaEmptyCtor {},
        )),
    }
}

fn enqueue_updates_initialize_responses(rpc_impl: &Arc<MockRpcTransport>) {
    let get_state_response = im_protocol::protocol::UpdatesGetStateResponse {
        result: Some(im_protocol::protocol::UpdatesState {
            kind: Some(im_protocol::protocol::updates_state::Kind::UpdatesState(
                im_protocol::protocol::UpdatesStateCtor {
                    pts: 11,
                    qts: 0,
                    date: 1_700_200_001,
                    seq: 3,
                    unread_count: 0,
                    ..Default::default()
                },
            )),
        }),
        ..Default::default()
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUpdatesGetstate as i32,
        get_state_response.encode_to_vec(),
    );

    let get_difference_response = im_protocol::protocol::UpdatesGetDifferenceResponse {
        result: Some(im_protocol::protocol::UpdatesDifference {
            kind: Some(
                im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceEmpty(
                    im_protocol::protocol::UpdatesDifferenceEmptyCtor {
                        date: 1_700_200_002,
                        seq: 4,
                    },
                ),
            ),
        }),
        ..Default::default()
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUpdatesGetdifference as i32,
        get_difference_response.encode_to_vec(),
    );
}

fn user_peer(user_id: i64) -> Peer {
    Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id,
            app_id: None,
        })),
    }
}

fn difference_state(pts: i32, qts: i32, date: i32, seq: i32) -> UpdatesState {
    UpdatesState {
        kind: Some(im_protocol::protocol::updates_state::Kind::UpdatesState(
            UpdatesStateCtor {
                pts,
                qts,
                date,
                seq,
                unread_count: 0,
                ..Default::default()
            },
        )),
    }
}

fn encode_difference_response_with_user_message(
    peer_user_id: i64,
    message_id: i32,
    text: &str,
    pts: i32,
    qts: i32,
    date: i32,
    seq: i32,
) -> Vec<u8> {
    UpdatesGetDifferenceResponse {
        result: Some(UpdatesDifference {
            kind: Some(
                im_protocol::protocol::updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![UkMessage {
                            kind: Some(im_protocol::protocol::uk_message::Kind::Message(
                                im_protocol::protocol::MessageCtor {
                                    id: message_id,
                                    peer_id: Some(user_peer(peer_user_id)),
                                    from_id: Some(user_peer(peer_user_id)),
                                    date,
                                    message: text.to_string(),
                                    ..Default::default()
                                },
                            )),
                        }],
                        new_encrypted_messages: Vec::new(),
                        other_updates: Vec::new(),
                        chats: Vec::new(),
                        users: Vec::new(),
                        state: Some(difference_state(pts, qts, date, seq)),
                        ..Default::default()
                    },
                ),
            ),
        }),
        ..Default::default()
    }
    .encode_to_vec()
}

#[tokio::test]
async fn send_message_validates_inputs() {
    let api = SdkApi::new();

    let err = api
        .send_message(0, 1, "hello")
        .await
        .expect_err("peer_type should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let err = api
        .send_message(1, 1, "   ")
        .await
        .expect_err("empty text should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));
}

#[tokio::test]
async fn send_message_returns_unwired_error_for_valid_input() {
    let api = SdkApi::new();
    let err = api
        .send_message(1, 100, "hello")
        .await
        .expect_err("current sdk api is an unwired shell");
    assert!(matches!(err.diagnostic, SdkErrorKind::InternalError(_)));
    assert!(err.to_string().contains("send_message"));
}

#[tokio::test]
async fn send_media_validates_inputs() {
    let api = SdkApi::new();

    let err = api
        .send_media(0, 1, sample_input_media(), Some("caption"))
        .await
        .expect_err("peer_type should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let err = api
        .send_media(1, 1, im_protocol::protocol::InputMedia { kind: None }, None)
        .await
        .expect_err("missing media should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));
}

#[tokio::test]
async fn send_media_returns_unwired_error_for_valid_input() {
    let api = SdkApi::new();
    let err = api
        .send_media(1, 100, sample_input_media(), Some("caption"))
        .await
        .expect_err("current sdk api is an unwired shell");
    assert!(matches!(err.diagnostic, SdkErrorKind::InternalError(_)));
    assert!(err.to_string().contains("send_media"));
}

#[tokio::test]
async fn sign_up_validates_required_inputs() {
    let api = SdkApi::new();
    let err = api
        .sign_up("+8613800000000", "1234", "hash", "  ", "W")
        .await
        .expect_err("first_name should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));
}

#[tokio::test]
async fn resend_and_cancel_code_validate_required_inputs() {
    let api = SdkApi::new();

    let resend_err = api
        .resend_code("+8613800000000", " ")
        .await
        .expect_err("phone_code_hash should be validated for resend");
    assert!(matches!(
        resend_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let cancel_err = api
        .cancel_code("", "hash")
        .await
        .expect_err("phone_number should be validated for cancel");
    assert!(matches!(
        cancel_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn terminate_session_validates_session_id() {
    let api = SdkApi::new();
    let err = api
        .terminate_session(0)
        .await
        .expect_err("session_id should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));
}

#[tokio::test]
async fn check_password_and_user_related_methods_validate_inputs() {
    let api = SdkApi::new();

    let password_err = api
        .check_password(" ")
        .await
        .expect_err("password should be validated");
    assert!(matches!(
        password_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let get_user_err = api
        .get_user(0)
        .await
        .expect_err("user_id should be validated");
    assert!(matches!(
        get_user_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let get_users_err = api
        .get_users(&[])
        .await
        .expect_err("user_ids should be validated");
    assert!(matches!(
        get_users_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let update_username_err = api
        .update_username(" ")
        .await
        .expect_err("username should be validated");
    assert!(matches!(
        update_username_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn contacts_privacy_notify_methods_validate_inputs() {
    let api = SdkApi::new();

    let contacts_err = api
        .delete_contacts(&[])
        .await
        .expect_err("delete_contacts should validate ids");
    assert!(matches!(
        contacts_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let import_err = api
        .import_contacts(Vec::new())
        .await
        .expect_err("import_contacts should validate empty list");
    assert!(matches!(
        import_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let search_err = api
        .search_contacts(" ", 10)
        .await
        .expect_err("search query should be validated");
    assert!(matches!(
        search_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let blocked_err = api
        .get_blocked_list(-1, 10)
        .await
        .expect_err("offset should be validated");
    assert!(matches!(
        blocked_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let privacy_err = api
        .set_privacy(
            InputPrivacyKey { kind: None },
            vec![InputPrivacyRule {
                kind: Some(input_privacy_rule::Kind::InputPrivacyValueAllowAll(
                    InputPrivacyValueAllowAllCtor {},
                )),
            }],
        )
        .await
        .expect_err("privacy key should be validated");
    assert!(matches!(
        privacy_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let notify_err = api
        .get_notify_settings(PEER_TYPE_USER, 0)
        .await
        .expect_err("peer_id should be validated");
    assert!(matches!(
        notify_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn sticker_and_reaction_methods_validate_inputs() {
    let api = SdkApi::new();

    let get_set_err = api
        .get_sticker_set(0)
        .await
        .expect_err("set_id should be validated");
    assert!(matches!(
        get_set_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let reorder_err = api
        .reorder_sticker_sets(&[])
        .await
        .expect_err("set_ids should be validated");
    assert!(matches!(
        reorder_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let search_set_err = api
        .search_sticker_sets(" ")
        .await
        .expect_err("search query should be validated");
    assert!(matches!(
        search_set_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let emoji_err = api
        .get_stickers_by_emoji(" ")
        .await
        .expect_err("emoji should be validated");
    assert!(matches!(
        emoji_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let save_recent_err = api
        .save_recent_sticker(0)
        .await
        .expect_err("document_id should be validated");
    assert!(matches!(
        save_recent_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let fave_err = api
        .fave_sticker(0)
        .await
        .expect_err("document_id should be validated");
    assert!(matches!(fave_err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let custom_docs_err = api
        .get_custom_emoji_documents(&[])
        .await
        .expect_err("document_ids should be validated");
    assert!(matches!(
        custom_docs_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let send_reaction_msg_err = api
        .send_reaction(
            PEER_TYPE_CHAT,
            2001,
            0,
            vec![SdkReactionInput::Emoji("👍".to_string())],
            false,
            false,
        )
        .await
        .expect_err("message_id should be validated");
    assert!(matches!(
        send_reaction_msg_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let send_reaction_payload_err = api
        .send_reaction(
            PEER_TYPE_CHAT,
            2001,
            1,
            vec![SdkReactionInput::Emoji(" ".to_string())],
            false,
            false,
        )
        .await
        .expect_err("reaction emoji should be validated");
    assert!(matches!(
        send_reaction_payload_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let get_reaction_err = api
        .get_message_reactions(PEER_TYPE_CHAT, 0, 1)
        .await
        .expect_err("peer_id should be validated");
    assert!(matches!(
        get_reaction_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn message_history_methods_validate_inputs() {
    let api = SdkApi::new();

    let backward_err = api
        .get_messages_backward(PEER_TYPE_CHAT, 1001, 0, 20)
        .await
        .expect_err("before_message_id should be validated");
    assert!(matches!(
        backward_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let forward_err = api
        .get_messages_forward(PEER_TYPE_CHAT, 1001, 1, 0)
        .await
        .expect_err("limit should be validated");
    assert!(matches!(
        forward_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let around_err = api
        .get_messages_around(PEER_TYPE_CHAT, 0, 100, 20)
        .await
        .expect_err("peer_id should be validated");
    assert!(matches!(
        around_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn group_and_channel_methods_validate_inputs() {
    let api = SdkApi::new();

    let edit_chat_title_err = api
        .edit_chat_title(0, "New Title")
        .await
        .expect_err("chat_id should be validated");
    assert!(matches!(
        edit_chat_title_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let edit_chat_photo_err = api
        .edit_chat_photo(1001, InputChatPhoto { kind: None })
        .await
        .expect_err("photo.kind should be validated");
    assert!(matches!(
        edit_chat_photo_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let add_chat_user_err = api
        .add_chat_user(1001, 0)
        .await
        .expect_err("user_id should be validated");
    assert!(matches!(
        add_chat_user_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let leave_chat_err = api
        .leave_chat(0)
        .await
        .expect_err("chat_id should be validated");
    assert!(matches!(
        leave_chat_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let get_full_chat_err = api
        .get_full_chat(0)
        .await
        .expect_err("chat_id should be validated");
    assert!(matches!(
        get_full_chat_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let get_chat_members_err = api
        .get_chat_members(0)
        .await
        .expect_err("chat_id should be validated");
    assert!(matches!(
        get_chat_members_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let edit_channel_title_err = api
        .edit_channel_title(8801, " ")
        .await
        .expect_err("channel title should be validated");
    assert!(matches!(
        edit_channel_title_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let edit_channel_about_err = api
        .edit_channel_about(8801, " ")
        .await
        .expect_err("channel about should be validated");
    assert!(matches!(
        edit_channel_about_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let join_channel_err = api
        .join_channel(0)
        .await
        .expect_err("channel_id should be validated");
    assert!(matches!(
        join_channel_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let full_channel_err = api
        .get_full_channel(0)
        .await
        .expect_err("channel_id should be validated");
    assert!(matches!(
        full_channel_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let members_offset_err = api
        .get_channel_members(8801, SdkChannelMembersFilter::Recent, -1, 20)
        .await
        .expect_err("offset should be validated");
    assert!(matches!(
        members_offset_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let members_limit_err = api
        .get_channel_members(8801, SdkChannelMembersFilter::Recent, 0, 0)
        .await
        .expect_err("limit should be validated");
    assert!(matches!(
        members_limit_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let members_search_err = api
        .get_channel_members(
            8801,
            SdkChannelMembersFilter::Search(" ".to_string()),
            0,
            20,
        )
        .await
        .expect_err("search query should be validated");
    assert!(matches!(
        members_search_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let admin_err = api
        .edit_admin(8801, 42, ChatAdminRights { kind: None }, "owner")
        .await
        .expect_err("admin rights should be validated");
    assert!(matches!(
        admin_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let banned_err = api
        .edit_banned(8801, 42, ChatBannedRights { kind: None })
        .await
        .expect_err("banned rights should be validated");
    assert!(matches!(
        banned_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let slowmode_err = api
        .toggle_slow_mode(8801, -1)
        .await
        .expect_err("seconds should be validated");
    assert!(matches!(
        slowmode_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn forum_topic_methods_validate_inputs() {
    let api = SdkApi::new();

    let create_err = api
        .create_forum_topic(0, "topic", None, None)
        .await
        .expect_err("channel_id should be validated");
    assert!(matches!(
        create_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let title_err = api
        .create_forum_topic(8001, "  ", None, None)
        .await
        .expect_err("topic title should be validated");
    assert!(matches!(
        title_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let edit_err = api
        .edit_forum_topic(8001, 1, None, None, None, None)
        .await
        .expect_err("edit should require at least one changed field");
    assert!(matches!(edit_err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let list_offset_err = api
        .get_forum_topics(8001, -1, 20)
        .await
        .expect_err("offset_topic should be validated");
    assert!(matches!(
        list_offset_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let list_limit_err = api
        .get_forum_topics(8001, 0, 0)
        .await
        .expect_err("limit should be validated");
    assert!(matches!(
        list_limit_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let by_id_err = api
        .get_forum_topics_by_id(8001, &[])
        .await
        .expect_err("topic_ids should be validated");
    assert!(matches!(
        by_id_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let delete_err = api
        .delete_forum_topic_history(8001, 0)
        .await
        .expect_err("topic_id should be validated");
    assert!(matches!(
        delete_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let toggle_err = api
        .toggle_forum(0, true)
        .await
        .expect_err("channel_id should be validated");
    assert!(matches!(
        toggle_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn data_retention_methods_require_initialized_runtime() {
    let api = SdkApi::new();
    let err = api
        .run_data_retention_cleanup(&SdkRetentionPolicy::default())
        .await
        .expect_err("retention cleanup should require initialized runtime");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let db_size = api
        .get_database_size()
        .await
        .expect("unwired shell should return zero database size");
    assert_eq!(db_size, 0);
}

#[tokio::test]
async fn retry_and_cancel_validate_request_id() {
    let api = SdkApi::new();

    let retry_err = api
        .retry_failed_request(0)
        .await
        .expect_err("retry should validate request id");
    assert!(matches!(
        retry_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let cancel_err = api
        .cancel_failed_request(-1)
        .await
        .expect_err("cancel should validate request id");
    assert!(matches!(
        cancel_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));
}

#[tokio::test]
async fn failed_request_ops_require_wiring() {
    let api = SdkApi::new();

    let retry_err = api
        .retry_failed_request(1)
        .await
        .expect_err("retry should require real wiring");
    assert!(matches!(
        retry_err.diagnostic,
        SdkErrorKind::InternalError(_)
    ));

    let cancel_err = api
        .cancel_failed_request(1)
        .await
        .expect_err("cancel should require real wiring");
    assert!(matches!(
        cancel_err.diagnostic,
        SdkErrorKind::InternalError(_)
    ));

    let list_err = api
        .get_failed_requests()
        .await
        .expect_err("list should require real wiring");
    assert!(matches!(
        list_err.diagnostic,
        SdkErrorKind::InternalError(_)
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_dialog_top_message_returns_local_dialog_cursor() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, _) = build_runtime_api_with_rpc("dialog_top_cursor", rpc_impl);
    let mut dialog = sample_local_dialog(PEER_TYPE_USER, 9001);
    dialog.top_message = 150;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let top_message = api
        .get_dialog_top_message(PEER_TYPE_USER, 9001)
        .await
        .expect("read dialog top");
    assert_eq!(top_message, Some(150));

    let missing = api
        .get_dialog_top_message(PEER_TYPE_USER, 9002)
        .await
        .expect("read missing dialog top");
    assert_eq!(missing, None);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_dialogs_page_returns_stable_summaries_and_cursor() {
    let (api, storage, db_path) = build_wired_api("dialog_page_summary", false);
    let mut first = sample_local_dialog(PEER_TYPE_CHAT, 8101);
    first.app_id = api.app_id();
    first.top_message = 101;
    first.updated_at = 1_700_000_200;
    first.unread_count = 4;
    first.unread_mentions = 1;

    let mut pinned = sample_local_dialog(PEER_TYPE_CHANNEL, 8102);
    pinned.app_id = api.app_id();
    pinned.top_message = 102;
    pinned.updated_at = 1_700_000_100;
    pinned.pinned_order = 10;
    pinned.is_pinned = true;
    pinned.folder_id = 0;

    let mut other_folder = sample_local_dialog(PEER_TYPE_USER, 8103);
    other_folder.app_id = api.app_id();
    other_folder.folder_id = 1;
    other_folder.top_message = 103;
    other_folder.updated_at = 1_700_000_300;

    storage
        .upsert_dialog(&first)
        .await
        .expect("seed first dialog");
    storage
        .upsert_dialog(&pinned)
        .await
        .expect("seed pinned dialog");
    storage
        .upsert_dialog(&other_folder)
        .await
        .expect("seed other folder dialog");

    let page = api
        .get_dialogs_page(0, 1, 0)
        .await
        .expect("load first dialog page");
    assert_eq!(page.folder_id, 0);
    assert_eq!(page.limit, 1);
    assert_eq!(page.offset, 0);
    assert_eq!(page.next_offset, Some(1));
    assert_eq!(page.dialogs.len(), 1);
    assert_eq!(page.dialogs[0].peer_type, PEER_TYPE_CHANNEL);
    assert_eq!(page.dialogs[0].peer_id, 8102);
    assert_eq!(page.dialogs[0].dialog_id.app_id, api.app_id());
    assert_eq!(page.dialogs[0].dialog_id.peer_type, DialogPeerType::Channel);
    assert!(page.dialogs[0].is_pinned);

    let page = api
        .get_dialogs_page(0, 10, 1)
        .await
        .expect("load second dialog page");
    assert_eq!(page.next_offset, None);
    assert_eq!(page.dialogs.len(), 1);
    assert_eq!(page.dialogs[0].peer_type, PEER_TYPE_CHAT);
    assert_eq!(page.dialogs[0].peer_id, 8101);
    assert_eq!(page.dialogs[0].top_message, 101);
    assert_eq!(page.dialogs[0].unread_count, 4);
    assert_eq!(page.dialogs[0].unread_mentions, 1);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_dialog_by_id_uses_sdk_app_id_and_peer_coords() {
    let (api, storage, db_path) = build_wired_api("dialog_by_id", false);
    let mut dialog = sample_local_dialog(PEER_TYPE_USER, 8201);
    dialog.app_id = api.app_id();
    dialog.top_message = 220;
    dialog.read_inbox_max = 200;
    dialog.read_outbox_max = 210;
    dialog.is_unread_mark = true;
    storage.upsert_dialog(&dialog).await.expect("seed dialog");

    let summary = api
        .get_dialog_by_id(DialogId::new(api.app_id(), DialogPeerType::User, 8201))
        .await
        .expect("load dialog by id")
        .expect("dialog should exist");
    assert_eq!(
        summary.dialog_id.to_key(),
        format!("{}:user:8201", api.app_id())
    );
    assert_eq!(summary.top_message, 220);
    assert_eq!(summary.read_inbox_max, 200);
    assert_eq!(summary.read_outbox_max, 210);
    assert!(summary.is_unread_mark);

    let missing = api
        .get_dialog_by_id(DialogId::new(api.app_id(), DialogPeerType::User, 8202))
        .await
        .expect("missing dialog lookup should be ok");
    assert!(missing.is_none());

    let wrong_app = api
        .get_dialog_by_id(DialogId::new(api.app_id() + 1, DialogPeerType::User, 8201))
        .await
        .expect_err("dialog app_id should be validated");
    assert!(matches!(
        wrong_app.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[tokio::test]
async fn dialog_page_methods_validate_inputs() {
    let api = SdkApi::new();
    let folder_err = api
        .get_dialogs_page(-1, 20, 0)
        .await
        .expect_err("folder_id should be validated");
    assert!(matches!(
        folder_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let limit_err = api
        .get_dialogs_page(0, 0, 0)
        .await
        .expect_err("limit should be validated");
    assert!(matches!(
        limit_err.diagnostic,
        SdkErrorKind::InvalidInput(_)
    ));

    let peer_err = api
        .get_dialog(0, 1)
        .await
        .expect_err("peer_type should be validated");
    assert!(matches!(peer_err.diagnostic, SdkErrorKind::InvalidInput(_)));
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn mark_as_read_uses_messages_read_history_and_updates_dialog_state() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("mark_read_message", rpc_impl);

    storage
        .upsert_dialog(&sample_local_dialog(PEER_TYPE_CHAT, 3101))
        .await
        .expect("seed dialog");

    api.mark_as_read(PEER_TYPE_CHAT, 3101, 88)
        .await
        .expect("mark as read");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesReadhistory as i32);
    let request = MessagesReadHistoryRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.readHistory");
    assert_eq!(request.max_id, 88);

    let dialog = storage
        .get_dialog(PEER_TYPE_CHAT, 3101)
        .await
        .expect("load dialog")
        .expect("dialog should exist");
    assert_eq!(dialog.read_inbox_max, 88);
    assert_eq!(dialog.unread_count, 0);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn mark_as_read_uses_channels_read_history_for_channels() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("mark_read_channel", rpc_impl);

    api.mark_as_read(PEER_TYPE_CHANNEL, 9501, 123)
        .await
        .expect("mark channel as read");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiChannelsReadhistory as i32);
    let request = ChannelsReadHistoryRequest::decode(calls[0].1.as_slice())
        .expect("decode channels.readHistory");
    assert_eq!(request.max_id, 123);
    assert!(matches!(
        request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 9501
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn set_typing_serializes_messages_set_typing_request() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("set_typing", rpc_impl);

    api.set_typing(PEER_TYPE_CHAT, 3201)
        .await
        .expect("set typing");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesSettyping as i32);
    let request =
        MessagesSetTypingRequest::decode(calls[0].1.as_slice()).expect("decode messages.setTyping");
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 3201
    ));
    assert!(matches!(
        request
            .action
            .as_ref()
            .and_then(|action| action.kind.as_ref()),
        Some(send_message_action::Kind::SendMessageTypingAction(_))
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[tokio::test]
async fn save_draft_validates_inputs() {
    let api = SdkApi::new();

    let err = api
        .save_draft(0, 1, "draft", None)
        .await
        .expect_err("peer_type should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let err = api
        .save_draft(
            1,
            1,
            "draft",
            Some(im_protocol::protocol::InputMedia { kind: None }),
        )
        .await
        .expect_err("media.kind should be validated");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let err = api
        .clear_draft(0, 1)
        .await
        .expect_err("clear_draft should validate peer");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));

    let err = api
        .get_draft(0, 1)
        .await
        .expect_err("get_draft should validate peer");
    assert!(matches!(err.diagnostic, SdkErrorKind::InvalidInput(_)));
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn save_draft_serializes_request_and_checks_result() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesSavedraft as i32,
        im_protocol::protocol::MessagesSaveDraftResponse { result: true }.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("save_draft", rpc_impl);

    api.save_draft(
        PEER_TYPE_USER,
        3301,
        "draft text",
        Some(sample_input_media()),
    )
    .await
    .expect("save draft should succeed");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesSavedraft as i32);
    let request = im_protocol::protocol::MessagesSaveDraftRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.saveDraft request");
    assert_eq!(request.message, "draft text");
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 3301
    ));
    assert!(matches!(
        request.media.as_ref().and_then(|media| media.kind.as_ref()),
        Some(im_protocol::protocol::input_media::Kind::InputMediaEmpty(_))
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn clear_draft_serializes_empty_messages_save_draft_request() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesSavedraft as i32,
        im_protocol::protocol::MessagesSaveDraftResponse { result: true }.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("clear_draft", rpc_impl);

    api.clear_draft(PEER_TYPE_CHANNEL, 3302)
        .await
        .expect("clear draft should succeed");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesSavedraft as i32);
    let request = im_protocol::protocol::MessagesSaveDraftRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.saveDraft clear request");
    assert!(request.message.is_empty());
    assert!(request.media.is_none());
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChannel(value)) if value.channel_id == 3302
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_draft_serializes_get_peer_dialogs_and_maps_dialog_draft() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetpeerdialogs as i32,
        MessagesGetPeerDialogsResponse {
            result: Some(MessagesPeerDialogs {
                kind: Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(
                    MessagesPeerDialogsCtor {
                        dialogs: vec![Dialog {
                            kind: Some(dialog::Kind::Dialog(DialogCtor {
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 3301,
                                        app_id: None,
                                    })),
                                }),
                                draft: Some(DraftMessage {
                                    kind: Some(draft_message::Kind::DraftMessage(
                                        DraftMessageCtor {
                                            no_webpage: Some(true),
                                            message: "draft from server".to_string(),
                                            media: Some(sample_input_media()),
                                            date: 1_700_100_001,
                                            ..Default::default()
                                        },
                                    )),
                                }),
                                ..Default::default()
                            })),
                        }],
                        messages: Vec::new(),
                        chats: Vec::new(),
                        users: Vec::new(),
                        state: None,
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("get_draft", rpc_impl);

    let draft = api
        .get_draft(PEER_TYPE_USER, 3301)
        .await
        .expect("get draft should succeed")
        .expect("draft should exist");
    assert_eq!(draft.message, "draft from server");
    assert_eq!(draft.date, 1_700_100_001);
    assert!(draft.has_media);
    assert!(draft.no_webpage);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesGetpeerdialogs as i32);
    let request = MessagesGetPeerDialogsRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.getPeerDialogs request");
    assert_eq!(request.peers.len(), 1);
    let dialog_peer: &InputDialogPeer = request.peers.first().expect("dialog peer should exist");
    match dialog_peer.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(InputDialogPeerCtor {
            peer: Some(peer),
        })) => {
            assert!(matches!(
                peer.kind.as_ref(),
                Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 3301
            ));
        }
        _ => panic!("unexpected input_dialog_peer payload"),
    }

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn draft_management_methods_serialize_requests() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetalldrafts as i32,
        im_protocol::protocol::MessagesGetAllDraftsResponse {
            result: Some(UkUpdates {
                kind: Some(uk_updates::Kind::UpdatesTooLong(
                    im_protocol::protocol::UpdatesTooLongCtor {},
                )),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesClearalldrafts as i32,
        im_protocol::protocol::MessagesClearAllDraftsResponse { result: true }.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("draft_management", rpc_impl);

    let updates = api.get_all_drafts().await.expect("get all drafts");
    assert!(matches!(
        updates.kind.as_ref(),
        Some(uk_updates::Kind::UpdatesTooLong(_))
    ));
    api.clear_all_drafts()
        .await
        .expect("clear all drafts should succeed");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesGetalldrafts as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiMessagesClearalldrafts as i32);
    let _get_req =
        im_protocol::protocol::MessagesGetAllDraftsRequest::decode(calls[0].1.as_slice())
            .expect("decode messages.getAllDrafts request");
    let _clear_req =
        im_protocol::protocol::MessagesClearAllDraftsRequest::decode(calls[1].1.as_slice())
            .expect("decode messages.clearAllDrafts request");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_messages_backward_returns_local_only_when_no_holes() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("history_backward_local_only", rpc_impl);

    storage
        .upsert_messages(&[sample_local_message(
            PEER_TYPE_CHAT,
            7101,
            99,
            "local cached message",
        )])
        .await
        .expect("seed local message");

    let messages = api
        .get_messages_backward(PEER_TYPE_CHAT, 7101, 120, 20)
        .await
        .expect("load backward messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].message_id, 99);
    assert_eq!(rpc_impl.call_count(), 0, "no hole should avoid rpc request");
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot::default()
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_local_messages_backward_never_fetches_remote_for_holes() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("history_backward_local_read_only", rpc_impl);

    storage
        .create_first_holes(PEER_TYPE_CHAT, 7151, 150)
        .await
        .expect("create holes");
    storage
        .upsert_messages(&[sample_local_message(
            PEER_TYPE_CHAT,
            7151,
            99,
            "local cached message",
        )])
        .await
        .expect("seed local message");

    let messages = api
        .get_local_messages_backward(PEER_TYPE_CHAT, 7151, i64::MAX, 20)
        .await
        .expect("load local backward messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].message_id, 99);
    assert_eq!(
        rpc_impl.call_count(),
        0,
        "local-only history must not call messages.getHistory"
    );
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot::default()
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_messages_backward_fetches_remote_when_hole_overlaps() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = im_protocol::protocol::MessagesGetHistoryResponse {
        result: Some(im_protocol::protocol::MessagesMessages {
            kind: Some(
                im_protocol::protocol::messages_messages::Kind::MessagesMessages(
                    im_protocol::protocol::MessagesMessagesCtor {
                        messages: vec![im_protocol::protocol::UkMessage {
                            kind: Some(im_protocol::protocol::uk_message::Kind::Message(
                                im_protocol::protocol::MessageCtor {
                                    id: 100,
                                    peer_id: Some(Peer {
                                        kind: Some(peer::Kind::PeerChat(
                                            im_protocol::protocol::PeerChatCtor {
                                                chat_id: 7201,
                                                app_id: None,
                                            },
                                        )),
                                    }),
                                    from_id: Some(Peer {
                                        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                            user_id: 42,
                                            app_id: None,
                                        })),
                                    }),
                                    date: 1_700_100_100,
                                    message: "from server".to_string(),
                                    ..Default::default()
                                },
                            )),
                        }],
                        topics: Vec::new(),
                        chats: Vec::new(),
                        users: Vec::new(),
                    },
                ),
            ),
        }),
        ..Default::default()
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGethistory as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("history_backward_remote", rpc_impl);

    storage
        .create_first_holes(PEER_TYPE_CHAT, 7201, 150)
        .await
        .expect("create holes");

    let messages = api
        .get_messages_backward(PEER_TYPE_CHAT, 7201, 110, 20)
        .await
        .expect("load backward messages");
    assert!(
        messages.iter().any(|message| message.message_id == 100),
        "remote message should be persisted and returned"
    );

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesGethistory as i32);
    let request = im_protocol::protocol::MessagesGetHistoryRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.getHistory");
    assert_eq!(request.offset_id, 110);
    assert_eq!(request.limit, 20);
    assert_eq!(request.max_id, 0);
    assert_eq!(request.min_id, 0);
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChat(value)) if value.chat_id == 7201
    ));

    let holes = storage
        .get_holes(PEER_TYPE_CHAT, 7201)
        .await
        .expect("get holes");
    assert!(
        holes
            .iter()
            .all(|hole| !(hole.hole_start <= 100 && hole.hole_end >= 100)),
        "loaded message id should be removed from hole range"
    );
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot {
            hole_open_total: 0,
            hole_hit_total: 1,
            hole_close_total: 1,
            history_fetch_total: 1,
        }
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn concurrent_same_history_hole_fetch_is_deduped() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = im_protocol::protocol::MessagesGetHistoryResponse {
        result: Some(im_protocol::protocol::MessagesMessages {
            kind: Some(
                im_protocol::protocol::messages_messages::Kind::MessagesMessages(
                    im_protocol::protocol::MessagesMessagesCtor {
                        messages: vec![im_protocol::protocol::UkMessage {
                            kind: Some(im_protocol::protocol::uk_message::Kind::Message(
                                im_protocol::protocol::MessageCtor {
                                    id: 100,
                                    peer_id: Some(Peer {
                                        kind: Some(peer::Kind::PeerChat(
                                            im_protocol::protocol::PeerChatCtor {
                                                chat_id: 7251,
                                                app_id: None,
                                            },
                                        )),
                                    }),
                                    from_id: Some(Peer {
                                        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                            user_id: 42,
                                            app_id: None,
                                        })),
                                    }),
                                    date: 1_700_100_100,
                                    message: "from deduped server fetch".to_string(),
                                    ..Default::default()
                                },
                            )),
                        }],
                        topics: Vec::new(),
                        chats: Vec::new(),
                        users: Vec::new(),
                    },
                ),
            ),
        }),
        ..Default::default()
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGethistory as i32,
        response.encode_to_vec(),
    );
    let response_gate = Arc::new(tokio::sync::Notify::new());
    rpc_impl.block_next_response_until(response_gate.clone());
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("history_backward_dedup", rpc_impl);
    let api = Arc::new(api);

    storage
        .create_first_holes(PEER_TYPE_CHAT, 7251, 150)
        .await
        .expect("create holes");

    let first = api.get_messages_backward(PEER_TYPE_CHAT, 7251, 110, 20);
    let second = api.get_messages_backward(PEER_TYPE_CHAT, 7251, 110, 20);
    let third = api.get_messages_backward(PEER_TYPE_CHAT, 7251, 110, 20);
    let releaser = {
        let rpc_impl = rpc_impl.clone();
        let response_gate = response_gate.clone();
        async move {
            while rpc_impl.call_count() == 0 {
                tokio::task::yield_now().await;
            }
            tokio::task::yield_now().await;
            assert_eq!(
                rpc_impl.call_count(),
                1,
                "same in-flight hole range must share one history RPC",
            );
            response_gate.notify_waiters();
        }
    };

    let (first_result, second_result, third_result, _) =
        futures::join!(first, second, third, releaser);
    for result in [first_result, second_result, third_result] {
        let messages = result.expect("history load should succeed");
        assert!(
            messages.iter().any(|message| message.message_id == 100),
            "deduped caller should read the message persisted by the owner fetch",
        );
    }
    assert_eq!(
        rpc_impl.call_count(),
        1,
        "concurrent duplicate history loads must not send extra RPCs",
    );
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot {
            hole_open_total: 0,
            hole_hit_total: 3,
            hole_close_total: 1,
            history_fetch_total: 1,
        },
        "all callers record hole hits, but only owner records one remote fetch and one close",
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_messages_forward_and_around_serialize_history_requests() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let empty_history_response = im_protocol::protocol::MessagesGetHistoryResponse {
        result: Some(im_protocol::protocol::MessagesMessages {
            kind: Some(
                im_protocol::protocol::messages_messages::Kind::MessagesMessagesNotModified(
                    im_protocol::protocol::MessagesMessagesNotModifiedCtor { count: 0 },
                ),
            ),
        }),
        ..Default::default()
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGethistory as i32,
        empty_history_response.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGethistory as i32,
        empty_history_response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("history_forward_around", rpc_impl);

    storage
        .create_first_holes(PEER_TYPE_CHAT, 7301, 200)
        .await
        .expect("create holes");

    let _forward = api
        .get_messages_forward(PEER_TYPE_CHAT, 7301, 120, 15)
        .await
        .expect("forward history");
    let _around = api
        .get_messages_around(PEER_TYPE_CHAT, 7301, 140, 20)
        .await
        .expect("around history");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesGethistory as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiMessagesGethistory as i32);

    let forward_req =
        im_protocol::protocol::MessagesGetHistoryRequest::decode(calls[0].1.as_slice())
            .expect("decode forward messages.getHistory");
    assert_eq!(forward_req.min_id, 120);
    assert_eq!(forward_req.offset_id, 0);
    assert_eq!(forward_req.limit, 15);

    let around_req =
        im_protocol::protocol::MessagesGetHistoryRequest::decode(calls[1].1.as_slice())
            .expect("decode around messages.getHistory");
    assert_eq!(around_req.offset_id, 140);
    assert_eq!(around_req.limit, 20);
    assert_eq!(around_req.add_offset, -10);
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot {
            hole_open_total: 0,
            hole_hit_total: 2,
            hole_close_total: 2,
            history_fetch_total: 2,
        }
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn trigger_updates_sync_once_persists_difference_and_closes_hole() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUpdatesGetdifference as i32,
        encode_difference_response_with_user_message(
            9101,
            41,
            "sdk api diff recovery",
            51,
            5,
            333,
            21,
        ),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("trigger_updates_sync_once_hole", rpc_impl);

    storage
        .create_first_holes(PEER_TYPE_USER, 9101, 91)
        .await
        .expect("seed offline history hole");
    let holes_before = storage
        .get_holes(PEER_TYPE_USER, 9101)
        .await
        .expect("load seeded offline holes");
    assert_eq!(
        holes_before
            .iter()
            .map(|hole| (hole.hole_start, hole.hole_end))
            .collect::<Vec<_>>(),
        vec![(1, 90)]
    );

    api.trigger_updates_sync_once()
        .await
        .expect("sdk api trigger should apply difference");

    assert!(storage
        .message_exists(PEER_TYPE_USER, 9101, 41)
        .await
        .expect("difference message should be persisted"));
    let messages = storage
        .get_messages_around(PEER_TYPE_USER, 9101, 41, 1)
        .await
        .expect("load recovered message");
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].message_text.as_deref(),
        Some("sdk api diff recovery")
    );

    let holes_after = storage
        .get_holes(PEER_TYPE_USER, 9101)
        .await
        .expect("load holes after sdk api difference");
    assert_eq!(
        holes_after
            .iter()
            .map(|hole| (hole.hole_start, hole.hole_end))
            .collect::<Vec<_>>(),
        vec![(1, 40), (42, 90)],
        "SdkApi-triggered difference recovery should close the recovered message id"
    );
    assert_eq!(rpc_impl.call_count(), 1);
    assert_eq!(
        rpc_impl.calls_snapshot()[0].0,
        ApiMethodId::ApiUpdatesGetdifference as i32
    );
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot {
            hole_open_total: 0,
            hole_hit_total: 0,
            hole_close_total: 1,
            history_fetch_total: 0,
        },
        "difference-applied messages should count as SDK hole close metrics"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn ensure_dialog_holes_initialized_records_open_metric_once() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, _) = build_runtime_api_with_rpc("dialog_holes_metrics", rpc_impl);

    api.ensure_dialog_holes_initialized(PEER_TYPE_CHAT, 7351, 150)
        .await
        .expect("initialize dialog holes");
    api.ensure_dialog_holes_initialized(PEER_TYPE_CHAT, 7351, 150)
        .await
        .expect("second initialization should be idempotent");

    let holes = storage
        .get_holes(PEER_TYPE_CHAT, 7351)
        .await
        .expect("get initialized holes");
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].hole_start, 1);
    assert_eq!(holes[0].hole_end, 149);
    assert_eq!(
        api.hole_metrics_snapshot(),
        SdkHoleMetricsSnapshot {
            hole_open_total: 1,
            hole_hit_total: 0,
            hole_close_total: 0,
            history_fetch_total: 0,
        }
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn create_chat_serializes_request_and_maps_response_chat() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = MessagesCreateChatResponse {
        conversation: None,
        replayed: None,
        result: Some(MessagesInvitedUsers {
            kind: Some(messages_invited_users::Kind::MessagesInvitedUsers(
                MessagesInvitedUsersCtor {
                    updates: Some(UkUpdates {
                        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                            updates: Vec::new(),
                            users: Vec::new(),
                            chats: vec![im_protocol::protocol::Chat {
                                kind: Some(chat::Kind::Chat(ChatCtor {
                                    id: 6101,
                                    title: "Core Team".to_string(),
                                    participants_count: 3,
                                    date: 1_700_000_123,
                                    version: 1,
                                    creator: Some(true),
                                    ..Default::default()
                                })),
                            }],
                            date: 1_700_000_123,
                            seq: 1,
                        })),
                    }),
                    missing_invitees: Vec::new(),
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesCreatechat as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("create_chat", rpc_impl);

    let chat = api
        .create_chat("Core Team", &[2001, 2002])
        .await
        .expect("create chat");
    assert_eq!(chat.chat_id, 6101);
    assert_eq!(chat.title, "Core Team");
    assert_eq!(chat.participants_count, 3);
    assert!(chat.is_creator);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesCreatechat as i32);
    let request =
        MessagesCreateChatRequest::decode(calls[0].1.as_slice()).expect("decode createChat");
    assert_eq!(request.title, "Core Team");
    let user_ids: Vec<i64> = request
        .users
        .iter()
        .filter_map(|user| match user.kind.as_ref() {
            Some(input_user::Kind::InputUser(value)) => Some(value.user_id),
            _ => None,
        })
        .collect();
    assert_eq!(user_ids, vec![2001, 2002]);

    let exists = storage
        .chat_exists(PEER_TYPE_CHAT, 6101)
        .await
        .expect("query chat exists");
    assert!(exists, "create_chat should persist local chat");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn create_channel_serializes_request_and_maps_response_channel() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = ChannelsCreateChannelResponse {
        result: Some(UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: Vec::new(),
                users: Vec::new(),
                chats: vec![im_protocol::protocol::Chat {
                    kind: Some(chat::Kind::Channel(ChannelCtor {
                        id: 7101,
                        access_hash: Some(7777001),
                        title: "Announcements".to_string(),
                        date: 1_700_000_234,
                        broadcast: Some(true),
                        creator: Some(true),
                        participants_count: Some(22),
                        ..Default::default()
                    })),
                }],
                date: 1_700_000_234,
                seq: 1,
            })),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsCreatechannel as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("create_channel", rpc_impl);

    let channel = api
        .create_channel("Announcements", "Public updates", false)
        .await
        .expect("create channel");
    assert_eq!(channel.channel_id, 7101);
    assert_eq!(channel.access_hash, 7777001);
    assert_eq!(channel.title, "Announcements");
    assert!(channel.is_broadcast);
    assert!(!channel.is_megagroup);
    assert!(channel.is_creator);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiChannelsCreatechannel as i32);
    let request = ChannelsCreateChannelRequest::decode(calls[0].1.as_slice())
        .expect("decode channels.createChannel");
    assert_eq!(request.title, "Announcements");
    assert_eq!(request.about, "Public updates");
    assert_eq!(request.broadcast, Some(true));
    assert_eq!(request.megagroup, None);

    let exists = storage
        .chat_exists(PEER_TYPE_CHANNEL, 7101)
        .await
        .expect("query channel exists");
    assert!(exists, "create_channel should persist local channel");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn group_management_methods_serialize_requests_and_parse_members() {
    let rpc_impl = Arc::new(MockRpcTransport::success());

    let updates_payload = UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesTooLong(
            im_protocol::protocol::UpdatesTooLongCtor {},
        )),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesEditchattitle as i32,
        MessagesEditChatTitleResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesEditchatphoto as i32,
        MessagesEditChatPhotoResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesAddchatuser as i32,
        MessagesAddChatUserResponse {
            result: Some(MessagesInvitedUsers {
                kind: Some(messages_invited_users::Kind::MessagesInvitedUsers(
                    MessagesInvitedUsersCtor {
                        updates: Some(updates_payload.clone()),
                        missing_invitees: Vec::new(),
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesDeletechatuser as i32,
        MessagesDeleteChatUserResponse {
            result: Some(updates_payload.clone()),
            ..Default::default()
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesDeletechatuser as i32,
        MessagesDeleteChatUserResponse {
            result: Some(updates_payload.clone()),
            ..Default::default()
        }
        .encode_to_vec(),
    );

    let full_chat_response = MessagesGetFullChatResponse {
        revision: None,
        member_revision: None,
        result: Some(MessagesChatFull {
            kind: Some(messages_chat_full::Kind::MessagesChatFull(
                MessagesChatFullCtor {
                    full_chat: Some(ChatFull {
                        kind: Some(chat_full::Kind::ChatFull(ChatFullCtor {
                            id: 6601,
                            about: "Core team".to_string(),
                            participants: Some(ChatParticipants {
                                kind: Some(chat_participants::Kind::ChatParticipants(
                                    ChatParticipantsCtor {
                                        chat_id: 6601,
                                        participants: vec![
                                            ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipant(
                                                        ChatParticipantCtor {
                                                            user_id: 101,
                                                            inviter_id: 100,
                                                            date: 1_700_005_000,
                                                        },
                                                    ),
                                                ),
                                            },
                                            ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipantCreator(
                                                        ChatParticipantCreatorCtor { user_id: 102 },
                                                    ),
                                                ),
                                            },
                                            ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipantAdmin(
                                                        ChatParticipantAdminCtor {
                                                            user_id: 103,
                                                            inviter_id: 100,
                                                            date: 1_700_005_001,
                                                        },
                                                    ),
                                                ),
                                            },
                                        ],
                                        version: 1,
                                    },
                                )),
                            }),
                            notify_settings: Some(PeerNotifySettings { kind: None }),
                            ..Default::default()
                        })),
                    }),
                    chats: vec![im_protocol::protocol::Chat {
                        kind: Some(chat::Kind::Chat(ChatCtor {
                            id: 6601,
                            title: "Core Team".to_string(),
                            participants_count: 3,
                            date: 1_700_005_000,
                            version: 1,
                            ..Default::default()
                        })),
                    }],
                    users: vec![
                        User {
                            kind: Some(user::Kind::User(UserCtor {
                                id: 101,
                                first_name: Some("A".to_string()),
                                ..Default::default()
                            })),
                        },
                        User {
                            kind: Some(user::Kind::User(UserCtor {
                                id: 102,
                                first_name: Some("B".to_string()),
                                ..Default::default()
                            })),
                        },
                        User {
                            kind: Some(user::Kind::User(UserCtor {
                                id: 103,
                                first_name: Some("C".to_string()),
                                ..Default::default()
                            })),
                        },
                    ],
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetfullchat as i32,
        full_chat_response.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetfullchat as i32,
        full_chat_response.encode_to_vec(),
    );

    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("group_management_methods", rpc_impl);

    api.edit_chat_title(6601, "Core Team V2")
        .await
        .expect("edit chat title");
    api.edit_chat_photo(
        6601,
        InputChatPhoto {
            kind: Some(
                im_protocol::protocol::input_chat_photo::Kind::InputChatPhotoEmpty(
                    InputChatPhotoEmptyCtor {},
                ),
            ),
        },
    )
    .await
    .expect("edit chat photo");
    api.add_chat_user(6601, 204).await.expect("add chat user");
    api.delete_chat_user(6601, 204)
        .await
        .expect("delete chat user");
    api.leave_chat(6601).await.expect("leave chat");

    let full_chat = api.get_full_chat(6601).await.expect("get full chat");
    assert!(matches!(
        full_chat.kind.as_ref(),
        Some(chat_full::Kind::ChatFull(_))
    ));

    let members = api.get_chat_members(6601).await.expect("get chat members");
    assert_eq!(members.len(), 3);
    assert_eq!(members[0].user_id, 101);
    assert_eq!(members[0].role, SdkChatMemberRole::Member);
    assert_eq!(members[1].role, SdkChatMemberRole::Creator);
    assert_eq!(members[2].role, SdkChatMemberRole::Admin);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 7);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesEditchattitle as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiMessagesEditchatphoto as i32);
    assert_eq!(calls[2].0, ApiMethodId::ApiMessagesAddchatuser as i32);
    assert_eq!(calls[3].0, ApiMethodId::ApiMessagesDeletechatuser as i32);
    assert_eq!(calls[4].0, ApiMethodId::ApiMessagesDeletechatuser as i32);
    assert_eq!(calls[5].0, ApiMethodId::ApiMessagesGetfullchat as i32);
    assert_eq!(calls[6].0, ApiMethodId::ApiMessagesGetfullchat as i32);

    let edit_title_request = MessagesEditChatTitleRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.editChatTitle request");
    assert_eq!(edit_title_request.chat_id, 6601);
    assert_eq!(edit_title_request.title, "Core Team V2");

    let edit_photo_request = MessagesEditChatPhotoRequest::decode(calls[1].1.as_slice())
        .expect("decode messages.editChatPhoto request");
    assert_eq!(edit_photo_request.chat_id, 6601);
    assert!(matches!(
        edit_photo_request
            .photo
            .as_ref()
            .and_then(|photo| photo.kind.as_ref()),
        Some(im_protocol::protocol::input_chat_photo::Kind::InputChatPhotoEmpty(_))
    ));

    let add_user_request = MessagesAddChatUserRequest::decode(calls[2].1.as_slice())
        .expect("decode messages.addChatUser request");
    assert_eq!(add_user_request.chat_id, 6601);
    assert_eq!(add_user_request.fwd_limit, 0);
    assert!(matches!(
        add_user_request
            .user_id
            .as_ref()
            .and_then(|user| user.kind.as_ref()),
        Some(input_user::Kind::InputUser(value)) if value.user_id == 204
    ));

    let delete_user_request = MessagesDeleteChatUserRequest::decode(calls[3].1.as_slice())
        .expect("decode messages.deleteChatUser request");
    assert_eq!(delete_user_request.chat_id, 6601);
    assert!(matches!(
        delete_user_request
            .user_id
            .as_ref()
            .and_then(|user| user.kind.as_ref()),
        Some(input_user::Kind::InputUser(value)) if value.user_id == 204
    ));

    let leave_request = MessagesDeleteChatUserRequest::decode(calls[4].1.as_slice())
        .expect("decode messages.deleteChatUser leave request");
    assert_eq!(leave_request.chat_id, 6601);
    assert!(matches!(
        leave_request
            .user_id
            .as_ref()
            .and_then(|user| user.kind.as_ref()),
        Some(input_user::Kind::InputUserSelf(_))
    ));

    let full_chat_request = MessagesGetFullChatRequest::decode(calls[5].1.as_slice())
        .expect("decode messages.getFullChat request");
    assert_eq!(full_chat_request.chat_id, 6601);

    let full_chat_members_request = MessagesGetFullChatRequest::decode(calls[6].1.as_slice())
        .expect("decode messages.getFullChat request for members");
    assert_eq!(full_chat_members_request.chat_id, 6601);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn channel_management_methods_serialize_requests_and_parse_members() {
    let rpc_impl = Arc::new(MockRpcTransport::success());

    let updates_payload = UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesTooLong(
            im_protocol::protocol::UpdatesTooLongCtor {},
        )),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsEdittitle as i32,
        ChannelsEditTitleResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesEditchatabout as i32,
        MessagesEditChatAboutResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsJoinchannel as i32,
        ChannelsJoinChannelResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsLeavechannel as i32,
        ChannelsLeaveChannelResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsGetfullchannel as i32,
        ChannelsGetFullChannelResponse {
            result: Some(MessagesChatFull {
                kind: Some(messages_chat_full::Kind::MessagesChatFull(
                    MessagesChatFullCtor {
                        full_chat: Some(ChatFull {
                            kind: Some(chat_full::Kind::ChannelFull(ChannelFullCtor {
                                id: 8801,
                                about: "Announcements channel".to_string(),
                                pts: 10,
                                ..Default::default()
                            })),
                        }),
                        chats: vec![im_protocol::protocol::Chat {
                            kind: Some(chat::Kind::Channel(ChannelCtor {
                                id: 8801,
                                title: "Announcements".to_string(),
                                date: 1_700_006_000,
                                broadcast: Some(true),
                                ..Default::default()
                            })),
                        }],
                        users: vec![],
                    },
                )),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsGetparticipants as i32,
        ChannelsGetParticipantsResponse {
            result: Some(im_protocol::protocol::ChannelsChannelParticipants {
                kind: Some(
                    channels_channel_participants::Kind::ChannelsChannelParticipants(
                        im_protocol::protocol::ChannelsChannelParticipantsCtor {
                            count: 2,
                            participants: vec![
                                ChannelParticipant {
                                    kind: Some(channel_participant::Kind::ChannelParticipantAdmin(
                                        ChannelParticipantAdminCtor {
                                            can_edit: Some(true),
                                            self_: Some(false),
                                            user_id: 201,
                                            inviter_id: Some(200),
                                            promoted_by: 900,
                                            date: 1_700_006_001,
                                            admin_rights: Some(ChatAdminRights {
                                                kind: Some(
                                                    chat_admin_rights::Kind::ChatAdminRights(
                                                        ChatAdminRightsCtor {
                                                            invite_users: Some(true),
                                                            ..Default::default()
                                                        },
                                                    ),
                                                ),
                                            }),
                                            rank: Some("mod".to_string()),
                                        },
                                    )),
                                },
                                ChannelParticipant {
                                    kind: Some(
                                        channel_participant::Kind::ChannelParticipantBanned(
                                            ChannelParticipantBannedCtor {
                                                left: Some(true),
                                                peer: Some(Peer {
                                                    kind: Some(peer::Kind::PeerUser(
                                                        PeerUserCtor {
                                                            user_id: 202,
                                                            app_id: None,
                                                        },
                                                    )),
                                                }),
                                                kicked_by: 900,
                                                date: 1_700_006_002,
                                                banned_rights: Some(ChatBannedRights {
                                                    kind: Some(
                                                        chat_banned_rights::Kind::ChatBannedRights(
                                                            ChatBannedRightsCtor {
                                                                until_date: 0,
                                                                send_plain: Some(true),
                                                                ..Default::default()
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                },
                            ],
                            chats: vec![],
                            users: vec![],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsEditadmin as i32,
        ChannelsEditAdminResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsEditbanned as i32,
        ChannelsEditBannedResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsToggleslowmode as i32,
        ChannelsToggleSlowModeResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );

    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("channel_management_methods", rpc_impl);

    api.edit_channel_title(8801, "Announcements V2")
        .await
        .expect("edit channel title");
    api.edit_channel_about(8801, "Official updates")
        .await
        .expect("edit channel about");
    api.join_channel(8801).await.expect("join channel");
    api.leave_channel(8801).await.expect("leave channel");

    let full_channel = api.get_full_channel(8801).await.expect("get full channel");
    assert!(matches!(
        full_channel.kind.as_ref(),
        Some(chat_full::Kind::ChannelFull(_))
    ));

    let members = api
        .get_channel_members(
            8801,
            SdkChannelMembersFilter::Search("alice".to_string()),
            5,
            30,
        )
        .await
        .expect("get channel members");
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].role, SdkChannelMemberRole::Admin);
    assert_eq!(members[0].user_id, Some(201));
    assert_eq!(members[1].role, SdkChannelMemberRole::Banned);
    assert_eq!(members[1].user_id, Some(202));
    assert!(members[1].is_left);

    api.edit_admin(
        8801,
        201,
        ChatAdminRights {
            kind: Some(chat_admin_rights::Kind::ChatAdminRights(
                ChatAdminRightsCtor {
                    invite_users: Some(true),
                    ..Default::default()
                },
            )),
        },
        "moderator",
    )
    .await
    .expect("edit admin");

    api.edit_banned(
        8801,
        202,
        ChatBannedRights {
            kind: Some(chat_banned_rights::Kind::ChatBannedRights(
                ChatBannedRightsCtor {
                    until_date: 0,
                    send_plain: Some(true),
                    ..Default::default()
                },
            )),
        },
    )
    .await
    .expect("edit banned");
    api.toggle_slow_mode(8801, 60)
        .await
        .expect("toggle slow mode");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 9);
    assert_eq!(calls[0].0, ApiMethodId::ApiChannelsEdittitle as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiMessagesEditchatabout as i32);
    assert_eq!(calls[2].0, ApiMethodId::ApiChannelsJoinchannel as i32);
    assert_eq!(calls[3].0, ApiMethodId::ApiChannelsLeavechannel as i32);
    assert_eq!(calls[4].0, ApiMethodId::ApiChannelsGetfullchannel as i32);
    assert_eq!(calls[5].0, ApiMethodId::ApiChannelsGetparticipants as i32);
    assert_eq!(calls[6].0, ApiMethodId::ApiChannelsEditadmin as i32);
    assert_eq!(calls[7].0, ApiMethodId::ApiChannelsEditbanned as i32);
    assert_eq!(calls[8].0, ApiMethodId::ApiChannelsToggleslowmode as i32);

    let edit_title_request = ChannelsEditTitleRequest::decode(calls[0].1.as_slice())
        .expect("decode channels.editTitle request");
    assert_eq!(edit_title_request.title, "Announcements V2");
    assert!(matches!(
        edit_title_request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 8801
    ));

    let edit_about_request = MessagesEditChatAboutRequest::decode(calls[1].1.as_slice())
        .expect("decode messages.editChatAbout request");
    assert_eq!(edit_about_request.about, "Official updates");
    assert!(matches!(
        edit_about_request
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChannel(value)) if value.channel_id == 8801
    ));

    let join_request = ChannelsJoinChannelRequest::decode(calls[2].1.as_slice())
        .expect("decode channels.joinChannel request");
    assert!(matches!(
        join_request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 8801
    ));

    let leave_request = ChannelsLeaveChannelRequest::decode(calls[3].1.as_slice())
        .expect("decode channels.leaveChannel request");
    assert!(matches!(
        leave_request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 8801
    ));

    let full_request = ChannelsGetFullChannelRequest::decode(calls[4].1.as_slice())
        .expect("decode channels.getFullChannel request");
    assert!(matches!(
        full_request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 8801
    ));

    let members_request = ChannelsGetParticipantsRequest::decode(calls[5].1.as_slice())
        .expect("decode channels.getParticipants request");
    assert_eq!(members_request.offset, 5);
    assert_eq!(members_request.limit, 30);
    assert!(matches!(
        members_request
            .filter
            .as_ref()
            .and_then(|filter| filter.kind.as_ref()),
        Some(
            channel_participants_filter::Kind::ChannelParticipantsSearch(value)
        ) if value.q == "alice"
    ));

    let edit_admin_request = ChannelsEditAdminRequest::decode(calls[6].1.as_slice())
        .expect("decode channels.editAdmin request");
    assert_eq!(edit_admin_request.rank, "moderator");
    assert!(matches!(
        edit_admin_request
            .user_id
            .as_ref()
            .and_then(|user| user.kind.as_ref()),
        Some(input_user::Kind::InputUser(value)) if value.user_id == 201
    ));
    assert!(edit_admin_request.admin_rights.is_some());

    let edit_banned_request = ChannelsEditBannedRequest::decode(calls[7].1.as_slice())
        .expect("decode channels.editBanned request");
    assert!(matches!(
        edit_banned_request
            .participant
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 202
    ));
    assert!(edit_banned_request.banned_rights.is_some());

    let slowmode_request = ChannelsToggleSlowModeRequest::decode(calls[8].1.as_slice())
        .expect("decode channels.toggleSlowMode request");
    assert_eq!(slowmode_request.seconds, 60);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn create_forum_topic_serializes_requests_and_maps_topic() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let create_response = MessagesCreateForumTopicResponse {
            result: Some(UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![UkUpdate {
                        kind: Some(uk_update::Kind::UpdateNewChannelMessage(
                            im_protocol::protocol::UpdateNewChannelMessageCtor {
                                message: Some(im_protocol::protocol::UkMessage {
                                    kind: Some(uk_message::Kind::MessageService(
                                        im_protocol::protocol::MessageServiceCtor {
                                            id: 9501,
                                            peer_id: Some(Peer {
                                                kind: Some(peer::Kind::PeerChannel(
                                                    im_protocol::protocol::PeerChannelCtor {
                                                        channel_id: 8801,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            date: 1_700_000_410,
                                            action: Some(im_protocol::protocol::MessageAction {
                                                kind: Some(
                                                    im_protocol::protocol::message_action::Kind::MessageActionTopicCreate(
                                                        im_protocol::protocol::MessageActionTopicCreateCtor {
                                                            title_missing: None,
                                                            title: "Roadmap".to_string(),
                                                            icon_color: 0x00ff00,
                                                            icon_emoji_id: Some(998877),
                                                        },
                                                    ),
                                                ),
                                            }),
                                            ..Default::default()
                                        },
                                    )),
                                }),
                                pts: 120,
                                pts_count: 1,
                            },
                        )),
                    }],
                    users: Vec::new(),
                    chats: Vec::new(),
                    date: 1_700_000_410,
                    seq: 1,
                })),
            }),
        };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesCreateforumtopic as i32,
        create_response.encode_to_vec(),
    );

    let by_id_response = MessagesGetForumTopicsByIdResponse {
        result: Some(MessagesForumTopics {
            kind: Some(messages_forum_topics::Kind::MessagesForumTopics(
                im_protocol::protocol::MessagesForumTopicsCtor {
                    order_by_create_date: None,
                    count: 1,
                    topics: vec![im_protocol::protocol::ForumTopic {
                        kind: Some(forum_topic::Kind::ForumTopic(
                            im_protocol::protocol::ForumTopicCtor {
                                my: Some(true),
                                closed: Some(false),
                                pinned: Some(true),
                                short: None,
                                hidden: Some(false),
                                title_missing: None,
                                id: 9501,
                                date: 1_700_000_411,
                                peer: Some(Peer {
                                    kind: Some(peer::Kind::PeerChannel(
                                        im_protocol::protocol::PeerChannelCtor {
                                            channel_id: 8801,
                                            app_id: None,
                                        },
                                    )),
                                }),
                                title: "Roadmap".to_string(),
                                icon_color: 0x00ff00,
                                icon_emoji_id: Some(998877),
                                top_message: 9501,
                                read_inbox_max_id: 9400,
                                read_outbox_max_id: 9501,
                                unread_count: 5,
                                unread_mentions_count: 1,
                                unread_reactions_count: 2,
                                from_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 42,
                                        app_id: None,
                                    })),
                                }),
                                notify_settings: Some(PeerNotifySettings { kind: None }),
                                draft: None,
                            },
                        )),
                    }],
                    messages: Vec::new(),
                    chats: Vec::new(),
                    users: Vec::new(),
                    pts: 120,
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetforumtopicsbyid as i32,
        by_id_response.encode_to_vec(),
    );

    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("create_forum_topic", rpc_impl);

    let topic = api
        .create_forum_topic(8801, "Roadmap", Some(0x00ff00), Some(998877))
        .await
        .expect("create forum topic");
    assert_eq!(topic.channel_id, 8801);
    assert_eq!(topic.topic_id, 9501);
    assert_eq!(topic.title, "Roadmap");
    assert_eq!(topic.icon_color, Some(0x00ff00));
    assert_eq!(topic.icon_emoji_id, Some(998877));
    assert!(topic.is_pinned);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesCreateforumtopic as i32);
    let create_request = MessagesCreateForumTopicRequest::decode(calls[0].1.as_slice())
        .expect("decode messages.createForumTopic request");
    assert_eq!(create_request.title, "Roadmap");
    assert_eq!(create_request.icon_color, Some(0x00ff00));
    assert_eq!(create_request.icon_emoji_id, Some(998877));
    assert!(matches!(
        create_request
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChannel(value)) if value.channel_id == 8801
    ));

    assert_eq!(
        calls[1].0,
        ApiMethodId::ApiMessagesGetforumtopicsbyid as i32
    );
    let by_id_request = MessagesGetForumTopicsByIdRequest::decode(calls[1].1.as_slice())
        .expect("decode messages.getForumTopicsByID request");
    assert_eq!(by_id_request.topics, vec![9501]);
    assert!(matches!(
        by_id_request
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChannel(value)) if value.channel_id == 8801
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn forum_topic_management_methods_serialize_requests() {
    let rpc_impl = Arc::new(MockRpcTransport::success());

    let updates_payload = UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesTooLong(
            im_protocol::protocol::UpdatesTooLongCtor {},
        )),
    };
    let edit_response = MessagesEditForumTopicResponse {
        result: Some(updates_payload.clone()),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesEditforumtopic as i32,
        edit_response.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesEditforumtopic as i32,
        edit_response.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesEditforumtopic as i32,
        edit_response.encode_to_vec(),
    );

    let pin_response = MessagesUpdatePinnedForumTopicResponse {
        result: Some(updates_payload.clone()),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32,
        pin_response.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32,
        pin_response.encode_to_vec(),
    );

    let forum_topics_payload = MessagesForumTopics {
        kind: Some(messages_forum_topics::Kind::MessagesForumTopics(
            im_protocol::protocol::MessagesForumTopicsCtor {
                order_by_create_date: None,
                count: 1,
                topics: vec![im_protocol::protocol::ForumTopic {
                    kind: Some(forum_topic::Kind::ForumTopic(
                        im_protocol::protocol::ForumTopicCtor {
                            my: Some(false),
                            closed: Some(false),
                            pinned: Some(false),
                            short: None,
                            hidden: Some(false),
                            title_missing: None,
                            id: 9101,
                            date: 1_700_100_100,
                            peer: Some(Peer {
                                kind: Some(peer::Kind::PeerChannel(
                                    im_protocol::protocol::PeerChannelCtor {
                                        channel_id: 8801,
                                        app_id: None,
                                    },
                                )),
                            }),
                            title: "Weekly Sync".to_string(),
                            icon_color: 0x112233,
                            icon_emoji_id: Some(887766),
                            top_message: 9101,
                            read_inbox_max_id: 9000,
                            read_outbox_max_id: 9101,
                            unread_count: 3,
                            unread_mentions_count: 1,
                            unread_reactions_count: 1,
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 7,
                                    app_id: None,
                                })),
                            }),
                            notify_settings: Some(PeerNotifySettings { kind: None }),
                            draft: None,
                        },
                    )),
                }],
                messages: Vec::new(),
                chats: Vec::new(),
                users: Vec::new(),
                pts: 300,
            },
        )),
    };

    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetforumtopics as i32,
        MessagesGetForumTopicsResponse {
            result: Some(forum_topics_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetforumtopicsbyid as i32,
        MessagesGetForumTopicsByIdResponse {
            result: Some(forum_topics_payload.clone()),
        }
        .encode_to_vec(),
    );

    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesDeletetopichistory as i32,
        MessagesDeleteTopicHistoryResponse {
            result: Some(im_protocol::protocol::MessagesAffectedHistory {
                kind: Some(
                    im_protocol::protocol::messages_affected_history::Kind::MessagesAffectedHistory(
                        im_protocol::protocol::MessagesAffectedHistoryCtor {
                            pts: 301,
                            pts_count: 1,
                            offset: 0,
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );

    rpc_impl.enqueue_response(
        ApiMethodId::ApiChannelsToggleforum as i32,
        ChannelsToggleForumResponse {
            result: Some(updates_payload.clone()),
        }
        .encode_to_vec(),
    );

    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("forum_topic_management", rpc_impl);

    api.edit_forum_topic(
        8801,
        9101,
        Some("Weekly Sync V2"),
        Some(887767),
        Some(true),
        Some(false),
    )
    .await
    .expect("edit forum topic");
    api.close_forum_topic(8801, 9101)
        .await
        .expect("close forum topic");
    api.reopen_forum_topic(8801, 9101)
        .await
        .expect("reopen forum topic");
    api.pin_forum_topic(8801, 9101)
        .await
        .expect("pin forum topic");
    api.unpin_forum_topic(8801, 9101)
        .await
        .expect("unpin forum topic");

    let listed = api
        .get_forum_topics(8801, 10, 20)
        .await
        .expect("get forum topics");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].topic_id, 9101);

    let by_id = api
        .get_forum_topics_by_id(8801, &[9101])
        .await
        .expect("get forum topics by id");
    assert_eq!(by_id.len(), 1);
    assert_eq!(by_id[0].title, "Weekly Sync");

    api.delete_forum_topic_history(8801, 9101)
        .await
        .expect("delete forum topic history");
    api.toggle_forum(8801, true).await.expect("toggle forum");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 9);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesEditforumtopic as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiMessagesEditforumtopic as i32);
    assert_eq!(calls[2].0, ApiMethodId::ApiMessagesEditforumtopic as i32);
    assert_eq!(
        calls[3].0,
        ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32
    );
    assert_eq!(
        calls[4].0,
        ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32
    );
    assert_eq!(calls[5].0, ApiMethodId::ApiMessagesGetforumtopics as i32);
    assert_eq!(
        calls[6].0,
        ApiMethodId::ApiMessagesGetforumtopicsbyid as i32
    );
    assert_eq!(
        calls[7].0,
        ApiMethodId::ApiMessagesDeletetopichistory as i32
    );
    assert_eq!(calls[8].0, ApiMethodId::ApiChannelsToggleforum as i32);

    let edit_request = MessagesEditForumTopicRequest::decode(calls[0].1.as_slice())
        .expect("decode edit forum topic request");
    assert_eq!(edit_request.topic_id, 9101);
    assert_eq!(edit_request.title.as_deref(), Some("Weekly Sync V2"));
    assert_eq!(edit_request.icon_emoji_id, Some(887767));
    assert_eq!(edit_request.closed, Some(true));
    assert_eq!(edit_request.hidden, Some(false));

    let close_request = MessagesEditForumTopicRequest::decode(calls[1].1.as_slice())
        .expect("decode close forum topic request");
    assert_eq!(close_request.closed, Some(true));
    assert_eq!(close_request.title, None);

    let reopen_request = MessagesEditForumTopicRequest::decode(calls[2].1.as_slice())
        .expect("decode reopen forum topic request");
    assert_eq!(reopen_request.closed, Some(false));
    assert_eq!(reopen_request.title, None);

    let pin_request = MessagesUpdatePinnedForumTopicRequest::decode(calls[3].1.as_slice())
        .expect("decode pin forum topic request");
    assert_eq!(pin_request.topic_id, 9101);
    assert!(pin_request.pinned);

    let unpin_request = MessagesUpdatePinnedForumTopicRequest::decode(calls[4].1.as_slice())
        .expect("decode unpin forum topic request");
    assert_eq!(unpin_request.topic_id, 9101);
    assert!(!unpin_request.pinned);

    let list_request = MessagesGetForumTopicsRequest::decode(calls[5].1.as_slice())
        .expect("decode get forum topics request");
    assert_eq!(list_request.offset_topic, 10);
    assert_eq!(list_request.limit, 20);
    assert!(matches!(
        list_request
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChannel(value)) if value.channel_id == 8801
    ));

    let by_id_request = MessagesGetForumTopicsByIdRequest::decode(calls[6].1.as_slice())
        .expect("decode get forum topics by id request");
    assert_eq!(by_id_request.topics, vec![9101]);

    let delete_request = MessagesDeleteTopicHistoryRequest::decode(calls[7].1.as_slice())
        .expect("decode delete topic history request");
    assert_eq!(delete_request.top_msg_id, 9101);

    let toggle_request = ChannelsToggleForumRequest::decode(calls[8].1.as_slice())
        .expect("decode channels.toggleForum request");
    assert!(toggle_request.enabled);
    assert!(toggle_request.tabs);
    assert!(matches!(
        toggle_request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 8801
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn send_code_serializes_request_and_returns_phone_code_hash() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthSendCodeResponse {
        result: Some(AuthSentCode {
            kind: Some(auth_sent_code::Kind::AuthSentCode(AuthSentCodeCtor {
                phone_code_hash: "hash-123".to_string(),
                ..Default::default()
            })),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAuthSendcode as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("send_code", rpc_impl);

    let code_hash = api.send_code("+8613800000000").await.expect("send code");
    assert_eq!(code_hash, "hash-123");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAuthSendcode as i32);
    let request = AuthSendCodeRequest::decode(calls[0].1.as_slice()).expect("decode auth.sendCode");
    assert_eq!(request.phone_number, "+8613800000000");
    assert!(request.api_id > 0);
    assert!(!request.api_hash.trim().is_empty());

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn resend_code_serializes_request_and_returns_phone_code_hash() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthResendCodeResponse {
        result: Some(AuthSentCode {
            kind: Some(auth_sent_code::Kind::AuthSentCode(AuthSentCodeCtor {
                phone_code_hash: "hash-456".to_string(),
                ..Default::default()
            })),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAuthResendcode as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("resend_code", rpc_impl);

    let code_hash = api
        .resend_code("+8613800000000", "hash-123")
        .await
        .expect("resend code");
    assert_eq!(code_hash, "hash-456");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAuthResendcode as i32);
    let request =
        AuthResendCodeRequest::decode(calls[0].1.as_slice()).expect("decode auth.resendCode");
    assert_eq!(request.phone_number, "+8613800000000");
    assert_eq!(request.phone_code_hash, "hash-123");
    assert_eq!(request.reason, None);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn cancel_code_serializes_request_and_returns_result() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthCancelCodeResponse { result: true };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAuthCancelcode as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("cancel_code", rpc_impl);

    let cancelled = api
        .cancel_code("+8613800000000", "hash-123")
        .await
        .expect("cancel code");
    assert!(cancelled);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAuthCancelcode as i32);
    let request =
        AuthCancelCodeRequest::decode(calls[0].1.as_slice()).expect("decode auth.cancelCode");
    assert_eq!(request.phone_number, "+8613800000000");
    assert_eq!(request.phone_code_hash, "hash-123");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn sign_in_serializes_request_and_requires_authorization_payload() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthSignInResponse {
        result: Some(AuthAuthorization { kind: None }),
    };
    rpc_impl.enqueue_response(ApiMethodId::ApiAuthSignin as i32, response.encode_to_vec());
    enqueue_updates_initialize_responses(&rpc_impl);
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("sign_in", rpc_impl);

    api.sign_in("+8613800000000", "12345", "hash-abcd")
        .await
        .expect("sign in");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].0, ApiMethodId::ApiAuthSignin as i32);
    let request = AuthSignInRequest::decode(calls[0].1.as_slice()).expect("decode auth.signIn");
    assert_eq!(request.phone_number, "+8613800000000");
    assert_eq!(request.phone_code_hash, "hash-abcd");
    assert_eq!(request.phone_code.as_deref(), Some("12345"));
    assert_eq!(calls[1].0, ApiMethodId::ApiUpdatesGetstate as i32);
    let _state_request =
        im_protocol::protocol::UpdatesGetStateRequest::decode(calls[1].1.as_slice())
            .expect("decode updates.getState request");
    assert_eq!(calls[2].0, ApiMethodId::ApiUpdatesGetdifference as i32);
    let diff_request =
        im_protocol::protocol::UpdatesGetDifferenceRequest::decode(calls[2].1.as_slice())
            .expect("decode updates.getDifference request");
    assert_eq!(diff_request.pts, 11);
    assert_eq!(diff_request.qts, 0);
    assert_eq!(diff_request.date, 1_700_200_001);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn sign_up_serializes_request_and_requires_authorization_payload() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthSignUpResponse {
        result: Some(AuthAuthorization { kind: None }),
    };
    rpc_impl.enqueue_response(ApiMethodId::ApiAuthSignup as i32, response.encode_to_vec());
    enqueue_updates_initialize_responses(&rpc_impl);
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("sign_up", rpc_impl);

    api.sign_up("+8613800000000", "12345", "hash-abcd", "Alice", "W")
        .await
        .expect("sign up");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].0, ApiMethodId::ApiAuthSignup as i32);
    let request = AuthSignUpRequest::decode(calls[0].1.as_slice()).expect("decode auth.signUp");
    assert_eq!(request.phone_number, "+8613800000000");
    assert_eq!(request.phone_code_hash, "hash-abcd");
    assert_eq!(request.first_name, "Alice");
    assert_eq!(request.last_name, "W");
    assert_eq!(request.no_joined_notifications, None);
    assert_eq!(calls[1].0, ApiMethodId::ApiUpdatesGetstate as i32);
    let _state_request =
        im_protocol::protocol::UpdatesGetStateRequest::decode(calls[1].1.as_slice())
            .expect("decode updates.getState request");
    assert_eq!(calls[2].0, ApiMethodId::ApiUpdatesGetdifference as i32);
    let diff_request =
        im_protocol::protocol::UpdatesGetDifferenceRequest::decode(calls[2].1.as_slice())
            .expect("decode updates.getDifference request");
    assert_eq!(diff_request.pts, 11);
    assert_eq!(diff_request.qts, 0);
    assert_eq!(diff_request.date, 1_700_200_001);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn check_password_serializes_request_and_requires_authorization_payload() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let get_password_response = im_protocol::protocol::AccountGetPasswordResponse {
            result: Some(im_protocol::protocol::AccountPassword {
                kind: Some(im_protocol::protocol::account_password::Kind::AccountPassword(
                    im_protocol::protocol::AccountPasswordCtor {
                        has_password: Some(true),
                        current_algo: Some(im_protocol::protocol::PasswordKdfAlgo {
                            kind: Some(
                                im_protocol::protocol::password_kdf_algo::Kind::PasswordKdfAlgoSha256Sha256Pbkdf2Hmacsha512iter100000Sha256ModPow(
                                    im_protocol::protocol::PasswordKdfAlgoSha256sha256pbkdf2hmacsha512iter100000Sha256ModPowCtor {
                                        salt1: vec![1, 2, 3, 4],
                                        salt2: vec![5, 6, 7, 8],
                                        g: 2,
                                        p: vec![0x01, 0x00, 0x01],
                                    },
                                ),
                            ),
                        }),
                        srp_b: Some(vec![0x7f]),
                        srp_id: Some(778899),
                        ..Default::default()
                    },
                )),
            }),
        };
    let response = AuthCheckPasswordResponse {
        result: Some(AuthAuthorization { kind: None }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountGetpassword as i32,
        get_password_response.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAuthCheckpassword as i32,
        response.encode_to_vec(),
    );
    enqueue_updates_initialize_responses(&rpc_impl);
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("check_password", rpc_impl);

    api.check_password("secret-password")
        .await
        .expect("check password");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].0, ApiMethodId::ApiAccountGetpassword as i32);
    let _get_req = im_protocol::protocol::AccountGetPasswordRequest::decode(calls[0].1.as_slice())
        .expect("decode account.getPassword");

    assert_eq!(calls[1].0, ApiMethodId::ApiAuthCheckpassword as i32);
    let request =
        AuthCheckPasswordRequest::decode(calls[1].1.as_slice()).expect("decode auth.checkPassword");
    match request
        .password
        .as_ref()
        .and_then(|password| password.kind.as_ref())
    {
        Some(input_check_password_srp::Kind::InputCheckPasswordSrp(value)) => {
            assert_eq!(value.srp_id, 778899);
            assert!(!value.a.is_empty());
            assert!(!value.m1.is_empty());
        }
        _ => panic!("check_password should send srp proof"),
    }
    assert_eq!(calls[2].0, ApiMethodId::ApiUpdatesGetstate as i32);
    let _state_request =
        im_protocol::protocol::UpdatesGetStateRequest::decode(calls[2].1.as_slice())
            .expect("decode updates.getState request");
    assert_eq!(calls[3].0, ApiMethodId::ApiUpdatesGetdifference as i32);
    let diff_request =
        im_protocol::protocol::UpdatesGetDifferenceRequest::decode(calls[3].1.as_slice())
            .expect("decode updates.getDifference request");
    assert_eq!(diff_request.pts, 11);
    assert_eq!(diff_request.qts, 0);
    assert_eq!(diff_request.date, 1_700_200_001);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn check_password_returns_error_when_server_missing_srp_parameters() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let get_password_response = im_protocol::protocol::AccountGetPasswordResponse {
        result: Some(im_protocol::protocol::AccountPassword {
            kind: Some(
                im_protocol::protocol::account_password::Kind::AccountPassword(
                    im_protocol::protocol::AccountPasswordCtor {
                        has_password: Some(true),
                        current_algo: None,
                        srp_b: None,
                        srp_id: None,
                        ..Default::default()
                    },
                ),
            ),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountGetpassword as i32,
        get_password_response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("check_password_missing_srp", rpc_impl);

    let err = api
        .check_password("secret-password")
        .await
        .expect_err("missing srp params should fail");
    assert!(matches!(err.diagnostic, SdkErrorKind::Auth(_)));

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAccountGetpassword as i32);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_user_prefers_local_cache_without_rpc_call() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("get_user_local", rpc_impl);

    storage
        .upsert_users(&[crate::updates::LocalUser {
            app_id: 0,
            user_id: 9011,
            access_hash: 0,
            first_name: "Cached".to_string(),
            last_name: "User".to_string(),
            username: Some("cached_user".to_string()),
            phone: None,
            photo_id: None,
            photo_stripped: None,
            status: crate::updates::UserStatus::Empty,
            is_bot: false,
            is_verified: false,
            is_premium: false,
            is_scam: false,
            is_fake: false,
            is_deleted: false,
            is_restricted: false,
            raw_data: None,
            updated_at: 1_700_000_001,
        }])
        .await
        .expect("seed cached user");

    let user = api.get_user(9011).await.expect("get user from cache");
    assert_eq!(user.user_id, 9011);
    assert_eq!(user.first_name, "Cached");
    assert_eq!(
        rpc_impl.call_count(),
        0,
        "should not call rpc when cache hit"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_users_serializes_request_and_persists_users() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = UsersGetUsersResponse {
        result: vec![User {
            kind: Some(user::Kind::User(UserCtor {
                id: 9101,
                access_hash: Some(99101),
                first_name: Some("Batch".to_string()),
                last_name: Some("User".to_string()),
                username: Some("batch_user".to_string()),
                ..Default::default()
            })),
        }],
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUsersGetusers as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("get_users", rpc_impl);

    let users = api.get_users(&[9101]).await.expect("get users");
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].user_id, 9101);
    assert_eq!(users[0].username.as_deref(), Some("batch_user"));

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiUsersGetusers as i32);
    let request =
        UsersGetUsersRequest::decode(calls[0].1.as_slice()).expect("decode users.getUsers");
    assert_eq!(request.id.len(), 1);

    let persisted = storage
        .get_user(9101)
        .await
        .expect("load persisted user")
        .expect("user should be persisted");
    assert_eq!(persisted.user_id, 9101);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_full_user_serializes_request_and_returns_full_payload() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = UsersGetFullUserResponse {
        result: Some(UsersUserFull {
            kind: Some(users_user_full::Kind::UsersUserFull(UsersUserFullCtor {
                full_user: Some(UserFull { kind: None }),
                chats: Vec::new(),
                users: vec![User {
                    kind: Some(user::Kind::User(UserCtor {
                        id: 9201,
                        access_hash: Some(99201),
                        first_name: Some("Full".to_string()),
                        last_name: Some("Profile".to_string()),
                        ..Default::default()
                    })),
                }],
            })),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUsersGetfulluser as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("get_full_user", rpc_impl);

    let user_full = api.get_full_user(9201).await.expect("get full user");
    assert!(
        user_full.kind.is_none(),
        "test payload uses placeholder full_user kind"
    );

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiUsersGetfulluser as i32);
    let request =
        UsersGetFullUserRequest::decode(calls[0].1.as_slice()).expect("decode users.getFullUser");
    assert!(matches!(
        request.id.as_ref().and_then(|id| id.kind.as_ref()),
        Some(input_user::Kind::InputUser(value)) if value.user_id == 9201
    ));

    let persisted = storage
        .get_user(9201)
        .await
        .expect("load persisted user")
        .expect("user should be persisted");
    assert_eq!(persisted.user_id, 9201);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_contacts_maps_contacts_and_users_and_persists() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = ContactsGetContactsResponse {
        result: Some(im_protocol::protocol::ContactsContacts {
            kind: Some(contacts_contacts::Kind::ContactsContacts(
                im_protocol::protocol::ContactsContactsCtor {
                    contacts: vec![Contact {
                        kind: Some(contact::Kind::Contact(ContactCtor {
                            user_id: 9301,
                            mutual: true,
                        })),
                    }],
                    saved_count: 1,
                    users: vec![User {
                        kind: Some(user::Kind::User(UserCtor {
                            id: 9301,
                            access_hash: Some(99301),
                            first_name: Some("Alice".to_string()),
                            last_name: Some("Contact".to_string()),
                            ..Default::default()
                        })),
                    }],
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiContactsGetcontacts as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("get_contacts", rpc_impl);

    let contacts = api.get_contacts().await.expect("get contacts");
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].contact.user_id, 9301);
    assert!(contacts[0].contact.is_mutual);
    assert_eq!(
        contacts[0].user.as_ref().map(|user| user.user_id),
        Some(9301)
    );

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiContactsGetcontacts as i32);
    let request = ContactsGetContactsRequest::decode(calls[0].1.as_slice())
        .expect("decode contacts.getContacts");
    assert_eq!(request.hash, 0);

    let persisted_contacts = storage.get_contacts().await.expect("load contacts");
    assert_eq!(persisted_contacts.len(), 1);
    assert_eq!(persisted_contacts[0].user_id, 9301);
    let persisted_user = storage
        .get_user(9301)
        .await
        .expect("load user")
        .expect("user should exist");
    assert_eq!(persisted_user.user_id, 9301);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn import_contacts_serializes_request_and_maps_result() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = ContactsImportContactsResponse {
        result: Some(ContactsImportedContacts {
            kind: Some(contacts_imported_contacts::Kind::ContactsImportedContacts(
                ContactsImportedContactsCtor {
                    imported: vec![ImportedContact {
                        kind: Some(imported_contact::Kind::ImportedContact(
                            ImportedContactCtor {
                                user_id: 9401,
                                client_id: 77,
                            },
                        )),
                    }],
                    popular_invites: Vec::new(),
                    retry_contacts: vec![1001],
                    users: vec![User {
                        kind: Some(user::Kind::User(UserCtor {
                            id: 9401,
                            access_hash: Some(99401),
                            first_name: Some("Bob".to_string()),
                            ..Default::default()
                        })),
                    }],
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiContactsImportcontacts as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("import_contacts", rpc_impl);

    let result = api
        .import_contacts(vec![InputContact {
            kind: Some(
                im_protocol::protocol::input_contact::Kind::InputPhoneContact(
                    InputPhoneContactCtor {
                        client_id: 77,
                        phone: "+8613800000000".to_string(),
                        first_name: "Bob".to_string(),
                        last_name: "C".to_string(),
                        note: None,
                    },
                ),
            ),
        }])
        .await
        .expect("import contacts");
    assert_eq!(result.imported.len(), 1);
    assert_eq!(result.imported[0].user_id, 9401);
    assert_eq!(result.imported[0].client_id, 77);
    assert_eq!(result.retry_client_ids, vec![1001]);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiContactsImportcontacts as i32);
    let request = ContactsImportContactsRequest::decode(calls[0].1.as_slice())
        .expect("decode contacts.importContacts");
    assert_eq!(request.contacts.len(), 1);

    let persisted_user = storage
        .get_user(9401)
        .await
        .expect("load user")
        .expect("user should persist");
    assert_eq!(persisted_user.user_id, 9401);
    let persisted_contacts = storage.get_contacts().await.expect("load contacts");
    assert!(persisted_contacts.iter().any(|item| item.user_id == 9401));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn search_contacts_serializes_request_and_maps_users() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = ContactsSearchResponse {
        result: Some(ContactsFound {
            kind: Some(contacts_found::Kind::ContactsFound(ContactsFoundCtor {
                my_results: Vec::new(),
                results: Vec::new(),
                chats: Vec::new(),
                users: vec![User {
                    kind: Some(user::Kind::User(UserCtor {
                        id: 9501,
                        access_hash: Some(99501),
                        first_name: Some("Search".to_string()),
                        last_name: Some("User".to_string()),
                        ..Default::default()
                    })),
                }],
            })),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiContactsSearch as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("search_contacts", rpc_impl);

    let users = api
        .search_contacts("search", 20)
        .await
        .expect("search contacts");
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].user_id, 9501);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiContactsSearch as i32);
    let request =
        ContactsSearchRequest::decode(calls[0].1.as_slice()).expect("decode contacts.search");
    assert_eq!(request.q, "search");
    assert_eq!(request.limit, 20);

    let persisted_user = storage
        .get_user(9501)
        .await
        .expect("load user")
        .expect("user should persist");
    assert_eq!(persisted_user.user_id, 9501);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn block_and_unblock_user_serialize_request_and_check_result() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiContactsBlock as i32,
        ContactsBlockResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiContactsUnblock as i32,
        ContactsUnblockResponse { result: true }.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("block_unblock_user", rpc_impl);

    api.block_user(9601).await.expect("block user");
    api.unblock_user(9601).await.expect("unblock user");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiContactsBlock as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiContactsUnblock as i32);

    let block_request =
        ContactsBlockRequest::decode(calls[0].1.as_slice()).expect("decode contacts.block");
    assert!(matches!(
        block_request
            .id
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 9601
    ));
    let unblock_request =
        ContactsUnblockRequest::decode(calls[1].1.as_slice()).expect("decode contacts.unblock");
    assert!(matches!(
        unblock_request
            .id
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 9601
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_blocked_list_maps_peer_entries_and_persists_users() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = ContactsGetBlockedResponse {
        result: Some(ContactsBlocked {
            kind: Some(contacts_blocked::Kind::ContactsBlocked(
                ContactsBlockedCtor {
                    blocked: vec![PeerBlocked {
                        kind: Some(peer_blocked::Kind::PeerBlocked(PeerBlockedCtor {
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                    user_id: 9701,
                                    app_id: None,
                                })),
                            }),
                            date: 1_700_000_778,
                        })),
                    }],
                    chats: Vec::new(),
                    users: vec![User {
                        kind: Some(user::Kind::User(UserCtor {
                            id: 9701,
                            access_hash: Some(99701),
                            first_name: Some("Blocked".to_string()),
                            ..Default::default()
                        })),
                    }],
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiContactsGetblocked as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("get_blocked_list", rpc_impl);

    let blocked = api.get_blocked_list(0, 20).await.expect("get blocked list");
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].peer_type, PEER_TYPE_USER);
    assert_eq!(blocked[0].peer_id, 9701);
    assert_eq!(blocked[0].date, 1_700_000_778);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiContactsGetblocked as i32);
    let request = ContactsGetBlockedRequest::decode(calls[0].1.as_slice())
        .expect("decode contacts.getBlocked");
    assert_eq!(request.offset, 0);
    assert_eq!(request.limit, 20);

    let persisted_user = storage
        .get_user(9701)
        .await
        .expect("load user")
        .expect("user should persist");
    assert_eq!(persisted_user.user_id, 9701);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn privacy_and_notify_methods_serialize_requests() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let privacy_payload = AccountPrivacyRules {
        kind: Some(account_privacy_rules::Kind::AccountPrivacyRules(
            AccountPrivacyRulesCtor {
                rules: Vec::new(),
                chats: Vec::new(),
                users: Vec::new(),
            },
        )),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountGetprivacy as i32,
        AccountGetPrivacyResponse {
            result: Some(privacy_payload.clone()),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountSetprivacy as i32,
        AccountSetPrivacyResponse {
            result: Some(privacy_payload),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountGetnotifysettings as i32,
        AccountGetNotifySettingsResponse {
            result: Some(PeerNotifySettings { kind: None }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountUpdatenotifysettings as i32,
        AccountUpdateNotifySettingsResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountResetnotifysettings as i32,
        AccountResetNotifySettingsResponse { result: true }.encode_to_vec(),
    );

    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("privacy_notify", rpc_impl);

    api.get_privacy(InputPrivacyKey {
        kind: Some(input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(
            InputPrivacyKeyStatusTimestampCtor {},
        )),
    })
    .await
    .expect("get privacy");
    api.set_privacy(
        InputPrivacyKey {
            kind: Some(input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(
                InputPrivacyKeyStatusTimestampCtor {},
            )),
        },
        vec![InputPrivacyRule {
            kind: Some(input_privacy_rule::Kind::InputPrivacyValueAllowAll(
                InputPrivacyValueAllowAllCtor {},
            )),
        }],
    )
    .await
    .expect("set privacy");
    let _notify = api
        .get_notify_settings(PEER_TYPE_CHAT, 9801)
        .await
        .expect("get notify settings");
    api.set_notify_settings(
        PEER_TYPE_CHAT,
        9801,
        InputPeerNotifySettings {
            kind: Some(input_peer_notify_settings::Kind::InputPeerNotifySettings(
                InputPeerNotifySettingsCtor {
                    show_previews: Some(true),
                    silent: Some(false),
                    mute_until: Some(0),
                    sound: None,
                    stories_muted: None,
                    stories_hide_sender: None,
                    stories_sound: None,
                },
            )),
        },
    )
    .await
    .expect("set notify settings");
    api.reset_notify_settings()
        .await
        .expect("reset notify settings");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[0].0, ApiMethodId::ApiAccountGetprivacy as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiAccountSetprivacy as i32);
    assert_eq!(calls[2].0, ApiMethodId::ApiAccountGetnotifysettings as i32);
    assert_eq!(
        calls[3].0,
        ApiMethodId::ApiAccountUpdatenotifysettings as i32
    );
    assert_eq!(
        calls[4].0,
        ApiMethodId::ApiAccountResetnotifysettings as i32
    );

    let get_privacy_req =
        AccountGetPrivacyRequest::decode(calls[0].1.as_slice()).expect("decode account.getPrivacy");
    assert!(matches!(
        get_privacy_req
            .key
            .as_ref()
            .and_then(|key| key.kind.as_ref()),
        Some(input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(_))
    ));
    let set_privacy_req =
        AccountSetPrivacyRequest::decode(calls[1].1.as_slice()).expect("decode account.setPrivacy");
    assert_eq!(set_privacy_req.rules.len(), 1);
    assert!(matches!(
        set_privacy_req.rules[0].kind.as_ref(),
        Some(input_privacy_rule::Kind::InputPrivacyValueAllowAll(_))
    ));

    let get_notify_req = AccountGetNotifySettingsRequest::decode(calls[2].1.as_slice())
        .expect("decode account.getNotifySettings");
    assert!(matches!(
        get_notify_req
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref()),
        Some(input_notify_peer::Kind::InputNotifyPeer(
            InputNotifyPeerCtor { .. }
        ))
    ));
    let set_notify_req = AccountUpdateNotifySettingsRequest::decode(calls[3].1.as_slice())
        .expect("decode account.updateNotifySettings");
    assert!(set_notify_req.peer.is_some());
    assert!(set_notify_req.settings.is_some());
    let _reset_req = AccountResetNotifySettingsRequest::decode(calls[4].1.as_slice())
        .expect("decode account.resetNotifySettings");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn sticker_and_emoji_methods_serialize_requests_and_map_responses() {
    let rpc_impl = Arc::new(MockRpcTransport::success());

    let sticker_set = im_protocol::protocol::StickerSet {
        kind: Some(im_protocol::protocol::sticker_set::Kind::StickerSet(
            im_protocol::protocol::StickerSetCtor {
                archived: Some(false),
                official: Some(true),
                masks: Some(false),
                emojis: Some(true),
                text_color: None,
                channel_emoji_status: None,
                creator: None,
                installed_date: Some(1_700_000_111),
                id: 11_001,
                access_hash: 22_001,
                title: "Demo Sticker Pack".to_string(),
                short_name: "demo_pack".to_string(),
                thumbs: Vec::new(),
                thumb_dc_id: None,
                thumb_version: None,
                thumb_document_id: None,
                count: 12,
                hash: 77,
            },
        )),
    };
    let covered_set = im_protocol::protocol::StickerSetCovered {
        kind: Some(
            im_protocol::protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                im_protocol::protocol::StickerSetNoCoveredCtor {
                    set: Some(sticker_set.clone()),
                },
            ),
        ),
    };
    let sticker_doc = im_protocol::protocol::Document {
        kind: Some(im_protocol::protocol::document::Kind::DocumentEmpty(
            im_protocol::protocol::DocumentEmptyCtor { id: 33_001 },
        )),
    };
    let custom_emoji_doc = im_protocol::protocol::Document {
        kind: Some(im_protocol::protocol::document::Kind::DocumentEmpty(
            im_protocol::protocol::DocumentEmptyCtor { id: 33_002 },
        )),
    };

    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetallstickers as i32,
        im_protocol::protocol::MessagesGetAllStickersResponse {
            result: Some(im_protocol::protocol::MessagesAllStickers {
                kind: Some(
                    im_protocol::protocol::messages_all_stickers::Kind::MessagesAllStickers(
                        im_protocol::protocol::MessagesAllStickersCtor {
                            hash: 1,
                            sets: vec![sticker_set.clone()],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetstickerset as i32,
        im_protocol::protocol::MessagesGetStickerSetResponse {
            result: Some(im_protocol::protocol::MessagesStickerSet {
                kind: Some(
                    im_protocol::protocol::messages_sticker_set::Kind::MessagesStickerSet(
                        im_protocol::protocol::MessagesStickerSetCtor {
                            set: Some(sticker_set.clone()),
                            packs: Vec::new(),
                            keywords: Vec::new(),
                            documents: vec![sticker_doc.clone()],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
            ApiMethodId::ApiMessagesInstallstickerset as i32,
            im_protocol::protocol::MessagesInstallStickerSetResponse {
                result: Some(im_protocol::protocol::MessagesStickerSetInstallResult {
                    kind: Some(
                        im_protocol::protocol::messages_sticker_set_install_result::Kind::MessagesStickerSetInstallResultSuccess(
                            im_protocol::protocol::MessagesStickerSetInstallResultSuccessCtor {},
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesUninstallstickerset as i32,
        im_protocol::protocol::MessagesUninstallStickerSetResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesReorderstickersets as i32,
        im_protocol::protocol::MessagesReorderStickerSetsResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
            ApiMethodId::ApiMessagesSearchstickersets as i32,
            im_protocol::protocol::MessagesSearchStickerSetsResponse {
                result: Some(im_protocol::protocol::MessagesFoundStickerSets {
                    kind: Some(
                        im_protocol::protocol::messages_found_sticker_sets::Kind::MessagesFoundStickerSets(
                            im_protocol::protocol::MessagesFoundStickerSetsCtor {
                                hash: 2,
                                sets: vec![covered_set.clone()],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        );
    rpc_impl.enqueue_response(
            ApiMethodId::ApiMessagesGetfeaturedstickers as i32,
            im_protocol::protocol::MessagesGetFeaturedStickersResponse {
                result: Some(im_protocol::protocol::MessagesFeaturedStickers {
                    kind: Some(
                        im_protocol::protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            im_protocol::protocol::MessagesFeaturedStickersCtor {
                                premium: Some(false),
                                hash: 3,
                                count: 1,
                                sets: vec![covered_set],
                                unread: Vec::new(),
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetstickers as i32,
        im_protocol::protocol::MessagesGetStickersResponse {
            result: Some(im_protocol::protocol::MessagesStickers {
                kind: Some(
                    im_protocol::protocol::messages_stickers::Kind::MessagesStickers(
                        im_protocol::protocol::MessagesStickersCtor {
                            hash: 4,
                            stickers: vec![sticker_doc.clone()],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetrecentstickers as i32,
        im_protocol::protocol::MessagesGetRecentStickersResponse {
            result: Some(im_protocol::protocol::MessagesRecentStickers {
                kind: Some(
                    im_protocol::protocol::messages_recent_stickers::Kind::MessagesRecentStickers(
                        im_protocol::protocol::MessagesRecentStickersCtor {
                            hash: 5,
                            packs: Vec::new(),
                            stickers: vec![sticker_doc.clone()],
                            dates: vec![1_700_111_222],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesSaverecentsticker as i32,
        im_protocol::protocol::MessagesSaveRecentStickerResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetfavedstickers as i32,
        im_protocol::protocol::MessagesGetFavedStickersResponse {
            result: Some(im_protocol::protocol::MessagesFavedStickers {
                kind: Some(
                    im_protocol::protocol::messages_faved_stickers::Kind::MessagesFavedStickers(
                        im_protocol::protocol::MessagesFavedStickersCtor {
                            hash: 6,
                            packs: Vec::new(),
                            stickers: vec![sticker_doc.clone()],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesFavesticker as i32,
        im_protocol::protocol::MessagesFaveStickerResponse { result: true }.encode_to_vec(),
    );
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesGetcustomemojidocuments as i32,
        im_protocol::protocol::MessagesGetCustomEmojiDocumentsResponse {
            result: vec![custom_emoji_doc.clone()],
        }
        .encode_to_vec(),
    );

    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("sticker_emoji_methods", rpc_impl);

    let installed = api
        .get_installed_sticker_sets()
        .await
        .expect("get installed sticker sets");
    assert_eq!(installed.len(), 1);
    assert!(matches!(
        installed[0].kind.as_ref(),
        Some(im_protocol::protocol::sticker_set::Kind::StickerSet(value)) if value.id == 11_001
    ));

    let sticker_set_full = api.get_sticker_set(11_001).await.expect("get sticker set");
    assert!(matches!(
        sticker_set_full.kind.as_ref(),
        Some(im_protocol::protocol::messages_sticker_set::Kind::MessagesStickerSet(value))
            if value.documents.len() == 1
    ));

    api.install_sticker_set(11_001)
        .await
        .expect("install sticker set");
    api.uninstall_sticker_set(11_001)
        .await
        .expect("uninstall sticker set");
    api.reorder_sticker_sets(&[11_001, 11_002])
        .await
        .expect("reorder sticker sets");

    let searched = api
        .search_sticker_sets("demo")
        .await
        .expect("search sticker sets");
    assert_eq!(searched.len(), 1);

    let featured = api
        .get_featured_sticker_sets()
        .await
        .expect("get featured sticker sets");
    assert_eq!(featured.len(), 1);

    let by_emoji = api
        .get_stickers_by_emoji("😀")
        .await
        .expect("get stickers by emoji");
    assert_eq!(by_emoji.len(), 1);

    let recent = api
        .get_recent_stickers()
        .await
        .expect("get recent stickers");
    assert_eq!(recent.len(), 1);

    api.save_recent_sticker(33_001)
        .await
        .expect("save recent sticker");

    let faved = api.get_faved_stickers().await.expect("get faved stickers");
    assert_eq!(faved.len(), 1);

    api.fave_sticker(33_001).await.expect("fave sticker");

    let custom_docs = api
        .get_custom_emoji_documents(&[33_002])
        .await
        .expect("get custom emoji docs");
    assert_eq!(custom_docs.len(), 1);

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 13);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesGetallstickers as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiMessagesGetstickerset as i32);
    assert_eq!(calls[2].0, ApiMethodId::ApiMessagesInstallstickerset as i32);
    assert_eq!(
        calls[3].0,
        ApiMethodId::ApiMessagesUninstallstickerset as i32
    );
    assert_eq!(
        calls[4].0,
        ApiMethodId::ApiMessagesReorderstickersets as i32
    );
    assert_eq!(calls[5].0, ApiMethodId::ApiMessagesSearchstickersets as i32);
    assert_eq!(
        calls[6].0,
        ApiMethodId::ApiMessagesGetfeaturedstickers as i32
    );
    assert_eq!(calls[7].0, ApiMethodId::ApiMessagesGetstickers as i32);
    assert_eq!(calls[8].0, ApiMethodId::ApiMessagesGetrecentstickers as i32);
    assert_eq!(calls[9].0, ApiMethodId::ApiMessagesSaverecentsticker as i32);
    assert_eq!(calls[10].0, ApiMethodId::ApiMessagesGetfavedstickers as i32);
    assert_eq!(calls[11].0, ApiMethodId::ApiMessagesFavesticker as i32);
    assert_eq!(
        calls[12].0,
        ApiMethodId::ApiMessagesGetcustomemojidocuments as i32
    );

    let get_all_req =
        im_protocol::protocol::MessagesGetAllStickersRequest::decode(calls[0].1.as_slice())
            .expect("decode messages.getAllStickers");
    assert_eq!(get_all_req.hash, 0);

    let get_set_req =
        im_protocol::protocol::MessagesGetStickerSetRequest::decode(calls[1].1.as_slice())
            .expect("decode messages.getStickerSet");
    assert!(matches!(
        get_set_req
            .stickerset
            .as_ref()
            .and_then(|value| value.kind.as_ref()),
        Some(im_protocol::protocol::input_sticker_set::Kind::InputStickerSetId(value))
            if value.id == 11_001
    ));

    let reorder_req =
        im_protocol::protocol::MessagesReorderStickerSetsRequest::decode(calls[4].1.as_slice())
            .expect("decode messages.reorderStickerSets");
    assert_eq!(reorder_req.order, vec![11_001, 11_002]);

    let search_req =
        im_protocol::protocol::MessagesSearchStickerSetsRequest::decode(calls[5].1.as_slice())
            .expect("decode messages.searchStickerSets");
    assert_eq!(search_req.q, "demo");

    let by_emoji_req =
        im_protocol::protocol::MessagesGetStickersRequest::decode(calls[7].1.as_slice())
            .expect("decode messages.getStickers");
    assert_eq!(by_emoji_req.emoticon, "😀");

    let save_req =
        im_protocol::protocol::MessagesSaveRecentStickerRequest::decode(calls[9].1.as_slice())
            .expect("decode messages.saveRecentSticker");
    assert!(matches!(
        save_req
            .id
            .as_ref()
            .and_then(|doc| doc.kind.as_ref()),
        Some(im_protocol::protocol::input_document::Kind::InputDocument(value))
            if value.id == 33_001
    ));

    let fave_req =
        im_protocol::protocol::MessagesFaveStickerRequest::decode(calls[11].1.as_slice())
            .expect("decode messages.faveSticker");
    assert!(matches!(
        fave_req
            .id
            .as_ref()
            .and_then(|doc| doc.kind.as_ref()),
        Some(im_protocol::protocol::input_document::Kind::InputDocument(value))
            if value.id == 33_001
    ));

    let custom_req = im_protocol::protocol::MessagesGetCustomEmojiDocumentsRequest::decode(
        calls[12].1.as_slice(),
    )
    .expect("decode messages.getCustomEmojiDocuments");
    assert_eq!(custom_req.document_id, vec![33_002]);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn reaction_methods_serialize_requests_and_map_response() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    rpc_impl.enqueue_response(
        ApiMethodId::ApiMessagesSendreaction as i32,
        im_protocol::protocol::MessagesSendReactionResponse {
            result: Some(UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: Vec::new(),
                    users: Vec::new(),
                    chats: Vec::new(),
                    date: 1_700_222_111,
                    seq: 1,
                })),
            }),
        }
        .encode_to_vec(),
    );
    rpc_impl.enqueue_response(
            ApiMethodId::ApiMessagesGetmessagesreactions as i32,
            im_protocol::protocol::MessagesGetMessagesReactionsResponse {
                result: Some(UkUpdates {
                    kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                        updates: vec![im_protocol::protocol::UkUpdate {
                            kind: Some(im_protocol::protocol::uk_update::Kind::UpdateMessageReactions(
                                im_protocol::protocol::UpdateMessageReactionsCtor {
                                    peer: Some(Peer {
                                        kind: Some(peer::Kind::PeerChat(
                                            im_protocol::protocol::PeerChatCtor {
                                                chat_id: 7_701,
                                                app_id: None,
                                            },
                                        )),
                                    }),
                                    msg_id: 88,
                                    top_msg_id: None,
                                    saved_peer_id: None,
                                    reactions: Some(im_protocol::protocol::MessageReactions {
                                        kind: Some(
                                            im_protocol::protocol::message_reactions::Kind::MessageReactions(
                                                im_protocol::protocol::MessageReactionsCtor {
                                                    min: None,
                                                    can_see_list: Some(true),
                                                    reactions_as_tags: None,
                                                    results: Vec::new(),
                                                    recent_reactions: Vec::new(),
                                                    top_reactors: Vec::new(),
                                                },
                                            ),
                                        ),
                                    }),
                                },
                            )),
                        }],
                        users: Vec::new(),
                        chats: Vec::new(),
                        date: 1_700_222_222,
                        seq: 2,
                    })),
                }),
            }
            .encode_to_vec(),
        );

    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("reaction_methods", rpc_impl);

    api.send_reaction(
        PEER_TYPE_CHAT,
        7_701,
        88,
        vec![
            SdkReactionInput::Emoji("🔥".to_string()),
            SdkReactionInput::CustomEmoji(99_001),
            SdkReactionInput::Paid,
        ],
        true,
        true,
    )
    .await
    .expect("send reaction");

    let reactions = api
        .get_message_reactions(PEER_TYPE_CHAT, 7_701, 88)
        .await
        .expect("get message reactions");
    assert!(matches!(
        reactions.kind.as_ref(),
        Some(im_protocol::protocol::message_reactions::Kind::MessageReactions(value))
            if value.results.is_empty()
    ));

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiMessagesSendreaction as i32);
    assert_eq!(
        calls[1].0,
        ApiMethodId::ApiMessagesGetmessagesreactions as i32
    );

    let send_req =
        im_protocol::protocol::MessagesSendReactionRequest::decode(calls[0].1.as_slice())
            .expect("decode messages.sendReaction");
    assert_eq!(send_req.msg_id, 88);
    assert_eq!(send_req.big, Some(true));
    assert_eq!(send_req.add_to_recent, Some(true));
    assert!(matches!(
        send_req.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChat(value)) if value.chat_id == 7_701
    ));
    assert_eq!(send_req.reaction.len(), 3);
    assert!(matches!(
        send_req.reaction[0].kind.as_ref(),
        Some(im_protocol::protocol::reaction::Kind::ReactionEmoji(value)) if value.emoticon == "🔥"
    ));
    assert!(matches!(
        send_req.reaction[1].kind.as_ref(),
        Some(im_protocol::protocol::reaction::Kind::ReactionCustomEmoji(value))
            if value.document_id == 99_001
    ));
    assert!(matches!(
        send_req.reaction[2].kind.as_ref(),
        Some(im_protocol::protocol::reaction::Kind::ReactionPaid(_))
    ));

    let get_req =
        im_protocol::protocol::MessagesGetMessagesReactionsRequest::decode(calls[1].1.as_slice())
            .expect("decode messages.getMessagesReactions");
    assert_eq!(get_req.id, vec![88]);
    assert!(matches!(
        get_req.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChat(value)) if value.chat_id == 7_701
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_current_user_maps_response_and_persists_user() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = UsersGetFullUserResponse {
        result: Some(UsersUserFull {
            kind: Some(users_user_full::Kind::UsersUserFull(UsersUserFullCtor {
                full_user: None,
                chats: Vec::new(),
                users: vec![User {
                    kind: Some(user::Kind::User(UserCtor {
                        id: 9001,
                        access_hash: Some(7777001),
                        first_name: Some("Alice".to_string()),
                        last_name: Some("W".to_string()),
                        username: Some("alice".to_string()),
                        phone: Some("13800000000".to_string()),
                        verified: Some(true),
                        premium: Some(true),
                        status: Some(UserStatus {
                            kind: Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                                expires: 1_700_000_321,
                            })),
                        }),
                        ..Default::default()
                    })),
                }],
            })),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUsersGetfulluser as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("get_current_user", rpc_impl);

    let user = api.get_current_user().await.expect("get current user");
    assert_eq!(user.user_id, 9001);
    assert_eq!(user.access_hash, 7777001);
    assert_eq!(user.first_name, "Alice");
    assert_eq!(user.last_name, "W");
    assert_eq!(user.username.as_deref(), Some("alice"));
    assert_eq!(user.phone.as_deref(), Some("13800000000"));
    assert!(user.is_verified);
    assert!(user.is_premium);
    assert!(matches!(
        user.status,
        crate::updates::UserStatus::Online {
            expires: 1_700_000_321
        }
    ));

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiUsersGetfulluser as i32);
    let request =
        UsersGetFullUserRequest::decode(calls[0].1.as_slice()).expect("decode users.getFullUser");
    assert!(matches!(
        request.id.as_ref().and_then(|id| id.kind.as_ref()),
        Some(input_user::Kind::InputUserSelf(_))
    ));

    let persisted = storage
        .get_user(9001)
        .await
        .expect("load persisted user")
        .expect("user should be persisted");
    assert_eq!(persisted.user_id, 9001);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_authorizations_maps_session_list() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AccountGetAuthorizationsResponse {
        result: Some(AccountAuthorizations {
            kind: Some(account_authorizations::Kind::AccountAuthorizations(
                AccountAuthorizationsCtor {
                    authorization_ttl_days: 30,
                    authorizations: vec![Authorization {
                        kind: Some(authorization::Kind::Authorization(AuthorizationCtor {
                            current: Some(true),
                            hash: 501,
                            device_model: "iPhone".to_string(),
                            platform: "iOS".to_string(),
                            system_version: "17.0".to_string(),
                            api_id: 10001,
                            app_name: "Mp".to_string(),
                            app_version: "1.0.0".to_string(),
                            date_created: 1_700_000_000,
                            date_active: 1_700_000_123,
                            ip: "1.1.1.1".to_string(),
                            country: "US".to_string(),
                            region: "CA".to_string(),
                            ..Default::default()
                        })),
                    }],
                },
            )),
        }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountGetauthorizations as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("get_authorizations", rpc_impl);

    let sessions = api.get_authorizations().await.expect("get authorizations");
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0],
        SdkAuthorization {
            session_id: 501,
            device_model: "iPhone".to_string(),
            platform: "iOS".to_string(),
            system_version: "17.0".to_string(),
            app_name: "Mp".to_string(),
            app_version: "1.0.0".to_string(),
            ip: "1.1.1.1".to_string(),
            country: "US".to_string(),
            region: "CA".to_string(),
            api_id: 10001,
            is_current: true,
            date_created: 1_700_000_000,
            date_active: 1_700_000_123,
        }
    );

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAccountGetauthorizations as i32);
    let _request = AccountGetAuthorizationsRequest::decode(calls[0].1.as_slice())
        .expect("decode account.getAuthorizations");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn terminate_session_serializes_request_and_checks_result() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AccountResetAuthorizationResponse { result: true };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAccountResetauthorization as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("terminate_session", rpc_impl);

    api.terminate_session(501).await.expect("terminate session");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAccountResetauthorization as i32);
    let request = AccountResetAuthorizationRequest::decode(calls[0].1.as_slice())
        .expect("decode account.resetAuthorization");
    assert_eq!(request.hash, 501);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn terminate_all_sessions_serializes_request_and_checks_result() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthResetAuthorizationsResponse { result: true };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiAuthResetauthorizations as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) =
        build_runtime_api_with_rpc("terminate_all_sessions", rpc_impl);

    api.terminate_all_sessions()
        .await
        .expect("terminate all sessions");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiAuthResetauthorizations as i32);
    let _request = AuthResetAuthorizationsRequest::decode(calls[0].1.as_slice())
        .expect("decode auth.resetAuthorizations");

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn logout_clears_pending_requests_after_rpc_success() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let response = AuthLogOutResponse {
        result: Some(AuthLoggedOut { kind: None }),
    };
    rpc_impl.enqueue_response(
        ApiMethodId::ApiUkAuthLogout as i32,
        response.encode_to_vec(),
    );
    let (api, storage, db_path, rpc_impl) = build_runtime_api_with_rpc("logout", rpc_impl);

    let pending_id = storage
        .insert_pending_request(1001, "messages.sendMessage", &[9, 9, 9], 10, None)
        .await
        .expect("insert pending request");
    assert!(storage
        .get_pending_requests()
        .await
        .expect("load pending requests before logout")
        .iter()
        .any(|request| request.local_request_id == pending_id));

    api.logout().await.expect("logout");

    let calls = rpc_impl.calls_snapshot();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ApiMethodId::ApiUkAuthLogout as i32);
    let _request =
        AuthLogOutRequest::decode(calls[0].1.as_slice()).expect("decode auth.logOut request");

    let pending_after = storage
        .get_pending_requests()
        .await
        .expect("load pending requests after logout");
    assert!(
        pending_after.is_empty(),
        "logout should clear pending requests"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

/// Logs out only after removing the latest registered token with its server-issued version.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn logout_unregisters_only_the_latest_authenticated_push_token() {
    use super::PushTokenProvider;
    use im_protocol::protocol::{
        AccountRegisterDeviceRequest, AccountRegisterDeviceResponse,
        AccountUnregisterDeviceRequest, AccountUnregisterDeviceResponse,
    };
    let rpc = Arc::new(MockRpcTransport::success());
    *rpc.authenticated_scope.lock().unwrap() = Some(crate::wire2_config::EnvelopeSyncScope {
        app_id: 7,
        account_ref: "owner".into(),
        device_ref: "device".into(),
    });
    let register = ApiMethodId::ApiAccountRegisterdevice as i32;
    let unregister = ApiMethodId::ApiAccountUnregisterdevice as i32;
    let logout = ApiMethodId::ApiUkAuthLogout as i32;
    for version in [2, 5] {
        rpc.enqueue_response(
            register,
            AccountRegisterDeviceResponse {
                result: true,
                endpoint_version: Some(version),
            }
            .encode_to_vec(),
        );
    }
    rpc.enqueue_response(
        unregister,
        AccountUnregisterDeviceResponse { result: true }.encode_to_vec(),
    );
    rpc.enqueue_response(
        logout,
        AuthLogOutResponse {
            result: Some(AuthLoggedOut { kind: None }),
        }
        .encode_to_vec(),
    );
    let (api, storage, db_path, rpc) = build_runtime_api_with_rpc("push_token_logout", rpc);
    let api = api.with_app_id(7);

    api.register_push_token(PushTokenProvider::Fcm, "first-registered-push".into())
        .await
        .unwrap();
    api.register_push_token(PushTokenProvider::Fcm, "current-registered-push".into())
        .await
        .unwrap();
    api.logout().await.unwrap();

    let calls = rpc.calls_snapshot();
    assert_eq!(
        calls.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [register, register, unregister, logout]
    );
    let first = AccountRegisterDeviceRequest::decode(calls[0].1.as_slice()).unwrap();
    let second = AccountRegisterDeviceRequest::decode(calls[1].1.as_slice()).unwrap();
    assert_eq!(first.token, "first-registered-push");
    assert_eq!(second.token, "current-registered-push");
    assert_eq!(
        (
            second.token_type,
            second.app_sandbox,
            second.expected_version
        ),
        (2, false, None)
    );
    assert!(second.secret.is_empty());
    let removal = AccountUnregisterDeviceRequest::decode(calls[2].1.as_slice()).unwrap();
    assert_eq!(removal.token, second.token);
    assert_eq!(removal.token_type, second.token_type);
    assert_eq!(removal.expected_version, Some(5));
    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(db_path);
}

/// Preserves a failed removal for its owner and never sends it through another login.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn logout_keeps_failed_push_token_removal_scoped_to_its_owner() {
    use super::PushTokenProvider;
    use crate::wire2_config::EnvelopeSyncScope;
    use im_protocol::protocol::{
        AccountRegisterDeviceResponse, AccountUnregisterDeviceRequest,
        AccountUnregisterDeviceResponse,
    };
    let rpc = Arc::new(MockRpcTransport::success());
    let register = ApiMethodId::ApiAccountRegisterdevice as i32;
    let unregister = ApiMethodId::ApiAccountUnregisterdevice as i32;
    let logout = ApiMethodId::ApiUkAuthLogout as i32;
    rpc.enqueue_response(
        register,
        AccountRegisterDeviceResponse {
            result: true,
            endpoint_version: Some(6),
        }
        .encode_to_vec(),
    );
    rpc.enqueue_response(
        unregister,
        AccountUnregisterDeviceResponse { result: false }.encode_to_vec(),
    );
    for _ in 0..2 {
        rpc.enqueue_response(
            logout,
            AuthLogOutResponse {
                result: Some(AuthLoggedOut { kind: None }),
            }
            .encode_to_vec(),
        );
    }
    let (api, storage, db_path, rpc) = build_runtime_api_with_rpc("push_token_logout_scope", rpc);
    let api = api.with_app_id(7);
    let original = EnvelopeSyncScope {
        app_id: 7,
        account_ref: "first-account".into(),
        device_ref: "device".into(),
    };
    assert!(matches!(
        api.register_push_token(PushTokenProvider::Harmony, "original-token".into())
            .await,
        Err(crate::SdkError {
            diagnostic: crate::SdkErrorKind::Auth(_),
            ..
        })
    ));
    assert!(rpc.calls_snapshot().is_empty());
    *rpc.authenticated_scope.lock().unwrap() = Some(original.clone());
    api.register_push_token(PushTokenProvider::Harmony, "original-token".into())
        .await
        .unwrap();

    *rpc.authenticated_scope.lock().unwrap() = Some(EnvelopeSyncScope {
        account_ref: "second-account".into(),
        ..original.clone()
    });
    api.logout().await.unwrap();
    assert_eq!(
        rpc.calls_snapshot()
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        [register, logout]
    );

    *rpc.authenticated_scope.lock().unwrap() = Some(original);
    *rpc.remaining_failures.lock().unwrap() = 1;
    assert!(api.logout().await.is_err());
    assert_eq!(
        rpc.calls_snapshot()
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        [register, logout, unregister]
    );
    api.logout().await.unwrap();

    let calls = rpc.calls_snapshot();
    assert_eq!(
        calls.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [register, logout, unregister, unregister, logout]
    );
    assert_eq!(
        calls[2].1, calls[3].1,
        "retry retains the endpoint version and token"
    );
    let removal = AccountUnregisterDeviceRequest::decode(calls[3].1.as_slice()).unwrap();
    assert_eq!(
        (
            removal.token_type,
            removal.token.as_str(),
            removal.expected_version
        ),
        (13, "original-token", Some(6))
    );
    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn search_messages_uses_storage_search() {
    let (api, storage, db_path) = build_wired_api("search_messages", false);
    storage
        .upsert_messages(&[
            sample_local_message(PEER_TYPE_USER, 4101, 1, "hello world"),
            sample_local_message(PEER_TYPE_USER, 4101, 2, "other text"),
            sample_local_message(PEER_TYPE_CHAT, 4201, 3, "HELLO sdk"),
        ])
        .await
        .expect("seed messages");

    let result = api
        .search_messages("hello", 10)
        .await
        .expect("search messages");
    assert_eq!(result.len(), 2);
    assert!(result.iter().all(|message| message
        .message_text
        .as_ref()
        .map(|text| text.to_ascii_lowercase().contains("hello"))
        .unwrap_or(false)));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn search_messages_enriches_pending_request_status() {
    let (api, storage, db_path) = build_wired_api("search_messages_pending_status", false);

    let failed_request_id = storage
        .insert_pending_request(7001, "messages.sendMessage", &[1], 10, None)
        .await
        .expect("insert failed request");
    storage
        .update_pending_status(failed_request_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");

    let expired_request_id = storage
        .insert_pending_request(7002, "messages.sendMessage", &[2], 9, None)
        .await
        .expect("insert expired request");
    storage
        .update_pending_status(expired_request_id, PendingRequestStatus::Expired as i32)
        .await
        .expect("mark expired");

    let mut pending_message =
        sample_local_message(PEER_TYPE_USER, 4102, 11, "outbox failed message");
    pending_message.local_request_id = Some(failed_request_id);
    pending_message.is_pending = true;

    let mut expired_message =
        sample_local_message(PEER_TYPE_USER, 4102, 12, "outbox expired message");
    expired_message.local_request_id = Some(expired_request_id);
    expired_message.is_pending = true;

    let clean_message = sample_local_message(PEER_TYPE_USER, 4102, 13, "outbox clean");

    storage
        .upsert_messages(&[pending_message, expired_message, clean_message])
        .await
        .expect("seed messages");

    let result = api
        .search_messages("outbox", 10)
        .await
        .expect("search messages");
    assert_eq!(result.len(), 3);

    let by_message_id: HashMap<i64, LocalMessage> = result
        .into_iter()
        .map(|message| (message.message_id, message))
        .collect();

    let pending = by_message_id
        .get(&11)
        .expect("failed outbox message should exist");
    assert_eq!(
        pending.pending_request_status,
        Some(PendingRequestStatus::Failed)
    );
    assert!(!pending.is_expired_pending_request());

    let expired = by_message_id
        .get(&12)
        .expect("expired message should exist");
    assert_eq!(
        expired.pending_request_status,
        Some(PendingRequestStatus::Expired)
    );
    assert!(expired.is_expired_pending_request());

    let clean = by_message_id
        .get(&13)
        .expect("message without pending request should exist");
    assert_eq!(clean.pending_request_status, None);
    assert!(!clean.is_expired_pending_request());

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_storage_stats_reads_counts_from_storage() {
    let (api, storage, db_path) = build_wired_api("storage_stats", false);
    storage
        .upsert_dialog(&sample_local_dialog(PEER_TYPE_USER, 5001))
        .await
        .expect("seed dialog");
    storage
        .upsert_messages(&[
            sample_local_message(PEER_TYPE_USER, 5001, 1, "a"),
            sample_local_message(PEER_TYPE_USER, 5001, 2, "b"),
        ])
        .await
        .expect("seed messages");

    let stats = api.get_storage_stats().await.expect("load storage stats");
    assert_eq!(stats.message_count, 2);
    assert_eq!(stats.dialog_count, 1);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn run_data_retention_cleanup_applies_policy_and_ttl_rules() {
    let (api, storage, db_path) = build_wired_api("data_retention_cleanup", false);
    let now = current_unix_seconds();
    let day_secs = 24 * 60 * 60;

    storage
        .upsert_dialog(&sample_local_dialog(PEER_TYPE_CHAT, 8101))
        .await
        .expect("seed dialog 8101");
    storage
        .upsert_dialog(&sample_local_dialog(PEER_TYPE_CHAT, 8102))
        .await
        .expect("seed dialog 8102");

    let mut old_non_e2e = sample_local_message(PEER_TYPE_CHAT, 8101, 1, "old-non-e2e");
    old_non_e2e.date = now.saturating_sub(100 * day_secs);

    let mut msg2 = sample_local_message(PEER_TYPE_CHAT, 8101, 2, "msg-2");
    msg2.date = now.saturating_sub(9 * day_secs);
    let mut msg3 = sample_local_message(PEER_TYPE_CHAT, 8101, 3, "msg-3");
    msg3.date = now.saturating_sub(8 * day_secs);
    let mut msg4 = sample_local_message(PEER_TYPE_CHAT, 8101, 4, "msg-4");
    msg4.date = now.saturating_sub(7 * day_secs);

    let mut msg5 = sample_local_message(PEER_TYPE_CHAT, 8102, 5, "msg-5");
    msg5.date = now.saturating_sub(6 * day_secs);
    let mut ttl_expired = sample_local_message(PEER_TYPE_CHAT, 8102, 6, "ttl-expired");
    ttl_expired.date = now.saturating_sub(5 * day_secs);
    ttl_expired.ttl_period = Some(1);
    let mut ttl_alive = sample_local_message(PEER_TYPE_CHAT, 8102, 7, "ttl-alive");
    ttl_alive.date = now.saturating_sub(1 * day_secs);
    ttl_alive.ttl_period = Some(day_secs as i32 * 3);

    let mut old_e2e = sample_local_message(PEER_TYPE_CHAT, 8101, 8, "old-e2e");
    old_e2e.date = now.saturating_sub(200 * day_secs);
    old_e2e.is_e2e = true;

    storage
        .upsert_messages(&[
            old_non_e2e,
            msg2,
            msg3,
            msg4,
            msg5,
            ttl_expired,
            ttl_alive,
            old_e2e,
        ])
        .await
        .expect("seed messages");

    let stats = api
        .run_data_retention_cleanup(&SdkRetentionPolicy {
            max_message_age_days: Some(30),
            max_messages_per_dialog: Some(2),
            max_total_messages: Some(3),
        })
        .await
        .expect("run data retention cleanup");

    assert_eq!(stats.deleted_by_age, 1);
    assert_eq!(stats.deleted_by_dialog_cap, 2);
    assert_eq!(stats.deleted_by_total_cap, 1);
    assert_eq!(stats.deleted_by_ttl, 1);
    assert!(stats.integrity_ok);
    assert!(stats.vacuum_executed);
    assert!(stats.database_size_bytes > 0);

    let dialog_8101 = storage
        .get_dialog(PEER_TYPE_CHAT, 8101)
        .await
        .expect("load dialog 8101")
        .expect("dialog 8101 exists");
    assert_eq!(dialog_8101.top_message, 8);

    let dialog_8102 = storage
        .get_dialog(PEER_TYPE_CHAT, 8102)
        .await
        .expect("load dialog 8102")
        .expect("dialog 8102 exists");
    assert_eq!(dialog_8102.top_message, 7);

    let remain_8101 = storage
        .get_messages_backward(PEER_TYPE_CHAT, 8101, i64::MAX, 20)
        .await
        .expect("load remaining messages 8101");
    let ids_8101: Vec<i64> = remain_8101
        .iter()
        .map(|message| message.message_id)
        .collect();
    assert_eq!(ids_8101, vec![8, 4]);

    let remain_8102 = storage
        .get_messages_backward(PEER_TYPE_CHAT, 8102, i64::MAX, 20)
        .await
        .expect("load remaining messages 8102");
    let ids_8102: Vec<i64> = remain_8102
        .iter()
        .map(|message| message.message_id)
        .collect();
    assert_eq!(ids_8102, vec![7]);

    let db_size = api.get_database_size().await.expect("load database size");
    assert_eq!(db_size, stats.database_size_bytes);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_failed_requests_returns_failed_only() {
    let db_path = temp_db_path("failed_list");
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::success());
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);

    let failed_id = storage
        .insert_pending_request(1001, "messages.sendMessage", &[1], 10, None)
        .await
        .expect("insert failed request");
    storage
        .update_pending_status(failed_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");
    let _pending_id = storage
        .insert_pending_request(1002, "messages.forwardMessages", &[2], 1, None)
        .await
        .expect("insert pending request");

    let failed = api
        .get_failed_requests()
        .await
        .expect("query failed requests");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].local_request_id, failed_id);
    assert_eq!(failed[0].status, PendingRequestStatus::Failed);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_failed_requests_returns_only_failed_requests() {
    let db_path = temp_db_path("failed_only");
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::success());
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);

    let failed_id = storage
        .insert_pending_request(1101, "messages.sendMessage", &[1], 10, None)
        .await
        .expect("insert failed request");
    storage
        .update_pending_status(failed_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");

    let pending_id = storage
        .insert_pending_request(1102, "messages.sendMessage", &[2], 9, None)
        .await
        .expect("insert pending request");

    let expired_id = storage
        .insert_pending_request(1103, "messages.sendMessage", &[3], 8, None)
        .await
        .expect("insert expired request");
    storage
        .update_pending_status(expired_id, PendingRequestStatus::Expired as i32)
        .await
        .expect("mark expired");

    let failed = api
        .get_failed_requests()
        .await
        .expect("query failed requests");
    assert_eq!(failed.len(), 1);
    assert!(failed.iter().any(|item| item.local_request_id == failed_id));
    assert!(!failed
        .iter()
        .any(|item| item.local_request_id == pending_id));
    assert!(!failed
        .iter()
        .any(|item| item.local_request_id == expired_id));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn get_pending_requests_and_count_cover_all_statuses() {
    let db_path = temp_db_path("pending_list_all");
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::success());
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);

    let pending_id = storage
        .insert_pending_request(1201, "messages.sendMessage", &[1], 10, None)
        .await
        .expect("insert pending request");
    let failed_id = storage
        .insert_pending_request(1202, "messages.sendMessage", &[2], 9, None)
        .await
        .expect("insert failed request");
    storage
        .update_pending_status(failed_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");
    let expired_id = storage
        .insert_pending_request(1203, "messages.sendMessage", &[3], 8, None)
        .await
        .expect("insert expired request");
    storage
        .update_pending_status(expired_id, PendingRequestStatus::Expired as i32)
        .await
        .expect("mark expired");

    let pending = api
        .get_pending_requests()
        .await
        .expect("query pending requests");
    assert_eq!(pending.len(), 3);
    assert!(pending
        .iter()
        .any(|item| item.local_request_id == pending_id));
    assert!(pending
        .iter()
        .any(|item| item.local_request_id == failed_id));
    assert!(pending
        .iter()
        .any(|item| item.local_request_id == expired_id));

    let count = api
        .pending_request_count()
        .await
        .expect("query pending request count");
    assert_eq!(count, 3);

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn retry_all_failed_requests_retries_every_failed_request() {
    let db_path = temp_db_path("retry_all_failed");
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::success());
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);

    let failed_id = storage
        .insert_pending_request(1301, "messages.sendMessage", &[1], 10, None)
        .await
        .expect("insert failed request");
    storage
        .update_pending_status(failed_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");

    let second_failed_id = storage
        .insert_pending_request(1302, "messages.sendMessage", &[2], 9, None)
        .await
        .expect("insert second failed request");
    storage
        .update_pending_status(second_failed_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark second failed");

    let retried = api
        .retry_all_failed_requests()
        .await
        .expect("retry all failed requests");
    assert_eq!(retried, 2);

    let pending = storage
        .get_pending_requests()
        .await
        .expect("load pending requests");
    assert!(
        pending
            .iter()
            .all(|request| request.local_request_id != failed_id
                && request.local_request_id != second_failed_id),
        "retried requests should be removed after success"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn retry_failed_request_resends_and_clears_row() {
    let db_path = temp_db_path("retry");
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::success());
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);

    let request_id = storage
        .insert_pending_request(2001, "messages.sendMessage", &[9, 9], 5, None)
        .await
        .expect("insert request");
    storage
        .update_pending_status(request_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark request failed");

    api.retry_failed_request(request_id)
        .await
        .expect("retry should send successfully");

    let pending = storage
        .get_pending_requests()
        .await
        .expect("load pending requests");
    assert!(
        pending
            .iter()
            .all(|request| request.local_request_id != request_id),
        "retried request should be removed after send success"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn cancel_failed_request_deletes_row() {
    let db_path = temp_db_path("cancel");
    let storage_impl =
        Arc::new(RusqliteUpdatesStorage::open(db_path.as_str()).expect("open sqlite storage"));
    let storage: Arc<dyn UpdatesStorage> = storage_impl;
    let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::success());
    let manager = Arc::new(PersistentRequestManager::new(
        storage.clone(),
        rpc,
        3,
        vec![1, 2, 4],
    ));
    let api = SdkApi::with_persistent_request_manager(storage.clone(), manager);

    let request_id = storage
        .insert_pending_request(3001, "messages.deleteMessages", &[3], 1, None)
        .await
        .expect("insert request");
    storage
        .update_pending_status(request_id, PendingRequestStatus::Failed as i32)
        .await
        .expect("mark failed");

    api.cancel_failed_request(request_id)
        .await
        .expect("cancel should delete request");

    let pending = storage
        .get_pending_requests()
        .await
        .expect("load pending requests");
    assert!(
        pending
            .iter()
            .all(|request| request.local_request_id != request_id),
        "cancelled request should be removed"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn send_message_submits_persistent_request_with_serialized_payload() {
    let (api, storage, db_path) = build_wired_api("send_message_submit", true);
    let local_request_id = api
        .send_message(1, 2001, "hello submit")
        .await
        .expect("send message submit");
    let pending = load_pending_by_id(&storage, local_request_id).await;

    assert_eq!(
        pending.method_id,
        ApiMethodId::ApiMessagesSendmessage as i32
    );
    assert_eq!(pending.method_name, "messages.sendMessage");
    assert_eq!(pending.status, PendingRequestStatus::Failed);

    let request = MessagesSendMessageRequest::decode(pending.params_data.as_slice())
        .expect("decode send message request");
    assert_eq!(request.message, "hello submit");
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 2001
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn send_media_submits_persistent_request_with_serialized_payload() {
    let (api, storage, db_path) = build_wired_api("send_media_submit", true);
    let local_request_id = api
        .send_media(1, 2002, sample_input_media(), Some("media caption"))
        .await
        .expect("send media submit");
    let pending = load_pending_by_id(&storage, local_request_id).await;

    assert_eq!(pending.method_id, ApiMethodId::ApiMessagesSendmedia as i32);
    assert_eq!(pending.method_name, "messages.sendMedia");
    assert_eq!(pending.status, PendingRequestStatus::Failed);

    let request =
        im_protocol::protocol::MessagesSendMediaRequest::decode(pending.params_data.as_slice())
            .expect("decode send media request");
    assert_eq!(request.message, "media caption");
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 2002
    ));
    assert!(matches!(
        request.media.as_ref().and_then(|media| media.kind.as_ref()),
        Some(im_protocol::protocol::input_media::Kind::InputMediaEmpty(_))
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn edit_message_submits_persistent_request_with_serialized_payload() {
    let (api, storage, db_path) = build_wired_api("edit_message_submit", true);
    let local_request_id = api
        .edit_message(2, 3001, 77, "edited text")
        .await
        .expect("edit message submit");
    let pending = load_pending_by_id(&storage, local_request_id).await;

    assert_eq!(
        pending.method_id,
        ApiMethodId::ApiMessagesEditmessage as i32
    );
    assert_eq!(pending.method_name, "messages.editMessage");
    assert_eq!(pending.status, PendingRequestStatus::Failed);

    let request = MessagesEditMessageRequest::decode(pending.params_data.as_slice())
        .expect("decode edit message request");
    assert_eq!(request.id, 77);
    assert_eq!(request.message.as_deref(), Some("edited text"));
    assert!(matches!(
        request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChat(value)) if value.chat_id == 3001
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn delete_channel_messages_uses_channels_delete_messages() {
    let (api, storage, db_path) = build_wired_api("delete_channel_submit", true);
    let local_request_id = api
        .delete_messages(3, 9001, &[101, 102], true)
        .await
        .expect("delete channel messages submit");
    let pending = load_pending_by_id(&storage, local_request_id).await;

    assert_eq!(
        pending.method_id,
        ApiMethodId::ApiChannelsDeletemessages as i32
    );
    assert_eq!(pending.method_name, "channels.deleteMessages");
    assert_eq!(pending.status, PendingRequestStatus::Failed);

    let request = ChannelsDeleteMessagesRequest::decode(pending.params_data.as_slice())
        .expect("decode channels delete messages request");
    assert_eq!(request.id, vec![101, 102]);
    assert!(matches!(
        request
            .channel
            .as_ref()
            .and_then(|channel| channel.kind.as_ref()),
        Some(input_channel::Kind::InputChannel(value)) if value.channel_id == 9001
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn forward_messages_submits_persistent_request_with_random_ids() {
    let (api, storage, db_path) = build_wired_api("forward_submit", true);
    let local_request_id = api
        .forward_messages(1, 5001, &[11, 12, 13], 3, 6001)
        .await
        .expect("forward messages submit");
    let pending = load_pending_by_id(&storage, local_request_id).await;

    assert_eq!(
        pending.method_id,
        ApiMethodId::ApiMessagesForwardmessages as i32
    );
    assert_eq!(pending.method_name, "messages.forwardMessages");
    assert_eq!(pending.status, PendingRequestStatus::Failed);

    let request = MessagesForwardMessagesRequest::decode(pending.params_data.as_slice())
        .expect("decode forward messages request");
    assert_eq!(request.id, vec![11, 12, 13]);
    assert_eq!(request.random_id.len(), request.id.len());
    assert!(request
        .random_id
        .windows(2)
        .all(|window| window[1] > window[0]));
    assert!(matches!(
        request.from_peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerUser(value)) if value.user_id == 5001
    ));
    assert!(matches!(
        request.to_peer.as_ref().and_then(|peer| peer.kind.as_ref()),
        Some(input_peer::Kind::InputPeerChannel(value)) if value.channel_id == 6001
    ));

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn send_message_lifecycle_fail_then_retry_success_clears_pending() {
    let rpc_impl = Arc::new(MockRpcTransport::fail_n_then_success(1));
    let (api, storage, db_path, rpc_impl) =
        build_wired_api_with_rpc("send_lifecycle_retry", rpc_impl);

    let local_request_id = api
        .send_message(1, 7001, "lifecycle")
        .await
        .expect("submit send request");
    let pending_before = load_pending_by_id(&storage, local_request_id).await;
    assert_eq!(pending_before.status, PendingRequestStatus::Failed);
    assert_eq!(pending_before.retry_count, 1);

    api.retry_failed_request(local_request_id)
        .await
        .expect("retry should succeed");

    let pending_after = storage
        .get_pending_requests()
        .await
        .expect("load pending requests");
    assert!(
        pending_after
            .iter()
            .all(|request| request.local_request_id != local_request_id),
        "request should be deleted after successful retry"
    );
    assert_eq!(
        rpc_impl.call_count(),
        2,
        "one failed send + one successful retry"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn send_message_success_path_leaves_no_pending_request() {
    let rpc_impl = Arc::new(MockRpcTransport::success());
    let (api, storage, db_path, _rpc_impl) =
        build_wired_api_with_rpc("send_lifecycle_success", rpc_impl);

    let local_request_id = api
        .send_message(1, 8001, "immediate success")
        .await
        .expect("submit send request");

    let pending = storage
        .get_pending_requests()
        .await
        .expect("load pending requests");
    assert!(
        pending
            .iter()
            .all(|request| request.local_request_id != local_request_id),
        "successful immediate send should not keep pending row"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn send_message_lifecycle_fail_then_cancel_clears_pending() {
    let (api, storage, db_path) = build_wired_api("send_lifecycle_cancel", true);

    let local_request_id = api
        .send_message(1, 9001, "cancel lifecycle")
        .await
        .expect("submit send request");
    let pending_before = load_pending_by_id(&storage, local_request_id).await;
    assert_eq!(pending_before.status, PendingRequestStatus::Failed);
    assert_eq!(pending_before.retry_count, 1);

    api.cancel_failed_request(local_request_id)
        .await
        .expect("cancel should remove failed request");

    let pending_after = storage
        .get_pending_requests()
        .await
        .expect("load pending requests");
    assert!(
        pending_after
            .iter()
            .all(|request| request.local_request_id != local_request_id),
        "request should be removed after cancel"
    );

    drop(api);
    drop(storage);
    let _ = std::fs::remove_file(&db_path);
}
