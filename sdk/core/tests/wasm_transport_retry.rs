#![cfg(all(target_arch = "wasm32", feature = "im"))]

use std::time::Duration;

use js_sys::{Array, Function};
use mp_sdk_core::errors::SdkError;
use mp_sdk_core::im::transport::manager::{TransportConfig, TransportManager, TransportState};
use mp_sdk_core::platform_adapter::{
    create_platform_adapter, get_current_platform, is_transport_supported, PlatformConfig,
    PlatformType, TransportType,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Confirms the browser adapter exposes and creates its WebSocket transport.
#[wasm_bindgen_test]
async fn should_select_websocket_for_browser_platform_transport() {
    let mut adapter = create_platform_adapter();
    let capabilities = adapter.get_capabilities();
    assert_eq!(get_current_platform(), PlatformType::Wasm);
    assert_eq!(capabilities.platform_type, PlatformType::Wasm);
    assert!(!capabilities.supports_tcp);
    assert!(capabilities.supports_websocket);
    assert!(!capabilities.supports_server && !capabilities.supports_filesystem);
    assert_eq!(capabilities.supported_transports, ["WebSocket"]);
    assert_eq!(
        adapter.get_recommended_transport(),
        TransportType::WebSocket
    );
    assert!(is_transport_supported(TransportType::WebSocket));
    assert!(!is_transport_supported(TransportType::Tcp));

    let server_url = "ws://127.0.0.1:1";
    adapter
        .initialize(PlatformConfig {
            server_url: server_url.to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(adapter
        .create_transport(TransportType::WebSocket, server_url)
        .await
        .is_ok());
    assert!(adapter
        .create_transport(TransportType::Tcp, server_url)
        .await
        .is_err());
    adapter.cleanup().await.unwrap();
}

// Stand in for a browser socket whose server never completes the HTTP upgrade.
#[wasm_bindgen(inline_js = r#"
export function installStalledSockets() {
    const original = globalThis.WebSocket;
    let attempts = 0;
    let closed = 0;
    let maxActive = 0;
    globalThis.WebSocket = class extends EventTarget {
        constructor(url) {
            super();
            this.url = url;
            this.readyState = 0;
            attempts++;
            maxActive = Math.max(maxActive, attempts - closed);
        }
        close() {
            if (this.readyState === 0) {
                this.readyState = 3;
                closed++;
            }
        }
    };
    return () => {
        globalThis.WebSocket = original;
        return [attempts, closed, maxActive];
    };
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = installStalledSockets)]
    fn install_stalled_sockets() -> Function;
}

/// Enforces the attempt deadline and closes every stalled browser WebSocket.
#[wasm_bindgen_test]
async fn should_cancel_stalled_browser_handshakes_before_retrying() {
    let mut manager = TransportManager::new(TransportConfig {
        server_url: "ws://127.0.0.1:1".to_owned(),
        connection_timeout_ms: 15,
        max_retry_attempts: 2,
        initial_retry_delay_ms: 1,
        max_retry_delay_ms: 1,
        enable_fallback: false,
        preferred_transport: Some(TransportType::WebSocket),
        ..TransportConfig::default()
    })
    .await
    .unwrap();
    let restore = install_stalled_sockets();
    let result = mp_sdk_core::time::timeout(Duration::from_secs(1), manager.connect()).await;
    // Let the final cancelled handshake observe the dropped receiver.
    mp_sdk_core::time::sleep(Duration::ZERO).await;
    let counts = Array::from(&restore.call0(&JsValue::UNDEFINED).unwrap());

    assert!(
        matches!(result, Ok(Err(mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::ConnectionError(reason), .. })) if reason == "Connection timeout")
    );
    assert_eq!(counts.get(0).as_f64(), Some(2.0));
    assert_eq!(counts.get(1).as_f64(), Some(2.0));
    assert_eq!(counts.get(2).as_f64(), Some(1.0));
    let stats = manager.get_stats().await;
    assert!(matches!(stats.state, TransportState::Failed { .. }));
    assert_eq!(stats.reconnect_attempts, 1);
    assert!(!manager.is_connected().await);
    manager.disconnect().await.unwrap();
    assert_eq!(manager.get_state().await, TransportState::Disconnected);
    assert_eq!(manager.get_current_transport().await, None);
}
