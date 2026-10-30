//! messages.sendMessage / sendScreenshotNotification / sendMedia / sendMultiMedia / uploadEncryptedFile / forwardMessages handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;

pub struct MessagesSendMessageHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) billing_checker: Arc<dyn BillingChecker>,
    pub(super) send_store: Arc<dyn super::send_store::SendStore>,
}

impl MessagesSendMessageHandler {
    /// Creates a `MessagesSendMessageHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self::new_with_manager_channel_participants_and_billing(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            chat_participant_repo,
            None,
            Arc::new(NoOpBillingChecker),
        )
    }

    /// Creates a `MessagesSendMessageHandler` wired with the given manager and billing.
    pub fn new_with_manager_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_channel_participants_and_billing(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            chat_participant_repo,
            None,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMessageHandler` wired with the given manager channel participants and billing.
    pub fn new_with_manager_channel_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_contact_channel_participants_and_billing(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
            chat_participant_repo,
            channel_participant_repo,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMessageHandler` wired with the given manager contact channel participants and billing.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_contact_channel_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            dialog_repo,
            contact_repo,
            chat_participant_repo,
            channel_participant_repo,
            billing_checker,
            send_store,
        }
    }

    /// Sends a text message through the [`SendStore`](super::send_store::SendStore): one transaction on
    /// PostgreSQL, deduplicated by `random_id` (AB-H-23/24). Updates are published after commit.
    #[allow(clippy::too_many_arguments)]
    fn send_through_store(
        &self,
        context: &RpcContext,
        caller_id: i64,
        app_id: i64,
        device_id: i64,
        peer: &Peer,
        req: &MessagesSendMessageRequest,
        route_span: &tracing::Span,
    ) -> ProtocolResult<Vec<u8>> {
        use super::send_store::{
            publish_after_commit, SendOutcome, SendPlan, SendTarget, UpdateTarget,
        };
        let context_app_id = normalized_context_app_id(context);
        let text = req.message.as_str();
        let (peer_type, peer_id, target): (&'static str, i64, SendTarget) = {
            let _route_guard = route_span.enter();
            match peer.kind.as_ref() {
                Some(peer::Kind::PeerChannel(channel)) => (
                    "channel",
                    channel.channel_id,
                    SendTarget::Channel {
                        channel_id: channel.channel_id,
                    },
                ),
                Some(peer::Kind::PeerUser(user)) => (
                    "user",
                    user.user_id,
                    SendTarget::Users {
                        recipients: vec![user.user_id],
                    },
                ),
                Some(peer::Kind::PeerChat(chat)) => {
                    let members = resolve_chat_recipients(
                        &self.chat_participant_repo,
                        chat.chat_id,
                        caller_id,
                        "messages.sendMessage",
                    )?;
                    (
                        "chat",
                        chat.chat_id,
                        SendTarget::Users {
                            recipients: members,
                        },
                    )
                }
                _ => (
                    "messages",
                    caller_id,
                    SendTarget::Users {
                        recipients: Vec::new(),
                    },
                ),
            }
        };
        route_span.record(
            "chat.type",
            tracing::field::display(normalize_im_chat_type(peer_type)),
        );

        let build_update = |target: &UpdateTarget| -> UkUpdate {
            match peer_type {
                "channel" => channel_too_long_update(peer_id, target.pts),
                "user" => {
                    let shown_peer = if target.user_id == caller_id {
                        peer_id
                    } else {
                        caller_id
                    };
                    build_private_new_message_update(
                        caller_id,
                        shown_peer,
                        text,
                        target.message_id,
                        target.pts,
                        target.date,
                        context_app_id,
                    )
                }
                "chat" => build_chat_new_message_update(
                    caller_id,
                    peer_id,
                    text,
                    target.message_id,
                    target.pts,
                    target.date,
                    context_app_id,
                ),
                _ => pts_changed_update(),
            }
        };
        let plan = SendPlan {
            app_id,
            sender_id: caller_id,
            sender_device_id: device_id,
            target,
            messages: vec![plan_message(
                app_id,
                caller_id,
                "text",
                peer_type,
                peer_id,
                req.message.clone(),
                None,
                req.random_id,
            )],
            build_update: &build_update,
        };

        let outcome =
            accept_with_persist_span(self.send_store.as_ref(), &plan, peer_type, route_span);
        let (update, seq) = match outcome? {
            SendOutcome::Duplicate { message_ids, date } => {
                let message_id = message_ids.first().copied().unwrap_or_default();
                debug!(
                    caller_id,
                    peer_id, peer_type, message_id, "messages.sendMessage idempotent retry"
                );
                let (user_id, pts) = if peer_type == "channel" {
                    (0, message_id)
                } else {
                    (caller_id, message_id)
                };
                (
                    build_update(&UpdateTarget {
                        user_id,
                        message_id,
                        pts,
                        date,
                    }),
                    0,
                )
            }
            SendOutcome::Accepted {
                message_ids,
                updates,
                publish_pending,
            } => {
                if publish_pending {
                    publish_after_commit(&self.updates_manager, &updates);
                }
                let message_id = message_ids.first().copied().unwrap_or_default();
                self.upsert_send_dialogs(
                    app_id, caller_id, peer_type, peer_id, message_id, &updates,
                )?;
                let first = updates
                    .first()
                    .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
                (first.message.update.clone(), clamp_i64_to_i32(first.seq))
            }
        };

        debug!(
            caller_id,
            peer_id,
            peer_type,
            text_len = req.message.len(),
            "handling messages.sendMessage"
        );
        let payload = serde_json::json!({
            "peer_id": peer_id,
            "peer_type": peer_type,
            "message_len": req.message.len(),
            "has_reply_to": req.reply_to.is_some(),
            "random_id": req.random_id,
        });
        write_admin_log(
            &self.admin_log,
            peer_id,
            peer_type,
            caller_id,
            "messages.send_message",
            Some(payload),
        );
        Ok(send_message_response(vec![update], seq))
    }

    /// Updates the dialog snapshots after a send was committed (see [`upsert_send_dialogs`]).
    fn upsert_send_dialogs(
        &self,
        app_id: i64,
        caller_id: i64,
        peer_type: &str,
        peer_id: i64,
        message_id: i64,
        updates: &[super::send_store::WrittenUpdate],
    ) -> ProtocolResult<()> {
        let repos = SendDialogRepos {
            dialog_repo: &self.dialog_repo,
            contact_repo: self.contact_repo.as_ref(),
            channel_participant_repo: self.channel_participant_repo.as_ref(),
        };
        upsert_send_dialogs(
            &repos, app_id, caller_id, peer_type, peer_id, message_id, 1, updates,
        )
    }
}

impl RpcHandler for MessagesSendMessageHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let auth_span = tracing::info_span!(
            AUTH_CHECK_SPAN,
            delivery.stage = "auth",
            auth.state = tracing::field::Empty,
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let caller_id_result = {
            let _auth_guard = auth_span.enter();
            require_user_id(context)
        };
        match &caller_id_result {
            Ok(_) => {
                auth_span.record("auth.state", tracing::field::display("authenticated"));
                auth_span.record("status", tracing::field::display(normalize_im_status("ok")));
                auth_span.record("error.type", tracing::field::display("none"));
            }
            Err(_) => {
                auth_span.record("auth.state", tracing::field::display("unauthenticated"));
                auth_span.record(
                    "status",
                    tracing::field::display(normalize_im_status("error")),
                );
                auth_span.record("error.type", tracing::field::display("auth_failed"));
            }
        }
        let caller_id = caller_id_result?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();
        let req = MessagesSendMessageRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.message.trim().is_empty() {
            return Err(ProtocolError::InvalidMessageFormat);
        }
        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;

        let (peer, _is_channel) = resolve_input_peer_with_default(
            peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        let (quota_peer_id, quota_peer_type) = match peer.kind.as_ref() {
            Some(peer::Kind::PeerChannel(channel)) => (channel.channel_id, "channel"),
            Some(peer::Kind::PeerChat(chat)) => (chat.chat_id, "chat"),
            Some(peer::Kind::PeerUser(user)) => (user.user_id, "user"),
            _ => (0, "messages"),
        };
        if let Err(quota_error) = block_on_billing(self.billing_checker.check_message_quota(app_id))
        {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("message_send");
            log_billing_denied(
                &self.admin_log,
                quota_peer_id,
                quota_peer_type,
                caller_id,
                "messages.sendMessage",
                app_id,
                &denied,
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        let route_span = tracing::info_span!(
            MESSAGE_ROUTE_SPAN,
            delivery.stage = "route",
            chat.type = tracing::field::Empty,
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        self.send_through_store(
            context,
            caller_id,
            app_id,
            device_id,
            &peer,
            &req,
            &route_span,
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendmessage as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesSendScreenshotNotificationHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) send_store: Arc<dyn super::send_store::SendStore>,
}

impl MessagesSendScreenshotNotificationHandler {
    /// Creates a `MessagesSendScreenshotNotificationHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        _chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            dialog_repo,
            send_store,
        }
    }
}

impl RpcHandler for MessagesSendScreenshotNotificationHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();
        let req = MessagesSendScreenshotNotificationRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let reply_to = req
            .reply_to
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "reply_to is required".to_string(),
            })?;
        if req.random_id == 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "random_id is required".to_string(),
            });
        }

        let (peer, is_channel) = resolve_input_peer_with_default(
            peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        if is_channel {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "channel peers are not supported".to_string(),
            });
        }
        let Some(peer::Kind::PeerUser(recipient)) = peer.kind.as_ref() else {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "invalid peer".to_string(),
            });
        };
        let recipient_user_id = recipient.user_id;
        let reply_msg_id = match reply_to.kind.as_ref() {
            Some(input_reply_to::Kind::InputReplyToMessage(inner)) => inner.reply_to_msg_id,
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "reply_to message is required".to_string(),
                })
            }
        };
        if reply_msg_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "reply_to_msg_id must be > 0".to_string(),
            });
        }

        use super::send_store::{
            publish_after_commit, SendOutcome, SendPlan, SendTarget, UpdateTarget,
        };
        let context_app_id = normalized_context_app_id(context);
        let build_update = |target: &UpdateTarget| -> UkUpdate {
            build_private_service_message_update(
                caller_id,
                recipient_user_id,
                MessageAction {
                    kind: Some(message_action::Kind::MessageActionScreenshotTaken(
                        MessageActionScreenshotTakenCtor {},
                    )),
                },
                target.user_id == caller_id,
                reply_msg_id,
                target.message_id,
                target.pts,
                target.date,
                context_app_id,
            )
        };
        let plan = SendPlan {
            app_id,
            sender_id: caller_id,
            sender_device_id: device_id,
            target: SendTarget::Users {
                recipients: vec![recipient_user_id],
            },
            messages: vec![plan_message(
                app_id,
                caller_id,
                "service",
                "user",
                recipient_user_id,
                "screenshot_notification".to_string(),
                Some(serde_json::json!({
                    "reply_to_msg_id": reply_msg_id,
                    "random_id": req.random_id,
                    "service_action": "screenshot_taken",
                })),
                req.random_id,
            )],
            build_update: &build_update,
        };
        let (sender_update, sender_seq) = match self.send_store.accept(&plan)? {
            SendOutcome::Duplicate { message_ids, date } => {
                let message_id = message_ids.first().copied().unwrap_or_default();
                (
                    build_update(&UpdateTarget {
                        user_id: caller_id,
                        message_id,
                        pts: message_id,
                        date,
                    }),
                    0,
                )
            }
            SendOutcome::Accepted {
                message_ids,
                updates,
                publish_pending,
            } => {
                if publish_pending {
                    publish_after_commit(&self.updates_manager, &updates);
                }
                let message_id = message_ids.first().copied().unwrap_or_default();
                let (sender, recipients) = updates
                    .split_first()
                    .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
                for recipient in recipients {
                    upsert_dialog_snapshot(
                        &self.dialog_repo,
                        app_id,
                        Some(recipient.user_id),
                        "user",
                        caller_id,
                        message_id,
                        None,
                        1,
                        recipient.pts,
                    )?;
                }
                upsert_dialog_snapshot(
                    &self.dialog_repo,
                    app_id,
                    Some(caller_id),
                    "user",
                    recipient_user_id,
                    message_id,
                    Some(message_id),
                    0,
                    sender.pts,
                )?;
                (sender.message.update.clone(), sender.seq)
            }
        };

        write_admin_log(
            &self.admin_log,
            recipient_user_id,
            "user",
            caller_id,
            "messages.send_screenshot_notification",
            Some(serde_json::json!({
                "reply_to_msg_id": reply_msg_id,
                "random_id": req.random_id,
            })),
        );

        Ok(MessagesSendScreenshotNotificationResponse {
            result: Some(UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![sender_update],
                    users: vec![],
                    chats: vec![],
                    date: chrono::Utc::now().timestamp() as i32,
                    seq: clamp_i64_to_i32(sender_seq),
                })),
            }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendscreenshotnotification as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesSendMediaHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) feed_repo: Arc<dyn FeedInteractionRepository>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) billing_checker: Arc<dyn BillingChecker>,
    pub(super) send_store: Arc<dyn super::send_store::SendStore>,
}

impl MessagesSendMediaHandler {
    /// Creates a `MessagesSendMediaHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            Arc::new(NoOpBillingChecker),
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager and chat participants.
    pub fn new_with_manager_and_chat_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self::new_with_manager_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            Some(chat_participant_repo),
            None,
            Arc::new(NoOpBillingChecker),
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager and billing.
    pub fn new_with_manager_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            None,
            None,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager chat participants and billing.
    pub fn new_with_manager_chat_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            chat_participant_repo,
            None,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager chat and channel participants and billing.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_chat_and_channel_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_contact_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            None,
            chat_participant_repo,
            channel_participant_repo,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager contact chat and channel participants and billing.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_contact_chat_and_channel_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            feed_repo,
            dialog_repo,
            contact_repo,
            chat_participant_repo,
            channel_participant_repo,
            billing_checker,
            send_store,
        }
    }
}

impl RpcHandler for MessagesSendMediaHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();
        let req = MessagesSendMediaRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.media.is_none() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "media is required".to_string(),
            });
        }
        let feed_payload = extract_feed_binding_payload(req.media.as_ref())?;
        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;

        let (peer, is_channel) = resolve_input_peer_with_default(
            peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        let (quota_peer_id, quota_peer_type) = match peer.kind.as_ref() {
            Some(peer::Kind::PeerChannel(channel)) => (channel.channel_id, "channel"),
            Some(peer::Kind::PeerChat(chat)) => (chat.chat_id, "chat"),
            Some(peer::Kind::PeerUser(user)) => (user.user_id, "user"),
            _ => (0, "messages"),
        };
        if let Err(quota_error) = block_on_billing(self.billing_checker.check_message_quota(app_id))
        {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("message_send_media");
            log_billing_denied(
                &self.admin_log,
                quota_peer_id,
                quota_peer_type,
                caller_id,
                "messages.sendMedia",
                app_id,
                &denied,
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        use super::send_store::{
            publish_after_commit, SendOutcome, SendPlan, SendTarget, UpdateTarget,
        };
        let (peer_id, peer_type, target): (i64, &'static str, SendTarget) = match peer.kind.as_ref()
        {
            Some(peer::Kind::PeerChannel(channel)) if is_channel => (
                channel.channel_id,
                "channel",
                SendTarget::Channel {
                    channel_id: channel.channel_id,
                },
            ),
            _ if is_channel => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid channel peer".to_string(),
                });
            }
            Some(peer::Kind::PeerUser(user)) => (
                user.user_id,
                "user",
                SendTarget::Users {
                    recipients: vec![user.user_id],
                },
            ),
            Some(peer::Kind::PeerChat(chat)) => {
                let chat_participant_repo =
                    self.chat_participant_repo
                        .as_ref()
                        .ok_or_else(|| ProtocolError::RpcError {
                            code: 500,
                            message: "chat participant repository is required".to_string(),
                        })?;
                let members = resolve_chat_recipients(
                    chat_participant_repo,
                    chat.chat_id,
                    caller_id,
                    "messages.sendMedia",
                )?;
                (
                    chat.chat_id,
                    "chat",
                    SendTarget::Users {
                        recipients: members,
                    },
                )
            }
            _ => (
                caller_id,
                "messages",
                SendTarget::Users {
                    recipients: Vec::new(),
                },
            ),
        };
        let build_update = |target: &UpdateTarget| -> UkUpdate {
            if peer_type == "channel" {
                channel_too_long_update(peer_id, target.pts)
            } else {
                pts_changed_update()
            }
        };
        let media_content = if req.message.trim().is_empty() {
            "[media]".to_string()
        } else {
            req.message.clone()
        };
        let plan = SendPlan {
            app_id,
            sender_id: caller_id,
            sender_device_id: device_id,
            target,
            messages: vec![plan_message(
                app_id,
                caller_id,
                "media",
                peer_type,
                peer_id,
                media_content,
                extract_media_metadata(req.media.as_ref()),
                req.random_id,
            )],
            build_update: &build_update,
        };
        let (updates, seq, channel_message_id) = match self.send_store.accept(&plan)? {
            SendOutcome::Duplicate { message_ids, date } => {
                let message_id = message_ids.first().copied().unwrap_or_default();
                let user_id = if peer_type == "channel" { 0 } else { caller_id };
                (
                    vec![build_update(&UpdateTarget {
                        user_id,
                        message_id,
                        pts: message_id,
                        date,
                    })],
                    0,
                    None,
                )
            }
            SendOutcome::Accepted {
                message_ids,
                updates,
                publish_pending,
            } => {
                if publish_pending {
                    publish_after_commit(&self.updates_manager, &updates);
                }
                let message_id = message_ids.first().copied().unwrap_or_default();
                let repos = SendDialogRepos {
                    dialog_repo: &self.dialog_repo,
                    contact_repo: self.contact_repo.as_ref(),
                    channel_participant_repo: self.channel_participant_repo.as_ref(),
                };
                upsert_send_dialogs(
                    &repos, app_id, caller_id, peer_type, peer_id, message_id, 1, &updates,
                )?;
                let first = updates
                    .first()
                    .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
                let (seq, channel_message_id) = if peer_type == "channel" {
                    (0, Some(message_id))
                } else {
                    (clamp_i64_to_i32(first.seq), None)
                };
                (vec![first.message.update.clone()], seq, channel_message_id)
            }
        };

        if let (Some(feed_payload), Some(message_id)) = (feed_payload.as_ref(), channel_message_id)
        {
            block_on_repo(self.feed_repo.bind_message_feed(
                peer_id,
                message_id,
                feed_payload.feed_id.clone(),
                feed_payload.source_channel_id,
                feed_payload.source_message_id,
            ))?;
        }

        debug!(
            caller_id,
            peer_id,
            peer_type,
            caption_len = req.message.len(),
            feed_auto_bound = feed_payload.is_some() && channel_message_id.is_some(),
            "handling messages.sendMedia"
        );

        let payload = serde_json::json!({
            "peer_id": peer_id,
            "peer_type": peer_type,
            "caption_len": req.message.len(),
            "has_reply_to": req.reply_to.is_some(),
            "random_id": req.random_id,
        });
        write_admin_log(
            &self.admin_log,
            peer_id,
            peer_type,
            caller_id,
            "messages.send_media",
            Some(payload),
        );

        Ok(send_media_response(updates, seq))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendmedia as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesSendMultiMediaHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) feed_repo: Arc<dyn FeedInteractionRepository>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) billing_checker: Arc<dyn BillingChecker>,
    pub(super) send_store: Arc<dyn super::send_store::SendStore>,
}

impl MessagesSendMultiMediaHandler {
    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            None,
            None,
            Arc::new(NoOpBillingChecker),
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager and billing.
    pub fn new_with_manager_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            None,
            None,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager and chat participants.
    pub fn new_with_manager_and_chat_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self::new_with_manager_chat_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            Some(chat_participant_repo),
            Arc::new(NoOpBillingChecker),
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager chat participants and billing.
    pub fn new_with_manager_chat_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            chat_participant_repo,
            None,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager chat and channel participants and billing.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_chat_and_channel_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        Self::new_with_manager_contact_chat_and_channel_participants_and_billing(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            None,
            chat_participant_repo,
            channel_participant_repo,
            billing_checker,
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager contact chat and channel participants and billing.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_contact_chat_and_channel_participants_and_billing(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
        billing_checker: Arc<dyn BillingChecker>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            feed_repo,
            dialog_repo,
            contact_repo,
            chat_participant_repo,
            channel_participant_repo,
            billing_checker,
            send_store,
        }
    }
}

impl RpcHandler for MessagesSendMultiMediaHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();
        let req = MessagesSendMultiMediaRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.multi_media.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "multi_media is required".to_string(),
            });
        }
        let peer_input = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let (peer, is_channel) = resolve_input_peer_with_default(
            peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        let (quota_peer_id, quota_peer_type) = match peer.kind.as_ref() {
            Some(peer::Kind::PeerChannel(channel)) => (channel.channel_id, "channel"),
            Some(peer::Kind::PeerChat(chat)) => (chat.chat_id, "chat"),
            Some(peer::Kind::PeerUser(user)) => (user.user_id, "user"),
            _ => (0, "messages"),
        };
        if let Err(quota_error) = block_on_billing(self.billing_checker.check_message_quota(app_id))
        {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("message_send_multi_media");
            log_billing_denied(
                &self.admin_log,
                quota_peer_id,
                quota_peer_type,
                caller_id,
                "messages.sendMultiMedia",
                app_id,
                &denied,
            );
            return Err(quota_error_to_protocol_error(denied));
        }

        let mut feed_payloads = Vec::with_capacity(req.multi_media.len());
        for single in &req.multi_media {
            let media = match single.kind.as_ref() {
                Some(input_single_media::Kind::InputSingleMedia(inner)) => inner.media.as_ref(),
                None => None,
            };
            if media.is_none() {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "multi_media item requires media".to_string(),
                });
            }
            feed_payloads.push(extract_feed_binding_payload(media)?);
        }

        use super::send_store::{
            publish_after_commit, SendOutcome, SendPlan, SendTarget, UpdateTarget,
        };
        let (peer_id, peer_type, target): (i64, &'static str, SendTarget) = match peer.kind.as_ref()
        {
            Some(peer::Kind::PeerChannel(channel)) if is_channel => (
                channel.channel_id,
                "channel",
                SendTarget::Channel {
                    channel_id: channel.channel_id,
                },
            ),
            _ if is_channel => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "invalid channel peer".to_string(),
                });
            }
            Some(peer::Kind::PeerUser(user)) => (
                user.user_id,
                "user",
                SendTarget::Users {
                    recipients: vec![user.user_id],
                },
            ),
            Some(peer::Kind::PeerChat(chat)) => {
                let chat_participant_repo =
                    self.chat_participant_repo
                        .as_ref()
                        .ok_or_else(|| ProtocolError::RpcError {
                            code: 500,
                            message: "chat participant repository is required".to_string(),
                        })?;
                let members = resolve_chat_recipients(
                    chat_participant_repo,
                    chat.chat_id,
                    caller_id,
                    "messages.sendMultiMedia",
                )?;
                (
                    chat.chat_id,
                    "chat",
                    SendTarget::Users {
                        recipients: members,
                    },
                )
            }
            _ => (
                caller_id,
                "messages",
                SendTarget::Users {
                    recipients: Vec::new(),
                },
            ),
        };
        let build_update = |target: &UpdateTarget| -> UkUpdate {
            if peer_type == "channel" {
                channel_too_long_update(peer_id, target.pts)
            } else {
                pts_changed_update()
            }
        };
        let messages = req
            .multi_media
            .iter()
            .map(|single| {
                let (content, media_metadata, random_id) = match single.kind.as_ref() {
                    Some(input_single_media::Kind::InputSingleMedia(inner)) => (
                        if inner.message.trim().is_empty() {
                            "[media]".to_string()
                        } else {
                            inner.message.clone()
                        },
                        extract_media_metadata(inner.media.as_ref()),
                        inner.random_id,
                    ),
                    None => ("[media]".to_string(), None, 0),
                };
                plan_message(
                    app_id,
                    caller_id,
                    "media",
                    peer_type,
                    peer_id,
                    content,
                    media_metadata,
                    random_id,
                )
            })
            .collect();
        let plan = SendPlan {
            app_id,
            sender_id: caller_id,
            sender_device_id: device_id,
            target,
            messages,
            build_update: &build_update,
        };
        let (updates, seq, channel_message_ids) = match self.send_store.accept(&plan)? {
            SendOutcome::Duplicate { message_ids, date } => {
                let message_id = message_ids.first().copied().unwrap_or_default();
                let last = message_ids.last().copied().unwrap_or_default();
                let user_id = if peer_type == "channel" { 0 } else { caller_id };
                (
                    vec![build_update(&UpdateTarget {
                        user_id,
                        message_id,
                        pts: last,
                        date,
                    })],
                    0,
                    Vec::new(),
                )
            }
            SendOutcome::Accepted {
                message_ids,
                updates,
                publish_pending,
            } => {
                if publish_pending {
                    publish_after_commit(&self.updates_manager, &updates);
                }
                let top_message_id = message_ids.last().copied().unwrap_or_default();
                let repos = SendDialogRepos {
                    dialog_repo: &self.dialog_repo,
                    contact_repo: self.contact_repo.as_ref(),
                    channel_participant_repo: self.channel_participant_repo.as_ref(),
                };
                upsert_send_dialogs(
                    &repos,
                    app_id,
                    caller_id,
                    peer_type,
                    peer_id,
                    top_message_id,
                    req.multi_media.len() as i32,
                    &updates,
                )?;
                let first = updates
                    .first()
                    .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
                if peer_type == "channel" {
                    (vec![first.message.update.clone()], 0, message_ids)
                } else {
                    (
                        vec![first.message.update.clone()],
                        clamp_i64_to_i32(first.seq),
                        Vec::new(),
                    )
                }
            }
        };

        let mut auto_bound_count = 0_i64;
        for (payload, message_id) in feed_payloads.iter().zip(channel_message_ids.iter()) {
            if let Some(feed_payload) = payload {
                block_on_repo(self.feed_repo.bind_message_feed(
                    peer_id,
                    *message_id,
                    feed_payload.feed_id.clone(),
                    feed_payload.source_channel_id,
                    feed_payload.source_message_id,
                ))?;
                auto_bound_count = auto_bound_count.saturating_add(1);
            }
        }

        debug!(
            caller_id,
            peer_id,
            peer_type,
            media_count = req.multi_media.len(),
            auto_bound_count,
            "handling messages.sendMultiMedia"
        );

        let payload = serde_json::json!({
            "peer_id": peer_id,
            "peer_type": peer_type,
            "media_count": req.multi_media.len(),
            "auto_bound_count": auto_bound_count,
        });
        write_admin_log(
            &self.admin_log,
            peer_id,
            peer_type,
            caller_id,
            "messages.send_multi_media",
            Some(payload),
        );

        Ok(send_multi_media_response(updates, seq))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendmultimedia as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesUploadEncryptedFileHandler {
    pub(super) billing_checker: Arc<dyn BillingChecker>,
}

impl MessagesUploadEncryptedFileHandler {
    /// Creates a new `MessagesUploadEncryptedFileHandler`.
    pub fn new() -> Self {
        Self {
            billing_checker: Arc::new(NoOpBillingChecker),
        }
    }

    /// Creates a `MessagesUploadEncryptedFileHandler` wired with the given billing.
    pub fn new_with_billing(billing_checker: Arc<dyn BillingChecker>) -> Self {
        Self { billing_checker }
    }
}

impl Default for MessagesUploadEncryptedFileHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl RpcHandler for MessagesUploadEncryptedFileHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let app_id = required_context_app_id(context);
        if let Err(quota_error) =
            block_on_billing(self.billing_checker.check_upload_quota(app_id, 0))
        {
            let denied = quota_error
                .with_scope(app_id.to_string())
                .with_resource("encrypted_file_upload");
            warn!(
                app_id,
                error_code = ?denied.code,
                error_message = %denied.message,
                "billing denied messages.uploadEncryptedFile"
            );
            return Err(quota_error_to_protocol_error(denied));
        }
        let req = MessagesUploadEncryptedFileRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let peer = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let file = req.file.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "file is required".to_string(),
        })?;

        let chat_id = match peer.kind.as_ref() {
            Some(im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(inner)) => {
                inner.chat_id
            }
            _ => 0,
        };
        if chat_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "invalid encrypted chat id".to_string(),
            });
        }

        let (file_id, key_fingerprint) = match file.kind.as_ref() {
            Some(
                im_protocol::protocol::input_encrypted_file::Kind::InputEncryptedFileUploaded(
                    inner,
                ),
            ) => (inner.id.as_str(), inner.key_fingerprint),
            Some(im_protocol::protocol::input_encrypted_file::Kind::InputEncryptedFile(inner)) => {
                (inner.id.as_str(), 0)
            }
            Some(
                im_protocol::protocol::input_encrypted_file::Kind::InputEncryptedFileBigUploaded(
                    inner,
                ),
            ) => (inner.id.as_str(), inner.key_fingerprint),
            _ => {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "unsupported encrypted file input".to_string(),
                });
            }
        };
        if file_id.trim().is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "file id must not be empty".to_string(),
            });
        }

        let generated_id = stable_i64_hash(file_id);
        let generated_access_hash = stable_i64_hash(&format!("{}:{}", chat_id, file_id));
        Ok(upload_encrypted_file_response(
            generated_id,
            generated_access_hash,
            0,
            key_fingerprint,
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesUploadencryptedfile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesForwardMessagesHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) feed_repo: Arc<dyn FeedInteractionRepository>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) send_store: Arc<dyn super::send_store::SendStore>,
}

impl MessagesForwardMessagesHandler {
    /// Creates a `MessagesForwardMessagesHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager_and_contact_repo(
            admin_log,
            updates_manager,
            feed_repo,
            message_repo,
            dialog_repo,
            None,
        )
    }

    /// Creates a `MessagesForwardMessagesHandler` wired with the given manager and contact repo.
    pub fn new_with_manager_and_contact_repo(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        feed_repo: Arc<dyn FeedInteractionRepository>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            feed_repo,
            dialog_repo,
            contact_repo,
            send_store,
        }
    }
}

impl RpcHandler for MessagesForwardMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id = required_context_app_id(context);
        let device_id = context.device_id();
        let req = MessagesForwardMessagesRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        if req.id.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "id is required".to_string(),
            });
        }
        if req.id.iter().any(|id| *id <= 0) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "forward message ids must be positive".to_string(),
            });
        }
        if !req.random_id.is_empty() && req.random_id.len() != req.id.len() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "random_id length must match id length".to_string(),
            });
        }

        let from_peer_input = req
            .from_peer
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "from_peer is required".to_string(),
            })?;
        let to_peer_input = req
            .to_peer
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "to_peer is required".to_string(),
            })?;

        let (from_peer, _) = resolve_input_peer_with_default(
            from_peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        let (source_peer_id, source_peer_type, source_channel_id_opt) =
            match from_peer.kind.as_ref() {
                Some(peer::Kind::PeerChannel(channel)) => {
                    (channel.channel_id, "channel", Some(channel.channel_id))
                }
                Some(peer::Kind::PeerChat(chat)) => (chat.chat_id, "chat", None),
                Some(peer::Kind::PeerUser(user)) => (user.user_id, "user", None),
                _ => (caller_id, "messages", None),
            };

        let (to_peer, to_is_channel) = resolve_input_peer_with_default(
            to_peer_input,
            caller_id,
            normalized_context_app_id(context),
        )?;
        use super::send_store::{
            publish_after_commit, SendOutcome, SendPlan, SendTarget, UpdateTarget,
        };
        let (target_peer_id, target_peer_type, target): (i64, &'static str, SendTarget) =
            match to_peer.kind.as_ref() {
                Some(peer::Kind::PeerChannel(channel)) if to_is_channel => (
                    channel.channel_id,
                    "channel",
                    SendTarget::Channel {
                        channel_id: channel.channel_id,
                    },
                ),
                _ if to_is_channel => {
                    return Err(ProtocolError::RpcError {
                        code: 400,
                        message: "invalid channel peer".to_string(),
                    });
                }
                Some(peer::Kind::PeerUser(user)) => (
                    user.user_id,
                    "user",
                    SendTarget::Users {
                        recipients: vec![user.user_id],
                    },
                ),
                // Chat members are not notified by a forward (unchanged legacy behaviour).
                Some(peer::Kind::PeerChat(chat)) => (
                    chat.chat_id,
                    "chat",
                    SendTarget::Users {
                        recipients: Vec::new(),
                    },
                ),
                _ => (
                    caller_id,
                    "messages",
                    SendTarget::Users {
                        recipients: Vec::new(),
                    },
                ),
            };
        let build_update = |target: &UpdateTarget| -> UkUpdate {
            if target_peer_type == "channel" {
                channel_too_long_update(target_peer_id, target.pts)
            } else {
                pts_changed_update()
            }
        };
        let messages = req
            .id
            .iter()
            .enumerate()
            .map(|(index, source_message_id)| {
                plan_message(
                    app_id,
                    caller_id,
                    "forward",
                    target_peer_type,
                    target_peer_id,
                    format!("forward:{}:{}", source_peer_id, source_message_id),
                    None,
                    req.random_id.get(index).copied().unwrap_or(0),
                )
            })
            .collect();
        let plan = SendPlan {
            app_id,
            sender_id: caller_id,
            sender_device_id: device_id,
            target,
            messages,
            build_update: &build_update,
        };
        let (updates, seq, generated_message_ids) = match self.send_store.accept(&plan)? {
            SendOutcome::Duplicate { message_ids, date } => {
                let message_id = message_ids.first().copied().unwrap_or_default();
                let last = message_ids.last().copied().unwrap_or_default();
                let user_id = if target_peer_type == "channel" {
                    0
                } else {
                    caller_id
                };
                (
                    vec![build_update(&UpdateTarget {
                        user_id,
                        message_id,
                        pts: last,
                        date,
                    })],
                    0,
                    Vec::new(),
                )
            }
            SendOutcome::Accepted {
                message_ids,
                updates,
                publish_pending,
            } => {
                if publish_pending {
                    publish_after_commit(&self.updates_manager, &updates);
                }
                // A forward into a channel never touched dialogs (unchanged legacy behaviour).
                if target_peer_type != "channel" {
                    let repos = SendDialogRepos {
                        dialog_repo: &self.dialog_repo,
                        contact_repo: self.contact_repo.as_ref(),
                        channel_participant_repo: None,
                    };
                    upsert_send_dialogs(
                        &repos,
                        app_id,
                        caller_id,
                        target_peer_type,
                        target_peer_id,
                        message_ids.last().copied().unwrap_or_default(),
                        req.id.len() as i32,
                        &updates,
                    )?;
                }
                let first = updates
                    .first()
                    .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
                let seq = if target_peer_type == "channel" {
                    0
                } else {
                    clamp_i64_to_i32(first.seq)
                };
                (vec![first.message.update.clone()], seq, message_ids)
            }
        };

        let mut auto_bound_count = 0_i64;
        if let (Some(source_channel_id), "channel") = (source_channel_id_opt, target_peer_type) {
            for (source_message_id, generated_message_id) in
                req.id.iter().zip(generated_message_ids.iter())
            {
                if let Some(source_feed_ref) = block_on_repo(
                    self.feed_repo
                        .get_message_feed(source_channel_id, *source_message_id as i64),
                )? {
                    block_on_repo(
                        self.feed_repo.bind_message_feed(
                            target_peer_id,
                            *generated_message_id,
                            source_feed_ref.feed_id,
                            source_feed_ref
                                .source_channel_id
                                .or(Some(source_channel_id)),
                            source_feed_ref
                                .source_message_id
                                .or(Some(*source_message_id as i64)),
                        ),
                    )?;
                    auto_bound_count = auto_bound_count.saturating_add(1);
                }
            }
        }

        debug!(
            caller_id,
            source_peer_id,
            source_peer_type,
            target_peer_id,
            target_peer_type,
            forwarded_count = req.id.len(),
            auto_bound_count,
            "handling messages.forwardMessages"
        );

        let payload = serde_json::json!({
            "from_peer_id": source_peer_id,
            "from_peer_type": source_peer_type,
            "to_peer_id": target_peer_id,
            "to_peer_type": target_peer_type,
            "forwarded_count": req.id.len(),
            "auto_bound_count": auto_bound_count,
        });
        write_admin_log(
            &self.admin_log,
            target_peer_id,
            target_peer_type,
            caller_id,
            "messages.forward_messages",
            Some(payload),
        );

        Ok(forward_messages_response(updates, seq))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesForwardmessages as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

// ---------------------------------------------------------------- shared send helpers (AB-H-23/24)

/// Target type a message is stored under (`protocol_messages.target_type`).
fn stored_peer_type(peer_type: &str) -> &'static str {
    match peer_type {
        "chat" => "chat",
        "channel" => "channel",
        _ => "user",
    }
}

/// One message of a [`SendPlan`](super::send_store::SendPlan): stored type, target, protocol metadata, optional
/// media metadata and the client key (`random_id`, when non-zero). The store sets the protocol message id.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_message(
    app_id: i64,
    caller_id: i64,
    message_type: &str,
    peer_type: &str,
    peer_id: i64,
    content: String,
    media_metadata: Option<serde_json::Value>,
    random_id: i64,
) -> NewMessageEntity {
    let stored_type = stored_peer_type(peer_type);
    let mut message = NewMessageEntity::new(
        app_id,
        caller_id,
        message_type.to_string(),
        stored_type.to_string(),
        content,
    );
    message.target_id = Some(peer_id.to_string());
    let mut metadata =
        build_protocol_message_metadata(caller_id, stored_type, peer_id, None, media_metadata);
    if random_id != 0 {
        if let Some(object) = metadata.as_object_mut() {
            object.insert(
                "client_message_id".to_string(),
                serde_json::json!(random_id.to_string()),
            );
        }
    }
    message.metadata = Some(metadata);
    message
}

/// Members of `chat_id` other than the caller, after checking that the caller is a member (403 otherwise).
pub(super) fn resolve_chat_recipients(
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    chat_id: i64,
    caller_id: i64,
    method: &str,
) -> ProtocolResult<Vec<i64>> {
    let is_member = block_on_repo(chat_participant_repo.is_member(chat_id, caller_id))?;
    if !is_member {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "chat access denied".to_string(),
        });
    }
    let members: Vec<i64> = collect_chat_member_user_ids(chat_participant_repo, chat_id)?
        .into_iter()
        .filter(|member| *member != caller_id)
        .collect();
    info!(
        caller_id,
        chat_id,
        member_count = members.len(),
        method,
        "send chat fanout members resolved"
    );
    Ok(members)
}

/// `UpdateChannelTooLong` telling channel readers to fetch up to `pts`.
pub(super) fn channel_too_long_update(channel_id: i64, pts: i64) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateChannelTooLong(
            UpdateChannelTooLongCtor {
                channel_id,
                pts: Some(clamp_i64_to_i32(pts)),
            },
        )),
    }
}

/// `UpdatePtsChanged` (no pts of its own; clients resync).
pub(super) fn pts_changed_update() -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
    }
}

/// Runs `store.accept(plan)` inside the persist span and records the outcome on both spans.
pub(super) fn accept_with_persist_span(
    store: &dyn super::send_store::SendStore,
    plan: &super::send_store::SendPlan<'_>,
    peer_type: &str,
    route_span: &tracing::Span,
) -> ProtocolResult<super::send_store::SendOutcome> {
    let persist_span = tracing::info_span!(
        MESSAGE_PERSIST_SPAN,
        delivery.stage = "persist",
        chat.type = %normalize_im_chat_type(peer_type),
        status = tracing::field::Empty,
        error.type = tracing::field::Empty
    );
    let outcome = {
        let _persist_guard = persist_span.enter();
        store.accept(plan)
    };
    let (status, error_type) = if outcome.is_ok() {
        ("ok", "none")
    } else {
        ("error", "persist_error")
    };
    for span in [&persist_span, route_span] {
        span.record(
            "status",
            tracing::field::display(normalize_im_status(status)),
        );
        span.record("error.type", tracing::field::display(error_type));
    }
    outcome
}

/// Repositories the post-commit dialog updates need.
pub(super) struct SendDialogRepos<'a> {
    pub(super) dialog_repo: &'a Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<&'a Arc<dyn ContactRepository>>,
    pub(super) channel_participant_repo: Option<&'a Arc<dyn ChannelParticipantRepository>>,
}

/// Dialog snapshots of a committed send (same values as before AB-H-23). `updates` is the store's list: for users
/// the sender's update first, then each recipient's; for a channel the single channel update.
/// - channel: every other participant gets `unread` and the top message, the caller's top message moves;
/// - user: the recipient's dialog (auto-archived by the contact rules) gets `unread`, the sender's top moves;
/// - chat: each member that got an update gets `unread`, the sender's top moves;
/// - anything else: no dialog.
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_send_dialogs(
    repos: &SendDialogRepos<'_>,
    app_id: i64,
    caller_id: i64,
    peer_type: &str,
    peer_id: i64,
    top_message_id: i64,
    unread: i32,
    updates: &[super::send_store::WrittenUpdate],
) -> ProtocolResult<()> {
    match peer_type {
        "channel" => {
            if let Some(channel_participant_repo) = repos.channel_participant_repo {
                for member_user_id in
                    collect_channel_participant_user_ids(channel_participant_repo, peer_id)?
                {
                    if member_user_id == caller_id {
                        continue;
                    }
                    upsert_dialog_snapshot(
                        repos.dialog_repo,
                        app_id,
                        Some(member_user_id),
                        "channel",
                        peer_id,
                        top_message_id,
                        None,
                        unread,
                        top_message_id,
                    )?;
                }
            }
            upsert_dialog_snapshot(
                repos.dialog_repo,
                app_id,
                Some(caller_id),
                "channel",
                peer_id,
                top_message_id,
                Some(top_message_id),
                0,
                top_message_id,
            )
        }
        "user" | "chat" => {
            let (sender, recipients) = updates
                .split_first()
                .ok_or_else(|| ProtocolError::InternalError("send without updates".into()))?;
            for recipient in recipients {
                if peer_type == "user" {
                    upsert_dialog_snapshot_with_auto_archive(
                        repos.dialog_repo,
                        repos.contact_repo,
                        app_id,
                        Some(recipient.user_id),
                        "user",
                        caller_id,
                        top_message_id,
                        None,
                        unread,
                        recipient.pts,
                    )?;
                } else {
                    upsert_dialog_snapshot(
                        repos.dialog_repo,
                        app_id,
                        Some(recipient.user_id),
                        "chat",
                        peer_id,
                        top_message_id,
                        None,
                        unread,
                        recipient.pts,
                    )?;
                }
            }
            upsert_dialog_snapshot(
                repos.dialog_repo,
                app_id,
                Some(caller_id),
                peer_type,
                peer_id,
                top_message_id,
                Some(top_message_id),
                0,
                sender.pts,
            )
        }
        _ => Ok(()),
    }
}
