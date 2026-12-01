//! messages.getFullChat / getMessages / getMessagesViews / getChats handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use std::cell::OnceCell;

use super::*;
use mp_im::routing::chat_details::{
    decode_full_chat_id, full_chat_response, FullChatDetails, FullChatMember, FullChatMemberRole,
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
        let participants =
            collect_chat_members_for_app(&self.chat_participant_repo, app_id, chat_id)?;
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

/// Caches the ordered group targets for both stages of one message lookup.
#[derive(Default)]
struct MessageLookupGroups {
    chats: OnceCell<ProtocolResult<Vec<i64>>>,
    channels: OnceCell<ProtocolResult<Vec<i64>>>,
}

impl MessagesGetMessagesHandler {
    /// Loads current chat memberships scoped to the connection's application.
    fn lookup_chat_ids<'a>(
        &self,
        scope: MessageLookupScope,
        groups: &'a MessageLookupGroups,
    ) -> ProtocolResult<&'a [i64]> {
        groups
            .chats
            .get_or_init(|| {
                let chats = block_on_repo(
                    self.chat_repo
                        .list_by_user_for_app(scope.app_id, scope.user_id),
                )?;
                Ok(chats
                    .into_iter()
                    .filter(|chat| chat.deleted_at.is_none())
                    .map(|chat| chat.id)
                    .collect())
            })
            .as_deref()
            .map_err(Clone::clone)
    }

    /// Loads active channels visible through ownership or current membership.
    fn lookup_channel_ids<'a>(
        &self,
        scope: MessageLookupScope,
        groups: &'a MessageLookupGroups,
    ) -> ProtocolResult<&'a [i64]> {
        groups
            .channels
            .get_or_init(|| {
                let channels = list_visible_channels_for_app(
                    &self.channel_repo,
                    &self.channel_participant_repo,
                    scope.app_id,
                    scope.user_id,
                )?;
                Ok(channels.into_iter().map(|channel| channel.id).collect())
            })
            .as_deref()
            .map_err(Clone::clone)
    }

    /// Looks up recent rows, including legacy records without a native protocol ID.
    fn recent_messages(
        &self,
        scope: MessageLookupScope,
        ids: &[i32],
        groups: &MessageLookupGroups,
    ) -> ProtocolResult<HashMap<i32, UkMessage>> {
        let MessageLookupScope { app_id, user_id } = scope;
        let requested: HashSet<_> = ids.iter().copied().collect();
        let mut found = HashMap::new();
        let own = match block_on_repo(
            self.message_repo
                .find_recent_by_user_for_app(app_id, user_id, 500),
        )? {
            Some(rows) => rows,
            None => {
                block_on_repo(
                    self.message_repo
                        .find_by_user(user_id, Pagination::new(1, 500)),
                )?
                .items
            }
        };
        let collect = |found: &mut HashMap<i32, UkMessage>, rows| {
            self.collect_lookup_rows(scope, groups, &requested, found, rows)?;
            Ok::<_, ProtocolError>(found.len() == requested.len())
        };
        if collect(&mut found, own)? {
            return Ok(found);
        }

        let incoming = block_on_repo(self.message_repo.find_latest_by_target_for_app(
            app_id,
            "user",
            &user_id.to_string(),
            500,
        ))?;
        if collect(&mut found, incoming)? {
            return Ok(found);
        }

        for chat_id in self.lookup_chat_ids(scope, groups)? {
            let rows = block_on_repo(self.message_repo.find_latest_by_target_for_app(
                app_id,
                "chat",
                &chat_id.to_string(),
                300,
            ))?;
            if collect(&mut found, rows)? {
                return Ok(found);
            }
        }
        for channel_id in self.lookup_channel_ids(scope, groups)? {
            let rows = block_on_repo(self.message_repo.find_latest_by_target_for_app(
                app_id,
                "channel",
                &channel_id.to_string(),
                300,
            ))?;
            if collect(&mut found, rows)? {
                break;
            }
        }
        Ok(found)
    }

    /// Resolves older indexed rows subject to the same application and account visibility.
    fn indexed_messages(
        &self,
        scope: MessageLookupScope,
        ids: &[i32],
        groups: &MessageLookupGroups,
    ) -> ProtocolResult<HashMap<i32, UkMessage>> {
        let requested: HashSet<_> = ids.iter().copied().collect();
        let rows = block_on_repo(
            self.message_repo
                .find_by_protocol_message_ids(scope.app_id, ids),
        )?;
        let mut found = HashMap::new();
        self.collect_lookup_rows(scope, groups, &requested, &mut found, rows)?;
        Ok(found)
    }

    /// Keeps the first authorized and projectable row for each requested protocol ID.
    fn collect_lookup_rows(
        &self,
        scope: MessageLookupScope,
        groups: &MessageLookupGroups,
        requested: &HashSet<i32>,
        found: &mut HashMap<i32, UkMessage>,
        rows: Vec<MessageEntity>,
    ) -> ProtocolResult<()> {
        for row in rows {
            let id = protocol_message_id_from_entity(&row);
            if !requested.contains(&id) || found.contains_key(&id) {
                continue;
            }
            let Some(target) = peer_from_message_target(&row, Some(scope.app_id)) else {
                continue;
            };
            if scope.can_read(
                row.app_id,
                row.sender_id,
                &target,
                |chat_id| Ok(self.lookup_chat_ids(scope, groups)?.contains(&chat_id)),
                |channel_id| {
                    Ok(self
                        .lookup_channel_ids(scope, groups)?
                        .contains(&channel_id))
                },
            )? {
                if let Some(message) =
                    uk_message_zymix_from_entity(&row, Some(target), Some(scope.app_id))
                {
                    found.insert(id, message);
                }
            }
        }
        Ok(())
    }
}

impl RpcHandler for MessagesGetMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let groups = MessageLookupGroups::default();
        get_messages(
            context,
            params,
            |scope, ids| self.recent_messages(scope, ids, &groups),
            |scope, ids| self.indexed_messages(scope, ids, &groups),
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
