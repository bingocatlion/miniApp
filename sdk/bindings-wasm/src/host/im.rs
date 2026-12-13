//! Browser IM client tied to the authenticated application launch.

use super::{failure, object, sdk_failure, stopped, HostState, WasmAppSession, WasmSubscription};
use crate::messaging::{encode_outbox_status, envelope_history};
use js_sys::Function;
use mp_sdk_core::im::session::{AppImMessageEvent, AppImSession};
use serde_json::json;
use std::{rc::Weak, sync::Arc};
use tokio::sync::watch;
use uuid::Uuid;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const MESSAGE_TYPES: &str = r#"
export type HostImEvent =
    | { kind: 'message'; conversation: string; convSeq: string; authorUserId: string; outgoing: boolean; text: string | null }
    | { kind: 'history_required'; skipped: string };
"#;

#[wasm_bindgen]
impl WasmAppSession {
    /// Opens the bound application's PLAIN Wire2 client, or resumes its existing channel.
    pub async fn im(&self) -> Result<WasmAppImClient, JsValue> {
        let host = self.host.upgrade().ok_or_else(stopped)?;
        let session = host
            .run(|_sdk| async { self.session.im().await.map_err(sdk_failure) })
            .await?;
        Ok(WasmAppImClient {
            host: self.host.clone(),
            session,
        })
    }

    /// Subscribes to committed messages for this launch across Wire2 reconnects.
    #[wasm_bindgen(js_name = subscribeImMessages)]
    pub fn subscribe_im_messages(
        &self,
        #[wasm_bindgen(unchecked_param_type = "(event: HostImEvent) => void")] callback: Function,
    ) -> Result<WasmSubscription, JsValue> {
        let host = self.host.upgrade().ok_or_else(stopped)?;
        host.sdk()?;
        let mut closed = host.closed.subscribe();
        let mut messages = self.session.subscribe_im_messages().map_err(sdk_failure)?;
        let (cancel, mut cancelled) = watch::channel(());
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    _ = closed.changed() => break,
                    _ = cancelled.changed() => break,
                    event = messages.next() => event,
                };
                let Some(event) = event else { break };
                let event = match event {
                    AppImMessageEvent::Message(message) => json!({
                        "kind": "message",
                        "conversation": message.conversation,
                        "convSeq": message.conv_seq.to_string(),
                        "authorUserId": message.author_user_id.to_string(),
                        "outgoing": message.outgoing,
                        "text": message.text,
                    }),
                    AppImMessageEvent::HistoryRequired { skipped } => {
                        json!({ "kind": "history_required", "skipped": skipped.to_string() })
                    }
                };
                let Ok(event) = object(&event) else { break };
                if callback.call1(&JsValue::UNDEFINED, &event).is_err() {
                    tracing::debug!("browser IM message callback failed");
                    break;
                }
            }
        });
        Ok(WasmSubscription {
            cancel: Box::new(move || cancel.send_replace(())),
        })
    }
}

/// PLAIN browser IM for one admitted application and account.
#[wasm_bindgen]
pub struct WasmAppImClient {
    host: Weak<HostState>,
    session: Arc<AppImSession>,
}

#[wasm_bindgen]
impl WasmAppImClient {
    /// Returns the authenticated IM user ID as an exact decimal string.
    #[wasm_bindgen(js_name = userId)]
    pub fn user_id(&self) -> Result<String, JsValue> {
        self.host.upgrade().ok_or_else(stopped)?.sdk()?;
        self.session
            .user_id()
            .map(|id| id.to_string())
            .map_err(sdk_failure)
    }

    /// Persists a private text message to the application's browser outbox.
    pub async fn send(
        &self,
        conversation: String,
        client_message_id: String,
        text: String,
    ) -> Result<(), JsValue> {
        let id = client_id(&client_message_id)?;
        let host = self.host.upgrade().ok_or_else(stopped)?;
        host.run(|_sdk| async move {
            self.session
                .queue_text(&conversation, id, text)
                .await
                .map_err(sdk_failure)
        })
        .await
    }

    /// Returns the persisted send state and the gateway's exact receipt coordinates.
    #[wasm_bindgen(js_name = sendStatus, unchecked_return_type = "Wire2OutboxStatus | null")]
    pub async fn send_status(&self, client_message_id: String) -> Result<JsValue, JsValue> {
        let id = client_id(&client_message_id)?;
        let host = self.host.upgrade().ok_or_else(stopped)?;
        host.run(|_sdk| async {
            encode_outbox_status(self.session.outbox_status(id).await.map_err(sdk_failure)?)
        })
        .await
    }

    /// Reads private history or an authorized basic-group history page for the bound account.
    #[wasm_bindgen(unchecked_return_type = "Wire2HistoryPage")]
    pub async fn history(
        &self,
        conversation: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2HistoryQuery")] query: JsValue,
    ) -> Result<JsValue, JsValue> {
        let host = self.host.upgrade().ok_or_else(stopped)?;
        host.run(|_sdk| async move {
            let target = self
                .session
                .history_conversation(&conversation)
                .map_err(sdk_failure)?;
            let request = envelope_history::request_for_conversation(target, query)?;
            let page = self.session.history(request).await.map_err(sdk_failure)?;
            envelope_history::response(&conversation, page)
        })
        .await
    }

    /// Suspends this link while the application remains bound.
    pub async fn disconnect(&self) -> Result<(), JsValue> {
        let host = self.host.upgrade().ok_or_else(stopped)?;
        host.run(|_sdk| async { self.session.disconnect().await.map_err(sdk_failure) })
            .await
    }
}

/// Parses the caller's stable message ID without coercing it through JavaScript numbers.
fn client_id(raw: &str) -> Result<Uuid, JsValue> {
    Uuid::parse_str(raw).map_err(|_| failure(4000, "client message ID must be a UUIDv7"))
}
