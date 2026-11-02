#[derive(Debug, Clone, Serialize, Deserialize)]
struct E2eeOneTimePreKeyInput {
    key_id: u32,
    public_key: Vec<u8>,
}

fn parse_e2ee_one_time_prekeys_js(
    prekeys: JsValue,
) -> Result<Vec<im_protocol::protocol::E2eeOneTimePreKey>, JsValue> {
    let inputs: Vec<E2eeOneTimePreKeyInput> =
        serde_wasm_bindgen::from_value(prekeys).map_err(|error| {
            to_js_sdk_error(
                "InvalidInput",
                format!("invalid one_time_prekeys payload: {}", error),
            )
        })?;
    let mut request_prekeys = Vec::with_capacity(inputs.len());
    for (index, value) in inputs.into_iter().enumerate() {
        if value.public_key.len() != 32 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                format!("one_time_prekeys[{index}].public_key must be 32 bytes"),
            ));
        }
        request_prekeys.push(im_protocol::protocol::E2eeOneTimePreKey {
            key_id: value.key_id,
            public_key: value.public_key,
        });
    }
    Ok(request_prekeys)
}

async fn protocol_runtime_account_session() -> Result<(ProtocolClientRuntime, i64), JsValue> {
    let runtime_state = protocol_runtime_state();
    let guard = runtime_state.lock().await;
    let state = guard.as_ref().ok_or_else(|| {
        to_js_sdk_error(
            "NotReady",
            "protocol runtime not configured; call configure_protocol_runtime first",
        )
    })?;
    Ok((state.runtime.clone(), state.protocol_user_id))
}

fn decode_protobuf_request<T: ProstMessage + Default>(
    method: &str,
    request_bytes: &[u8],
) -> Result<T, JsValue> {
    T::decode(request_bytes).map_err(|error| {
        to_js_sdk_error(
            "InvalidInput",
            format!("failed to decode {} request protobuf: {}", method, error),
        )
    })
}

fn encode_protobuf_response<T: ProstMessage>(
    method: &str,
    response: &T,
) -> Result<JsValue, JsValue> {
    let bytes = response.encode_to_vec();
    let _ = method;
    Ok(Uint8Array::from(bytes.as_slice()).into())
}

fn account_set_authorization_ttl_raw_promise(request_bytes: Vec<u8>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let request = decode_protobuf_request::<
            im_protocol::protocol::AccountSetAuthorizationTtlRequest,
        >("account.setAuthorizationTTL", request_bytes.as_slice())?;
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .account_set_authorization_ttl(request)
            .await
            .map_err(map_core_error)?;
        encode_protobuf_response("account.setAuthorizationTTL", &response)
    })
}

fn init_connection_raw_promise(request_bytes: Vec<u8>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let request = decode_protobuf_request::<im_protocol::protocol::InitConnectionRequest>(
            "initConnection",
            request_bytes.as_slice(),
        )?;
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let response = AccountSession::from_runtime(protocol_user_id, &runtime)
            .init_connection(request)
            .await
            .map_err(map_core_error)?;
        encode_protobuf_response("initConnection", &response)
    })
}

fn messages_get_dh_config_raw_promise(request_bytes: Vec<u8>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let request = decode_protobuf_request::<im_protocol::protocol::MessagesGetDhConfigRequest>(
            "messages.getDhConfig",
            request_bytes.as_slice(),
        )?;
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let response = AccountSession::from_runtime(protocol_user_id, &runtime)
            .messages_get_dh_config(request)
            .await
            .map_err(map_core_error)?;
        encode_protobuf_response("messages.getDhConfig", &response)
    })
}

fn e2ee_upload_identity_key_promise(
    ed25519_public_key: Vec<u8>,
    x25519_public_key: Vec<u8>,
    registration_id: u32,
    force_replace: bool,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_upload_identity_key(im_protocol::protocol::E2eeUploadIdentityKeyRequest {
                identity_key: Some(im_protocol::protocol::E2eeIdentityKey {
                    ed25519_public_key,
                    x25519_public_key,
                    registration_id,
                }),
                force_replace,
            })
            .await
            .map_err(map_core_error)?;
        let payload = serde_json::json!({
            "success": response.success,
            "replaced_existing": response.replaced_existing,
        });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize e2ee.uploadIdentityKey response: {}",
                    error
                ),
            )
        })
    })
}

fn e2ee_check_identity_key_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_check_identity_key()
            .await
            .map_err(map_core_error)?;
        let payload = serde_json::json!({
            "exists": response.exists,
            "registration_id": response.registration_id,
        });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize e2ee.checkIdentityKey response: {}",
                    error
                ),
            )
        })
    })
}

fn e2ee_upload_signed_prekey_promise(
    device_id: String,
    key_id: u32,
    public_key: Vec<u8>,
    signature: Vec<u8>,
    timestamp: i64,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_upload_signed_prekey(im_protocol::protocol::E2eeUploadSignedPreKeyRequest {
                device_id,
                signed_prekey: Some(im_protocol::protocol::E2eeSignedPreKey {
                    key_id,
                    public_key,
                    signature,
                    timestamp,
                }),
            })
            .await
            .map_err(map_core_error)?;
        let payload = serde_json::json!({
            "success": response.success,
        });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize e2ee.uploadSignedPreKey response: {}",
                    error
                ),
            )
        })
    })
}

fn e2ee_upload_one_time_prekeys_promise(device_id: String, prekeys: JsValue) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let request_prekeys = parse_e2ee_one_time_prekeys_js(prekeys)?;

        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_upload_one_time_prekeys(im_protocol::protocol::E2eeUploadOneTimePreKeysRequest {
                device_id,
                prekeys: request_prekeys,
            })
            .await
            .map_err(map_core_error)?;
        let payload = serde_json::json!({
            "success": response.success,
            "total_remaining": response.total_remaining,
        });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize e2ee.uploadOneTimePreKeys response: {}",
                    error
                ),
            )
        })
    })
}

fn e2ee_get_key_bundle_promise(user_id: i64, device_id: Option<String>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_get_key_bundle(im_protocol::protocol::E2eeGetKeyBundleRequest {
                user_id,
                device_id: device_id.unwrap_or_default(),
            })
            .await
            .map_err(map_core_error)?;
        let bundles = response
            .bundles
            .into_iter()
            .map(|bundle| {
                serde_json::json!({
                    "user_id": bundle.user_id,
                    "device_id": bundle.device_id,
                    "identity_key": bundle.identity_key.map(|inner| serde_json::json!({
                        "ed25519_public_key": inner.ed25519_public_key,
                        "x25519_public_key": inner.x25519_public_key,
                        "registration_id": inner.registration_id,
                    })),
                    "signed_prekey": bundle.signed_prekey.map(|inner| serde_json::json!({
                        "key_id": inner.key_id,
                        "public_key": inner.public_key,
                        "signature": inner.signature,
                        "timestamp": inner.timestamp,
                    })),
                    "one_time_prekey": bundle.one_time_prekey.map(|inner| serde_json::json!({
                        "key_id": inner.key_id,
                        "public_key": inner.public_key,
                    })),
                })
            })
            .collect::<Vec<_>>();
        let payload = serde_json::json!({ "bundles": bundles });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize e2ee.getKeyBundle response: {}", error),
            )
        })
    })
}

fn e2ee_get_prekey_count_promise(device_id: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_get_prekey_count(device_id)
            .await
            .map_err(map_core_error)?;
        let payload = serde_json::json!({ "count": response.count });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize e2ee.getPreKeyCount response: {}",
                    error
                ),
            )
        })
    })
}

fn e2ee_get_devices_promise(user_id: Option<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
        let session = AccountSession::from_runtime(protocol_user_id, &runtime);
        let response = session
            .e2ee_get_devices(user_id)
            .await
            .map_err(map_core_error)?;
        let devices = response
            .devices
            .into_iter()
            .map(|device| {
                serde_json::json!({
                    "device_id": device.device_id,
                    "last_active": device.last_active,
                    "has_signed_prekey": device.has_signed_prekey,
                    "one_time_prekey_count": device.one_time_prekey_count,
                })
            })
            .collect::<Vec<_>>();
        let payload = serde_json::json!({ "devices": devices });
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize e2ee.getDevices response: {}", error),
            )
        })
    })
}

fn extract_js_error_message(error: &JsValue) -> String {
    if let Some(message) = error.as_string() {
        let trimmed = message.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let reflected = Reflect::get(error, &JsValue::from_str("message"))
        .ok()
        .and_then(|value| value.as_string())
        .unwrap_or_default();
    let trimmed = reflected.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    "unknown error".to_string()
}

fn parse_storage_key_hex(storage_key_hex: &str) -> Result<[u8; 32], JsValue> {
    let normalized = storage_key_hex.trim();
    if normalized.len() != 64 {
        return Err(to_js_sdk_error(
            "InvalidInput",
            "storage_key_hex must be 64 hex chars",
        ));
    }
    let mut output = [0u8; 32];
    for (index, chunk) in normalized.as_bytes().chunks_exact(2).enumerate() {
        let pair = std::str::from_utf8(chunk).map_err(|_| {
            to_js_sdk_error("InvalidInput", "storage_key_hex contains invalid UTF-8")
        })?;
        output[index] = u8::from_str_radix(pair, 16)
            .map_err(|_| to_js_sdk_error("InvalidInput", "storage_key_hex is not valid hex"))?;
    }
    Ok(output)
}

fn is_missing_peer_bundle_error(error: &JsValue) -> bool {
    let message = extract_js_error_message(error).to_lowercase();
    message.contains("need peerkeybundle")
        || (message.contains("first message") && message.contains("bundle"))
        || (message.contains("no session") && message.contains("bundle"))
}

async fn ensure_private_runtime_enabled(machine: &WasmCryptoMachine) -> Result<(), JsValue> {
    let status = machine.e2ee_check_status().await?;
    if !status.enabled {
        let _ = machine.e2ee_enable(false).await?;
    }
    Ok(())
}

async fn fetch_peer_bundle_json(
    peer_user_id: i64,
    peer_device_id: &str,
) -> Result<String, JsValue> {
    let (runtime, protocol_user_id) = protocol_runtime_account_session().await?;
    let session = AccountSession::from_runtime(protocol_user_id, &runtime);
    let response = session
        .e2ee_get_key_bundle(im_protocol::protocol::E2eeGetKeyBundleRequest {
            user_id: peer_user_id,
            device_id: peer_device_id.to_string(),
        })
        .await
        .map_err(map_core_error)?;

    let bundle = response
        .bundles
        .into_iter()
        .find(|value| {
            if peer_device_id.is_empty() {
                true
            } else {
                value.device_id == peer_device_id
            }
        })
        .ok_or_else(|| to_js_sdk_error("NotFound", "peer key bundle not found"))?;

    let identity_key = bundle
        .identity_key
        .ok_or_else(|| to_js_sdk_error("InvalidData", "peer bundle missing identity_key"))?;
    let signed_prekey = bundle
        .signed_prekey
        .ok_or_else(|| to_js_sdk_error("InvalidData", "peer bundle missing signed_prekey"))?;

    if identity_key.ed25519_public_key.len() != 32
        || identity_key.x25519_public_key.len() != 32
        || signed_prekey.public_key.len() != 32
        || signed_prekey.signature.len() != 64
    {
        return Err(to_js_sdk_error(
            "InvalidData",
            "peer bundle key length is invalid",
        ));
    }

    let one_time_prekey_value = bundle.one_time_prekey.map(|opk| {
        serde_json::json!({
            "key_id": opk.key_id,
            "public_key": opk.public_key,
        })
    });

    serde_json::to_string(&serde_json::json!({
        "user_id": bundle.user_id,
        "device_id": bundle.device_id,
        "identity_key": {
            "ed25519_public": identity_key.ed25519_public_key,
            "x25519_public": identity_key.x25519_public_key,
            "registration_id": identity_key.registration_id,
        },
        "signed_prekey": {
            "key_id": signed_prekey.key_id,
            "public_key": signed_prekey.public_key,
            "signature": signed_prekey.signature,
        },
        "one_time_prekey": one_time_prekey_value,
    }))
    .map_err(|error| {
        to_js_sdk_error(
            "SerializationError",
            format!("failed to serialize peer bundle json: {}", error),
        )
    })
}

fn e2ee_runtime_capabilities_value(runtime: Option<&WasmPrivateE2eeRuntimeState>) -> JsValue {
    let initialized = runtime.is_some();
    let backend = runtime
        .map(|value| value.backend.as_str())
        .unwrap_or("none");
    let probe_attempt_total = runtime.map(|value| value.probe_attempt_total).unwrap_or(0);
    let probe_success_total = runtime.map(|value| value.probe_success_total).unwrap_or(0);
    let online_probe_attempt_total = runtime
        .map(|value| value.online_probe_attempt_total)
        .unwrap_or(0);
    let online_probe_success_total = runtime
        .map(|value| value.online_probe_success_total)
        .unwrap_or(0);
    let mapping_unresolved_total = runtime
        .map(|value| value.mapping_unresolved_total)
        .unwrap_or(0);
    let mapping_unresolved_no_candidate_total = runtime
        .map(|value| value.mapping_unresolved_no_candidate_total)
        .unwrap_or(0);
    let pending_unresolved_queue_size = runtime
        .map(|value| value.pending_unresolved_messages.len())
        .unwrap_or(0);
    let explicit_chat_peer_candidates_size = runtime
        .map(|value| value.explicit_chat_peer_candidates.len())
        .unwrap_or(0);
    let indexeddb_backend_available = cfg!(target_arch = "wasm32");
    let indexeddb_backend_reason = if indexeddb_backend_available {
        ""
    } else {
        E2EE_INDEXEDDB_BACKEND_UNAVAILABLE_REASON
    };
    let payload = serde_json::json!({
        "private_e2ee": true,
        "group_megolm": false,
        "legacy_secret_chat_enabled": false,
        "redb_store_enabled": false,
        "wasm_enabled": true,
        "local_private_runtime_exported": true,
        "local_private_runtime_implemented": true,
        "local_private_runtime_initialized": initialized,
        "local_private_runtime_backend": backend,
        "indexeddb_backend_available": indexeddb_backend_available,
        "indexeddb_backend_reason": indexeddb_backend_reason,
        "sqlite_wasm_backend_available": false /* feature e2ee-runtime-sqlite-wasm removed in migration (UX-60) */,
        "peer_mapping_probe_attempt_total": probe_attempt_total,
        "peer_mapping_probe_success_total": probe_success_total,
        "peer_mapping_online_probe_attempt_total": online_probe_attempt_total,
        "peer_mapping_online_probe_success_total": online_probe_success_total,
        "peer_mapping_unresolved_total": mapping_unresolved_total,
        "peer_mapping_unresolved_no_candidate_total": mapping_unresolved_no_candidate_total,
        "peer_mapping_unresolved_pending_queue_size": pending_unresolved_queue_size,
        "peer_mapping_explicit_candidate_chat_count": explicit_chat_peer_candidates_size,
    });
    to_js_value(&payload).unwrap_or(JsValue::NULL)
}
