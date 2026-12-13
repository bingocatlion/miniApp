//! Shared compatibility group details and member projection.

use std::collections::{BTreeMap, HashMap};

use im_protocol::protocol::{
    chat, chat_full, chat_participant, chat_participants, chat_photo, messages_chat_full,
    messages_chats, peer_notify_settings, photo, user, Chat, ChatCtor, ChatFull, ChatFullCtor,
    ChatParticipant, ChatParticipantAdminCtor, ChatParticipantCreatorCtor, ChatParticipantCtor,
    ChatParticipants, ChatParticipantsCtor, ChatPhoto, ChatPhotoEmptyCtor, MessagesChatFull,
    MessagesChatFullCtor, MessagesChats, MessagesChatsCtor, MessagesGetChatsRequest,
    MessagesGetChatsResponse, MessagesGetFullChatRequest, MessagesGetFullChatResponse,
    PeerNotifySettings, PeerNotifySettingsCtor, Photo, PhotoEmptyCtor, User, UserEmptyCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::tenant_scope::AuthenticatedAppScope;

/// Reads a batch from the caller's application-scoped group list.
pub fn read_chat_batch<Row>(
    context: &RpcContext,
    params: &[u8],
    load_allowed: impl FnOnce(i64, i64) -> ProtocolResult<Vec<Row>>,
    visible_id: impl Fn(&Row) -> Option<i64>,
    project: impl Fn(&Row) -> Chat,
) -> ProtocolResult<Vec<u8>> {
    let caller_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let app_id = context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".into(),
        })?;
    let request = MessagesGetChatsRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.id.len() > 200 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "chat id batch size cannot exceed 200".into(),
        });
    }
    let mut allowed: HashMap<_, _> = load_allowed(app_id, caller_id)?
        .into_iter()
        .filter_map(|row| visible_id(&row).map(|id| (id, row)))
        .collect();
    let chats: Vec<_> = request
        .id
        .into_iter()
        .filter(|id| *id > 0)
        .filter_map(|id| allowed.remove(&id))
        .map(|row| project(&row))
        .collect();
    tracing::debug!(app_id, returned = chats.len(), "read scoped chat batch");
    Ok(MessagesGetChatsResponse {
        result: Some(MessagesChats {
            kind: Some(messages_chats::Kind::MessagesChats(MessagesChatsCtor {
                chats,
            })),
        }),
    }
    .encode_to_vec())
}

/// The group fields used by the full details response.
pub struct FullChatDetails<'a> {
    pub id: i64,
    pub creator_id: i64,
    pub about: &'a str,
    pub pts: i64,
}

/// Roles supported by the compatibility group participant constructors.
pub enum FullChatMemberRole {
    Creator,
    Admin,
    Member,
}

/// The authorized member fields needed for the legacy wire projection.
pub struct FullChatMember {
    pub user_id: i64,
    pub role: FullChatMemberRole,
    pub inviter_id: Option<i64>,
    pub joined_at_seconds: i64,
}

/// The data required for an authorized group details response.
pub struct FullChatRecord {
    pub summary: Chat,
    pub id: i64,
    pub creator_id: i64,
    pub about: Option<String>,
    pub pts: i64,
}

/// Application-scoped storage used by the compatibility group details RPC.
pub trait FullChatReadHost {
    /// Confirms the application belongs to the authenticated tenant.
    fn require_tenant_app(&self, scope: AuthenticatedAppScope) -> ProtocolResult<()>;

    /// Checks the caller's membership in the requested group.
    fn is_member(&self, scope: AuthenticatedAppScope, chat_id: i64) -> ProtocolResult<bool>;

    /// Loads a non-deleted group summary and its full details.
    fn read_chat(
        &self,
        scope: AuthenticatedAppScope,
        chat_id: i64,
    ) -> ProtocolResult<Option<FullChatRecord>>;

    /// Reads the group's complete roster in the same application scope.
    fn read_members(
        &self,
        scope: AuthenticatedAppScope,
        chat_id: i64,
    ) -> ProtocolResult<Vec<FullChatMember>>;
}

/// Authorizes a full group read and encodes the original details response.
pub fn read_full_chat(
    host: &impl FullChatReadHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let scope = AuthenticatedAppScope::from_context(context)?;
    host.require_tenant_app(scope)?;
    let chat_id = decode_full_chat_id(params)?;
    if !host.is_member(scope, chat_id)? {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "chat access denied".into(),
        });
    }
    let chat = host
        .read_chat(scope, chat_id)?
        .ok_or_else(|| ProtocolError::RpcError {
            code: 404,
            message: "chat not found".into(),
        })?;
    let members = host.read_members(scope, chat_id)?;
    tracing::debug!(
        app_id = scope.app_id,
        chat_id,
        member_count = members.len(),
        "read scoped chat details"
    );
    Ok(full_chat_response(
        FullChatDetails {
            id: chat.id,
            creator_id: chat.creator_id,
            about: chat.about.as_deref().unwrap_or_default(),
            pts: chat.pts,
        },
        chat.summary,
        members,
        PeerNotifySettings {
            kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
                PeerNotifySettingsCtor::default(),
            )),
        },
    ))
}

/// Projects the legacy group summary used by group reads and chat responses.
pub fn chat_summary(
    id: i64,
    title: &str,
    participant_count: i32,
    created_at: i64,
    pts: i64,
) -> Chat {
    Chat {
        kind: Some(chat::Kind::Chat(ChatCtor {
            id,
            title: title.into(),
            photo: Some(ChatPhoto {
                kind: Some(chat_photo::Kind::ChatPhotoEmpty(ChatPhotoEmptyCtor {})),
            }),
            participants_count: participant_count.max(0),
            date: wire_i32(created_at),
            version: wire_i32(pts),
            ..Default::default()
        })),
    }
}

/// Decodes the original selector and rejects invalid group IDs.
pub fn decode_full_chat_id(params: &[u8]) -> ProtocolResult<i64> {
    let request = MessagesGetFullChatRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.chat_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "chat_id must be positive".into(),
        });
    }
    Ok(request.chat_id)
}

/// Reads an authorized roster in pages, resolving repeated member IDs in user-ID order.
pub fn collect_roster<T>(
    mut load: impl FnMut(u32, u32) -> ProtocolResult<(Vec<T>, i64)>,
    user_id: impl Fn(&T) -> i64,
) -> ProtocolResult<Vec<T>> {
    let mut by_user = BTreeMap::new();
    let page_size = 200;
    let mut page = 1_u32;
    loop {
        let (rows, total) = load(page, page_size)?;
        let empty = rows.is_empty();
        by_user.extend(rows.into_iter().map(|member| (user_id(&member), member)));
        if empty || i64::from(page) * i64::from(page_size) >= total {
            break;
        }
        page = page
            .checked_add(1)
            .ok_or_else(|| ProtocolError::InternalError("member page overflow".into()))?;
    }
    Ok(by_user.into_values().collect())
}

/// Encodes the full group response from the authorized summary and member projection.
pub fn full_chat_response(
    details: FullChatDetails<'_>,
    summary: Chat,
    members: impl IntoIterator<Item = FullChatMember>,
    notify_settings: PeerNotifySettings,
) -> Vec<u8> {
    build_full_chat_response(details, summary, members, notify_settings).encode_to_vec()
}

/// Builds the unchanged legacy result so negotiated callers can attach their exact revision fields.
pub fn build_full_chat_response(
    details: FullChatDetails<'_>,
    summary: Chat,
    members: impl IntoIterator<Item = FullChatMember>,
    notify_settings: PeerNotifySettings,
) -> MessagesGetFullChatResponse {
    let (participants, users) = members
        .into_iter()
        .map(|member| {
            let user = User {
                kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id: member.user_id })),
            };
            (wire_member(member, details.creator_id), user)
        })
        .unzip();
    let full_chat = ChatFull {
        kind: Some(chat_full::Kind::ChatFull(ChatFullCtor {
            id: details.id,
            about: details.about.into(),
            participants: Some(ChatParticipants {
                kind: Some(chat_participants::Kind::ChatParticipants(
                    ChatParticipantsCtor {
                        chat_id: details.id,
                        participants,
                        version: wire_i32(details.pts),
                    },
                )),
            }),
            chat_photo: Some(Photo {
                kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id: 0 })),
            }),
            notify_settings: Some(notify_settings),
            ..Default::default()
        })),
    };
    MessagesGetFullChatResponse {
        revision: None,
        member_revision: None,
        result: Some(MessagesChatFull {
            kind: Some(messages_chat_full::Kind::MessagesChatFull(
                MessagesChatFullCtor {
                    full_chat: Some(full_chat),
                    chats: vec![summary],
                    users,
                },
            )),
        }),
    }
}

/// Keeps the legacy constructor, inviter fallback and timestamp for each member role.
fn wire_member(member: FullChatMember, creator_id: i64) -> ChatParticipant {
    let user_id = member.user_id;
    let inviter_id = member.inviter_id.unwrap_or(creator_id);
    let date = wire_i32(member.joined_at_seconds);
    let kind = match member.role {
        FullChatMemberRole::Creator => {
            chat_participant::Kind::ChatParticipantCreator(ChatParticipantCreatorCtor { user_id })
        }
        FullChatMemberRole::Admin => {
            chat_participant::Kind::ChatParticipantAdmin(ChatParticipantAdminCtor {
                user_id,
                inviter_id,
                date,
            })
        }
        FullChatMemberRole::Member => {
            chat_participant::Kind::ChatParticipant(ChatParticipantCtor {
                user_id,
                inviter_id,
                date,
            })
        }
    };
    ChatParticipant { kind: Some(kind) }
}

/// Fits stored positions and timestamps to the compatibility wire width.
fn wire_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
