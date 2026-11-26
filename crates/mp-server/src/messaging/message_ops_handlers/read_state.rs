//! Read-state handlers: readDiscussion / readMentions / readHistory / receivedMessages / readMessageContents / setTyping.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;

pub struct MessagesReadDiscussionHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesReadDiscussionHandler {
    /// Creates a new `MessagesReadDiscussionHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesReadDiscussionHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let req = MessagesReadDiscussionRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.msg_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "msg_id must be positive".to_string(),
            });
        }
        if req.read_max_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "read_max_id must be positive".to_string(),
            });
        }
        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(peer_input, caller_id, Some(app_id))?;
        let _ = resolve_messages_peer_scope_for_app(
            app_id,
            caller_id,
            &peer,
            &self.chat_repo,
            &self.chat_participant_repo,
            &self.channel_repo,
            &self.channel_participant_repo,
        )?;
        Err(user_state_mutation_pending("messages.readDiscussion"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReaddiscussion as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesReadMentionsHandler;

impl MessagesReadMentionsHandler {
    /// Creates a new `MessagesReadMentionsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesReadMentionsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = MessagesReadMentionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, _) = resolve_input_peer_with_default(
            peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;

        match peer.kind.as_ref() {
            Some(peer::Kind::PeerChannel(channel)) if channel.channel_id > 0 => {}
            Some(peer::Kind::PeerChat(chat)) if chat.chat_id > 0 => {}
            Some(peer::Kind::PeerUser(user)) if user.user_id > 0 => {}
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid peer".to_string(),
                });
            }
        }

        Err(user_state_mutation_pending("messages.readMentions"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReadmentions as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesReadHistoryHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
}

impl MessagesReadHistoryHandler {
    /// Creates a `MessagesReadHistoryHandler` wired with the given manager.
    pub fn new_with_manager(
        dialog_repo: Arc<dyn DialogRepository>,
        message_repo: Arc<dyn MessageRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            dialog_repo,
            message_repo,
            updates_manager,
            chat_participant_repo: None,
        }
    }

    /// Creates a `MessagesReadHistoryHandler` wired with the given manager and chat participants.
    pub fn new_with_manager_and_chat_participants(
        dialog_repo: Arc<dyn DialogRepository>,
        message_repo: Arc<dyn MessageRepository>,
        updates_manager: Arc<UpdatesManager>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self {
            dialog_repo,
            message_repo,
            updates_manager,
            chat_participant_repo: Some(chat_participant_repo),
        }
    }

    /// Applies an explicitly selected PLAIN DM position on an authenticated Wire2 connection.
    fn read_canonical_private_history(
        &self,
        context: &RpcContext,
        request: &MessagesReadHistoryRequest,
    ) -> ProtocolResult<Vec<u8>> {
        use crate::messaging::auth_handlers::auth_session_scope_from_context;
        use im_protocol::protocol::ConversationKind;

        let rpc_error = |code, message: &str| ProtocolError::RpcError {
            code,
            message: message.into(),
        };
        if !context.message_envelope_v2() {
            return Err(rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"));
        }
        let scope = auth_session_scope_from_context(context)?;
        if !context.envelope_sync_gate_open() {
            return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
        }
        let conversation = request
            .conversation
            .as_ref()
            .filter(|conversation| {
                conversation.kind == ConversationKind::Dm as i32
                    && conversation.id == 0
                    && conversation.user_lo > 0
                    && conversation.user_lo <= conversation.user_hi
            })
            .ok_or_else(|| rpc_error(400, "CONVERSATION_INVALID"))?;
        let peer_id = match scope.user_id {
            id if id == conversation.user_lo => conversation.user_hi,
            id if id == conversation.user_hi => conversation.user_lo,
            _ => return Err(rpc_error(403, "NOT_A_MEMBER")),
        };
        if request.max_conv_seq <= 0
            || request.max_hlc != 0
            || request.still_unread.is_some()
            || request.peer.is_some()
            || request.max_id != 0
        {
            return Err(rpc_error(400, "POSITION_INVALID"));
        }
        let receipt = self
            .dialog_repo
            .mark_envelope_dm_read(&scope, peer_id, request.max_conv_seq)?
            .ok_or_else(|| rpc_error(501, "IM_PRIVATE_READ_UNSUPPORTED"))?;
        let pts_count = i32::from(!receipt.updates.is_empty());
        for update in receipt.updates {
            if self.updates_manager.publish_pts_push(&update).is_err() {
                tracing::warn!(
                    app_id = scope.app_id,
                    pts = update.pts,
                    "committed read push unavailable"
                );
            }
        }
        Ok(read_history_response(receipt.pts, pts_count))
    }
}

/// Returns the chat participant required error.
pub(super) fn chat_participant_required_error() -> ProtocolError {
    ProtocolError::RpcError {
        code: 403,
        message: "caller is not chat participant".to_string(),
    }
}

impl RpcHandler for MessagesReadHistoryHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();

        let req = MessagesReadHistoryRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.conversation.is_some()
            || req.max_conv_seq != 0
            || req.still_unread.is_some()
            || req.max_hlc != 0
        {
            return self.read_canonical_private_history(context, &req);
        }

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;

        ensure_positive_max_id(req.max_id)?;
        let (peer, is_channel) = resolve_input_peer_with_default(
            peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        if is_channel {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "channel peer must use channels.readHistory".to_string(),
            });
        }

        let dialog_peer = match peer.kind.as_ref() {
            Some(peer::Kind::PeerUser(peer_user)) => {
                Some(("user", peer_user.user_id, Some(caller_id)))
            }
            Some(peer::Kind::PeerChat(peer_chat)) => Some(("chat", peer_chat.chat_id, None)),
            _ => None,
        };
        if let Some(("chat", chat_id, _)) = dialog_peer {
            if let Some(chat_participant_repo) = self.chat_participant_repo.as_ref() {
                block_on_repo(chat_participant_repo.get(chat_id, caller_id))?
                    .ok_or_else(chat_participant_required_error)?;
            }
        }
        if let Some((peer_type, peer_id, owner_user_id)) = dialog_peer {
            if let Some(existing) = self.dialog_repo.get_dialog_for_owner_or_legacy(
                app_id,
                owner_user_id,
                peer_type,
                peer_id,
            )? {
                if read_history_is_already_applied(Some(&existing), req.max_id as i64) {
                    debug!(
                        caller_id,
                        peer_type,
                        peer_id,
                        max_id = req.max_id,
                        read_inbox_max = existing.read_inbox_max,
                        "messages.readHistory is already applied"
                    );
                    return Ok(read_history_response(
                        i64::from(clamp_i64_to_i32(existing.pts)),
                        0,
                    ));
                }
            }
        }

        let state = self
            .updates_manager
            .next_user_state_for_app(app_id, caller_id);
        let pts = clamp_i64_to_i32(state.pts);
        let (still_unread_count, final_dialog) =
            if let Some((peer_type, peer_id, owner_user_id)) = dialog_peer {
                update_dialog_read_history_state(
                    &self.dialog_repo,
                    &self.message_repo,
                    app_id,
                    caller_id,
                    owner_user_id,
                    peer_type,
                    peer_id,
                    req.max_id as i64,
                    state.pts,
                )?
            } else {
                (0, None)
            };
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                UpdateReadHistoryInboxCtor {
                    folder_id: None,
                    peer: Some(peer),
                    top_msg_id: Some(req.max_id),
                    max_id: req.max_id,
                    still_unread_count,
                    pts: i64::from(pts),
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        };

        self.updates_manager.record_user_update_for_app_device(
            app_id,
            caller_id,
            device_id,
            state.pts,
            state.seq,
            update.clone(),
        );
        if let Some(dialog) = final_dialog.as_ref() {
            record_dialog_state_update_for_user(
                &self.updates_manager,
                app_id,
                caller_id,
                device_id,
                dialog,
            );
        }

        debug!(
            caller_id,
            max_id = req.max_id,
            pts,
            "handling messages.readHistory"
        );

        Ok(read_history_response(i64::from(pts), 1))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReadhistory as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct ChannelsReadHistoryHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
}

impl ChannelsReadHistoryHandler {
    /// Creates a `ChannelsReadHistoryHandler` wired with the given manager.
    pub fn new_with_manager(
        dialog_repo: Arc<dyn DialogRepository>,
        message_repo: Arc<dyn MessageRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            dialog_repo,
            message_repo,
            updates_manager,
            channel_participant_repo: None,
        }
    }

    /// Creates a `ChannelsReadHistoryHandler` wired with the given manager and participants.
    pub fn new_with_manager_and_participants(
        dialog_repo: Arc<dyn DialogRepository>,
        message_repo: Arc<dyn MessageRepository>,
        updates_manager: Arc<UpdatesManager>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    ) -> Self {
        Self {
            dialog_repo,
            message_repo,
            updates_manager,
            channel_participant_repo: Some(channel_participant_repo),
        }
    }
}

impl RpcHandler for ChannelsReadHistoryHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();

        let req = ChannelsReadHistoryRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        ensure_positive_max_id(req.max_id)?;

        let channel_id = req
            .channel
            .as_ref()
            .and_then(extract_channel_id)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "invalid or missing channel".to_string(),
            })?;

        if let Some(channel_participant_repo) = self.channel_participant_repo.as_ref() {
            let participant = block_on_repo(channel_participant_repo.get(channel_id, caller_id))?
                .ok_or_else(channel_participant_required_error)?;
            if participant.role == ChannelParticipantRole::Banned {
                return Err(channel_participant_required_error());
            }
        }

        if let Some(existing) = self.dialog_repo.get_dialog(app_id, "channel", channel_id)? {
            if read_history_is_already_applied(Some(&existing), req.max_id as i64) {
                debug!(
                    caller_id,
                    channel_id,
                    max_id = req.max_id,
                    read_inbox_max = existing.read_inbox_max,
                    "channels.readHistory is already applied"
                );
                let resp = ChannelsReadHistoryResponse { result: true };
                return Ok(resp.encode_to_vec());
            }
        }

        let inbox_state = self.updates_manager.next_channel_state(channel_id);
        let pts = clamp_i64_to_i32(inbox_state.pts);
        let (still_unread_count, final_dialog) = update_dialog_read_history_state(
            &self.dialog_repo,
            &self.message_repo,
            app_id,
            caller_id,
            None,
            "channel",
            channel_id,
            req.max_id as i64,
            inbox_state.pts,
        )?;

        let inbox_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadChannelInbox(
                UpdateReadChannelInboxCtor {
                    folder_id: None,
                    channel_id,
                    max_id: req.max_id,
                    still_unread_count,
                    pts,
                },
            )),
        };

        let contents_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                UpdateChannelReadMessagesContentsCtor {
                    channel_id,
                    top_msg_id: Some(req.max_id),
                    saved_peer_id: None,
                    messages: vec![req.max_id],
                },
            )),
        };

        self.updates_manager.record_channel_update_for_app_device(
            app_id,
            channel_id,
            device_id,
            inbox_state.pts,
            0,
            inbox_update,
        );
        let contents_state = self.updates_manager.next_channel_state(channel_id);
        self.updates_manager.record_channel_update_for_app_device(
            app_id,
            channel_id,
            device_id,
            contents_state.pts,
            0,
            contents_update,
        );
        if let Some(dialog) = final_dialog.as_ref() {
            record_dialog_state_update_for_user(
                &self.updates_manager,
                app_id,
                caller_id,
                device_id,
                dialog,
            );
        }

        debug!(
            caller_id,
            channel_id,
            max_id = req.max_id,
            pts,
            "handling channels.readHistory"
        );

        let resp = ChannelsReadHistoryResponse { result: true };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiChannelsReadhistory as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesReceivedMessagesHandler;

impl MessagesReceivedMessagesHandler {
    /// Creates a new `MessagesReceivedMessagesHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesReceivedMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;

        let req = MessagesReceivedMessagesRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        ensure_positive_max_id(req.max_id)?;

        debug!(
            caller_id,
            max_id = req.max_id,
            "handling messages.receivedMessages"
        );

        Ok(received_messages_response(req.max_id))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReceivedmessages as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesReadMessageContentsHandler {
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) message_repo: Option<Arc<dyn MessageRepository>>,
}

impl MessagesReadMessageContentsHandler {
    /// Creates a `MessagesReadMessageContentsHandler` wired with the given manager.
    pub fn new_with_manager(updates_manager: Arc<UpdatesManager>) -> Self {
        Self {
            updates_manager,
            message_repo: None,
        }
    }

    /// Creates a `MessagesReadMessageContentsHandler` wired with the given manager and messages.
    pub fn new_with_manager_and_messages(
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            updates_manager,
            message_repo: Some(message_repo),
        }
    }
}

impl RpcHandler for MessagesReadMessageContentsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();

        let req = MessagesReadMessageContentsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        ensure_positive_ids(&req.id)?;

        let state = self.updates_manager.next_user_state(caller_id);
        let pts = clamp_i64_to_i32(state.pts);
        let pts_count = req.id.len() as i32;
        let read_at = chrono::Utc::now().timestamp();
        let updated_read_state_messages =
            if let Some(message_repo) = self.message_repo.as_ref() {
                block_on_repo(message_repo.mark_contents_read_by_protocol_message_ids(
                    app_id, &req.id, caller_id, read_at,
                ))?
            } else {
                0
            };

        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadMessagesContents(
                UpdateReadMessagesContentsCtor {
                    messages: req.id.clone(),
                    pts,
                    pts_count,
                    date: Some(clamp_i64_to_i32(state.date)),
                },
            )),
        };

        self.updates_manager.record_user_update_for_app_device(
            app_id, caller_id, device_id, state.pts, state.seq, update,
        );

        debug!(
            caller_id,
            msg_count = req.id.len(),
            pts,
            updated_read_state_messages,
            "handling messages.readMessageContents"
        );

        Ok(read_message_contents_response(pts, pts_count))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReadmessagecontents as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct ChannelsReadMessageContentsHandler {
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) message_repo: Option<Arc<dyn MessageRepository>>,
}

impl ChannelsReadMessageContentsHandler {
    /// Creates a `ChannelsReadMessageContentsHandler` wired with the given manager.
    pub fn new_with_manager(updates_manager: Arc<UpdatesManager>) -> Self {
        Self {
            updates_manager,
            message_repo: None,
        }
    }

    /// Creates a `ChannelsReadMessageContentsHandler` wired with the given manager and messages.
    pub fn new_with_manager_and_messages(
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            updates_manager,
            message_repo: Some(message_repo),
        }
    }
}

impl RpcHandler for ChannelsReadMessageContentsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();

        let req = ChannelsReadMessageContentsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        ensure_positive_ids(&req.id)?;

        let channel_id = req
            .channel
            .as_ref()
            .and_then(extract_channel_id)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "invalid or missing channel".to_string(),
            })?;

        let state = self.updates_manager.next_channel_state(channel_id);
        let top_msg_id = req.id.iter().copied().max();
        let read_at = chrono::Utc::now().timestamp();
        let updated_read_state_messages =
            if let Some(message_repo) = self.message_repo.as_ref() {
                block_on_repo(message_repo.mark_contents_read_by_protocol_message_ids(
                    app_id, &req.id, caller_id, read_at,
                ))?
            } else {
                0
            };

        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                UpdateChannelReadMessagesContentsCtor {
                    channel_id,
                    top_msg_id,
                    saved_peer_id: None,
                    messages: req.id.clone(),
                },
            )),
        };

        self.updates_manager.record_channel_update_for_app_device(
            app_id, channel_id, device_id, state.pts, 0, update,
        );

        debug!(
            caller_id,
            channel_id,
            msg_count = req.id.len(),
            updated_read_state_messages,
            "handling channels.readMessageContents"
        );

        let resp = ChannelsReadMessageContentsResponse { result: true };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiChannelsReadmessagecontents as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesSetTypingHandler {
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
}

impl MessagesSetTypingHandler {
    /// Creates a `MessagesSetTypingHandler` wired with the given manager.
    pub fn new_with_manager(
        updates_manager: Arc<UpdatesManager>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    ) -> Self {
        Self {
            updates_manager,
            chat_participant_repo,
            channel_participant_repo,
        }
    }
}

impl RpcHandler for MessagesSetTypingHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let req = MessagesSetTypingRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let input_peer = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;

        let action = req.action.clone().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "action is required".to_string(),
        })?;

        let (peer, is_channel) = resolve_input_peer_with_default(
            input_peer,
            caller_id,
            normalized_context_app_id(context),
        )?;
        let from_peer = Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id: caller_id,
                app_id: normalized_context_app_id(context),
            })),
        };

        match peer.kind.as_ref() {
            Some(peer::Kind::PeerUser(target)) => {
                if target.user_id != caller_id {
                    let update = UkUpdate {
                        kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                            user_id: caller_id,
                            top_msg_id: req.top_msg_id,
                            action: Some(action),
                        })),
                    };
                    let _ = self.updates_manager.push_realtime_online_for_app(
                        app_id,
                        target.user_id,
                        Some(context.device_id()),
                        update,
                    );
                }
            }
            Some(peer::Kind::PeerChat(chat)) => {
                let update = UkUpdate {
                    kind: Some(uk_update::Kind::UpdateChatUserTyping(
                        UpdateChatUserTypingCtor {
                            chat_id: chat.chat_id,
                            from_id: Some(from_peer),
                            action: Some(action),
                        },
                    )),
                };
                let mut recipients = HashSet::new();
                let mut page = 1_u32;
                let page_size = 200_u32;
                loop {
                    let paged = block_on_repo(
                        self.chat_participant_repo
                            .list_by_chat(chat.chat_id, Pagination::new(page, page_size)),
                    )?;
                    let item_count = paged.items.len();
                    for participant in paged.items {
                        if participant.user_id != caller_id {
                            recipients.insert(participant.user_id);
                        }
                    }
                    if item_count == 0 || (page as i64) * (page_size as i64) >= paged.total {
                        break;
                    }
                    page = page.saturating_add(1);
                }
                for target_user_id in recipients {
                    let _ = self.updates_manager.push_realtime_online_for_app(
                        app_id,
                        target_user_id,
                        Some(context.device_id()),
                        update.clone(),
                    );
                }
            }
            Some(peer::Kind::PeerChannel(channel)) if is_channel => {
                let update = UkUpdate {
                    kind: Some(uk_update::Kind::UpdateChannelUserTyping(
                        UpdateChannelUserTypingCtor {
                            channel_id: channel.channel_id,
                            top_msg_id: req.top_msg_id,
                            from_id: Some(from_peer),
                            action: Some(action),
                        },
                    )),
                };
                let mut recipients = HashSet::new();
                let mut page = 1_u32;
                let page_size = 200_u32;
                loop {
                    let paged = block_on_repo(
                        self.channel_participant_repo
                            .list_by_channel(channel.channel_id, Pagination::new(page, page_size)),
                    )?;
                    let item_count = paged.items.len();
                    for participant in paged.items {
                        if participant.user_id != caller_id
                            && participant.role != crate::repository::chat_channel_entities::ChannelParticipantRole::Banned
                        {
                            recipients.insert(participant.user_id);
                        }
                    }
                    if item_count == 0 || (page as i64) * (page_size as i64) >= paged.total {
                        break;
                    }
                    page = page.saturating_add(1);
                }
                for target_user_id in recipients {
                    let _ = self.updates_manager.push_realtime_online_for_app(
                        app_id,
                        target_user_id,
                        Some(context.device_id()),
                        update.clone(),
                    );
                }
            }
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid peer for setTyping".to_string(),
                })
            }
        }

        debug!(caller_id, "handling messages.setTyping");
        Ok(MessagesSetTypingResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSettyping as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
