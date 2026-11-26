//! messages.getHistory / getReplies / getDiscussionMessage / getUnreadMentions / getRecentLocations handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use crate::messaging::auth_handlers::auth_session_scope_from_context;
use crate::repository::{EnvelopeHistoryPosition, EnvelopeHistoryQuery, PrivateHistoryQuery};
use im_protocol::protocol::ConversationKind;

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

    /// Serves an explicitly selected Wire2 timeline using the authenticated session's scope.
    fn read_canonical_history(
        &self,
        context: &RpcContext,
        request: &MessagesGetHistoryRequest,
    ) -> ProtocolResult<Vec<u8>> {
        if !context.message_envelope_v2() {
            return Err(history_rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"));
        }
        let scope = auth_session_scope_from_context(context)?;
        if !context.envelope_sync_gate_open() {
            return Err(history_rpc_error(428, "SYNC_BASELINE_REQUIRED"));
        }
        let conversation = request
            .conversation
            .as_ref()
            .filter(|conversation| {
                conversation.kind == ConversationKind::Dm as i32
                    && conversation.id == 0
                    && conversation.user_lo > 0
                    && conversation.user_hi >= conversation.user_lo
            })
            .ok_or_else(|| history_rpc_error(400, "CONVERSATION_INVALID"))?;
        let peer_id = match scope.user_id {
            id if id == conversation.user_lo => conversation.user_hi,
            id if id == conversation.user_hi => conversation.user_lo,
            _ => return Err(history_rpc_error(403, "NOT_A_MEMBER")),
        };
        let position = match (
            request.before_conv_seq,
            request.after_conv_seq,
            request.around_conv_seq,
        ) {
            (0, 0, 0) => EnvelopeHistoryPosition::Latest,
            (seq, 0, 0) if seq > 0 => EnvelopeHistoryPosition::Before(seq),
            (0, seq, 0) if seq > 0 => EnvelopeHistoryPosition::After(seq),
            (0, 0, seq) if seq > 0 => EnvelopeHistoryPosition::Around(seq),
            _ => return Err(history_rpc_error(400, "LIMIT_INVALID")),
        };
        let limit = match request.limit {
            value if value < 0 => return Err(history_rpc_error(400, "LIMIT_INVALID")),
            0 => 50,
            value => i64::from(value.min(100)),
        };
        let page = match block_on_repo(self.message_repo.read_envelope_history(
            EnvelopeHistoryQuery {
                scope: scope.clone(),
                peer_id,
                position,
                limit,
            },
        )) {
            Ok(Some(page)) => page,
            Ok(None) => return Err(history_rpc_error(501, "IM_HISTORY_UNSUPPORTED")),
            Err(ProtocolError::RpcError { code: 400, message })
                if message == "IM_HISTORY_POLICY_UNSUPPORTED" =>
            {
                return Err(history_rpc_error(501, "IM_HISTORY_POLICY_UNSUPPORTED"));
            }
            Err(error) => {
                debug!(app_id = scope.app_id, %error, "canonical history snapshot failed");
                return Err(history_rpc_error(503, "IM_HISTORY_UNAVAILABLE"));
            }
        };
        let users = page
            .messages
            .iter()
            .filter_map(|message| message.key.as_ref().map(|key| key.author_user_id))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(user_empty_result)
            .collect();
        debug!(
            app_id = scope.app_id,
            reader_id = scope.user_id,
            peer_id,
            ?position,
            limit,
            returned = page.messages.len(),
            head = page.top_conv_seq,
            "read canonical private history"
        );
        Ok(MessagesGetHistoryResponse {
            top_conv_seq: page.top_conv_seq,
            messages: page.messages,
            users,
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// Returns a stable RPC error for history clients.
fn history_rpc_error(code: i32, reason: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code,
        message: reason.into(),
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
        if req.conversation.is_some()
            || req.before_conv_seq != 0
            || req.after_conv_seq != 0
            || req.around_conv_seq != 0
        {
            return self.read_canonical_history(context, &req);
        }

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;

        let limit = req.limit.clamp(1, 100) as usize;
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
            let messages = block_on_repo(
                self.message_repo.read_private_history(PrivateHistoryQuery {
                    tenant_id,
                    app_id,
                    caller_id,
                    peer_id: user.user_id,
                    before_id: [req.offset_id, req.max_id]
                        .into_iter()
                        .filter(|id| *id > 0)
                        .min(),
                    after_id: req.min_id,
                    skip: req.add_offset.max(0) as u32,
                    limit: limit as u32,
                }),
            )?
            .ok_or_else(|| ProtocolError::RpcError {
                code: 501,
                message: "messages.getHistory private dialog source is not implemented".to_string(),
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
        let mut messages = load_target_messages(
            &self.message_repo,
            app_id,
            target_type,
            target_id.as_str(),
            fetch_limit,
        )?;

        if req.max_id > 0 {
            messages.retain(|item| protocol_message_id_from_entity(item) < req.max_id);
        }
        if req.min_id > 0 {
            messages.retain(|item| protocol_message_id_from_entity(item) > req.min_id);
        }
        if req.offset_id > 0 {
            messages.retain(|item| protocol_message_id_from_entity(item) < req.offset_id);
        }
        if req.add_offset > 0 {
            messages = messages
                .into_iter()
                .skip(req.add_offset as usize)
                .collect::<Vec<_>>();
        }

        let result_messages = messages
            .into_iter()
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
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let req = MessagesGetRepliesRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.msg_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "msg_id must be positive".to_string(),
            });
        }
        if req.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".to_string(),
            });
        }

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;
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

        let limit = req.limit.clamp(1, 100) as usize;
        let mut messages = load_target_messages(
            &self.message_repo,
            app_id,
            target_type,
            target_id.as_str(),
            (limit.saturating_mul(6)).clamp(30, 600),
        )?;
        messages.retain(|item| message_is_reply_to(item, req.msg_id));
        messages = apply_message_window(
            messages,
            req.max_id,
            req.min_id,
            req.offset_id,
            req.add_offset,
        );

        let result_messages = messages
            .into_iter()
            .take(limit)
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
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id =
            context
                .app_id()
                .filter(|value| *value > 0)
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "APP_ID_REQUIRED".to_string(),
                })?;
        let tenant_id = context
            .tenant_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
            .parse()
            .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let req = MessagesGetDiscussionMessageRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.msg_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "msg_id must be positive".to_string(),
            });
        }
        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;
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
        let mut messages = load_target_messages(
            &self.message_repo,
            app_id,
            target_type,
            target_id.as_str(),
            600,
        )?;
        messages.retain(|item| {
            let message_id = protocol_message_id_from_entity(item);
            message_id == req.msg_id || message_is_reply_to(item, req.msg_id)
        });
        messages.truncate(100);

        let max_id = messages
            .iter()
            .map(protocol_message_id_from_entity)
            .filter(|value| *value > 0)
            .max()
            .or(Some(req.msg_id));
        let read_inbox_max_id = Some(0);
        let read_outbox_max_id = messages
            .iter()
            .filter(|item| message_sender_id(item).is_some_and(|sender_id| sender_id == caller_id))
            .map(protocol_message_id_from_entity)
            .filter(|value| *value > 0)
            .max()
            .or(Some(0));
        let unread_count = clamp_i64_to_i32(
            messages
                .iter()
                .filter(|item| message_sender_id(item) != Some(caller_id))
                .filter(|item| protocol_message_id_from_entity(item) > 0)
                .count() as i64,
        );
        let result_messages = messages
            .into_iter()
            .filter_map(|item| {
                uk_message_zymix_from_entity(&item, peer_for_messages.clone(), Some(app_id))
            })
            .collect::<Vec<_>>();

        Ok(discussion_message_response(
            result_messages,
            chats,
            max_id,
            read_inbox_max_id,
            read_outbox_max_id,
            unread_count,
        ))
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
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id =
            context
                .app_id()
                .filter(|value| *value > 0)
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "APP_ID_REQUIRED".to_string(),
                })?;
        let tenant_id = context
            .tenant_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
            .parse()
            .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let req = MessagesGetUnreadMentionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".to_string(),
            });
        }

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;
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

        let limit = req.limit.clamp(1, 100) as usize;
        let mut messages = load_target_messages(
            &self.message_repo,
            app_id,
            target_type,
            target_id.as_str(),
            (limit.saturating_mul(8)).clamp(40, 800),
        )?;
        messages.retain(|item| {
            message_sender_id(item).is_some_and(|sender_id| sender_id != caller_id)
                && message_mentions_user(item, caller_id)
        });
        if let Some(top_msg_id) = req.top_msg_id.filter(|value| *value > 0) {
            messages.retain(|item| protocol_message_id_from_entity(item) <= top_msg_id);
        }
        messages = apply_message_window(
            messages,
            req.max_id,
            req.min_id,
            req.offset_id,
            req.add_offset,
        );

        let result_messages = messages
            .into_iter()
            .take(limit)
            .filter_map(|item| {
                uk_message_zymix_from_entity(&item, peer_for_messages.clone(), Some(app_id))
            })
            .collect::<Vec<_>>();

        Ok(unread_mentions_response(result_messages, chats))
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
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let req = MessagesGetRecentLocationsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".to_string(),
            });
        }

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;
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

        let limit = req.limit.clamp(1, 100) as usize;
        let messages = load_target_messages(
            &self.message_repo,
            app_id,
            target_type,
            target_id.as_str(),
            (limit.saturating_mul(8)).clamp(40, 800),
        )?;
        let result_messages = messages
            .into_iter()
            .filter(message_is_recent_location)
            .take(limit)
            .filter_map(|item| {
                uk_message_zymix_from_entity(&item, peer_for_messages.clone(), Some(app_id))
            })
            .collect::<Vec<_>>();

        Ok(recent_locations_response(result_messages, chats))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetrecentlocations as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
