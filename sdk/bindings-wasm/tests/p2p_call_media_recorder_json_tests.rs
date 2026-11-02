// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
#![cfg(not(target_arch = "wasm32"))]

use mp_sdk_wasm::record_p2p_call_media_commands_json;

#[test]
fn wasm_p2p_call_media_recorder_json_records_ordered_commands() {
    let request = serde_json::json!({
        "engine": "WebRtcRs",
        "signals": [
            {
                "call_id": "call-wasm-recorder",
                "sender_device": {"app_id": 7, "account_id": 42, "device_id": 1001},
                "target_device": {"app_id": 7, "account_id": 9, "device_id": 9001},
                "signal_type": "Offer",
                "payload": {
                    "kind": "Offer",
                    "body": "v=0\r\noffer",
                    "sdp_mid": null,
                    "sdp_m_line_index": null
                },
                "created_at": 300
            },
            {
                "call_id": "call-wasm-recorder",
                "sender_device": {"app_id": 7, "account_id": 42, "device_id": 1001},
                "target_device": {"app_id": 7, "account_id": 9, "device_id": 9001},
                "signal_type": "Ice",
                "payload": {
                    "kind": "Ice",
                    "body": "candidate:wasm",
                    "sdp_mid": "audio",
                    "sdp_m_line_index": 0
                },
                "created_at": 301
            }
        ]
    });

    let output = record_p2p_call_media_commands_json(request.to_string())
        .expect("record p2p call media commands");
    let value: serde_json::Value = serde_json::from_str(&output).expect("response json");

    assert_eq!(value["engine"], "WebRtcRs");
    assert_eq!(value["commands"][0]["type"], "set_remote_offer");
    assert_eq!(value["commands"][0]["sdp"], "v=0\r\noffer");
    assert_eq!(value["commands"][1]["type"], "add_remote_ice_candidate");
    assert_eq!(value["commands"][1]["sdp_mid"], "audio");
    assert_eq!(value["commands"][1]["candidate"], "candidate:wasm");
}
