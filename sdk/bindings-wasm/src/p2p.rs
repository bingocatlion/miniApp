//! P2P WASM bindings.
//!
//! Browser targets support relay transport. Call media uses a TURN grant
//! from the authenticated MessagingClient instance.

use mp_sdk_core::p2p::{
    record_p2p_call_media_commands_json as record_core_p2p_call_media_commands_json,
    P2pTransportCapability, P2pTransportEnvelope,
};
use wasm_bindgen::prelude::*;

/// Declares the scoped TURN grant returned by the instance API in P2P builds.
#[wasm_bindgen(typescript_custom_section)]
const IM_TURN_GRANT_TYPE: &str = r#"
export interface ImTurnGrant {
  turnUrls: readonly string[];
  turnUsername: string;
  turnCredential: string;
  expiresAt: number;
}
"#;

/// JavaScript-visible P2P transport capability snapshot.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy)]
pub struct WasmP2pTransportCapability {
    direct_p2p_supported: bool,
    relay_supported: bool,
    lan_discovery_supported: bool,
    background_listen_supported: bool,
    web_relay_only: bool,
}

impl From<P2pTransportCapability> for WasmP2pTransportCapability {
    fn from(capability: P2pTransportCapability) -> Self {
        Self {
            direct_p2p_supported: capability.direct_p2p_supported,
            relay_supported: capability.relay_supported,
            lan_discovery_supported: capability.lan_discovery_supported,
            background_listen_supported: capability.background_listen_supported,
            web_relay_only: capability.web_relay_only,
        }
    }
}

#[wasm_bindgen]
impl WasmP2pTransportCapability {
    /// Whether browser/WASM can establish direct P2P connectivity.
    #[wasm_bindgen(getter, js_name = directP2pSupported)]
    pub fn direct_p2p_supported(&self) -> bool {
        self.direct_p2p_supported
    }

    /// Whether relay transport is available.
    #[wasm_bindgen(getter, js_name = relaySupported)]
    pub fn relay_supported(&self) -> bool {
        self.relay_supported
    }

    /// Whether LAN discovery is available.
    #[wasm_bindgen(getter, js_name = lanDiscoverySupported)]
    pub fn lan_discovery_supported(&self) -> bool {
        self.lan_discovery_supported
    }

    /// Whether background listening is available.
    #[wasm_bindgen(getter, js_name = backgroundListenSupported)]
    pub fn background_listen_supported(&self) -> bool {
        self.background_listen_supported
    }

    /// Whether the current Web/WASM transport is relay-only.
    #[wasm_bindgen(getter, js_name = webRelayOnly)]
    pub fn web_relay_only(&self) -> bool {
        self.web_relay_only
    }
}

/// Return the P2P transport capability available to Web/WASM callers.
#[wasm_bindgen(js_name = getP2pTransportCapability)]
pub fn get_p2p_transport_capability() -> WasmP2pTransportCapability {
    WasmP2pTransportCapability::from(P2pTransportCapability::wasm_relay_only())
}

/// Record SDK P2P call signals as normalized media-engine commands for smoke tests.
#[wasm_bindgen(js_name = recordP2pCallMediaCommandsJson)]
pub fn record_p2p_call_media_commands_json(input_json: String) -> Result<String, JsValue> {
    record_core_p2p_call_media_commands_json(&input_json)
        .map_err(|err| JsValue::from_str(&err.to_string()))
}

/// JavaScript-visible encrypted P2P transport envelope.
#[wasm_bindgen]
#[derive(Debug, Clone)]
pub struct WasmP2pTransportEnvelope {
    inner: P2pTransportEnvelope,
}

#[wasm_bindgen]
impl WasmP2pTransportEnvelope {
    /// Create an encrypted P2P transport envelope.
    #[allow(clippy::too_many_arguments)]
    #[wasm_bindgen(constructor)]
    pub fn new(
        version: i32,
        app_id: i64,
        trace_id: String,
        sender_account_id: i64,
        sender_device_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        payload_type: i32,
        route: i32,
        encrypted_payload: Vec<u8>,
        encrypted_file_refs: Vec<String>,
        created_at: i64,
        ttl_seconds: i64,
    ) -> Self {
        Self {
            inner: P2pTransportEnvelope {
                version,
                app_id,
                trace_id,
                sender_account_id,
                sender_device_id,
                target_account_id,
                target_device_id,
                payload_type,
                route,
                encrypted_payload,
                encrypted_file_refs,
                created_at,
                ttl_seconds,
            },
        }
    }

    /// Return the envelope trace id.
    #[wasm_bindgen(getter, js_name = traceId)]
    pub fn trace_id(&self) -> String {
        self.inner.trace_id.clone()
    }
}
