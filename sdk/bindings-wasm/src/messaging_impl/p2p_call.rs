/// Declares the browser call operations in the generated SDK.
#[wasm_bindgen(typescript_custom_section)]
const WIRE2_P2P_CALL_TYPES: &str = include_str!("../../types/wire2-p2p-call.d.ts");

/// A signaling handle owned by the original authenticated browser instance.
#[wasm_bindgen(js_name = Wire2P2pCall)]
pub struct WasmWire2P2pCall {
    call: Arc<mp_sdk_core::p2p::Wire2P2pCall>,
    owner: std::sync::Weak<Mutex<Option<ProtocolRuntimeState>>>,
    original: ProtocolRuntimeState,
}

#[wasm_bindgen(js_class = Wire2P2pCall)]
impl WasmWire2P2pCall {
    /// Sends a device-encrypted offer to the selected peer.
    #[wasm_bindgen(unchecked_return_type = "Promise<Wire2P2pCallDelivery>")]
    pub fn invite(&self, encrypted_offer: Vec<u8>) -> Promise {
        self.submit(Wire2CallOperation::Invite(encrypted_offer))
    }

    /// Sends a device-encrypted answer to the caller.
    #[wasm_bindgen(unchecked_return_type = "Promise<void>")]
    pub fn answer(&self, encrypted_answer: Vec<u8>) -> Promise {
        self.submit(Wire2CallOperation::Answer(encrypted_answer))
    }

    /// Sends a device-encrypted ICE candidate to the selected peer.
    #[wasm_bindgen(js_name = sendIce, unchecked_return_type = "Promise<Wire2P2pCallDelivery>")]
    pub fn send_ice(&self, encrypted_candidate: Vec<u8>) -> Promise {
        self.submit(Wire2CallOperation::Ice(encrypted_candidate))
    }

    /// Declines an incoming invitation.
    #[wasm_bindgen(unchecked_return_type = "Promise<void>")]
    pub fn reject(&self) -> Promise {
        self.submit(Wire2CallOperation::Reject)
    }

    /// Ends the call on the original authenticated device.
    #[wasm_bindgen(unchecked_return_type = "Promise<void>")]
    pub fn hangup(&self) -> Promise {
        self.submit(Wire2CallOperation::Hangup)
    }
}

enum Wire2CallOperation {
    Invite(Vec<u8>),
    Answer(Vec<u8>),
    Ice(Vec<u8>),
    Reject,
    Hangup,
}

impl WasmWire2P2pCall {
    /// Runs the operation only for the original host runtime and authenticated Wire2 session.
    fn submit(&self, action: Wire2CallOperation) -> Promise {
        use crate::error::sdk_error_to_js_value;
        use im_protocol::protocol::P2pRouteValue;
        let call = self.call.clone();
        let owner = self.owner.clone();
        let original = self.original.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let owner = owner.upgrade().ok_or_else(wire2_call_owner_changed)?;
            require_call_runtime(&owner, &original).await?;
            let delivery = match action {
                Wire2CallOperation::Invite(bytes) => call.invite(&bytes).await.map(Some),
                Wire2CallOperation::Answer(bytes) => call.answer(&bytes).await.map(|()| None),
                Wire2CallOperation::Ice(bytes) => call.send_ice(&bytes).await.map(Some),
                Wire2CallOperation::Reject => call.reject().await.map(|()| None),
                Wire2CallOperation::Hangup => call.hangup().await.map(|()| None),
            };
            require_call_runtime(&owner, &original).await?;
            let Some(delivery) = delivery.map_err(sdk_error_to_js_value)? else {
                return Ok(JsValue::UNDEFINED);
            };
            match P2pRouteValue::try_from(delivery.route) {
                Ok(P2pRouteValue::P2pRouteRelay) => Ok(JsValue::from_str("relay")),
                Ok(P2pRouteValue::P2pRouteMailbox) => Ok(JsValue::from_str("mailbox")),
                _ => Err(to_js_sdk_error(
                    "SerializationError",
                    "invalid Wire2 call delivery route",
                )),
            }
        })
    }
}

#[wasm_bindgen]
impl MessagingClient {
    /// Binds outbound call signaling to this instance and one same-app peer device.
    #[wasm_bindgen(js_name = openWire2P2pCall, unchecked_return_type = "Promise<Wire2P2pCall>")]
    pub fn open_wire2_p2p_call(
        &self,
        call_id: String,
        peer_account_id: String,
        peer_device_id: String,
    ) -> Promise {
        use crate::error::sdk_error_to_js_value;
        use mp_sdk_core::p2p::P2pDeviceTarget;

        let owner = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let account_id = envelope_history::position(&peer_account_id)?;
            let device_id = envelope_history::position(&peer_device_id)?;
            let original = confirmed_user_runtime(&owner).await?;
            let session =
                AccountSession::from_runtime(original.protocol_user_id, &original.runtime);
            let peer = P2pDeviceTarget::new(original.app_id, account_id, device_id);
            let call = session
                .wire2_p2p_call(&call_id, peer)
                .map_err(sdk_error_to_js_value)?;
            require_call_runtime(&owner, &original).await?;
            Ok(WasmWire2P2pCall {
                call: Arc::new(call),
                owner: Arc::downgrade(&owner),
                original,
            }
            .into())
        })
    }
}

/// Reports that the original JavaScript owner no longer exists.
fn wire2_call_owner_changed() -> JsValue {
    to_js_sdk_error(
        "InvalidIdentity",
        "the authenticated Wire2 call link changed",
    )
}
