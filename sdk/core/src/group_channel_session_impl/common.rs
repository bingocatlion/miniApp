/// 群组 / 频道会话 SDK 抽象
///
/// 设计文档 §12: SDK GroupSession / ChannelSession
///
/// ## 概述
/// 为上层提供统一的群组/频道交互接口，内部根据成员数 ≤200 / >200
/// 自动路由到 Chat（写扩散）或 Channel（读扩散）模型。
///
/// ## 功能
/// - `GroupSession`: 群聊会话（≤200 人），映射 messages.* UK 方法
/// - `ChannelSession`: 频道/超大群会话（>200 人），映射 channels.* UK 方法
/// - `PeerSession`: 统一入口，自动根据 peer 类型分发
use std::collections::HashSet;
use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc, Mutex, Weak,
};

use crate::time::timeout;
use async_trait::async_trait;
use base64::{
    engine::general_purpose::{
        STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
    },
    Engine as _,
};
use im_protocol::client::{
    InMemoryClientStorage, InMemoryStateManager, MessageClient, ResponseCallback,
};
use im_protocol::protocol::{
    self, account_tmp_password, api_response, bot_command, bot_command_scope, data_json,
    emoji_list, encrypted_file, input_check_password_srp, input_document, input_folder_peer,
    input_media, input_single_media, input_sticker_set, input_stickered_media,
    messages_all_stickers, messages_archived_stickers, messages_emoji_groups,
    messages_faved_stickers, messages_featured_stickers, messages_found_sticker_sets,
    messages_peer_dialogs, messages_peer_settings, messages_reactions, messages_recent_stickers,
    messages_saved_dialogs, messages_saved_gifs, messages_sticker_set, reaction,
    send_message_action, sticker_pack, AccountConfirmPasswordEmailRequest,
    AccountConfirmPasswordEmailResponse, AccountGetTmpPasswordRequest,
    AccountGetTmpPasswordResponse, AccountResendPasswordEmailRequest,
    AccountResendPasswordEmailResponse, AccountTmpPasswordCtor, ApiError, ApiMethodId, ApiRequest,
    ApiResponse, BotCommand, BotCommandCtor, BotCommandScope, BotCommandScopeDefaultCtor,
    BotsGetBotCommandsRequest, BotsGetBotCommandsResponse, BotsSendCustomRequestRequest,
    BotsSendCustomRequestResponse, ChannelsDeleteChannelRequest, ChannelsDeleteMessagesRequest,
    ChannelsEditAdminRequest, ChannelsEditBannedRequest, ChannelsEditTitleRequest,
    ChannelsInviteToChannelRequest, ChannelsJoinChannelRequest, ChannelsLeaveChannelRequest,
    ChannelsReportAntiSpamFalsePositiveRequest, ChannelsReportAntiSpamFalsePositiveResponse,
    ChannelsReportSpamRequest, ChannelsReportSpamResponse, ChannelsSetStickersRequest,
    ChannelsToggleForumRequest, ChannelsToggleJoinRequestRequest, ChannelsToggleSlowModeRequest,
    ChatAdminRights as UkChatAdminRights, ChatAdminRightsCtor,
    ChatBannedRights as UkChatBannedRights, ChatBannedRightsCtor, DataJson, DataJsonCtor,
    FeedContentKindValue, FeedSourceRef, InputChannel, InputChannelCtor, InputChatlist,
    InputChatlistDialogFilterCtor, InputCheckPasswordEmptyCtor, InputCheckPasswordSrp,
    InputDialogPeer, InputDialogPeerCtor, InputDocument, InputDocumentCtor, InputEncryptedChat,
    InputEncryptedChatCtor, InputEncryptedFile, InputEncryptedFileUploadedCtor, InputFolderPeer,
    InputFolderPeerCtor, InputMedia, InputMediaFeedCtor, InputPeer, InputPeerChannelCtor,
    InputPeerChatCtor, InputPeerUserCtor, InputSingleMedia, InputStickerSet,
    InputStickerSetShortNameCtor, InputStickeredMedia, InputStickeredMediaDocumentCtor, InputUser,
    InputUserCtor, MatchmakingActionRequest as UkMatchmakingActionRequest,
    MatchmakingActionResponse as UkMatchmakingActionResponse,
    MatchmakingCardSettings as UkMatchmakingCardSettings,
    MatchmakingCreateRequest as UkMatchmakingCreateRequest,
    MatchmakingCreateResponse as UkMatchmakingCreateResponse,
    MatchmakingGetRequest as UkMatchmakingGetRequest,
    MatchmakingGetResponse as UkMatchmakingGetResponse,
    MatchmakingSearchRequest as UkMatchmakingSearchRequest,
    MatchmakingSearchResponse as UkMatchmakingSearchResponse,
    MatchmakingSortValue as UkMatchmakingSortValue,
    MatchmakingStatusValue as UkMatchmakingStatusValue, MessagesAddChatUserRequest,
    MessagesClearAllDraftsRequest, MessagesClearRecentReactionsRequest,
    MessagesClearRecentStickersRequest, MessagesCreateForumTopicRequest, MessagesDeleteChatRequest,
    MessagesDeleteChatUserRequest, MessagesDeleteMessagesRequest,
    MessagesDeleteTopicHistoryRequest, MessagesEditChatAboutRequest, MessagesEditChatAdminRequest,
    MessagesEditChatTitleRequest, MessagesEditForumTopicRequest, MessagesEditMessageRequest,
    MessagesForwardMessagesRequest, MessagesGetAllStickersRequest, MessagesGetAllStickersResponse,
    MessagesGetArchivedStickersRequest, MessagesGetArchivedStickersResponse,
    MessagesGetAttachedStickersRequest, MessagesGetAttachedStickersResponse,
    MessagesGetChatsRequest, MessagesGetCustomEmojiDocumentsRequest,
    MessagesGetCustomEmojiDocumentsResponse, MessagesGetDefaultTagReactionsRequest,
    MessagesGetDiscussionMessageRequest, MessagesGetDiscussionMessageResponse,
    MessagesGetEmojiGroupsRequest, MessagesGetEmojiStatusGroupsRequest,
    MessagesGetEmojiStickersRequest, MessagesGetEmojiStickersResponse,
    MessagesGetFavedStickersRequest, MessagesGetFavedStickersResponse,
    MessagesGetFeaturedEmojiStickersRequest, MessagesGetFeaturedStickersRequest,
    MessagesGetFeaturedStickersResponse, MessagesGetForumTopicsByIdRequest,
    MessagesGetForumTopicsRequest, MessagesGetFullChatRequest, MessagesGetMaskStickersRequest,
    MessagesGetMaskStickersResponse, MessagesGetMessagesRequest, MessagesGetMessagesViewsRequest,
    MessagesGetOldFeaturedStickersRequest, MessagesGetPeerDialogsRequest,
    MessagesGetPeerDialogsResponse, MessagesGetPeerSettingsRequest,
    MessagesGetPeerSettingsResponse, MessagesGetPinnedSavedDialogsRequest,
    MessagesGetRecentLocationsRequest, MessagesGetRecentLocationsResponse,
    MessagesGetRecentReactionsRequest, MessagesGetRecentStickersRequest,
    MessagesGetRecentStickersResponse, MessagesGetRepliesRequest,
    MessagesGetSavedDialogsByIdRequest, MessagesGetSavedDialogsRequest,
    MessagesGetSavedGifsRequest, MessagesGetSavedGifsResponse, MessagesGetStickerSetRequest,
    MessagesGetStickerSetResponse, MessagesGetTopReactionsRequest,
    MessagesGetUnreadMentionsRequest, MessagesGetUnreadMentionsResponse,
    MessagesMarkDialogUnreadRequest, MessagesMarkDialogUnreadResponse,
    MessagesReadDiscussionRequest, MessagesReadDiscussionResponse,
    MessagesReadFeaturedStickersRequest, MessagesReadHistoryRequest, MessagesReadMentionsRequest,
    MessagesReadMentionsResponse, MessagesReadMessageContentsRequest,
    MessagesReceivedMessagesRequest, MessagesReorderPinnedSavedDialogsRequest,
    MessagesSaveRecentStickerRequest, MessagesSearchStickerSetsRequest,
    MessagesSearchStickerSetsResponse, MessagesSendMediaRequest, MessagesSendMessageRequest,
    MessagesSendMultiMediaRequest, MessagesSendReactionRequest, MessagesSetTypingRequest,
    MessagesToggleSavedDialogPinRequest, MessagesUpdatePinnedForumTopicRequest,
    MessagesUpdatePinnedMessageRequest, MessagesUploadEncryptedFileRequest,
    MessagesUploadEncryptedFileResponse, Reaction, ReactionEmojiCtor, SendMessageAction,
    SendMessageCancelActionCtor, SendMessageTypingActionCtor,
};
use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

use crate::errors::{Result, SdkError};
use crate::im_protocol_adapter::{AccountWakeupHandler, ProtocolClientRuntime, TransportManagerConnection};

const UK_METHOD_MESSAGES_SENDMESSAGE: i32 = ApiMethodId::ApiMessagesSendmessage as i32;
const UK_METHOD_MESSAGES_SENDMEDIA: i32 = ApiMethodId::ApiMessagesSendmedia as i32;
const UK_METHOD_MESSAGES_FORWARDMESSAGES: i32 = ApiMethodId::ApiMessagesForwardmessages as i32;
const API_METHOD_MESSAGES_GETMESSAGES: i32 = ApiMethodId::ApiMessagesGetmessages as i32;
const API_METHOD_MESSAGES_GETMESSAGESVIEWS: i32 = ApiMethodId::ApiMessagesGetmessagesviews as i32;
const API_METHOD_MESSAGES_GETCHATS: i32 = ApiMethodId::ApiMessagesGetchats as i32;
const API_METHOD_MESSAGES_GETDIALOGS: i32 = ApiMethodId::ApiMessagesGetdialogs as i32;
const API_METHOD_MESSAGES_CREATECHAT: i32 = ApiMethodId::ApiMessagesCreatechat as i32;
const API_METHOD_MESSAGES_GETSTICKERS: i32 = ApiMethodId::ApiMessagesGetstickers as i32;
const API_METHOD_MESSAGES_GETWEBPAGEPREVIEW: i32 = ApiMethodId::ApiMessagesGetwebpagepreview as i32;
const API_METHOD_MESSAGES_SEARCHGLOBAL: i32 = ApiMethodId::ApiMessagesSearchglobal as i32;
const API_METHOD_MESSAGES_GETWEBPAGE: i32 = ApiMethodId::ApiMessagesGetwebpage as i32;
const API_METHOD_MESSAGES_TOGGLEDIALOGPIN: i32 = ApiMethodId::ApiMessagesToggledialogpin as i32;
const API_METHOD_MESSAGES_REORDERPINNEDDIALOGS: i32 =
    ApiMethodId::ApiMessagesReorderpinneddialogs as i32;
const API_METHOD_MESSAGES_GETPINNEDDIALOGS: i32 = ApiMethodId::ApiMessagesGetpinneddialogs as i32;
const API_METHOD_MESSAGES_UNPINALLMESSAGES: i32 = ApiMethodId::ApiMessagesUnpinallmessages as i32;
const API_METHOD_MESSAGES_SEARCHSENTMEDIA: i32 = ApiMethodId::ApiMessagesSearchsentmedia as i32;
const API_METHOD_MESSAGES_GETDHCONFIG: i32 = ApiMethodId::ApiMessagesGetdhconfig as i32;
const API_METHOD_MESSAGES_GETCOMMONCHATS: i32 = ApiMethodId::ApiMessagesGetcommonchats as i32;
const API_METHOD_MESSAGES_GETPOLLRESULTS: i32 = ApiMethodId::ApiMessagesGetpollresults as i32;
const API_METHOD_MESSAGES_GETONLINES: i32 = ApiMethodId::ApiMessagesGetonlines as i32;
const API_METHOD_MESSAGES_GETDOCUMENTBYHASH: i32 = ApiMethodId::ApiMessagesGetdocumentbyhash as i32;
const API_METHOD_MESSAGES_GETINLINEBOTRESULTS: i32 =
    ApiMethodId::ApiMessagesGetinlinebotresults as i32;
const API_METHOD_MESSAGES_GETMESSAGEEDITDATA: i32 =
    ApiMethodId::ApiMessagesGetmessageeditdata as i32;
const API_METHOD_MESSAGES_GETBOTCALLBACKANSWER: i32 =
    ApiMethodId::ApiMessagesGetbotcallbackanswer as i32;
const API_METHOD_MESSAGES_GETCHATINVITEIMPORTERS: i32 =
    ApiMethodId::ApiMessagesGetchatinviteimporters as i32;
const API_METHOD_MESSAGES_GETMESSAGEREADPARTICIPANTS: i32 =
    ApiMethodId::ApiMessagesGetmessagereadparticipants as i32;
const API_METHOD_MESSAGES_GETMESSAGESREACTIONS: i32 =
    ApiMethodId::ApiMessagesGetmessagesreactions as i32;
const API_METHOD_MESSAGES_GETMESSAGEREACTIONSLIST: i32 =
    ApiMethodId::ApiMessagesGetmessagereactionslist as i32;
const API_METHOD_MESSAGES_GETAVAILABLEREACTIONS: i32 =
    ApiMethodId::ApiMessagesGetavailablereactions as i32;
const API_METHOD_MESSAGES_GETUNREADREACTIONS: i32 =
    ApiMethodId::ApiMessagesGetunreadreactions as i32;
const API_METHOD_MESSAGES_GETATTACHMENUBOTS: i32 = ApiMethodId::ApiMessagesGetattachmenubots as i32;
const API_METHOD_MESSAGES_GETATTACHMENUBOT: i32 = ApiMethodId::ApiMessagesGetattachmenubot as i32;
const API_METHOD_MESSAGES_GETSAVEDREACTIONTAGS: i32 =
    ApiMethodId::ApiMessagesGetsavedreactiontags as i32;
const API_METHOD_MESSAGES_GETAVAILABLEEFFECTS: i32 =
    ApiMethodId::ApiMessagesGetavailableeffects as i32;
const API_METHOD_MESSAGES_GETSEARCHCOUNTERS: i32 = ApiMethodId::ApiMessagesGetsearchcounters as i32;
const API_METHOD_MESSAGES_GETSCHEDULEDHISTORY: i32 =
    ApiMethodId::ApiMessagesGetscheduledhistory as i32;
const API_METHOD_MESSAGES_GETSCHEDULEDMESSAGES: i32 =
    ApiMethodId::ApiMessagesGetscheduledmessages as i32;
const API_METHOD_MESSAGES_GETSEARCHRESULTSCALENDAR: i32 =
    ApiMethodId::ApiMessagesGetsearchresultscalendar as i32;
const API_METHOD_MESSAGES_GETSEARCHRESULTSPOSITIONS: i32 =
    ApiMethodId::ApiMessagesGetsearchresultspositions as i32;
const API_METHOD_MESSAGES_GETALLDRAFTS: i32 = ApiMethodId::ApiMessagesGetalldrafts as i32;
const API_METHOD_MESSAGES_GETDEFAULTHISTORYTTL: i32 =
    ApiMethodId::ApiMessagesGetdefaulthistoryttl as i32;
const API_METHOD_MESSAGES_GETMYSTICKERS: i32 = ApiMethodId::ApiMessagesGetmystickers as i32;
const API_METHOD_MESSAGES_GETEMOJISTICKERGROUPS: i32 =
    ApiMethodId::ApiMessagesGetemojistickergroups as i32;
const API_METHOD_MESSAGES_GETQUICKREPLIES: i32 = ApiMethodId::ApiMessagesGetquickreplies as i32;
const API_METHOD_MESSAGES_GETQUICKREPLYMESSAGES: i32 =
    ApiMethodId::ApiMessagesGetquickreplymessages as i32;
const API_METHOD_MESSAGES_GETSAVEDHISTORY: i32 = ApiMethodId::ApiMessagesGetsavedhistory as i32;
const API_METHOD_MESSAGES_GETSPLITRANGES: i32 = ApiMethodId::ApiMessagesGetsplitranges as i32;
const API_METHOD_MESSAGES_GETSPONSOREDMESSAGES: i32 =
    ApiMethodId::ApiMessagesGetsponsoredmessages as i32;
const API_METHOD_MESSAGES_GETADMINSWITHINVITES: i32 =
    ApiMethodId::ApiMessagesGetadminswithinvites as i32;
const API_METHOD_MESSAGES_GETEXPORTEDCHATINVITES: i32 =
    ApiMethodId::ApiMessagesGetexportedchatinvites as i32;
const API_METHOD_MESSAGES_GETEXPORTEDCHATINVITE: i32 =
    ApiMethodId::ApiMessagesGetexportedchatinvite as i32;
const API_METHOD_MESSAGES_GETBOTAPP: i32 = ApiMethodId::ApiMessagesGetbotapp as i32;
const API_METHOD_MESSAGES_GETEXTENDEDMEDIA: i32 = ApiMethodId::ApiMessagesGetextendedmedia as i32;
const API_METHOD_MESSAGES_GETFACTCHECK: i32 = ApiMethodId::ApiMessagesGetfactcheck as i32;
const API_METHOD_MESSAGES_GETGAMEHIGHSCORES: i32 = ApiMethodId::ApiMessagesGetgamehighscores as i32;
const API_METHOD_MESSAGES_GETINLINEGAMEHIGHSCORES: i32 =
    ApiMethodId::ApiMessagesGetinlinegamehighscores as i32;
const API_METHOD_MESSAGES_GETOUTBOXREADDATE: i32 = ApiMethodId::ApiMessagesGetoutboxreaddate as i32;
const API_METHOD_MESSAGES_GETPAIDREACTIONPRIVACY: i32 =
    ApiMethodId::ApiMessagesGetpaidreactionprivacy as i32;
const API_METHOD_MESSAGES_GETPREPAREDINLINEMESSAGE: i32 =
    ApiMethodId::ApiMessagesGetpreparedinlinemessage as i32;
const API_METHOD_MESSAGES_READREACTIONS: i32 = ApiMethodId::ApiMessagesReadreactions as i32;
const API_METHOD_MESSAGES_HIDECHATJOINREQUEST: i32 =
    ApiMethodId::ApiMessagesHidechatjoinrequest as i32;
const API_METHOD_MESSAGES_HIDEALLCHATJOINREQUESTS: i32 =
    ApiMethodId::ApiMessagesHideallchatjoinrequests as i32;
const API_METHOD_MESSAGES_SAVEDEFAULTSENDAS: i32 = ApiMethodId::ApiMessagesSavedefaultsendas as i32;
const API_METHOD_MESSAGES_SETCHATAVAILABLEREACTIONS: i32 =
    ApiMethodId::ApiMessagesSetchatavailablereactions as i32;
const API_METHOD_MESSAGES_HIDEPEERSETTINGSBAR: i32 =
    ApiMethodId::ApiMessagesHidepeersettingsbar as i32;
const API_METHOD_MESSAGES_SENDSCHEDULEDMESSAGES: i32 =
    ApiMethodId::ApiMessagesSendscheduledmessages as i32;
const API_METHOD_MESSAGES_DELETESCHEDULEDMESSAGES: i32 =
    ApiMethodId::ApiMessagesDeletescheduledmessages as i32;
const API_METHOD_MESSAGES_TOGGLENOFORWARDS: i32 = ApiMethodId::ApiMessagesTogglenoforwards as i32;
const API_METHOD_MESSAGES_SETDEFAULTHISTORYTTL: i32 =
    ApiMethodId::ApiMessagesSetdefaulthistoryttl as i32;
const API_METHOD_MESSAGES_REORDERQUICKREPLIES: i32 =
    ApiMethodId::ApiMessagesReorderquickreplies as i32;
const API_METHOD_MESSAGES_CHECKQUICKREPLYSHORTCUT: i32 =
    ApiMethodId::ApiMessagesCheckquickreplyshortcut as i32;
const API_METHOD_MESSAGES_EDITQUICKREPLYSHORTCUT: i32 =
    ApiMethodId::ApiMessagesEditquickreplyshortcut as i32;
const API_METHOD_MESSAGES_DELETEQUICKREPLYSHORTCUT: i32 =
    ApiMethodId::ApiMessagesDeletequickreplyshortcut as i32;
const API_METHOD_MESSAGES_SENDQUICKREPLYMESSAGES: i32 =
    ApiMethodId::ApiMessagesSendquickreplymessages as i32;
const API_METHOD_MESSAGES_DELETEQUICKREPLYMESSAGES: i32 =
    ApiMethodId::ApiMessagesDeletequickreplymessages as i32;
const API_METHOD_MESSAGES_TOGGLEPAIDREACTIONPRIVACY: i32 =
    ApiMethodId::ApiMessagesTogglepaidreactionprivacy as i32;
const API_METHOD_MESSAGES_REQUESTURLAUTH: i32 = ApiMethodId::ApiMessagesRequesturlauth as i32;
const API_METHOD_MESSAGES_ACCEPTURLAUTH: i32 = ApiMethodId::ApiMessagesAccepturlauth as i32;
const API_METHOD_MESSAGES_REQUESTWEBVIEW: i32 = ApiMethodId::ApiMessagesRequestwebview as i32;
const API_METHOD_MESSAGES_PROLONGWEBVIEW: i32 = ApiMethodId::ApiMessagesProlongwebview as i32;
const API_METHOD_MESSAGES_REQUESTSIMPLEWEBVIEW: i32 =
    ApiMethodId::ApiMessagesRequestsimplewebview as i32;
const API_METHOD_MESSAGES_SENDWEBVIEWRESULTMESSAGE: i32 =
    ApiMethodId::ApiMessagesSendwebviewresultmessage as i32;
const API_METHOD_MESSAGES_SENDWEBVIEWDATA: i32 = ApiMethodId::ApiMessagesSendwebviewdata as i32;
const API_METHOD_MESSAGES_REQUESTAPPWEBVIEW: i32 = ApiMethodId::ApiMessagesRequestappwebview as i32;
const API_METHOD_MESSAGES_REQUESTMAINWEBVIEW: i32 =
    ApiMethodId::ApiMessagesRequestmainwebview as i32;
const API_METHOD_MESSAGES_VIEWSPONSOREDMESSAGE: i32 =
    ApiMethodId::ApiMessagesViewsponsoredmessage as i32;
const API_METHOD_MESSAGES_CLICKSPONSOREDMESSAGE: i32 =
    ApiMethodId::ApiMessagesClicksponsoredmessage as i32;
const API_METHOD_MESSAGES_REPORTSPONSOREDMESSAGE: i32 =
    ApiMethodId::ApiMessagesReportsponsoredmessage as i32;
const API_METHOD_MESSAGES_SAVEGIF: i32 = ApiMethodId::ApiMessagesSavegif as i32;
const API_METHOD_MESSAGES_TOGGLESTICKERSETS: i32 = ApiMethodId::ApiMessagesTogglestickersets as i32;
const API_METHOD_MESSAGES_SETDEFAULTREACTION: i32 =
    ApiMethodId::ApiMessagesSetdefaultreaction as i32;
const API_METHOD_MESSAGES_TRANSLATETEXT: i32 = ApiMethodId::ApiMessagesTranslatetext as i32;
const API_METHOD_MESSAGES_TOGGLEBOTINATTACHMENU: i32 =
    ApiMethodId::ApiMessagesTogglebotinattachmenu as i32;
const API_METHOD_MESSAGES_TRANSCRIBEAUDIO: i32 = ApiMethodId::ApiMessagesTranscribeaudio as i32;
const API_METHOD_MESSAGES_RATETRANSCRIBEDAUDIO: i32 =
    ApiMethodId::ApiMessagesRatetranscribedaudio as i32;
const API_METHOD_MESSAGES_TOGGLEPEERTRANSLATIONS: i32 =
    ApiMethodId::ApiMessagesTogglepeertranslations as i32;
const API_METHOD_MESSAGES_UPDATESAVEDREACTIONTAG: i32 =
    ApiMethodId::ApiMessagesUpdatesavedreactiontag as i32;
const API_METHOD_MESSAGES_SAVEPREPAREDINLINEMESSAGE: i32 =
    ApiMethodId::ApiMessagesSavepreparedinlinemessage as i32;
const API_METHOD_MESSAGES_SEARCHSTICKERS: i32 = ApiMethodId::ApiMessagesSearchstickers as i32;
const API_METHOD_MESSAGES_DELETEEXPORTEDCHATINVITE: i32 =
    ApiMethodId::ApiMessagesDeleteexportedchatinvite as i32;
const API_METHOD_MESSAGES_DELETEREVOKEDEXPORTEDCHATINVITES: i32 =
    ApiMethodId::ApiMessagesDeleterevokedexportedchatinvites as i32;
const API_METHOD_MESSAGES_EDITEXPORTEDCHATINVITE: i32 =
    ApiMethodId::ApiMessagesEditexportedchatinvite as i32;
const API_METHOD_MESSAGES_EDITFACTCHECK: i32 = ApiMethodId::ApiMessagesEditfactcheck as i32;
const API_METHOD_MESSAGES_DELETEFACTCHECK: i32 = ApiMethodId::ApiMessagesDeletefactcheck as i32;
const API_METHOD_MESSAGES_REPORTMESSAGESDELIVERY: i32 =
    ApiMethodId::ApiMessagesReportmessagesdelivery as i32;
const API_METHOD_MESSAGES_REPORTSPAM: i32 = ApiMethodId::ApiMessagesReportspam as i32;
const API_METHOD_MESSAGES_REPORTREACTION: i32 = ApiMethodId::ApiMessagesReportreaction as i32;
const API_METHOD_MESSAGES_SENDVOTE: i32 = ApiMethodId::ApiMessagesSendvote as i32;
const API_METHOD_MESSAGES_SENDPAIDREACTION: i32 = ApiMethodId::ApiMessagesSendpaidreaction as i32;
const API_METHOD_MESSAGES_SETHISTORYTTL: i32 = ApiMethodId::ApiMessagesSethistoryttl as i32;
const API_METHOD_MESSAGES_SETCHATTHEME: i32 = ApiMethodId::ApiMessagesSetchattheme as i32;
const API_METHOD_MESSAGES_SETCHATWALLPAPER: i32 = ApiMethodId::ApiMessagesSetchatwallpaper as i32;
const API_METHOD_MESSAGES_SENDBOTREQUESTEDPEER: i32 =
    ApiMethodId::ApiMessagesSendbotrequestedpeer as i32;
const API_METHOD_MESSAGES_SAVEDRAFT: i32 = ApiMethodId::ApiMessagesSavedraft as i32;
const API_METHOD_MESSAGES_SEARCH: i32 = ApiMethodId::ApiMessagesSearch as i32;
const API_METHOD_MESSAGES_SEARCHEMOJISTICKERSETS: i32 =
    ApiMethodId::ApiMessagesSearchemojistickersets as i32;
const API_METHOD_MESSAGES_SENDINLINEBOTRESULT: i32 =
    ApiMethodId::ApiMessagesSendinlinebotresult as i32;
const API_METHOD_MESSAGES_SETINLINEBOTRESULTS: i32 =
    ApiMethodId::ApiMessagesSetinlinebotresults as i32;
const API_METHOD_MESSAGES_SETBOTCALLBACKANSWER: i32 =
    ApiMethodId::ApiMessagesSetbotcallbackanswer as i32;
const API_METHOD_MESSAGES_SETBOTPRECHECKOUTRESULTS: i32 =
    ApiMethodId::ApiMessagesSetbotprecheckoutresults as i32;
const API_METHOD_MESSAGES_SETBOTSHIPPINGRESULTS: i32 =
    ApiMethodId::ApiMessagesSetbotshippingresults as i32;
const API_METHOD_MESSAGES_SENDSCREENSHOTNOTIFICATION: i32 =
    ApiMethodId::ApiMessagesSendscreenshotnotification as i32;
const API_METHOD_MESSAGES_TOGGLESUGGESTEDPOSTAPPROVAL: i32 =
    ApiMethodId::ApiMessagesTogglesuggestedpostapproval as i32;
const API_METHOD_MESSAGES_TOGGLETODOCOMPLETED: i32 =
    ApiMethodId::ApiMessagesToggletodocompleted as i32;
const API_METHOD_MESSAGES_UPLOADMEDIA: i32 = ApiMethodId::ApiMessagesUploadmedia as i32;
const API_METHOD_MESSAGES_STARTBOT: i32 = ApiMethodId::ApiMessagesStartbot as i32;
const API_METHOD_MESSAGES_APPENDTODOLIST: i32 = ApiMethodId::ApiMessagesAppendtodolist as i32;
const API_METHOD_MESSAGES_CHECKCHATINVITE: i32 = ApiMethodId::ApiMessagesCheckchatinvite as i32;
const API_METHOD_MESSAGES_CHECKHISTORYIMPORT: i32 =
    ApiMethodId::ApiMessagesCheckhistoryimport as i32;
const API_METHOD_MESSAGES_CHECKHISTORYIMPORTPEER: i32 =
    ApiMethodId::ApiMessagesCheckhistoryimportpeer as i32;
const API_METHOD_MESSAGES_DELETEHISTORY: i32 = ApiMethodId::ApiMessagesDeletehistory as i32;
const API_METHOD_MESSAGES_DELETEPHONECALLHISTORY: i32 =
    ApiMethodId::ApiMessagesDeletephonecallhistory as i32;
const API_METHOD_MESSAGES_DELETESAVEDHISTORY: i32 =
    ApiMethodId::ApiMessagesDeletesavedhistory as i32;
const API_METHOD_MESSAGES_EDITCHATPHOTO: i32 = ApiMethodId::ApiMessagesEditchatphoto as i32;
const API_METHOD_MESSAGES_EXPORTCHATINVITE: i32 = ApiMethodId::ApiMessagesExportchatinvite as i32;
const API_METHOD_MESSAGES_IMPORTCHATINVITE: i32 = ApiMethodId::ApiMessagesImportchatinvite as i32;
const API_METHOD_MESSAGES_INITHISTORYIMPORT: i32 = ApiMethodId::ApiMessagesInithistoryimport as i32;
const API_METHOD_MESSAGES_INSTALLSTICKERSET: i32 = ApiMethodId::ApiMessagesInstallstickerset as i32;
const API_METHOD_MESSAGES_MIGRATECHAT: i32 = ApiMethodId::ApiMessagesMigratechat as i32;
const API_METHOD_MESSAGES_READSAVEDHISTORY: i32 = ApiMethodId::ApiMessagesReadsavedhistory as i32;
const API_METHOD_MESSAGES_REORDERSTICKERSETS: i32 =
    ApiMethodId::ApiMessagesReorderstickersets as i32;
const API_METHOD_MESSAGES_SETGAMESCORE: i32 = ApiMethodId::ApiMessagesSetgamescore as i32;
const API_METHOD_MESSAGES_SETINLINEGAMESCORE: i32 =
    ApiMethodId::ApiMessagesSetinlinegamescore as i32;
const API_METHOD_MESSAGES_STARTHISTORYIMPORT: i32 =
    ApiMethodId::ApiMessagesStarthistoryimport as i32;
const API_METHOD_MESSAGES_UNINSTALLSTICKERSET: i32 =
    ApiMethodId::ApiMessagesUninstallstickerset as i32;
const API_METHOD_MESSAGES_UPLOADIMPORTEDMEDIA: i32 =
    ApiMethodId::ApiMessagesUploadimportedmedia as i32;
const API_METHOD_MESSAGES_ACCEPTENCRYPTION: i32 = ApiMethodId::ApiMessagesAcceptencryption as i32;
const API_METHOD_MESSAGES_DISCARDENCRYPTION: i32 = ApiMethodId::ApiMessagesDiscardencryption as i32;
const API_METHOD_MESSAGES_EDITCHATDEFAULTBANNEDRIGHTS: i32 =
    ApiMethodId::ApiMessagesEditchatdefaultbannedrights as i32;
const API_METHOD_MESSAGES_EDITINLINEBOTMESSAGE: i32 =
    ApiMethodId::ApiMessagesEditinlinebotmessage as i32;
const API_METHOD_MESSAGES_FAVESTICKER: i32 = ApiMethodId::ApiMessagesFavesticker as i32;
const API_METHOD_MESSAGES_READENCRYPTEDHISTORY: i32 =
    ApiMethodId::ApiMessagesReadencryptedhistory as i32;
const API_METHOD_MESSAGES_RECEIVEDQUEUE: i32 = ApiMethodId::ApiMessagesReceivedqueue as i32;
const API_METHOD_MESSAGES_REORDERPINNEDFORUMTOPICS: i32 =
    ApiMethodId::ApiMessagesReorderpinnedforumtopics as i32;
const API_METHOD_MESSAGES_REPORT: i32 = ApiMethodId::ApiMessagesReport as i32;
const API_METHOD_MESSAGES_REPORTENCRYPTEDSPAM: i32 =
    ApiMethodId::ApiMessagesReportencryptedspam as i32;
const API_METHOD_MESSAGES_REQUESTENCRYPTION: i32 = ApiMethodId::ApiMessagesRequestencryption as i32;
const API_METHOD_MESSAGES_SENDENCRYPTED: i32 = ApiMethodId::ApiMessagesSendencrypted as i32;
const API_METHOD_MESSAGES_SENDENCRYPTEDFILE: i32 = ApiMethodId::ApiMessagesSendencryptedfile as i32;
const API_METHOD_MESSAGES_SENDENCRYPTEDSERVICE: i32 =
    ApiMethodId::ApiMessagesSendencryptedservice as i32;
const API_METHOD_MESSAGES_SETENCRYPTEDTYPING: i32 =
    ApiMethodId::ApiMessagesSetencryptedtyping as i32;
const API_METHOD_MESSAGES_GETEMOJIKEYWORDS: i32 = ApiMethodId::ApiMessagesGetemojikeywords as i32;
const API_METHOD_MESSAGES_GETEMOJIKEYWORDSDIFFERENCE: i32 =
    ApiMethodId::ApiMessagesGetemojikeywordsdifference as i32;
const API_METHOD_MESSAGES_GETEMOJIKEYWORDSLANGUAGES: i32 =
    ApiMethodId::ApiMessagesGetemojikeywordslanguages as i32;
const API_METHOD_MESSAGES_GETEMOJIURL: i32 = ApiMethodId::ApiMessagesGetemojiurl as i32;
const API_METHOD_MESSAGES_GETPOLLVOTES: i32 = ApiMethodId::ApiMessagesGetpollvotes as i32;
const API_METHOD_MESSAGES_GETHISTORY: i32 = ApiMethodId::ApiMessagesGethistory as i32;
const API_METHOD_MESSAGES_GETREPLIES: i32 = ApiMethodId::ApiMessagesGetreplies as i32;
const API_METHOD_MESSAGES_GETUNREADMENTIONS: i32 = ApiMethodId::ApiMessagesGetunreadmentions as i32;
const API_METHOD_MESSAGES_GETRECENTLOCATIONS: i32 =
    ApiMethodId::ApiMessagesGetrecentlocations as i32;
const API_METHOD_MESSAGES_GETPEERSETTINGS: i32 = ApiMethodId::ApiMessagesGetpeersettings as i32;
const API_METHOD_MESSAGES_GETPEERDIALOGS: i32 = ApiMethodId::ApiMessagesGetpeerdialogs as i32;
const API_METHOD_MESSAGES_GETDIALOGFILTERS: i32 = ApiMethodId::ApiMessagesGetdialogfilters as i32;
const API_METHOD_MESSAGES_GETSUGGESTEDDIALOGFILTERS: i32 =
    ApiMethodId::ApiMessagesGetsuggesteddialogfilters as i32;
const API_METHOD_MESSAGES_UPDATEDIALOGFILTER: i32 =
    ApiMethodId::ApiMessagesUpdatedialogfilter as i32;
const API_METHOD_MESSAGES_UPDATEDIALOGFILTERSORDER: i32 =
    ApiMethodId::ApiMessagesUpdatedialogfiltersorder as i32;
const API_METHOD_MESSAGES_MARKDIALOGUNREAD: i32 = ApiMethodId::ApiMessagesMarkdialogunread as i32;
const API_METHOD_MESSAGES_GETDIALOGUNREADMARKS: i32 =
    ApiMethodId::ApiMessagesGetdialogunreadmarks as i32;
const API_METHOD_MESSAGES_TOGGLEDIALOGFILTERTAGS: i32 =
    ApiMethodId::ApiMessagesToggledialogfiltertags as i32;
const API_METHOD_MESSAGES_GETSAVEDDIALOGS: i32 = ApiMethodId::ApiMessagesGetsaveddialogs as i32;
const API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID: i32 =
    ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32;
const API_METHOD_MESSAGES_GETPINNEDSAVEDDIALOGS: i32 =
    ApiMethodId::ApiMessagesGetpinnedsaveddialogs as i32;
const API_METHOD_MESSAGES_TOGGLESAVEDDIALOGPIN: i32 =
    ApiMethodId::ApiMessagesTogglesaveddialogpin as i32;
const API_METHOD_MESSAGES_REORDERPINNEDSAVEDDIALOGS: i32 =
    ApiMethodId::ApiMessagesReorderpinnedsaveddialogs as i32;
const API_METHOD_MESSAGES_GETFEATUREDSTICKERS: i32 =
    ApiMethodId::ApiMessagesGetfeaturedstickers as i32;
const API_METHOD_MESSAGES_GETOLDFEATUREDSTICKERS: i32 =
    ApiMethodId::ApiMessagesGetoldfeaturedstickers as i32;
const API_METHOD_MESSAGES_GETARCHIVEDSTICKERS: i32 =
    ApiMethodId::ApiMessagesGetarchivedstickers as i32;
const API_METHOD_MESSAGES_GETALLSTICKERS: i32 = ApiMethodId::ApiMessagesGetallstickers as i32;
const API_METHOD_MESSAGES_GETSTICKERSET: i32 = ApiMethodId::ApiMessagesGetstickerset as i32;
const API_METHOD_MESSAGES_READFEATUREDSTICKERS: i32 =
    ApiMethodId::ApiMessagesReadfeaturedstickers as i32;
const API_METHOD_MESSAGES_GETMASKSTICKERS: i32 = ApiMethodId::ApiMessagesGetmaskstickers as i32;
const API_METHOD_MESSAGES_GETCUSTOMEMOJIDOCUMENTS: i32 =
    ApiMethodId::ApiMessagesGetcustomemojidocuments as i32;
const API_METHOD_MESSAGES_GETEMOJISTICKERS: i32 = ApiMethodId::ApiMessagesGetemojistickers as i32;
const API_METHOD_MESSAGES_GETFEATUREDEMOJISTICKERS: i32 =
    ApiMethodId::ApiMessagesGetfeaturedemojistickers as i32;
const API_METHOD_MESSAGES_GETTOPREACTIONS: i32 = ApiMethodId::ApiMessagesGettopreactions as i32;
const API_METHOD_MESSAGES_GETRECENTREACTIONS: i32 =
    ApiMethodId::ApiMessagesGetrecentreactions as i32;
const API_METHOD_MESSAGES_GETEMOJIGROUPS: i32 = ApiMethodId::ApiMessagesGetemojigroups as i32;
const API_METHOD_MESSAGES_GETEMOJISTATUSGROUPS: i32 =
    ApiMethodId::ApiMessagesGetemojistatusgroups as i32;
const API_METHOD_MESSAGES_GETEMOJIPROFILEPHOTOGROUPS: i32 =
    ApiMethodId::ApiMessagesGetemojiprofilephotogroups as i32;
const API_METHOD_MESSAGES_SEARCHCUSTOMEMOJI: i32 = ApiMethodId::ApiMessagesSearchcustomemoji as i32;
const API_METHOD_MESSAGES_GETDEFAULTTAGREACTIONS: i32 =
    ApiMethodId::ApiMessagesGetdefaulttagreactions as i32;
const API_METHOD_MESSAGES_GETRECENTSTICKERS: i32 = ApiMethodId::ApiMessagesGetrecentstickers as i32;
const API_METHOD_MESSAGES_GETSAVEDGIFS: i32 = ApiMethodId::ApiMessagesGetsavedgifs as i32;
const API_METHOD_MESSAGES_GETFAVEDSTICKERS: i32 = ApiMethodId::ApiMessagesGetfavedstickers as i32;
const API_METHOD_MESSAGES_SAVERECENTSTICKER: i32 = ApiMethodId::ApiMessagesSaverecentsticker as i32;
const API_METHOD_MESSAGES_GETATTACHEDSTICKERS: i32 =
    ApiMethodId::ApiMessagesGetattachedstickers as i32;
const API_METHOD_MESSAGES_UPLOADENCRYPTEDFILE: i32 =
    ApiMethodId::ApiMessagesUploadencryptedfile as i32;
const API_METHOD_MESSAGES_SEARCHSTICKERSETS: i32 = ApiMethodId::ApiMessagesSearchstickersets as i32;
const API_METHOD_MESSAGES_CLEARALLDRAFTS: i32 = ApiMethodId::ApiMessagesClearalldrafts as i32;
const API_METHOD_MESSAGES_CLEARRECENTSTICKERS: i32 =
    ApiMethodId::ApiMessagesClearrecentstickers as i32;
const API_METHOD_MESSAGES_CLEARRECENTREACTIONS: i32 =
    ApiMethodId::ApiMessagesClearrecentreactions as i32;
const API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE: i32 =
    ApiMethodId::ApiMessagesGetdiscussionmessage as i32;
const API_METHOD_MESSAGES_READMENTIONS: i32 = ApiMethodId::ApiMessagesReadmentions as i32;
const API_METHOD_MESSAGES_READDISCUSSION: i32 = ApiMethodId::ApiMessagesReaddiscussion as i32;
const API_METHOD_MESSAGES_SENDMULTIMEDIA: i32 = ApiMethodId::ApiMessagesSendmultimedia as i32;
const API_METHOD_MESSAGES_GETFULLCHAT: i32 = ApiMethodId::ApiMessagesGetfullchat as i32;
const API_METHOD_MESSAGES_SETTYPING: i32 = ApiMethodId::ApiMessagesSettyping as i32;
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
const UK_METHOD_CHANNELS_CREATECHANNEL: i32 = ApiMethodId::ApiChannelsCreatechannel as i32;
const UK_METHOD_CHANNELS_GETCHANNELS: i32 = ApiMethodId::ApiChannelsGetchannels as i32;
const UK_METHOD_CHANNELS_GETFULLCHANNEL: i32 = ApiMethodId::ApiChannelsGetfullchannel as i32;
const UK_METHOD_CHANNELS_GETMESSAGES: i32 = ApiMethodId::ApiChannelsGetmessages as i32;
const UK_METHOD_CHANNELS_GETPARTICIPANTS: i32 = ApiMethodId::ApiChannelsGetparticipants as i32;
const UK_METHOD_CHANNELS_GETPARTICIPANT: i32 = ApiMethodId::ApiChannelsGetparticipant as i32;
const UK_METHOD_CHANNELS_SEARCHPOSTS: i32 = ApiMethodId::ApiChannelsSearchposts as i32;
const UK_METHOD_CHANNELS_CHECKUSERNAME: i32 = ApiMethodId::ApiChannelsCheckusername as i32;
const UK_METHOD_CHANNELS_EXPORTMESSAGELINK: i32 = ApiMethodId::ApiChannelsExportmessagelink as i32;
const UK_METHOD_CHANNELS_GETSENDAS: i32 = ApiMethodId::ApiChannelsGetsendas as i32;
const UK_METHOD_CHANNELS_GETMESSAGEAUTHOR: i32 = ApiMethodId::ApiChannelsGetmessageauthor as i32;
const UK_METHOD_CHANNELS_CHECKSEARCHPOSTSFLOOD: i32 =
    ApiMethodId::ApiChannelsChecksearchpostsflood as i32;
const UK_METHOD_CHANNELS_UPDATEUSERNAME: i32 = ApiMethodId::ApiChannelsUpdateusername as i32;
const UK_METHOD_CHANNELS_TOGGLESIGNATURES: i32 = ApiMethodId::ApiChannelsTogglesignatures as i32;
const UK_METHOD_CHANNELS_TOGGLEPREHISTORYHIDDEN: i32 =
    ApiMethodId::ApiChannelsToggleprehistoryhidden as i32;
const UK_METHOD_CHANNELS_TOGGLEJOINTOSEND: i32 = ApiMethodId::ApiChannelsTogglejointosend as i32;
const UK_METHOD_CHANNELS_REORDERUSERNAMES: i32 = ApiMethodId::ApiChannelsReorderusernames as i32;
const UK_METHOD_CHANNELS_TOGGLEUSERNAME: i32 = ApiMethodId::ApiChannelsToggleusername as i32;
const UK_METHOD_CHANNELS_DEACTIVATEALLUSERNAMES: i32 =
    ApiMethodId::ApiChannelsDeactivateallusernames as i32;
const UK_METHOD_CHANNELS_TOGGLEPARTICIPANTSHIDDEN: i32 =
    ApiMethodId::ApiChannelsToggleparticipantshidden as i32;
const UK_METHOD_CHANNELS_TOGGLEVIEWFORUMASMESSAGES: i32 =
    ApiMethodId::ApiChannelsToggleviewforumasmessages as i32;
const UK_METHOD_CHANNELS_TOGGLEAUTOTRANSLATION: i32 =
    ApiMethodId::ApiChannelsToggleautotranslation as i32;
const UK_METHOD_CHANNELS_GETADMINEDPUBLICCHANNELS: i32 =
    ApiMethodId::ApiChannelsGetadminedpublicchannels as i32;
const UK_METHOD_CHANNELS_GETCHANNELRECOMMENDATIONS: i32 =
    ApiMethodId::ApiChannelsGetchannelrecommendations as i32;
const UK_METHOD_CHANNELS_GETGROUPSFORDISCUSSION: i32 =
    ApiMethodId::ApiChannelsGetgroupsfordiscussion as i32;
const UK_METHOD_CHANNELS_GETINACTIVECHANNELS: i32 =
    ApiMethodId::ApiChannelsGetinactivechannels as i32;
const UK_METHOD_CHANNELS_GETLEFTCHANNELS: i32 = ApiMethodId::ApiChannelsGetleftchannels as i32;
const UK_METHOD_CHANNELS_SETEMOJISTICKERS: i32 = ApiMethodId::ApiChannelsSetemojistickers as i32;
const UK_METHOD_CHANNELS_UPDATECOLOR: i32 = ApiMethodId::ApiChannelsUpdatecolor as i32;
const UK_METHOD_CHANNELS_UPDATEEMOJISTATUS: i32 = ApiMethodId::ApiChannelsUpdateemojistatus as i32;
const UK_METHOD_CHANNELS_SETBOOSTSTOUNBLOCKRESTRICTIONS: i32 =
    ApiMethodId::ApiChannelsSetbooststounblockrestrictions as i32;
const UK_METHOD_CHANNELS_RESTRICTSPONSOREDMESSAGES: i32 =
    ApiMethodId::ApiChannelsRestrictsponsoredmessages as i32;
const UK_METHOD_CHANNELS_UPDATEPAIDMESSAGESPRICE: i32 =
    ApiMethodId::ApiChannelsUpdatepaidmessagesprice as i32;
const UK_METHOD_CHANNELS_SETMAINPROFILETAB: i32 = ApiMethodId::ApiChannelsSetmainprofiletab as i32;
const UK_METHOD_CHANNELS_CONVERTTOGIGAGROUP: i32 =
    ApiMethodId::ApiChannelsConverttogigagroup as i32;
const UK_METHOD_CHANNELS_DELETEHISTORY: i32 = ApiMethodId::ApiChannelsDeletehistory as i32;
const UK_METHOD_CHANNELS_DELETEPARTICIPANTHISTORY: i32 =
    ApiMethodId::ApiChannelsDeleteparticipanthistory as i32;
const UK_METHOD_CHANNELS_EDITCREATOR: i32 = ApiMethodId::ApiChannelsEditcreator as i32;
const UK_METHOD_CHANNELS_EDITLOCATION: i32 = ApiMethodId::ApiChannelsEditlocation as i32;
const UK_METHOD_CHANNELS_EDITPHOTO: i32 = ApiMethodId::ApiChannelsEditphoto as i32;
const UK_METHOD_CHANNELS_GETADMINLOG: i32 = ApiMethodId::ApiChannelsGetadminlog as i32;
const UK_METHOD_CHANNELS_SETDISCUSSIONGROUP: i32 =
    ApiMethodId::ApiChannelsSetdiscussiongroup as i32;
const UK_METHOD_CHANNELS_TOGGLEANTISPAM: i32 = ApiMethodId::ApiChannelsToggleantispam as i32;
const UK_METHOD_CHANNELS_REPORTSPAM: i32 = ApiMethodId::ApiChannelsReportspam as i32;
const UK_METHOD_CHANNELS_REPORTANTISPAMFALSEPOSITIVE: i32 =
    ApiMethodId::ApiChannelsReportantispamfalsepositive as i32;
const API_METHOD_CHAT_CREATE: i32 = ApiMethodId::ApiChatCreate as i32;
#[allow(dead_code)]
const API_METHOD_CHAT_GET_LIST: i32 = ApiMethodId::ApiChatGetList as i32;
#[allow(dead_code)]
const API_METHOD_CHAT_DELETE: i32 = ApiMethodId::ApiChatDelete as i32;
#[allow(dead_code)]
const API_METHOD_CHAT_UPDATE_SETTINGS: i32 = ApiMethodId::ApiChatUpdateSettings as i32;
const UK_METHOD_CHATLISTS_EXPORTCHATLISTINVITE: i32 =
    ApiMethodId::ApiChatlistsExportchatlistinvite as i32;
const UK_METHOD_CHATLISTS_DELETEEXPORTEDINVITE: i32 =
    ApiMethodId::ApiChatlistsDeleteexportedinvite as i32;
const UK_METHOD_CHATLISTS_EDITEXPORTEDINVITE: i32 =
    ApiMethodId::ApiChatlistsEditexportedinvite as i32;
const UK_METHOD_CHATLISTS_GETEXPORTEDINVITES: i32 =
    ApiMethodId::ApiChatlistsGetexportedinvites as i32;
const UK_METHOD_CHATLISTS_CHECKCHATLISTINVITE: i32 =
    ApiMethodId::ApiChatlistsCheckchatlistinvite as i32;
const UK_METHOD_CHATLISTS_JOINCHATLISTINVITE: i32 =
    ApiMethodId::ApiChatlistsJoinchatlistinvite as i32;
const UK_METHOD_CHATLISTS_GETCHATLISTUPDATES: i32 =
    ApiMethodId::ApiChatlistsGetchatlistupdates as i32;
const UK_METHOD_CHATLISTS_JOINCHATLISTUPDATES: i32 =
    ApiMethodId::ApiChatlistsJoinchatlistupdates as i32;
const UK_METHOD_CHATLISTS_HIDECHATLISTUPDATES: i32 =
    ApiMethodId::ApiChatlistsHidechatlistupdates as i32;
const UK_METHOD_CHATLISTS_GETLEAVECHATLISTSUGGESTIONS: i32 =
    ApiMethodId::ApiChatlistsGetleavechatlistsuggestions as i32;
const UK_METHOD_CHATLISTS_LEAVECHATLIST: i32 = ApiMethodId::ApiChatlistsLeavechatlist as i32;
const UK_METHOD_ACCOUNT_UPDATENOTIFYSETTINGS: i32 =
    ApiMethodId::ApiAccountUpdatenotifysettings as i32;
const UK_METHOD_ACCOUNT_GETNOTIFYSETTINGS: i32 = ApiMethodId::ApiAccountGetnotifysettings as i32;
const UK_METHOD_ACCOUNT_RESETNOTIFYSETTINGS: i32 =
    ApiMethodId::ApiAccountResetnotifysettings as i32;
const UK_METHOD_ACCOUNT_UPDATEPROFILE: i32 = ApiMethodId::ApiAccountUpdateprofile as i32;
const UK_METHOD_ACCOUNT_UPDATESTATUS: i32 = ApiMethodId::ApiAccountUpdatestatus as i32;
const UK_METHOD_USERS_GETUSERS: i32 = ApiMethodId::ApiUsersGetusers as i32;
const UK_METHOD_USERS_GETFULLUSER: i32 = ApiMethodId::ApiUsersGetfulluser as i32;
const UK_METHOD_USERS_SETSECUREVALUEERRORS: i32 = ApiMethodId::ApiUsersSetsecurevalueerrors as i32;
const UK_METHOD_USERS_GETREQUIREMENTSTOCONTACT: i32 =
    ApiMethodId::ApiUsersGetrequirementstocontact as i32;
const UK_METHOD_USERS_GETSAVEDMUSIC: i32 = ApiMethodId::ApiUsersGetsavedmusic as i32;
const UK_METHOD_USERS_GETSAVEDMUSICBYID: i32 = ApiMethodId::ApiUsersGetsavedmusicbyid as i32;
const UK_METHOD_USERS_SUGGESTBIRTHDAY: i32 = ApiMethodId::ApiUsersSuggestbirthday as i32;
const UK_METHOD_UPDATES_GETSTATE: i32 = ApiMethodId::ApiUpdatesGetstate as i32;
const UK_METHOD_UPDATES_GETDIFFERENCE: i32 = ApiMethodId::ApiUpdatesGetdifference as i32;
const UK_METHOD_UPDATES_GETCHANNELDIFFERENCE: i32 =
    ApiMethodId::ApiUpdatesGetchanneldifference as i32;
const UK_METHOD_UPLOAD_SAVEFILEPART: i32 = ApiMethodId::ApiUploadSavefilepart as i32;
const UK_METHOD_UPLOAD_GETFILE: i32 = ApiMethodId::ApiUploadGetfile as i32;
const UK_METHOD_UPLOAD_SAVEBIGFILEPART: i32 = ApiMethodId::ApiUploadSavebigfilepart as i32;
const UK_METHOD_UPLOAD_GETWEBFILE: i32 = ApiMethodId::ApiUploadGetwebfile as i32;
const UK_METHOD_UPLOAD_GETCDNFILE: i32 = ApiMethodId::ApiUploadGetcdnfile as i32;
const UK_METHOD_UPLOAD_REUPLOADCDNFILE: i32 = ApiMethodId::ApiUploadReuploadcdnfile as i32;
const UK_METHOD_UPLOAD_GETCDNFILEHASHES: i32 = ApiMethodId::ApiUploadGetcdnfilehashes as i32;
const UK_METHOD_UPLOAD_GETFILEHASHES: i32 = ApiMethodId::ApiUploadGetfilehashes as i32;
const UK_METHOD_HELP_GETCONFIG: i32 = ApiMethodId::ApiHelpGetconfig as i32;
const UK_METHOD_HELP_GETDCOPTIONS: i32 = ApiMethodId::ApiHelpGetdcoptions as i32;
const UK_METHOD_HELP_GETNEARESTDC: i32 = ApiMethodId::ApiHelpGetnearestdc as i32;
const UK_METHOD_HELP_GETAPPUPDATE: i32 = ApiMethodId::ApiHelpGetappupdate as i32;
const UK_METHOD_HELP_GETINVITETEXT: i32 = ApiMethodId::ApiHelpGetinvitetext as i32;
const UK_METHOD_HELP_GETSUPPORT: i32 = ApiMethodId::ApiHelpGetsupport as i32;
const UK_METHOD_HELP_SETBOTUPDATESSTATUS: i32 = ApiMethodId::ApiHelpSetbotupdatesstatus as i32;
const UK_METHOD_HELP_GETCDNCONFIG: i32 = ApiMethodId::ApiHelpGetcdnconfig as i32;
const UK_METHOD_HELP_GETRECENTMEURLS: i32 = ApiMethodId::ApiHelpGetrecentmeurls as i32;
const UK_METHOD_HELP_GETTERMSOFSERVICEUPDATE: i32 =
    ApiMethodId::ApiHelpGettermsofserviceupdate as i32;
const UK_METHOD_HELP_ACCEPTTERMSOFSERVICE: i32 = ApiMethodId::ApiHelpAccepttermsofservice as i32;
const UK_METHOD_HELP_GETDEEPLINKINFO: i32 = ApiMethodId::ApiHelpGetdeeplinkinfo as i32;
const UK_METHOD_HELP_GETAPPCONFIG: i32 = ApiMethodId::ApiHelpGetappconfig as i32;
const UK_METHOD_HELP_SAVEAPPLOG: i32 = ApiMethodId::ApiHelpSaveapplog as i32;
const UK_METHOD_HELP_GETPASSPORTCONFIG: i32 = ApiMethodId::ApiHelpGetpassportconfig as i32;
const UK_METHOD_HELP_GETSUPPORTNAME: i32 = ApiMethodId::ApiHelpGetsupportname as i32;
const UK_METHOD_HELP_GETUSERINFO: i32 = ApiMethodId::ApiHelpGetuserinfo as i32;
const UK_METHOD_HELP_EDITUSERINFO: i32 = ApiMethodId::ApiHelpEdituserinfo as i32;
const UK_METHOD_HELP_GETPROMODATA: i32 = ApiMethodId::ApiHelpGetpromodata as i32;
const UK_METHOD_HELP_HIDEPROMODATA: i32 = ApiMethodId::ApiHelpHidepromodata as i32;
const UK_METHOD_HELP_DISMISSSUGGESTION: i32 = ApiMethodId::ApiHelpDismisssuggestion as i32;
const UK_METHOD_HELP_GETCOUNTRIESLIST: i32 = ApiMethodId::ApiHelpGetcountrieslist as i32;
const UK_METHOD_HELP_GETPREMIUMPROMO: i32 = ApiMethodId::ApiHelpGetpremiumpromo as i32;
const UK_METHOD_HELP_GETPEERCOLORS: i32 = ApiMethodId::ApiHelpGetpeercolors as i32;
const UK_METHOD_HELP_GETPEERPROFILECOLORS: i32 = ApiMethodId::ApiHelpGetpeerprofilecolors as i32;
const UK_METHOD_HELP_GETTIMEZONESLIST: i32 = ApiMethodId::ApiHelpGettimezoneslist as i32;
const UK_METHOD_TL_AUTH_LOGOUT: i32 = ApiMethodId::ApiUkAuthLogout as i32;
const UK_METHOD_STICKERS_CREATESTICKERSET: i32 = ApiMethodId::ApiStickersCreatestickerset as i32;
const UK_METHOD_STICKERS_REMOVESTICKERFROMSET: i32 =
    ApiMethodId::ApiStickersRemovestickerfromset as i32;
const UK_METHOD_STICKERS_CHANGESTICKERPOSITION: i32 =
    ApiMethodId::ApiStickersChangestickerposition as i32;
const UK_METHOD_STICKERS_ADDSTICKERTOSET: i32 = ApiMethodId::ApiStickersAddstickertoset as i32;
const UK_METHOD_STICKERS_SETSTICKERSETTHUMB: i32 =
    ApiMethodId::ApiStickersSetstickersetthumb as i32;
const UK_METHOD_STICKERS_CHECKSHORTNAME: i32 = ApiMethodId::ApiStickersCheckshortname as i32;
const UK_METHOD_STICKERS_SUGGESTSHORTNAME: i32 = ApiMethodId::ApiStickersSuggestshortname as i32;
const UK_METHOD_STICKERS_CHANGESTICKER: i32 = ApiMethodId::ApiStickersChangesticker as i32;
const UK_METHOD_STICKERS_RENAMESTICKERSET: i32 = ApiMethodId::ApiStickersRenamestickerset as i32;
const UK_METHOD_STICKERS_DELETESTICKERSET: i32 = ApiMethodId::ApiStickersDeletestickerset as i32;
const UK_METHOD_STICKERS_REPLACESTICKER: i32 = ApiMethodId::ApiStickersReplacesticker as i32;
const UK_METHOD_LANGPACK_GETLANGPACK: i32 = ApiMethodId::ApiLangpackGetlangpack as i32;
const UK_METHOD_LANGPACK_GETSTRINGS: i32 = ApiMethodId::ApiLangpackGetstrings as i32;
const UK_METHOD_LANGPACK_GETDIFFERENCE: i32 = ApiMethodId::ApiLangpackGetdifference as i32;
const UK_METHOD_LANGPACK_GETLANGUAGES: i32 = ApiMethodId::ApiLangpackGetlanguages as i32;
const UK_METHOD_LANGPACK_GETLANGUAGE: i32 = ApiMethodId::ApiLangpackGetlanguage as i32;
const UK_METHOD_FOLDERS_EDITPEERFOLDERS: i32 = ApiMethodId::ApiFoldersEditpeerfolders as i32;
const UK_METHOD_INITCONNECTION: i32 = ApiMethodId::ApiInitconnection as i32;
#[allow(dead_code)]
const UK_METHOD_UNKNOWN: i32 = ApiMethodId::ApiMethodUnknown as i32;
const API_METHOD_FEED_BIND_MESSAGE: i32 = ApiMethodId::ApiFeedBindMessage as i32;
const API_METHOD_FEED_GET_MESSAGE_REF: i32 = ApiMethodId::ApiFeedGetMessageRef as i32;
const API_METHOD_FEED_GET_INTERACTION: i32 = ApiMethodId::ApiFeedGetInteraction as i32;
const API_METHOD_FEED_SET_FAVORITE: i32 = ApiMethodId::ApiFeedSetFavorite as i32;
const UK_METHOD_ACCOUNT_CHECKUSERNAME: i32 = ApiMethodId::ApiAccountCheckusername as i32;
const UK_METHOD_ACCOUNT_UPDATEUSERNAME: i32 = ApiMethodId::ApiAccountUpdateusername as i32;
const UK_METHOD_ACCOUNT_GETPRIVACY: i32 = ApiMethodId::ApiAccountGetprivacy as i32;
const UK_METHOD_ACCOUNT_SETPRIVACY: i32 = ApiMethodId::ApiAccountSetprivacy as i32;
const UK_METHOD_ACCOUNT_DELETEACCOUNT: i32 = ApiMethodId::ApiAccountDeleteaccount as i32;
const UK_METHOD_ACCOUNT_SENDCHANGEPHONECODE: i32 =
    ApiMethodId::ApiAccountSendchangephonecode as i32;
const UK_METHOD_ACCOUNT_CHANGEPHONE: i32 = ApiMethodId::ApiAccountChangephone as i32;
const UK_METHOD_ACCOUNT_GETAUTHORIZATIONS: i32 = ApiMethodId::ApiAccountGetauthorizations as i32;
const UK_METHOD_ACCOUNT_RESETAUTHORIZATION: i32 = ApiMethodId::ApiAccountResetauthorization as i32;
const UK_METHOD_ACCOUNT_GETPASSWORD: i32 = ApiMethodId::ApiAccountGetpassword as i32;
const UK_METHOD_ACCOUNT_GETPASSWORDSETTINGS: i32 =
    ApiMethodId::ApiAccountGetpasswordsettings as i32;
const UK_METHOD_ACCOUNT_UPDATEPASSWORDSETTINGS: i32 =
    ApiMethodId::ApiAccountUpdatepasswordsettings as i32;
const UK_METHOD_ACCOUNT_SENDCONFIRMPHONECODE: i32 =
    ApiMethodId::ApiAccountSendconfirmphonecode as i32;
const UK_METHOD_ACCOUNT_CONFIRMPHONE: i32 = ApiMethodId::ApiAccountConfirmphone as i32;
const UK_METHOD_ACCOUNT_GETTMPPASSWORD: i32 = ApiMethodId::ApiAccountGettmppassword as i32;
const UK_METHOD_ACCOUNT_SENDVERIFYPHONECODE: i32 =
    ApiMethodId::ApiAccountSendverifyphonecode as i32;
const UK_METHOD_ACCOUNT_VERIFYPHONE: i32 = ApiMethodId::ApiAccountVerifyphone as i32;
const UK_METHOD_ACCOUNT_SENDVERIFYEMAILCODE: i32 =
    ApiMethodId::ApiAccountSendverifyemailcode as i32;
const UK_METHOD_ACCOUNT_VERIFYEMAIL: i32 = ApiMethodId::ApiAccountVerifyemail as i32;
const UK_METHOD_ACCOUNT_CONFIRMPASSWORDEMAIL: i32 =
    ApiMethodId::ApiAccountConfirmpasswordemail as i32;
const UK_METHOD_ACCOUNT_RESENDPASSWORDEMAIL: i32 =
    ApiMethodId::ApiAccountResendpasswordemail as i32;
const UK_METHOD_ACCOUNT_CANCELPASSWORDEMAIL: i32 =
    ApiMethodId::ApiAccountCancelpasswordemail as i32;
const UK_METHOD_ACCOUNT_GETNOTIFYEXCEPTIONS: i32 =
    ApiMethodId::ApiAccountGetnotifyexceptions as i32;
const UK_METHOD_ACCOUNT_REGISTERDEVICE: i32 = ApiMethodId::ApiAccountRegisterdevice as i32;
const UK_METHOD_ACCOUNT_UNREGISTERDEVICE: i32 = ApiMethodId::ApiAccountUnregisterdevice as i32;
const UK_METHOD_ACCOUNT_REPORTPEER: i32 = ApiMethodId::ApiAccountReportpeer as i32;
const UK_METHOD_ACCOUNT_REPORTPROFILEPHOTO: i32 = ApiMethodId::ApiAccountReportprofilephoto as i32;
const UK_METHOD_ACCOUNT_RESETPASSWORD: i32 = ApiMethodId::ApiAccountResetpassword as i32;
const UK_METHOD_ACCOUNT_DECLINEPASSWORDRESET: i32 =
    ApiMethodId::ApiAccountDeclinepasswordreset as i32;
const UK_METHOD_ACCOUNT_SETAUTHORIZATIONTTL: i32 =
    ApiMethodId::ApiAccountSetauthorizationttl as i32;
const UK_METHOD_ACCOUNT_CHANGEAUTHORIZATIONSETTINGS: i32 =
    ApiMethodId::ApiAccountChangeauthorizationsettings as i32;
const UK_METHOD_ACCOUNT_INVALIDATESIGNINCODES: i32 =
    ApiMethodId::ApiAccountInvalidatesignincodes as i32;
const UK_METHOD_ACCOUNT_GETGLOBALPRIVACYSETTINGS: i32 =
    ApiMethodId::ApiAccountGetglobalprivacysettings as i32;
const UK_METHOD_ACCOUNT_SETGLOBALPRIVACYSETTINGS: i32 =
    ApiMethodId::ApiAccountSetglobalprivacysettings as i32;
const UK_METHOD_CONTACTS_GETSTATUSES: i32 = ApiMethodId::ApiContactsGetstatuses as i32;
const UK_METHOD_CONTACTS_GETCONTACTS: i32 = ApiMethodId::ApiContactsGetcontacts as i32;
const UK_METHOD_CONTACTS_IMPORTCONTACTS: i32 = ApiMethodId::ApiContactsImportcontacts as i32;
const UK_METHOD_CONTACTS_DELETECONTACTS: i32 = ApiMethodId::ApiContactsDeletecontacts as i32;
const UK_METHOD_CONTACTS_BLOCK: i32 = ApiMethodId::ApiContactsBlock as i32;
const UK_METHOD_CONTACTS_UNBLOCK: i32 = ApiMethodId::ApiContactsUnblock as i32;
const UK_METHOD_CONTACTS_GETBLOCKED: i32 = ApiMethodId::ApiContactsGetblocked as i32;
const UK_METHOD_CONTACTS_GETCONTACTIDS: i32 = ApiMethodId::ApiContactsGetcontactids as i32;
const UK_METHOD_CONTACTS_DELETEBYPHONES: i32 = ApiMethodId::ApiContactsDeletebyphones as i32;
const UK_METHOD_CONTACTS_SEARCH: i32 = ApiMethodId::ApiContactsSearch as i32;
const UK_METHOD_CONTACTS_RESOLVEUSERNAME: i32 = ApiMethodId::ApiContactsResolveusername as i32;
const UK_METHOD_CONTACTS_GETTOPPEERS: i32 = ApiMethodId::ApiContactsGettoppeers as i32;
const UK_METHOD_CONTACTS_RESETTOPPEERRATING: i32 =
    ApiMethodId::ApiContactsResettoppeerrating as i32;
const UK_METHOD_CONTACTS_RESETSAVED: i32 = ApiMethodId::ApiContactsResetsaved as i32;
const UK_METHOD_CONTACTS_GETSAVED: i32 = ApiMethodId::ApiContactsGetsaved as i32;
const UK_METHOD_CONTACTS_TOGGLETOPPEERS: i32 = ApiMethodId::ApiContactsToggletoppeers as i32;
const UK_METHOD_CONTACTS_ADDCONTACT: i32 = ApiMethodId::ApiContactsAddcontact as i32;
const UK_METHOD_CONTACTS_ACCEPTCONTACT: i32 = ApiMethodId::ApiContactsAcceptcontact as i32;
const UK_METHOD_CONTACTS_GETLOCATED: i32 = ApiMethodId::ApiContactsGetlocated as i32;
const UK_METHOD_CONTACTS_BLOCKFROMREPLIES: i32 = ApiMethodId::ApiContactsBlockfromreplies as i32;
const UK_METHOD_CONTACTS_RESOLVEPHONE: i32 = ApiMethodId::ApiContactsResolvephone as i32;
const UK_METHOD_CONTACTS_EXPORTCONTACTTOKEN: i32 =
    ApiMethodId::ApiContactsExportcontacttoken as i32;
const UK_METHOD_CONTACTS_IMPORTCONTACTTOKEN: i32 =
    ApiMethodId::ApiContactsImportcontacttoken as i32;
const UK_METHOD_CONTACTS_EDITCLOSEFRIENDS: i32 = ApiMethodId::ApiContactsEditclosefriends as i32;
const UK_METHOD_CONTACTS_SETBLOCKED: i32 = ApiMethodId::ApiContactsSetblocked as i32;
const UK_METHOD_CONTACTS_GETBIRTHDAYS: i32 = ApiMethodId::ApiContactsGetbirthdays as i32;
const UK_METHOD_CONTACTS_GETSPONSOREDPEERS: i32 = ApiMethodId::ApiContactsGetsponsoredpeers as i32;
const UK_METHOD_CONTACTS_UPDATECONTACTNOTE: i32 = ApiMethodId::ApiContactsUpdatecontactnote as i32;
const UK_METHOD_PHOTOS_UPDATEPROFILEPHOTO: i32 = ApiMethodId::ApiPhotosUpdateprofilephoto as i32;
const UK_METHOD_PHOTOS_UPLOADPROFILEPHOTO: i32 = ApiMethodId::ApiPhotosUploadprofilephoto as i32;
const UK_METHOD_PHOTOS_DELETEPHOTOS: i32 = ApiMethodId::ApiPhotosDeletephotos as i32;
const UK_METHOD_PHOTOS_GETUSERPHOTOS: i32 = ApiMethodId::ApiPhotosGetuserphotos as i32;
const UK_METHOD_PHOTOS_UPLOADCONTACTPROFILEPHOTO: i32 =
    ApiMethodId::ApiPhotosUploadcontactprofilephoto as i32;
const UK_METHOD_BOTS_SENDCUSTOMREQUEST: i32 = ApiMethodId::ApiBotsSendcustomrequest as i32;
const UK_METHOD_BOTS_GETBOTCOMMANDS: i32 = ApiMethodId::ApiBotsGetbotcommands as i32;
const UK_METHOD_BOTS_ANSWERWEBHOOKJSONQUERY: i32 =
    ApiMethodId::ApiBotsAnswerwebhookjsonquery as i32;
const UK_METHOD_BOTS_SETBOTCOMMANDS: i32 = ApiMethodId::ApiBotsSetbotcommands as i32;
const UK_METHOD_BOTS_RESETBOTCOMMANDS: i32 = ApiMethodId::ApiBotsResetbotcommands as i32;
const UK_METHOD_BOTS_SETBOTMENUBUTTON: i32 = ApiMethodId::ApiBotsSetbotmenubutton as i32;
const UK_METHOD_BOTS_GETBOTMENUBUTTON: i32 = ApiMethodId::ApiBotsGetbotmenubutton as i32;
const UK_METHOD_BOTS_SETBOTBROADCASTDEFAULTADMINRIGHTS: i32 =
    ApiMethodId::ApiBotsSetbotbroadcastdefaultadminrights as i32;
const UK_METHOD_BOTS_SETBOTGROUPDEFAULTADMINRIGHTS: i32 =
    ApiMethodId::ApiBotsSetbotgroupdefaultadminrights as i32;
const UK_METHOD_BOTS_SETBOTINFO: i32 = ApiMethodId::ApiBotsSetbotinfo as i32;
const UK_METHOD_BOTS_GETBOTINFO: i32 = ApiMethodId::ApiBotsGetbotinfo as i32;
const UK_METHOD_BOTS_REORDERUSERNAMES: i32 = ApiMethodId::ApiBotsReorderusernames as i32;
const UK_METHOD_BOTS_TOGGLEUSERNAME: i32 = ApiMethodId::ApiBotsToggleusername as i32;
const UK_METHOD_BOTS_CANSENDMESSAGE: i32 = ApiMethodId::ApiBotsCansendmessage as i32;
const UK_METHOD_BOTS_ALLOWSENDMESSAGE: i32 = ApiMethodId::ApiBotsAllowsendmessage as i32;
const UK_METHOD_BOTS_INVOKEWEBVIEWCUSTOMMETHOD: i32 =
    ApiMethodId::ApiBotsInvokewebviewcustommethod as i32;
const UK_METHOD_BOTS_GETPOPULARAPPBOTS: i32 = ApiMethodId::ApiBotsGetpopularappbots as i32;
const UK_METHOD_BOTS_CHECKDOWNLOADFILEPARAMS: i32 =
    ApiMethodId::ApiBotsCheckdownloadfileparams as i32;
const UK_METHOD_BOTS_GETADMINEDBOTS: i32 = ApiMethodId::ApiBotsGetadminedbots as i32;
const UK_METHOD_BOTS_GETBOTRECOMMENDATIONS: i32 = ApiMethodId::ApiBotsGetbotrecommendations as i32;
const UK_METHOD_BOTS_ADDPREVIEWMEDIA: i32 = ApiMethodId::ApiBotsAddpreviewmedia as i32;
const UK_METHOD_BOTS_EDITPREVIEWMEDIA: i32 = ApiMethodId::ApiBotsEditpreviewmedia as i32;
const UK_METHOD_BOTS_DELETEPREVIEWMEDIA: i32 = ApiMethodId::ApiBotsDeletepreviewmedia as i32;
const UK_METHOD_BOTS_REORDERPREVIEWMEDIAS: i32 = ApiMethodId::ApiBotsReorderpreviewmedias as i32;
const UK_METHOD_BOTS_GETPREVIEWINFO: i32 = ApiMethodId::ApiBotsGetpreviewinfo as i32;
const UK_METHOD_BOTS_GETPREVIEWMEDIAS: i32 = ApiMethodId::ApiBotsGetpreviewmedias as i32;
const UK_METHOD_BOTS_UPDATEUSEREMOJISTATUS: i32 = ApiMethodId::ApiBotsUpdateuseremojistatus as i32;
const UK_METHOD_BOTS_TOGGLEUSEREMOJISTATUSPERMISSION: i32 =
    ApiMethodId::ApiBotsToggleuseremojistatuspermission as i32;
const UK_METHOD_BOTS_UPDATESTARREFPROGRAM: i32 = ApiMethodId::ApiBotsUpdatestarrefprogram as i32;
const UK_METHOD_BOTS_SETCUSTOMVERIFICATION: i32 = ApiMethodId::ApiBotsSetcustomverification as i32;

const API_METHOD_AUTH_REGISTER: i32 = ApiMethodId::ApiAuthRegister as i32;
const API_METHOD_AUTH_LOGIN: i32 = ApiMethodId::ApiAuthLogin as i32;
const API_METHOD_AUTH_LOGOUT: i32 = ApiMethodId::ApiAuthLogout as i32;
const API_METHOD_AUTH_REFRESH_TOKEN: i32 = ApiMethodId::ApiAuthRefreshToken as i32;
const UK_METHOD_AUTH_SENDCODE: i32 = ApiMethodId::ApiAuthSendcode as i32;
const UK_METHOD_AUTH_RESENDCODE: i32 = ApiMethodId::ApiAuthResendcode as i32;
const UK_METHOD_AUTH_CANCELCODE: i32 = ApiMethodId::ApiAuthCancelcode as i32;
const UK_METHOD_AUTH_SIGNIN: i32 = ApiMethodId::ApiAuthSignin as i32;
const UK_METHOD_AUTH_SIGNUP: i32 = ApiMethodId::ApiAuthSignup as i32;
const UK_METHOD_AUTH_CHECKPASSWORD: i32 = ApiMethodId::ApiAuthCheckpassword as i32;
const UK_METHOD_AUTH_REQUESTPASSWORDRECOVERY: i32 =
    ApiMethodId::ApiAuthRequestpasswordrecovery as i32;
const UK_METHOD_AUTH_RECOVERPASSWORD: i32 = ApiMethodId::ApiAuthRecoverpassword as i32;
const UK_METHOD_AUTH_REQUESTFIREBASESMS: i32 = ApiMethodId::ApiAuthRequestfirebasesms as i32;
const UK_METHOD_AUTH_RESETLOGINEMAIL: i32 = ApiMethodId::ApiAuthResetloginemail as i32;
const UK_METHOD_AUTH_REPORTMISSINGCODE: i32 = ApiMethodId::ApiAuthReportmissingcode as i32;
const UK_METHOD_AUTH_CHECKPAIDAUTH: i32 = ApiMethodId::ApiAuthCheckpaidauth as i32;
const UK_METHOD_AUTH_RESETAUTHORIZATIONS: i32 = ApiMethodId::ApiAuthResetauthorizations as i32;
const UK_METHOD_AUTH_DROPTEMPAUTHKEYS: i32 = ApiMethodId::ApiAuthDroptempauthkeys as i32;
const UK_METHOD_AUTH_EXPORTAUTHORIZATION: i32 = ApiMethodId::ApiAuthExportauthorization as i32;
const UK_METHOD_AUTH_IMPORTAUTHORIZATION: i32 = ApiMethodId::ApiAuthImportauthorization as i32;
const UK_METHOD_AUTH_BINDTEMPAUTHKEY: i32 = ApiMethodId::ApiAuthBindtempauthkey as i32;
const UK_METHOD_AUTH_IMPORTBOTAUTHORIZATION: i32 =
    ApiMethodId::ApiAuthImportbotauthorization as i32;
const UK_METHOD_AUTH_EXPORTLOGINTOKEN: i32 = ApiMethodId::ApiAuthExportlogintoken as i32;
const UK_METHOD_AUTH_IMPORTLOGINTOKEN: i32 = ApiMethodId::ApiAuthImportlogintoken as i32;
const UK_METHOD_AUTH_ACCEPTLOGINTOKEN: i32 = ApiMethodId::ApiAuthAcceptlogintoken as i32;
const UK_METHOD_AUTH_CHECKRECOVERYPASSWORD: i32 = ApiMethodId::ApiAuthCheckrecoverypassword as i32;
const UK_METHOD_AUTH_IMPORTWEBTOKENAUTHORIZATION: i32 =
    ApiMethodId::ApiAuthImportwebtokenauthorization as i32;
const UK_METHOD_AUTH_INITPASSKEYLOGIN: i32 = ApiMethodId::ApiAuthInitpasskeylogin as i32;
const UK_METHOD_AUTH_FINISHPASSKEYLOGIN: i32 = ApiMethodId::ApiAuthFinishpasskeylogin as i32;
const UK_METHOD_AUTH_VERIFYDEVICE: i32 = ApiMethodId::ApiAuthVerifyDevice as i32;
const API_METHOD_E2EE_UPLOAD_IDENTITY_KEY: i32 = ApiMethodId::ApiE2eeUploadidentitykey as i32;
const API_METHOD_E2EE_CHECK_IDENTITY_KEY: i32 = ApiMethodId::ApiE2eeCheckidentitykey as i32;
const API_METHOD_E2EE_UPLOAD_SIGNED_PREKEY: i32 = ApiMethodId::ApiE2eeUploadsignedprekey as i32;
const API_METHOD_E2EE_UPLOAD_ONE_TIME_PREKEYS: i32 =
    ApiMethodId::ApiE2eeUploadonetimeprekeys as i32;
const API_METHOD_E2EE_GET_KEY_BUNDLE: i32 = ApiMethodId::ApiE2eeGetkeybundle as i32;
const API_METHOD_E2EE_GET_PREKEY_COUNT: i32 = ApiMethodId::ApiE2eeGetprekeycount as i32;
const API_METHOD_E2EE_GET_DEVICES: i32 = ApiMethodId::ApiE2eeGetdevices as i32;

const API_METHOD_MATCHMAKING_CREATE: i32 = ApiMethodId::ApiMatchmakingCreate as i32;
const API_METHOD_MATCHMAKING_JOIN: i32 = ApiMethodId::ApiMatchmakingJoin as i32;
const API_METHOD_MATCHMAKING_LEAVE: i32 = ApiMethodId::ApiMatchmakingLeave as i32;
const API_METHOD_MATCHMAKING_FINISH: i32 = ApiMethodId::ApiMatchmakingFinish as i32;
const API_METHOD_MATCHMAKING_CANCEL: i32 = ApiMethodId::ApiMatchmakingCancel as i32;
const API_METHOD_MATCHMAKING_GET: i32 = ApiMethodId::ApiMatchmakingGet as i32;
const API_METHOD_MATCHMAKING_SEARCH: i32 = ApiMethodId::ApiMatchmakingSearch as i32;

static NEXT_LOCAL_REQUEST_ID: AtomicI64 = AtomicI64::new(1);
static NEXT_RANDOM_ID: AtomicI64 = AtomicI64::new(1);

type RuntimeMessageClient =
    MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>;

#[async_trait(?Send)]
pub trait SessionRpcTransport: Send + Sync {
    /// Attaches SDK catch-up to notifications on transports that receive Wire2 WAKEUP.
    fn register_account_wakeup_handler(&self, _handler: Weak<dyn AccountWakeupHandler>) {}

    /// Schedules a pending Wire2 dialog page on the registered runtime.
    fn schedule_dialog_snapshot(&self) {}

    /// Wakes the registered runtime to confirm a committed device inbox batch.
    fn schedule_inbox_confirmation(&self) {}

    /// Wakes the runtime to handle a QTS gap independently of other account queues.
    fn schedule_inbox_gap(&self) {}

    /// Captures the Wire2 link that can deliver and confirm device inbox entries.
    fn wire2_sync_session(&self) -> Option<im_protocol::wire2::SessionHandle> {
        None
    }

    /// Reports a capability selected for the currently authenticated connection.
    fn has_negotiated_capability(&self, _name: &str) -> bool {
        false
    }

    /// Returns the authenticated storage identity for a negotiated v2 cursor.
    fn envelope_sync_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        None
    }

    /// Scope authorized for cached history and dialogs, including transient bearer loss when supported.
    fn envelope_history_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        if self.has_negotiated_capability(im_protocol::wire2::control::MESSAGE_ENVELOPE_V2) {
            self.envelope_sync_scope()
        } else {
            None
        }
    }

    async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64>;

    async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call_with_response start method_id={}", method_id);
        self.call(method_id, payload).await?;
        Err(SdkError::InternalError(
            "transport does not support awaiting rpc responses".into(),
        ))
    }

    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        self.call_with_response(request.method_id, request.params)
            .await
    }
}

#[derive(Default)]
struct LocalRequestIdTransport;

#[async_trait(?Send)]
impl SessionRpcTransport for LocalRequestIdTransport {
    async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> Result<i64> {
        Ok(NEXT_LOCAL_REQUEST_ID.fetch_add(1, Ordering::SeqCst))
    }
}

pub struct ProtocolClientRpcTransport {
    client: Arc<RuntimeMessageClient>,
    account_wakeup_handler: tokio::sync::watch::Sender<Option<Weak<dyn AccountWakeupHandler>>>,
    dialog_snapshot_wakeup: Arc<tokio::sync::Notify>,
    inbox_confirmation_wakeup: Arc<tokio::sync::Notify>,
    inbox_gap_wakeup: Arc<tokio::sync::Notify>,
}

impl ProtocolClientRpcTransport {
    pub fn from_runtime(runtime: &ProtocolClientRuntime) -> Self {
        Self {
            client: runtime.client(),
            account_wakeup_handler: runtime.account_wakeup_registration(),
            dialog_snapshot_wakeup: runtime.dialog_snapshot_wakeup(),
            inbox_confirmation_wakeup: runtime.inbox_confirmation_wakeup(),
            inbox_gap_wakeup: runtime.inbox_gap_wakeup(),
        }
    }
}

enum RpcCallbackOutcome {
    Success(Vec<u8>),
    Error { code: i32, message: String },
    Timeout,
}

struct OneshotResponseCallback {
    sender: Mutex<Option<oneshot::Sender<RpcCallbackOutcome>>>,
}

impl OneshotResponseCallback {
    fn new(sender: oneshot::Sender<RpcCallbackOutcome>) -> Self {
        Self {
            sender: Mutex::new(Some(sender)),
        }
    }

    fn complete(&self, outcome: RpcCallbackOutcome) {
        if let Ok(mut guard) = self.sender.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(outcome);
            }
        }
    }
}

fn format_api_error(error: &ApiError) -> String {
    if error.details.trim().is_empty() {
        error.message.clone()
    } else {
        format!("{}: {}", error.message, error.details)
    }
}

impl ResponseCallback for OneshotResponseCallback {
    fn on_success(&self, response: &ApiResponse) {
        let outcome = match response.result.as_ref() {
            Some(api_response::Result::Data(data)) => RpcCallbackOutcome::Success(data.clone()),
            Some(api_response::Result::Error(error)) => RpcCallbackOutcome::Error {
                code: error.code,
                message: format_api_error(error),
            },
            None => RpcCallbackOutcome::Error {
                code: 500,
                message: "missing rpc response payload".into(),
            },
        };
        self.complete(outcome);
    }

    fn on_error(&self, error: &ApiError) {
        self.complete(RpcCallbackOutcome::Error {
            code: error.code,
            message: format_api_error(error),
        });
    }

    fn on_timeout(&self) {
        self.complete(RpcCallbackOutcome::Timeout);
    }
}

#[async_trait(?Send)]
impl SessionRpcTransport for ProtocolClientRpcTransport {
    /// Replaces the catch-up handler for this authenticated runtime.
    fn register_account_wakeup_handler(&self, handler: Weak<dyn AccountWakeupHandler>) {
        self.account_wakeup_handler.send_replace(Some(handler));
    }

    /// Wakes the independent snapshot reader, coalescing repeated scheduling requests.
    fn schedule_dialog_snapshot(&self) {
        self.dialog_snapshot_wakeup.notify_one();
    }

    /// Schedules a confirmation without blocking the account or dialog loops.
    fn schedule_inbox_confirmation(&self) {
        self.inbox_confirmation_wakeup.notify_one();
    }

    /// Wakes the inbox reader to check the device's hold deadline.
    fn schedule_inbox_gap(&self) {
        self.inbox_gap_wakeup.notify_one();
    }

    /// Distinguishes authenticated Wire2 links for the same account and device.
    fn wire2_sync_session(&self) -> Option<im_protocol::wire2::SessionHandle> {
        if self.client.get_connection_state() != im_protocol::client::ConnectionState::Authenticated {
            return None;
        }
        self.client.session_handle()
    }

    /// Reads the selected capability from the active Wire2 session after server authentication.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        self.client.get_connection_state() == im_protocol::client::ConnectionState::Authenticated
            && self.client.session_handle().is_some_and(|handle| {
                let authenticated = handle.session.lock().is_authenticated();
                authenticated && handle.has_capability(name)
            })
    }

    /// Uses the app and references from the authenticated Wire2 session.
    fn envelope_sync_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        let (account_ref, device_ref) = self.client.authenticated_account_device_refs()?;
        Some(crate::wire2_config::EnvelopeSyncScope { app_id: self.client.app_id().ok()?, account_ref, device_ref })
    }

    /// Keeps local reads bound to the authenticated runtime through an interrupted bearer.
    fn envelope_history_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        let (app_id, account_ref, device_ref) = self.client.envelope_cache_identity()?;
        Some(crate::wire2_config::EnvelopeSyncScope {
            app_id,
            account_ref,
            device_ref,
        })
    }

    async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64> {
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call start method_id={}", method_id);
        self.client
            .send_request(method_id, payload, None)
            .await
            .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))
    }

    async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call_with_response start method_id={}", method_id);
        let (sender, receiver) = oneshot::channel();
        let callback: Box<dyn ResponseCallback> = Box::new(OneshotResponseCallback::new(sender));
        let request_id = self
            .client
            .send_request(method_id, payload, Some(callback))
            .await
            .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))?;
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call_with_response sent request_id={}", request_id);

        match timeout(std::time::Duration::from_secs(15), receiver).await {
            Ok(Ok(RpcCallbackOutcome::Success(data))) => Ok(data),
            Ok(Ok(RpcCallbackOutcome::Error { code, message })) => {
                Err(SdkError::Api { code, message })
            }
            Ok(Ok(RpcCallbackOutcome::Timeout)) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc timeout: method_id={}, request_id={}",
                    method_id, request_id
                )))
            }
            Ok(Err(_)) => Err(SdkError::InternalError(format!(
                "rpc callback dropped: method_id={}, request_id={}",
                method_id, request_id
            ))),
            Err(_) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc response wait timeout: method_id={}, request_id={}",
                    method_id, request_id
                )))
            }
        }
    }

    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        info!(
            "rpc.call_api_request_with_response start method_id={}",
            request.method_id
        );
        let request_method_id = request.method_id;
        let (sender, receiver) = oneshot::channel();
        let callback: Box<dyn ResponseCallback> = Box::new(OneshotResponseCallback::new(sender));
        let request_id = self
            .client
            .send_api_request(request, Some(callback))
            .await
            .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))?;
        #[cfg(target_arch = "wasm32")]
        info!(
            "rpc.call_api_request_with_response sent request_id={}",
            request_id
        );

        match timeout(std::time::Duration::from_secs(15), receiver).await {
            Ok(Ok(RpcCallbackOutcome::Success(data))) => Ok(data),
            Ok(Ok(RpcCallbackOutcome::Error { code, message })) => {
                Err(SdkError::Api { code, message })
            }
            Ok(Ok(RpcCallbackOutcome::Timeout)) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc timeout: method_id={}, request_id={}",
                    request_method_id, request_id
                )))
            }
            Ok(Err(_)) => Err(SdkError::InternalError(format!(
                "rpc callback dropped: method_id={}, request_id={}",
                request_method_id, request_id
            ))),
            Err(_) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc response wait timeout: method_id={}, request_id={}",
                    request_method_id, request_id
                )))
            }
        }
    }
}

fn checked_i32(value: i64, name: &str) -> Result<i32> {
    i32::try_from(value)
        .map_err(|_| SdkError::InternalError(format!("{} out of i32 range: {}", name, value)))
}

fn checked_i32_vec(values: &[i64], name: &str) -> Result<Vec<i32>> {
    values
        .iter()
        .map(|value| checked_i32(*value, name))
        .collect()
}

fn normalize_optional_string(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn extract_file_id_from_web_url(url: &str) -> Option<String> {
    let path = if let Some(scheme_idx) = url.find("://") {
        let after_scheme = &url[(scheme_idx + 3)..];
        if let Some(path_start) = after_scheme.find('/') {
            let with_query = &after_scheme[path_start..];
            with_query
                .split('?')
                .next()
                .unwrap_or(with_query)
                .to_string()
        } else {
            "/".to_string()
        }
    } else {
        url.split('?').next().unwrap_or(url).to_string()
    };

    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    if segments.len() >= 4
        && segments[0] == "api"
        && segments[1] == "fs"
        && segments[2] == "download"
        && !segments[3].is_empty()
    {
        return Some(segments[3].to_string());
    }

    if segments.len() >= 5
        && segments[0] == "api"
        && segments[1] == "v1"
        && segments[2] == "files"
        && segments[4] == "download"
        && !segments[3].is_empty()
    {
        return Some(segments[3].to_string());
    }

    None
}

fn decode_token_candidate_as_utf8(
    raw: &str,
    decode_base64: fn(&str) -> std::result::Result<Vec<u8>, base64::DecodeError>,
) -> Option<String> {
    let decoded = decode_base64(raw).ok()?;
    let decoded_utf8 = String::from_utf8(decoded).ok()?;
    let trimmed = decoded_utf8.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn normalize_cdn_file_id_candidate(raw_token: &str) -> Option<String> {
    let raw = raw_token.trim();
    if raw.is_empty() {
        return None;
    }

    if let Some(file_id) = extract_file_id_from_web_url(raw) {
        return Some(file_id);
    }

    for decoded in [
        decode_token_candidate_as_utf8(raw, |v| BASE64_URL_SAFE_NO_PAD.decode(v)),
        decode_token_candidate_as_utf8(raw, |v| BASE64_STANDARD.decode(v)),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(file_id) = extract_file_id_from_web_url(&decoded) {
            return Some(file_id);
        }
        return Some(decoded);
    }

    Some(raw.to_string())
}

fn normalize_cdn_file_token(method: &str, file_token: &[u8]) -> Result<Vec<u8>> {
    if file_token.is_empty() {
        return Err(SdkError::InternalError(format!(
            "{} file_token cannot be empty",
            method
        )));
    }

    let raw = std::str::from_utf8(file_token).map_err(|_| {
        SdkError::InternalError(format!("{} file_token must be UTF-8/base64 text", method))
    })?;

    let file_id = normalize_cdn_file_id_candidate(raw).ok_or_else(|| {
        SdkError::InternalError(format!(
            "{} file_token does not contain supported file identifier",
            method
        ))
    })?;

    Ok(BASE64_URL_SAFE_NO_PAD.encode(file_id).into_bytes())
}

fn normalize_e2ee_device_id(method: &str, device_id: &str) -> Result<String> {
    let normalized = device_id.trim();
    if normalized.is_empty() {
        return Err(SdkError::InternalError(format!(
            "{} device_id cannot be empty",
            method
        )));
    }
    if normalized.len() > 128 {
        return Err(SdkError::InternalError(format!(
            "{} device_id too long",
            method
        )));
    }
    Ok(normalized.to_string())
}

fn ensure_e2ee_key_len(method: &str, field: &str, data: &[u8], expected: usize) -> Result<()> {
    if data.len() != expected {
        return Err(SdkError::InternalError(format!(
            "{} {} must be {} bytes",
            method, field, expected
        )));
    }
    Ok(())
}

fn text_with_entities_plain(text: &str) -> protocol::TextWithEntities {
    protocol::TextWithEntities {
        kind: Some(protocol::text_with_entities::Kind::TextWithEntities(
            protocol::TextWithEntitiesCtor {
                text: text.to_string(),
                entities: vec![],
            },
        )),
    }
}

fn next_random_id() -> i64 {
    NEXT_RANDOM_ID.fetch_add(1, Ordering::SeqCst)
}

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

fn build_typing_action(is_typing: bool) -> SendMessageAction {
    let kind = if is_typing {
        send_message_action::Kind::SendMessageTypingAction(SendMessageTypingActionCtor {})
    } else {
        send_message_action::Kind::SendMessageCancelAction(SendMessageCancelActionCtor {})
    };
    SendMessageAction { kind: Some(kind) }
}

fn normalized_peer_app_id(app_id: i64) -> Option<i64> {
    if app_id == 0 {
        None
    } else {
        Some(app_id)
    }
}

fn input_peer_chat_with_app_id(chat_id: i64, app_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(protocol::input_peer::Kind::InputPeerChat(
            InputPeerChatCtor {
                chat_id,
                app_id: normalized_peer_app_id(app_id),
            },
        )),
    }
}

fn input_peer_chat(chat_id: i64) -> InputPeer {
    input_peer_chat_with_app_id(chat_id, 0)
}

fn input_peer_channel_with_app_id(channel_id: i64, access_hash: i64, app_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(protocol::input_peer::Kind::InputPeerChannel(
            InputPeerChannelCtor {
                channel_id,
                access_hash,
                app_id: normalized_peer_app_id(app_id),
            },
        )),
    }
}

fn input_peer_channel(channel_id: i64, access_hash: i64) -> InputPeer {
    input_peer_channel_with_app_id(channel_id, access_hash, 0)
}

fn input_dialog_peer(peer: InputPeer) -> InputDialogPeer {
    InputDialogPeer {
        kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor { peer: Some(peer) },
        )),
    }
}

fn input_chatlist_dialog_filter(filter_id: i32) -> InputChatlist {
    InputChatlist {
        kind: Some(protocol::input_chatlist::Kind::InputChatlistDialogFilter(
            InputChatlistDialogFilterCtor { filter_id },
        )),
    }
}

fn input_peer_from_peer_id(peer: &PeerId) -> Result<InputPeer> {
    match peer.peer_type {
        PeerType::User => Err(SdkError::InternalError(
            "user peer is not supported for saved dialog pin operations".into(),
        )),
        PeerType::Chat => {
            if peer.id <= 0 {
                return Err(SdkError::InternalError("peer.id must be positive".into()));
            }
            Ok(input_peer_chat(peer.id))
        }
        PeerType::Channel => {
            if peer.id <= 0 {
                return Err(SdkError::InternalError("peer.id must be positive".into()));
            }
            if peer.access_hash == 0 {
                return Err(SdkError::InternalError(
                    "channel peer access_hash must be non-zero".into(),
                ));
            }
            Ok(input_peer_channel(peer.id, peer.access_hash))
        }
    }
}

fn input_peer_from_dialog_filter_peer(peer: &PeerId) -> Result<InputPeer> {
    match peer.peer_type {
        PeerType::User => {
            if peer.id <= 0 {
                return Err(SdkError::InternalError("peer.id must be positive".into()));
            }
            Ok(input_peer_user(peer.id))
        }
        PeerType::Chat => {
            if peer.id <= 0 {
                return Err(SdkError::InternalError("peer.id must be positive".into()));
            }
            Ok(input_peer_chat(peer.id))
        }
        PeerType::Channel => {
            if peer.id <= 0 {
                return Err(SdkError::InternalError("peer.id must be positive".into()));
            }
            if peer.access_hash == 0 {
                return Err(SdkError::InternalError(
                    "channel peer access_hash must be non-zero".into(),
                ));
            }
            Ok(input_peer_channel(peer.id, peer.access_hash))
        }
    }
}

fn input_peer_user(user_id: i64) -> InputPeer {
    input_peer_user_with_app_id(user_id, 0)
}

fn input_peer_user_with_app_id(user_id: i64, app_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(protocol::input_peer::Kind::InputPeerUser(
            InputPeerUserCtor {
                user_id,
                access_hash: 0,
                app_id: normalized_peer_app_id(app_id),
            },
        )),
    }
}

fn input_peer_empty() -> InputPeer {
    InputPeer {
        kind: Some(protocol::input_peer::Kind::InputPeerEmpty(
            protocol::InputPeerEmptyCtor {},
        )),
    }
}

fn input_peer_self() -> InputPeer {
    InputPeer {
        kind: Some(protocol::input_peer::Kind::InputPeerSelf(
            protocol::InputPeerSelfCtor {},
        )),
    }
}

fn input_channel(channel_id: i64, access_hash: i64) -> InputChannel {
    InputChannel {
        kind: Some(protocol::input_channel::Kind::InputChannel(
            InputChannelCtor {
                channel_id,
                access_hash,
                app_id: None,
            },
        )),
    }
}

fn input_user(user_id: i64) -> InputUser {
    InputUser {
        kind: Some(protocol::input_user::Kind::InputUser(InputUserCtor {
            user_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

fn input_check_password_empty() -> InputCheckPasswordSrp {
    InputCheckPasswordSrp {
        kind: Some(input_check_password_srp::Kind::InputCheckPasswordEmpty(
            InputCheckPasswordEmptyCtor {},
        )),
    }
}

fn extract_message_view_counts(
    response: protocol::MessagesGetMessagesViewsResponse,
) -> Result<Vec<i32>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getMessagesViews result".into())
        })?;
    let inner = match result {
        protocol::messages_message_views::Kind::MessagesMessageViews(inner) => inner,
    };

    Ok(inner
        .views
        .into_iter()
        .map(|view| {
            view.kind
                .and_then(|kind| match kind {
                    protocol::message_views::Kind::MessageViews(inner) => inner.views,
                })
                .unwrap_or(0)
        })
        .collect())
}

fn extract_message_views_summary(
    response: protocol::MessagesGetMessagesViewsResponse,
    requested_message_ids: &[i64],
) -> Result<Vec<MessageViewSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getMessagesViews result".into())
        })?;
    let inner = match result {
        protocol::messages_message_views::Kind::MessagesMessageViews(inner) => inner,
    };

    Ok(requested_message_ids
        .iter()
        .enumerate()
        .map(|(index, message_id)| {
            let (views, forwards, replies) = inner
                .views
                .get(index)
                .and_then(|value| value.kind.as_ref())
                .map(|kind| match kind {
                    protocol::message_views::Kind::MessageViews(inner) => {
                        let replies = inner
                            .replies
                            .as_ref()
                            .and_then(|value| value.kind.as_ref())
                            .map(|value| match value {
                                protocol::message_replies::Kind::MessageReplies(inner) => {
                                    inner.replies
                                }
                            })
                            .unwrap_or(0);
                        (
                            inner.views.unwrap_or(0),
                            inner.forwards.unwrap_or(0),
                            replies,
                        )
                    }
                })
                .unwrap_or((0, 0, 0));

            MessageViewSummary {
                message_id: *message_id,
                views,
                forwards,
                replies,
            }
        })
        .collect())
}

fn summarize_channel_participant(
    participant: &protocol::ChannelParticipant,
) -> Option<ChannelParticipantSummary> {
    let kind = participant.kind.as_ref()?;
    match kind {
        protocol::channel_participant::Kind::ChannelParticipantSelf(inner) => {
            Some(ChannelParticipantSummary {
                user_id: inner.user_id,
                role: "self".to_string(),
            })
        }
        protocol::channel_participant::Kind::ChannelParticipantCreator(inner) => {
            Some(ChannelParticipantSummary {
                user_id: inner.user_id,
                role: "creator".to_string(),
            })
        }
        protocol::channel_participant::Kind::ChannelParticipantAdmin(inner) => {
            Some(ChannelParticipantSummary {
                user_id: inner.user_id,
                role: "admin".to_string(),
            })
        }
        protocol::channel_participant::Kind::ChannelParticipantBanned(inner) => {
            let user_id = inner
                .peer
                .as_ref()
                .and_then(|value| value.kind.as_ref())
                .and_then(|value| match value {
                    protocol::peer::Kind::PeerUser(user) => Some(user.user_id),
                    _ => None,
                })?;
            Some(ChannelParticipantSummary {
                user_id,
                role: "banned".to_string(),
            })
        }
        protocol::channel_participant::Kind::ChannelParticipantLeft(inner) => {
            let user_id = inner
                .peer
                .as_ref()
                .and_then(|value| value.kind.as_ref())
                .and_then(|value| match value {
                    protocol::peer::Kind::PeerUser(user) => Some(user.user_id),
                    _ => None,
                })?;
            Some(ChannelParticipantSummary {
                user_id,
                role: "left".to_string(),
            })
        }
        protocol::channel_participant::Kind::ChannelParticipant(inner) => {
            Some(ChannelParticipantSummary {
                user_id: inner.user_id,
                role: "member".to_string(),
            })
        }
    }
}

fn extract_channel_participants_summary(
    response: protocol::ChannelsGetParticipantsResponse,
) -> Result<ChannelParticipantsSummary> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing channels.getParticipants result".into()))?;
    match result {
        protocol::channels_channel_participants::Kind::ChannelsChannelParticipants(inner) => {
            Ok(ChannelParticipantsSummary {
                total_count: inner.count,
                participants: inner
                    .participants
                    .iter()
                    .filter_map(summarize_channel_participant)
                    .collect(),
            })
        }
        protocol::channels_channel_participants::Kind::ChannelsChannelParticipantsNotModified(
            _,
        ) => Ok(ChannelParticipantsSummary {
            total_count: 0,
            participants: vec![],
        }),
    }
}

fn extract_channel_participant_summary(
    response: protocol::ChannelsGetParticipantResponse,
) -> Result<ChannelParticipantSummary> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing channels.getParticipant result".into()))?;
    match result {
        protocol::channels_channel_participant::Kind::ChannelsChannelParticipant(inner) => inner
            .participant
            .as_ref()
            .and_then(summarize_channel_participant)
            .ok_or_else(|| {
                SdkError::InternalError(
                    "channels.getParticipant returned unsupported participant payload".into(),
                )
            }),
    }
}

fn extract_messages_count(response: protocol::MessagesGetRepliesResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getReplies result".into()))?;
    let count = match result {
        protocol::messages_messages::Kind::MessagesMessages(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesChannelMessages(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => 0,
    };

    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_reply_message(message: &protocol::UkMessage) -> Option<ReplySummary> {
    let inner = match message.kind.as_ref()? {
        protocol::uk_message::Kind::MessageZymix(inner) => inner,
        _ => return None,
    };
    let (peer_kind, peer_id) = summarize_recent_location_peer(inner.peer_id.as_ref());
    let (from_kind, from_id) = summarize_recent_location_peer(inner.from_id.as_ref());
    let payload_lower = inner.payload.to_ascii_lowercase();
    let has_reply_marker = payload_lower.contains("reply")
        || payload_lower.contains("回复")
        || payload_lower.contains("re:");
    Some(ReplySummary {
        message_kind: "message_zymix".to_string(),
        message_id: inner.id,
        peer_kind,
        peer_id,
        from_kind,
        from_id,
        date: inner.date,
        has_reply_marker,
        payload_preview: inner.payload.chars().take(120).collect::<String>(),
    })
}

fn extract_replies_summary(
    response: protocol::MessagesGetRepliesResponse,
) -> Result<Vec<ReplySummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getReplies result".into()))?;
    let summaries = match result {
        protocol::messages_messages::Kind::MessagesMessages(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_reply_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_reply_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesChannelMessages(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_reply_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_discussion_unread_count(
    response: protocol::MessagesGetDiscussionMessageResponse,
) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getDiscussionMessage result".into())
        })?;
    let inner = match result {
        protocol::messages_discussion_message::Kind::MessagesDiscussionMessage(inner) => inner,
    };
    Ok(inner.unread_count)
}

fn discussion_message_id(message: &protocol::UkMessage) -> Option<i32> {
    match message.kind.as_ref()? {
        protocol::uk_message::Kind::Message(inner) => Some(inner.id),
        protocol::uk_message::Kind::MessageService(inner) => Some(inner.id),
        protocol::uk_message::Kind::MessageEmpty(inner) => Some(inner.id),
        protocol::uk_message::Kind::MessageZymix(inner) => Some(inner.id),
    }
}

fn extract_discussion_summary(
    response: protocol::MessagesGetDiscussionMessageResponse,
) -> Result<DiscussionSummary> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getDiscussionMessage result".into())
        })?;
    let inner = match result {
        protocol::messages_discussion_message::Kind::MessagesDiscussionMessage(inner) => inner,
    };
    let message_ids = inner
        .messages
        .iter()
        .filter_map(discussion_message_id)
        .collect::<Vec<_>>();
    Ok(DiscussionSummary {
        message_count: i32::try_from(inner.messages.len()).unwrap_or(i32::MAX),
        message_ids,
        max_id: inner.max_id.unwrap_or(0),
        read_inbox_max_id: inner.read_inbox_max_id.unwrap_or(0),
        read_outbox_max_id: inner.read_outbox_max_id.unwrap_or(0),
        unread_count: inner.unread_count,
        related_chats_count: i32::try_from(inner.chats.len()).unwrap_or(i32::MAX),
        related_users_count: i32::try_from(inner.users.len()).unwrap_or(i32::MAX),
    })
}

fn extract_unread_mentions_count(response: MessagesGetUnreadMentionsResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getUnreadMentions result".into())
        })?;
    let count = match result {
        protocol::messages_messages::Kind::MessagesMessages(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesChannelMessages(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_unread_mention_message(message: &protocol::UkMessage) -> Option<UnreadMentionSummary> {
    let inner = match message.kind.as_ref()? {
        protocol::uk_message::Kind::MessageZymix(inner) => inner,
        _ => return None,
    };
    let (peer_kind, peer_id) = summarize_recent_location_peer(inner.peer_id.as_ref());
    let (from_kind, from_id) = summarize_recent_location_peer(inner.from_id.as_ref());
    let payload_lower = inner.payload.to_ascii_lowercase();
    let has_mention_marker = payload_lower.contains('@')
        || payload_lower.contains("\"mentions\"")
        || payload_lower.contains("\"mention_user_ids\"")
        || payload_lower.contains("\"mention_all\"");
    Some(UnreadMentionSummary {
        message_kind: "message_zymix".to_string(),
        message_id: inner.id,
        peer_kind,
        peer_id,
        from_kind,
        from_id,
        date: inner.date,
        has_mention_marker,
        payload_preview: inner.payload.chars().take(120).collect::<String>(),
    })
}

fn extract_unread_mentions_summary(
    response: MessagesGetUnreadMentionsResponse,
) -> Result<Vec<UnreadMentionSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getUnreadMentions result".into())
        })?;
    let summaries = match result {
        protocol::messages_messages::Kind::MessagesMessages(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_unread_mention_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_unread_mention_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesChannelMessages(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_unread_mention_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_read_mentions_pts(response: MessagesReadMentionsResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.readMentions result".into()))?;
    let inner = match result {
        protocol::messages_affected_history::Kind::MessagesAffectedHistory(inner) => inner,
    };
    Ok(inner.pts)
}

fn extract_recent_locations_count(response: MessagesGetRecentLocationsResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getRecentLocations result".into())
        })?;
    let count = match result {
        protocol::messages_messages::Kind::MessagesMessages(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesChannelMessages(inner) => inner.messages.len(),
        protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_recent_location_message(
    message: &protocol::UkMessage,
) -> Option<RecentLocationSummary> {
    let inner = match message.kind.as_ref()? {
        protocol::uk_message::Kind::MessageZymix(inner) => inner,
        _ => return None,
    };
    let (peer_kind, peer_id) = summarize_recent_location_peer(inner.peer_id.as_ref());
    let (from_kind, from_id) = summarize_recent_location_peer(inner.from_id.as_ref());
    let payload_lower = inner.payload.to_ascii_lowercase();
    let has_location_marker = payload_lower.contains("[location]")
        || payload_lower.contains("\"location\"")
        || (payload_lower.contains("latitude") && payload_lower.contains("longitude"));
    Some(RecentLocationSummary {
        message_kind: "message_zymix".to_string(),
        message_id: inner.id,
        peer_kind,
        peer_id,
        from_kind,
        from_id,
        date: inner.date,
        has_location_marker,
        payload_preview: inner.payload.chars().take(120).collect::<String>(),
    })
}

fn summarize_recent_location_peer(peer: Option<&protocol::Peer>) -> (String, i64) {
    peer.and_then(summarize_peer_kind_and_id)
        .unwrap_or_else(|| ("unknown".to_string(), 0))
}

fn extract_recent_locations_summary(
    response: MessagesGetRecentLocationsResponse,
) -> Result<Vec<RecentLocationSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getRecentLocations result".into())
        })?;
    let summaries = match result {
        protocol::messages_messages::Kind::MessagesMessages(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_recent_location_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesMessagesSlice(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_recent_location_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesChannelMessages(inner) => inner
            .messages
            .iter()
            .filter_map(summarize_recent_location_message)
            .collect::<Vec<_>>(),
        protocol::messages_messages::Kind::MessagesMessagesNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_peer_settings_related_count(response: MessagesGetPeerSettingsResponse) -> Result<i32> {
    let summary = extract_peer_settings_summary(response)?;
    Ok(summary
        .related_chats_count
        .saturating_add(summary.related_users_count))
}

fn extract_peer_settings_summary(
    response: MessagesGetPeerSettingsResponse,
) -> Result<PeerSettingsSummary> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getPeerSettings result".into()))?;
    match result {
        messages_peer_settings::Kind::MessagesPeerSettings(inner) => {
            let settings = inner
                .settings
                .as_ref()
                .and_then(|value| value.kind.as_ref());
            let ctor = settings.and_then(|value| match value {
                protocol::peer_settings::Kind::PeerSettings(inner) => Some(inner),
            });
            Ok(PeerSettingsSummary {
                related_chats_count: i32::try_from(inner.chats.len()).unwrap_or(i32::MAX),
                related_users_count: i32::try_from(inner.users.len()).unwrap_or(i32::MAX),
                report_spam: ctor.and_then(|value| value.report_spam).unwrap_or(false),
                add_contact: ctor.and_then(|value| value.add_contact).unwrap_or(false),
                block_contact: ctor.and_then(|value| value.block_contact).unwrap_or(false),
                share_contact: ctor.and_then(|value| value.share_contact).unwrap_or(false),
                need_contacts_exception: ctor
                    .and_then(|value| value.need_contacts_exception)
                    .unwrap_or(false),
                autoarchived: ctor.and_then(|value| value.autoarchived).unwrap_or(false),
                invite_members: ctor.and_then(|value| value.invite_members).unwrap_or(false),
                request_chat_broadcast: ctor
                    .and_then(|value| value.request_chat_broadcast)
                    .unwrap_or(false),
                business_bot_paused: ctor
                    .and_then(|value| value.business_bot_paused)
                    .unwrap_or(false),
                business_bot_can_reply: ctor
                    .and_then(|value| value.business_bot_can_reply)
                    .unwrap_or(false),
            })
        }
    }
}

fn extract_peer_dialogs_count(response: MessagesGetPeerDialogsResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getPeerDialogs result".into()))?;
    let count = match result {
        messages_peer_dialogs::Kind::MessagesPeerDialogs(inner) => inner.dialogs.len(),
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_peer_dialog(dialog: &protocol::Dialog) -> Option<PeerDialogSummary> {
    match dialog.kind.as_ref()? {
        protocol::dialog::Kind::Dialog(inner) => {
            let (kind, id) = summarize_peer_kind_and_id(inner.peer.as_ref()?)?;
            Some(PeerDialogSummary {
                kind,
                id,
                top_message: inner.top_message,
                unread_count: inner.unread_count,
                unread_mentions_count: inner.unread_mentions_count,
                unread_reactions_count: inner.unread_reactions_count,
                pinned: inner.pinned.unwrap_or(false),
                unread_mark: inner.unread_mark.unwrap_or(false),
                folder_id: inner.folder_id,
            })
        }
        protocol::dialog::Kind::DialogFolder(inner) => {
            let folder = inner.folder.as_ref()?.kind.as_ref()?;
            let folder_id = match folder {
                protocol::folder::Kind::Folder(value) => value.id,
            };
            Some(PeerDialogSummary {
                kind: "folder".to_string(),
                id: i64::from(folder_id),
                top_message: inner.top_message,
                unread_count: inner
                    .unread_muted_messages_count
                    .saturating_add(inner.unread_unmuted_messages_count),
                unread_mentions_count: 0,
                unread_reactions_count: 0,
                pinned: inner.pinned.unwrap_or(false),
                unread_mark: false,
                folder_id: Some(folder_id),
            })
        }
    }
}

fn extract_peer_dialogs_summary(
    response: MessagesGetPeerDialogsResponse,
) -> Result<Vec<PeerDialogSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getPeerDialogs result".into()))?;
    let summaries = match result {
        messages_peer_dialogs::Kind::MessagesPeerDialogs(inner) => inner
            .dialogs
            .iter()
            .filter_map(summarize_peer_dialog)
            .collect::<Vec<_>>(),
    };
    Ok(summaries)
}

fn text_with_entities_text(value: Option<&protocol::TextWithEntities>) -> String {
    value
        .and_then(|item| item.kind.as_ref())
        .map(|kind| match kind {
            protocol::text_with_entities::Kind::TextWithEntities(inner) => inner.text.clone(),
        })
        .unwrap_or_default()
}

fn usize_to_i32(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn summarize_dialog_filter(filter: &protocol::DialogFilter) -> Option<DialogFilterSummary> {
    match filter.kind.as_ref()? {
        protocol::dialog_filter::Kind::DialogFilter(inner) => Some(DialogFilterSummary {
            id: inner.id,
            kind: "dialog_filter".to_string(),
            title: text_with_entities_text(inner.title.as_ref()),
            emoticon: inner.emoticon.clone(),
            color: inner.color,
            title_noanimate: inner.title_noanimate.unwrap_or(false),
            contacts: inner.contacts.unwrap_or(false),
            non_contacts: inner.non_contacts.unwrap_or(false),
            groups: inner.groups.unwrap_or(false),
            broadcasts: inner.broadcasts.unwrap_or(false),
            bots: inner.bots.unwrap_or(false),
            exclude_muted: inner.exclude_muted.unwrap_or(false),
            exclude_read: inner.exclude_read.unwrap_or(false),
            exclude_archived: inner.exclude_archived.unwrap_or(false),
            has_my_invites: false,
            pinned_peers_count: usize_to_i32(inner.pinned_peers.len()),
            include_peers_count: usize_to_i32(inner.include_peers.len()),
            exclude_peers_count: usize_to_i32(inner.exclude_peers.len()),
        }),
        protocol::dialog_filter::Kind::DialogFilterChatlist(inner) => Some(DialogFilterSummary {
            id: inner.id,
            kind: "dialog_filter_chatlist".to_string(),
            title: text_with_entities_text(inner.title.as_ref()),
            emoticon: inner.emoticon.clone(),
            color: inner.color,
            title_noanimate: inner.title_noanimate.unwrap_or(false),
            contacts: false,
            non_contacts: false,
            groups: false,
            broadcasts: false,
            bots: false,
            exclude_muted: false,
            exclude_read: false,
            exclude_archived: false,
            has_my_invites: inner.has_my_invites.unwrap_or(false),
            pinned_peers_count: usize_to_i32(inner.pinned_peers.len()),
            include_peers_count: usize_to_i32(inner.include_peers.len()),
            exclude_peers_count: 0,
        }),
        protocol::dialog_filter::Kind::DialogFilterDefault(_) => Some(DialogFilterSummary {
            id: 0,
            kind: "dialog_filter_default".to_string(),
            title: String::new(),
            emoticon: None,
            color: None,
            title_noanimate: false,
            contacts: false,
            non_contacts: false,
            groups: false,
            broadcasts: false,
            bots: false,
            exclude_muted: false,
            exclude_read: false,
            exclude_archived: false,
            has_my_invites: false,
            pinned_peers_count: 0,
            include_peers_count: 0,
            exclude_peers_count: 0,
        }),
    }
}

fn extract_dialog_filters_summary(
    response: protocol::MessagesGetDialogFiltersResponse,
) -> Result<Vec<DialogFilterSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getDialogFilters result".into())
        })?;
    let filters = match result {
        protocol::messages_dialog_filters::Kind::MessagesDialogFilters(inner) => inner.filters,
    };
    Ok(filters
        .iter()
        .filter_map(summarize_dialog_filter)
        .collect::<Vec<_>>())
}

fn extract_dialog_filters_count(
    response: protocol::MessagesGetDialogFiltersResponse,
) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getDialogFilters result".into())
        })?;
    let count = match result {
        protocol::messages_dialog_filters::Kind::MessagesDialogFilters(inner) => {
            inner.filters.len()
        }
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_suggested_dialog_filters_summary(
    response: protocol::MessagesGetSuggestedDialogFiltersResponse,
) -> Vec<SuggestedDialogFilterSummary> {
    response
        .result
        .iter()
        .filter_map(|item| {
            let inner = match item.kind.as_ref()? {
                protocol::dialog_filter_suggested::Kind::DialogFilterSuggested(inner) => inner,
            };
            let filter = summarize_dialog_filter(inner.filter.as_ref()?)?;
            Some(SuggestedDialogFilterSummary {
                description: inner.description.clone(),
                filter,
            })
        })
        .collect::<Vec<_>>()
}

fn extract_suggested_dialog_filters_count(
    response: protocol::MessagesGetSuggestedDialogFiltersResponse,
) -> Result<i32> {
    let count = response.result.len();
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_dialog_unread_marks_count(
    response: protocol::MessagesGetDialogUnreadMarksResponse,
) -> Result<i32> {
    let count = response.result.len();
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_dialog_unread_mark(peer: &protocol::DialogPeer) -> Option<DialogUnreadMarkSummary> {
    match peer.kind.as_ref()? {
        protocol::dialog_peer::Kind::DialogPeer(inner) => {
            let peer = inner.peer.as_ref()?;
            match peer.kind.as_ref()? {
                protocol::peer::Kind::PeerUser(value) => Some(DialogUnreadMarkSummary {
                    kind: "user".to_string(),
                    id: value.user_id,
                }),
                protocol::peer::Kind::PeerChat(value) => Some(DialogUnreadMarkSummary {
                    kind: "chat".to_string(),
                    id: value.chat_id,
                }),
                protocol::peer::Kind::PeerChannel(value) => Some(DialogUnreadMarkSummary {
                    kind: "channel".to_string(),
                    id: value.channel_id,
                }),
                _ => None,
            }
        }
        protocol::dialog_peer::Kind::DialogPeerFolder(inner) => Some(DialogUnreadMarkSummary {
            kind: "folder".to_string(),
            id: i64::from(inner.folder_id),
        }),
    }
}

fn extract_dialog_unread_marks_summary(
    response: protocol::MessagesGetDialogUnreadMarksResponse,
) -> Vec<DialogUnreadMarkSummary> {
    response
        .result
        .iter()
        .filter_map(summarize_dialog_unread_mark)
        .collect::<Vec<_>>()
}

fn summarize_peer_kind_and_id(peer: &protocol::Peer) -> Option<(String, i64)> {
    match peer.kind.as_ref()? {
        protocol::peer::Kind::PeerUser(value) => Some(("user".to_string(), value.user_id)),
        protocol::peer::Kind::PeerChat(value) => Some(("chat".to_string(), value.chat_id)),
        protocol::peer::Kind::PeerChannel(value) => Some(("channel".to_string(), value.channel_id)),
        _ => None,
    }
}

fn summarize_saved_dialog(dialog: &protocol::SavedDialog) -> Option<SavedDialogSummary> {
    match dialog.kind.as_ref()? {
        protocol::saved_dialog::Kind::SavedDialog(inner) => {
            let (kind, id) = summarize_peer_kind_and_id(inner.peer.as_ref()?)?;
            Some(SavedDialogSummary {
                kind,
                id,
                top_message: inner.top_message,
                unread_count: 0,
                pinned: inner.pinned.unwrap_or(false),
            })
        }
        protocol::saved_dialog::Kind::MonoForumDialog(inner) => {
            let (kind, id) = summarize_peer_kind_and_id(inner.peer.as_ref()?)?;
            Some(SavedDialogSummary {
                kind: format!("{}_mono_forum", kind),
                id,
                top_message: inner.top_message,
                unread_count: inner.unread_count,
                pinned: false,
            })
        }
    }
}

fn extract_saved_dialogs_summary(
    result: protocol::MessagesSavedDialogs,
) -> Vec<SavedDialogSummary> {
    let Some(kind) = result.kind else {
        return vec![];
    };
    let dialogs = match kind {
        messages_saved_dialogs::Kind::MessagesSavedDialogs(inner) => inner.dialogs,
        messages_saved_dialogs::Kind::MessagesSavedDialogsSlice(inner) => inner.dialogs,
        messages_saved_dialogs::Kind::MessagesSavedDialogsNotModified(_) => vec![],
    };
    dialogs
        .iter()
        .filter_map(summarize_saved_dialog)
        .collect::<Vec<_>>()
}

fn extract_saved_dialogs_count(result: protocol::MessagesSavedDialogs) -> Result<i32> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError("missing messages.SavedDialogs kind".into()))?;
    let count = match kind {
        messages_saved_dialogs::Kind::MessagesSavedDialogs(inner) => inner.dialogs.len(),
        messages_saved_dialogs::Kind::MessagesSavedDialogsSlice(inner) => inner.dialogs.len(),
        messages_saved_dialogs::Kind::MessagesSavedDialogsNotModified(inner) => {
            usize::try_from(inner.count).unwrap_or(0)
        }
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn validate_input_single_media_items(multi_media: &[InputSingleMedia]) -> Result<()> {
    if multi_media.is_empty() {
        return Err(SdkError::InternalError(
            "messages.sendMultiMedia multi_media cannot be empty".into(),
        ));
    }
    for item in multi_media {
        let media_present = matches!(
            item.kind.as_ref(),
            Some(input_single_media::Kind::InputSingleMedia(inner)) if inner.media.is_some()
        );
        if !media_present {
            return Err(SdkError::InternalError(
                "messages.sendMultiMedia item media is required".into(),
            ));
        }
    }
    Ok(())
}

fn extract_sticker_set_search_count(response: MessagesSearchStickerSetsResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.searchStickerSets result".into())
        })?;
    let count = match result {
        messages_found_sticker_sets::Kind::MessagesFoundStickerSets(inner) => inner.sets.len(),
        messages_found_sticker_sets::Kind::MessagesFoundStickerSetsNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_sticker_set_ctor(
    sticker_set: &protocol::StickerSet,
) -> Option<&protocol::StickerSetCtor> {
    match sticker_set.kind.as_ref()? {
        protocol::sticker_set::Kind::StickerSet(inner) => Some(inner),
    }
}

fn sticker_set_covered_kind_and_set(
    covered: &protocol::StickerSetCovered,
) -> Option<(&'static str, &protocol::StickerSetCtor)> {
    let (covered_kind, sticker_set) = match covered.kind.as_ref()? {
        protocol::sticker_set_covered::Kind::StickerSetCovered(inner) => {
            ("covered", inner.set.as_ref()?)
        }
        protocol::sticker_set_covered::Kind::StickerSetMultiCovered(inner) => {
            ("multi_covered", inner.set.as_ref()?)
        }
        protocol::sticker_set_covered::Kind::StickerSetFullCovered(inner) => {
            ("full_covered", inner.set.as_ref()?)
        }
        protocol::sticker_set_covered::Kind::StickerSetNoCovered(inner) => {
            ("no_covered", inner.set.as_ref()?)
        }
    };
    let sticker_set = extract_sticker_set_ctor(sticker_set)?;
    Some((covered_kind, sticker_set))
}

fn summarize_sticker_set_covered(
    covered: &protocol::StickerSetCovered,
) -> Option<StickerSetSearchSummary> {
    let (covered_kind, sticker_set) = sticker_set_covered_kind_and_set(covered)?;
    Some(StickerSetSearchSummary {
        covered_kind: covered_kind.to_string(),
        set_id: sticker_set.id,
        access_hash: sticker_set.access_hash,
        title: sticker_set.title.clone(),
        short_name: sticker_set.short_name.clone(),
        sticker_count: sticker_set.count,
        official: sticker_set.official.unwrap_or(false),
        archived: sticker_set.archived.unwrap_or(false),
        masks: sticker_set.masks.unwrap_or(false),
        emojis: sticker_set.emojis.unwrap_or(false),
    })
}

fn summarize_featured_sticker_set(
    covered: &protocol::StickerSetCovered,
    unread_set_ids: &HashSet<i64>,
    premium: bool,
) -> Option<FeaturedStickerSummary> {
    let (covered_kind, sticker_set) = sticker_set_covered_kind_and_set(covered)?;
    Some(FeaturedStickerSummary {
        covered_kind: covered_kind.to_string(),
        set_id: sticker_set.id,
        access_hash: sticker_set.access_hash,
        title: sticker_set.title.clone(),
        short_name: sticker_set.short_name.clone(),
        sticker_count: sticker_set.count,
        official: sticker_set.official.unwrap_or(false),
        archived: sticker_set.archived.unwrap_or(false),
        masks: sticker_set.masks.unwrap_or(false),
        emojis: sticker_set.emojis.unwrap_or(false),
        unread: unread_set_ids.contains(&sticker_set.id),
        premium,
    })
}

fn summarize_archived_sticker_set(
    covered: &protocol::StickerSetCovered,
) -> Option<ArchivedStickerSummary> {
    let (covered_kind, sticker_set) = sticker_set_covered_kind_and_set(covered)?;
    Some(ArchivedStickerSummary {
        covered_kind: covered_kind.to_string(),
        set_id: sticker_set.id,
        access_hash: sticker_set.access_hash,
        title: sticker_set.title.clone(),
        short_name: sticker_set.short_name.clone(),
        sticker_count: sticker_set.count,
        official: sticker_set.official.unwrap_or(false),
        archived: sticker_set.archived.unwrap_or(false),
        masks: sticker_set.masks.unwrap_or(false),
        emojis: sticker_set.emojis.unwrap_or(false),
    })
}

fn summarize_all_sticker_set(sticker_set: &protocol::StickerSet) -> Option<AllStickerSummary> {
    let sticker_set = extract_sticker_set_ctor(sticker_set)?;
    Some(AllStickerSummary {
        set_id: sticker_set.id,
        access_hash: sticker_set.access_hash,
        title: sticker_set.title.clone(),
        short_name: sticker_set.short_name.clone(),
        sticker_count: sticker_set.count,
        official: sticker_set.official.unwrap_or(false),
        archived: sticker_set.archived.unwrap_or(false),
        masks: sticker_set.masks.unwrap_or(false),
        emojis: sticker_set.emojis.unwrap_or(false),
    })
}

fn extract_sticker_set_search_summary(
    response: MessagesSearchStickerSetsResponse,
) -> Result<Vec<StickerSetSearchSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.searchStickerSets result".into())
        })?;
    let summaries = match result {
        messages_found_sticker_sets::Kind::MessagesFoundStickerSets(inner) => inner
            .sets
            .iter()
            .filter_map(summarize_sticker_set_covered)
            .collect::<Vec<_>>(),
        messages_found_sticker_sets::Kind::MessagesFoundStickerSetsNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_featured_stickers_summary(
    response: MessagesGetFeaturedStickersResponse,
) -> Result<Vec<FeaturedStickerSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getFeaturedStickers result".into())
        })?;
    let summaries = match result {
        messages_featured_stickers::Kind::MessagesFeaturedStickers(inner) => {
            let unread_set_ids = inner.unread.iter().copied().collect::<HashSet<_>>();
            let premium = inner.premium.unwrap_or(false);
            inner
                .sets
                .iter()
                .filter_map(|covered| {
                    summarize_featured_sticker_set(covered, &unread_set_ids, premium)
                })
                .collect::<Vec<_>>()
        }
        messages_featured_stickers::Kind::MessagesFeaturedStickersNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_archived_stickers_summary(
    response: MessagesGetArchivedStickersResponse,
) -> Result<Vec<ArchivedStickerSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getArchivedStickers result".into())
        })?;
    let summaries = match result {
        messages_archived_stickers::Kind::MessagesArchivedStickers(inner) => inner
            .sets
            .iter()
            .filter_map(summarize_archived_sticker_set)
            .collect::<Vec<_>>(),
    };
    Ok(summaries)
}

fn extract_recent_stickers_count(response: MessagesGetRecentStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getRecentStickers result".into())
        })?;
    let count = match result {
        messages_recent_stickers::Kind::MessagesRecentStickers(inner) => inner.stickers.len(),
        messages_recent_stickers::Kind::MessagesRecentStickersNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn recent_sticker_emoticons_for_document(
    packs: &[protocol::StickerPack],
    document_id: i64,
) -> Vec<String> {
    let mut emoticons = Vec::new();
    for pack in packs {
        let Some(pack_kind) = pack.kind.as_ref() else {
            continue;
        };
        let inner = match pack_kind {
            sticker_pack::Kind::StickerPack(inner) => inner,
        };
        if !inner.documents.contains(&document_id) {
            continue;
        }
        if !emoticons.contains(&inner.emoticon) {
            emoticons.push(inner.emoticon.clone());
        }
    }
    emoticons
}

fn summarize_recent_sticker_document(
    document: &protocol::Document,
    date: Option<i32>,
    emoticons: Vec<String>,
) -> Option<RecentStickerSummary> {
    let kind = document.kind.as_ref()?;
    match kind {
        protocol::document::Kind::DocumentEmpty(inner) => Some(RecentStickerSummary {
            document_kind: "empty".to_string(),
            document_id: inner.id,
            access_hash: 0,
            mime_type: String::new(),
            size: 0,
            dc_id: 0,
            file_name: None,
            date,
            emoticons,
        }),
        protocol::document::Kind::Document(inner) => {
            let mut file_name = None;
            for attribute in &inner.attributes {
                let Some(attribute_kind) = attribute.kind.as_ref() else {
                    continue;
                };
                if let protocol::document_attribute::Kind::DocumentAttributeFilename(filename) =
                    attribute_kind
                {
                    if file_name.is_none() {
                        file_name = Some(filename.file_name.clone());
                    }
                }
            }
            Some(RecentStickerSummary {
                document_kind: "document".to_string(),
                document_id: inner.id,
                access_hash: inner.access_hash,
                mime_type: inner.mime_type.clone(),
                size: inner.size,
                dc_id: inner.dc_id,
                file_name,
                date,
                emoticons,
            })
        }
    }
}

fn extract_recent_stickers_summary(
    response: MessagesGetRecentStickersResponse,
) -> Result<Vec<RecentStickerSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getRecentStickers result".into())
        })?;
    let summaries = match result {
        messages_recent_stickers::Kind::MessagesRecentStickers(inner) => inner
            .stickers
            .iter()
            .enumerate()
            .filter_map(|(index, document)| {
                let date = inner.dates.get(index).copied();
                let document_id = document.kind.as_ref().map(|kind| match kind {
                    protocol::document::Kind::DocumentEmpty(inner) => inner.id,
                    protocol::document::Kind::Document(inner) => inner.id,
                });
                let emoticons = document_id
                    .map(|id| recent_sticker_emoticons_for_document(&inner.packs, id))
                    .unwrap_or_default();
                summarize_recent_sticker_document(document, date, emoticons)
            })
            .collect::<Vec<_>>(),
        messages_recent_stickers::Kind::MessagesRecentStickersNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_saved_gifs_count(response: MessagesGetSavedGifsResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getSavedGifs result".into()))?;
    let count = match result {
        messages_saved_gifs::Kind::MessagesSavedGifs(inner) => inner.gifs.len(),
        messages_saved_gifs::Kind::MessagesSavedGifsNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_saved_gif_document(document: &protocol::Document) -> Option<SavedGifSummary> {
    let kind = document.kind.as_ref()?;
    match kind {
        protocol::document::Kind::DocumentEmpty(inner) => Some(SavedGifSummary {
            document_kind: "empty".to_string(),
            document_id: inner.id,
            access_hash: 0,
            mime_type: String::new(),
            size: 0,
            dc_id: 0,
            file_name: None,
        }),
        protocol::document::Kind::Document(inner) => {
            let mut file_name = None;
            for attribute in &inner.attributes {
                let Some(attribute_kind) = attribute.kind.as_ref() else {
                    continue;
                };
                if let protocol::document_attribute::Kind::DocumentAttributeFilename(filename) =
                    attribute_kind
                {
                    if file_name.is_none() {
                        file_name = Some(filename.file_name.clone());
                    }
                }
            }
            Some(SavedGifSummary {
                document_kind: "document".to_string(),
                document_id: inner.id,
                access_hash: inner.access_hash,
                mime_type: inner.mime_type.clone(),
                size: inner.size,
                dc_id: inner.dc_id,
                file_name,
            })
        }
    }
}

fn extract_saved_gifs_summary(
    response: MessagesGetSavedGifsResponse,
) -> Result<Vec<SavedGifSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getSavedGifs result".into()))?;
    let summaries = match result {
        messages_saved_gifs::Kind::MessagesSavedGifs(inner) => inner
            .gifs
            .iter()
            .filter_map(summarize_saved_gif_document)
            .collect::<Vec<_>>(),
        messages_saved_gifs::Kind::MessagesSavedGifsNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_faved_stickers_count(response: MessagesGetFavedStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getFavedStickers result".into())
        })?;
    let count = match result {
        messages_faved_stickers::Kind::MessagesFavedStickers(inner) => inner.stickers.len(),
        messages_faved_stickers::Kind::MessagesFavedStickersNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_faved_sticker_document(
    document: &protocol::Document,
    emoticons: Vec<String>,
) -> Option<FavedStickerSummary> {
    let kind = document.kind.as_ref()?;
    match kind {
        protocol::document::Kind::DocumentEmpty(inner) => Some(FavedStickerSummary {
            document_kind: "empty".to_string(),
            document_id: inner.id,
            access_hash: 0,
            mime_type: String::new(),
            size: 0,
            dc_id: 0,
            file_name: None,
            emoticons,
        }),
        protocol::document::Kind::Document(inner) => {
            let mut file_name = None;
            for attribute in &inner.attributes {
                let Some(attribute_kind) = attribute.kind.as_ref() else {
                    continue;
                };
                if let protocol::document_attribute::Kind::DocumentAttributeFilename(filename) =
                    attribute_kind
                {
                    if file_name.is_none() {
                        file_name = Some(filename.file_name.clone());
                    }
                }
            }
            Some(FavedStickerSummary {
                document_kind: "document".to_string(),
                document_id: inner.id,
                access_hash: inner.access_hash,
                mime_type: inner.mime_type.clone(),
                size: inner.size,
                dc_id: inner.dc_id,
                file_name,
                emoticons,
            })
        }
    }
}

fn extract_faved_stickers_summary(
    response: MessagesGetFavedStickersResponse,
) -> Result<Vec<FavedStickerSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getFavedStickers result".into())
        })?;
    let summaries = match result {
        messages_faved_stickers::Kind::MessagesFavedStickers(inner) => inner
            .stickers
            .iter()
            .filter_map(|document| {
                let document_id = document.kind.as_ref().map(|kind| match kind {
                    protocol::document::Kind::DocumentEmpty(inner) => inner.id,
                    protocol::document::Kind::Document(inner) => inner.id,
                });
                let emoticons = document_id
                    .map(|id| recent_sticker_emoticons_for_document(&inner.packs, id))
                    .unwrap_or_default();
                summarize_faved_sticker_document(document, emoticons)
            })
            .collect::<Vec<_>>(),
        messages_faved_stickers::Kind::MessagesFavedStickersNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_attached_stickers_count(response: MessagesGetAttachedStickersResponse) -> Result<i32> {
    let count = response.result.len();
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_attached_sticker_set(
    covered: &protocol::StickerSetCovered,
) -> Option<AttachedStickerSetSummary> {
    let (covered_kind, sticker_set) = sticker_set_covered_kind_and_set(covered)?;
    Some(AttachedStickerSetSummary {
        covered_kind: covered_kind.to_string(),
        set_id: sticker_set.id,
        access_hash: sticker_set.access_hash,
        title: sticker_set.title.clone(),
        short_name: sticker_set.short_name.clone(),
        sticker_count: sticker_set.count,
        official: sticker_set.official.unwrap_or(false),
        archived: sticker_set.archived.unwrap_or(false),
        masks: sticker_set.masks.unwrap_or(false),
        emojis: sticker_set.emojis.unwrap_or(false),
    })
}

fn extract_attached_stickers_summary(
    response: MessagesGetAttachedStickersResponse,
) -> Result<Vec<AttachedStickerSetSummary>> {
    let summaries = response
        .result
        .iter()
        .filter_map(summarize_attached_sticker_set)
        .collect::<Vec<_>>();
    Ok(summaries)
}

fn extract_featured_stickers_count(response: MessagesGetFeaturedStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getFeaturedStickers result".into())
        })?;
    let count = match result {
        messages_featured_stickers::Kind::MessagesFeaturedStickers(inner) => inner.sets.len(),
        messages_featured_stickers::Kind::MessagesFeaturedStickersNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_archived_stickers_count(response: MessagesGetArchivedStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getArchivedStickers result".into())
        })?;
    let count = match result {
        messages_archived_stickers::Kind::MessagesArchivedStickers(inner) => inner.sets.len(),
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_all_stickers_count(response: MessagesGetAllStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getAllStickers result".into()))?;
    let count = match result {
        messages_all_stickers::Kind::MessagesAllStickers(inner) => inner.sets.len(),
        messages_all_stickers::Kind::MessagesAllStickersNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_all_stickers_summary(
    response: MessagesGetAllStickersResponse,
) -> Result<Vec<AllStickerSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getAllStickers result".into()))?;
    let summaries = match result {
        messages_all_stickers::Kind::MessagesAllStickers(inner) => inner
            .sets
            .iter()
            .filter_map(summarize_all_sticker_set)
            .collect::<Vec<_>>(),
        messages_all_stickers::Kind::MessagesAllStickersNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_sticker_set_documents_count(response: MessagesGetStickerSetResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getStickerSet result".into()))?;
    let count = match result {
        messages_sticker_set::Kind::MessagesStickerSet(inner) => inner.documents.len(),
        messages_sticker_set::Kind::MessagesStickerSetNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_sticker_set_document(
    document: &protocol::Document,
    emoticons: Vec<String>,
) -> Option<StickerSetDocumentSummary> {
    let kind = document.kind.as_ref()?;
    match kind {
        protocol::document::Kind::DocumentEmpty(inner) => Some(StickerSetDocumentSummary {
            document_kind: "empty".to_string(),
            document_id: inner.id,
            access_hash: 0,
            mime_type: String::new(),
            size: 0,
            dc_id: 0,
            file_name: None,
            emoticons,
        }),
        protocol::document::Kind::Document(inner) => {
            let mut file_name = None;
            for attribute in &inner.attributes {
                let Some(attribute_kind) = attribute.kind.as_ref() else {
                    continue;
                };
                if let protocol::document_attribute::Kind::DocumentAttributeFilename(filename) =
                    attribute_kind
                {
                    if file_name.is_none() {
                        file_name = Some(filename.file_name.clone());
                    }
                }
            }
            Some(StickerSetDocumentSummary {
                document_kind: "document".to_string(),
                document_id: inner.id,
                access_hash: inner.access_hash,
                mime_type: inner.mime_type.clone(),
                size: inner.size,
                dc_id: inner.dc_id,
                file_name,
                emoticons,
            })
        }
    }
}

fn extract_sticker_set_documents_summary(
    response: MessagesGetStickerSetResponse,
) -> Result<Vec<StickerSetDocumentSummary>> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getStickerSet result".into()))?;
    let summaries = match result {
        messages_sticker_set::Kind::MessagesStickerSet(inner) => inner
            .documents
            .iter()
            .filter_map(|document| {
                let document_id = document.kind.as_ref().map(|kind| match kind {
                    protocol::document::Kind::DocumentEmpty(inner) => inner.id,
                    protocol::document::Kind::Document(inner) => inner.id,
                });
                let emoticons = document_id
                    .map(|id| recent_sticker_emoticons_for_document(&inner.packs, id))
                    .unwrap_or_default();
                summarize_sticker_set_document(document, emoticons)
            })
            .collect::<Vec<_>>(),
        messages_sticker_set::Kind::MessagesStickerSetNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_mask_stickers_count(response: MessagesGetMaskStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| SdkError::InternalError("missing messages.getMaskStickers result".into()))?;
    let count = match result {
        messages_all_stickers::Kind::MessagesAllStickers(inner) => inner.sets.len(),
        messages_all_stickers::Kind::MessagesAllStickersNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_mask_stickers_summary(
    response: MessagesGetMaskStickersResponse,
) -> Result<Vec<AllStickerSummary>> {
    extract_all_stickers_summary(MessagesGetAllStickersResponse {
        result: response.result,
    })
}

fn extract_emoji_stickers_count(response: MessagesGetEmojiStickersResponse) -> Result<i32> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiStickers result".into())
        })?;
    let count = match result {
        messages_all_stickers::Kind::MessagesAllStickers(inner) => inner.sets.len(),
        messages_all_stickers::Kind::MessagesAllStickersNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_emoji_stickers_summary(
    response: MessagesGetEmojiStickersResponse,
) -> Result<Vec<AllStickerSummary>> {
    extract_all_stickers_summary(MessagesGetAllStickersResponse {
        result: response.result,
    })
}

fn extract_reactions_count(result: protocol::MessagesReactions, method: &str) -> Result<i32> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError(format!("missing {method} result kind")))?;
    let count = match kind {
        messages_reactions::Kind::MessagesReactions(inner) => inner.reactions.len(),
        messages_reactions::Kind::MessagesReactionsNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_reaction(reaction: &Reaction) -> ReactionSummary {
    match reaction.kind.as_ref() {
        Some(protocol::reaction::Kind::ReactionEmoji(inner)) => ReactionSummary {
            reaction_kind: "emoji".to_string(),
            emoticon: Some(inner.emoticon.clone()),
            document_id: None,
        },
        Some(protocol::reaction::Kind::ReactionCustomEmoji(inner)) => ReactionSummary {
            reaction_kind: "custom_emoji".to_string(),
            emoticon: None,
            document_id: Some(inner.document_id),
        },
        Some(protocol::reaction::Kind::ReactionPaid(_)) => ReactionSummary {
            reaction_kind: "paid".to_string(),
            emoticon: None,
            document_id: None,
        },
        Some(protocol::reaction::Kind::ReactionEmpty(_)) | None => ReactionSummary {
            reaction_kind: "empty".to_string(),
            emoticon: None,
            document_id: None,
        },
    }
}

fn extract_reactions_summary(
    result: protocol::MessagesReactions,
    method: &str,
) -> Result<Vec<ReactionSummary>> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError(format!("missing {method} result kind")))?;
    let summaries = match kind {
        messages_reactions::Kind::MessagesReactions(inner) => inner
            .reactions
            .iter()
            .map(summarize_reaction)
            .collect::<Vec<_>>(),
        messages_reactions::Kind::MessagesReactionsNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_custom_emoji_documents_count(
    response: MessagesGetCustomEmojiDocumentsResponse,
) -> Result<i32> {
    let count = response.result.len();
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_custom_emoji_document(
    document: &protocol::Document,
) -> Option<CustomEmojiDocumentSummary> {
    let kind = document.kind.as_ref()?;
    match kind {
        protocol::document::Kind::DocumentEmpty(inner) => Some(CustomEmojiDocumentSummary {
            document_kind: "empty".to_string(),
            document_id: inner.id,
            access_hash: 0,
            mime_type: String::new(),
            size: 0,
            dc_id: 0,
            file_name: None,
            custom_emoji_alt: None,
            custom_emoji_free: None,
            custom_emoji_text_color: None,
        }),
        protocol::document::Kind::Document(inner) => {
            let mut file_name = None;
            let mut custom_emoji_alt = None;
            let mut custom_emoji_free = None;
            let mut custom_emoji_text_color = None;
            for attribute in &inner.attributes {
                let Some(attribute_kind) = attribute.kind.as_ref() else {
                    continue;
                };
                match attribute_kind {
                    protocol::document_attribute::Kind::DocumentAttributeFilename(filename) => {
                        if file_name.is_none() {
                            file_name = Some(filename.file_name.clone());
                        }
                    }
                    protocol::document_attribute::Kind::DocumentAttributeCustomEmoji(
                        custom_emoji,
                    ) => {
                        if custom_emoji_alt.is_none() {
                            custom_emoji_alt = Some(custom_emoji.alt.clone());
                        }
                        if custom_emoji_free.is_none() {
                            custom_emoji_free = custom_emoji.free;
                        }
                        if custom_emoji_text_color.is_none() {
                            custom_emoji_text_color = custom_emoji.text_color;
                        }
                    }
                    _ => {}
                }
            }
            Some(CustomEmojiDocumentSummary {
                document_kind: "document".to_string(),
                document_id: inner.id,
                access_hash: inner.access_hash,
                mime_type: inner.mime_type.clone(),
                size: inner.size,
                dc_id: inner.dc_id,
                file_name,
                custom_emoji_alt,
                custom_emoji_free,
                custom_emoji_text_color,
            })
        }
    }
}

fn extract_custom_emoji_documents_summary(
    response: MessagesGetCustomEmojiDocumentsResponse,
) -> Result<Vec<CustomEmojiDocumentSummary>> {
    let summaries = response
        .result
        .iter()
        .filter_map(summarize_custom_emoji_document)
        .collect::<Vec<_>>();
    Ok(summaries)
}

fn extract_emoji_groups_count(result: protocol::MessagesEmojiGroups, method: &str) -> Result<i32> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError(format!("missing {method} result kind")))?;
    let count = match kind {
        messages_emoji_groups::Kind::MessagesEmojiGroups(inner) => inner.groups.len(),
        messages_emoji_groups::Kind::MessagesEmojiGroupsNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn summarize_emoji_group(group: &protocol::EmojiGroup) -> Option<EmojiGroupSummary> {
    let kind = group.kind.as_ref()?;
    match kind {
        protocol::emoji_group::Kind::EmojiGroup(inner) => Some(EmojiGroupSummary {
            group_kind: "standard".to_string(),
            title: inner.title.clone(),
            icon_emoji_id: inner.icon_emoji_id,
            emoticons_count: i32::try_from(inner.emoticons.len()).unwrap_or(i32::MAX),
            emoticons: inner.emoticons.clone(),
        }),
        protocol::emoji_group::Kind::EmojiGroupGreeting(inner) => Some(EmojiGroupSummary {
            group_kind: "greeting".to_string(),
            title: inner.title.clone(),
            icon_emoji_id: inner.icon_emoji_id,
            emoticons_count: i32::try_from(inner.emoticons.len()).unwrap_or(i32::MAX),
            emoticons: inner.emoticons.clone(),
        }),
        protocol::emoji_group::Kind::EmojiGroupPremium(inner) => Some(EmojiGroupSummary {
            group_kind: "premium".to_string(),
            title: inner.title.clone(),
            icon_emoji_id: inner.icon_emoji_id,
            emoticons_count: 0,
            emoticons: vec![],
        }),
    }
}

fn extract_emoji_groups_summary(
    result: protocol::MessagesEmojiGroups,
    method: &str,
) -> Result<Vec<EmojiGroupSummary>> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError(format!("missing {method} result kind")))?;
    let summaries = match kind {
        messages_emoji_groups::Kind::MessagesEmojiGroups(inner) => inner
            .groups
            .iter()
            .filter_map(summarize_emoji_group)
            .collect::<Vec<_>>(),
        messages_emoji_groups::Kind::MessagesEmojiGroupsNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_emoji_list_count(result: protocol::EmojiList, method: &str) -> Result<i32> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError(format!("missing {method} result kind")))?;
    let count = match kind {
        emoji_list::Kind::EmojiList(inner) => inner.document_id.len(),
        emoji_list::Kind::EmojiListNotModified(_) => 0,
    };
    Ok(i32::try_from(count).unwrap_or(i32::MAX))
}

fn extract_emoji_list_summary(
    result: protocol::EmojiList,
    method: &str,
) -> Result<Vec<EmojiListDocumentSummary>> {
    let kind = result
        .kind
        .ok_or_else(|| SdkError::InternalError(format!("missing {method} result kind")))?;
    let summaries = match kind {
        emoji_list::Kind::EmojiList(inner) => inner
            .document_id
            .iter()
            .copied()
            .map(|document_id| EmojiListDocumentSummary {
                list_kind: "emoji_list".to_string(),
                document_id,
            })
            .collect::<Vec<_>>(),
        emoji_list::Kind::EmojiListNotModified(_) => vec![],
    };
    Ok(summaries)
}

fn extract_uploaded_encrypted_file_id(
    response: MessagesUploadEncryptedFileResponse,
) -> Result<i64> {
    let result = response
        .result
        .and_then(|value| value.kind)
        .ok_or_else(|| {
            SdkError::InternalError("missing messages.uploadEncryptedFile result".into())
        })?;
    let id = match result {
        encrypted_file::Kind::EncryptedFile(inner) => inner.id,
        encrypted_file::Kind::EncryptedFileEmpty(_) => 0,
    };
    Ok(id)
}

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

// ============================================================================
// Peer 类型
// ============================================================================

/// 对话对端类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerType {
    /// 1:1 私聊
    User,
    /// ≤200 人群组（写扩散）
    Chat,
    /// 频道/超大群（读扩散）
    Channel,
}

/// 对端标识
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerId {
    pub peer_type: PeerType,
    pub id: i64,
    pub access_hash: i64,
}

#[derive(Debug, Clone)]
pub struct FeedMediaPublishOptions {
    pub feed_id: String,
    pub content_kind: FeedContentKindValue,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub caption: Option<String>,
    pub payload: Option<Vec<u8>>,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
}

impl FeedMediaPublishOptions {
    fn normalize(self) -> Result<Self> {
        let feed_id = self.feed_id.trim().to_string();
        if feed_id.is_empty() {
            return Err(SdkError::InternalError("feed_id cannot be empty".into()));
        }
        if self.source_channel_id.is_some() ^ self.source_message_id.is_some() {
            return Err(SdkError::InternalError(
                "source_channel_id/source_message_id must both be set or both be empty".into(),
            ));
        }
        if self.source_channel_id.is_some_and(|value| value <= 0) {
            return Err(SdkError::InternalError(
                "source_channel_id must be positive".into(),
            ));
        }
        if self.source_message_id.is_some_and(|value| value <= 0) {
            return Err(SdkError::InternalError(
                "source_message_id must be positive".into(),
            ));
        }
        Ok(Self {
            feed_id,
            content_kind: self.content_kind,
            title: normalize_optional_string(self.title),
            summary: normalize_optional_string(self.summary),
            caption: normalize_optional_string(self.caption),
            payload: self.payload,
            source_channel_id: self.source_channel_id,
            source_message_id: self.source_message_id,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ChannelForwardMessagesOptions {
    pub from_channel_id: i64,
    pub from_access_hash: i64,
    pub message_ids: Vec<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum MatchmakingStatusFilter {
    Waiting,
    InProgress,
    Finished,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum MatchmakingSortOption {
    Recent,
    StartTime,
    OpenSeats,
    Recommended,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MatchmakingCardOptions {
    pub rank_requirement: Option<String>,
    pub voice_preference: Option<String>,
    pub goal: Option<String>,
    pub requirements: Option<String>,
    pub region: Option<String>,
    pub language: Option<String>,
    pub start_time: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchmakingCreateOptions {
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub start_time: Option<i64>,
    pub total_seats: i32,
    pub template_id: Option<i64>,
    pub card_options: Option<MatchmakingCardOptions>,
    pub metadata_json: Option<String>,
}

impl Default for MatchmakingCreateOptions {
    fn default() -> Self {
        Self {
            title: String::new(),
            game: String::new(),
            mode: None,
            rank: None,
            start_time: None,
            total_seats: 10,
            template_id: None,
            card_options: None,
            metadata_json: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MatchmakingSearchOptions {
    pub game: Option<String>,
    pub mode: Option<String>,
    pub status: Option<MatchmakingStatusFilter>,
    pub sort: Option<MatchmakingSortOption>,
    pub preferred_creator_ids: Vec<i64>,
    pub creator_id: Option<i64>,
    pub has_open_seats: Option<bool>,
    pub start_time_after: Option<i64>,
    pub start_time_before: Option<i64>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
}

pub type MatchmakingCreateResponse = UkMatchmakingCreateResponse;
pub type MatchmakingActionResponse = UkMatchmakingActionResponse;
pub type MatchmakingGetResponse = UkMatchmakingGetResponse;
pub type MatchmakingSearchResponse = UkMatchmakingSearchResponse;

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

fn normalize_preferred_creator_ids(values: Vec<i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| *value > 0)
        .filter(|value| seen.insert(*value))
        .collect()
}

// ============================================================================
// AccountSession（账户安全辅助）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmpPasswordToken {
    pub tmp_password: Vec<u8>,
    pub valid_until: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssistantCommandOptions {
    pub argument: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantCommandResponse {
    pub command: String,
    pub text: String,
    pub action: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotCommandInfo {
    pub command: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogFilterSummary {
    pub id: i32,
    pub kind: String,
    pub title: String,
    pub emoticon: Option<String>,
    pub color: Option<i32>,
    pub title_noanimate: bool,
    pub contacts: bool,
    pub non_contacts: bool,
    pub groups: bool,
    pub broadcasts: bool,
    pub bots: bool,
    pub exclude_muted: bool,
    pub exclude_read: bool,
    pub exclude_archived: bool,
    pub has_my_invites: bool,
    pub pinned_peers_count: i32,
    pub include_peers_count: i32,
    pub exclude_peers_count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuggestedDialogFilterSummary {
    pub description: String,
    pub filter: DialogFilterSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogUnreadMarkSummary {
    pub kind: String,
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedDialogSummary {
    pub kind: String,
    pub id: i64,
    pub top_message: i32,
    pub unread_count: i32,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatListSummary {
    pub total: i64,
    pub page: i32,
    pub page_size: i32,
    pub count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerDialogSummary {
    pub kind: String,
    pub id: i64,
    pub top_message: i32,
    pub unread_count: i32,
    pub unread_mentions_count: i32,
    pub unread_reactions_count: i32,
    pub pinned: bool,
    pub unread_mark: bool,
    pub folder_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageViewSummary {
    pub message_id: i64,
    pub views: i32,
    pub forwards: i32,
    pub replies: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelParticipantSummary {
    pub user_id: i64,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelParticipantsSummary {
    pub total_count: i32,
    pub participants: Vec<ChannelParticipantSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeaturedStickerSummary {
    pub covered_kind: String,
    pub set_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub short_name: String,
    pub sticker_count: i32,
    pub official: bool,
    pub archived: bool,
    pub masks: bool,
    pub emojis: bool,
    pub unread: bool,
    pub premium: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchivedStickerSummary {
    pub covered_kind: String,
    pub set_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub short_name: String,
    pub sticker_count: i32,
    pub official: bool,
    pub archived: bool,
    pub masks: bool,
    pub emojis: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllStickerSummary {
    pub set_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub short_name: String,
    pub sticker_count: i32,
    pub official: bool,
    pub archived: bool,
    pub masks: bool,
    pub emojis: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StickerSetDocumentSummary {
    pub document_kind: String,
    pub document_id: i64,
    pub access_hash: i64,
    pub mime_type: String,
    pub size: i64,
    pub dc_id: i32,
    pub file_name: Option<String>,
    pub emoticons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachedStickerSetSummary {
    pub covered_kind: String,
    pub set_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub short_name: String,
    pub sticker_count: i32,
    pub official: bool,
    pub archived: bool,
    pub masks: bool,
    pub emojis: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentStickerSummary {
    pub document_kind: String,
    pub document_id: i64,
    pub access_hash: i64,
    pub mime_type: String,
    pub size: i64,
    pub dc_id: i32,
    pub file_name: Option<String>,
    pub date: Option<i32>,
    pub emoticons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedGifSummary {
    pub document_kind: String,
    pub document_id: i64,
    pub access_hash: i64,
    pub mime_type: String,
    pub size: i64,
    pub dc_id: i32,
    pub file_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavedStickerSummary {
    pub document_kind: String,
    pub document_id: i64,
    pub access_hash: i64,
    pub mime_type: String,
    pub size: i64,
    pub dc_id: i32,
    pub file_name: Option<String>,
    pub emoticons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReactionSummary {
    pub reaction_kind: String,
    pub emoticon: Option<String>,
    pub document_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomEmojiDocumentSummary {
    pub document_kind: String,
    pub document_id: i64,
    pub access_hash: i64,
    pub mime_type: String,
    pub size: i64,
    pub dc_id: i32,
    pub file_name: Option<String>,
    pub custom_emoji_alt: Option<String>,
    pub custom_emoji_free: Option<bool>,
    pub custom_emoji_text_color: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmojiGroupSummary {
    pub group_kind: String,
    pub title: String,
    pub icon_emoji_id: i64,
    pub emoticons_count: i32,
    pub emoticons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmojiListDocumentSummary {
    pub list_kind: String,
    pub document_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StickerSetSearchSummary {
    pub covered_kind: String,
    pub set_id: i64,
    pub access_hash: i64,
    pub title: String,
    pub short_name: String,
    pub sticker_count: i32,
    pub official: bool,
    pub archived: bool,
    pub masks: bool,
    pub emojis: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscussionSummary {
    pub message_count: i32,
    pub message_ids: Vec<i32>,
    pub max_id: i32,
    pub read_inbox_max_id: i32,
    pub read_outbox_max_id: i32,
    pub unread_count: i32,
    pub related_chats_count: i32,
    pub related_users_count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplySummary {
    pub message_kind: String,
    pub message_id: i32,
    pub peer_kind: String,
    pub peer_id: i64,
    pub from_kind: String,
    pub from_id: i64,
    pub date: i32,
    pub has_reply_marker: bool,
    pub payload_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentLocationSummary {
    pub message_kind: String,
    pub message_id: i32,
    pub peer_kind: String,
    pub peer_id: i64,
    pub from_kind: String,
    pub from_id: i64,
    pub date: i32,
    pub has_location_marker: bool,
    pub payload_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnreadMentionSummary {
    pub message_kind: String,
    pub message_id: i32,
    pub peer_kind: String,
    pub peer_id: i64,
    pub from_kind: String,
    pub from_id: i64,
    pub date: i32,
    pub has_mention_marker: bool,
    pub payload_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerSettingsSummary {
    pub related_chats_count: i32,
    pub related_users_count: i32,
    pub report_spam: bool,
    pub add_contact: bool,
    pub block_contact: bool,
    pub share_contact: bool,
    pub need_contacts_exception: bool,
    pub autoarchived: bool,
    pub invite_members: bool,
    pub request_chat_broadcast: bool,
    pub business_bot_paused: bool,
    pub business_bot_can_reply: bool,
}
