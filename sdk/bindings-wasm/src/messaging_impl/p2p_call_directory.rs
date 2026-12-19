/// Declares the lossless device and registration shapes in generated bindings.
#[wasm_bindgen(typescript_custom_section)]
const WIRE2_CALL_DIRECTORY_TYPES: &str = include_str!("../../types/wire2-p2p-call-directory.d.ts");

/// A relay-only endpoint owned by one authenticated MessagingClient.
#[wasm_bindgen(js_name = Wire2RelayCallEndpoint)]
pub struct WasmWire2RelayCallEndpoint {
    endpoint: Arc<mp_sdk_core::p2p::Wire2RelayCallEndpoint>,
    client_instance: std::sync::Weak<Mutex<Option<ProtocolRuntimeState>>>,
    original: ProtocolRuntimeState,
}

#[wasm_bindgen(js_class = Wire2RelayCallEndpoint)]
impl WasmWire2RelayCallEndpoint {
    /// Gets the original endpoint ID.
    #[wasm_bindgen(getter, js_name = endpointId)]
    pub fn endpoint_id(&self) -> String {
        self.endpoint.endpoint_id().to_owned()
    }

    /// Gets the original registration expiration as decimal Unix milliseconds.
    #[wasm_bindgen(getter, js_name = expiresAt)]
    pub fn expires_at(&self) -> String {
        self.endpoint.expires_at().to_string()
    }

    /// Withdraws this exact endpoint on the original device connection.
    #[wasm_bindgen(unchecked_return_type = "Promise<boolean>")]
    pub fn unregister(&self) -> Promise {
        let endpoint = self.endpoint.clone();
        let client_instance = self.client_instance.clone();
        let original = self.original.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let instance = client_instance.upgrade().ok_or_else(|| {
                to_js_sdk_error(
                    "InvalidIdentity",
                    "the authenticated Wire2 call link changed",
                )
            })?;
            require_call_runtime(&instance, &original).await?;
            let result = endpoint.unregister().await;
            require_call_runtime(&instance, &original).await?;
            Ok(JsValue::from_bool(result.map_err(map_core_error)?))
        })
    }
}

#[wasm_bindgen]
impl MessagingClient {
    /// Publishes this device's signed call key on its current authenticated Wire2 link.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = publishWire2CallDeviceKey, unchecked_return_type = "Promise<Wire2CallKeyReceipt>")]
    pub fn publish_wire2_call_device_key(
        &self,
        auth_origin: String,
        device_session: String,
        app_access_token: Option<String>,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(unchecked_param_type = "Wire2CallKeyPublication")] publication: JsValue,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
    ) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            use mp_sdk_core::{
                im::credentials::ImCredentialProvider, p2p::Wire2CallKeyPublication,
            };

            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Metadata {
                device_key_ref: String,
                revision: String,
                expires_at: String,
            }

            let invalid = || to_js_sdk_error("InvalidInput", "invalid call device key publication");
            let meta: Metadata =
                serde_wasm_bindgen::from_value(publication.clone()).map_err(|_| invalid())?;
            let bytes = |name: &str| {
                let value = js_sys::Reflect::get(&publication, &JsValue::from_str(name))?;
                if !value.is_instance_of::<js_sys::Uint8Array>() {
                    return Err(invalid());
                }
                Ok(js_sys::Uint8Array::new(&value).to_vec())
            };
            let publication = Wire2CallKeyPublication {
                device_key_ref: meta.device_key_ref,
                revision: envelope_history::position(&meta.revision)?,
                expires_at: envelope_history::position(&meta.expires_at)?,
                public_key: bytes("publicKey")?.try_into().map_err(|_| invalid())?,
                signature: bytes("signature")?.try_into().map_err(|_| invalid())?,
            };
            let noise = noise_private_key.try_into().map_err(|_| invalid())?;
            let revision = publication.revision;
            let original = confirmed_user_runtime(&instance).await?;
            let provider = ImCredentialProvider::new(&auth_origin).map_err(map_core_error)?;
            let signer = BrowserImDeviceSigner(send_wrapper::SendWrapper::new(sign_device_proof));
            let replayed = provider
                .publish_wire2_call_device_key(
                    &device_session,
                    app_access_token.as_deref(),
                    &noise,
                    &signer,
                    &original.runtime,
                    publication,
                )
                .await;
            require_call_runtime(&instance, &original).await?;
            to_js_json_value(&serde_json::json!({
                "revision": revision.to_string(), "replayed": replayed.map_err(map_core_error)?,
            }))
            .map_err(map_core_error)
        })
    }

    /// Reads the current device's last signed revision, including expired public keys.
    #[wasm_bindgen(js_name = getWire2OwnCallKeyRevision, unchecked_return_type = "Promise<string>")]
    pub fn get_wire2_own_call_key_revision(&self) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let original = confirmed_user_runtime(&instance).await?;
            let directory =
                AccountSession::from_runtime(original.protocol_user_id, &original.runtime)
                    .wire2_call_directory()
                    .map_err(map_core_error)?;
            let revision = directory.own_key_revision().await;
            require_call_runtime(&instance, &original).await?;
            Ok(JsValue::from_str(
                &revision.map_err(map_core_error)?.to_string(),
            ))
        })
    }

    /// Verifies the current or requested revision for one exact call device.
    #[wasm_bindgen(js_name = getWire2CallDeviceKey, unchecked_return_type = "Promise<Wire2CallDeviceKey | null>")]
    pub fn get_wire2_call_device_key(
        &self,
        account_id: String,
        device_id: String,
        revision: Option<String>,
    ) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let original = confirmed_user_runtime(&instance).await?;
            let account_id = envelope_history::position(&account_id)?;
            let device_id = envelope_history::position(&device_id)?;
            let revision = revision
                .as_deref()
                .map(envelope_history::position)
                .transpose()?;
            let directory =
                AccountSession::from_runtime(original.protocol_user_id, &original.runtime)
                    .wire2_call_directory()
                    .map_err(map_core_error)?;
            let key = directory.device_key(account_id, device_id, revision).await;
            require_call_runtime(&instance, &original).await?;
            let Some(key) = key.map_err(map_core_error)? else {
                return Ok(JsValue::NULL);
            };
            let value = to_js_json_value(&serde_json::json!({
                "appId": key.target.app_id.to_string(),
                "accountId": key.target.account_id.to_string(),
                "deviceId": key.target.device_id.to_string(),
                "deviceKeyRef": key.publication.device_key_ref,
                "revision": key.publication.revision.to_string(),
                "expiresAt": key.publication.expires_at.to_string(),
            }))
            .map_err(map_core_error)?;
            for (field, bytes) in [
                ("publicKey", key.publication.public_key.as_slice()),
                ("signature", key.publication.signature.as_slice()),
                ("signingPublicKey", key.signing_public_key.as_slice()),
            ] {
                js_sys::Reflect::set(
                    &value,
                    &JsValue::from_str(field),
                    &js_sys::Uint8Array::from(bytes),
                )?;
            }
            Ok(value)
        })
    }

    /// Advertises the current authenticated browser using its Auth-enrolled signer.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = registerWire2RelayCallEndpoint, unchecked_return_type = "Promise<Wire2RelayCallEndpoint>")]
    pub fn register_wire2_relay_call_endpoint(
        &self,
        auth_origin: String,
        device_session: String,
        app_access_token: Option<String>,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
    ) -> Promise {
        use crate::error::sdk_error_to_js_value;
        use mp_sdk_core::im::credentials::ImCredentialProvider;

        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let noise = <[u8; 32]>::try_from(noise_private_key.as_slice()).map_err(|_| {
                to_js_sdk_error("InvalidInput", "Noise private key must be 32 bytes")
            })?;
            let original = confirmed_user_runtime(&instance).await?;
            let provider =
                ImCredentialProvider::new(&auth_origin).map_err(sdk_error_to_js_value)?;
            let signer = BrowserImDeviceSigner(send_wrapper::SendWrapper::new(sign_device_proof));
            let registration = provider
                .register_wire2_relay_call_endpoint(
                    &device_session,
                    app_access_token.as_deref(),
                    &noise,
                    &signer,
                    &original.runtime,
                )
                .await;
            require_call_runtime(&instance, &original).await?;
            Ok(WasmWire2RelayCallEndpoint {
                endpoint: Arc::new(registration.map_err(sdk_error_to_js_value)?),
                client_instance: Arc::downgrade(&instance),
                original,
            }
            .into())
        })
    }

    /// Reads registered call devices of one account without exposing peer tickets or routing keys.
    #[wasm_bindgen(js_name = listWire2CallDevices, unchecked_return_type = "Promise<Wire2RegisteredCallDevice[]>")]
    pub fn list_wire2_call_devices(&self, account_id: String) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let account = envelope_history::position(&account_id)?;
            let original = confirmed_user_runtime(&instance).await?;
            let directory =
                AccountSession::from_runtime(original.protocol_user_id, &original.runtime)
                    .wire2_call_directory()
                    .map_err(map_core_error)?;
            let devices = directory.devices_for_account(account).await;
            require_call_runtime(&instance, &original).await?;
            let devices = devices
                .map_err(map_core_error)?
                .into_iter()
                .map(|device| {
                    serde_json::json!({
                        "appId": device.target.app_id.to_string(),
                        "accountId": device.target.account_id.to_string(),
                        "deviceId": device.target.device_id.to_string(),
                        "deviceName": device.device_name,
                        "relayOnly": device.relay_only,
                    })
                })
                .collect::<Vec<_>>();
            to_js_json_value(&serde_json::Value::Array(devices)).map_err(map_core_error)
        })
    }
}
