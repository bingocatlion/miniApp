//! Shared compatibility group details and member projection.

use std::collections::BTreeMap;

use im_protocol::protocol::{
    chat_full, chat_participant, chat_participants, messages_chat_full, photo, user, Chat,
    ChatFull, ChatFullCtor, ChatParticipant, ChatParticipantAdminCtor, ChatParticipantCreatorCtor,
    ChatParticipantCtor, ChatParticipants, ChatParticipantsCtor, MessagesChatFull,
    MessagesChatFullCtor, MessagesGetFullChatRequest, MessagesGetFullChatResponse,
    PeerNotifySettings, Photo, PhotoEmptyCtor, User, UserEmptyCtor,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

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
    .encode_to_vec()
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
