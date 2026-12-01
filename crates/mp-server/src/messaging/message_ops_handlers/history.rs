//! messages.getHistory / getReplies / getDiscussionMessage / getUnreadMentions / getRecentLocations handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use crate::repository::PrivateHistoryQuery;
use mp_im::envelope::rpc::read::read_canonical_history;
use mp_im::routing::history::discussion::LegacyDiscussionQuery;
use mp_im::routing::history::recent::{LegacyRecentMessage, LegacyRecentQuery};
use mp_im::routing::history::replies::{replies_response, LegacyRepliesQuery};
use mp_im::routing::history::{history_response, selects_canonical_history, LegacyHistoryWindow};

pub struct MessagesGetHistoryHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetHistoryHandler {
    /// Creates a new `MessagesGetHistoryHandler`.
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

impl RpcHandler for MessagesGetHistoryHandler {
    /// Dispatches explicit canonical coordinates and legacy peer requests in their own ID spaces.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let req = MessagesGetHistoryRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if selects_canonical_history(&req) {
            return read_canonical_history(context, &req, |query| {
                block_on_repo(self.message_repo.read_envelope_history(query))
            });
        }

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;

        let limit = req.limit.clamp(1, 100) as usize;
        let window =
            LegacyHistoryWindow::new(req.max_id, req.min_id, req.offset_id, req.add_offset);
        let (chats, target_type, target_id, peer_for_messages) =
            resolve_messages_peer_scope_for_app(
                app_id,
                caller_id,
                &peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;

        if let Some(peer::Kind::PeerUser(user)) = peer.kind {
            let messages =
                block_on_repo(self.message_repo.read_private_history(PrivateHistoryQuery {
                    tenant_id,
                    app_id,
                    caller_id,
                    peer_id: user.user_id,
                    before_id: window.before_id,
                    after_id: window.after_id,
                    skip: window.skip,
                    limit: limit as u32,
                }))?
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 501,
                    message: "messages.getHistory private dialog source is not implemented"
                        .to_string(),
                })?;
            debug!(
                app_id,
                returned = messages.len(),
                "read private message history"
            );
            let messages = messages
                .into_iter()
                .filter_map(|item| {
                    uk_message_zymix_from_entity(&item, peer_for_messages.clone(), Some(app_id))
                })
                .collect();
            return Ok(history_response(messages, chats));
        }

        let fetch_limit = (limit.saturating_mul(4)).clamp(20, 400);
        let messages = load_target_messages(
            &self.message_repo,
            app_id,
            target_type,
            target_id.as_str(),
            fetch_limit,
        )?;

        let result_messages = window
            .select(messages, protocol_message_id_from_entity)
            .take(limit)
            .filter_map(|item| {
                uk_message_zymix_from_entity(&item, peer_for_messages.clone(), Some(app_id))
            })
            .collect::<Vec<_>>();

        Ok(history_response(result_messages, chats))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGethistory as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetRepliesHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetRepliesHandler {
    /// Creates a new `MessagesGetRepliesHandler`.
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

impl RpcHandler for MessagesGetRepliesHandler {
    /// Authorizes the peer before reading replies in its legacy message ID space.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let query = LegacyRepliesQuery::decode(params)?;
        let (peer, _) = resolve_input_peer_with_default(&query.peer, caller_id, Some(app_id))?;
        let (chats, target_type, target_id, peer_for_messages) =
            resolve_messages_peer_scope_for_app(
                app_id,
                caller_id,
                &peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;

        let fetch_limit = (query.limit as usize * 6).clamp(30, 600);
        let select_replies = |messages| {
            query.select(
                messages,
                |row: &MessageEntity| row.metadata.as_ref(),
                protocol_message_id_from_entity,
            )
        };
        let messages = if let Some(peer::Kind::PeerUser(user)) = peer.kind {
            let history = PrivateHistoryQuery {
                tenant_id,
                app_id,
                caller_id,
                peer_id: user.user_id,
                before_id: query.window.before_id,
                after_id: query.window.after_id,
                skip: query.window.skip,
                limit: query.limit,
            };
            match block_on_repo(
                self.message_repo
                    .read_private_replies(history, query.parent_id),
            )? {
                Some(replies) => replies,
                None => select_replies(load_private_dialog_messages(
                    &self.message_repo,
                    app_id,
                    caller_id,
                    user.user_id,
                    fetch_limit,
                )?),
            }
        } else {
            select_replies(load_target_messages(
                &self.message_repo,
                app_id,
                target_type,
                &target_id,
                fetch_limit,
            )?)
        };
        debug!(
            app_id,
            returned = messages.len(),
            "read legacy message replies"
        );

        let result_messages = messages
            .into_iter()
            .filter_map(|item| {
                uk_message_zymix_from_entity(&item, peer_for_messages.clone(), Some(app_id))
            })
            .collect::<Vec<_>>();

        Ok(replies_response(result_messages, chats))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetreplies as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetDiscussionMessageHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetDiscussionMessageHandler {
    /// Creates a new `MessagesGetDiscussionMessageHandler`.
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

impl RpcHandler for MessagesGetDiscussionMessageHandler {
    /// Authorizes the discussion and reads its parent and replies in the selected peer.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let query = LegacyDiscussionQuery::decode(params)?;
        let (peer, _) = resolve_input_peer_with_default(&query.peer, caller_id, Some(app_id))?;
        let (chats, target_type, target_id, peer_for_messages) =
            resolve_messages_peer_scope_for_app(
                app_id,
                caller_id,
                &peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;
        let select_discussion = |messages| {
            query.select(
                messages,
                protocol_message_id_from_entity,
                |row: &MessageEntity| row.metadata.as_ref(),
            )
        };
        let messages = if let Some(peer::Kind::PeerUser(user)) = peer.kind {
            let history = PrivateHistoryQuery {
                tenant_id,
                app_id,
                caller_id,
                peer_id: user.user_id,
                before_id: None,
                after_id: 0,
                skip: 0,
                limit: LegacyDiscussionQuery::LIMIT,
            };
            match block_on_repo(
                self.message_repo
                    .read_private_discussion(history, query.parent_id),
            )? {
                Some(rows) => rows,
                None => select_discussion(load_private_dialog_messages(
                    &self.message_repo,
                    app_id,
                    caller_id,
                    user.user_id,
                    600,
                )?),
            }
        } else {
            select_discussion(load_target_messages(
                &self.message_repo,
                app_id,
                target_type,
                &target_id,
                600,
            )?)
        };
        debug!(
            app_id,
            returned = messages.len(),
            "read legacy message discussion"
        );
        let rows = messages.into_iter().map(|message| {
            let id = protocol_message_id_from_entity(&message);
            let outbound = message_sender_id(&message).unwrap_or(message.sender_id) == caller_id;
            let wire =
                uk_message_zymix_from_entity(&message, peer_for_messages.clone(), Some(app_id));
            (id, outbound, wire)
        });
        Ok(query.response(chats, rows))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdiscussionmessage as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetUnreadMentionsHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetUnreadMentionsHandler {
    /// Creates a new `MessagesGetUnreadMentionsHandler`.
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

impl RpcHandler for MessagesGetUnreadMentionsHandler {
    /// Validates the connection scope before reading the filtered history page.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let query = LegacyRecentQuery::mentions(params)?;
        let (peer, _) = resolve_input_peer_with_default(&query.peer, caller_id, Some(app_id))?;
        let (chats, target_type, target_id, peer_for_messages) =
            resolve_messages_peer_scope_for_app(
                app_id,
                caller_id,
                &peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;

        read_recent_page(
            &self.message_repo,
            tenant_id,
            app_id,
            caller_id,
            (target_type, &target_id),
            peer_for_messages,
            chats,
            query,
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetunreadmentions as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Verifies the authenticated tenant owns the application before data access.
pub(super) fn ensure_tenant_app_scope(
    tenant_app_mappings: &Arc<dyn TenantAppMappingRepository>,
    tenant_id: uuid::Uuid,
    app_id: i64,
) -> ProtocolResult<()> {
    if !block_on_repo(tenant_app_mappings.is_bound_to_tenant(tenant_id, app_id))? {
        return Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".to_string(),
        ));
    }
    Ok(())
}

pub struct MessagesGetRecentLocationsHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetRecentLocationsHandler {
    /// Creates a new `MessagesGetRecentLocationsHandler`.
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

impl RpcHandler for MessagesGetRecentLocationsHandler {
    /// Validates the connection scope before reading the filtered history page.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let query = LegacyRecentQuery::locations(params)?;
        let (peer, _) = resolve_input_peer_with_default(&query.peer, caller_id, Some(app_id))?;
        let (chats, target_type, target_id, peer_for_messages) =
            resolve_messages_peer_scope_for_app(
                app_id,
                caller_id,
                &peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;

        read_recent_page(
            &self.message_repo,
            tenant_id,
            app_id,
            caller_id,
            (target_type, &target_id),
            peer_for_messages,
            chats,
            query,
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetrecentlocations as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Reads the authorized peer, then delegates classification, paging and encoding to IM.
#[allow(clippy::too_many_arguments)]
fn read_recent_page(
    repository: &Arc<dyn MessageRepository>,
    tenant_id: uuid::Uuid,
    app_id: i64,
    caller_id: i64,
    target: (&str, &str),
    peer: Option<Peer>,
    chats: Vec<Chat>,
    query: LegacyRecentQuery,
) -> ProtocolResult<Vec<u8>> {
    let fetch_limit = query.fetch_limit();
    let messages = match peer.as_ref().and_then(|peer| peer.kind.as_ref()) {
        Some(peer::Kind::PeerUser(user)) => {
            match block_on_repo(repository.read_recent_private_dialog(
                tenant_id,
                app_id,
                caller_id,
                user.user_id,
                fetch_limit as u32,
            ))? {
                Some(mut messages) => {
                    sort_history_rows(&mut messages);
                    messages
                }
                None => load_private_dialog_messages(
                    repository,
                    app_id,
                    caller_id,
                    user.user_id,
                    fetch_limit,
                )?,
            }
        }
        _ => load_target_messages(repository, app_id, target.0, target.1, fetch_limit)?,
    };
    let rows = query.select(messages, caller_id, |message| LegacyRecentMessage {
        id: protocol_message_id_from_entity(message),
        sender_id: message_sender_id(message)
            .or((message.sender_id > 0).then_some(message.sender_id)),
        content: &message.content,
        message_type: &message.message_type,
        metadata: message.metadata.as_ref(),
    });
    let result = rows
        .iter()
        .filter_map(|message| uk_message_zymix_from_entity(message, peer.clone(), Some(app_id)))
        .collect::<Vec<_>>();
    debug!(
        app_id,
        returned = result.len(),
        "read filtered message history"
    );
    Ok(query.response(result, chats))
}
