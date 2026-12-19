//! Application-scoped Wire2 operations for the trusted native host.

use std::sync::{atomic::Ordering, Arc, Mutex};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use im_protocol::protocol::{
    message_content, message_envelope, MessagesGetHistoryRequest, StoredMessage,
};
use mp_sdk_core::{
    app_session::AppSession,
    im::session::{AppImMessageEvent, AppImSession, AppOutboxStatus},
    MpSdkBuilder, PushTokenProvider,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::{sync::CancellationToken, task::LocalPoolHandle};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{sdk_error, RealKernel, State, Subscription, NEXT_SUBSCRIPTION};
use crate::{
    callbacks::{Completion, EventSink},
    error::FfiError,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireConfig {
    app_ref: String,
    noise_private_key_b64: String,
    expected_gateway: Option<String>,
}

impl WireConfig {
    /// Installs an independent X25519 key within the trusted host configuration.
    pub(super) fn apply(self, builder: MpSdkBuilder) -> Result<MpSdkBuilder, FfiError> {
        let encoded = Zeroizing::new(self.noise_private_key_b64);
        let secret = URL_SAFE_NO_PAD
            .decode(&*encoded)
            .map(Zeroizing::new)
            .map_err(|_| FfiError::invalid_params(&["im.noise_private_key_b64"]))?;
        let key = secret
            .as_slice()
            .try_into()
            .map_err(|_| FfiError::invalid_params(&["im.noise_private_key_b64"]))?;
        match self.expected_gateway {
            Some(gateway) => builder
                .im_wire2_with_expected_gateway(
                    &self.app_ref,
                    key,
                    url::Url::parse(&gateway)
                        .map_err(|_| FfiError::invalid_params(&["im.expected_gateway"]))?,
                )
                .map_err(sdk_error),
            None => Ok(builder.im_wire2(&self.app_ref, key)),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Open,
    OpenWithConsent,
    Send {
        conversation: String,
        client_message_id: Uuid,
        text: String,
    },
    SendStatus {
        client_message_id: Uuid,
    },
    History {
        conversation: String,
        limit: i32,
    },
    RegisterPushToken {
        provider: PushProvider,
        token: String,
    },
    ResolvePrivatePushPeer {
        session_ref: String,
    },
    Disconnect,
}

/// Wire names for the notification providers accepted by the shared app IM runtime.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PushProvider {
    Apns,
    ApnsSandbox,
    Fcm,
    Harmony,
}

impl From<PushProvider> for PushTokenProvider {
    fn from(provider: PushProvider) -> Self {
        match provider {
            PushProvider::Apns => Self::Apns,
            PushProvider::ApnsSandbox => Self::ApnsSandbox,
            PushProvider::Fcm => Self::Fcm,
            PushProvider::Harmony => Self::Harmony,
        }
    }
}

impl RealKernel {
    /// Owns the thread-affine protocol futures for this one host kernel.
    pub(super) fn protocol_worker(&self) -> &LocalPoolHandle {
        self.im_worker.get_or_init(|| LocalPoolHandle::new(1))
    }

    /// Runs protocol operations on one instance-owned pinned worker.
    pub(super) fn invoke_im(&self, session_id: String, request_json: String, done: Completion) {
        let state = self.state.clone();
        let request_json = Zeroizing::new(request_json);
        self.protocol_worker().spawn_pinned(move || async move {
            let result = tokio::select! {
                biased;
                () = state.stopped.cancelled() => Err(FfiError::not_initialized()),
                result = execute(&state, &session_id, &request_json) => result,
            };
            match result {
                Ok(value) => done.resolve(&value.to_string()),
                Err(error) => done.reject_err(&error),
            }
        });
    }

    /// Forwards committed messages until their application lease or subscription is closed.
    pub(super) fn subscribe_im(&self, session_id: &str, sink: EventSink) -> Result<u64, FfiError> {
        let (app, _) = app_for(&self.state, session_id)?;
        let mut messages = app.subscribe_im_messages().map_err(sdk_error)?;
        let mut subscriptions = self
            .state
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.state.stopped.is_cancelled() {
            return Err(FfiError::not_initialized());
        }
        let id = NEXT_SUBSCRIPTION.fetch_add(1, Ordering::Relaxed);
        let subscription = Arc::new(Subscription {
            sink: Mutex::new(Some(sink)),
            cancelled: CancellationToken::new(),
            cancel_stream: Box::new(|| {}),
        });
        subscriptions.insert(id, subscription.clone());
        let state = self.state.clone();
        self.runtime.handle().spawn(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    () = subscription.cancelled.cancelled() => break,
                    event = messages.next() => event,
                };
                let Some(event) = event else {
                    subscription.deliver(id, r#"{"kind":"closed"}"#);
                    break;
                };
                subscription.deliver(id, &message_event(event).to_string());
            }
            state
                .subscriptions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
        });
        Ok(id)
    }
}

/// Looks up the exact bound launch inside its owning SDK instance.
fn app_for(state: &State, id: &str) -> Result<(AppSession, Option<Arc<AppImSession>>), FfiError> {
    let sessions = state
        .app_sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let bound = sessions.get(id).ok_or_else(FfiError::not_initialized)?;
    bound.app.user_ref().map_err(sdk_error)?;
    Ok((bound.app.clone(), bound.im.clone()))
}

/// Applies one trusted host command using the existing bound account and protocol runtime.
async fn execute(state: &State, id: &str, request: &str) -> Result<Value, FfiError> {
    let request = serde_json::from_str(request)
        .map_err(|_| FfiError::invalid_with_reason("invalid_im_request"))?;
    let (app, opened) = app_for(state, id)?;
    if matches!(request, Request::Open | Request::OpenWithConsent) {
        let im = match request {
            Request::OpenWithConsent => app.im_with_consent().await,
            _ => app.im().await,
        }
        .map_err(sdk_error)?;
        let mut sessions = state
            .app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let bound = sessions.get_mut(id).ok_or_else(FfiError::not_initialized)?;
        let user = im.user_id().map_err(sdk_error)?;
        bound.im = Some(im);
        return Ok(json!({ "user_id": user.to_string() }));
    }
    let im = opened.ok_or_else(|| FfiError::surface_disabled("im_not_open"))?;
    match request {
        Request::Send {
            conversation,
            client_message_id,
            text,
        } => {
            im.queue_text(&conversation, client_message_id, text)
                .await
                .map_err(sdk_error)?;
            Ok(json!({}))
        }
        Request::SendStatus { client_message_id } => {
            let status = im
                .outbox_status(client_message_id)
                .await
                .map_err(sdk_error)?;
            Ok(match status {
                None => Value::Null,
                Some(AppOutboxStatus::Queued) => json!({ "state": "queued" }),
                Some(AppOutboxStatus::Rejected { code }) => {
                    json!({ "state": "rejected", "code": code })
                }
                Some(AppOutboxStatus::Sent(receipt)) => {
                    let key = receipt
                        .key
                        .ok_or_else(|| FfiError::general("invalid_send_receipt"))?;
                    json!({
                        "state": "sent", "conv_seq": key.conv_seq.to_string(),
                        "random_id": key.random_id.to_string(), "pts": receipt.pts.to_string(),
                    })
                }
            })
        }
        Request::History {
            conversation,
            limit,
        } => {
            if limit < 0 {
                return Err(FfiError::invalid_params(&["limit"]));
            }
            let conversation = im.private_conversation(&conversation).map_err(sdk_error)?;
            let page = im
                .history(MessagesGetHistoryRequest {
                    conversation: Some(conversation),
                    limit,
                    ..Default::default()
                })
                .await
                .map_err(sdk_error)?;
            let messages = page
                .messages
                .into_iter()
                .map(history_message)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({ "messages": messages, "top_conv_seq": page.top_conv_seq.to_string() }))
        }
        Request::RegisterPushToken { provider, token } => {
            im.register_push_token(provider.into(), token)
                .await
                .map_err(sdk_error)?;
            Ok(json!({}))
        }
        Request::ResolvePrivatePushPeer { session_ref } => {
            let peer = im
                .resolve_private_push_peer(&session_ref)
                .await
                .map_err(sdk_error)?;
            Ok(json!(peer.map(|user_id| user_id.to_string())))
        }
        Request::Disconnect => {
            im.disconnect().await.map_err(sdk_error)?;
            Ok(json!({}))
        }
        Request::Open | Request::OpenWithConsent => {
            unreachable!("opening resolved before IM operation dispatch")
        }
    }
}

/// Keeps exact coordinates as decimal strings and exposes only the PLAIN text projection.
fn history_message(message: StoredMessage) -> Result<Value, FfiError> {
    let key = message
        .key
        .ok_or_else(|| FfiError::general("invalid_history_message"))?;
    let Some(message_envelope::Payload::Plain(content)) =
        message.envelope.and_then(|value| value.payload)
    else {
        return Err(FfiError::general("invalid_history_message"));
    };
    let content = message
        .annotations
        .and_then(|value| value.edited_content)
        .unwrap_or(content);
    let text = match content.kind {
        Some(message_content::Kind::Text(text)) => Some(text.text),
        _ => None,
    };
    Ok(json!({
        "conv_seq": key.conv_seq.to_string(), "author_user_id": key.author_user_id.to_string(),
        "sent_at_ms": message.date_ms.to_string(), "outgoing": message.out, "text": text,
    }))
}

/// Projects committed messages and the bounded producer's history-reload signal.
fn message_event(event: AppImMessageEvent) -> Value {
    match event {
        AppImMessageEvent::Message(message) => json!({
            "kind": "message", "conversation": message.conversation,
            "conv_seq": message.conv_seq.to_string(), "author_user_id": message.author_user_id.to_string(),
            "outgoing": message.outgoing, "text": message.text,
        }),
        AppImMessageEvent::HistoryRequired { skipped } => {
            json!({ "kind": "history_required", "skipped": skipped.to_string() })
        }
    }
}
