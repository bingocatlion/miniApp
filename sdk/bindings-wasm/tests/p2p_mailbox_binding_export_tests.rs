// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
#![cfg(not(target_arch = "wasm32"))]

#[test]
fn wasm_sdk_client_exposes_p2p_mailbox_sync_entrypoint() {
    let source = include_str!("../src/lib.rs");

    assert!(source.contains("js_name = syncP2pMailboxOnce"));
    assert!(source.contains("pub fn sync_p2p_mailbox_once"));
    assert!(source.contains(".sdk_api()"));
    assert!(source.contains(".sync_p2p_mailbox_once(account_id, device_id, limit, now_ms)"));
}

#[test]
fn wasm_p2p_module_exposes_call_media_recorder_smoke_entrypoint() {
    let source = include_str!("../src/p2p.rs");

    assert!(source.contains("js_name = recordP2pCallMediaCommandsJson"));
    assert!(source.contains("pub fn record_p2p_call_media_commands_json"));
    assert!(source.contains("record_core_p2p_call_media_commands_json"));
}
