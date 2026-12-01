//! messages.getFullChat / getMessages / getMessagesViews / getChats handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use mp_im::routing::chat_details::{
    collect_roster, decode_full_chat_id, full_chat_response, FullChatDetails, FullChatMember,
    FullChatMemberRole,
};
use mp_im::routing::history::lookup::{get_messages, MessageLookupScope};
use mp_im::routing::history::views::LegacyViewsQuery;

pub struct MessagesGetFullChatHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetFullChatHandler {
    /// Creates a new `MessagesGetFullChatHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            chat_repo,
            chat_participant_repo,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetFullChatHandler {
    /// Authorizes group metadata and each member page in the connection's application.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let chat_id = decode_full_chat_id(params)?;
        let is_member = block_on_repo(
            self.chat_participant_repo
                .is_member_for_app(app_id, chat_id, caller_id),
        )?;
        if !is_member {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "chat access denied".into(),
            });
        }
        let chat = block_on_repo(self.chat_repo.find_by_id_for_app(app_id, chat_id))?
            .filter(|chat| chat.deleted_at.is_none())
            .ok_or_else(|| ProtocolError::RpcError {
                code: 404,
                message: "chat not found".into(),
            })?;
        let participants = collect_roster(
            |page, page_size| {
                let result = block_on_repo(self.chat_participant_repo.list_by_chat_for_app(
                    app_id,
                    chat_id,
                    Pagination::new(page, page_size),
                ))?;
                Ok((result.items, result.total))
            },
            |member| member.user_id,
        )?;
        debug!(
            app_id,
            chat_id,
            member_count = participants.len(),
            "read scoped chat details"
        );
        let members = participants.into_iter().map(|participant| FullChatMember {
            user_id: participant.user_id,
            role: match participant.role {
                ParticipantRole::Creator => FullChatMemberRole::Creator,
                ParticipantRole::Admin => FullChatMemberRole::Admin,
                ParticipantRole::Member => FullChatMemberRole::Member,
            },
            inviter_id: participant.inviter_id,
            joined_at_seconds: participant.joined_at.timestamp(),
        });
        Ok(full_chat_response(
            FullChatDetails {
                id: chat.id,
                creator_id: chat.creator_id,
                about: chat.about.as_deref().unwrap_or_default(),
                pts: chat.pts,
            },
            to_chat_result(&chat),
            members,
            default_peer_notify_settings(),
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetfullchat as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetMessagesHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
}

impl MessagesGetMessagesHandler {
    /// Creates a new `MessagesGetMessagesHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            chat_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
        }
    }
}

impl MessagesGetMessagesHandler {
    /// Looks up recent rows, including legacy records without a native protocol ID.
    fn recent_messages(
        &self,
        scope: MessageLookupScope,
        ids: &[i32],
    ) -> ProtocolResult<HashMap<i32, UkMessage>> {
        let MessageLookupScope { app_id, user_id } = scope;
        let requested: HashSet<_> = ids.iter().copied().collect();
        let mut found = HashMap::new();
        let own = block_on_repo(
            self.message_repo
                .find_by_user(user_id, Pagination::new(1, 500)),
        )?;
        collect_lookup_rows(app_id, &requested, &mut found, own.items);

        if found.len() < requested.len() {
            let incoming = block_on_repo(self.message_repo.find_latest_by_target_for_app(
                app_id,
                "user",
                &user_id.to_string(),
                500,
            ))?;
            collect_lookup_rows(app_id, &requested, &mut found, incoming);
        }

        if found.len() < requested.len() {
            let chats = block_on_repo(self.chat_repo.list_by_user_for_app(app_id, user_id))?;
            for chat in chats.into_iter().filter(|chat| chat.deleted_at.is_none()) {
                let rows = block_on_repo(self.message_repo.find_latest_by_target_for_app(
                    app_id,
                    "chat",
                    &chat.id.to_string(),
                    300,
                ))?;
                collect_lookup_rows(app_id, &requested, &mut found, rows);
                if found.len() == requested.len() {
                    break;
                }
            }
        }

        if found.len() < requested.len() {
            for channel in list_visible_channels_for_app(
                &self.channel_repo,
                &self.channel_participant_repo,
                app_id,
                user_id,
            )? {
                let rows = block_on_repo(self.message_repo.find_latest_by_target_for_app(
                    app_id,
                    "channel",
                    &channel.id.to_string(),
                    300,
                ))?;
                collect_lookup_rows(app_id, &requested, &mut found, rows);
                if found.len() == requested.len() {
                    break;
                }
            }
        }
        Ok(found)
    }

    /// Resolves older indexed rows subject to the same application and account visibility.
    fn indexed_messages(
        &self,
        scope: MessageLookupScope,
        ids: &[i32],
    ) -> ProtocolResult<HashMap<i32, UkMessage>> {
        let MessageLookupScope { app_id, user_id } = scope;
        let requested: HashSet<_> = ids.iter().copied().collect();
        let rows = block_on_repo(self.message_repo.find_by_protocol_message_ids(app_id, ids))?;
        let caller_target = user_id.to_string();
        let mut chats = None;
        let mut channels = None;
        let mut found = HashMap::new();

        for row in rows.into_iter().filter(|row| row.app_id == app_id) {
            let id = protocol_message_id_from_entity(&row);
            if !requested.contains(&id) || found.contains_key(&id) {
                continue;
            }
            let target = row.target_id.as_deref().unwrap_or_default();
            let visible = row.sender_id == user_id
                || match row.target_type.as_str() {
                    "user" => target == caller_target,
                    "chat" => {
                        if chats.is_none() {
                            chats = Some(
                                block_on_repo(
                                    self.chat_repo.list_by_user_for_app(app_id, user_id),
                                )?
                                .into_iter()
                                .filter(|chat| chat.deleted_at.is_none())
                                .map(|chat| chat.id.to_string())
                                .collect::<HashSet<_>>(),
                            );
                        }
                        chats.as_ref().is_some_and(|chats| chats.contains(target))
                    }
                    "channel" => {
                        if channels.is_none() {
                            channels = Some(
                                list_visible_channels_for_app(
                                    &self.channel_repo,
                                    &self.channel_participant_repo,
                                    app_id,
                                    user_id,
                                )?
                                .into_iter()
                                .map(|channel| channel.id.to_string())
                                .collect::<HashSet<_>>(),
                            );
                        }
                        channels
                            .as_ref()
                            .is_some_and(|channels| channels.contains(target))
                    }
                    _ => false,
                };
            if visible {
                if let Some(message) = uk_message_zymix_from_entity(&row, None, Some(app_id)) {
                    found.insert(id, message);
                }
            }
        }
        Ok(found)
    }
}

/// Keeps the first projectable result for each requested ID in one application.
fn collect_lookup_rows(
    app_id: i64,
    requested: &HashSet<i32>,
    found: &mut HashMap<i32, UkMessage>,
    rows: impl IntoIterator<Item = MessageEntity>,
) {
    for row in rows.into_iter().filter(|row| row.app_id == app_id) {
        let id = protocol_message_id_from_entity(&row);
        if requested.contains(&id) && !found.contains_key(&id) {
            if let Some(message) = uk_message_zymix_from_entity(&row, None, Some(app_id)) {
                found.insert(id, message);
            }
        }
    }
}

impl RpcHandler for MessagesGetMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        get_messages(
            context,
            params,
            |scope, ids| self.recent_messages(scope, ids),
            |scope, ids| self.indexed_messages(scope, ids),
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetmessages as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetMessagesViewsHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetMessagesViewsHandler {
    /// Creates a new `MessagesGetMessagesViewsHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetMessagesViewsHandler {
    /// Authorizes the peer and computes the original read-only counter response.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let query = LegacyViewsQuery::decode(params)?;
        let (peer, _) = resolve_input_peer_with_default(&query.peer, caller_id, Some(app_id))?;
        let (chats, target_type, target_id, scoped_peer) = resolve_messages_peer_scope_for_app(
            app_id,
            caller_id,
            &peer,
            &self.chat_repo,
            &self.chat_participant_repo,
            &self.channel_repo,
            &self.channel_participant_repo,
        )?;
        let messages = load_scoped_recent_history(
            &self.message_repo,
            tenant_id,
            app_id,
            caller_id,
            scoped_peer.as_ref(),
            (target_type, &target_id),
            query.fetch_limit(),
        )?;
        debug!(
            app_id,
            candidates = messages.len(),
            "read scoped message counters"
        );
        Ok(query.response(
            chats,
            messages
                .iter()
                .map(|row| (protocol_message_id_from_entity(row), row.metadata.as_ref())),
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetmessagesviews as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetChatsHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
}

impl MessagesGetChatsHandler {
    /// Creates a new `MessagesGetChatsHandler`.
    pub fn new(chat_repo: Arc<dyn ChatRepository>) -> Self {
        Self { chat_repo }
    }
}

impl RpcHandler for MessagesGetChatsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = normalized_context_app_id(context).ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".to_string(),
        })?;
        let req = MessagesGetChatsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.id.len() > 200 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "chat id batch size cannot exceed 200".to_string(),
            });
        }

        let allowed_chats = block_on_repo(self.chat_repo.list_by_user_for_app(app_id, caller_id))?
            .into_iter()
            .filter(|chat| chat.deleted_at.is_none())
            .map(|chat| (chat.id, chat))
            .collect::<HashMap<_, _>>();

        let mut selected = Vec::new();
        let mut seen_chat_ids = HashSet::new();
        for chat_id in req.id {
            if chat_id <= 0 {
                continue;
            }
            if !seen_chat_ids.insert(chat_id) {
                continue;
            }
            if let Some(chat) = allowed_chats.get(&chat_id) {
                selected.push(to_chat_result(chat));
            }
        }

        Ok(get_chats_response(selected))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetchats as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
