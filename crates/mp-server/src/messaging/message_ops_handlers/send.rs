//! messages.sendMessage / sendScreenshotNotification / sendMedia / sendMultiMedia / forwardMessages handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use mp_im::routing::send::batch::{
    execute_batch_send, BatchSendHost, BatchSendPlan, BatchSendScope, LegacyBatchMethod,
};
use mp_im::routing::send::single::{
    execute_screenshot_send, execute_text_send, SingleSendHost, SingleSendMessage,
};
use mp_im::routing::send::store::SendPlan as SharedSendPlan;
use mp_im::routing::send::{LegacySendPeer, LegacyTextSend, SendOutcome, SendScope, WrittenUpdate};

pub struct MessagesSendMessageHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) send_store: Arc<super::send_store::SendStore>,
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
        Self::new_with_manager_contact_channel_participants(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
            chat_participant_repo,
            None,
        )
    }

    /// Creates a `MessagesSendMessageHandler` wired with the given manager contact and channel participants.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_contact_channel_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            dialog_repo,
            contact_repo,
            chat_participant_repo,
            channel_participant_repo,
            send_store,
        }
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
        let send = LegacyTextSend::decode(params, caller_id, normalized_context_app_id(context))?;
        let route_span = tracing::info_span!(
            MESSAGE_ROUTE_SPAN,
            delivery.stage = "route",
            chat.type = tracing::field::Empty,
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let host = PlatformSingleSend {
            admin_log: &self.admin_log,
            updates_manager: &self.updates_manager,
            dialogs: SendDialogRepos {
                dialog_repo: &self.dialog_repo,
                contact_repo: self.contact_repo.as_ref(),
                channel_participant_repo: self.channel_participant_repo.as_ref(),
            },
            chat_participant_repo: Some(&self.chat_participant_repo),
            route_span: Some(&route_span),
            store: self.send_store.as_ref(),
        };
        execute_text_send(&host, app_id, device_id, send)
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
    pub(super) send_store: Arc<super::send_store::SendStore>,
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
    /// Runs the shared screenshot flow using the authenticated account and connection scope.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let sender_id = require_user_id(context)?;
        let scope = SendScope {
            app_id: required_context_app_id(context),
            sender_id,
            device_id: context.device_id(),
        };
        let host = PlatformSingleSend {
            admin_log: &self.admin_log,
            updates_manager: &self.updates_manager,
            dialogs: SendDialogRepos {
                dialog_repo: &self.dialog_repo,
                contact_repo: None,
                channel_participant_repo: None,
            },
            chat_participant_repo: None,
            route_span: None,
            store: self.send_store.as_ref(),
        };
        execute_screenshot_send(&host, scope, normalized_context_app_id(context), params)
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
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) send_store: Arc<super::send_store::SendStore>,
}

impl MessagesSendMediaHandler {
    /// Creates a `MessagesSendMediaHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager_contact_chat_and_channel_participants(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
            None,
            None,
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager and chat participants.
    pub fn new_with_manager_and_chat_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self::new_with_manager_contact_chat_and_channel_participants(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
            Some(chat_participant_repo),
            None,
        )
    }

    /// Creates a `MessagesSendMediaHandler` wired with the given manager contact, chat and channel participants.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_contact_chat_and_channel_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            dialog_repo,
            contact_repo,
            chat_participant_repo,
            channel_participant_repo,
            send_store,
        }
    }
}

impl RpcHandler for MessagesSendMediaHandler {
    /// Runs the shared batch flow against the configured host repositories.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = PlatformBatchSend {
            admin_log: &self.admin_log,
            updates_manager: &self.updates_manager,
            dialogs: SendDialogRepos {
                dialog_repo: &self.dialog_repo,
                contact_repo: self.contact_repo.as_ref(),
                channel_participant_repo: self.channel_participant_repo.as_ref(),
            },
            chat_participant_repo: self.chat_participant_repo.as_ref(),
            store: self.send_store.as_ref(),
        };
        execute_batch_send(&host, context, LegacyBatchMethod::Media, params)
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
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    pub(super) chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
    pub(super) channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    pub(super) send_store: Arc<super::send_store::SendStore>,
}

impl MessagesSendMultiMediaHandler {
    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager_contact_chat_and_channel_participants(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
            None,
            None,
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager and chat participants.
    pub fn new_with_manager_and_chat_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        Self::new_with_manager_contact_chat_and_channel_participants(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
            Some(chat_participant_repo),
            None,
        )
    }

    /// Creates a `MessagesSendMultiMediaHandler` wired with the given manager contact, chat and channel participants.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_manager_contact_chat_and_channel_participants(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
        chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
        channel_participant_repo: Option<Arc<dyn ChannelParticipantRepository>>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            dialog_repo,
            contact_repo,
            chat_participant_repo,
            channel_participant_repo,
            send_store,
        }
    }
}

impl RpcHandler for MessagesSendMultiMediaHandler {
    /// Runs the shared batch flow against the configured host repositories.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = PlatformBatchSend {
            admin_log: &self.admin_log,
            updates_manager: &self.updates_manager,
            dialogs: SendDialogRepos {
                dialog_repo: &self.dialog_repo,
                contact_repo: self.contact_repo.as_ref(),
                channel_participant_repo: self.channel_participant_repo.as_ref(),
            },
            chat_participant_repo: self.chat_participant_repo.as_ref(),
            store: self.send_store.as_ref(),
        };
        execute_batch_send(&host, context, LegacyBatchMethod::Album, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendmultimedia as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesForwardMessagesHandler {
    pub(super) admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
    pub(super) updates_manager: Arc<UpdatesManager>,
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) contact_repo: Option<Arc<dyn ContactRepository>>,
    chat_participant_repo: Option<Arc<dyn ChatParticipantRepository>>,
    pub(super) send_store: Arc<super::send_store::SendStore>,
}

impl MessagesForwardMessagesHandler {
    /// Creates a `MessagesForwardMessagesHandler` wired with the given manager.
    pub fn new_with_manager(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
    ) -> Self {
        Self::new_with_manager_and_contact_repo(
            admin_log,
            updates_manager,
            message_repo,
            dialog_repo,
            None,
        )
    }

    /// Creates a `MessagesForwardMessagesHandler` wired with the given manager and contact repo.
    pub fn new_with_manager_and_contact_repo(
        admin_log: Arc<dyn AdminLogRepository + Send + Sync>,
        updates_manager: Arc<UpdatesManager>,
        message_repo: Arc<dyn MessageRepository>,
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Option<Arc<dyn ContactRepository>>,
    ) -> Self {
        let send_store = super::send_store::select_send_store(&message_repo, &updates_manager);
        Self {
            admin_log,
            updates_manager,
            dialog_repo,
            contact_repo,
            chat_participant_repo: None,
            send_store,
        }
    }

    /// Supplies the membership repository used to authorize group endpoints.
    pub fn with_chat_participants(
        mut self,
        repository: Arc<dyn ChatParticipantRepository>,
    ) -> Self {
        self.chat_participant_repo = Some(repository);
        self
    }
}

impl RpcHandler for MessagesForwardMessagesHandler {
    /// Runs the shared batch flow against the configured host repositories.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = PlatformBatchSend {
            admin_log: &self.admin_log,
            updates_manager: &self.updates_manager,
            dialogs: SendDialogRepos {
                dialog_repo: &self.dialog_repo,
                contact_repo: self.contact_repo.as_ref(),
                channel_participant_repo: None,
            },
            chat_participant_repo: self.chat_participant_repo.as_ref(),
            store: self.send_store.as_ref(),
        };
        execute_batch_send(&host, context, LegacyBatchMethod::Forward, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesForwardmessages as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Connects a shared single send to native repositories and the text RPC's tracing spans.
struct PlatformSingleSend<'a> {
    admin_log: &'a Arc<dyn AdminLogRepository + Send + Sync>,
    updates_manager: &'a UpdatesManager,
    dialogs: SendDialogRepos<'a>,
    chat_participant_repo: Option<&'a Arc<dyn ChatParticipantRepository>>,
    route_span: Option<&'a tracing::Span>,
    store: &'a super::send_store::SendStore,
}

impl SingleSendHost for PlatformSingleSend<'_> {
    /// Resolves a group in the same application used to store the text message.
    fn text_group_recipients(&self, scope: SendScope, chat_id: i64) -> ProtocolResult<Vec<i64>> {
        let repository = self.chat_participant_repo.ok_or_else(chat_access_denied)?;
        let _route_guard = self.route_span.map(tracing::Span::enter);
        resolve_chat_recipients(
            repository,
            scope.app_id,
            chat_id,
            scope.sender_id,
            "messages.sendMessage",
        )
    }

    /// Attaches the native message representation and calls the configured send transaction.
    fn accept(
        &self,
        destination: LegacySendPeer,
        plan: SharedSendPlan<'_, SingleSendMessage>,
    ) -> ProtocolResult<SendOutcome> {
        let (peer_type, peer_id) = destination.peer();
        let app_id = plan.app_id;
        let sender_id = plan.sender_id;
        let native = super::send_store::SendPlan {
            app_id,
            sender_id,
            sender_device_id: plan.sender_device_id,
            target: plan.target,
            messages: plan
                .messages
                .into_iter()
                .map(|message| {
                    plan_message(
                        app_id,
                        sender_id,
                        message.message_type,
                        peer_type,
                        peer_id,
                        message.body,
                        message.metadata,
                        message.random_id,
                    )
                })
                .collect(),
            build_update: plan.build_update,
        };
        if let Some(route_span) = self.route_span {
            route_span.record(
                "chat.type",
                tracing::field::display(normalize_im_chat_type(peer_type)),
            );
            accept_with_persist_span(self.store, &native, peer_type, route_span)
        } else {
            self.store.accept(&native)
        }
    }

    /// Publishes the updates that the committed transaction left pending.
    fn publish(&self, updates: &[WrittenUpdate]) {
        super::send_store::publish_after_commit(self.updates_manager, updates);
    }

    /// Advances dialog positions using the repositories selected by the RPC.
    fn update_dialogs(
        &self,
        scope: SendScope,
        destination: LegacySendPeer,
        top_id: i64,
        updates: &[WrittenUpdate],
    ) -> ProtocolResult<()> {
        let (peer_type, peer_id) = destination.peer();
        upsert_send_dialogs(
            &self.dialogs,
            scope.app_id,
            scope.sender_id,
            peer_type,
            peer_id,
            top_id,
            1,
            updates,
        )
    }

    /// Persists the existing audit event through the platform audit service.
    fn audit(
        &self,
        scope: SendScope,
        destination: LegacySendPeer,
        action: &'static str,
        payload: serde_json::Value,
    ) {
        let (peer_type, peer_id) = destination.peer();
        write_admin_log(
            self.admin_log,
            peer_id,
            peer_type,
            scope.sender_id,
            action,
            Some(payload),
        );
    }
}

/// Connects the shared batch handler to the existing transaction, fanout and audit services.
struct PlatformBatchSend<'a> {
    admin_log: &'a Arc<dyn AdminLogRepository + Send + Sync>,
    updates_manager: &'a UpdatesManager,
    dialogs: SendDialogRepos<'a>,
    chat_participant_repo: Option<&'a Arc<dyn ChatParticipantRepository>>,
    store: &'a super::send_store::SendStore,
}

impl BatchSendHost for PlatformBatchSend<'_> {
    /// Reads the compatibility default for connections without an application.
    fn default_app_id(&self) -> i64 {
        crate::config::get_default_app_id()
    }

    /// Authorizes the group and collects other recipients in the storage application.
    fn media_recipients(
        &self,
        scope: BatchSendScope,
        chat_id: i64,
        method: LegacyBatchMethod,
    ) -> ProtocolResult<Vec<i64>> {
        resolve_media_chat_recipients(
            self.chat_participant_repo,
            scope.app_id,
            chat_id,
            scope.sender_id,
            method.name(),
        )
    }

    /// Checks membership in the sender's application before accepting a forward.
    fn authorize_forward_chat(&self, scope: BatchSendScope, chat_id: i64) -> ProtocolResult<()> {
        let repository = self.chat_participant_repo.ok_or_else(chat_access_denied)?;
        require_chat_membership(repository, scope.app_id, chat_id, scope.sender_id)
    }

    /// Converts the shared plan into native message entities and uses the configured send store.
    fn accept(&self, plan: BatchSendPlan) -> ProtocolResult<SendOutcome> {
        use super::send_store::{SendPlan, UpdateTarget};
        let (peer_type, peer_id) = plan.destination.peer();
        let app_id = plan.scope.app_id;
        let sender_id = plan.scope.sender_id;
        let messages = plan
            .messages
            .into_iter()
            .map(|item| {
                plan_message(
                    app_id,
                    sender_id,
                    plan.message_type,
                    peer_type,
                    peer_id,
                    item.body,
                    None,
                    item.random_id,
                )
            })
            .collect();
        let build_update = |target: &UpdateTarget| plan.destination.batch_update(target.pts);
        self.store.accept(&SendPlan {
            app_id,
            sender_id,
            sender_device_id: plan.scope.device_id,
            target: plan.target,
            messages,
            build_update: &build_update,
        })
    }

    /// Sends notifications for records already committed by the transaction.
    fn publish(&self, updates: &[WrittenUpdate]) {
        super::send_store::publish_after_commit(self.updates_manager, updates);
    }

    /// Applies the stored position and unread count to the host's dialog snapshots.
    fn update_dialogs(
        &self,
        scope: BatchSendScope,
        destination: LegacySendPeer,
        top_id: i64,
        count: i32,
        updates: &[WrittenUpdate],
    ) -> ProtocolResult<()> {
        let (peer_type, peer_id) = destination.peer();
        upsert_send_dialogs(
            &self.dialogs,
            scope.app_id,
            scope.sender_id,
            peer_type,
            peer_id,
            top_id,
            count,
            updates,
        )
    }

    /// Records the existing action through the host audit repository.
    fn audit(
        &self,
        scope: BatchSendScope,
        destination: LegacySendPeer,
        action: &'static str,
        payload: serde_json::Value,
    ) {
        let (peer_type, peer_id) = destination.peer();
        write_admin_log(
            self.admin_log,
            peer_id,
            peer_type,
            scope.sender_id,
            action,
            Some(payload),
        );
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

/// Resolves a media chat target after requiring the host's participant repository.
fn resolve_media_chat_recipients(
    repository: Option<&Arc<dyn ChatParticipantRepository>>,
    app_id: i64,
    chat_id: i64,
    caller_id: i64,
    method: &str,
) -> ProtocolResult<Vec<i64>> {
    let repository = repository.ok_or_else(|| ProtocolError::RpcError {
        code: 500,
        message: "chat participant repository is required".into(),
    })?;
    resolve_chat_recipients(repository, app_id, chat_id, caller_id, method)
}

/// Returns other members from the same application used to persist the group message.
pub(super) fn resolve_chat_recipients(
    chat_participant_repo: &Arc<dyn ChatParticipantRepository>,
    app_id: i64,
    chat_id: i64,
    caller_id: i64,
    method: &str,
) -> ProtocolResult<Vec<i64>> {
    require_chat_membership(chat_participant_repo, app_id, chat_id, caller_id)?;
    let members: Vec<i64> = collect_chat_member_user_ids(chat_participant_repo, app_id, chat_id)?
        .into_iter()
        .filter(|member| *member != caller_id)
        .collect();
    info!(
        app_id,
        caller_id,
        chat_id,
        member_count = members.len(),
        method,
        "send chat fanout members resolved"
    );
    Ok(members)
}

/// Checks the sender's membership in the application used for the write.
fn require_chat_membership(
    repository: &Arc<dyn ChatParticipantRepository>,
    app_id: i64,
    chat_id: i64,
    caller_id: i64,
) -> ProtocolResult<()> {
    let is_member = block_on_repo(repository.is_member_for_app(app_id, chat_id, caller_id))?;
    debug!(
        app_id,
        chat_id, caller_id, is_member, "checked send chat membership"
    );
    if !is_member {
        return Err(chat_access_denied());
    }
    Ok(())
}

/// Returns the same denial for missing group access regardless of the endpoint.
fn chat_access_denied() -> ProtocolError {
    ProtocolError::RpcError {
        code: 403,
        message: "chat access denied".into(),
    }
}

/// Runs `store.accept(plan)` inside the persist span and records the outcome on both spans.
pub(super) fn accept_with_persist_span(
    store: &super::send_store::SendStore,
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
