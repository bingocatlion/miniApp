//! Unit tests for `message_ops_handlers` (moved out of the inline `mod tests`; shared stubs and
//! helpers live here, test functions live in per-RPC-area submodules).

use super::*;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::gateway::method_registry::MethodRegistry;
use crate::messaging::gateway::{GatewayAuditLogger, RateLimiter};
use crate::messaging::update_state::UpdateStateManager;
use crate::observability::tracing::UPDATES_WRITE_SPAN;
use crate::repository::chat_channel_entities::{
    AdminLogEventEntity, ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole,
    ChannelType, ChatEntity, ChatParticipantEntity, ChatType, FeedAuthorFollowStateEntity,
    FeedMessageRefEntity, FeedPostInteractionEntity, FeedShareEntity, NewChannelEntity,
    NewChatEntity, NewChatParticipantEntity, ParticipantRole, UpdateChannelEntity,
    UpdateChatEntity,
};
use crate::repository::chat_channel_traits::{
    ChannelFilter, ChannelParticipantRepository, ChannelRepository, ChatFilter,
    ChatParticipantRepository, ChatRepository, ContactRepository, FeedInteractionRepository,
};
use crate::repository::dialog_repository::{paginate_dialog_list, sort_dialog_list};
use crate::repository::{
    NewUserEntity, PagedResult, Pagination, TenantAppMappingEntity, TenantAppMappingFilter,
    TenantAppMappingRepository, UpdateUserEntity, UserEntity, UserFilter, UserRepository,
};
use crate::services::{BillingQuotaConfig, BillingService, InMemoryBillingChecker};
use crate::updates::traits::callbacks::UpdatesCallbackProvider;
use crate::updates::traits::event_bus::UpdatesEventConsumer;
use base64::Engine;
use chrono::Utc;
use im_protocol::protocol;
use im_protocol::protocol::{
    account_password_input_settings, account_privacy_rules, account_tmp_password, auth_sent_code,
    chat_full, contact_status, contacts_blocked, contacts_contacts, contacts_imported_contacts,
    email_verification, email_verify_purpose, encrypted_file, global_privacy_settings,
    imported_contact, input_channel, input_check_password_srp, input_contact, input_file,
    input_media, input_notify_peer, input_peer, input_peer_notify_settings, input_photo,
    input_privacy_key, input_privacy_rule, input_reply_to, input_single_media, input_user,
    message_action, message_peer_reaction, messages_affected_history, messages_affected_messages,
    messages_chat_full, messages_chats, messages_dialogs, messages_discussion_message,
    messages_emoji_groups, messages_faved_stickers, messages_featured_stickers,
    messages_found_sticker_sets, messages_saved_dialogs, messages_sticker_set,
    peer_notify_settings, peer_settings, photo, photos_photo, photos_photos, privacy_rule,
    reaction, received_notify_message, send_message_action, uk_message, user, user_full,
    user_status, users_user_full, AccountChangePhoneRequest, AccountCheckUsernameRequest,
    AccountCheckUsernameResponse, AccountConfirmPasswordEmailRequest, AccountConfirmPhoneRequest,
    AccountDeleteAccountRequest, AccountDeleteAccountResponse, AccountGetAuthorizationsRequest,
    AccountGetGlobalPrivacySettingsRequest, AccountGetGlobalPrivacySettingsResponse,
    AccountGetNotifySettingsRequest, AccountGetNotifySettingsResponse, AccountGetPasswordRequest,
    AccountGetPasswordSettingsRequest, AccountGetPrivacyRequest, AccountGetPrivacyResponse,
    AccountGetTmpPasswordRequest, AccountGetTmpPasswordResponse, AccountPasswordInputSettings,
    AccountPasswordInputSettingsCtor, AccountResendPasswordEmailRequest,
    AccountResetAuthorizationRequest, AccountResetNotifySettingsRequest,
    AccountResetNotifySettingsResponse, AccountSendChangePhoneCodeRequest,
    AccountSendConfirmPhoneCodeRequest, AccountSendVerifyEmailCodeRequest,
    AccountSendVerifyPhoneCodeRequest, AccountSetGlobalPrivacySettingsRequest,
    AccountSetGlobalPrivacySettingsResponse, AccountSetPrivacyRequest, AccountSetPrivacyResponse,
    AccountTmpPasswordCtor, AccountUpdateNotifySettingsRequest,
    AccountUpdateNotifySettingsResponse, AccountUpdatePasswordSettingsRequest,
    AccountUpdateProfileRequest, AccountUpdateProfileResponse, AccountUpdateStatusRequest,
    AccountUpdateUsernameRequest, AccountUpdateUsernameResponse, AccountVerifyEmailRequest,
    AccountVerifyPhoneRequest, AuthSentCodeCtor, ChannelsReadMessageContentsRequest,
    ChannelsReadMessageContentsResponse, ContactsBlockRequest, ContactsBlockResponse,
    ContactsDeleteContactsRequest, ContactsDeleteContactsResponse, ContactsGetBlockedRequest,
    ContactsGetBlockedResponse, ContactsGetContactsRequest, ContactsGetContactsResponse,
    ContactsGetStatusesRequest, ContactsGetStatusesResponse, ContactsImportContactsRequest,
    ContactsImportContactsResponse, ContactsUnblockRequest, ContactsUnblockResponse,
    EmailVerification, EmailVerificationCodeCtor, EmailVerifyPurpose,
    EmailVerifyPurposeLoginChangeCtor, FeedSourceRef, FoldersEditPeerFoldersRequest,
    FoldersEditPeerFoldersResponse, GlobalPrivacySettings, GlobalPrivacySettingsCtor,
    ImportedContactCtor, InputChannel, InputChannelCtor, InputCheckPasswordEmptyCtor,
    InputCheckPasswordSrp, InputContact, InputDocument, InputDocumentCtor, InputFile,
    InputFileCtor, InputFolderPeerCtor, InputMedia, InputMediaFeedCtor, InputNotifyPeer,
    InputNotifyPeerCtor, InputPeer, InputPeerChannelCtor, InputPeerChatCtor,
    InputPeerNotifySettings, InputPeerNotifySettingsCtor, InputPeerSelfCtor, InputPeerUserCtor,
    InputPhoneContactCtor, InputPhoto, InputPhotoCtor, InputPrivacyKey,
    InputPrivacyKeyStatusTimestampCtor, InputPrivacyRule, InputPrivacyValueAllowAllCtor,
    InputPrivacyValueAllowUsersCtor, InputPrivacyValueDisallowContactsCtor, InputReplyTo,
    InputReplyToMessageCtor, InputSingleMedia, InputSingleMediaCtor, InputStickeredMedia,
    InputStickeredMediaDocumentCtor, InputUser, InputUserCtor, MessageActionScreenshotTakenCtor,
    MessagePeerReaction, MessagePeerReactionCtor, MessageReactions, MessageReactionsCtor,
    MessagesClearAllDraftsRequest, MessagesClearRecentReactionsRequest,
    MessagesClearRecentStickersRequest, MessagesForwardMessagesRequest,
    MessagesForwardMessagesResponse, MessagesGetAllStickersRequest, MessagesGetAllStickersResponse,
    MessagesGetArchivedStickersRequest, MessagesGetAttachedStickersRequest,
    MessagesGetChatsRequest, MessagesGetChatsResponse, MessagesGetCustomEmojiDocumentsRequest,
    MessagesGetDialogsRequest, MessagesGetDialogsResponse, MessagesGetDiscussionMessageRequest,
    MessagesGetDiscussionMessageResponse, MessagesGetEmojiGroupsRequest,
    MessagesGetEmojiStatusGroupsRequest, MessagesGetEmojiStickersRequest,
    MessagesGetFeaturedEmojiStickersRequest, MessagesGetFullChatRequest,
    MessagesGetFullChatResponse, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetMaskStickersRequest, MessagesGetOldFeaturedStickersRequest,
    MessagesGetPinnedSavedDialogsRequest, MessagesGetPinnedSavedDialogsResponse,
    MessagesGetRecentLocationsRequest, MessagesGetRecentLocationsResponse,
    MessagesGetRepliesRequest, MessagesGetRepliesResponse, MessagesGetSavedDialogsByIdRequest,
    MessagesGetSavedDialogsByIdResponse, MessagesGetSavedDialogsRequest,
    MessagesGetSavedDialogsResponse, MessagesGetStickerSetRequest,
    MessagesGetUnreadMentionsRequest, MessagesGetUnreadMentionsResponse,
    MessagesReadDiscussionRequest, MessagesReadFeaturedStickersRequest,
    MessagesReadHistoryResponse, MessagesReadMentionsRequest, MessagesReadMessageContentsRequest,
    MessagesReadMessageContentsResponse, MessagesReceivedMessagesRequest,
    MessagesReceivedMessagesResponse, MessagesReorderPinnedSavedDialogsRequest,
    MessagesSaveRecentStickerRequest, MessagesSearchStickerSetsRequest, MessagesSendMediaRequest,
    MessagesSendMediaResponse, MessagesSendMessageRequest, MessagesSendMessageResponse,
    MessagesSendMultiMediaRequest, MessagesSendMultiMediaResponse, MessagesSendReactionRequest,
    MessagesSendReactionResponse, MessagesSendScreenshotNotificationRequest,
    MessagesSendScreenshotNotificationResponse, MessagesSetTypingRequest,
    MessagesSetTypingResponse, MessagesToggleSavedDialogPinRequest,
    MessagesUploadEncryptedFileRequest, MessagesUploadEncryptedFileResponse,
    PeerNotifySettingsCtor, PeerSettingsCtor, PhotoEmptyCtor, PhotosDeletePhotosRequest,
    PhotosDeletePhotosResponse, PhotosGetUserPhotosRequest, PhotosGetUserPhotosResponse,
    PhotosUpdateProfilePhotoRequest, PhotosUpdateProfilePhotoResponse,
    PhotosUploadProfilePhotoRequest, PhotosUploadProfilePhotoResponse, PrivacyValueAllowAllCtor,
    PrivacyValueAllowUsersCtor, PrivacyValueDisallowContactsCtor, Reaction, ReactionEmojiCtor,
    ReceivedNotifyMessageCtor, SendMessageAction, SendMessageTypingActionCtor, UkUpdate,
    UpdateChannelReadMessagesContentsCtor, UpdateChannelTooLongCtor, UpdateChannelUserTypingCtor,
    UpdateFolderPeersCtor, UpdateMessageReactionsCtor, UpdatePtsChangedCtor,
    UpdateReadChannelInboxCtor, UpdateReadHistoryInboxCtor, UpdateReadMessagesContentsCtor,
    UpdateUserTypingCtor, UpdatesGetDifferenceRequest, UserCtor, UserEmptyCtor, UserFullCtor,
    UsersGetFullUserRequest, UsersGetFullUserResponse, UsersUserFullCtor,
};
use im_protocol::RpcContext;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};
use std::thread;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::Subscriber;
use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
use tracing_subscriber::Layer;
use uuid::Uuid;

struct TestTenantAppMappingRepository {
    mapped: bool,
}

#[async_trait::async_trait]
impl TenantAppMappingRepository for TestTenantAppMappingRepository {
    async fn list(
        &self,
        _filter: TenantAppMappingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
        let items = self
            .mapped
            .then(|| TenantAppMappingEntity {
                tenant_id: Uuid::nil(),
                tenant_name: "test-tenant".to_string(),
                tenant_domain: "test.invalid".to_string(),
                tenant_status: "active".to_string(),
                app_id: 1,
                label: None,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
            .into_iter()
            .collect::<Vec<_>>();
        Ok(PagedResult::new(
            items.clone(),
            items.len() as i64,
            &pagination,
        ))
    }

    async fn upsert(
        &self,
        _tenant_id: Uuid,
        _app_id: i64,
        _label: Option<String>,
    ) -> Result<(), RepositoryError> {
        unreachable!("message operation tests only read tenant app mappings")
    }

    async fn delete(&self, _tenant_id: Uuid, _app_id: i64) -> Result<usize, RepositoryError> {
        unreachable!("message operation tests only read tenant app mappings")
    }

    async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
        unreachable!("message operation tests only read tenant app mappings")
    }
}

fn mapped_tenant_app_mappings() -> Arc<dyn TenantAppMappingRepository> {
    Arc::new(TestTenantAppMappingRepository { mapped: true })
}

#[derive(Debug, Clone, Default)]
struct CapturedSpan {
    name: String,
    fields: HashMap<String, String>,
}

#[derive(Clone, Default)]
struct CaptureLayer {
    spans: Arc<Mutex<Vec<CapturedSpan>>>,
    span_indexes: Arc<Mutex<HashMap<Id, usize>>>,
}

impl CaptureLayer {
    fn spans_named(&self, name: &str) -> Vec<CapturedSpan> {
        self.spans
            .lock()
            .unwrap()
            .iter()
            .filter(|span| span.name == name)
            .cloned()
            .collect()
    }
}

impl<S> Layer<S> for CaptureLayer
where
    S: Subscriber,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: LayerContext<'_, S>) {
        let mut visitor = FieldCaptureVisitor::default();
        attrs.record(&mut visitor);
        let mut spans = self.spans.lock().unwrap();
        let index = spans.len();
        spans.push(CapturedSpan {
            name: attrs.metadata().name().to_string(),
            fields: visitor.fields,
        });
        self.span_indexes.lock().unwrap().insert(_id.clone(), index);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, _ctx: LayerContext<'_, S>) {
        let mut visitor = FieldCaptureVisitor::default();
        values.record(&mut visitor);
        if visitor.fields.is_empty() {
            return;
        }
        let Some(index) = self.span_indexes.lock().unwrap().get(id).copied() else {
            return;
        };
        if let Some(span) = self.spans.lock().unwrap().get_mut(index) {
            span.fields.extend(visitor.fields);
        }
    }
}

#[derive(Default)]
struct FieldCaptureVisitor {
    fields: HashMap<String, String>,
}

impl Visit for FieldCaptureVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().to_string(), format!("{value:?}"));
    }
}

#[derive(Default)]
struct StubChatRepo {
    by_user: RwLock<HashMap<i64, Vec<ChatEntity>>>,
    by_app_user: RwLock<HashMap<(i64, i64), Vec<ChatEntity>>>,
    by_id: RwLock<HashMap<i64, ChatEntity>>,
}

impl StubChatRepo {
    fn with_user_chats(user_id: i64, chats: Vec<ChatEntity>) -> Self {
        let mut by_user = HashMap::new();
        by_user.insert(user_id, chats.clone());
        let mut by_app_user = HashMap::new();
        by_app_user.insert(
            (crate::config::get_default_app_id(), user_id),
            chats.clone(),
        );
        let by_id = chats.into_iter().map(|chat| (chat.id, chat)).collect();
        Self {
            by_user: RwLock::new(by_user),
            by_app_user: RwLock::new(by_app_user),
            by_id: RwLock::new(by_id),
        }
    }

    fn with_app_user_chats(entries: Vec<(i64, i64, Vec<ChatEntity>)>) -> Self {
        let mut by_app_user = HashMap::new();
        let mut by_id = HashMap::new();
        for (app_id, user_id, chats) in entries {
            for chat in &chats {
                by_id.insert(chat.id, chat.clone());
            }
            by_app_user.insert((app_id, user_id), chats);
        }
        Self {
            by_user: RwLock::new(HashMap::new()),
            by_app_user: RwLock::new(by_app_user),
            by_id: RwLock::new(by_id),
        }
    }

    fn with_unscoped_and_app_user_chats(
        user_id: i64,
        unscoped_chats: Vec<ChatEntity>,
        scoped_entries: Vec<(i64, i64, Vec<ChatEntity>)>,
    ) -> Self {
        let mut by_user = HashMap::new();
        by_user.insert(user_id, unscoped_chats);
        let mut by_app_user = HashMap::new();
        let mut by_id = HashMap::new();
        for (app_id, scoped_user_id, chats) in scoped_entries {
            for chat in &chats {
                by_id.insert(chat.id, chat.clone());
            }
            by_app_user.insert((app_id, scoped_user_id), chats);
        }
        Self {
            by_user: RwLock::new(by_user),
            by_app_user: RwLock::new(by_app_user),
            by_id: RwLock::new(by_id),
        }
    }

    fn with_user_chats_and_lookup(
        user_id: i64,
        chats: Vec<ChatEntity>,
        lookup_chats: Vec<ChatEntity>,
    ) -> Self {
        let mut by_user = HashMap::new();
        by_user.insert(user_id, chats.clone());
        let mut by_app_user = HashMap::new();
        by_app_user.insert((crate::config::get_default_app_id(), user_id), chats);
        let mut by_id = HashMap::new();
        let mut scoped_lookup = Vec::new();
        for chat in lookup_chats {
            by_id.insert(chat.id, chat.clone());
            scoped_lookup.push(chat);
        }
        by_app_user.insert(
            (crate::config::get_default_app_id(), user_id),
            scoped_lookup,
        );
        Self {
            by_user: RwLock::new(by_user),
            by_app_user: RwLock::new(by_app_user),
            by_id: RwLock::new(by_id),
        }
    }
}

#[async_trait::async_trait]
impl ChatRepository for StubChatRepo {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError> {
        if let Some(chat) = self.by_id.read().expect("lock poisoned").get(&id).cloned() {
            return Ok(Some(chat));
        }
        Ok(self
            .by_user
            .read()
            .expect("lock poisoned")
            .values()
            .flat_map(|items| items.iter())
            .find(|item| item.id == id)
            .cloned())
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChatEntity>, RepositoryError> {
        Ok(self
            .by_app_user
            .read()
            .expect("lock poisoned")
            .iter()
            .filter(|((stored_app_id, _), _)| *stored_app_id == app_id)
            .flat_map(|(_, chats)| chats.iter())
            .find(|chat| chat.id == id)
            .cloned())
    }

    async fn create(&self, _chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "create unsupported in StubChatRepo".to_string(),
        ))
    }

    async fn update(
        &self,
        _id: i64,
        _update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "update unsupported in StubChatRepo".to_string(),
        ))
    }

    async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
        Ok(self
            .by_user
            .read()
            .expect("lock poisoned")
            .get(&user_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Vec<ChatEntity>, RepositoryError> {
        Ok(self
            .by_app_user
            .read()
            .expect("lock poisoned")
            .get(&(app_id, user_id))
            .cloned()
            .unwrap_or_default())
    }

    async fn search(
        &self,
        _query: &str,
        _filter: ChatFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
        let chats = self
            .by_user
            .read()
            .expect("lock poisoned")
            .values()
            .flat_map(|items| items.iter().cloned())
            .collect::<Vec<_>>();
        Ok(PagedResult {
            total: chats.len() as i64,
            items: chats,
            page: pagination.page.max(1),
            page_size: pagination.page_size.max(1),
        })
    }

    async fn increment_pts(&self, _chat_id: i64) -> Result<i64, RepositoryError> {
        Ok(1)
    }

    async fn update_participant_count(
        &self,
        _chat_id: i64,
        _delta: i32,
    ) -> Result<i32, RepositoryError> {
        Ok(0)
    }
}

#[derive(Default)]
struct StubChatParticipantRepo {
    by_chat: RwLock<HashMap<i64, Vec<ChatParticipantEntity>>>,
}

impl StubChatParticipantRepo {
    fn with_participants(participants_by_chat: Vec<(i64, Vec<ChatParticipantEntity>)>) -> Self {
        Self {
            by_chat: RwLock::new(participants_by_chat.into_iter().collect()),
        }
    }
}

#[async_trait::async_trait]
impl ChatParticipantRepository for StubChatParticipantRepo {
    async fn add(
        &self,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        Ok(ChatParticipantEntity {
            chat_id: participant.chat_id,
            user_id: participant.user_id,
            role: participant.role,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: participant.inviter_id,
            joined_at: Utc::now(),
        })
    }

    async fn remove(&self, _chat_id: i64, _user_id: i64) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn get(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        Ok(self
            .by_chat
            .read()
            .expect("lock poisoned")
            .get(&chat_id)
            .and_then(|items| items.iter().find(|item| item.user_id == user_id).cloned()))
    }

    async fn list_by_chat(
        &self,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        let participants = self
            .by_chat
            .read()
            .expect("lock poisoned")
            .get(&chat_id)
            .cloned()
            .unwrap_or_default();
        Ok(PagedResult {
            total: participants.len() as i64,
            items: participants,
            page: pagination.page.max(1),
            page_size: pagination.page_size.max(1),
        })
    }

    async fn count(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        Ok(self
            .by_chat
            .read()
            .expect("lock poisoned")
            .get(&chat_id)
            .map(|items| items.len() as i64)
            .unwrap_or(0))
    }

    async fn update_role(
        &self,
        _chat_id: i64,
        _user_id: i64,
        _role: ParticipantRole,
        _admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        Ok(self
            .by_chat
            .read()
            .expect("lock poisoned")
            .get(&chat_id)
            .map(|items| items.iter().any(|item| item.user_id == user_id))
            .unwrap_or(false))
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        if app_id != crate::config::get_default_app_id() {
            return Ok(false);
        }
        self.is_member(chat_id, user_id).await
    }
}

fn chat_participant_repo_with_member(
    chat_id: i64,
    user_id: i64,
) -> Arc<dyn ChatParticipantRepository> {
    Arc::new(StubChatParticipantRepo::with_participants(vec![(
        chat_id,
        vec![ChatParticipantEntity {
            chat_id,
            user_id,
            role: ParticipantRole::Member,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: Utc::now(),
        }],
    )]))
}

#[derive(Default)]
struct StubChannelRepo {
    by_id: RwLock<HashMap<i64, ChannelEntity>>,
    by_app_id: RwLock<HashMap<(i64, i64), ChannelEntity>>,
}

impl StubChannelRepo {
    fn with_channels(channels: Vec<ChannelEntity>) -> Self {
        let by_id = channels
            .iter()
            .map(|channel| (channel.id, channel.clone()))
            .collect();
        let by_app_id = channels
            .into_iter()
            .map(|channel| ((crate::config::get_default_app_id(), channel.id), channel))
            .collect();
        Self {
            by_id: RwLock::new(by_id),
            by_app_id: RwLock::new(by_app_id),
        }
    }

    fn with_unscoped_and_app_channels(
        unscoped_channels: Vec<ChannelEntity>,
        scoped_entries: Vec<(i64, Vec<ChannelEntity>)>,
    ) -> Self {
        let by_id = unscoped_channels
            .into_iter()
            .map(|channel| (channel.id, channel))
            .collect();
        let mut by_app_id = HashMap::new();
        for (app_id, channels) in scoped_entries {
            for channel in channels {
                by_app_id.insert((app_id, channel.id), channel);
            }
        }
        Self {
            by_id: RwLock::new(by_id),
            by_app_id: RwLock::new(by_app_id),
        }
    }
}

#[async_trait::async_trait]
impl ChannelRepository for StubChannelRepo {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
        Ok(self.by_id.read().expect("lock poisoned").get(&id).cloned())
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        Ok(self
            .by_app_id
            .read()
            .expect("lock poisoned")
            .get(&(app_id, id))
            .cloned())
    }

    async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
        let guard = self.by_id.read().expect("lock poisoned");
        let mut seen_ids = HashSet::new();
        let mut items = Vec::new();
        for id in ids {
            if !seen_ids.insert(*id) {
                continue;
            }
            if let Some(channel) = guard.get(id) {
                if channel.deleted_at.is_none() {
                    items.push(channel.clone());
                }
            }
        }
        Ok(items)
    }

    async fn list_by_ids_for_app(
        &self,
        app_id: i64,
        ids: &[i64],
    ) -> Result<Vec<ChannelEntity>, RepositoryError> {
        let guard = self.by_app_id.read().expect("lock poisoned");
        let mut seen_ids = HashSet::new();
        Ok(ids
            .iter()
            .filter(|id| seen_ids.insert(**id))
            .filter_map(|id| guard.get(&(app_id, *id)).cloned())
            .filter(|channel| channel.deleted_at.is_none())
            .collect())
    }

    async fn list_by_creator_for_app(
        &self,
        app_id: i64,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        let mut items = self
            .by_app_id
            .read()
            .expect("lock poisoned")
            .iter()
            .filter(|((stored_app_id, _), channel)| {
                *stored_app_id == app_id
                    && channel.creator_id == creator_id
                    && channel.deleted_at.is_none()
            })
            .map(|(_, channel)| channel.clone())
            .collect::<Vec<_>>();
        items.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let total = items.len() as i64;
        Ok(PagedResult {
            items: items
                .into_iter()
                .skip(((page - 1) * page_size) as usize)
                .take(page_size as usize)
                .collect(),
            total,
            page,
            page_size,
        })
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        Ok(self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .find(|channel| channel.username.as_deref() == Some(username))
            .cloned())
    }

    async fn create(&self, _channel: NewChannelEntity) -> Result<ChannelEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "create unsupported in StubChannelRepo".to_string(),
        ))
    }

    async fn update(
        &self,
        _id: i64,
        _update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "update unsupported in StubChannelRepo".to_string(),
        ))
    }

    async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn username_exists(&self, username: &str) -> Result<bool, RepositoryError> {
        Ok(self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .any(|channel| channel.username.as_deref() == Some(username)))
    }

    async fn increment_pts(&self, _channel_id: i64) -> Result<i64, RepositoryError> {
        Ok(1)
    }

    async fn update_participant_count(
        &self,
        _channel_id: i64,
        _delta: i32,
    ) -> Result<i32, RepositoryError> {
        Ok(0)
    }

    async fn search(
        &self,
        query: &str,
        filter: ChannelFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        let mut items = self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|channel| channel.deleted_at.is_none())
            .filter(|channel| {
                filter
                    .creator_id
                    .map(|creator_id| channel.creator_id == creator_id)
                    .unwrap_or(true)
            })
            .filter(|channel| {
                filter
                    .channel_type
                    .as_ref()
                    .map(|channel_type| &channel.channel_type == channel_type)
                    .unwrap_or(true)
            })
            .filter(|channel| {
                filter
                    .forum_enabled
                    .map(|forum_enabled| channel.forum_enabled == forum_enabled)
                    .unwrap_or(true)
            })
            .filter(|channel| {
                filter
                    .username
                    .as_ref()
                    .map(|username| channel.username.as_deref() == Some(username.as_str()))
                    .unwrap_or(true)
            })
            .filter(|channel| {
                query.is_empty()
                    || channel.title.to_lowercase().contains(&query.to_lowercase())
                    || channel
                        .about
                        .as_ref()
                        .map(|about| about.to_lowercase().contains(&query.to_lowercase()))
                        .unwrap_or(false)
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));

        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let total = items.len() as i64;
        let paged_items = items
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect::<Vec<_>>();
        Ok(PagedResult {
            items: paged_items,
            total,
            page,
            page_size,
        })
    }
}

#[derive(Default)]
struct StubChannelParticipantRepo {
    by_pair: RwLock<HashMap<(i64, i64), ChannelParticipantEntity>>,
    by_app_pair: RwLock<HashMap<(i64, i64, i64), ChannelParticipantEntity>>,
}

impl StubChannelParticipantRepo {
    fn with_participants(participants: Vec<ChannelParticipantEntity>) -> Self {
        let by_pair = participants
            .iter()
            .map(|participant| {
                (
                    (participant.channel_id, participant.user_id),
                    participant.clone(),
                )
            })
            .collect();
        let by_app_pair = participants
            .into_iter()
            .map(|participant| {
                (
                    (
                        crate::config::get_default_app_id(),
                        participant.channel_id,
                        participant.user_id,
                    ),
                    participant,
                )
            })
            .collect();
        Self {
            by_pair: RwLock::new(by_pair),
            by_app_pair: RwLock::new(by_app_pair),
        }
    }

    fn with_unscoped_and_app_participants(
        unscoped_participants: Vec<ChannelParticipantEntity>,
        scoped_entries: Vec<(i64, Vec<ChannelParticipantEntity>)>,
    ) -> Self {
        let by_pair = unscoped_participants
            .into_iter()
            .map(|participant| ((participant.channel_id, participant.user_id), participant))
            .collect();
        let mut by_app_pair = HashMap::new();
        for (app_id, participants) in scoped_entries {
            for participant in participants {
                by_app_pair.insert(
                    (app_id, participant.channel_id, participant.user_id),
                    participant,
                );
            }
        }
        Self {
            by_pair: RwLock::new(by_pair),
            by_app_pair: RwLock::new(by_app_pair),
        }
    }
}

fn channel_participant_repo_with_member(
    channel_id: i64,
    user_id: i64,
) -> Arc<dyn ChannelParticipantRepository> {
    Arc::new(StubChannelParticipantRepo::with_participants(vec![
        ChannelParticipantEntity {
            channel_id,
            user_id,
            role: ChannelParticipantRole::Subscriber,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: None,
            joined_at: Utc::now(),
            banned_until: None,
        },
    ]))
}

#[async_trait::async_trait]
impl ChannelParticipantRepository for StubChannelParticipantRepo {
    async fn add(
        &self,
        participant: crate::repository::chat_channel_entities::NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        let entity = ChannelParticipantEntity {
            channel_id: participant.channel_id,
            user_id: participant.user_id,
            role: participant.role,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: participant.inviter_id,
            joined_at: Utc::now(),
            banned_until: None,
        };
        self.by_pair
            .write()
            .expect("lock poisoned")
            .insert((entity.channel_id, entity.user_id), entity.clone());
        Ok(entity)
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        self.by_pair
            .write()
            .expect("lock poisoned")
            .remove(&(channel_id, user_id));
        Ok(())
    }

    async fn get(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        Ok(self
            .by_pair
            .read()
            .expect("lock poisoned")
            .get(&(channel_id, user_id))
            .cloned())
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        let mut items = self
            .by_pair
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|participant| participant.channel_id == channel_id)
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| left.joined_at.cmp(&right.joined_at));
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let total = items.len() as i64;
        let paged_items = items
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect::<Vec<_>>();
        Ok(PagedResult {
            items: paged_items,
            total,
            page,
            page_size,
        })
    }

    async fn list_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        let mut items = self
            .by_pair
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|participant| {
                participant.user_id == user_id && participant.role != ChannelParticipantRole::Banned
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| right.joined_at.cmp(&left.joined_at));

        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let total = items.len() as i64;
        let paged_items = items
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect::<Vec<_>>();
        Ok(PagedResult {
            items: paged_items,
            total,
            page,
            page_size,
        })
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        let mut items = self
            .by_app_pair
            .read()
            .expect("lock poisoned")
            .iter()
            .filter(|((stored_app_id, _, stored_user_id), participant)| {
                *stored_app_id == app_id
                    && *stored_user_id == user_id
                    && participant.role != ChannelParticipantRole::Banned
            })
            .map(|(_, participant)| participant.clone())
            .collect::<Vec<_>>();
        items.sort_by(|left, right| right.joined_at.cmp(&left.joined_at));
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let total = items.len() as i64;
        Ok(PagedResult {
            items: items
                .into_iter()
                .skip(((page - 1) * page_size) as usize)
                .take(page_size as usize)
                .collect(),
            total,
            page,
            page_size,
        })
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        Ok(self
            .by_pair
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|participant| {
                participant.channel_id == channel_id
                    && participant.role != ChannelParticipantRole::Banned
            })
            .count() as i64)
    }

    async fn update_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        if let Some(participant) = self
            .by_pair
            .write()
            .expect("lock poisoned")
            .get_mut(&(channel_id, user_id))
        {
            participant.role = role;
            participant.admin_rights = admin_rights;
            participant.banned_rights = banned_rights;
            if role != ChannelParticipantRole::Banned {
                participant.banned_until = None;
            }
        }
        Ok(())
    }

    async fn set_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError> {
        let mut guard = self.by_pair.write().expect("lock poisoned");
        if banned_rights == 0 && banned_until.is_none() {
            if let Some(participant) = guard.get_mut(&(channel_id, user_id)) {
                participant.role = ChannelParticipantRole::Subscriber;
                participant.banned_rights = 0;
                participant.banned_until = None;
            }
            return Ok(());
        }
        guard.insert(
            (channel_id, user_id),
            ChannelParticipantEntity {
                channel_id,
                user_id,
                role: ChannelParticipantRole::Banned,
                admin_rights: 0,
                banned_rights,
                inviter_id: None,
                joined_at: Utc::now(),
                banned_until,
            },
        );
        Ok(())
    }

    async fn is_member(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        Ok(self
            .by_pair
            .read()
            .expect("lock poisoned")
            .get(&(channel_id, user_id))
            .map(|participant| participant.role != ChannelParticipantRole::Banned)
            .unwrap_or(false))
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Ok(self
            .by_app_pair
            .read()
            .expect("lock poisoned")
            .get(&(app_id, channel_id, user_id))
            .map(|participant| participant.role != ChannelParticipantRole::Banned)
            .unwrap_or(false))
    }
}

#[derive(Default)]
struct StubContactRepo {
    by_user: RwLock<HashMap<i64, BTreeSet<i64>>>,
    blocked_by_user: RwLock<HashMap<i64, BTreeSet<i64>>>,
    privacy_rules: RwLock<HashMap<(i64, String), Vec<PrivacyRuleEntity>>>,
}

#[derive(Default)]
struct StubDialogRepo {
    by_key: RwLock<
        HashMap<(i64, Option<i64>, String, i64), crate::repository::dialog_repository::DialogData>,
    >,
}

impl StubDialogRepo {
    fn with_dialogs(dialogs: Vec<crate::repository::dialog_repository::DialogData>) -> Self {
        let mut by_key = HashMap::new();
        for dialog in dialogs {
            by_key.insert(
                (
                    dialog.app_id,
                    dialog.owner_user_id,
                    dialog.peer_type.clone(),
                    dialog.peer_id,
                ),
                dialog,
            );
        }
        Self {
            by_key: RwLock::new(by_key),
        }
    }
}

impl DialogRepository for StubDialogRepo {
    fn upsert_dialog(
        &self,
        dialog: &crate::repository::dialog_repository::DialogData,
    ) -> ProtocolResult<()> {
        self.by_key.write().expect("lock poisoned").insert(
            (
                dialog.app_id,
                dialog.owner_user_id,
                dialog.peer_type.clone(),
                dialog.peer_id,
            ),
            dialog.clone(),
        );
        Ok(())
    }

    fn get_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<crate::repository::dialog_repository::DialogData>> {
        Ok(self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .find(|dialog| {
                dialog.app_id == app_id
                    && dialog.peer_type == peer_type
                    && dialog.peer_id == peer_id
            })
            .cloned())
    }

    fn get_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<crate::repository::dialog_repository::DialogData>> {
        Ok(self
            .by_key
            .read()
            .expect("lock poisoned")
            .get(&(app_id, owner_user_id, peer_type.to_string(), peer_id))
            .cloned())
    }

    fn get_pinned_dialogs(
        &self,
        app_id: i64,
        limit: i32,
    ) -> ProtocolResult<Vec<crate::repository::dialog_repository::DialogData>> {
        let mut dialogs = self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|d| d.app_id == app_id && d.pinned_order.is_some())
            .cloned()
            .collect::<Vec<_>>();
        dialogs.sort_by_key(|d| d.pinned_order.unwrap_or(i32::MAX));
        dialogs.truncate(limit.max(0) as usize);
        Ok(dialogs)
    }

    fn list_dialogs_by_folder(
        &self,
        app_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<crate::repository::dialog_repository::DialogData>> {
        let mut dialogs = self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|d| d.app_id == app_id && d.folder_id == folder_id)
            .cloned()
            .collect::<Vec<_>>();
        sort_dialog_list(&mut dialogs);
        if limit > 0 && dialogs.len() > limit as usize {
            dialogs.truncate(limit as usize);
        }
        Ok(dialogs)
    }

    fn list_all_dialogs(
        &self,
        app_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<crate::repository::dialog_repository::DialogData>> {
        let mut dialogs = self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|d| d.app_id == app_id)
            .cloned()
            .collect::<Vec<_>>();
        Ok(paginate_dialog_list(
            std::mem::take(&mut dialogs),
            offset,
            limit,
        ))
    }

    fn list_all_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<crate::repository::dialog_repository::DialogData>> {
        let dialogs = self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|d| {
                d.app_id == app_id
                    && (d.owner_user_id == Some(owner_user_id)
                        || (d.owner_user_id.is_none() && d.peer_type != "user"))
            })
            .cloned()
            .collect::<Vec<_>>();
        Ok(paginate_dialog_list(dialogs, offset, limit))
    }

    fn update_pinned_order(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        let mut guard = self.by_key.write().expect("lock poisoned");
        let key = (app_id, None, peer_type.to_string(), peer_id);
        let entry =
            guard
                .entry(key)
                .or_insert_with(|| crate::repository::dialog_repository::DialogData {
                    app_id,
                    owner_user_id: None,
                    peer_type: peer_type.to_string(),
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
                });
        entry.pinned_order = pinned_order;
        Ok(())
    }

    fn bulk_update_pinned_orders(
        &self,
        app_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()> {
        for (peer_type, peer_id, pinned_order) in updates {
            self.update_pinned_order(app_id, &peer_type, peer_id, Some(pinned_order))?;
        }
        Ok(())
    }

    fn update_dialog_fields(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        unread_count: Option<i32>,
        read_inbox_max: Option<i64>,
        pts: Option<i64>,
        folder_id: Option<i32>,
    ) -> ProtocolResult<()> {
        let mut guard = self.by_key.write().expect("lock poisoned");
        if let Some(dialog) = guard.values_mut().find(|dialog| {
            dialog.app_id == app_id && dialog.peer_type == peer_type && dialog.peer_id == peer_id
        }) {
            if let Some(v) = unread_count {
                dialog.unread_count = v;
            }
            if let Some(v) = read_inbox_max {
                dialog.read_inbox_max = v;
            }
            if let Some(v) = pts {
                dialog.pts = v;
            }
            if let Some(v) = folder_id {
                dialog.folder_id = v;
            }
        }
        Ok(())
    }

    fn delete_dialog(&self, app_id: i64, peer_type: &str, peer_id: i64) -> ProtocolResult<()> {
        self.by_key.write().expect("lock poisoned").retain(
            |(_, _, stored_peer_type, stored_peer_id), dialog| {
                !(dialog.app_id == app_id
                    && stored_peer_type == peer_type
                    && *stored_peer_id == peer_id)
            },
        );
        Ok(())
    }

    fn delete_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<()> {
        let mut guard = self.by_key.write().expect("lock poisoned");
        if peer_type == "user" {
            let target_key = (app_id, owner_user_id, peer_type.to_string(), peer_id);
            if guard.remove(&target_key).is_none() && owner_user_id.is_some() {
                guard.remove(&(app_id, None, peer_type.to_string(), peer_id));
            }
            return Ok(());
        }
        guard.retain(|(_, _, stored_peer_type, stored_peer_id), dialog| {
            !(dialog.app_id == app_id
                && stored_peer_type == peer_type
                && *stored_peer_id == peer_id)
        });
        Ok(())
    }

    fn get_next_pinned_order(&self, app_id: i64) -> ProtocolResult<i32> {
        let max = self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|d| d.app_id == app_id)
            .filter_map(|d| d.pinned_order)
            .max()
            .unwrap_or(0);
        Ok(max + 1)
    }

    fn count_dialogs(&self, app_id: i64) -> ProtocolResult<i64> {
        Ok(self
            .by_key
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|d| d.app_id == app_id)
            .count() as i64)
    }
}

#[async_trait::async_trait]
impl ContactRepository for StubContactRepo {
    async fn add_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        let mut accepted = contact_user_ids
            .into_iter()
            .filter(|id| *id > 0 && *id != user_id)
            .collect::<Vec<_>>();
        accepted.sort_unstable();
        accepted.dedup();

        let mut guard = self.by_user.write().expect("lock poisoned");
        let entry = guard.entry(user_id).or_default();
        for contact_user_id in &accepted {
            entry.insert(*contact_user_id);
        }
        Ok(accepted)
    }

    async fn get_contacts(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        let mut contacts = self
            .by_user
            .read()
            .expect("lock poisoned")
            .get(&user_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect::<Vec<_>>();
        contacts.sort_unstable();
        Ok(contacts)
    }

    async fn remove_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        let mut guard = self.by_user.write().expect("lock poisoned");
        if let Some(entry) = guard.get_mut(&user_id) {
            for contact_user_id in contact_user_ids {
                entry.remove(&contact_user_id);
            }
            if entry.is_empty() {
                guard.remove(&user_id);
            }
        }
        Ok(())
    }

    async fn has_contact(
        &self,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Ok(self
            .by_user
            .read()
            .expect("lock poisoned")
            .get(&user_id)
            .map(|contacts| contacts.contains(&contact_user_id))
            .unwrap_or(false))
    }

    async fn block_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        let mut blocked = blocked_user_ids
            .into_iter()
            .filter(|id| *id > 0 && *id != user_id)
            .collect::<Vec<_>>();
        blocked.sort_unstable();
        blocked.dedup();

        let mut guard = self.blocked_by_user.write().expect("lock poisoned");
        let entry = guard.entry(user_id).or_default();
        for blocked_user_id in &blocked {
            entry.insert(*blocked_user_id);
        }
        Ok(blocked)
    }

    async fn unblock_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        let mut guard = self.blocked_by_user.write().expect("lock poisoned");
        if let Some(entry) = guard.get_mut(&user_id) {
            for blocked_user_id in blocked_user_ids {
                entry.remove(&blocked_user_id);
            }
            if entry.is_empty() {
                guard.remove(&user_id);
            }
        }
        Ok(())
    }

    async fn get_blocked_users(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        Ok(self
            .blocked_by_user
            .read()
            .expect("lock poisoned")
            .get(&user_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect())
    }

    async fn is_blocked(
        &self,
        user_id: i64,
        blocked_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        Ok(self
            .blocked_by_user
            .read()
            .expect("lock poisoned")
            .get(&user_id)
            .map(|blocked| blocked.contains(&blocked_user_id))
            .unwrap_or(false))
    }

    async fn set_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: String,
        rules: Vec<PrivacyRuleEntity>,
    ) -> Result<(), RepositoryError> {
        self.privacy_rules
            .write()
            .expect("lock poisoned")
            .insert((user_id, privacy_key), rules);
        Ok(())
    }

    async fn get_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: &str,
    ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError> {
        Ok(self
            .privacy_rules
            .read()
            .expect("lock poisoned")
            .get(&(user_id, privacy_key.to_string()))
            .cloned()
            .unwrap_or_default())
    }
}

#[derive(Default)]
struct StubUserRepo {
    by_id: RwLock<HashMap<i64, UserEntity>>,
}

#[derive(Default)]
struct StubFeedRepo {
    message_refs: RwLock<HashMap<(i64, i64), FeedMessageRefEntity>>,
    favorites: RwLock<HashSet<(String, i64)>>,
    shares: RwLock<Vec<FeedShareEntity>>,
    follows: RwLock<HashSet<(i64, i64)>>,
}

#[derive(Default)]
struct StubMessageRepo {
    by_id: RwLock<HashMap<Uuid, MessageEntity>>,
    by_target: RwLock<HashMap<(i64, String, String), Vec<Uuid>>>,
}

#[async_trait::async_trait]
impl FeedInteractionRepository for StubFeedRepo {
    async fn bind_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefEntity, RepositoryError> {
        if feed_id.trim().is_empty() {
            return Err(RepositoryError::Validation(
                "feed_id must not be empty".to_string(),
            ));
        }
        let entity = FeedMessageRefEntity {
            channel_id,
            message_id,
            feed_id,
            source_channel_id,
            source_message_id,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        self.message_refs
            .write()
            .expect("lock poisoned")
            .insert((channel_id, message_id), entity.clone());
        Ok(entity)
    }

    async fn get_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
        Ok(self
            .message_refs
            .read()
            .expect("lock poisoned")
            .get(&(channel_id, message_id))
            .cloned())
    }

    async fn list_message_feeds(
        &self,
        feed_id: Option<String>,
        pagination: Pagination,
    ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError> {
        let mut items = self
            .message_refs
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|item| {
                feed_id
                    .as_deref()
                    .map(|expected| item.feed_id == expected)
                    .unwrap_or(true)
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by_key(|item| (item.channel_id, item.message_id));
        let total = items.len() as i64;
        let start = ((pagination.page.saturating_sub(1)) * pagination.page_size) as usize;
        let page_size = pagination.page_size as usize;
        let page_items = items.into_iter().skip(start).take(page_size).collect();
        Ok(PagedResult::new(page_items, total, &pagination))
    }

    async fn get_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        let favorites = self.favorites.read().expect("lock poisoned");
        let shares = self.shares.read().expect("lock poisoned");
        let favorite_count = favorites
            .iter()
            .filter(|(item_feed_id, _)| item_feed_id == feed_id)
            .count() as i64;
        let share_count = shares.iter().filter(|item| item.feed_id == feed_id).count() as i64;
        let favorited = user_id
            .map(|uid| favorites.contains(&(feed_id.to_string(), uid)))
            .unwrap_or(false);
        Ok(FeedPostInteractionEntity {
            feed_id: feed_id.to_string(),
            favorite_count,
            share_count,
            favorited,
        })
    }

    async fn set_post_favorite(
        &self,
        user_id: i64,
        feed_id: &str,
        favorited: bool,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        if favorited {
            self.favorites
                .write()
                .expect("lock poisoned")
                .insert((feed_id.to_string(), user_id));
        } else {
            self.favorites
                .write()
                .expect("lock poisoned")
                .remove(&(feed_id.to_string(), user_id));
        }
        self.get_post_interaction(feed_id, Some(user_id)).await
    }

    async fn create_post_share(
        &self,
        user_id: i64,
        feed_id: &str,
        target: Option<String>,
    ) -> Result<FeedShareEntity, RepositoryError> {
        let share_id = self.shares.read().expect("lock poisoned").len() as i64 + 1;
        let entity = FeedShareEntity {
            share_id,
            feed_id: feed_id.to_string(),
            user_id,
            target,
            favorited: false,
            favorite_count: 0,
            share_count: share_id,
            created_at: Utc::now(),
        };
        self.shares
            .write()
            .expect("lock poisoned")
            .push(entity.clone());
        Ok(entity)
    }

    async fn get_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        let follows = self.follows.read().expect("lock poisoned");
        let follower_count = follows
            .iter()
            .filter(|(item_author_id, _)| *item_author_id == author_id)
            .count() as i64;
        let followed = user_id
            .map(|uid| follows.contains(&(author_id, uid)))
            .unwrap_or(false);
        Ok(FeedAuthorFollowStateEntity {
            author_id,
            follower_count,
            followed,
        })
    }

    async fn set_author_follow(
        &self,
        user_id: i64,
        author_id: i64,
        followed: bool,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        if followed {
            self.follows
                .write()
                .expect("lock poisoned")
                .insert((author_id, user_id));
        } else {
            self.follows
                .write()
                .expect("lock poisoned")
                .remove(&(author_id, user_id));
        }
        self.get_author_follow_state(author_id, Some(user_id)).await
    }
}

impl StubMessageRepo {
    fn protocol_message_id(message: &MessageEntity) -> Option<i32> {
        message
            .metadata
            .as_ref()
            .and_then(|meta| meta.get("protocol_message_id"))
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_u64().map(|v| v as i64))
                    .or_else(|| value.as_str().and_then(|v| v.parse::<i64>().ok()))
            })
            .and_then(|value| i32::try_from(value).ok())
    }

    fn insert_protocol_message_with(
        &self,
        target_type: &str,
        target_id: i64,
        content: &str,
        protocol_sender_id: i64,
        protocol_message_id: i64,
        message_type: &str,
        extra_metadata: Option<serde_json::Value>,
        created_at: chrono::DateTime<Utc>,
    ) {
        self.insert_app_protocol_message_with(
            1,
            target_type,
            target_id,
            content,
            protocol_sender_id,
            protocol_message_id,
            message_type,
            extra_metadata,
            created_at,
        );
    }

    fn insert_app_protocol_message_with(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: i64,
        content: &str,
        protocol_sender_id: i64,
        protocol_message_id: i64,
        message_type: &str,
        extra_metadata: Option<serde_json::Value>,
        created_at: chrono::DateTime<Utc>,
    ) {
        let id = Uuid::new_v4();
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "protocol_sender_id".to_string(),
            serde_json::json!(protocol_sender_id),
        );
        metadata.insert(
            "protocol_message_id".to_string(),
            serde_json::json!(protocol_message_id),
        );
        if let Some(extra) = extra_metadata {
            if let Some(extra_obj) = extra.as_object() {
                metadata.extend(extra_obj.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        let entity = MessageEntity {
            id,
            app_id,
            protocol_message_id: i32::try_from(protocol_message_id).ok(),
            sender_id: protocol_sender_id,
            message_type: message_type.to_string(),
            target_type: target_type.to_string(),
            target_id: Some(target_id.to_string()),
            content: content.to_string(),
            metadata: Some(serde_json::Value::Object(metadata)),
            created_at,
        };
        self.insert_entity(entity);
    }

    fn insert_entity(&self, entity: MessageEntity) {
        let id = entity.id;
        if let Some(target_id) = entity.target_id.clone() {
            self.by_target
                .write()
                .expect("lock poisoned")
                .entry((
                    entity.app_id,
                    entity.target_type.to_ascii_lowercase(),
                    target_id,
                ))
                .or_default()
                .push(id);
        }
        self.by_id
            .write()
            .expect("lock poisoned")
            .insert(id, entity);
    }

    fn latest_for_target(
        &self,
        app_id: Option<i64>,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Vec<MessageEntity> {
        if target_id.trim().is_empty() || limit == 0 {
            return Vec::new();
        }

        let target_type_key = target_type.to_ascii_lowercase();
        let by_id = self.by_id.read().expect("lock poisoned");
        let mut items = if let Some(app_id) = app_id {
            self.by_target
                .read()
                .expect("lock poisoned")
                .get(&(app_id, target_type_key, target_id.to_string()))
                .into_iter()
                .flat_map(|ids| ids.iter())
                .filter_map(|id| by_id.get(id).cloned())
                .collect::<Vec<_>>()
        } else {
            by_id
                .values()
                .filter(|message| {
                    message.target_type.eq_ignore_ascii_case(target_type)
                        && message.target_id.as_deref() == Some(target_id)
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        items.truncate(limit as usize);
        items
    }

    fn insert_protocol_message(
        &self,
        target_type: &str,
        target_id: i64,
        content: &str,
        protocol_sender_id: i64,
        protocol_message_id: i64,
        created_at: chrono::DateTime<Utc>,
    ) {
        self.insert_protocol_message_with(
            target_type,
            target_id,
            content,
            protocol_sender_id,
            protocol_message_id,
            "text",
            None,
            created_at,
        );
    }

    fn insert_app_protocol_message(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: i64,
        content: &str,
        protocol_sender_id: i64,
        protocol_message_id: i64,
        created_at: chrono::DateTime<Utc>,
    ) {
        self.insert_app_protocol_message_with(
            app_id,
            target_type,
            target_id,
            content,
            protocol_sender_id,
            protocol_message_id,
            "text",
            None,
            created_at,
        );
    }
}

#[async_trait::async_trait]
impl MessageRepository for StubMessageRepo {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<MessageEntity>, RepositoryError> {
        Ok(self.by_id.read().expect("lock poisoned").get(&id).cloned())
    }

    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError> {
        let entity = MessageEntity {
            id: message.id,
            app_id: message.app_id,
            protocol_message_id: message.normalized_protocol_message_id(),
            sender_id: message.sender_id,
            message_type: message.message_type,
            target_type: message.target_type,
            target_id: message.target_id,
            content: message.content,
            metadata: message.metadata,
            created_at: Utc::now(),
        };
        self.insert_entity(entity.clone());
        Ok(entity)
    }

    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
        let user_id_string = user_id.to_string();
        let mut items = self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|message| {
                message.sender_id == user_id
                    || (message.target_type.eq_ignore_ascii_case("user")
                        && message.target_id.as_deref() == Some(user_id_string.as_str()))
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        Ok(PagedResult::new(
            items
                .into_iter()
                .skip(pagination.offset() as usize)
                .take(pagination.page_size as usize)
                .collect(),
            self.by_id.read().expect("lock poisoned").len() as i64,
            &pagination,
        ))
    }

    async fn find_latest_by_target(
        &self,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        Ok(self.latest_for_target(None, target_type, target_id, limit))
    }

    async fn find_latest_by_target_for_app(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        if target_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        Ok(self.latest_for_target(Some(app_id), target_type, target_id, limit))
    }

    async fn find_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        let ids = protocol_message_ids.iter().copied().collect::<HashSet<_>>();
        let mut items = self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|message| {
                message.app_id == app_id
                    && Self::protocol_message_id(message)
                        .map(|id| ids.contains(&id))
                        .unwrap_or(false)
            })
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });
        Ok(items)
    }

    async fn delete_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<usize, RepositoryError> {
        let ids = protocol_message_ids.iter().copied().collect::<HashSet<_>>();
        let mut messages = self.by_id.write().expect("lock poisoned");
        let before = messages.len();
        let mut removed = HashSet::new();
        messages.retain(|id, message| {
            let should_remove = message.app_id == app_id
                && Self::protocol_message_id(message)
                    .map(|protocol_id| ids.contains(&protocol_id))
                    .unwrap_or(false);
            if should_remove {
                removed.insert(*id);
            }
            !should_remove
        });
        if !removed.is_empty() {
            self.by_target
                .write()
                .expect("lock poisoned")
                .retain(|_, indexed_ids| {
                    indexed_ids.retain(|id| !removed.contains(id));
                    !indexed_ids.is_empty()
                });
        }
        Ok(before.saturating_sub(messages.len()))
    }

    async fn merge_metadata_by_protocol_message_id(
        &self,
        app_id: i64,
        protocol_message_id: i32,
        metadata_patch: serde_json::Value,
    ) -> Result<usize, RepositoryError> {
        let mut messages = self.by_id.write().expect("lock poisoned");
        let mut updated = 0usize;
        for message in messages.values_mut() {
            if message.app_id == app_id
                && Self::protocol_message_id(message) == Some(protocol_message_id)
            {
                message.metadata = Some(
                    crate::repository::merge_message_metadata(
                        message.metadata.take(),
                        metadata_patch.clone(),
                    )
                    .map_err(RepositoryError::Validation)?,
                );
                updated += 1;
            }
        }
        Ok(updated)
    }

    async fn mark_contents_read_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
        user_id: i64,
        read_at: i64,
    ) -> Result<usize, RepositoryError> {
        let mut updated = 0usize;
        for protocol_message_id in protocol_message_ids.iter().copied().filter(|id| *id > 0) {
            updated += self
                .merge_metadata_by_protocol_message_id(
                    app_id,
                    protocol_message_id,
                    crate::repository::message_content_read_metadata_patch(user_id, read_at),
                )
                .await?;
        }
        Ok(updated)
    }

    async fn mark_as_read(&self, _message_id: Uuid, _user_id: i64) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn store_offline_message(
        &self,
        _message: &crate::messaging::offline_handler::OfflineMessage,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn update_offline_message(
        &self,
        _message: &crate::messaging::offline_handler::OfflineMessage,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn delete_offline_message(&self, _message_id: Uuid) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn load_all_offline_messages(
        &self,
    ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError> {
        Ok(Vec::new())
    }

    async fn load_user_offline_messages(
        &self,
        _user_id: i64,
    ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError> {
        Ok(Vec::new())
    }
}

impl StubUserRepo {
    fn insert(&self, user: UserEntity) {
        self.by_id
            .write()
            .expect("lock poisoned")
            .insert(user.id, user);
    }
}

#[async_trait::async_trait]
impl UserRepository for StubUserRepo {
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .by_id
            .read()
            .expect("lock poisoned")
            .get(&id)
            .cloned()
            .filter(|item| item.deleted_at.is_none()))
    }

    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .find(|item| item.deleted_at.is_none() && item.username == username)
            .cloned())
    }

    async fn find_by_username(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .find(|item| {
                item.deleted_at.is_none()
                    && item.tenant_id == tenant_id
                    && item.username == username
            })
            .cloned())
    }

    async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        Ok(self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .find(|item| {
                item.deleted_at.is_none() && item.tenant_id == tenant_id && item.email == email
            })
            .cloned())
    }

    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
        let now = Utc::now();
        let entity = UserEntity {
            id: user.id,
            tenant_id: user.tenant_id,
            username: user.username,
            email: user.email,
            password_hash: user.password_hash,
            real_name: user.real_name,
            avatar: user.avatar,
            phone: user.phone,
            is_active: user.is_active,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        self.by_id
            .write()
            .expect("lock poisoned")
            .insert(entity.id, entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError> {
        let mut guard = self.by_id.write().expect("lock poisoned");
        let user = guard
            .get_mut(&id)
            .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;
        if let Some(email) = update.email {
            user.email = email;
        }
        if let Some(real_name) = update.real_name {
            user.real_name = Some(real_name);
        }
        if let Some(avatar) = update.avatar {
            user.avatar = Some(avatar);
        }
        if let Some(phone) = update.phone {
            user.phone = Some(phone);
        }
        if let Some(is_active) = update.is_active {
            user.is_active = is_active;
        }
        if let Some(password_hash) = update.password_hash {
            user.password_hash = password_hash;
        }
        user.updated_at = Utc::now();
        Ok(user.clone())
    }

    async fn update_username(
        &self,
        id: i64,
        username: &str,
    ) -> Result<UserEntity, RepositoryError> {
        let mut guard = self.by_id.write().expect("lock poisoned");
        if guard
            .values()
            .any(|item| item.deleted_at.is_none() && item.id != id && item.username == username)
        {
            return Err(RepositoryError::AlreadyExists(
                "Username already exists".to_string(),
            ));
        }
        let user = guard
            .get_mut(&id)
            .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;
        user.username = username.to_string();
        user.updated_at = Utc::now();
        Ok(user.clone())
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        let mut guard = self.by_id.write().expect("lock poisoned");
        let user = guard
            .get_mut(&id)
            .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;
        user.deleted_at = Some(Utc::now());
        user.updated_at = Utc::now();
        Ok(())
    }

    async fn list(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError> {
        let mut users = self
            .by_id
            .read()
            .expect("lock poisoned")
            .values()
            .filter(|item| item.deleted_at.is_none())
            .filter(|item| {
                filter
                    .tenant_id
                    .map(|tenant_id| item.tenant_id == tenant_id)
                    .unwrap_or(true)
            })
            .cloned()
            .collect::<Vec<_>>();

        users.sort_by(|left, right| left.id.cmp(&right.id));
        let total = users.len() as i64;
        let offset = pagination.offset() as usize;
        let items = if offset < users.len() {
            users
                .into_iter()
                .skip(offset)
                .take(pagination.page_size as usize)
                .collect()
        } else {
            vec![]
        };

        Ok(PagedResult {
            items,
            total,
            page: pagination.page,
            page_size: pagination.page_size,
        })
    }

    async fn username_exists(
        &self,
        tenant_id: Uuid,
        username: &str,
    ) -> Result<bool, RepositoryError> {
        Ok(self.find_by_username(tenant_id, username).await?.is_some())
    }

    async fn email_exists(&self, tenant_id: Uuid, email: &str) -> Result<bool, RepositoryError> {
        Ok(self.find_by_email(tenant_id, email).await?.is_some())
    }
}

struct NoopAdminLog;

#[async_trait::async_trait]
impl AdminLogRepository for NoopAdminLog {
    async fn create(
        &self,
        _event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError> {
        Ok(AdminLogEventEntity {
            id: 0,
            peer_id: 0,
            peer_type: String::new(),
            admin_id: 0,
            action: String::new(),
            action_data: None,
            created_at: chrono::Utc::now(),
        })
    }
    async fn list_by_peer(
        &self,
        _peer_id: i64,
        _peer_type: &str,
        _pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
        Ok(PagedResult {
            items: vec![],
            total: 0,
            page: 0,
            page_size: 0,
        })
    }
}

fn make_admin_log() -> Arc<dyn AdminLogRepository + Send + Sync> {
    Arc::new(NoopAdminLog)
}

fn make_updates_state() -> Arc<UpdateStateManager> {
    Arc::new(UpdateStateManager::new())
}

fn make_updates_manager() -> Arc<UpdatesManager> {
    Arc::new(UpdatesManager::in_memory_legacy(make_updates_state()))
}

fn make_updates_manager_with_new_backend() -> Arc<UpdatesManager> {
    Arc::new(UpdatesManager::with_config(
        make_updates_state(),
        crate::updates::config::UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            ..crate::updates::config::UpdatesConfig::default()
        },
    ))
}

fn make_feed_repo() -> Arc<StubFeedRepo> {
    Arc::new(StubFeedRepo::default())
}

fn make_message_repo() -> Arc<StubMessageRepo> {
    Arc::new(StubMessageRepo::default())
}

fn p95_duration_us(samples: &mut [u128]) -> u128 {
    samples.sort_unstable();
    let index = ((samples.len() * 95).saturating_add(99) / 100).saturating_sub(1);
    samples[index.min(samples.len().saturating_sub(1))]
}

fn p95_duration_us_ignoring_scheduler_outliers(samples: &mut [u128]) -> u128 {
    samples.sort_unstable();
    let retained_len = samples.len().saturating_sub(2).max(1);
    p95_duration_us(&mut samples[..retained_len])
}

fn make_status_dependencies(
    caller_id: i64,
    chats: Vec<ChatEntity>,
    participants_by_chat: Vec<(i64, Vec<ChatParticipantEntity>)>,
) -> (
    Arc<dyn ChatRepository>,
    Arc<dyn ChatParticipantRepository>,
    Arc<ConnectionManager>,
    Arc<dyn ContactRepository>,
) {
    let chat_repo: Arc<dyn ChatRepository> =
        Arc::new(StubChatRepo::with_user_chats(caller_id, chats));

    let mut merged = HashMap::new();
    for (chat_id, participants) in participants_by_chat {
        merged.insert(chat_id, participants);
    }
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            by_chat: RwLock::new(merged),
        });

    (
        chat_repo,
        chat_participant_repo,
        Arc::new(ConnectionManager::new()),
        Arc::new(StubContactRepo::default()),
    )
}

fn make_user_repo_with_mapping(
    connection_manager: &Arc<ConnectionManager>,
    protocol_user_id: i64,
    username: &str,
    real_name: Option<&str>,
) -> Arc<dyn UserRepository> {
    let repo = Arc::new(StubUserRepo::default());
    let user_id = protocol_user_id;
    connection_manager.set_protocol_user_id(user_id, protocol_user_id);
    repo.insert(UserEntity {
        id: user_id,
        tenant_id: Uuid::new_v4(),
        username: username.to_string(),
        email: format!("{}@example.test", username),
        password_hash: "hash".to_string(),
        real_name: real_name.map(str::to_string),
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });
    repo
}

fn context_for_user(user_id: i64, method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("conn-1".to_string())
        .session_id(1)
        .device_id(1)
        .user_id(Some(user_id))
        .request_id(1)
        .method_id(method_id)
        .build()
}

fn context_for_user_with_app(user_id: i64, app_id: i64, method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("conn-with-app".to_string())
        .session_id(1)
        .device_id(1)
        .user_id(Some(user_id))
        .app_id(Some(app_id))
        .tenant_id(Some(Uuid::nil().to_string()))
        .request_id(1)
        .method_id(method_id)
        .build()
}

fn context_for_user_with_app_and_tenant(
    user_id: i64,
    app_id: i64,
    method_id: i32,
    tenant_id: Uuid,
) -> RpcContext {
    RpcContext::builder()
        .connection_id("conn-with-app-and-tenant".to_string())
        .session_id(1)
        .device_id(1)
        .user_id(Some(user_id))
        .app_id(Some(app_id))
        .tenant_id(Some(tenant_id.to_string()))
        .request_id(1)
        .method_id(method_id)
        .build()
}

fn context_for_user_session(
    user_id: i64,
    session_id: i64,
    device_id: i64,
    method_id: i32,
) -> RpcContext {
    RpcContext::builder()
        .connection_id(format!("conn-{}", session_id))
        .session_id(session_id)
        .device_id(device_id)
        .user_id(Some(user_id))
        .request_id(1)
        .method_id(method_id)
        .build()
}

#[derive(Debug)]
struct TestOnlineDeviceProvider {
    device_ids_by_user: HashMap<i64, Vec<i64>>,
}

impl TestOnlineDeviceProvider {
    fn new(entries: impl IntoIterator<Item = (i64, Vec<i64>)>) -> Self {
        Self {
            device_ids_by_user: entries.into_iter().collect(),
        }
    }
}

impl UpdatesCallbackProvider for TestOnlineDeviceProvider {
    fn unread_count(&self, _app_id: i64, _user_id: i64) -> i32 {
        0
    }

    fn user_device_ids(&self, _app_id: i64, user_id: i64) -> Vec<i64> {
        self.device_ids_by_user
            .get(&user_id)
            .cloned()
            .unwrap_or_default()
    }
}

fn make_input_peer_user(user_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
            user_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

fn make_input_peer_chat(chat_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id,
            app_id: None,
        })),
    }
}

fn make_input_peer_channel(channel_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
            channel_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

fn make_input_dialog_peer(peer: InputPeer) -> im_protocol::protocol::InputDialogPeer {
    im_protocol::protocol::InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            im_protocol::protocol::InputDialogPeerCtor { peer: Some(peer) },
        )),
    }
}

fn make_input_notify_peer_user(user_id: i64) -> InputNotifyPeer {
    InputNotifyPeer {
        kind: Some(input_notify_peer::Kind::InputNotifyPeer(
            InputNotifyPeerCtor {
                peer: Some(make_input_peer_user(user_id)),
            },
        )),
    }
}

fn make_input_check_password_empty() -> InputCheckPasswordSrp {
    InputCheckPasswordSrp {
        kind: Some(input_check_password_srp::Kind::InputCheckPasswordEmpty(
            InputCheckPasswordEmptyCtor {},
        )),
    }
}

fn make_password_input_settings(
    new_hash: Option<Vec<u8>>,
    hint: Option<&str>,
    email: Option<&str>,
) -> AccountPasswordInputSettings {
    AccountPasswordInputSettings {
        kind: Some(
            account_password_input_settings::Kind::AccountPasswordInputSettings(
                AccountPasswordInputSettingsCtor {
                    new_algo: None,
                    new_password_hash: new_hash,
                    hint: hint.map(ToOwned::to_owned),
                    email: email.map(ToOwned::to_owned),
                    new_secure_settings: None,
                },
            ),
        ),
    }
}

fn make_input_peer_notify_settings(
    show_previews: Option<bool>,
    silent: Option<bool>,
    mute_until: Option<i32>,
    stories_muted: Option<bool>,
    stories_hide_sender: Option<bool>,
) -> InputPeerNotifySettings {
    InputPeerNotifySettings {
        kind: Some(input_peer_notify_settings::Kind::InputPeerNotifySettings(
            InputPeerNotifySettingsCtor {
                show_previews,
                silent,
                mute_until,
                sound: None,
                stories_muted,
                stories_hide_sender,
                stories_sound: None,
            },
        )),
    }
}

fn make_input_channel(channel_id: i64) -> InputChannel {
    InputChannel {
        kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
            channel_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

fn make_input_phone_contact(client_id: i64, phone: &str) -> InputContact {
    InputContact {
        kind: Some(input_contact::Kind::InputPhoneContact(
            InputPhoneContactCtor {
                client_id,
                phone: phone.to_string(),
                first_name: "first".to_string(),
                last_name: "last".to_string(),
                note: None,
            },
        )),
    }
}

fn make_input_user(user_id: i64) -> InputUser {
    InputUser {
        kind: Some(input_user::Kind::InputUser(InputUserCtor {
            user_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

fn make_input_photo(photo_id: i64) -> InputPhoto {
    InputPhoto {
        kind: Some(input_photo::Kind::InputPhoto(InputPhotoCtor {
            id: photo_id,
            access_hash: 0,
            file_reference: vec![],
        })),
    }
}

fn make_input_file(file_id: i64) -> InputFile {
    InputFile {
        kind: Some(input_file::Kind::InputFile(InputFileCtor {
            id: file_id.to_string(),
            parts: 1,
            name: format!("upload-{}", file_id),
            md5_checksum: "md5".to_string(),
        })),
    }
}

fn make_input_document(document_id: i64) -> InputDocument {
    InputDocument {
        kind: Some(im_protocol::protocol::input_document::Kind::InputDocument(
            InputDocumentCtor {
                id: document_id,
                access_hash: 0,
                file_reference: vec![],
            },
        )),
    }
}

fn make_input_sticker_set_short_name(short_name: &str) -> protocol::InputStickerSet {
    protocol::InputStickerSet {
        kind: Some(
            im_protocol::protocol::input_sticker_set::Kind::InputStickerSetShortName(
                protocol::InputStickerSetShortNameCtor {
                    short_name: short_name.to_string(),
                },
            ),
        ),
    }
}

fn make_input_stickered_media_document(document_id: i64) -> InputStickeredMedia {
    InputStickeredMedia {
        kind: Some(
            im_protocol::protocol::input_stickered_media::Kind::InputStickeredMediaDocument(
                InputStickeredMediaDocumentCtor {
                    id: Some(make_input_document(document_id)),
                },
            ),
        ),
    }
}

fn make_input_single_media_feed(feed_id: &str, random_id: i64) -> InputSingleMedia {
    InputSingleMedia {
        kind: Some(input_single_media::Kind::InputSingleMedia(
            InputSingleMediaCtor {
                media: Some(InputMedia {
                    kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                        feed_id: feed_id.to_string(),
                        content_kind: 0,
                        title: None,
                        summary: None,
                        source_ref: Some(FeedSourceRef {
                            source_channel_id: Some(101),
                            source_message_id: Some(202),
                        }),
                        payload: None,
                    })),
                }),
                random_id,
                message: format!("feed-{}", feed_id),
                entities: vec![],
            },
        )),
    }
}

fn make_input_privacy_key_status_timestamp() -> InputPrivacyKey {
    InputPrivacyKey {
        kind: Some(input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(
            InputPrivacyKeyStatusTimestampCtor {},
        )),
    }
}

fn make_input_privacy_rule_allow_all() -> InputPrivacyRule {
    InputPrivacyRule {
        kind: Some(input_privacy_rule::Kind::InputPrivacyValueAllowAll(
            InputPrivacyValueAllowAllCtor {},
        )),
    }
}

fn make_input_privacy_rule_allow_users(user_ids: Vec<i64>) -> InputPrivacyRule {
    InputPrivacyRule {
        kind: Some(input_privacy_rule::Kind::InputPrivacyValueAllowUsers(
            InputPrivacyValueAllowUsersCtor {
                users: user_ids.into_iter().map(make_input_user).collect(),
            },
        )),
    }
}

fn make_input_privacy_rule_disallow_contacts() -> InputPrivacyRule {
    InputPrivacyRule {
        kind: Some(input_privacy_rule::Kind::InputPrivacyValueDisallowContacts(
            InputPrivacyValueDisallowContactsCtor {},
        )),
    }
}

fn make_typing_action() -> SendMessageAction {
    SendMessageAction {
        kind: Some(send_message_action::Kind::SendMessageTypingAction(
            SendMessageTypingActionCtor {},
        )),
    }
}

mod account;
mod contacts;
mod dialogs;
mod history_queries;
mod message_mutations;
mod misc;
mod read_state;
mod registration;
mod saved_dialogs;
mod send;
mod stickers_reactions;
