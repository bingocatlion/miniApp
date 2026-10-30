//! 消息操作 RPC handlers
//!
//! 涵盖 messages.deleteMessages、messages.editMessage、messages.updatePinnedMessage、
//! messages.sendReaction、channels.deleteMessages、messages.readHistory、
//! channels.readHistory、messages.receivedMessages、messages.readMessageContents、
//! channels.readMessageContents、messages.setTyping、contacts.getStatuses、
//! contacts.getContacts、contacts.importContacts、contacts.deleteContacts、
//! contacts.block、contacts.unblock、account.updateProfile、account.updateStatus、
//! account.checkUsername、account.updateUsername、account.deleteAccount、
//! photos.updateProfilePhoto、photos.uploadProfilePhoto、photos.uploadContactProfilePhoto、
//! photos.deletePhotos、photos.getUserPhotos、account.setPrivacy、
//! account.getPrivacy、contacts.getBlocked、account.updateNotifySettings、
//! account.getNotifySettings、account.resetNotifySettings、
//! account.getGlobalPrivacySettings、account.setGlobalPrivacySettings、
//! account.getAuthorizations、account.resetAuthorization、account.getPassword、
//! account.getPasswordSettings、account.updatePasswordSettings、
//! account.sendChangePhoneCode、account.changePhone、account.sendConfirmPhoneCode、
//! account.confirmPhone、account.sendVerifyPhoneCode、account.verifyPhone、
//! account.sendVerifyEmailCode、account.verifyEmail、account.getTmpPassword、
//! account.confirmPasswordEmail、account.resendPasswordEmail、users.getFullUser、
//! messages.sendMessage、messages.sendMedia、messages.forwardMessages 等方法。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};
use std::{collections::BTreeSet, future::Future};

use base64::Engine;
use prost::Message;
use serde::{Deserialize, Serialize};
use tracing::{debug, error, info, warn};

use crate::observability::tracing::{
    normalize_im_chat_type, normalize_im_status, AUTH_CHECK_SPAN, MESSAGE_PERSIST_SPAN,
    MESSAGE_ROUTE_SPAN,
};
use im_protocol::protocol::{
    account_privacy_rules, account_tmp_password, auth_sent_code, auth_sent_code_type, chat,
    chat_full, chat_participant, chat_participants, chat_photo, contact, contacts_blocked,
    contacts_contacts, contacts_imported_contacts, dialog, encrypted_file, folder_peer,
    imported_contact, input_channel, input_contact, input_dialog_peer, input_file,
    input_folder_peer, input_media, input_peer, input_photo, input_privacy_key, input_privacy_rule,
    input_reply_to, input_single_media, input_user, message_action, message_peer_reaction,
    message_reactions, message_replies, message_reply_header, message_views,
    messages_affected_messages, messages_chat_full, messages_chats, messages_dialogs,
    messages_discussion_message, messages_message_views, messages_messages, messages_peer_dialogs,
    messages_saved_dialogs, peer, peer_notify_settings, peer_settings, photo, photos_photo,
    photos_photos, privacy_rule, received_notify_message, saved_dialog, uk_message, uk_update,
    uk_updates, updates_state, user, user_full, user_status, users_user_full,
    AccountChangePhoneRequest, AccountCheckUsernameRequest, AccountCheckUsernameResponse,
    AccountConfirmPasswordEmailRequest, AccountConfirmPhoneRequest, AccountDeleteAccountRequest,
    AccountDeleteAccountResponse, AccountGetAuthorizationsRequest,
    AccountGetGlobalPrivacySettingsRequest, AccountGetNotifySettingsRequest,
    AccountGetPasswordRequest, AccountGetPasswordSettingsRequest, AccountGetPrivacyRequest,
    AccountGetPrivacyResponse, AccountGetTmpPasswordRequest, AccountGetTmpPasswordResponse,
    AccountPrivacyRules, AccountPrivacyRulesCtor, AccountResendPasswordEmailRequest,
    AccountResetAuthorizationRequest, AccountResetNotifySettingsRequest,
    AccountSendChangePhoneCodeRequest, AccountSendConfirmPhoneCodeRequest,
    AccountSendVerifyEmailCodeRequest, AccountSendVerifyPhoneCodeRequest,
    AccountSetGlobalPrivacySettingsRequest, AccountSetPrivacyRequest, AccountSetPrivacyResponse,
    AccountTmpPassword, AccountTmpPasswordCtor, AccountUpdateNotifySettingsRequest,
    AccountUpdatePasswordSettingsRequest, AccountUpdateProfileRequest,
    AccountUpdateProfileResponse, AccountUpdateStatusRequest, AccountUpdateUsernameRequest,
    AccountUpdateUsernameResponse, AccountVerifyEmailRequest, AccountVerifyPhoneRequest,
    ApiMethodId, AuthSentCode, AuthSentCodeCtor, AuthSentCodeType, AuthSentCodeTypeSmsCtor,
    ChannelCtor, ChannelsDeleteMessagesRequest, ChannelsDeleteMessagesResponse,
    ChannelsReadHistoryRequest, ChannelsReadHistoryResponse, ChannelsReadMessageContentsRequest,
    ChannelsReadMessageContentsResponse, Chat, ChatCtor, ChatFull, ChatFullCtor, ChatParticipant,
    ChatParticipantAdminCtor, ChatParticipantCreatorCtor, ChatParticipantCtor, ChatParticipants,
    ChatParticipantsCtor, ChatPhoto, ChatPhotoEmptyCtor, Contact, ContactCtor,
    ContactsBlockRequest, ContactsBlockResponse, ContactsBlocked, ContactsBlockedCtor,
    ContactsBlockedSliceCtor, ContactsContacts, ContactsContactsCtor,
    ContactsDeleteContactsRequest, ContactsDeleteContactsResponse, ContactsGetBlockedRequest,
    ContactsGetBlockedResponse, ContactsGetContactsRequest, ContactsGetContactsResponse,
    ContactsGetStatusesRequest, ContactsImportContactsRequest, ContactsImportContactsResponse,
    ContactsImportedContacts, ContactsImportedContactsCtor, ContactsUnblockRequest,
    ContactsUnblockResponse, Dialog, DialogCtor, DialogPeer, DialogPeerCtor, DialogPeerFolderCtor,
    EncryptedFile, EncryptedFileCtor, FolderPeer, FolderPeerCtor, FoldersEditPeerFoldersRequest,
    FoldersEditPeerFoldersResponse, ImportedContact, ImportedContactCtor, InputChannel,
    InputContact, InputFile, InputPeer, InputPhoto, InputPrivacyKey, InputPrivacyRule, InputUser,
    MessageAction, MessageActionScreenshotTakenCtor, MessageEmptyCtor, MessageReactions,
    MessageReplies, MessageRepliesCtor, MessageReplyHeader, MessageReplyHeaderCtor,
    MessageServiceCtor, MessageViews, MessageViewsCtor, MessageZymixCtor, MessagesAffectedMessages,
    MessagesAffectedMessagesCtor, MessagesChatFull, MessagesChatFullCtor, MessagesChats,
    MessagesChatsCtor, MessagesClearAllDraftsRequest, MessagesClearRecentReactionsRequest,
    MessagesClearRecentStickersRequest, MessagesDeleteMessagesRequest,
    MessagesDeleteMessagesResponse, MessagesDialogs, MessagesDialogsCtor, MessagesDialogsSliceCtor,
    MessagesDiscussionMessage, MessagesDiscussionMessageCtor, MessagesForwardMessagesRequest,
    MessagesForwardMessagesResponse, MessagesGetArchivedStickersRequest,
    MessagesGetAttachedStickersRequest, MessagesGetChatsRequest, MessagesGetChatsResponse,
    MessagesGetCustomEmojiDocumentsRequest, MessagesGetDefaultTagReactionsRequest,
    MessagesGetDialogFiltersRequest, MessagesGetDialogUnreadMarksRequest,
    MessagesGetDialogUnreadMarksResponse, MessagesGetDialogsRequest, MessagesGetDialogsResponse,
    MessagesGetDiscussionMessageRequest, MessagesGetDiscussionMessageResponse,
    MessagesGetEmojiGroupsRequest, MessagesGetEmojiProfilePhotoGroupsRequest,
    MessagesGetEmojiStatusGroupsRequest, MessagesGetEmojiStickersRequest,
    MessagesGetFeaturedEmojiStickersRequest, MessagesGetFullChatRequest,
    MessagesGetFullChatResponse, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetMaskStickersRequest, MessagesGetMessagesRequest, MessagesGetMessagesResponse,
    MessagesGetMessagesViewsRequest, MessagesGetMessagesViewsResponse,
    MessagesGetOldFeaturedStickersRequest, MessagesGetPeerDialogsRequest,
    MessagesGetPeerDialogsResponse, MessagesGetPeerSettingsRequest,
    MessagesGetPinnedDialogsRequest, MessagesGetPinnedSavedDialogsRequest,
    MessagesGetRecentLocationsRequest, MessagesGetRecentLocationsResponse,
    MessagesGetRecentReactionsRequest, MessagesGetRepliesRequest, MessagesGetRepliesResponse,
    MessagesGetSavedDialogsByIdRequest, MessagesGetSavedDialogsByIdResponse,
    MessagesGetSavedDialogsRequest, MessagesGetSavedDialogsResponse, MessagesGetStickerSetRequest,
    MessagesGetSuggestedDialogFiltersRequest, MessagesGetTopReactionsRequest,
    MessagesGetUnreadMentionsRequest, MessagesGetUnreadMentionsResponse,
    MessagesMarkDialogUnreadRequest, MessagesMarkDialogUnreadResponse, MessagesMessageViews,
    MessagesMessageViewsCtor, MessagesMessages, MessagesMessagesCtor, MessagesPeerDialogs,
    MessagesPeerDialogsCtor, MessagesReadDiscussionRequest, MessagesReadFeaturedStickersRequest,
    MessagesReadHistoryRequest, MessagesReadHistoryResponse, MessagesReadMentionsRequest,
    MessagesReadMessageContentsRequest, MessagesReadMessageContentsResponse,
    MessagesReceivedMessagesRequest, MessagesReceivedMessagesResponse,
    MessagesReorderPinnedDialogsRequest, MessagesReorderPinnedDialogsResponse,
    MessagesReorderPinnedSavedDialogsRequest, MessagesSaveRecentStickerRequest,
    MessagesSavedDialogs, MessagesSavedDialogsCtor, MessagesSavedDialogsNotModifiedCtor,
    MessagesSavedDialogsSliceCtor, MessagesSearchCustomEmojiRequest,
    MessagesSearchStickerSetsRequest, MessagesSendMediaRequest, MessagesSendMediaResponse,
    MessagesSendMessageRequest, MessagesSendMessageResponse, MessagesSendMultiMediaRequest,
    MessagesSendMultiMediaResponse, MessagesSendScreenshotNotificationRequest,
    MessagesSendScreenshotNotificationResponse, MessagesSetTypingRequest,
    MessagesSetTypingResponse, MessagesToggleDialogFilterTagsRequest,
    MessagesToggleDialogPinRequest, MessagesToggleDialogPinResponse,
    MessagesToggleSavedDialogPinRequest, MessagesUpdateDialogFilterRequest,
    MessagesUpdateDialogFiltersOrderRequest, MessagesUpdatePinnedMessageRequest,
    MessagesUpdatePinnedMessageResponse, MessagesUploadEncryptedFileRequest,
    MessagesUploadEncryptedFileResponse, Peer, PeerBlocked, PeerBlockedCtor, PeerChannelCtor,
    PeerChatCtor, PeerNotifySettings, PeerNotifySettingsCtor, PeerSettings, PeerSettingsCtor,
    PeerUserCtor, Photo, PhotoEmptyCtor, PhotosDeletePhotosRequest, PhotosDeletePhotosResponse,
    PhotosGetUserPhotosRequest, PhotosGetUserPhotosResponse, PhotosPhoto, PhotosPhotoCtor,
    PhotosPhotos, PhotosPhotosCtor, PhotosUpdateProfilePhotoRequest,
    PhotosUpdateProfilePhotoResponse, PhotosUploadContactProfilePhotoRequest,
    PhotosUploadContactProfilePhotoResponse, PhotosUploadProfilePhotoRequest,
    PhotosUploadProfilePhotoResponse, PrivacyRule, PrivacyValueAllowAllCtor,
    PrivacyValueAllowBotsCtor, PrivacyValueAllowChatParticipantsCtor,
    PrivacyValueAllowCloseFriendsCtor, PrivacyValueAllowContactsCtor, PrivacyValueAllowPremiumCtor,
    PrivacyValueAllowUsersCtor, PrivacyValueDisallowAllCtor, PrivacyValueDisallowBotsCtor,
    PrivacyValueDisallowChatParticipantsCtor, PrivacyValueDisallowContactsCtor,
    PrivacyValueDisallowUsersCtor, ReceivedNotifyMessage, ReceivedNotifyMessageCtor, SavedDialog,
    SavedDialogCtor, UkMessage, UkUpdate, UkUpdates, UpdateChannelReadMessagesContentsCtor,
    UpdateChannelTooLongCtor, UpdateChannelUserTypingCtor, UpdateChatUserTypingCtor,
    UpdateDeleteChannelMessagesCtor, UpdateDeleteMessagesCtor, UpdateDialogPinnedCtor,
    UpdateDialogStateCtor, UpdateDialogUnreadMarkCtor, UpdateFolderPeersCtor,
    UpdatePinnedDialogsCtor, UpdatePtsChangedCtor, UpdateReadChannelInboxCtor,
    UpdateReadHistoryInboxCtor, UpdateReadMessagesContentsCtor, UpdateUserTypingCtor, UpdatesCtor,
    UpdatesState, UpdatesStateCtor, User, UserCtor, UserEmptyCtor, UserFull, UserFullCtor,
    UserStatus, UserStatusOfflineCtor, UserStatusOnlineCtor, UsersGetFullUserRequest,
    UsersGetFullUserResponse, UsersUserFull, UsersUserFullCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult};

use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::dialog_state::{
    apply_message_dialog_event, read_history_dialog_update, read_history_is_already_applied,
    MessageDialogEvent,
};
use crate::messaging::gateway::method_registry::MethodMeta;
use crate::messaging::update_state::UpdateStateSnapshot;
use crate::repository::chat_channel_entities::{
    ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole, ChannelType, ChatEntity,
    ChatParticipantEntity, NewAdminLogEventEntity, ParticipantRole, PrivacyRuleEntity,
};
use crate::repository::chat_channel_traits::{
    AdminLogRepository, ChannelFilter, ChannelParticipantRepository, ChannelRepository,
    ChatParticipantRepository, ChatRepository, ContactRepository, FeedInteractionRepository,
};
use crate::repository::dialog_repository::{DialogData, DialogRepository};
use crate::repository::traits::{MessageRepository, Pagination, TenantAppMappingRepository};
use crate::repository::RepositoryError;
use crate::repository::{
    MessageEntity, NewMessageEntity, TenantAppMappingFilter, UpdateUserEntity, UserRepository,
};
use crate::services::billing_checker::{
    quota_error_to_protocol_error, BillingChecker, BillingResult, NoOpBillingChecker, QuotaError,
};
use crate::updates::manager::UpdatesManager;

pub const REVOKE_TIME_LIMIT_SECS: u64 = 120;

fn empty_uk_updates() -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![],
            users: vec![],
            chats: vec![],
            date: chrono::Utc::now().timestamp() as i32,
            seq: 0,
        })),
    }
}

fn affected_messages_response(pts: i32, pts_count: i32) -> Vec<u8> {
    let resp = MessagesDeleteMessagesResponse {
        result: Some(MessagesAffectedMessages {
            kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                MessagesAffectedMessagesCtor { pts, pts_count },
            )),
        }),
    };
    resp.encode_to_vec()
}

fn pin_updates_response() -> Vec<u8> {
    let resp = MessagesUpdatePinnedMessageResponse {
        result: Some(empty_uk_updates()),
    };
    resp.encode_to_vec()
}

fn send_message_response(updates: Vec<UkUpdate>, seq: i32) -> Vec<u8> {
    let resp = MessagesSendMessageResponse {
        result: Some(UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates,
                users: vec![],
                chats: vec![],
                date: chrono::Utc::now().timestamp() as i32,
                seq,
            })),
        }),
    };
    resp.encode_to_vec()
}

fn send_media_response(updates: Vec<UkUpdate>, seq: i32) -> Vec<u8> {
    let resp = MessagesSendMediaResponse {
        result: Some(UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates,
                users: vec![],
                chats: vec![],
                date: chrono::Utc::now().timestamp() as i32,
                seq,
            })),
        }),
    };
    resp.encode_to_vec()
}

fn send_multi_media_response(updates: Vec<UkUpdate>, seq: i32) -> Vec<u8> {
    let resp = MessagesSendMultiMediaResponse {
        result: Some(UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates,
                users: vec![],
                chats: vec![],
                date: chrono::Utc::now().timestamp() as i32,
                seq,
            })),
        }),
    };
    resp.encode_to_vec()
}

fn forward_messages_response(updates: Vec<UkUpdate>, seq: i32) -> Vec<u8> {
    let resp = MessagesForwardMessagesResponse {
        result: Some(UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates,
                users: vec![],
                chats: vec![],
                date: chrono::Utc::now().timestamp() as i32,
                seq,
            })),
        }),
    };
    resp.encode_to_vec()
}

fn default_peer_notify_settings() -> PeerNotifySettings {
    PeerNotifySettings {
        kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
            PeerNotifySettingsCtor {
                show_previews: None,
                silent: None,
                mute_until: None,
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            },
        )),
    }
}

fn to_chat_result(chat: &ChatEntity) -> Chat {
    Chat {
        kind: Some(chat::Kind::Chat(ChatCtor {
            id: chat.id,
            title: chat.title.clone(),
            photo: Some(ChatPhoto {
                kind: Some(chat_photo::Kind::ChatPhotoEmpty(ChatPhotoEmptyCtor {})),
            }),
            participants_count: chat.participant_count.max(0),
            date: clamp_i64_to_i32(chat.created_at.timestamp()),
            version: clamp_i64_to_i32(chat.pts),
            ..Default::default()
        })),
    }
}

fn to_channel_chat_result(channel: &ChannelEntity) -> Chat {
    let mut ctor = ChannelCtor::default();
    ctor.id = channel.id;
    ctor.title = channel.title.clone();
    ctor.username = channel.username.clone();
    ctor.date = clamp_i64_to_i32(channel.created_at.timestamp());
    ctor.participants_count = Some(channel.participant_count);
    ctor.broadcast = Some(matches!(channel.channel_type, ChannelType::Broadcast));
    ctor.megagroup = Some(matches!(channel.channel_type, ChannelType::Megagroup));
    ctor.forum = Some(channel.forum_enabled);
    ctor.join_request = Some(channel.join_request_required);
    ctor.slowmode_enabled = Some(channel.slowmode_seconds > 0);
    Chat {
        kind: Some(chat::Kind::Channel(ctor)),
    }
}

#[derive(Clone)]
enum SavedDialogItem {
    Chat(ChatEntity),
    Channel(ChannelEntity),
}

impl SavedDialogItem {
    fn id(&self) -> i64 {
        match self {
            SavedDialogItem::Chat(chat) => chat.id,
            SavedDialogItem::Channel(channel) => channel.id,
        }
    }

    fn updated_at_ts(&self) -> i64 {
        match self {
            SavedDialogItem::Chat(chat) => chat.updated_at.timestamp(),
            SavedDialogItem::Channel(channel) => channel.updated_at.timestamp(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SavedDialogPinKey {
    Chat(i64),
    Channel(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum DialogUnreadMarkKey {
    User(i64),
    Chat(i64),
    Channel(i64),
    Folder(i32),
}

impl SavedDialogPinKey {
    fn from_item(item: &SavedDialogItem) -> Self {
        match item {
            SavedDialogItem::Chat(chat) => SavedDialogPinKey::Chat(chat.id),
            SavedDialogItem::Channel(channel) => SavedDialogPinKey::Channel(channel.id),
        }
    }
}

fn parse_saved_dialog_pin_rule_variant(variant: &str) -> Option<SavedDialogPinKey> {
    let (kind, raw_id) = variant.split_once(':')?;
    let id = raw_id.parse::<i64>().ok()?;
    if id <= 0 {
        return None;
    }
    match kind {
        "chat" => Some(SavedDialogPinKey::Chat(id)),
        "channel" => Some(SavedDialogPinKey::Channel(id)),
        _ => None,
    }
}

fn load_saved_dialog_pin_order(
    contact_repo: &Arc<dyn ContactRepository>,
    user_id: i64,
) -> ProtocolResult<Vec<SavedDialogPinKey>> {
    let rules = block_on_repo(contact_repo.get_privacy_rules(user_id, SAVED_DIALOG_PINS_KEY))?;
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    for rule in rules {
        let Some(key) = parse_saved_dialog_pin_rule_variant(&rule.variant) else {
            continue;
        };
        if seen.insert(key) {
            order.push(key);
        }
    }
    Ok(order)
}

// ---------------------------------------------------------------------------
// Dialog pin order (regular dialogs, not saved dialogs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DialogPinKey {
    User(i64),
    Chat(i64),
    Channel(i64),
}

fn dialog_pin_rule_variant(key: DialogPinKey) -> String {
    match key {
        DialogPinKey::User(user_id) => format!("user:{}", user_id),
        DialogPinKey::Chat(chat_id) => format!("chat:{}", chat_id),
        DialogPinKey::Channel(channel_id) => format!("channel:{}", channel_id),
    }
}

fn parse_dialog_pin_rule_variant(variant: &str) -> Option<DialogPinKey> {
    let (kind, raw_id) = variant.split_once(':')?;
    let id = raw_id.parse::<i64>().ok()?;
    if id <= 0 {
        return None;
    }
    match kind {
        "user" => Some(DialogPinKey::User(id)),
        "chat" => Some(DialogPinKey::Chat(id)),
        "channel" => Some(DialogPinKey::Channel(id)),
        _ => None,
    }
}

fn load_dialog_pin_order(
    contact_repo: &Arc<dyn ContactRepository>,
    user_id: i64,
) -> ProtocolResult<Vec<DialogPinKey>> {
    let rules = block_on_repo(contact_repo.get_privacy_rules(user_id, DIALOG_PINS_KEY))?;
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    for rule in rules {
        let Some(key) = parse_dialog_pin_rule_variant(&rule.variant) else {
            continue;
        };
        if seen.insert(key) {
            order.push(key);
        }
    }
    Ok(order)
}

fn save_dialog_pin_order(
    contact_repo: &Arc<dyn ContactRepository>,
    user_id: i64,
    order: &[DialogPinKey],
) -> ProtocolResult<()> {
    let mut deduped = Vec::new();
    let mut seen = HashSet::new();
    for key in order {
        if seen.insert(*key) {
            deduped.push(*key);
        }
    }
    let rules = deduped
        .into_iter()
        .map(|key| PrivacyRuleEntity {
            variant: dialog_pin_rule_variant(key),
            user_ids: vec![],
            chat_ids: vec![],
        })
        .collect::<Vec<_>>();
    block_on_repo(contact_repo.set_privacy_rules(user_id, DIALOG_PINS_KEY.to_string(), rules))
}

fn resolve_dialog_pin_key(
    input_dialog_peer: &im_protocol::protocol::InputDialogPeer,
    caller_id: i64,
    default_app_id: Option<i64>,
) -> ProtocolResult<Option<DialogPinKey>> {
    match input_dialog_peer.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(inner)) => {
            let input_peer = inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "input dialog peer is missing peer".to_string(),
            })?;
            let (resolved_peer, _) =
                resolve_input_peer_with_default(input_peer, caller_id, default_app_id)?;
            let key = match resolved_peer.kind.as_ref() {
                Some(peer::Kind::PeerUser(user)) => Some(DialogPinKey::User(user.user_id)),
                Some(peer::Kind::PeerChat(chat)) => Some(DialogPinKey::Chat(chat.chat_id)),
                Some(peer::Kind::PeerChannel(channel)) => {
                    Some(DialogPinKey::Channel(channel.channel_id))
                }
                _ => None,
            };
            Ok(key)
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(_)) => Ok(None),
        None => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid input dialog peer".to_string(),
        }),
    }
}

/// Convert DialogPinKey → (peer_type: String, peer_id: i64)
fn dialog_pin_key_to_peer(key: &DialogPinKey) -> (String, i64) {
    match key {
        DialogPinKey::User(id) => ("user".to_string(), *id),
        DialogPinKey::Chat(id) => ("chat".to_string(), *id),
        DialogPinKey::Channel(id) => ("channel".to_string(), *id),
    }
}

fn peer_to_dialog_coords(peer: &Peer) -> Option<(&'static str, i64)> {
    match peer.kind.as_ref()? {
        peer::Kind::PeerUser(user) => Some(("user", user.user_id)),
        peer::Kind::PeerChat(chat) => Some(("chat", chat.chat_id)),
        peer::Kind::PeerChannel(channel) => Some(("channel", channel.channel_id)),
        _ => None,
    }
}

fn dialog_data_to_peer(dialog: &DialogData, default_app_id: Option<i64>) -> Option<Peer> {
    if dialog.peer_id <= 0 {
        return None;
    }
    let kind = match dialog.peer_type.as_str() {
        "user" => peer::Kind::PeerUser(PeerUserCtor {
            user_id: dialog.peer_id,
            app_id: default_app_id,
        }),
        "chat" => peer::Kind::PeerChat(PeerChatCtor {
            chat_id: dialog.peer_id,
            app_id: default_app_id,
        }),
        "channel" => peer::Kind::PeerChannel(PeerChannelCtor {
            channel_id: dialog.peer_id,
            app_id: default_app_id,
        }),
        _ => return None,
    };
    Some(Peer { kind: Some(kind) })
}

fn peer_to_folder_peer(peer: Peer, folder_id: i32) -> FolderPeer {
    FolderPeer {
        kind: Some(folder_peer::Kind::FolderPeer(FolderPeerCtor {
            peer: Some(peer),
            folder_id,
        })),
    }
}

fn dialog_pin_key_from_peer(peer_type: &str, peer_id: i64) -> Option<DialogPinKey> {
    if peer_id <= 0 {
        return None;
    }
    match peer_type {
        "user" => Some(DialogPinKey::User(peer_id)),
        "chat" => Some(DialogPinKey::Chat(peer_id)),
        "channel" => Some(DialogPinKey::Channel(peer_id)),
        _ => None,
    }
}

fn dialog_pin_key_to_dialog_peer(key: DialogPinKey, default_app_id: Option<i64>) -> DialogPeer {
    let peer = match key {
        DialogPinKey::User(user_id) => Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id,
                app_id: default_app_id,
            })),
        },
        DialogPinKey::Chat(chat_id) => Peer {
            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                chat_id,
                app_id: default_app_id,
            })),
        },
        DialogPinKey::Channel(channel_id) => Peer {
            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                channel_id,
                app_id: default_app_id,
            })),
        },
    };
    DialogPeer {
        kind: Some(im_protocol::protocol::dialog_peer::Kind::DialogPeer(
            DialogPeerCtor { peer: Some(peer) },
        )),
    }
}

fn record_dialog_pinned_update_for_user(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    key: DialogPinKey,
    pinned: bool,
    default_app_id: Option<i64>,
) {
    let state = updates_manager.next_user_state_for_app(app_id, user_id);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogPinned(
            UpdateDialogPinnedCtor {
                pinned: Some(pinned),
                folder_id: None,
                peer: Some(dialog_pin_key_to_dialog_peer(key, default_app_id)),
            },
        )),
    };
    updates_manager.record_user_update_for_app_device(
        app_id, user_id, device_id, state.pts, state.seq, update,
    );
}

fn record_pinned_dialogs_update_for_user(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    order: Vec<DialogPinKey>,
    folder_id: Option<i32>,
    default_app_id: Option<i64>,
) {
    let state = updates_manager.next_user_state_for_app(app_id, user_id);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdatePinnedDialogs(
            UpdatePinnedDialogsCtor {
                folder_id,
                order: order
                    .into_iter()
                    .map(|key| dialog_pin_key_to_dialog_peer(key, default_app_id))
                    .collect(),
            },
        )),
    };
    updates_manager.record_user_update_for_app_device(
        app_id, user_id, device_id, state.pts, state.seq, update,
    );
}

fn build_folder_peers_update(folder_peers: Vec<FolderPeer>, pts: i32, pts_count: i32) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateFolderPeers(UpdateFolderPeersCtor {
            folder_peers,
            pts,
            pts_count,
        })),
    }
}

fn record_folder_peers_update_for_user(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    folder_peers: Vec<FolderPeer>,
    pts_count: i32,
) -> UpdateStateSnapshot {
    let state = updates_manager.next_user_state_for_app(app_id, user_id);
    let update = build_folder_peers_update(folder_peers, clamp_i64_to_i32(state.pts), pts_count);
    updates_manager.record_user_update_for_app_device(
        app_id, user_id, device_id, state.pts, state.seq, update,
    );
    state
}

fn load_dialog_unread_mark_keys(
    contact_repo: &Arc<dyn ContactRepository>,
    user_id: i64,
) -> ProtocolResult<BTreeSet<DialogUnreadMarkKey>> {
    let rules = block_on_repo(contact_repo.get_privacy_rules(user_id, DIALOG_UNREAD_MARKS_KEY))?;
    let mut keys = BTreeSet::new();
    for rule in rules {
        let Some(key) = parse_dialog_unread_mark_rule_variant(&rule.variant) else {
            continue;
        };
        keys.insert(key);
    }
    Ok(keys)
}

fn dialog_unread_mark_rule_variant(key: DialogUnreadMarkKey) -> String {
    match key {
        DialogUnreadMarkKey::User(user_id) => format!("peer:user:{}", user_id),
        DialogUnreadMarkKey::Chat(chat_id) => format!("peer:chat:{}", chat_id),
        DialogUnreadMarkKey::Channel(channel_id) => format!("peer:channel:{}", channel_id),
        DialogUnreadMarkKey::Folder(folder_id) => format!("folder:{}", folder_id),
    }
}

fn save_dialog_unread_mark_keys(
    contact_repo: &Arc<dyn ContactRepository>,
    user_id: i64,
    keys: &BTreeSet<DialogUnreadMarkKey>,
) -> ProtocolResult<()> {
    let rules = keys
        .iter()
        .map(|key| PrivacyRuleEntity {
            variant: dialog_unread_mark_rule_variant(*key),
            user_ids: vec![],
            chat_ids: vec![],
        })
        .collect::<Vec<_>>();
    block_on_repo(contact_repo.set_privacy_rules(
        user_id,
        DIALOG_UNREAD_MARKS_KEY.to_string(),
        rules,
    ))
}

fn resolve_saved_dialog_pin_key(
    input_dialog_peer: &im_protocol::protocol::InputDialogPeer,
    caller_id: i64,
    default_app_id: Option<i64>,
) -> ProtocolResult<Option<SavedDialogPinKey>> {
    match input_dialog_peer.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(inner)) => {
            let input_peer = inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "input dialog peer is missing peer".to_string(),
            })?;
            let (resolved_peer, _) =
                resolve_input_peer_with_default(input_peer, caller_id, default_app_id)?;
            let key = match resolved_peer.kind.as_ref() {
                Some(peer::Kind::PeerChat(chat)) => Some(SavedDialogPinKey::Chat(chat.chat_id)),
                Some(peer::Kind::PeerChannel(channel)) => {
                    Some(SavedDialogPinKey::Channel(channel.channel_id))
                }
                _ => None,
            };
            Ok(key)
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) => {
            if folder.folder_id < 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "folder_id must be non-negative".to_string(),
                });
            }
            Ok(None)
        }
        None => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid input dialog peer".to_string(),
        }),
    }
}

fn resolve_dialog_unread_mark_key(
    input_dialog_peer: &im_protocol::protocol::InputDialogPeer,
    caller_id: i64,
    default_app_id: Option<i64>,
    chat_repo: &Arc<dyn ChatRepository>,
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    channel_repo: &Arc<dyn ChannelRepository>,
    channel_participant_repo: &Arc<dyn ChannelParticipantRepository>,
) -> ProtocolResult<DialogUnreadMarkKey> {
    match input_dialog_peer.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(inner)) => {
            let input_peer = inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "input dialog peer is missing peer".to_string(),
            })?;
            let (resolved_peer, _) =
                resolve_input_peer_with_default(input_peer, caller_id, default_app_id)?;
            resolve_messages_peer_scope(
                caller_id,
                &resolved_peer,
                chat_repo,
                chat_participant_repo,
                channel_repo,
                channel_participant_repo,
            )?;
            match resolved_peer.kind.as_ref() {
                Some(peer::Kind::PeerUser(user)) if user.user_id > 0 => {
                    Ok(DialogUnreadMarkKey::User(user.user_id))
                }
                Some(peer::Kind::PeerChat(chat)) if chat.chat_id > 0 => {
                    Ok(DialogUnreadMarkKey::Chat(chat.chat_id))
                }
                Some(peer::Kind::PeerChannel(channel)) if channel.channel_id > 0 => {
                    Ok(DialogUnreadMarkKey::Channel(channel.channel_id))
                }
                _ => Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid input dialog peer".to_string(),
                }),
            }
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) => {
            if folder.folder_id < 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "folder_id must be non-negative".to_string(),
                });
            }
            Ok(DialogUnreadMarkKey::Folder(folder.folder_id))
        }
        None => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid input dialog peer".to_string(),
        }),
    }
}

fn parse_dialog_unread_mark_rule_variant(variant: &str) -> Option<DialogUnreadMarkKey> {
    let mut parts = variant.split(':');
    match parts.next()? {
        "peer" => {
            let peer_kind = parts.next()?;
            let raw_id = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let id = raw_id.parse::<i64>().ok()?;
            if id <= 0 {
                return None;
            }
            match peer_kind {
                "user" => Some(DialogUnreadMarkKey::User(id)),
                "chat" => Some(DialogUnreadMarkKey::Chat(id)),
                "channel" => Some(DialogUnreadMarkKey::Channel(id)),
                _ => None,
            }
        }
        "folder" => {
            let raw_id = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let id = raw_id.parse::<i32>().ok()?;
            if id < 0 {
                return None;
            }
            Some(DialogUnreadMarkKey::Folder(id))
        }
        _ => None,
    }
}

fn dialog_unread_mark_key_to_peer(
    key: DialogUnreadMarkKey,
    default_app_id: Option<i64>,
) -> Option<Peer> {
    match key {
        DialogUnreadMarkKey::User(user_id) => Some(Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id,
                app_id: default_app_id,
            })),
        }),
        DialogUnreadMarkKey::Chat(chat_id) => Some(Peer {
            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                chat_id,
                app_id: default_app_id,
            })),
        }),
        DialogUnreadMarkKey::Channel(channel_id) => Some(Peer {
            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                channel_id,
                app_id: default_app_id,
            })),
        }),
        DialogUnreadMarkKey::Folder(_) => None,
    }
}

fn dialog_unread_mark_key_to_dialog_peer(
    key: DialogUnreadMarkKey,
    default_app_id: Option<i64>,
) -> DialogPeer {
    match key {
        DialogUnreadMarkKey::Folder(folder_id) => DialogPeer {
            kind: Some(im_protocol::protocol::dialog_peer::Kind::DialogPeerFolder(
                DialogPeerFolderCtor { folder_id },
            )),
        },
        _ => DialogPeer {
            kind: Some(im_protocol::protocol::dialog_peer::Kind::DialogPeer(
                DialogPeerCtor {
                    peer: dialog_unread_mark_key_to_peer(key, default_app_id),
                },
            )),
        },
    }
}

fn record_dialog_unread_mark_update_for_user(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    mark_key: DialogUnreadMarkKey,
    unread: bool,
    default_app_id: Option<i64>,
) {
    let state = updates_manager.next_user_state_for_app(app_id, user_id);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogUnreadMark(
            UpdateDialogUnreadMarkCtor {
                unread: Some(unread),
                peer: Some(dialog_unread_mark_key_to_dialog_peer(
                    mark_key,
                    default_app_id,
                )),
                saved_peer_id: None,
            },
        )),
    };
    updates_manager.record_user_update_for_app_device(
        app_id, user_id, device_id, state.pts, state.seq, update,
    );
}

fn saved_dialog_pin_key_to_input_peer(
    key: SavedDialogPinKey,
    default_app_id: Option<i64>,
) -> InputPeer {
    match key {
        SavedDialogPinKey::Chat(chat_id) => InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(
                im_protocol::protocol::InputPeerChatCtor {
                    chat_id,
                    app_id: default_app_id,
                },
            )),
        },
        SavedDialogPinKey::Channel(channel_id) => InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(
                im_protocol::protocol::InputPeerChannelCtor {
                    channel_id,
                    access_hash: 0,
                    app_id: default_app_id,
                },
            )),
        },
    }
}

fn dialog_unread_mark_key_to_input_peer(
    key: DialogUnreadMarkKey,
    default_app_id: Option<i64>,
) -> Option<InputPeer> {
    match key {
        DialogUnreadMarkKey::User(user_id) => Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(
                im_protocol::protocol::InputPeerUserCtor {
                    user_id,
                    access_hash: 0,
                    app_id: default_app_id,
                },
            )),
        }),
        DialogUnreadMarkKey::Chat(chat_id) => Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChat(
                im_protocol::protocol::InputPeerChatCtor {
                    chat_id,
                    app_id: default_app_id,
                },
            )),
        }),
        DialogUnreadMarkKey::Channel(channel_id) => Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(
                im_protocol::protocol::InputPeerChannelCtor {
                    channel_id,
                    access_hash: 0,
                    app_id: default_app_id,
                },
            )),
        }),
        DialogUnreadMarkKey::Folder(_) => None,
    }
}

fn dialog_filter_title(text: &str) -> im_protocol::protocol::TextWithEntities {
    im_protocol::protocol::TextWithEntities {
        kind: Some(
            im_protocol::protocol::text_with_entities::Kind::TextWithEntities(
                im_protocol::protocol::TextWithEntitiesCtor {
                    text: text.to_string(),
                    entities: vec![],
                },
            ),
        ),
    }
}

fn dialog_for_chat(chat: &ChatEntity, top_message: i32, default_app_id: Option<i64>) -> Dialog {
    Dialog {
        kind: Some(dialog::Kind::Dialog(DialogCtor {
            app_id: default_app_id,
            pinned: None,
            unread_mark: None,
            view_forum_as_messages: None,
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                    chat_id: chat.id,
                    app_id: default_app_id,
                })),
            }),
            top_message: top_message.max(0),
            read_inbox_max_id: 0,
            read_outbox_max_id: 0,
            unread_count: 0,
            unread_mentions_count: 0,
            unread_reactions_count: 0,
            notify_settings: Some(default_peer_notify_settings()),
            pts: Some(clamp_i64_to_i32(chat.pts)),
            draft: None,
            folder_id: None,
            ttl_period: None,
        })),
    }
}

fn dialog_for_channel(
    channel: &ChannelEntity,
    top_message: i32,
    default_app_id: Option<i64>,
) -> Dialog {
    Dialog {
        kind: Some(dialog::Kind::Dialog(DialogCtor {
            app_id: default_app_id,
            pinned: None,
            unread_mark: None,
            view_forum_as_messages: None,
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: channel.id,
                    app_id: default_app_id,
                })),
            }),
            top_message: top_message.max(0),
            read_inbox_max_id: 0,
            read_outbox_max_id: 0,
            unread_count: 0,
            unread_mentions_count: 0,
            unread_reactions_count: 0,
            notify_settings: Some(default_peer_notify_settings()),
            pts: Some(clamp_i64_to_i32(channel.pts)),
            draft: None,
            folder_id: None,
            ttl_period: None,
        })),
    }
}

fn dialog_for_user(user_id: i64, top_message: i32, default_app_id: Option<i64>) -> Dialog {
    Dialog {
        kind: Some(dialog::Kind::Dialog(DialogCtor {
            app_id: default_app_id,
            pinned: None,
            unread_mark: None,
            view_forum_as_messages: None,
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id,
                    app_id: default_app_id,
                })),
            }),
            top_message: top_message.max(0),
            read_inbox_max_id: 0,
            read_outbox_max_id: 0,
            unread_count: 0,
            unread_mentions_count: 0,
            unread_reactions_count: 0,
            notify_settings: Some(default_peer_notify_settings()),
            pts: None,
            draft: None,
            folder_id: None,
            ttl_period: None,
        })),
    }
}

fn apply_dialog_repository_metadata(
    dialog: &mut Dialog,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) {
    if let Some(dialog::Kind::Dialog(ref mut inner)) = dialog.kind {
        if db_dialog.top_message > 0 {
            inner.top_message = clamp_i64_to_i32(db_dialog.top_message);
        }
        inner.unread_count = db_dialog.unread_count;
        inner.read_inbox_max_id = clamp_i64_to_i32(db_dialog.read_inbox_max);
        inner.pts = Some(clamp_i64_to_i32(db_dialog.pts));
        inner.folder_id = Some(db_dialog.folder_id);
        if db_dialog.pinned_order.is_some() {
            inner.pinned = Some(true);
        }
    }
}

fn derive_read_outbox_max_for_dialog(
    message_repo: &Arc<dyn MessageRepository>,
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) -> ProtocolResult<i32> {
    let messages = protocol_messages_for_dialog(message_repo, caller_id, db_dialog)?;
    Ok(derive_read_outbox_max_from_messages(&messages, caller_id))
}

fn derive_read_outbox_max_from_messages(messages: &[MessageEntity], caller_id: i64) -> i32 {
    messages
        .iter()
        .filter(|message| {
            message_sender_id(message).is_some_and(|sender_id| sender_id == caller_id)
        })
        .map(protocol_message_id_from_entity)
        .filter(|message_id| *message_id > 0)
        .max()
        .unwrap_or(0)
}

fn derive_unread_mentions_for_dialog(
    message_repo: &Arc<dyn MessageRepository>,
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) -> ProtocolResult<i32> {
    let messages = protocol_messages_for_dialog(message_repo, caller_id, db_dialog)?;
    Ok(derive_unread_mentions_from_messages(
        &messages, caller_id, db_dialog,
    ))
}

fn derive_unread_mentions_from_messages(
    messages: &[MessageEntity],
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) -> i32 {
    clamp_i64_to_i32(
        messages
            .iter()
            .filter(|message| message.app_id == db_dialog.app_id)
            .filter(|message| {
                protocol_message_id_from_entity(message) > db_dialog.read_inbox_max as i32
            })
            .filter(|message| {
                message_sender_id(message).map_or(true, |sender_id| sender_id != caller_id)
            })
            .filter(|message| message_mentions_user(message, caller_id))
            .count() as i64,
    )
}

fn derive_unread_reactions_for_dialog(
    message_repo: &Arc<dyn MessageRepository>,
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) -> ProtocolResult<i32> {
    let messages = protocol_messages_for_dialog(message_repo, caller_id, db_dialog)?;
    Ok(derive_unread_reactions_from_messages(
        &messages, caller_id, db_dialog,
    ))
}

fn derive_unread_reactions_from_messages(
    messages: &[MessageEntity],
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) -> i32 {
    clamp_i64_to_i32(
        messages
            .iter()
            .filter(|message| message.app_id == db_dialog.app_id)
            .filter(|message| {
                protocol_message_id_from_entity(message) > db_dialog.read_inbox_max as i32
            })
            .filter(|message| {
                message_sender_id(message).map_or(true, |sender_id| sender_id != caller_id)
            })
            .map(|message| message_unread_reactions_count_for_user(message, caller_id))
            .sum::<i64>(),
    )
}

fn apply_derived_dialog_counters(
    dialog: &mut Dialog,
    message_repo: &Arc<dyn MessageRepository>,
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
) -> ProtocolResult<()> {
    let messages = protocol_messages_for_dialog(message_repo, caller_id, db_dialog)?;
    apply_derived_dialog_counters_from_messages(dialog, caller_id, db_dialog, &messages);
    Ok(())
}

fn apply_derived_dialog_counters_from_messages(
    dialog: &mut Dialog,
    caller_id: i64,
    db_dialog: &crate::repository::dialog_repository::DialogData,
    messages: &[MessageEntity],
) {
    let read_outbox_max_id = derive_read_outbox_max_from_messages(messages, caller_id);
    let unread_mentions_count =
        derive_unread_mentions_from_messages(messages, caller_id, db_dialog);
    let unread_reactions_count =
        derive_unread_reactions_from_messages(messages, caller_id, db_dialog);
    if let Some(dialog::Kind::Dialog(ref mut inner)) = dialog.kind {
        inner.read_outbox_max_id = read_outbox_max_id;
        inner.unread_mentions_count = unread_mentions_count;
        inner.unread_reactions_count = unread_reactions_count;
    }
}

fn derived_dialog_data_for_peer(
    app_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
    top_message: i64,
) -> DialogData {
    DialogData {
        app_id,
        owner_user_id,
        peer_type: peer_type.to_string(),
        peer_id,
        top_message,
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

fn user_empty_result(user_id: i64) -> User {
    User {
        kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id: user_id })),
    }
}

fn private_dialog_peer_user_id_from_message(
    message: &MessageEntity,
    caller_id: i64,
) -> Option<i64> {
    if !message.target_type.eq_ignore_ascii_case("user") {
        return None;
    }
    let target_user_id = message
        .target_id
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)?;
    if target_user_id == caller_id {
        return message_sender_id(message).filter(|value| *value > 0 && *value != caller_id);
    }
    if target_user_id > 0 {
        return Some(target_user_id);
    }
    None
}

fn load_private_dialog_latest_messages(
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    caller_id: i64,
    max_dialogs: usize,
) -> ProtocolResult<Vec<(i64, MessageEntity)>> {
    if max_dialogs == 0 {
        return Ok(Vec::new());
    }
    let page_size: u32 = 200;
    let mut page: u32 = 1;
    let mut candidates = Vec::new();
    let mut seen_message_ids = HashSet::new();
    let mut latest_by_peer = Vec::new();
    let mut seen_peer_ids = HashSet::new();

    loop {
        let paged =
            block_on_repo(message_repo.find_by_user(caller_id, Pagination::new(page, page_size)))?;
        if paged.items.is_empty() {
            break;
        }
        for message in paged.items {
            if seen_message_ids.insert(message.id) {
                candidates.push(message);
            }
        }
        let fetched = (page as u64).saturating_mul(page_size as u64);
        if fetched >= paged.total.max(0) as u64 || page >= 10_000 {
            break;
        }
        page = page.saturating_add(1);
    }

    let target_limit = (max_dialogs.saturating_mul(8)).clamp(50, 2000) as u32;
    let inbound = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        "user",
        caller_id.to_string().as_str(),
        target_limit,
    ))?;
    for message in inbound {
        if seen_message_ids.insert(message.id) {
            candidates.push(message);
        }
    }

    candidates.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then(
                protocol_message_id_from_entity(right).cmp(&protocol_message_id_from_entity(left)),
            )
            .then(right.id.cmp(&left.id))
    });

    for message in candidates {
        let Some(peer_user_id) = private_dialog_peer_user_id_from_message(&message, caller_id)
        else {
            continue;
        };
        if !seen_peer_ids.insert(peer_user_id) {
            continue;
        }
        latest_by_peer.push((peer_user_id, message));
        if latest_by_peer.len() >= max_dialogs {
            break;
        }
    }

    Ok(latest_by_peer)
}

fn saved_dialog_default_top_message(item: &SavedDialogItem) -> i32 {
    match item {
        SavedDialogItem::Chat(chat) => clamp_i64_to_i32(chat.pts.max(0)),
        SavedDialogItem::Channel(channel) => clamp_i64_to_i32(channel.pts.max(0)),
    }
}

fn saved_dialog_for_chat(
    chat: &ChatEntity,
    top_message: i32,
    default_app_id: Option<i64>,
) -> SavedDialog {
    SavedDialog {
        kind: Some(saved_dialog::Kind::SavedDialog(SavedDialogCtor {
            pinned: None,
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                    chat_id: chat.id,
                    app_id: default_app_id,
                })),
            }),
            top_message: top_message.max(0),
        })),
    }
}

fn saved_dialog_for_channel(
    channel: &ChannelEntity,
    top_message: i32,
    default_app_id: Option<i64>,
) -> SavedDialog {
    SavedDialog {
        kind: Some(saved_dialog::Kind::SavedDialog(SavedDialogCtor {
            pinned: None,
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: channel.id,
                    app_id: default_app_id,
                })),
            }),
            top_message: top_message.max(0),
        })),
    }
}

fn protocol_message_id_from_entity(message: &MessageEntity) -> i32 {
    if let Some(protocol_message_id) = message.protocol_message_id.filter(|value| *value > 0) {
        return protocol_message_id;
    }
    let metadata_id = message
        .metadata
        .as_ref()
        .and_then(|meta| meta.get("protocol_message_id"))
        .and_then(|value| value.as_i64())
        .filter(|value| *value > 0)
        .map(clamp_i64_to_i32);
    metadata_id.unwrap_or_else(|| clamp_i64_to_i32(stable_i64_hash(&message.id.to_string())))
}

fn metadata_app_id_from_keys(message: &MessageEntity, keys: &[&str]) -> Option<i64> {
    let raw = message.metadata.as_ref()?;
    for key in keys {
        let value = raw.get(*key).and_then(|value| value.as_i64());
        if let Some(app_id) = normalize_optional_app_id(value) {
            return Some(app_id);
        }
    }
    None
}

fn protocol_sender_peer_from_entity(
    message: &MessageEntity,
    default_app_id: Option<i64>,
) -> Option<Peer> {
    let sender_id = message
        .metadata
        .as_ref()
        .and_then(|meta| meta.get("protocol_sender_id"))
        .and_then(|value| value.as_i64())
        .filter(|value| *value > 0)?;
    let sender_app_id = metadata_app_id_from_keys(
        message,
        &[
            "protocol_sender_app_id",
            "sender_app_id",
            "from_app_id",
            "app_id",
        ],
    )
    .or(default_app_id);
    Some(Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: sender_id,
            app_id: sender_app_id,
        })),
    })
}

fn peer_from_message_target(message: &MessageEntity, default_app_id: Option<i64>) -> Option<Peer> {
    let target_id = message
        .target_id
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)?;
    let target_app_id = metadata_app_id_from_keys(
        message,
        &["target_app_id", "peer_app_id", "dialog_app_id", "app_id"],
    )
    .or(default_app_id);
    let kind = if message.target_type.eq_ignore_ascii_case("chat") {
        Some(peer::Kind::PeerChat(PeerChatCtor {
            chat_id: target_id,
            app_id: target_app_id,
        }))
    } else if message.target_type.eq_ignore_ascii_case("channel") {
        Some(peer::Kind::PeerChannel(PeerChannelCtor {
            channel_id: target_id,
            app_id: target_app_id,
        }))
    } else if message.target_type.eq_ignore_ascii_case("user") {
        Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: target_id,
            app_id: target_app_id,
        }))
    } else {
        None
    }?;
    Some(Peer { kind: Some(kind) })
}

fn uk_message_zymix_from_entity(
    message: &MessageEntity,
    peer: Option<Peer>,
    default_app_id: Option<i64>,
) -> Option<UkMessage> {
    let message_id = protocol_message_id_from_entity(message);
    if message_id <= 0 {
        return None;
    }
    let peer_id = peer.or_else(|| peer_from_message_target(message, default_app_id))?;
    Some(UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id: message_id,
            from_id: protocol_sender_peer_from_entity(message, default_app_id),
            peer_id: Some(peer_id),
            date: clamp_i64_to_i32(message.created_at.timestamp()),
            payload: message.content.clone(),
        })),
    })
}

fn extract_input_message_id(input: &im_protocol::protocol::InputMessage) -> Option<i32> {
    match input.kind.as_ref()? {
        im_protocol::protocol::input_message::Kind::InputMessageId(inner) => Some(inner.id),
        im_protocol::protocol::input_message::Kind::InputMessageReplyTo(inner) => Some(inner.id),
        im_protocol::protocol::input_message::Kind::InputMessageCallbackQuery(inner) => {
            Some(inner.id)
        }
        im_protocol::protocol::input_message::Kind::InputMessagePinned(_) => None,
    }
}

fn message_metadata_i64(message: &MessageEntity, key: &str) -> Option<i64> {
    message
        .metadata
        .as_ref()
        .and_then(|meta| meta.get(key))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|raw| raw as i64))
                .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
        })
}

fn message_metadata_i64_any(message: &MessageEntity, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .find_map(|key| message_metadata_i64(message, key))
}

fn message_sender_id(message: &MessageEntity) -> Option<i64> {
    message_metadata_i64(message, "protocol_sender_id").filter(|value| *value > 0)
}

fn message_is_reply_to(message: &MessageEntity, parent_msg_id: i32) -> bool {
    if parent_msg_id <= 0 {
        return false;
    }
    let parent = i64::from(parent_msg_id);
    if message_metadata_i64(message, "reply_to_msg_id")
        .filter(|value| *value == parent)
        .is_some()
    {
        return true;
    }
    if message_metadata_i64(message, "reply_to_message_id")
        .filter(|value| *value == parent)
        .is_some()
    {
        return true;
    }
    message
        .metadata
        .as_ref()
        .and_then(|meta| meta.get("reply_to"))
        .and_then(|value| value.get("msg_id"))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|raw| raw as i64))
                .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
        })
        .is_some_and(|value| value == parent)
}

fn message_mentions_user(message: &MessageEntity, user_id: i64) -> bool {
    if user_id <= 0 {
        return false;
    }
    if message_content_read_by_user(message, user_id) {
        return false;
    }
    let Some(metadata) = message.metadata.as_ref() else {
        return message.content.contains('@');
    };
    if metadata
        .get("mention_all")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    let mentions = metadata
        .get("mentions")
        .or_else(|| metadata.get("mention_user_ids"));
    if let Some(values) = mentions.and_then(|value| value.as_array()) {
        if values.iter().any(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|raw| raw as i64))
                .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
                .is_some_and(|id| id == user_id)
        }) {
            return true;
        }
    }
    message.content.contains('@')
}

fn message_content_read_key(user_id: i64) -> String {
    format!("content_read_by_user_{user_id}")
}

fn message_content_read_by_user(message: &MessageEntity, user_id: i64) -> bool {
    if user_id <= 0 {
        return false;
    }
    message
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(message_content_read_key(user_id)))
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

fn message_unread_reactions_count_for_user(message: &MessageEntity, user_id: i64) -> i64 {
    if message_content_read_by_user(message, user_id) {
        return 0;
    }
    message_unread_reactions_count(message)
}

fn message_unread_reactions_count(message: &MessageEntity) -> i64 {
    let Some(metadata) = message.metadata.as_ref() else {
        return 0;
    };

    if let Some(value) = metadata.get("unread_reactions_count").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_u64().map(|raw| raw as i64))
    }) {
        return value.max(0);
    }

    let decoded_reactions = metadata
        .get("message_reactions_b64")
        .or_else(|| metadata.get("reactions_b64"))
        .and_then(|value| value.as_str())
        .and_then(|encoded| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded.as_bytes())
                .ok()
        })
        .and_then(|bytes| MessageReactions::decode(bytes.as_slice()).ok());
    if let Some(MessageReactions {
        kind: Some(message_reactions::Kind::MessageReactions(inner)),
    }) = decoded_reactions
    {
        return inner
            .recent_reactions
            .iter()
            .filter(|reaction| {
                matches!(
                    reaction.kind.as_ref(),
                    Some(message_peer_reaction::Kind::MessagePeerReaction(inner))
                        if inner.unread.unwrap_or(false)
                )
            })
            .count() as i64;
    }

    metadata
        .get("recent_reactions")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("unread")
                        .and_then(|value| value.as_bool())
                        .unwrap_or(false)
                })
                .count() as i64
        })
        .unwrap_or(0)
}

fn message_is_recent_location(message: &MessageEntity) -> bool {
    if message.message_type.eq_ignore_ascii_case("location")
        || message.message_type.eq_ignore_ascii_case("geo")
    {
        return true;
    }
    let Some(metadata) = message.metadata.as_ref() else {
        return message.content.to_ascii_lowercase().contains("[location]");
    };
    if metadata.get("location").is_some() {
        return true;
    }
    if metadata.get("latitude").is_some() && metadata.get("longitude").is_some() {
        return true;
    }
    if metadata
        .get("media_type")
        .and_then(|value| value.as_str())
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("location") || value.eq_ignore_ascii_case("geo_point")
        })
    {
        return true;
    }
    message.content.to_ascii_lowercase().contains("[location]")
}

fn apply_message_window(
    mut messages: Vec<MessageEntity>,
    max_id: i32,
    min_id: i32,
    offset_id: i32,
    add_offset: i32,
) -> Vec<MessageEntity> {
    if max_id > 0 {
        messages.retain(|item| protocol_message_id_from_entity(item) < max_id);
    }
    if min_id > 0 {
        messages.retain(|item| protocol_message_id_from_entity(item) > min_id);
    }
    if offset_id > 0 {
        messages.retain(|item| protocol_message_id_from_entity(item) < offset_id);
    }
    if add_offset > 0 {
        return messages
            .into_iter()
            .skip(add_offset as usize)
            .collect::<Vec<_>>();
    }
    messages
}

fn load_target_messages(
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    target_type: &str,
    target_id: &str,
    fetch_limit: usize,
) -> ProtocolResult<Vec<MessageEntity>> {
    let mut messages = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        target_type,
        target_id,
        fetch_limit.clamp(1, 1200) as u32,
    ))?;
    messages.sort_by(|left, right| {
        protocol_message_id_from_entity(right)
            .cmp(&protocol_message_id_from_entity(left))
            .then(right.created_at.cmp(&left.created_at))
    });
    Ok(messages)
}

fn message_target_user_id(message: &MessageEntity) -> Option<i64> {
    if !message.target_type.eq_ignore_ascii_case("user") {
        return None;
    }
    message
        .target_id
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
}

fn load_private_dialog_messages(
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    caller_id: i64,
    peer_user_id: i64,
    fetch_limit: usize,
) -> ProtocolResult<Vec<MessageEntity>> {
    if caller_id <= 0 || peer_user_id <= 0 {
        return Ok(Vec::new());
    }

    let normalized_limit = fetch_limit.clamp(1, 1200);
    let outbound = block_on_repo(
        message_repo.find_by_user(caller_id, Pagination::new(1, normalized_limit as u32)),
    )?;
    let outbound_by_target = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        "user",
        peer_user_id.to_string().as_str(),
        normalized_limit as u32,
    ))?;
    let inbound = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        "user",
        caller_id.to_string().as_str(),
        normalized_limit as u32,
    ))?;

    let mut merged = Vec::new();
    let mut seen_ids = HashSet::new();
    for message in outbound
        .items
        .into_iter()
        .chain(outbound_by_target.into_iter())
        .chain(inbound.into_iter())
    {
        let sender_id = message_sender_id(&message).unwrap_or_default();
        let target_user_id = message_target_user_id(&message).unwrap_or_default();
        let outbound_match = sender_id == caller_id && target_user_id == peer_user_id;
        let inbound_match = sender_id == peer_user_id && target_user_id == caller_id;
        if !(outbound_match || inbound_match) {
            continue;
        }
        if seen_ids.insert(message.id) {
            merged.push(message);
        }
    }

    merged.sort_by(|left, right| {
        protocol_message_id_from_entity(right)
            .cmp(&protocol_message_id_from_entity(left))
            .then(right.created_at.cmp(&left.created_at))
    });
    if merged.len() > normalized_limit {
        merged.truncate(normalized_limit);
    }

    Ok(merged)
}

fn resolve_messages_peer_scope(
    caller_id: i64,
    peer: &Peer,
    chat_repo: &Arc<dyn ChatRepository>,
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    channel_repo: &Arc<dyn ChannelRepository>,
    channel_participant_repo: &Arc<dyn ChannelParticipantRepository>,
) -> ProtocolResult<(Vec<Chat>, &'static str, String, Option<Peer>)> {
    let mut chats = Vec::new();
    let (target_type, target_id, peer_for_messages) = match peer.kind.as_ref() {
        Some(peer::Kind::PeerChat(chat_peer)) => {
            if chat_peer.chat_id <= 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid chat id".to_string(),
                });
            }
            let is_member =
                block_on_repo(chat_participant_repo.is_member(chat_peer.chat_id, caller_id))?;
            if !is_member {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "chat access denied".to_string(),
                });
            }
            if let Some(chat) = block_on_repo(chat_repo.find_by_id(chat_peer.chat_id))? {
                if chat.deleted_at.is_none() {
                    chats.push(to_chat_result(&chat));
                }
            }
            (
                "chat",
                chat_peer.chat_id.to_string(),
                Some(Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id: chat_peer.chat_id,
                        app_id: chat_peer.app_id,
                    })),
                }),
            )
        }
        Some(peer::Kind::PeerUser(user_peer)) => {
            if user_peer.user_id <= 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid user id".to_string(),
                });
            }
            (
                "user",
                user_peer.user_id.to_string(),
                Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: user_peer.user_id,
                        app_id: user_peer.app_id,
                    })),
                }),
            )
        }
        Some(peer::Kind::PeerChannel(channel_peer)) => {
            if channel_peer.channel_id <= 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid channel id".to_string(),
                });
            }
            let channel_id = channel_peer.channel_id;
            let channel = block_on_repo(channel_repo.find_by_id(channel_id))?
                .filter(|item| item.deleted_at.is_none())
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 404,
                    message: "channel not found".to_string(),
                })?;
            let is_visible = channel.creator_id == caller_id
                || block_on_repo(channel_participant_repo.is_member(channel_id, caller_id))?;
            if !is_visible {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "channel access denied".to_string(),
                });
            }
            chats.push(to_channel_chat_result(&channel));
            (
                "channel",
                channel_id.to_string(),
                Some(Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id,
                        app_id: channel_peer.app_id,
                    })),
                }),
            )
        }
        _ => {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "invalid peer".to_string(),
            });
        }
    };
    Ok((chats, target_type, target_id, peer_for_messages))
}

/// Resolves a message peer strictly within the authenticated application scope.
fn resolve_messages_peer_scope_for_app(
    app_id: i64,
    caller_id: i64,
    peer: &Peer,
    chat_repo: &Arc<dyn ChatRepository>,
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    channel_repo: &Arc<dyn ChannelRepository>,
    channel_participant_repo: &Arc<dyn ChannelParticipantRepository>,
) -> ProtocolResult<(Vec<Chat>, &'static str, String, Option<Peer>)> {
    let mut chats = Vec::new();
    let (target_type, target_id, peer_for_messages) = match peer.kind.as_ref() {
        Some(peer::Kind::PeerChat(chat_peer)) => {
            if chat_peer.chat_id <= 0 || chat_peer.app_id != Some(app_id) {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "PEER_APP_SCOPE_MISMATCH".to_string(),
                });
            }
            let is_member = block_on_repo(chat_participant_repo.is_member_for_app(
                app_id,
                chat_peer.chat_id,
                caller_id,
            ))?;
            if !is_member {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "chat access denied".to_string(),
                });
            }
            let chat = block_on_repo(chat_repo.find_by_id_for_app(app_id, chat_peer.chat_id))?
                .filter(|item| item.deleted_at.is_none())
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 404,
                    message: "chat not found".to_string(),
                })?;
            chats.push(to_chat_result(&chat));
            (
                "chat",
                chat_peer.chat_id.to_string(),
                Some(Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id: chat_peer.chat_id,
                        app_id: Some(app_id),
                    })),
                }),
            )
        }
        Some(peer::Kind::PeerUser(user_peer)) => {
            if user_peer.user_id <= 0 || user_peer.app_id != Some(app_id) {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "PEER_APP_SCOPE_MISMATCH".to_string(),
                });
            }
            (
                "user",
                user_peer.user_id.to_string(),
                Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: user_peer.user_id,
                        app_id: Some(app_id),
                    })),
                }),
            )
        }
        Some(peer::Kind::PeerChannel(channel_peer)) => {
            if channel_peer.channel_id <= 0 || channel_peer.app_id != Some(app_id) {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "PEER_APP_SCOPE_MISMATCH".to_string(),
                });
            }
            let channel =
                block_on_repo(channel_repo.find_by_id_for_app(app_id, channel_peer.channel_id))?
                    .filter(|item| item.deleted_at.is_none())
                    .ok_or_else(|| ProtocolError::RpcError {
                        code: 404,
                        message: "channel not found".to_string(),
                    })?;
            let is_visible = channel.creator_id == caller_id
                || block_on_repo(channel_participant_repo.is_member_for_app(
                    app_id,
                    channel_peer.channel_id,
                    caller_id,
                ))?;
            if !is_visible {
                return Err(ProtocolError::RpcError {
                    code: 403,
                    message: "channel access denied".to_string(),
                });
            }
            chats.push(to_channel_chat_result(&channel));
            (
                "channel",
                channel_peer.channel_id.to_string(),
                Some(Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id: channel_peer.channel_id,
                        app_id: Some(app_id),
                    })),
                }),
            )
        }
        _ => {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "invalid peer".to_string(),
            });
        }
    };
    Ok((chats, target_type, target_id, peer_for_messages))
}

fn saved_dialog_messages(
    items: &[SavedDialogItem],
    message_repo: &Arc<dyn MessageRepository>,
    default_app_id: Option<i64>,
) -> ProtocolResult<(HashMap<SavedDialogPinKey, i32>, Vec<UkMessage>)> {
    let app_id = required_app_id(default_app_id);
    let mut top_message_by_dialog = HashMap::new();
    let mut messages = Vec::new();
    let mut seen_keys = HashSet::new();
    for item in items {
        let (tag, key, target_type, target_id, peer, fallback_top_message) = match item {
            SavedDialogItem::Chat(chat) => (
                1_i8,
                SavedDialogPinKey::Chat(chat.id),
                "chat",
                chat.id.to_string(),
                Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id: chat.id,
                        app_id: default_app_id,
                    })),
                },
                clamp_i64_to_i32(chat.pts.max(0)),
            ),
            SavedDialogItem::Channel(channel) => (
                2_i8,
                SavedDialogPinKey::Channel(channel.id),
                "channel",
                channel.id.to_string(),
                Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id: channel.id,
                        app_id: default_app_id,
                    })),
                },
                clamp_i64_to_i32(channel.pts.max(0)),
            ),
        };

        let latest_message = block_on_repo(message_repo.find_latest_by_target_for_app(
            app_id,
            target_type,
            target_id.as_str(),
            1,
        ))?
        .into_iter()
        .next();

        if let Some(entity) = latest_message {
            let message_id = protocol_message_id_from_entity(&entity);
            if message_id > 0 {
                top_message_by_dialog.insert(key, message_id);
                if seen_keys.insert((tag, message_id, item.id())) {
                    messages.push(UkMessage {
                        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                            id: message_id,
                            from_id: protocol_sender_peer_from_entity(&entity, default_app_id),
                            peer_id: Some(peer.clone()),
                            date: clamp_i64_to_i32(entity.created_at.timestamp()),
                            payload: entity.content,
                        })),
                    });
                }
                continue;
            }
        }

        if fallback_top_message <= 0 || !seen_keys.insert((tag, fallback_top_message, item.id())) {
            continue;
        }

        top_message_by_dialog.insert(key, fallback_top_message);
        messages.push(UkMessage {
            kind: Some(uk_message::Kind::MessageEmpty(MessageEmptyCtor {
                id: fallback_top_message,
                peer_id: Some(peer),
            })),
        });
    }
    Ok((top_message_by_dialog, messages))
}

fn saved_dialog_creator_users(
    items: &[SavedDialogItem],
    connection_manager: &ConnectionManager,
) -> Vec<User> {
    let mut users = Vec::new();
    let mut seen_user_ids = HashSet::new();
    for item in items {
        let creator_id = match item {
            SavedDialogItem::Chat(chat) => chat.creator_id,
            SavedDialogItem::Channel(channel) => channel.creator_id,
        };
        if creator_id <= 0 || !seen_user_ids.insert(creator_id) {
            continue;
        }
        users.push(build_user_result(
            creator_id,
            None,
            None,
            is_protocol_user_online(connection_manager, creator_id),
        ));
    }
    users
}

fn saved_dialogs_content_hash(items: &[SavedDialogItem]) -> i64 {
    let mut hasher = DefaultHasher::new();
    for item in items {
        match item {
            SavedDialogItem::Chat(chat) => {
                chat.id.hash(&mut hasher);
                chat.updated_at.timestamp().hash(&mut hasher);
                chat.pts.hash(&mut hasher);
                chat.participant_count.hash(&mut hasher);
            }
            SavedDialogItem::Channel(channel) => {
                channel.id.hash(&mut hasher);
                channel.updated_at.timestamp().hash(&mut hasher);
                channel.pts.hash(&mut hasher);
                channel.participant_count.hash(&mut hasher);
                channel.forum_enabled.hash(&mut hasher);
                channel.slowmode_seconds.hash(&mut hasher);
            }
        }
    }
    (hasher.finish() & 0x7fff_ffff_ffff_ffff) as i64
}

fn tl_chat_participant(
    participant: &ChatParticipantEntity,
    chat_creator_id: i64,
) -> ChatParticipant {
    let inviter_id = participant.inviter_id.unwrap_or(chat_creator_id);
    let joined_at = clamp_i64_to_i32(participant.joined_at.timestamp());
    let kind = match participant.role {
        ParticipantRole::Creator => {
            chat_participant::Kind::ChatParticipantCreator(ChatParticipantCreatorCtor {
                user_id: participant.user_id,
            })
        }
        ParticipantRole::Admin => {
            chat_participant::Kind::ChatParticipantAdmin(ChatParticipantAdminCtor {
                user_id: participant.user_id,
                inviter_id,
                date: joined_at,
            })
        }
        ParticipantRole::Member => chat_participant::Kind::ChatParticipant(ChatParticipantCtor {
            user_id: participant.user_id,
            inviter_id,
            date: joined_at,
        }),
    };
    ChatParticipant { kind: Some(kind) }
}

fn full_chat_for_chat(chat: &ChatEntity, participants: &[ChatParticipantEntity]) -> ChatFull {
    let tl_participants = participants
        .iter()
        .map(|participant| tl_chat_participant(participant, chat.creator_id))
        .collect();
    ChatFull {
        kind: Some(chat_full::Kind::ChatFull(ChatFullCtor {
            can_set_username: None,
            has_scheduled: None,
            translations_disabled: None,
            id: chat.id,
            about: chat.about.clone().unwrap_or_default(),
            participants: Some(ChatParticipants {
                kind: Some(chat_participants::Kind::ChatParticipants(
                    ChatParticipantsCtor {
                        chat_id: chat.id,
                        participants: tl_participants,
                        version: clamp_i64_to_i32(chat.pts),
                    },
                )),
            }),
            chat_photo: Some(Photo {
                kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id: 0 })),
            }),
            notify_settings: Some(default_peer_notify_settings()),
            exported_invite: None,
            bot_info: vec![],
            pinned_msg_id: None,
            folder_id: None,
            call: None,
            ttl_period: None,
            groupcall_default_join_as: None,
            theme_emoticon: None,
            requests_pending: None,
            recent_requesters: vec![],
            available_reactions: None,
            reactions_limit: None,
        })),
    }
}

fn dialogs_response(
    dialogs: Vec<Dialog>,
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    users: Vec<User>,
    total_count: usize,
) -> Vec<u8> {
    let kind = if total_count > dialogs.len() {
        messages_dialogs::Kind::MessagesDialogsSlice(MessagesDialogsSliceCtor {
            count: clamp_i64_to_i32(total_count as i64),
            dialogs,
            messages,
            chats,
            users,
        })
    } else {
        messages_dialogs::Kind::MessagesDialogs(MessagesDialogsCtor {
            dialogs,
            messages,
            chats,
            users,
        })
    };
    MessagesGetDialogsResponse {
        result: Some(MessagesDialogs { kind: Some(kind) }),
    }
    .encode_to_vec()
}

fn history_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetHistoryResponse {
        result: Some(MessagesMessages {
            kind: Some(messages_messages::Kind::MessagesMessages(
                MessagesMessagesCtor {
                    messages,
                    topics: vec![],
                    chats,
                    users: vec![],
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn replies_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetRepliesResponse {
        result: Some(MessagesMessages {
            kind: Some(messages_messages::Kind::MessagesMessages(
                MessagesMessagesCtor {
                    messages,
                    topics: vec![],
                    chats,
                    users: vec![],
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn unread_mentions_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetUnreadMentionsResponse {
        result: Some(MessagesMessages {
            kind: Some(messages_messages::Kind::MessagesMessages(
                MessagesMessagesCtor {
                    messages,
                    topics: vec![],
                    chats,
                    users: vec![],
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn recent_locations_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetRecentLocationsResponse {
        result: Some(MessagesMessages {
            kind: Some(messages_messages::Kind::MessagesMessages(
                MessagesMessagesCtor {
                    messages,
                    topics: vec![],
                    chats,
                    users: vec![],
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn media_catalog_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} media catalog is not implemented"),
    }
}

fn user_state_mutation_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} user state mutation is not implemented"),
    }
}

fn user_state_query_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} user state query is not implemented"),
    }
}

fn get_peer_dialogs_response(
    dialogs: Vec<Dialog>,
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    users: Vec<User>,
) -> Vec<u8> {
    MessagesGetPeerDialogsResponse {
        result: Some(MessagesPeerDialogs {
            kind: Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(
                MessagesPeerDialogsCtor {
                    dialogs,
                    messages,
                    chats,
                    users,
                    state: Some(UpdatesState {
                        kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                            pts: 0,
                            qts: 0,
                            date: chrono::Utc::now().timestamp() as i32,
                            seq: 0,
                            unread_count: 0,
                        })),
                    }),
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn get_dialog_unread_marks_response(result: Vec<DialogPeer>) -> Vec<u8> {
    MessagesGetDialogUnreadMarksResponse { result }.encode_to_vec()
}

fn mark_dialog_unread_response(result: bool) -> Vec<u8> {
    MessagesMarkDialogUnreadResponse { result }.encode_to_vec()
}

fn get_saved_dialogs_not_modified_response(count: usize) -> MessagesSavedDialogs {
    MessagesSavedDialogs {
        kind: Some(
            messages_saved_dialogs::Kind::MessagesSavedDialogsNotModified(
                MessagesSavedDialogsNotModifiedCtor {
                    count: clamp_i64_to_i32(count as i64),
                },
            ),
        ),
    }
}

fn get_saved_dialogs_response(
    items: &[SavedDialogItem],
    total_count: usize,
    users: Vec<User>,
    top_message_by_dialog: &HashMap<SavedDialogPinKey, i32>,
    messages: Vec<UkMessage>,
    default_app_id: Option<i64>,
) -> MessagesSavedDialogs {
    let dialogs = items
        .iter()
        .map(|item| match item {
            SavedDialogItem::Chat(chat) => saved_dialog_for_chat(
                chat,
                top_message_by_dialog
                    .get(&SavedDialogPinKey::Chat(chat.id))
                    .copied()
                    .unwrap_or_else(|| saved_dialog_default_top_message(item)),
                default_app_id,
            ),
            SavedDialogItem::Channel(channel) => saved_dialog_for_channel(
                channel,
                top_message_by_dialog
                    .get(&SavedDialogPinKey::Channel(channel.id))
                    .copied()
                    .unwrap_or_else(|| saved_dialog_default_top_message(item)),
                default_app_id,
            ),
        })
        .collect::<Vec<_>>();
    let chats = items
        .iter()
        .map(|item| match item {
            SavedDialogItem::Chat(chat) => to_chat_result(chat),
            SavedDialogItem::Channel(channel) => to_channel_chat_result(channel),
        })
        .collect::<Vec<_>>();
    if total_count > items.len() {
        return MessagesSavedDialogs {
            kind: Some(messages_saved_dialogs::Kind::MessagesSavedDialogsSlice(
                MessagesSavedDialogsSliceCtor {
                    count: clamp_i64_to_i32(total_count as i64),
                    dialogs,
                    messages,
                    chats,
                    users,
                },
            )),
        };
    }
    MessagesSavedDialogs {
        kind: Some(messages_saved_dialogs::Kind::MessagesSavedDialogs(
            MessagesSavedDialogsCtor {
                dialogs,
                messages,
                chats,
                users,
            },
        )),
    }
}

fn list_visible_saved_channels(
    channel_repo: &Arc<dyn ChannelRepository>,
    channel_participant_repo: &Arc<dyn ChannelParticipantRepository>,
    caller_id: i64,
) -> ProtocolResult<Vec<ChannelEntity>> {
    let mut channels = Vec::new();
    let mut seen_channel_ids = HashSet::new();
    let page_size: u32 = 200;

    let mut page: u32 = 1;
    loop {
        let paged = block_on_repo(channel_repo.search(
            "",
            ChannelFilter {
                creator_id: Some(caller_id),
                ..ChannelFilter::default()
            },
            Pagination::new(page, page_size),
        ))?;
        let total = paged.total.max(0) as u64;
        let fetched = (page as u64).saturating_mul(page_size as u64);

        for channel in paged.items {
            if channel.deleted_at.is_some() || !seen_channel_ids.insert(channel.id) {
                continue;
            }
            channels.push(channel);
        }

        if fetched >= total || page >= 10_000 {
            break;
        }
        page = page.saturating_add(1);
    }

    let mut member_channel_ids = Vec::new();
    let mut page: u32 = 1;
    loop {
        let paged = block_on_repo(
            channel_participant_repo.list_by_user(caller_id, Pagination::new(page, page_size)),
        )?;
        let total = paged.total.max(0) as u64;
        let fetched = (page as u64).saturating_mul(page_size as u64);

        for participant in paged.items {
            member_channel_ids.push(participant.channel_id);
        }

        if fetched >= total || page >= 10_000 {
            break;
        }
        page = page.saturating_add(1);
    }

    let unresolved_member_ids = member_channel_ids
        .into_iter()
        .filter(|channel_id| !seen_channel_ids.contains(channel_id))
        .collect::<Vec<_>>();
    let member_channels = block_on_repo(channel_repo.list_by_ids(&unresolved_member_ids))?;
    for channel in member_channels {
        if !seen_channel_ids.insert(channel.id) || channel.deleted_at.is_some() {
            continue;
        }
        channels.push(channel);
    }

    Ok(channels)
}

/// Lists the channels a caller can read within one verified application.
///
/// This is intentionally separate from `list_visible_saved_channels`: legacy
/// saved-dialog callers still need their own migration rather than inheriting
/// a partially audited scope change.
fn list_visible_channels_for_app(
    channel_repo: &Arc<dyn ChannelRepository>,
    channel_participant_repo: &Arc<dyn ChannelParticipantRepository>,
    app_id: i64,
    caller_id: i64,
) -> ProtocolResult<Vec<ChannelEntity>> {
    let mut channels = Vec::new();
    let mut seen_channel_ids = HashSet::new();
    let page_size: u32 = 200;

    let mut page: u32 = 1;
    loop {
        let paged = block_on_repo(channel_repo.list_by_creator_for_app(
            app_id,
            caller_id,
            Pagination::new(page, page_size),
        ))?;
        let total = paged.total.max(0) as u64;
        let fetched = (page as u64).saturating_mul(page_size as u64);

        for channel in paged.items {
            if channel.deleted_at.is_some() || !seen_channel_ids.insert(channel.id) {
                continue;
            }
            channels.push(channel);
        }

        if fetched >= total || page >= 10_000 {
            break;
        }
        page = page.saturating_add(1);
    }

    let mut member_channel_ids = Vec::new();
    let mut page: u32 = 1;
    loop {
        let paged = block_on_repo(channel_participant_repo.list_by_user_for_app(
            app_id,
            caller_id,
            Pagination::new(page, page_size),
        ))?;
        let total = paged.total.max(0) as u64;
        let fetched = (page as u64).saturating_mul(page_size as u64);

        for participant in paged.items {
            member_channel_ids.push(participant.channel_id);
        }

        if fetched >= total || page >= 10_000 {
            break;
        }
        page = page.saturating_add(1);
    }

    let unresolved_member_ids = member_channel_ids
        .into_iter()
        .filter(|channel_id| !seen_channel_ids.contains(channel_id))
        .collect::<Vec<_>>();
    let member_channels =
        block_on_repo(channel_repo.list_by_ids_for_app(app_id, &unresolved_member_ids))?;
    for channel in member_channels {
        if !seen_channel_ids.insert(channel.id) || channel.deleted_at.is_some() {
            continue;
        }
        channels.push(channel);
    }

    Ok(channels)
}

fn upload_encrypted_file_response(
    id: i64,
    access_hash: i64,
    size: i64,
    key_fingerprint: i32,
) -> Vec<u8> {
    MessagesUploadEncryptedFileResponse {
        result: Some(EncryptedFile {
            kind: Some(encrypted_file::Kind::EncryptedFile(EncryptedFileCtor {
                id,
                access_hash,
                size,
                dc_id: 0,
                key_fingerprint,
            })),
        }),
    }
    .encode_to_vec()
}

fn discussion_message_response(
    messages: Vec<UkMessage>,
    chats: Vec<Chat>,
    max_id: Option<i32>,
    read_inbox_max_id: Option<i32>,
    read_outbox_max_id: Option<i32>,
    unread_count: i32,
) -> Vec<u8> {
    MessagesGetDiscussionMessageResponse {
        result: Some(MessagesDiscussionMessage {
            kind: Some(
                messages_discussion_message::Kind::MessagesDiscussionMessage(
                    MessagesDiscussionMessageCtor {
                        messages,
                        max_id,
                        read_inbox_max_id,
                        read_outbox_max_id,
                        unread_count,
                        chats,
                        users: vec![],
                    },
                ),
            ),
        }),
    }
    .encode_to_vec()
}

fn get_messages_response(messages: Vec<UkMessage>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetMessagesResponse {
        result: Some(MessagesMessages {
            kind: Some(messages_messages::Kind::MessagesMessages(
                MessagesMessagesCtor {
                    messages,
                    topics: vec![],
                    chats,
                    users: vec![],
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn get_messages_views_response(views: Vec<MessageViews>, chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetMessagesViewsResponse {
        result: Some(MessagesMessageViews {
            kind: Some(messages_message_views::Kind::MessagesMessageViews(
                MessagesMessageViewsCtor {
                    views,
                    chats,
                    users: vec![],
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn get_chats_response(chats: Vec<Chat>) -> Vec<u8> {
    MessagesGetChatsResponse {
        result: Some(MessagesChats {
            kind: Some(messages_chats::Kind::MessagesChats(MessagesChatsCtor {
                chats,
            })),
        }),
    }
    .encode_to_vec()
}

fn get_full_chat_response(full_chat: ChatFull, chats: Vec<Chat>, users: Vec<User>) -> Vec<u8> {
    MessagesGetFullChatResponse {
        result: Some(MessagesChatFull {
            kind: Some(messages_chat_full::Kind::MessagesChatFull(
                MessagesChatFullCtor {
                    full_chat: Some(full_chat),
                    chats,
                    users,
                },
            )),
        }),
    }
    .encode_to_vec()
}

fn read_history_response(pts: i32, pts_count: i32) -> Vec<u8> {
    let resp = MessagesReadHistoryResponse {
        result: Some(MessagesAffectedMessages {
            kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                MessagesAffectedMessagesCtor { pts, pts_count },
            )),
        }),
    };
    resp.encode_to_vec()
}

fn read_message_contents_response(pts: i32, pts_count: i32) -> Vec<u8> {
    let resp = MessagesReadMessageContentsResponse {
        result: Some(MessagesAffectedMessages {
            kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                MessagesAffectedMessagesCtor { pts, pts_count },
            )),
        }),
    };
    resp.encode_to_vec()
}

fn received_messages_response(max_id: i32) -> Vec<u8> {
    let resp = MessagesReceivedMessagesResponse {
        result: vec![ReceivedNotifyMessage {
            kind: Some(received_notify_message::Kind::ReceivedNotifyMessage(
                ReceivedNotifyMessageCtor {
                    id: max_id,
                    flags: 0,
                },
            )),
        }],
    };
    resp.encode_to_vec()
}

fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn block_on_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;

        runtime.block_on(future).map_err(map_repository_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "repo runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn block_on_billing<F>(future: F) -> Result<(), QuotaError>
where
    F: Future<Output = BillingResult<()>> + Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| {
                QuotaError::new(
                    crate::services::billing_checker::QuotaErrorCode::Internal,
                    format!("runtime build failed: {e}"),
                )
            })?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(QuotaError::new(
                crate::services::billing_checker::QuotaErrorCode::Internal,
                "billing runtime bridge thread panicked",
            )),
        }
    } else {
        run()
    }
}

fn validate_account_username(username: &str) -> ProtocolResult<String> {
    let normalized = username.trim();
    let len = normalized.chars().count();
    if !(5..=32).contains(&len) {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "USERNAME_INVALID".to_string(),
        });
    }

    let mut chars = normalized.chars();
    let Some(first) = chars.next() else {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "USERNAME_INVALID".to_string(),
        });
    };
    if !first.is_ascii_alphabetic() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "USERNAME_INVALID".to_string(),
        });
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "USERNAME_INVALID".to_string(),
        });
    }

    Ok(normalized.to_string())
}

fn split_real_name(real_name: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(name) = real_name.map(str::trim).filter(|value| !value.is_empty()) else {
        return (None, None);
    };
    let mut segments = name.split_whitespace();
    let first = segments.next().map(str::to_string);
    let last_joined = segments.collect::<Vec<_>>().join(" ");
    let last = if last_joined.is_empty() {
        None
    } else {
        Some(last_joined)
    };
    (first, last)
}

#[derive(Debug, Clone)]
struct FeedBindingPayload {
    feed_id: String,
    source_channel_id: Option<i64>,
    source_message_id: Option<i64>,
}

fn extract_feed_binding_payload(
    media: Option<&im_protocol::protocol::InputMedia>,
) -> ProtocolResult<Option<FeedBindingPayload>> {
    let Some(media) = media else {
        return Ok(None);
    };

    let Some(kind) = media.kind.as_ref() else {
        return Ok(None);
    };

    let input_media::Kind::InputMediaFeed(feed_media) = kind else {
        return Ok(None);
    };

    let feed_id = feed_media.feed_id.trim().to_string();
    if feed_id.is_empty() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "feed_id must not be empty".to_string(),
        });
    }

    let (source_channel_id, source_message_id) = feed_media
        .source_ref
        .as_ref()
        .map(|source_ref| (source_ref.source_channel_id, source_ref.source_message_id))
        .unwrap_or((None, None));
    if source_channel_id.is_some() ^ source_message_id.is_some() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "source_channel_id/source_message_id must both be set or both be empty"
                .to_string(),
        });
    }
    if source_channel_id.is_some_and(|value| value <= 0) {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "source_channel_id must be positive".to_string(),
        });
    }
    if source_message_id.is_some_and(|value| value <= 0) {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "source_message_id must be positive".to_string(),
        });
    }

    Ok(Some(FeedBindingPayload {
        feed_id,
        source_channel_id,
        source_message_id,
    }))
}

fn stable_i64_hash(input: &str) -> i64 {
    let mut hasher = DefaultHasher::new();
    input.hash(&mut hasher);
    (hasher.finish() & 0x7fff_ffff_ffff_ffff) as i64
}

fn extract_media_metadata(
    media: Option<&im_protocol::protocol::InputMedia>,
) -> Option<serde_json::Value> {
    let media = media?;
    let kind = media.kind.as_ref()?;
    let input_media::Kind::InputMediaFeed(feed) = kind else {
        return None;
    };
    let payload = feed.payload.as_ref()?;
    if payload.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let obj = parsed.as_object()?;
    let file_id = obj
        .get("file_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)?;
    let encrypt_type = obj
        .get("encrypt_type")
        .and_then(|v| v.as_i64())
        .unwrap_or(0_i64);
    let encryption_key = obj
        .get("encryption_key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    Some(serde_json::json!({
        "file_id": file_id,
        "encrypt_type": encrypt_type,
        "encryption_key": encryption_key,
    }))
}

fn build_protocol_message_metadata(
    caller_id: i64,
    peer_type: &str,
    peer_id: i64,
    protocol_message_id: Option<i64>,
    media_metadata: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut metadata = serde_json::json!({
        "protocol_sender_id": caller_id,
        "protocol_peer_type": peer_type,
        "protocol_peer_id": peer_id,
        "protocol_message_id": protocol_message_id.filter(|value| *value > 0),
    });
    if let Some(media) = media_metadata {
        if let Some(obj) = metadata.as_object_mut() {
            obj.insert("media".to_string(), media);
        }
    }
    metadata
}

fn upsert_dialog_snapshot(
    dialog_repo: &Arc<dyn DialogRepository>,
    app_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
    top_message: i64,
    read_inbox_max: Option<i64>,
    unread_increment: i32,
    pts: i64,
) -> ProtocolResult<()> {
    let existing = dialog_repo.get_dialog_for_owner(app_id, owner_user_id, peer_type, peer_id)?;
    let existing = if existing.is_some() || owner_user_id.is_none() {
        existing
    } else {
        dialog_repo.get_dialog_for_owner(app_id, None, peer_type, peer_id)?
    };
    let dialog = apply_message_dialog_event(
        existing.as_ref(),
        MessageDialogEvent {
            app_id,
            owner_user_id,
            peer_type,
            peer_id,
            top_message,
            read_inbox_max,
            unread_increment,
            pts,
            now: chrono::Utc::now().timestamp(),
        },
    );

    upsert_dialog_snapshot_data(dialog_repo, peer_type, &dialog)
}

fn upsert_dialog_snapshot_with_auto_archive(
    dialog_repo: &Arc<dyn DialogRepository>,
    contact_repo: Option<&Arc<dyn ContactRepository>>,
    app_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
    top_message: i64,
    read_inbox_max: Option<i64>,
    unread_increment: i32,
    pts: i64,
) -> ProtocolResult<()> {
    let existing = dialog_repo.get_dialog_for_owner(app_id, owner_user_id, peer_type, peer_id)?;
    let existing = if existing.is_some() || owner_user_id.is_none() {
        existing
    } else {
        dialog_repo.get_dialog_for_owner(app_id, None, peer_type, peer_id)?
    };
    let should_auto_archive = should_auto_archive_new_private_dialog(
        contact_repo,
        existing.as_ref(),
        owner_user_id,
        peer_type,
        peer_id,
    )?;
    let mut dialog = apply_message_dialog_event(
        existing.as_ref(),
        MessageDialogEvent {
            app_id,
            owner_user_id,
            peer_type,
            peer_id,
            top_message,
            read_inbox_max,
            unread_increment,
            pts,
            now: chrono::Utc::now().timestamp(),
        },
    );
    if should_auto_archive {
        dialog.folder_id = 1;
    }

    upsert_dialog_snapshot_data(dialog_repo, peer_type, &dialog)
}

fn should_auto_archive_new_private_dialog(
    contact_repo: Option<&Arc<dyn ContactRepository>>,
    existing: Option<&DialogData>,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
) -> ProtocolResult<bool> {
    let Some(contact_repo) = contact_repo else {
        return Ok(false);
    };
    let Some(owner_user_id) = owner_user_id else {
        return Ok(false);
    };
    if existing.is_some() || peer_type != "user" || peer_id <= 0 || owner_user_id == peer_id {
        return Ok(false);
    }

    let _ = (contact_repo, owner_user_id);
    // Auto-archive remains disabled until its per-app setting is durable.
    Ok(false)
}

fn upsert_dialog_snapshot_data(
    dialog_repo: &Arc<dyn DialogRepository>,
    peer_type: &str,
    dialog: &DialogData,
) -> ProtocolResult<()> {
    if let Err(error) = dialog_repo.upsert_dialog(&dialog) {
        error!(
            peer_type,
            error = %error,
            "messages RPC failed to upsert dialog snapshot"
        );
        return Err(error);
    }
    info!(peer_type, "im dialog snapshot upserted");
    Ok(())
}

fn update_dialog_read_history_state(
    dialog_repo: &Arc<dyn DialogRepository>,
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    caller_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
    max_id: i64,
    pts: i64,
) -> ProtocolResult<(i32, Option<DialogData>)> {
    let update = read_history_dialog_update(max_id, pts);
    let unread_count = dialog_repo
        .get_dialog_for_owner_or_legacy(app_id, owner_user_id, peer_type, peer_id)?
        .map(|mut dialog| {
            dialog.read_inbox_max = update.read_inbox_max;
            protocol_messages_for_dialog(message_repo, caller_id, &dialog).map(|messages| {
                recalculate_dialog_unread_count(
                    messages.as_slice(),
                    app_id,
                    caller_id,
                    update.read_inbox_max,
                )
            })
        })
        .transpose()?
        .unwrap_or(update.unread_count);
    dialog_repo.update_dialog_fields_for_owner(
        app_id,
        owner_user_id,
        peer_type,
        peer_id,
        Some(unread_count),
        Some(update.read_inbox_max),
        Some(update.pts),
        None,
    )?;
    let final_dialog =
        dialog_repo.get_dialog_for_owner_or_legacy(app_id, owner_user_id, peer_type, peer_id)?;
    info!(
        app_id,
        owner_user_id = owner_user_id.unwrap_or(0),
        peer_type,
        peer_id,
        max_id,
        unread_count,
        read_inbox_max = update.read_inbox_max,
        pts = update.pts,
        "im dialog read history state updated"
    );
    Ok((unread_count, final_dialog))
}

fn protocol_messages_for_dialog(
    message_repo: &Arc<dyn MessageRepository>,
    caller_id: i64,
    dialog: &DialogData,
) -> ProtocolResult<Vec<MessageEntity>> {
    let messages = if dialog.peer_type.eq_ignore_ascii_case("user") {
        load_private_dialog_messages(message_repo, dialog.app_id, caller_id, dialog.peer_id, 1200)?
    } else {
        load_target_messages(
            message_repo,
            dialog.app_id,
            dialog.peer_type.as_str(),
            dialog.peer_id.to_string().as_str(),
            1200,
        )?
    };
    Ok(messages)
}

fn user_dialog_belongs_to_caller(
    message_repo: &Arc<dyn MessageRepository>,
    caller_id: i64,
    dialog: &DialogData,
) -> ProtocolResult<bool> {
    if let Some(owner_user_id) = dialog.owner_user_id {
        return Ok(owner_user_id == caller_id);
    }
    let peer_user_id = dialog.peer_id;
    if caller_id <= 0 || peer_user_id <= 0 {
        return Ok(false);
    }
    if caller_id == peer_user_id {
        return Ok(true);
    }
    Ok(
        !load_private_dialog_messages(message_repo, dialog.app_id, caller_id, peer_user_id, 1)?
            .is_empty(),
    )
}

fn deleted_message_affected_dialogs(
    dialog_repo: &Arc<dyn DialogRepository>,
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    caller_id: i64,
    protocol_message_ids: &[i32],
) -> ProtocolResult<Vec<DialogData>> {
    if protocol_message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let deleted_ids = protocol_message_ids
        .iter()
        .copied()
        .map(i64::from)
        .collect::<HashSet<_>>();
    let dialogs = dialog_repo.list_all_dialogs(app_id, 0, i32::MAX)?;
    let mut affected_dialogs = Vec::new();
    for dialog in dialogs {
        if deleted_ids.contains(&dialog.top_message) {
            affected_dialogs.push(dialog);
            continue;
        }
        let messages = protocol_messages_for_dialog(message_repo, caller_id, &dialog)?;
        if messages.iter().any(|message| {
            message.app_id == app_id
                && deleted_ids.contains(&i64::from(protocol_message_id_from_entity(message)))
        }) {
            affected_dialogs.push(dialog);
        }
    }
    Ok(affected_dialogs)
}

fn private_delete_fanout_user_ids(
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    caller_id: i64,
    protocol_message_ids: &[i32],
) -> ProtocolResult<Vec<i64>> {
    if protocol_message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let deleted_ids = protocol_message_ids
        .iter()
        .copied()
        .map(i64::from)
        .collect::<HashSet<_>>();
    let mut recipients = HashSet::new();
    let candidates = block_on_repo(message_repo.find_by_user(caller_id, Pagination::new(1, 1200)))?;
    for message in candidates.items {
        if message.app_id != app_id || !message.target_type.eq_ignore_ascii_case("user") {
            continue;
        }
        if !deleted_ids.contains(&i64::from(protocol_message_id_from_entity(&message))) {
            continue;
        }
        if let Some(sender_id) = message_sender_id(&message)
            .filter(|sender_id| *sender_id > 0 && *sender_id != caller_id)
        {
            recipients.insert(sender_id);
        }
        if let Some(target_user_id) = message_target_user_id(&message)
            .filter(|target_user_id| *target_user_id > 0 && *target_user_id != caller_id)
        {
            recipients.insert(target_user_id);
        }
    }
    let mut recipients = recipients.into_iter().collect::<Vec<_>>();
    recipients.sort_unstable();
    Ok(recipients)
}

fn chat_delete_fanout_user_ids(
    chat_participant_repo: Option<&Arc<dyn ChatParticipantRepository>>,
    affected_dialogs: &[DialogData],
    caller_id: i64,
) -> ProtocolResult<Vec<i64>> {
    let Some(chat_participant_repo) = chat_participant_repo else {
        return Ok(Vec::new());
    };
    let mut recipients = HashSet::new();
    for dialog in affected_dialogs {
        if !dialog.peer_type.eq_ignore_ascii_case("chat") {
            continue;
        }
        for user_id in collect_chat_member_user_ids(chat_participant_repo, dialog.peer_id)? {
            if user_id > 0 && user_id != caller_id {
                recipients.insert(user_id);
            }
        }
    }
    let mut recipients = recipients.into_iter().collect::<Vec<_>>();
    recipients.sort_unstable();
    Ok(recipients)
}

fn delete_messages_permission_error() -> ProtocolError {
    ProtocolError::RpcError {
        code: 403,
        message: "caller is not allowed to delete messages in this dialog".to_string(),
    }
}

fn message_target_chat_id(message: &MessageEntity) -> Option<i64> {
    if !message.target_type.eq_ignore_ascii_case("chat") {
        return None;
    }
    message
        .target_id
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
}

fn caller_can_access_private_message(message: &MessageEntity, caller_id: i64) -> bool {
    if !message.target_type.eq_ignore_ascii_case("user") {
        return false;
    }
    if message_sender_id(message) == Some(caller_id) {
        return true;
    }
    message_target_user_id(message) == Some(caller_id)
}

fn ensure_delete_messages_permissions(
    message_repo: &Arc<dyn MessageRepository>,
    chat_participant_repo: Option<&Arc<dyn ChatParticipantRepository>>,
    app_id: i64,
    caller_id: i64,
    protocol_message_ids: &[i32],
) -> ProtocolResult<()> {
    let messages =
        block_on_repo(message_repo.find_by_protocol_message_ids(app_id, protocol_message_ids))?;

    for message in messages {
        if caller_can_access_private_message(&message, caller_id) {
            continue;
        }
        if let Some(chat_id) = message_target_chat_id(&message) {
            let Some(chat_participant_repo) = chat_participant_repo else {
                return Err(delete_messages_permission_error());
            };
            let is_member = block_on_repo(chat_participant_repo.is_member(chat_id, caller_id))?;
            if is_member {
                continue;
            }
        }
        return Err(delete_messages_permission_error());
    }
    Ok(())
}

fn dialog_states_for_delete_fanout_user<'a>(
    changed_dialogs: &'a [DialogData],
    target_user_id: i64,
) -> impl Iterator<Item = &'a DialogData> {
    changed_dialogs.iter().filter(move |dialog| {
        if dialog.peer_type.eq_ignore_ascii_case("user") {
            dialog.peer_id != target_user_id
                && (dialog.owner_user_id == Some(target_user_id) || dialog.owner_user_id.is_none())
        } else {
            true
        }
    })
}

fn recalculate_dialog_unread_count(
    messages: &[MessageEntity],
    app_id: i64,
    caller_id: i64,
    read_inbox_max: i64,
) -> i32 {
    clamp_i64_to_i32(
        messages
            .iter()
            .filter(|message| message.app_id == app_id)
            .filter(|message| protocol_message_id_from_entity(message) > read_inbox_max as i32)
            .filter(|message| {
                message_sender_id(message).map_or(true, |sender_id| sender_id != caller_id)
            })
            .count() as i64,
    )
}

fn recalculate_deleted_message_dialogs(
    updates_manager: &Arc<UpdatesManager>,
    dialog_repo: &Arc<dyn DialogRepository>,
    message_repo: &Arc<dyn MessageRepository>,
    app_id: i64,
    caller_id: i64,
    affected_dialogs: Vec<DialogData>,
) -> ProtocolResult<Vec<DialogData>> {
    let _recompute_metrics = DialogRecomputeMetricsGuard::new(updates_manager, Instant::now());
    let mut changed_dialogs = Vec::new();
    for mut dialog in affected_dialogs {
        let messages = protocol_messages_for_dialog(message_repo, caller_id, &dialog)?;
        let next_top_message = messages
            .iter()
            .find(|message| message.app_id == app_id)
            .map(|message| i64::from(protocol_message_id_from_entity(message)))
            .unwrap_or(0);
        let unread_recompute_started_at = Instant::now();
        let next_unread_count =
            recalculate_dialog_unread_count(&messages, app_id, caller_id, dialog.read_inbox_max);
        updates_manager.record_im_dialog_unread_recompute_duration_us(elapsed_us_u64(
            unread_recompute_started_at,
        ));
        let dialog_changed =
            dialog.top_message != next_top_message || dialog.unread_count != next_unread_count;
        dialog.top_message = next_top_message;
        dialog.unread_count = next_unread_count;
        if dialog_changed {
            dialog.updated_at = chrono::Utc::now().timestamp();
        }
        dialog_repo.upsert_dialog(&dialog)?;
        info!(
            app_id,
            caller_id,
            owner_user_id = dialog.owner_user_id.unwrap_or(0),
            peer_type = dialog.peer_type.as_str(),
            peer_id = dialog.peer_id,
            top_message = dialog.top_message,
            unread_count = dialog.unread_count,
            read_inbox_max = dialog.read_inbox_max,
            changed = dialog_changed,
            "im dialog state recomputed after message deletion"
        );
        if dialog_changed {
            changed_dialogs.push(dialog);
        }
    }
    Ok(changed_dialogs)
}

struct DialogRecomputeMetricsGuard<'a> {
    updates_manager: &'a Arc<UpdatesManager>,
    started_at: Instant,
}

impl<'a> DialogRecomputeMetricsGuard<'a> {
    fn new(updates_manager: &'a Arc<UpdatesManager>, started_at: Instant) -> Self {
        Self {
            updates_manager,
            started_at,
        }
    }
}

impl Drop for DialogRecomputeMetricsGuard<'_> {
    fn drop(&mut self) {
        self.updates_manager
            .record_im_dialog_recompute_duration_us(elapsed_us_u64(self.started_at));
    }
}

fn elapsed_us_u64(started_at: Instant) -> u64 {
    started_at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

fn record_dialog_state_update_for_user(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    dialog: &DialogData,
) {
    let state = updates_manager.next_user_state_for_app(app_id, user_id);
    let Some(peer) = dialog_data_to_peer(dialog, Some(app_id)) else {
        warn!(
            app_id,
            user_id,
            device_id,
            peer_type = dialog.peer_type.as_str(),
            peer_id = dialog.peer_id,
            "skip invalid dialog state update peer"
        );
        return;
    };
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
            peer: Some(peer),
            top_message: dialog.top_message,
            read_inbox_max: dialog.read_inbox_max,
            read_outbox_max: 0,
            unread_count: dialog.unread_count,
            unread_mentions: 0,
            unread_reactions: 0,
            pts: clamp_i64_to_i32(state.pts),
            folder_id: dialog.folder_id,
            ttl_period: None,
            has_draft: false,
            pinned_order: dialog.pinned_order.unwrap_or_default(),
            is_pinned: dialog.pinned_order.is_some(),
            is_unread_mark: false,
            notify_mute_until: None,
            updated_at: dialog.updated_at,
        })),
    };
    updates_manager.record_user_update_for_app_device(
        app_id, user_id, device_id, state.pts, state.seq, update,
    );
    info!(
        app_id,
        user_id,
        device_id,
        pts = state.pts,
        seq = state.seq,
        peer_type = dialog.peer_type.as_str(),
        peer_id = dialog.peer_id,
        top_message = dialog.top_message,
        unread_count = dialog.unread_count,
        "im final dialog state update recorded"
    );
}

fn record_delete_messages_update_for_user(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    ids: &[i32],
    pts_count: i32,
) -> i32 {
    let state = updates_manager.next_user_state_for_app(app_id, user_id);
    let pts = clamp_i64_to_i32(state.pts);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteMessages(
            UpdateDeleteMessagesCtor {
                messages: ids.to_vec(),
                pts,
                pts_count,
                app_id: Some(app_id),
            },
        )),
    };
    updates_manager.record_user_update_for_app_device(
        app_id, user_id, device_id, state.pts, state.seq, update,
    );
    info!(
        app_id,
        user_id,
        device_id,
        requested_count = ids.len(),
        pts = state.pts,
        seq = state.seq,
        pts_count,
        "im delete messages update recorded"
    );
    pts
}

fn record_delete_channel_messages_update_for_channel(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    device_id: i64,
    channel_id: i64,
    ids: &[i32],
    pts_count: i32,
) -> i32 {
    let state = updates_manager.next_channel_state(channel_id);
    let pts = clamp_i64_to_i32(state.pts);
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
            UpdateDeleteChannelMessagesCtor {
                channel_id,
                messages: ids.to_vec(),
                pts,
                pts_count,
            },
        )),
    };
    updates_manager
        .record_channel_update_for_app_device(app_id, channel_id, device_id, state.pts, 0, update);
    info!(
        app_id,
        device_id,
        peer_type = "channel",
        peer_id = channel_id,
        requested_count = ids.len(),
        pts = state.pts,
        pts_count,
        "im delete channel messages update recorded in channel pts"
    );
    pts
}

fn build_private_new_message_update(
    sender_user_id: i64,
    peer_user_id: i64,
    content: &str,
    protocol_message_id: i64,
    pts: i64,
    date: i64,
    default_app_id: Option<i64>,
) -> UkUpdate {
    let message_id = clamp_i64_to_i32(protocol_message_id.max(0));
    let message_date = clamp_i64_to_i32(date.max(0));
    let peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: peer_user_id,
            app_id: default_app_id,
        })),
    };
    let sender = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: sender_user_id,
            app_id: default_app_id,
        })),
    };
    let message = UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id: message_id,
            from_id: Some(sender),
            peer_id: Some(peer),
            date: message_date,
            payload: content.to_string(),
        })),
    };
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(
            im_protocol::protocol::UpdateNewMessageCtor {
                message: Some(message),
                pts: clamp_i64_to_i32(pts.max(0)),
                pts_count: 1,
            },
        )),
    }
}

fn build_chat_new_message_update(
    sender_user_id: i64,
    chat_id: i64,
    content: &str,
    protocol_message_id: i64,
    pts: i64,
    date: i64,
    default_app_id: Option<i64>,
) -> UkUpdate {
    let message_id = clamp_i64_to_i32(protocol_message_id.max(0));
    let message_date = clamp_i64_to_i32(date.max(0));
    let peer = Peer {
        kind: Some(peer::Kind::PeerChat(PeerChatCtor {
            chat_id,
            app_id: default_app_id,
        })),
    };
    let sender = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: sender_user_id,
            app_id: default_app_id,
        })),
    };
    let message = UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id: message_id,
            from_id: Some(sender),
            peer_id: Some(peer),
            date: message_date,
            payload: content.to_string(),
        })),
    };
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(
            im_protocol::protocol::UpdateNewMessageCtor {
                message: Some(message),
                pts: clamp_i64_to_i32(pts.max(0)),
                pts_count: 1,
            },
        )),
    }
}

fn collect_chat_member_user_ids(
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    chat_id: i64,
) -> ProtocolResult<Vec<i64>> {
    Ok(collect_chat_members(chat_participant_repo, chat_id)?
        .into_iter()
        .map(|participant| participant.user_id)
        .collect())
}

fn collect_chat_members(
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    chat_id: i64,
) -> ProtocolResult<Vec<ChatParticipantEntity>> {
    let mut participants_by_user = HashMap::new();
    let mut page = 1_u32;
    let page_size = 200_u32;
    loop {
        let paged = block_on_repo(
            chat_participant_repo.list_by_chat(chat_id, Pagination::new(page, page_size)),
        )?;
        let item_count = paged.items.len();
        for participant in paged.items {
            participants_by_user.insert(participant.user_id, participant);
        }
        if item_count == 0 || (page as i64) * (page_size as i64) >= paged.total {
            break;
        }
        page = page.saturating_add(1);
    }
    let mut participants = participants_by_user.into_values().collect::<Vec<_>>();
    participants.sort_by_key(|participant| participant.user_id);
    Ok(participants)
}

fn collect_channel_participant_user_ids(
    channel_participant_repo: &Arc<dyn ChannelParticipantRepository>,
    channel_id: i64,
) -> ProtocolResult<Vec<i64>> {
    let mut participants_by_user = HashMap::new();
    let mut page = 1_u32;
    let page_size = 200_u32;
    loop {
        let paged = block_on_repo(
            channel_participant_repo.list_by_channel(channel_id, Pagination::new(page, page_size)),
        )?;
        let item_count = paged.items.len();
        for participant in paged.items {
            if participant.role != ChannelParticipantRole::Banned {
                participants_by_user.insert(participant.user_id, participant);
            }
        }
        if item_count == 0 || (page as i64) * (page_size as i64) >= paged.total {
            break;
        }
        page = page.saturating_add(1);
    }
    let mut user_ids = participants_by_user.into_keys().collect::<Vec<_>>();
    user_ids.sort_unstable();
    Ok(user_ids)
}

fn build_user_result(
    protocol_user_id: i64,
    username: Option<&str>,
    real_name: Option<&str>,
    online: bool,
) -> User {
    let (first_name, last_name) = split_real_name(real_name);
    let now = chrono::Utc::now().timestamp() as i32;
    let status = if online {
        UserStatus {
            kind: Some(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
                expires: now + 300,
            })),
        }
    } else {
        UserStatus {
            kind: Some(user_status::Kind::UserStatusOffline(
                UserStatusOfflineCtor { was_online: now },
            )),
        }
    };

    User {
        kind: Some(user::Kind::User(UserCtor {
            id: protocol_user_id,
            first_name,
            last_name,
            username: username.map(str::to_string),
            status: Some(status),
            ..Default::default()
        })),
    }
}

fn build_private_service_message_update(
    sender_user_id: i64,
    peer_user_id: i64,
    action: im_protocol::protocol::MessageAction,
    is_outgoing: bool,
    reply_to_msg_id: i32,
    protocol_message_id: i64,
    pts: i64,
    date: i64,
    default_app_id: Option<i64>,
) -> UkUpdate {
    let message_id = clamp_i64_to_i32(protocol_message_id.max(0));
    let message_date = clamp_i64_to_i32(date.max(0));
    let peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: peer_user_id,
            app_id: default_app_id,
        })),
    };
    let sender = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: sender_user_id,
            app_id: default_app_id,
        })),
    };
    let message = UkMessage {
        kind: Some(uk_message::Kind::MessageService(MessageServiceCtor {
            out: Some(is_outgoing),
            mentioned: None,
            media_unread: Some(true),
            reactions_are_possible: None,
            silent: Some(true),
            post: None,
            legacy: None,
            id: message_id,
            from_id: Some(sender),
            peer_id: Some(peer),
            saved_peer_id: None,
            reply_to: Some(MessageReplyHeader {
                kind: Some(message_reply_header::Kind::MessageReplyHeader(
                    MessageReplyHeaderCtor {
                        reply_to_scheduled: None,
                        forum_topic: None,
                        quote: None,
                        reply_to_msg_id: Some(reply_to_msg_id),
                        reply_to_peer_id: None,
                        reply_from: None,
                        reply_media: None,
                        reply_to_top_id: None,
                        quote_text: None,
                        quote_entities: vec![],
                        quote_offset: None,
                        todo_item_id: None,
                    },
                )),
            }),
            date: message_date,
            action: Some(action),
            reactions: None,
            ttl_period: None,
        })),
    };
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(
            im_protocol::protocol::UpdateNewMessageCtor {
                message: Some(message),
                pts: clamp_i64_to_i32(pts.max(0)),
                pts_count: 1,
            },
        )),
    }
}

fn build_users_user_full_result(
    protocol_user_id: i64,
    username: Option<&str>,
    real_name: Option<&str>,
    online: bool,
) -> UsersUserFull {
    let full_user = UserFull {
        kind: Some(user_full::Kind::UserFull(UserFullCtor {
            id: protocol_user_id,
            about: None,
            settings: Some(PeerSettings {
                kind: Some(peer_settings::Kind::PeerSettings(
                    PeerSettingsCtor::default(),
                )),
            }),
            notify_settings: Some(PeerNotifySettings {
                kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
                    PeerNotifySettingsCtor::default(),
                )),
            }),
            common_chats_count: 0,
            gender: None,
            age: None,
            region: None,
            ..Default::default()
        })),
    };

    UsersUserFull {
        kind: Some(users_user_full::Kind::UsersUserFull(UsersUserFullCtor {
            full_user: Some(full_user),
            chats: vec![],
            users: vec![build_user_result(
                protocol_user_id,
                username,
                real_name,
                online,
            )],
        })),
    }
}

fn resolve_business_user_id(
    connection_manager: &ConnectionManager,
    protocol_user_id: i64,
) -> ProtocolResult<i64> {
    connection_manager
        .get_user_id_by_protocol_id(protocol_user_id)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: "protocol user mapping not found".to_string(),
        })
}

fn is_protocol_user_online(connection_manager: &ConnectionManager, protocol_user_id: i64) -> bool {
    let Some(user_id) = connection_manager.get_user_id_by_protocol_id(protocol_user_id) else {
        return false;
    };
    connection_manager
        .get_connected_user_ids()
        .into_iter()
        .any(|candidate| candidate == user_id)
}

fn ensure_positive_ids(ids: &[i32]) -> ProtocolResult<()> {
    if ids.is_empty() {
        return Err(ProtocolError::InvalidMessageFormat);
    }
    if ids.iter().any(|id| *id <= 0) {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "message id must be positive".to_string(),
        });
    }
    Ok(())
}

fn enforce_revoke_window(context: &RpcContext, revoke: bool) -> ProtocolResult<()> {
    if !revoke {
        return Ok(());
    }

    let req_ts = context.timestamp();
    if req_ts <= 0 {
        return Ok(());
    }

    let now = chrono::Utc::now().timestamp();
    if now.saturating_sub(req_ts) > REVOKE_TIME_LIMIT_SECS as i64 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "MESSAGE_REVOKE_TIME_EXPIRED".to_string(),
        });
    }

    Ok(())
}

fn ensure_positive_max_id(max_id: i32) -> ProtocolResult<()> {
    if max_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "max_id must be positive".to_string(),
        });
    }
    Ok(())
}

fn extract_channel_id(input: &InputChannel) -> Option<i64> {
    match input.kind.as_ref()? {
        input_channel::Kind::InputChannel(c) => Some(c.channel_id),
        input_channel::Kind::InputChannelFromMessage(c) => Some(c.channel_id),
        input_channel::Kind::InputExtendedChannel(c) => c.channel_id.parse::<i64>().ok(),
        _ => None,
    }
}

fn extract_input_contact_client_id(input: &InputContact) -> Option<i64> {
    let input_contact::Kind::InputPhoneContact(contact) = input.kind.as_ref()?;
    Some(contact.client_id)
}

fn extract_input_user_id(input: &InputUser) -> Option<i64> {
    match input.kind.as_ref()? {
        input_user::Kind::InputUser(user) => Some(user.user_id),
        input_user::Kind::InputUserFromMessage(user) => Some(user.user_id),
        input_user::Kind::InputExtendedUser(user) => user.user_id.parse::<i64>().ok(),
        input_user::Kind::InputUserSelf(_) => None,
        _ => None,
    }
}

fn extract_input_photo_id(input: &InputPhoto) -> Option<i64> {
    match input.kind.as_ref()? {
        input_photo::Kind::InputPhoto(photo) => Some(photo.id),
        _ => None,
    }
}

fn extract_input_file_id(input: &InputFile) -> Option<String> {
    match input.kind.as_ref()? {
        input_file::Kind::InputFile(file) => Some(file.id.clone()),
        input_file::Kind::InputFileBig(file) => Some(file.id.clone()),
        _ => None,
    }
}

fn parse_avatar_photo_id(avatar: Option<&str>) -> Option<i64> {
    let value = avatar?;
    let suffix = value.strip_prefix("photo:")?;
    if let Ok(parsed) = suffix.parse::<i64>() {
        return (parsed > 0).then_some(parsed);
    }
    Some(derive_photo_id_from_file_id(suffix))
}

fn derive_photo_id_from_file_id(file_id: &str) -> i64 {
    if let Ok(parsed) = file_id.parse::<i64>() {
        if parsed > 0 {
            return parsed;
        }
    }

    let mut hasher = DefaultHasher::new();
    file_id.hash(&mut hasher);
    let hashed = hasher.finish() & i64::MAX as u64;
    if hashed == 0 {
        1
    } else {
        hashed as i64
    }
}

fn normalize_optional_app_id(app_id: Option<i64>) -> Option<i64> {
    app_id.filter(|value| *value > 0)
}

fn normalized_context_app_id(context: &RpcContext) -> Option<i64> {
    normalize_optional_app_id(context.app_id())
}

fn required_app_id(app_id: Option<i64>) -> i64 {
    normalize_optional_app_id(app_id).unwrap_or_else(crate::config::get_default_app_id)
}

fn required_context_app_id(context: &RpcContext) -> i64 {
    required_app_id(context.app_id())
}

fn required_explicit_context_app_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "APP_ID_REQUIRED".to_string(),
        })
}

fn required_context_tenant_id(context: &RpcContext) -> ProtocolResult<uuid::Uuid> {
    context
        .tenant_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
        .parse()
        .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))
}

fn resolve_input_peer_with_default(
    input: &InputPeer,
    caller_id: i64,
    default_app_id: Option<i64>,
) -> ProtocolResult<(Peer, bool)> {
    let default_app_id = normalize_optional_app_id(default_app_id);
    match input.kind.as_ref() {
        Some(input_peer::Kind::InputPeerSelf(_)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: caller_id,
                    app_id: default_app_id,
                })),
            },
            false,
        )),
        Some(input_peer::Kind::InputPeerUser(peer_user)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: peer_user.user_id,
                    app_id: normalize_optional_app_id(peer_user.app_id).or(default_app_id),
                })),
            },
            false,
        )),
        Some(input_peer::Kind::InputPeerUserFromMessage(peer_user)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: peer_user.user_id,
                    app_id: default_app_id,
                })),
            },
            false,
        )),
        Some(input_peer::Kind::InputPeerExtendedUser(peer_user)) => {
            let user_id =
                peer_user
                    .user_id
                    .parse::<i64>()
                    .map_err(|_| ProtocolError::RpcError {
                        code: 400,
                        message: "invalid peer user id".to_string(),
                    })?;

            Ok((
                Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id,
                        app_id: default_app_id,
                    })),
                },
                false,
            ))
        }
        Some(input_peer::Kind::InputPeerChat(peer_chat)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                    chat_id: peer_chat.chat_id,
                    app_id: normalize_optional_app_id(peer_chat.app_id).or(default_app_id),
                })),
            },
            false,
        )),
        Some(input_peer::Kind::InputPeerExtendedChat(peer_chat)) => {
            let chat_id =
                peer_chat
                    .chat_id
                    .parse::<i64>()
                    .map_err(|_| ProtocolError::RpcError {
                        code: 400,
                        message: "invalid peer chat id".to_string(),
                    })?;

            Ok((
                Peer {
                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                        chat_id,
                        app_id: default_app_id,
                    })),
                },
                false,
            ))
        }
        Some(input_peer::Kind::InputPeerChannel(peer_channel)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: peer_channel.channel_id,
                    app_id: normalize_optional_app_id(peer_channel.app_id).or(default_app_id),
                })),
            },
            true,
        )),
        Some(input_peer::Kind::InputPeerChannelFromMessage(peer_channel)) => Ok((
            Peer {
                kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                    channel_id: peer_channel.channel_id,
                    app_id: default_app_id,
                })),
            },
            true,
        )),
        Some(input_peer::Kind::InputPeerExtendedChannel(peer_channel)) => {
            let channel_id =
                peer_channel
                    .channel_id
                    .parse::<i64>()
                    .map_err(|_| ProtocolError::RpcError {
                        code: 400,
                        message: "invalid peer channel id".to_string(),
                    })?;

            Ok((
                Peer {
                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                        channel_id,
                        app_id: default_app_id,
                    })),
                },
                true,
            ))
        }
        _ => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid or missing peer".to_string(),
        }),
    }
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    if value > i32::MAX as i64 {
        i32::MAX
    } else if value < i32::MIN as i64 {
        i32::MIN
    } else {
        value as i32
    }
}

const SAVED_DIALOG_PINS_KEY: &str = "__saved_dialog_pins";
const DIALOG_PINS_KEY: &str = "__dialog_pins";
const DIALOG_UNREAD_MARKS_KEY: &str = "__dialog_unread_marks";
const VERIFICATION_CODE_LENGTH: i32 = 6;
const VERIFICATION_TIMEOUT_SECS: i64 = 300;

fn storage_rules_to_json_payload(
    rules: &[PrivacyRuleEntity],
    expected_type: &str,
) -> ProtocolResult<Option<String>> {
    let prefix = format!("{}:", expected_type);
    for rule in rules {
        if let Some(payload) = rule.variant.strip_prefix(&prefix) {
            return Ok(Some(payload.to_string()));
        }
    }
    Ok(None)
}

fn json_payload_to_storage_rules(payload_type: &str, payload: &str) -> Vec<PrivacyRuleEntity> {
    vec![PrivacyRuleEntity {
        variant: format!("{}:{}", payload_type, payload),
        user_ids: vec![],
        chat_ids: vec![],
    }]
}

fn normalize_phone_number(phone_number: &str) -> Option<String> {
    let trimmed = phone_number.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .collect::<String>();
    if normalized.len() < 5
        || !normalized.chars().any(|ch| ch.is_ascii_digit())
        || !normalized
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '+')
    {
        return None;
    }
    Some(normalized)
}

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

fn generate_code_hash(prefix: &str, user_id: i64) -> String {
    format!("{}:{}:{}", prefix, user_id, uuid::Uuid::new_v4().simple())
}

fn generate_tmp_password_bytes(user_id: i64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(24);
    bytes.extend_from_slice(&user_id.to_be_bytes());
    bytes.extend_from_slice(
        &chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
            .to_be_bytes(),
    );
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes
}

fn build_sms_sent_code(phone_code_hash: String) -> AuthSentCode {
    AuthSentCode {
        kind: Some(auth_sent_code::Kind::AuthSentCode(AuthSentCodeCtor {
            r#type: Some(AuthSentCodeType {
                kind: Some(auth_sent_code_type::Kind::AuthSentCodeTypeSms(
                    AuthSentCodeTypeSmsCtor {
                        length: VERIFICATION_CODE_LENGTH,
                    },
                )),
            }),
            phone_code_hash,
            next_type: None,
            timeout: Some(VERIFICATION_TIMEOUT_SECS as i32),
        })),
    }
}

fn privacy_key_to_storage_key(key: &InputPrivacyKey) -> Option<String> {
    match key.kind.as_ref()? {
        input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(_) => Some("status_timestamp"),
        input_privacy_key::Kind::InputPrivacyKeyChatInvite(_) => Some("chat_invite"),
        input_privacy_key::Kind::InputPrivacyKeyPhoneCall(_) => Some("phone_call"),
        input_privacy_key::Kind::InputPrivacyKeyPhoneP2P(_) => Some("phone_p2p"),
        input_privacy_key::Kind::InputPrivacyKeyForwards(_) => Some("forwards"),
        input_privacy_key::Kind::InputPrivacyKeyProfilePhoto(_) => Some("profile_photo"),
        input_privacy_key::Kind::InputPrivacyKeyPhoneNumber(_) => Some("phone_number"),
        input_privacy_key::Kind::InputPrivacyKeyAddedByPhone(_) => Some("added_by_phone"),
        input_privacy_key::Kind::InputPrivacyKeyVoiceMessages(_) => Some("voice_messages"),
        input_privacy_key::Kind::InputPrivacyKeyAbout(_) => Some("about"),
        input_privacy_key::Kind::InputPrivacyKeyBirthday(_) => Some("birthday"),
        input_privacy_key::Kind::InputPrivacyKeyStarGiftsAutoSave(_) => {
            Some("star_gifts_auto_save")
        }
        input_privacy_key::Kind::InputPrivacyKeyNoPaidMessages(_) => Some("no_paid_messages"),
        input_privacy_key::Kind::InputPrivacyKeySavedMusic(_) => Some("saved_music"),
    }
    .map(str::to_string)
}

fn privacy_rule_from_input(rule: &InputPrivacyRule) -> Option<PrivacyRuleEntity> {
    let entity = match rule.kind.as_ref()? {
        input_privacy_rule::Kind::InputPrivacyValueAllowContacts(_) => PrivacyRuleEntity {
            variant: "allow_contacts".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowAll(_) => PrivacyRuleEntity {
            variant: "allow_all".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowUsers(v) => PrivacyRuleEntity {
            variant: "allow_users".to_string(),
            user_ids: v
                .users
                .iter()
                .filter_map(extract_input_user_id)
                .filter(|id| *id > 0)
                .collect(),
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowContacts(_) => PrivacyRuleEntity {
            variant: "disallow_contacts".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowAll(_) => PrivacyRuleEntity {
            variant: "disallow_all".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowUsers(v) => PrivacyRuleEntity {
            variant: "disallow_users".to_string(),
            user_ids: v
                .users
                .iter()
                .filter_map(extract_input_user_id)
                .filter(|id| *id > 0)
                .collect(),
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowChatParticipants(v) => PrivacyRuleEntity {
            variant: "allow_chat_participants".to_string(),
            user_ids: vec![],
            chat_ids: v.chats.clone(),
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowChatParticipants(v) => {
            PrivacyRuleEntity {
                variant: "disallow_chat_participants".to_string(),
                user_ids: vec![],
                chat_ids: v.chats.clone(),
            }
        }
        input_privacy_rule::Kind::InputPrivacyValueAllowCloseFriends(_) => PrivacyRuleEntity {
            variant: "allow_close_friends".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowPremium(_) => PrivacyRuleEntity {
            variant: "allow_premium".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowBots(_) => PrivacyRuleEntity {
            variant: "allow_bots".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowBots(_) => PrivacyRuleEntity {
            variant: "disallow_bots".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
    };
    Some(entity)
}

fn tl_privacy_rule_from_entity(rule: &PrivacyRuleEntity) -> Option<PrivacyRule> {
    let kind = match rule.variant.as_str() {
        "allow_contacts" => {
            privacy_rule::Kind::PrivacyValueAllowContacts(PrivacyValueAllowContactsCtor {})
        }
        "allow_all" => privacy_rule::Kind::PrivacyValueAllowAll(PrivacyValueAllowAllCtor {}),
        "allow_users" => privacy_rule::Kind::PrivacyValueAllowUsers(PrivacyValueAllowUsersCtor {
            users: rule.user_ids.clone(),
        }),
        "disallow_contacts" => {
            privacy_rule::Kind::PrivacyValueDisallowContacts(PrivacyValueDisallowContactsCtor {})
        }
        "disallow_all" => {
            privacy_rule::Kind::PrivacyValueDisallowAll(PrivacyValueDisallowAllCtor {})
        }
        "disallow_users" => {
            privacy_rule::Kind::PrivacyValueDisallowUsers(PrivacyValueDisallowUsersCtor {
                users: rule.user_ids.clone(),
            })
        }
        "allow_chat_participants" => privacy_rule::Kind::PrivacyValueAllowChatParticipants(
            PrivacyValueAllowChatParticipantsCtor {
                chats: rule.chat_ids.clone(),
            },
        ),
        "disallow_chat_participants" => privacy_rule::Kind::PrivacyValueDisallowChatParticipants(
            PrivacyValueDisallowChatParticipantsCtor {
                chats: rule.chat_ids.clone(),
            },
        ),
        "allow_close_friends" => {
            privacy_rule::Kind::PrivacyValueAllowCloseFriends(PrivacyValueAllowCloseFriendsCtor {})
        }
        "allow_premium" => {
            privacy_rule::Kind::PrivacyValueAllowPremium(PrivacyValueAllowPremiumCtor {})
        }
        "allow_bots" => privacy_rule::Kind::PrivacyValueAllowBots(PrivacyValueAllowBotsCtor {}),
        "disallow_bots" => {
            privacy_rule::Kind::PrivacyValueDisallowBots(PrivacyValueDisallowBotsCtor {})
        }
        _ => return None,
    };
    Some(PrivacyRule { kind: Some(kind) })
}

fn write_admin_log(
    admin_log: &Arc<dyn AdminLogRepository + Send + Sync>,
    peer_id: i64,
    peer_type: &str,
    admin_id: i64,
    action: &str,
    action_data: Option<serde_json::Value>,
) {
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();

        if let Ok(rt) = runtime {
            let _ = rt.block_on(admin_log.create(NewAdminLogEventEntity {
                peer_id,
                peer_type: peer_type.to_string(),
                admin_id,
                action: action.to_string(),
                action_data,
            }));
        }
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let _ = std::thread::scope(|scope| scope.spawn(run).join());
    } else {
        run();
    }
}

fn log_billing_denied(
    admin_log: &Arc<dyn AdminLogRepository + Send + Sync>,
    peer_id: i64,
    peer_type: &str,
    user_id: i64,
    action: &str,
    app_id: i64,
    error: &QuotaError,
) {
    write_admin_log(
        admin_log,
        peer_id,
        peer_type,
        user_id,
        "billing.quota_denied",
        Some(serde_json::json!({
            "operation": action,
            "app_id": app_id,
            "error_code": format!("{:?}", error.code),
            "message": error.message,
            "scope": error.scope,
            "resource": error.resource,
            "retry_after_seconds": error.retry_after_seconds,
        })),
    );
}

mod account;
mod contacts;
mod dialogs;
mod history;
mod message_mutations;
mod queries;
mod read_state;
mod registration;
mod send;
mod send_store;
mod stickers_reactions;

pub use account::*;
pub use contacts::*;
pub use dialogs::*;
pub use history::*;
pub use message_mutations::*;
pub use queries::*;
pub use read_state::*;
use registration::*;
pub use send::*;
pub use stickers_reactions::*;

/// Registers message op handlers with manager.
pub fn register_message_op_handlers_with_manager(
    admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    updates_manager: Arc<UpdatesManager>,
    feed_repo: Arc<dyn FeedInteractionRepository>,
    message_repo: Arc<dyn MessageRepository>,
    chat_repo: Arc<dyn ChatRepository>,
    chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    channel_repo: Arc<dyn ChannelRepository>,
    channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    connection_manager: Arc<ConnectionManager>,
    contact_repo: Arc<dyn ContactRepository>,
    user_repo: Arc<dyn UserRepository>,
    dialog_repo: Arc<dyn DialogRepository>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
) -> Vec<(MethodMeta, Box<dyn RpcHandler>)> {
    register_message_op_handlers_with_manager_and_billing(
        admin_log,
        updates_manager,
        feed_repo,
        message_repo,
        chat_repo,
        chat_participant_repo,
        channel_repo,
        channel_participant_repo,
        connection_manager,
        contact_repo,
        user_repo,
        dialog_repo,
        tenant_app_mappings,
        Arc::new(NoOpBillingChecker),
    )
}

/// Registers message op handlers with manager and billing.
pub fn register_message_op_handlers_with_manager_and_billing(
    admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    updates_manager: Arc<UpdatesManager>,
    feed_repo: Arc<dyn FeedInteractionRepository>,
    message_repo: Arc<dyn MessageRepository>,
    chat_repo: Arc<dyn ChatRepository>,
    chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    channel_repo: Arc<dyn ChannelRepository>,
    channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    connection_manager: Arc<ConnectionManager>,
    contact_repo: Arc<dyn ContactRepository>,
    user_repo: Arc<dyn UserRepository>,
    dialog_repo: Arc<dyn DialogRepository>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    billing_checker: Arc<dyn BillingChecker>,
) -> Vec<(MethodMeta, Box<dyn RpcHandler>)> {
    let deps = MessageOpHandlerDeps {
        admin_log,
        updates_manager,
        feed_repo,
        message_repo,
        chat_repo,
        chat_participant_repo,
        channel_repo,
        channel_participant_repo,
        connection_manager,
        contact_repo,
        user_repo,
        dialog_repo,
        tenant_app_mappings,
        billing_checker,
    };
    let mut entries: Vec<(MethodMeta, Box<dyn RpcHandler>)> = Vec::with_capacity(98);
    register_message_mutation_handlers(&mut entries, &deps);
    register_message_query_handlers(&mut entries, &deps);
    register_sticker_emoji_handlers(&mut entries, &deps);
    register_dialog_handlers(&mut entries, &deps);
    register_reaction_sticker_draft_handlers(&mut entries, &deps);
    register_read_state_handlers(&mut entries, &deps);
    register_contact_handlers(&mut entries, &deps);
    register_account_handlers(&mut entries, &deps);
    register_send_handlers(&mut entries, &deps);
    entries
}

#[cfg(test)]
#[allow(unused_imports)]
mod tests;
