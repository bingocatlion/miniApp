/// Public payload shapes keep all protocol identity and time fields at their original width.
#[wasm_bindgen(typescript_custom_section)]
const WIRE2_MAILBOX_TYPES: &str = r#"
export interface Wire2P2pMailboxItem {
  itemId: string;
  appId: string;
  senderAccountId: string;
  senderDeviceId: string;
  targetAccountId: string;
  targetDeviceId: string;
  payloadType: number;
  encryptedPayload: Uint8Array;
  encryptedFileRefs: readonly string[];
  createdAt: string;
  expiresAt: string;
  traceId: string;
}

export interface Wire2P2pMailboxReceipt {
  deletedItemIds: readonly string[];
  missingItemIds: readonly string[];
}
"#;

/// A pulled batch that can be acknowledged through its original client runtime.
#[wasm_bindgen(js_name = Wire2P2pMailboxBatch)]
pub struct WasmWire2P2pMailboxBatch {
    batch: Arc<mp_sdk_core::p2p::Wire2P2pMailboxBatch>,
    client_instance: std::sync::Weak<Mutex<Option<ProtocolRuntimeState>>>,
    original: ProtocolRuntimeState,
}

#[wasm_bindgen(js_class = Wire2P2pMailboxBatch)]
impl WasmWire2P2pMailboxBatch {
    /// Decodes one pending call event by ID without acknowledging it.
    #[wasm_bindgen(js_name = readCallEvent, unchecked_return_type = "Promise<Wire2P2pCallEvent | null>")]
    pub fn read_call_event(&self, item_id: String) -> Promise {
        let batch = self.batch.clone();
        let client_instance = self.client_instance.clone();
        let original = self.original.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let instance = client_instance
                .upgrade()
                .ok_or_else(mailbox_client_changed)?;
            require_mailbox_runtime(&instance, &original).await?;
            batch
                .call_event(&item_id)
                .map_err(crate::error::sdk_error_to_js_value)?
                .map_or(Ok(JsValue::NULL), call_event_to_js)
        })
    }

    /// Returns opaque payloads without acknowledging or interpreting them as media signals.
    #[wasm_bindgen(getter, unchecked_return_type = "readonly Wire2P2pMailboxItem[]")]
    pub fn items(&self) -> Result<js_sys::Array, JsValue> {
        let result = js_sys::Array::new();
        for item in self.batch.items() {
            let value = to_js_json_value(&serde_json::json!({
                "itemId": item.item_id,
                "appId": item.app_id.to_string(),
                "senderAccountId": item.sender_account_id.to_string(),
                "senderDeviceId": item.sender_device_id.to_string(),
                "targetAccountId": item.target_account_id.to_string(),
                "targetDeviceId": item.target_device_id.to_string(),
                "payloadType": item.payload_type,
                "encryptedFileRefs": item.encrypted_file_refs,
                "createdAt": item.created_at.to_string(),
                "expiresAt": item.expires_at.to_string(),
                "traceId": item.trace_id,
            }))
            .map_err(|_| to_js_sdk_error("SerializationError", "could not encode mailbox item"))?;
            js_sys::Reflect::set(
                &value,
                &JsValue::from_str("encryptedPayload"),
                &js_sys::Uint8Array::from(item.encrypted_payload.as_slice()),
            )?;
            result.push(&value);
        }
        Ok(result)
    }

    /// Acknowledges the IDs the application has durably handled.
    #[wasm_bindgen(unchecked_return_type = "Promise<Wire2P2pMailboxReceipt>")]
    pub fn acknowledge(
        &self,
        #[wasm_bindgen(unchecked_param_type = "readonly string[]")] processed_item_ids: JsValue,
    ) -> Promise {
        let batch = self.batch.clone();
        let client_instance = self.client_instance.clone();
        let original = self.original.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let invalid = || to_js_sdk_error("InvalidInput", "invalid processed mailbox IDs");
            let Some(ids) = processed_item_ids.dyn_ref::<js_sys::Array>() else {
                return Err(invalid());
            };
            if ids.length() as usize > batch.items().len() {
                return Err(invalid());
            }
            let ids: Vec<String> =
                serde_wasm_bindgen::from_value(processed_item_ids).map_err(|_| invalid())?;
            let instance = client_instance
                .upgrade()
                .ok_or_else(mailbox_client_changed)?;
            require_mailbox_runtime(&instance, &original).await?;
            let receipt = batch.acknowledge(&ids).await;
            require_mailbox_runtime(&instance, &original).await?;
            let receipt = receipt.map_err(map_core_error)?;
            to_js_json_value(&serde_json::json!({
                "deletedItemIds": receipt.deleted_item_ids,
                "missingItemIds": receipt.missing_item_ids,
            }))
            .map_err(|_| to_js_sdk_error("SerializationError", "could not encode mailbox receipt"))
        })
    }
}

#[wasm_bindgen]
impl MessagingClient {
    /// Reads the instance's confirmed device mailbox, leaving every item pending.
    #[wasm_bindgen(js_name = pullWire2P2pMailbox, unchecked_return_type = "Promise<Wire2P2pMailboxBatch>")]
    pub fn pull_wire2_p2p_mailbox(&self, limit: u32) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let limit = u16::try_from(limit)
                .map_err(|_| to_js_sdk_error("InvalidInput", "invalid mailbox batch limit"))?;
            let original = confirmed_user_runtime(&instance).await?;
            let batch = AccountSession::from_runtime(original.protocol_user_id, &original.runtime)
                .pull_wire2_p2p_mailbox(limit)
                .await;
            require_mailbox_runtime(&instance, &original).await?;
            Ok(WasmWire2P2pMailboxBatch {
                batch: Arc::new(batch.map_err(map_core_error)?),
                client_instance: Arc::downgrade(&instance),
                original,
            }
            .into())
        })
    }
}

/// Prevents an old batch handle from acknowledging data after the client runtime is replaced.
async fn require_mailbox_runtime(
    instance: &Mutex<Option<ProtocolRuntimeState>>,
    original: &ProtocolRuntimeState,
) -> Result<(), JsValue> {
    let current = confirmed_user_runtime(instance).await?;
    if Arc::ptr_eq(&current.runtime.client(), &original.runtime.client()) {
        Ok(())
    } else {
        Err(mailbox_client_changed())
    }
}

/// Returns a stable error when its original MessagingClient no longer owns the mailbox.
fn mailbox_client_changed() -> JsValue {
    to_js_sdk_error(
        "InvalidIdentity",
        "IM connection changed during mailbox access",
    )
}
