//! Shared execution of one compatibility text or screenshot message.

use im_protocol::protocol::MessagesSendScreenshotNotificationResponse;
use im_protocol::ProtocolResult;
use prost::Message;

use super::screenshot::LegacyScreenshotSend;
use super::store::SendPlan;
use super::{
    encode_text_send_receipt, send_updates_receipt, LegacySendPeer, LegacyTextSend, SendOutcome,
    SendScope, UpdateTarget, WrittenUpdate,
};

/// Content and client key for a single compatibility message.
pub struct SingleSendMessage {
    pub message_type: &'static str,
    pub body: String,
    pub metadata: Option<serde_json::Value>,
    pub random_id: i64,
}

/// Host operations needed to execute a compatibility text or screenshot send.
pub trait SingleSendHost {
    /// Authorizes the sending account and returns the members of a text destination group.
    fn text_group_recipients(&self, scope: SendScope, chat_id: i64) -> ProtocolResult<Vec<i64>>;

    /// Maps the shared plan into the host store and commits the native message and updates.
    fn accept(
        &self,
        destination: LegacySendPeer,
        plan: SendPlan<'_, SingleSendMessage>,
    ) -> ProtocolResult<SendOutcome>;

    /// Publishes pending updates after the store commits the batch.
    fn publish(&self, updates: &[WrittenUpdate]);

    /// Advances snapshots in the context of the committed single send.
    fn update_dialogs(
        &self,
        scope: SendScope,
        destination: LegacySendPeer,
        top_id: i64,
        updates: &[WrittenUpdate],
    ) -> ProtocolResult<()>;

    /// Writes the method's existing audit action through the host repository.
    fn audit(
        &self,
        scope: SendScope,
        destination: LegacySendPeer,
        action: &'static str,
        payload: serde_json::Value,
    );
}

/// Sends a validated text message and completes the compatibility receipt.
pub fn execute_text_send(
    host: &impl SingleSendHost,
    app_id: i64,
    device_id: i64,
    send: LegacyTextSend,
) -> ProtocolResult<Vec<u8>> {
    let scope = SendScope {
        app_id,
        device_id,
        sender_id: send.sender_id,
    };
    let destination = send.destination;
    let target = send.target(|chat_id| host.text_group_recipients(scope, chat_id))?;
    let request = send.request();
    let build_update = |position: &UpdateTarget| send.build_update(position);
    let outcome = host.accept(
        destination,
        SendPlan {
            app_id: scope.app_id,
            sender_id: scope.sender_id,
            sender_device_id: scope.device_id,
            target,
            messages: vec![SingleSendMessage {
                message_type: "text",
                body: request.message.clone(),
                metadata: None,
                random_id: request.random_id,
            }],
            build_update: &build_update,
        },
    )?;
    let (update, seq) = send.receipt(outcome, |top_id, updates, publish_pending| {
        after_commit(host, scope, destination, top_id, updates, publish_pending)
    })?;
    let (peer_type, peer_id) = destination.peer();
    tracing::debug!(
        app_id = scope.app_id,
        peer_type,
        peer_id,
        text_len = request.message.len(),
        "completed text send"
    );
    host.audit(
        scope,
        destination,
        "messages.send_message",
        serde_json::json!({
            "peer_id": peer_id,
            "peer_type": peer_type,
            "message_len": request.message.len(),
            "has_reply_to": request.reply_to.is_some(),
            "random_id": request.random_id,
        }),
    );
    Ok(encode_text_send_receipt(update, seq))
}

/// Validates and executes a private screenshot notification through the native send store.
pub fn execute_screenshot_send(
    host: &impl SingleSendHost,
    scope: SendScope,
    connection_app: Option<i64>,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let send = LegacyScreenshotSend::decode(params, scope.sender_id, connection_app)?;
    let destination = LegacySendPeer::User(send.recipient_id());
    let random_id = send.random_id();
    let reply_id = send.reply_id();
    let build_update = |position: &UpdateTarget| send.build_update(position);
    let outcome = host.accept(
        destination,
        SendPlan {
            app_id: scope.app_id,
            sender_id: scope.sender_id,
            sender_device_id: scope.device_id,
            target: send.target(),
            messages: vec![SingleSendMessage {
                message_type: "service",
                body: "screenshot_notification".into(),
                metadata: Some(serde_json::json!({
                    "reply_to_msg_id": reply_id,
                    "random_id": random_id,
                    "service_action": "screenshot_taken",
                })),
                random_id,
            }],
            build_update: &build_update,
        },
    )?;
    let (update, seq) = send.receipt(outcome, |top_id, updates, publish_pending| {
        after_commit(host, scope, destination, top_id, updates, publish_pending)
    })?;
    tracing::debug!(
        app_id = scope.app_id,
        recipient_id = send.recipient_id(),
        "completed screenshot notification"
    );
    host.audit(
        scope,
        destination,
        "messages.send_screenshot_notification",
        serde_json::json!({
            "reply_to_msg_id": reply_id,
            "random_id": random_id,
        }),
    );
    Ok(MessagesSendScreenshotNotificationResponse {
        result: Some(send_updates_receipt(update, seq)),
    }
    .encode_to_vec())
}

/// Resolves pending publication before applying the committed dialog changes.
fn after_commit(
    host: &impl SingleSendHost,
    scope: SendScope,
    destination: LegacySendPeer,
    top_id: i64,
    updates: &[WrittenUpdate],
    publish_pending: bool,
) -> ProtocolResult<()> {
    if publish_pending {
        host.publish(updates);
    }
    host.update_dialogs(scope, destination, top_id, updates)
}
