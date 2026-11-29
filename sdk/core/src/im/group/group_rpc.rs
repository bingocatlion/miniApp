// RPC methods and wire encoding used by optional group and channel sessions.

use im_protocol::protocol::{
    input_media, reaction, send_message_action, ChannelsDeleteChannelRequest,
    ChannelsDeleteMessagesRequest, ChannelsEditAdminRequest, ChannelsEditBannedRequest,
    ChannelsEditTitleRequest, ChannelsInviteToChannelRequest, ChannelsJoinChannelRequest,
    ChannelsLeaveChannelRequest, ChannelsReportAntiSpamFalsePositiveRequest,
    ChannelsReportAntiSpamFalsePositiveResponse, ChannelsReportSpamRequest,
    ChannelsReportSpamResponse, ChannelsSetStickersRequest, ChannelsToggleForumRequest,
    ChannelsToggleJoinRequestRequest, ChannelsToggleSlowModeRequest,
    ChatAdminRights as UkChatAdminRights, ChatAdminRightsCtor,
    ChatBannedRights as UkChatBannedRights, ChatBannedRightsCtor, FeedSourceRef, InputMedia,
    InputMediaFeedCtor, InputUser, InputUserCtor,
    MatchmakingActionRequest as UkMatchmakingActionRequest,
    MatchmakingCardSettings as UkMatchmakingCardSettings,
    MatchmakingCreateRequest as UkMatchmakingCreateRequest,
    MatchmakingGetRequest as UkMatchmakingGetRequest,
    MatchmakingSearchRequest as UkMatchmakingSearchRequest,
    MatchmakingSortValue as UkMatchmakingSortValue,
    MatchmakingStatusValue as UkMatchmakingStatusValue, MessagesAddChatUserRequest,
    MessagesCreateForumTopicRequest, MessagesDeleteChatRequest, MessagesDeleteChatUserRequest,
    MessagesDeleteMessagesRequest, MessagesDeleteTopicHistoryRequest, MessagesEditChatAboutRequest,
    MessagesEditChatAdminRequest, MessagesEditChatTitleRequest, MessagesEditForumTopicRequest,
    MessagesEditMessageRequest, MessagesForwardMessagesRequest,
    MessagesGetDiscussionMessageResponse, MessagesGetForumTopicsByIdRequest,
    MessagesGetForumTopicsRequest, MessagesReadDiscussionResponse, MessagesReadHistoryRequest,
    MessagesReadMessageContentsRequest, MessagesReceivedMessagesRequest, MessagesSendMediaRequest,
    MessagesSendMessageRequest, MessagesSendReactionRequest, MessagesSetTypingRequest,
    MessagesUpdatePinnedForumTopicRequest, MessagesUpdatePinnedMessageRequest, ReactionEmojiCtor,
    SendMessageAction, SendMessageCancelActionCtor, SendMessageTypingActionCtor,
};
use tracing::{debug, warn};

const UK_METHOD_MESSAGES_SENDMEDIA: i32 = ApiMethodId::ApiMessagesSendmedia as i32;
const UK_METHOD_MESSAGES_FORWARDMESSAGES: i32 = ApiMethodId::ApiMessagesForwardmessages as i32;
const UK_METHOD_MESSAGES_EDITCHATTITLE: i32 = ApiMethodId::ApiMessagesEditchattitle as i32;
const UK_METHOD_MESSAGES_EDITCHATABOUT: i32 = ApiMethodId::ApiMessagesEditchatabout as i32;
const UK_METHOD_MESSAGES_ADDCHATUSER: i32 = ApiMethodId::ApiMessagesAddchatuser as i32;
const UK_METHOD_MESSAGES_DELETECHATUSER: i32 = ApiMethodId::ApiMessagesDeletechatuser as i32;
const UK_METHOD_MESSAGES_EDITCHATADMIN: i32 = ApiMethodId::ApiMessagesEditchatadmin as i32;
const UK_METHOD_MESSAGES_DELETECHAT: i32 = ApiMethodId::ApiMessagesDeletechat as i32;
const UK_METHOD_MESSAGES_EDITMESSAGE: i32 = ApiMethodId::ApiMessagesEditmessage as i32;
const UK_METHOD_MESSAGES_DELETEMESSAGES: i32 = ApiMethodId::ApiMessagesDeletemessages as i32;
const UK_METHOD_MESSAGES_UPDATEPINNEDMESSAGE: i32 =
    ApiMethodId::ApiMessagesUpdatepinnedmessage as i32;
const UK_METHOD_MESSAGES_UPDATEPINNEDFORUMTOPIC: i32 =
    ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32;
const UK_METHOD_MESSAGES_GETFORUMTOPICS: i32 = ApiMethodId::ApiMessagesGetforumtopics as i32;
const UK_METHOD_MESSAGES_GETFORUMTOPICSBYID: i32 =
    ApiMethodId::ApiMessagesGetforumtopicsbyid as i32;
const UK_METHOD_MESSAGES_EDITFORUMTOPIC: i32 = ApiMethodId::ApiMessagesEditforumtopic as i32;
const UK_METHOD_MESSAGES_CREATEFORUMTOPIC: i32 = ApiMethodId::ApiMessagesCreateforumtopic as i32;
const UK_METHOD_MESSAGES_DELETETOPICHISTORY: i32 =
    ApiMethodId::ApiMessagesDeletetopichistory as i32;
const UK_METHOD_MESSAGES_READHISTORY: i32 = ApiMethodId::ApiMessagesReadhistory as i32;
const UK_METHOD_MESSAGES_RECEIVEDMESSAGES: i32 = ApiMethodId::ApiMessagesReceivedmessages as i32;
const UK_METHOD_MESSAGES_READMESSAGECONTENTS: i32 =
    ApiMethodId::ApiMessagesReadmessagecontents as i32;
const UK_METHOD_MESSAGES_SENDREACTION: i32 = ApiMethodId::ApiMessagesSendreaction as i32;
const UK_METHOD_CHANNELS_JOINCHANNEL: i32 = ApiMethodId::ApiChannelsJoinchannel as i32;
const UK_METHOD_CHANNELS_READHISTORY: i32 = ApiMethodId::ApiChannelsReadhistory as i32;
const UK_METHOD_CHANNELS_READMESSAGECONTENTS: i32 =
    ApiMethodId::ApiChannelsReadmessagecontents as i32;
const UK_METHOD_CHANNELS_LEAVECHANNEL: i32 = ApiMethodId::ApiChannelsLeavechannel as i32;
const UK_METHOD_CHANNELS_EDITTITLE: i32 = ApiMethodId::ApiChannelsEdittitle as i32;
const UK_METHOD_CHANNELS_INVITETOCHANNEL: i32 = ApiMethodId::ApiChannelsInvitetochannel as i32;
const UK_METHOD_CHANNELS_EDITADMIN: i32 = ApiMethodId::ApiChannelsEditadmin as i32;
const UK_METHOD_CHANNELS_EDITBANNED: i32 = ApiMethodId::ApiChannelsEditbanned as i32;
const UK_METHOD_CHANNELS_TOGGLESLOWMODE: i32 = ApiMethodId::ApiChannelsToggleslowmode as i32;
const UK_METHOD_CHANNELS_TOGGLEJOINREQUEST: i32 = ApiMethodId::ApiChannelsTogglejoinrequest as i32;
const UK_METHOD_CHANNELS_TOGGLEFORUM: i32 = ApiMethodId::ApiChannelsToggleforum as i32;
const UK_METHOD_CHANNELS_DELETECHANNEL: i32 = ApiMethodId::ApiChannelsDeletechannel as i32;
const UK_METHOD_CHANNELS_DELETEMESSAGES: i32 = ApiMethodId::ApiChannelsDeletemessages as i32;
const UK_METHOD_CHANNELS_SETSTICKERS: i32 = ApiMethodId::ApiChannelsSetstickers as i32;
const UK_METHOD_CHANNELS_REPORTSPAM: i32 = ApiMethodId::ApiChannelsReportspam as i32;
const UK_METHOD_CHANNELS_REPORTANTISPAMFALSEPOSITIVE: i32 =
    ApiMethodId::ApiChannelsReportantispamfalsepositive as i32;
const API_METHOD_MATCHMAKING_CREATE: i32 = ApiMethodId::ApiMatchmakingCreate as i32;
const API_METHOD_MATCHMAKING_JOIN: i32 = ApiMethodId::ApiMatchmakingJoin as i32;
const API_METHOD_MATCHMAKING_LEAVE: i32 = ApiMethodId::ApiMatchmakingLeave as i32;
const API_METHOD_MATCHMAKING_FINISH: i32 = ApiMethodId::ApiMatchmakingFinish as i32;
const API_METHOD_MATCHMAKING_CANCEL: i32 = ApiMethodId::ApiMatchmakingCancel as i32;
const API_METHOD_MATCHMAKING_GET: i32 = ApiMethodId::ApiMatchmakingGet as i32;
const API_METHOD_MATCHMAKING_SEARCH: i32 = ApiMethodId::ApiMatchmakingSearch as i32;

/// Builds validated emoji reactions for a group or channel.
fn build_emoji_reactions(emojis: &[&str]) -> Result<Vec<Reaction>> {
    let mut reactions = Vec::with_capacity(emojis.len());
    for emoji in emojis {
        let normalized = emoji.trim();
        if normalized.is_empty() {
            return Err(SdkError::InternalError(
                "reaction emoji cannot be empty".into(),
            ));
        }
        reactions.push(Reaction {
            kind: Some(reaction::Kind::ReactionEmoji(ReactionEmojiCtor {
                emoticon: normalized.to_string(),
            })),
        });
    }
    Ok(reactions)
}

/// Maps typing state to the corresponding peer action.
fn build_typing_action(is_typing: bool) -> SendMessageAction {
    let kind = if is_typing {
        send_message_action::Kind::SendMessageTypingAction(SendMessageTypingActionCtor {})
    } else {
        send_message_action::Kind::SendMessageCancelAction(SendMessageCancelActionCtor {})
    };
    SendMessageAction { kind: Some(kind) }
}

/// Builds a user reference for a group membership request.
fn input_user(user_id: i64) -> InputUser {
    InputUser {
        kind: Some(protocol::input_user::Kind::InputUser(InputUserCtor {
            user_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

/// Encodes the group or channel administrator permissions.
fn to_uk_admin_rights(rights: ChatAdminRights) -> UkChatAdminRights {
    UkChatAdminRights {
        kind: Some(protocol::chat_admin_rights::Kind::ChatAdminRights(
            ChatAdminRightsCtor {
                change_info: rights.change_info.then_some(true),
                post_messages: rights.post_messages.then_some(true),
                edit_messages: rights.edit_messages.then_some(true),
                delete_messages: rights.delete_messages.then_some(true),
                ban_users: rights.ban_users.then_some(true),
                invite_users: rights.invite_users.then_some(true),
                pin_messages: rights.pin_messages.then_some(true),
                add_admins: rights.add_admins.then_some(true),
                anonymous: None,
                manage_call: None,
                other: None,
                manage_topics: rights.manage_topics.then_some(true),
                post_stories: None,
                edit_stories: None,
                delete_stories: None,
                manage_direct_messages: None,
            },
        )),
    }
}

/// Encodes whether a member is subject to channel restrictions.
fn to_uk_banned_rights(banned: bool) -> UkChatBannedRights {
    let restricted = banned.then_some(true);
    UkChatBannedRights {
        kind: Some(protocol::chat_banned_rights::Kind::ChatBannedRights(
            ChatBannedRightsCtor {
                view_messages: restricted,
                send_messages: restricted,
                send_media: restricted,
                send_stickers: restricted,
                send_gifs: restricted,
                send_games: restricted,
                send_inline: restricted,
                embed_links: restricted,
                send_polls: restricted,
                change_info: restricted,
                invite_users: restricted,
                pin_messages: restricted,
                manage_topics: restricted,
                send_photos: restricted,
                send_videos: restricted,
                send_roundvideos: restricted,
                send_audios: restricted,
                send_voices: restricted,
                send_docs: restricted,
                send_plain: restricted,
                until_date: 0,
            },
        )),
    }
}

/// Maps the session status to its protocol value.
fn to_proto_matchmaking_status(status: MatchmakingStatusFilter) -> i32 {
    match status {
        MatchmakingStatusFilter::Waiting => {
            UkMatchmakingStatusValue::MatchmakingStatusWaiting as i32
        }
        MatchmakingStatusFilter::InProgress => {
            UkMatchmakingStatusValue::MatchmakingStatusInProgress as i32
        }
        MatchmakingStatusFilter::Finished => {
            UkMatchmakingStatusValue::MatchmakingStatusFinished as i32
        }
        MatchmakingStatusFilter::Cancelled => {
            UkMatchmakingStatusValue::MatchmakingStatusCancelled as i32
        }
    }
}

/// Maps the session sort order to its protocol value.
fn to_proto_matchmaking_sort(sort: MatchmakingSortOption) -> i32 {
    match sort {
        MatchmakingSortOption::Recent => UkMatchmakingSortValue::MatchmakingSortRecent as i32,
        MatchmakingSortOption::StartTime => UkMatchmakingSortValue::MatchmakingSortStartTime as i32,
        MatchmakingSortOption::OpenSeats => UkMatchmakingSortValue::MatchmakingSortOpenSeats as i32,
        MatchmakingSortOption::Recommended => {
            UkMatchmakingSortValue::MatchmakingSortRecommended as i32
        }
    }
}

/// Removes invalid and duplicate creator references.
fn normalize_preferred_creator_ids(values: Vec<i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| *value > 0)
        .filter(|value| seen.insert(*value))
        .collect()
}
