//! messages.deleteMessages / editMessage / updatePinnedMessage / sendReaction and channels.deleteMessages handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use mp_im::routing::message_deletion::{route_deletions, DeletedMessage, MessageDeletionPeer};

pub struct DeleteMessagesHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
}

impl DeleteMessagesHandler {
    /// Creates a new `DeleteMessagesHandler`.
    pub fn new(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager(
            admin_log,
            message_repo,
            dialog_repo,
            Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
                crate::messaging::update_state::UpdateStateManager::new(),
            ))),
        )
    }

    /// Creates a `DeleteMessagesHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            admin_log,
            message_repo,
            dialog_repo,
            updates_manager,
            chat_participant_repo: None,
        }
    }

    /// Creates a `DeleteMessagesHandler` wired with the given manager and chat participants.
    pub fn new_with_manager_and_chat_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        updates_manager: Arc<UpdatesManager>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self {
            admin_log,
            message_repo,
            dialog_repo,
            updates_manager,
            chat_participant_repo: Some(chat_participant_repo),
        }
    }
}

impl RpcHandler for DeleteMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;

        let req = MessagesDeleteMessagesRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let revoke = req.revoke.unwrap_or(false);
        let ids = &req.id;

        ensure_positive_ids(ids)?;
        enforce_revoke_window(context, revoke)?;

        debug!(
            caller_id,
            msg_count = ids.len(),
            revoke,
            "handling messages.deleteMessages"
        );

        let app_id = required_explicit_context_app_id(context)?;
        let selected = authorized_delete_messages(
            &self.message_repo,
            self.chat_participant_repo.as_ref(),
            app_id,
            caller_id,
            ids,
        )?;
        let selected_ids: Vec<_> = selected.iter().map(|message| message.id).collect();
        let affected_dialogs = if selected_ids.is_empty() {
            Vec::new()
        } else {
            deleted_message_affected_dialogs(
                &self.dialog_repo,
                &self.message_repo,
                app_id,
                caller_id,
                ids,
            )?
        };
        let mut members = HashMap::new();
        if let Some(repo) = self.chat_participant_repo.as_ref().filter(|_| revoke) {
            let chats: HashSet<_> = selected.iter().filter_map(message_target_chat_id).collect();
            for chat_id in chats {
                members.insert(
                    chat_id,
                    collect_chat_member_user_ids(repo, app_id, chat_id)?,
                );
            }
        }
        let deleted: HashSet<_> = if selected_ids.is_empty() {
            HashSet::new()
        } else {
            block_on_repo(
                self.message_repo
                    .delete_selected_messages(app_id, &selected_ids),
            )?
            .into_iter()
            .collect()
        };
        let changed_dialogs = if deleted.is_empty() {
            Vec::new()
        } else {
            recalculate_deleted_message_dialogs(
                &self.updates_manager,
                &self.dialog_repo,
                &self.message_repo,
                app_id,
                caller_id,
                affected_dialogs,
            )?
        };
        let committed = selected
            .iter()
            .filter(|message| deleted.contains(&message.id))
            .map(|message| {
                let peer = match message_target_chat_id(message) {
                    Some(chat_id) => MessageDeletionPeer::Chat(chat_id),
                    None => MessageDeletionPeer::Private {
                        sender: message_sender_id(message),
                        recipient: message_target_user_id(message),
                    },
                };
                DeletedMessage {
                    id: protocol_message_id_from_entity(message),
                    peer,
                }
            });
        let batch = route_deletions(ids, committed, caller_id, revoke, &members);
        let mut pts = 0;
        let mut pts_count = 0;
        for (user_id, changes) in batch {
            let (device_id, count) = (
                if caller_id == user_id {
                    context.device_id()
                } else {
                    0
                },
                clamp_i64_to_i32(changes.ids.len() as i64),
            );
            let position = record_delete_messages_update_for_user(
                &self.updates_manager,
                app_id,
                user_id,
                device_id,
                &changes.ids,
                count,
            );
            if user_id == caller_id {
                pts = position;
                pts_count = count;
            }
            for dialog in &changed_dialogs {
                if dialog.app_id == app_id
                    && changes.includes_dialog(&dialog.peer_type, dialog.peer_id)
                    && dialog.owner_user_id.is_none_or(|owner| owner == user_id)
                {
                    record_dialog_state_update_for_user(
                        &self.updates_manager,
                        app_id,
                        user_id,
                        device_id,
                        dialog,
                    );
                }
            }
        }
        info!(
            app_id,
            caller_id,
            requested_count = ids.len(),
            deleted_count = deleted.len(),
            revoke,
            "messages.deleteMessages removed selected messages"
        );

        if revoke {
            let payload = serde_json::json!({ "ids": ids, "count": ids.len() });
            write_admin_log(
                &self.admin_log,
                0,
                "messages",
                caller_id,
                "messages.revoke",
                Some(payload),
            );
        }

        Ok(affected_messages_response(pts, pts_count))
    }

    fn method_id(&self) -> i32 {
        -443640366
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Rejects edits until scoped message state and reliable synchronization exist.
pub(super) struct MessagesEditMessageNotImplementedHandler;

impl RpcHandler for MessagesEditMessageNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: "messages.editMessage not implemented".to_string(),
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesEditmessage as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct UpdatePinnedMessageHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
}

impl UpdatePinnedMessageHandler {
    /// Creates a new `UpdatePinnedMessageHandler`.
    pub fn new(admin_log: Arc<dyn AdminLogRepository + Send + Sync>) -> Self {
        Self { admin_log }
    }
}

impl RpcHandler for UpdatePinnedMessageHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;

        let req = MessagesUpdatePinnedMessageRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let unpin = req.unpin.unwrap_or(false);
        let silent = req.silent.unwrap_or(false);

        if req.id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message id must be positive".to_string(),
            });
        }
        if req.peer.is_none() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "peer is required".to_string(),
            });
        }

        debug!(
            caller_id,
            msg_id = req.id,
            unpin,
            silent,
            "handling messages.updatePinnedMessage"
        );

        let payload = serde_json::json!({
            "id": req.id,
            "unpin": unpin,
            "silent": silent,
        });
        write_admin_log(
            &self.admin_log,
            0,
            "messages",
            caller_id,
            "messages.update_pin",
            Some(payload),
        );

        Ok(pin_updates_response())
    }

    fn method_id(&self) -> i32 {
        -760547348
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct ChannelsDeleteMessagesHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) message_repo: Option<Arc<dyn MessageRepository>>,
    pub(super) dialog_repo: Option<Arc<dyn DialogRepository>>,
    pub(super) channel_repo: Option<Arc<dyn ChannelRepository>>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) updates_manager: Option<Arc<UpdatesManager>>,
}

pub(super) const CHANNEL_ADMIN_RIGHT_DELETE_MESSAGES: i64 = 1 << 3;

/// Returns whether it can delete channel messages.
pub(super) fn can_delete_channel_messages(
    channel: &ChannelEntity,
    caller_id: i64,
    participant: Option<&ChannelParticipantEntity>,
) -> bool {
    if channel.creator_id == caller_id {
        return true;
    }
    let Some(participant) = participant else {
        return false;
    };
    matches!(participant.role, ChannelParticipantRole::Admin)
        && participant.admin_rights & CHANNEL_ADMIN_RIGHT_DELETE_MESSAGES != 0
}

/// Returns the channel participant required error.
pub(super) fn channel_participant_required_error() -> ProtocolError {
    ProtocolError::RpcError {
        code: 403,
        message: "caller is not channel participant".to_string(),
    }
}

/// Rejects reaction writes until the full aggregate and synchronization transaction exists.
pub(super) struct MessagesSendReactionNotImplementedHandler;

impl RpcHandler for MessagesSendReactionNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: "messages.sendReaction not implemented".to_string(),
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendreaction as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Repositories `ChannelsDeleteMessagesHandler` needs for a local (non-remote) delete.
type LocalRepositories<'a> = (
    &'a Arc<dyn MessageRepository>,
    &'a Arc<dyn DialogRepository>,
    &'a Arc<dyn ChannelRepository>,
    &'a Arc<dyn ChannelParticipantRepository>,
    &'a Arc<UpdatesManager>,
);

impl ChannelsDeleteMessagesHandler {
    /// Creates a new `ChannelsDeleteMessagesHandler`.
    pub fn new(admin_log: Arc<dyn AdminLogRepository + Send + Sync>) -> Self {
        Self {
            admin_log,
            message_repo: None,
            dialog_repo: None,
            channel_repo: None,
            channel_participant_repo: None,
            updates_manager: None,
        }
    }

    /// Creates a `ChannelsDeleteMessagesHandler` wired with the given repositories.
    pub fn new_with_repositories(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            admin_log,
            message_repo: Some(message_repo),
            dialog_repo: Some(dialog_repo),
            channel_repo: Some(channel_repo),
            channel_participant_repo: Some(channel_participant_repo),
            updates_manager: Some(updates_manager),
        }
    }

    /// Returns the require local repositories.
    pub(super) fn require_local_repositories(&self) -> ProtocolResult<LocalRepositories<'_>> {
        let missing = || {
            ProtocolError::InternalError(
                "channels.deleteMessages requires repository-backed handler".to_string(),
            )
        };
        Ok((
            self.message_repo.as_ref().ok_or_else(missing)?,
            self.dialog_repo.as_ref().ok_or_else(missing)?,
            self.channel_repo.as_ref().ok_or_else(missing)?,
            self.channel_participant_repo.as_ref().ok_or_else(missing)?,
            self.updates_manager.as_ref().ok_or_else(missing)?,
        ))
    }
}

impl RpcHandler for ChannelsDeleteMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;

        let req = ChannelsDeleteMessagesRequest::decode(params)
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

        debug!(
            caller_id,
            channel_id,
            msg_count = req.id.len(),
            "handling channels.deleteMessages"
        );

        let (message_repo, dialog_repo, channel_repo, channel_participant_repo, updates_manager) =
            self.require_local_repositories()?;
        let app_id =
            normalized_context_app_id(context).unwrap_or_else(crate::config::get_default_app_id);
        let channel = block_on_repo(channel_repo.find_by_id(channel_id))?.ok_or_else(|| {
            ProtocolError::RpcError {
                code: 404,
                message: format!("channel {} not found", channel_id),
            }
        })?;
        if channel.deleted_at.is_some() {
            return Err(ProtocolError::RpcError {
                code: 404,
                message: format!("channel {} not found", channel_id),
            });
        }

        let caller_participant = if channel.creator_id == caller_id {
            None
        } else {
            Some(
                block_on_repo(channel_participant_repo.get(channel_id, caller_id))?.ok_or_else(
                    || ProtocolError::RpcError {
                        code: 403,
                        message: "caller is not channel participant".to_string(),
                    },
                )?,
            )
        };
        if !can_delete_channel_messages(&channel, caller_id, caller_participant.as_ref()) {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "insufficient channel delete permissions".to_string(),
            });
        }

        let affected_dialogs = deleted_message_affected_dialogs(
            dialog_repo,
            message_repo,
            app_id,
            caller_id,
            &req.id,
        )?;
        let deleted_count =
            block_on_repo(message_repo.delete_by_protocol_message_ids(app_id, req.id.as_slice()))?;
        let changed_dialogs = recalculate_deleted_message_dialogs(
            updates_manager,
            dialog_repo,
            message_repo,
            app_id,
            caller_id,
            affected_dialogs,
        )?;

        let pts_count = deleted_count as i32;
        let pts = if deleted_count > 0 {
            let pts = record_delete_channel_messages_update_for_channel(
                updates_manager,
                app_id,
                context.device_id(),
                channel_id,
                &req.id,
                pts_count,
            );
            for dialog in &changed_dialogs {
                record_dialog_state_update_for_user(
                    updates_manager,
                    app_id,
                    caller_id,
                    context.device_id(),
                    dialog,
                );
            }
            pts
        } else {
            0
        };
        info!(
            app_id,
            caller_id,
            channel_id,
            requested_count = req.id.len(),
            deleted_count,
            "channels.deleteMessages removed repository messages"
        );

        let payload = serde_json::json!({
            "ids": req.id,
            "count": pts_count,
        });
        write_admin_log(
            &self.admin_log,
            channel_id,
            "channel",
            caller_id,
            "channels.delete_messages",
            Some(payload),
        );

        let resp = ChannelsDeleteMessagesResponse {
            result: Some(MessagesAffectedMessages {
                kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                    MessagesAffectedMessagesCtor {
                        pts: i64::from(pts),
                        pts_count,
                    },
                )),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        -2067661490
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
