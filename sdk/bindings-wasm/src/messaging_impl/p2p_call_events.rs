/// Keeps generated browser declarations aligned with the handwritten declarations.
#[wasm_bindgen(typescript_custom_section)]
const WIRE2_CALL_EVENT_TYPES: &str = include_str!("../../types/wire2-p2p-call-events.d.ts");

/// One online call event stream scoped to an authenticated MessagingClient.
#[wasm_bindgen(js_name = Wire2P2pCallEvents)]
pub struct WasmWire2P2pCallEvents {
    stream: Arc<Mutex<Option<mp_sdk_core::p2p::Wire2P2pCallEvents>>>,
    client_instance: std::sync::Weak<Mutex<Option<ProtocolRuntimeState>>>,
    original: ProtocolRuntimeState,
    closed: tokio::sync::watch::Sender<bool>,
}

#[wasm_bindgen(js_class = Wire2P2pCallEvents)]
impl WasmWire2P2pCallEvents {
    /// Waits for the next event and releases the wait when the subscription closes.
    #[wasm_bindgen(unchecked_return_type = "Promise<Wire2P2pCallEvent>")]
    pub fn recv(&self) -> Promise {
        let stream = self.stream.clone();
        let client_instance = self.client_instance.clone();
        let original = self.original.clone();
        let mut closed = self.closed.subscribe();
        wasm_bindgen_futures::future_to_promise(async move {
            let instance = client_instance.upgrade().ok_or_else(call_stream_closed)?;
            require_call_runtime(&instance, &original).await?;
            let mut stream = stream.lock().await;
            let next = {
                let active = stream.as_mut().ok_or_else(call_stream_closed)?;
                tokio::select! {
                    biased;
                    _ = closed.wait_for(|closed| *closed) => None,
                    result = active.recv() => Some(result),
                }
            };
            let Some(event) = next else {
                stream.take();
                return Err(call_stream_closed());
            };
            if *closed.borrow() {
                stream.take();
                return Err(call_stream_closed());
            }
            drop(stream);
            require_call_runtime(&instance, &original).await?;
            if *closed.borrow() {
                return Err(call_stream_closed());
            }
            call_event_to_js(event.map_err(map_core_error)?)
        })
    }

    /// Ends the subscription without disconnecting the chat workspace.
    #[wasm_bindgen]
    pub fn close(&self) {
        self.closed.send_replace(true);
        if let Ok(mut stream) = self.stream.try_lock() {
            stream.take();
        }
    }
}

impl Drop for WasmWire2P2pCallEvents {
    /// Releases a pending read when JavaScript frees the subscription.
    fn drop(&mut self) {
        self.close();
    }
}

#[wasm_bindgen]
impl MessagingClient {
    /// Subscribes to future call notifications on the instance's confirmed device link.
    #[wasm_bindgen(js_name = subscribeWire2P2pCalls, unchecked_return_type = "Promise<Wire2P2pCallEvents>")]
    pub fn subscribe_wire2_p2p_calls(&self) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let original = confirmed_user_runtime(&instance).await?;
            let stream = original
                .runtime
                .subscribe_wire2_p2p_calls()
                .map_err(map_core_error)?;
            require_call_runtime(&instance, &original).await?;
            Ok(WasmWire2P2pCallEvents {
                stream: Arc::new(Mutex::new(Some(stream))),
                client_instance: Arc::downgrade(&instance),
                original,
                closed: tokio::sync::watch::channel(false).0,
            }
            .into())
        })
    }
}

/// Keeps signals from retired MessagingClient instances out of the active workspace.
async fn require_call_runtime(
    instance: &Mutex<Option<ProtocolRuntimeState>>,
    original: &ProtocolRuntimeState,
) -> Result<(), JsValue> {
    let current = confirmed_user_runtime(instance).await?;
    if Arc::ptr_eq(&current.runtime.client(), &original.runtime.client()) {
        Ok(())
    } else {
        Err(to_js_sdk_error(
            "InvalidIdentity",
            "the authenticated Wire2 call link changed",
        ))
    }
}

/// Provides a stable error for an explicitly closed or retired stream.
fn call_stream_closed() -> JsValue {
    to_js_sdk_error("InvalidIdentity", "the Wire2 call event stream is closed")
}

/// Projects lossless device identifiers and opaque ciphertext for the Web application.
fn call_event_to_js(event: mp_sdk_core::p2p::Wire2P2pCallEvent) -> Result<JsValue, JsValue> {
    use mp_sdk_core::p2p::{P2pCallSignalType, P2pCallState, Wire2P2pCallEvent};
    let invalid = || to_js_sdk_error("SerializationError", "invalid Wire2 call event");
    match event {
        Wire2P2pCallEvent::Signal(signal) => {
            let kind = match signal.signal_type {
                P2pCallSignalType::Offer => "offer",
                P2pCallSignalType::Answer => "answer",
                P2pCallSignalType::Ice => "ice",
                P2pCallSignalType::Renegotiate => "renegotiate",
                P2pCallSignalType::Control => "control",
                P2pCallSignalType::Hangup => "hangup",
                P2pCallSignalType::Unknown => return Err(invalid()),
            };
            let value = to_js_json_value(&serde_json::json!({
                "kind": "signal", "callId": signal.call_id, "appId": signal.app_id.to_string(),
                "senderAccountId": signal.sender_account_id.to_string(),
                "senderDeviceId": signal.sender_device_id.to_string(),
                "targetAccountId": signal.target_account_id.to_string(),
                "targetDeviceId": signal.target_device_id.to_string(),
                "signalType": kind, "createdAt": signal.created_at.to_string(),
            }))
            .map_err(|_| invalid())?;
            js_sys::Reflect::set(
                &value,
                &JsValue::from_str("encryptedSignal"),
                &js_sys::Uint8Array::from(signal.encrypted_signal.as_slice()),
            )?;
            Ok(value)
        }
        Wire2P2pCallEvent::Terminal { call_id, state } => {
            let state = match state {
                P2pCallState::Ended => "ended",
                P2pCallState::Rejected => "rejected",
                _ => return Err(invalid()),
            };
            to_js_json_value(
                &serde_json::json!({ "kind": "terminal", "callId": call_id, "state": state }),
            )
            .map_err(|_| invalid())
        }
    }
}
