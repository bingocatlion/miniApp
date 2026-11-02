// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use mp_sdk_core::errors::Result;
use mp_sdk_core::p2p::{
    clipboard_payload_to_sync_item, fingerprint_clipboard_payload, is_duplicate_clipboard_payload,
    P2pClipboardPayload, P2pClipboardPayloadKind, P2pClipboardProvider, P2pClipboardSyncPolicy,
    P2pSyncItemKind,
};

#[test]
fn clipboard_policy_validates_allowed_kind_and_size() {
    let policy = P2pClipboardSyncPolicy {
        max_payload_bytes: 4,
        allowed_kinds: vec![P2pClipboardPayloadKind::Text],
        dedupe_window_seconds: 3,
    };

    assert!(policy
        .validate(&payload(P2pClipboardPayloadKind::Text, b"ok", 10))
        .is_ok());
    assert!(policy
        .validate(&payload(P2pClipboardPayloadKind::Html, b"ok", 10))
        .is_err());
    assert!(policy
        .validate(&payload(P2pClipboardPayloadKind::Text, b"too-large", 10))
        .is_err());
}

#[test]
fn clipboard_dedupe_uses_fingerprint_and_window() {
    let policy = P2pClipboardSyncPolicy::manual_default();
    let first = fingerprint_clipboard_payload(&payload(P2pClipboardPayloadKind::Text, b"copy", 10));
    let duplicate =
        fingerprint_clipboard_payload(&payload(P2pClipboardPayloadKind::Text, b"copy", 12));
    let outside_window =
        fingerprint_clipboard_payload(&payload(P2pClipboardPayloadKind::Text, b"copy", 20));
    let changed =
        fingerprint_clipboard_payload(&payload(P2pClipboardPayloadKind::Text, b"other", 12));

    assert!(is_duplicate_clipboard_payload(
        Some(&first),
        &duplicate,
        &policy
    ));
    assert!(!is_duplicate_clipboard_payload(
        Some(&first),
        &outside_window,
        &policy
    ));
    assert!(!is_duplicate_clipboard_payload(
        Some(&first),
        &changed,
        &policy
    ));
}

#[test]
fn clipboard_payload_converts_to_sync_space_item() {
    let item = clipboard_payload_to_sync_item(
        7,
        42,
        "space-a",
        "item-a",
        1001,
        vec![1002],
        1,
        payload(P2pClipboardPayloadKind::Html, b"<b>hello</b>", 10),
    )
    .expect("clipboard payload converts");

    assert_eq!(item.kind, P2pSyncItemKind::Html);
    assert_eq!(item.content_type, "text/html");
    assert_eq!(item.encrypted_payload, b"<b>hello</b>");
    assert_eq!(item.target_device_ids, vec![1002]);
}

#[tokio::test]
async fn clipboard_provider_trait_supports_platform_mock() {
    let provider = MemoryClipboardProvider::default();
    assert!(provider
        .read_clipboard()
        .await
        .expect("initial read")
        .is_none());

    let copied = payload(P2pClipboardPayloadKind::Text, b"hello", 10);
    provider
        .write_clipboard(copied.clone())
        .await
        .expect("write clipboard");
    assert_eq!(
        provider.read_clipboard().await.expect("read clipboard"),
        Some(copied)
    );
}

fn payload(kind: P2pClipboardPayloadKind, bytes: &[u8], captured_at: u64) -> P2pClipboardPayload {
    P2pClipboardPayload {
        kind,
        content_type: match kind {
            P2pClipboardPayloadKind::Text => "text/plain",
            P2pClipboardPayloadKind::Html => "text/html",
            P2pClipboardPayloadKind::Rtf => "application/rtf",
            P2pClipboardPayloadKind::Image => "image/png",
            P2pClipboardPayloadKind::File => "application/octet-stream",
            P2pClipboardPayloadKind::FileList => "application/vnd.mp.file-list+json",
            P2pClipboardPayloadKind::CustomBytes => "application/octet-stream",
        }
        .to_string(),
        bytes: bytes.to_vec(),
        file_refs: Vec::new(),
        captured_at,
    }
}

#[derive(Default)]
struct MemoryClipboardProvider {
    value: Arc<Mutex<Option<P2pClipboardPayload>>>,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pClipboardProvider for MemoryClipboardProvider {
    async fn read_clipboard(&self) -> Result<Option<P2pClipboardPayload>> {
        Ok(self.value.lock().expect("clipboard lock").clone())
    }

    async fn write_clipboard(&self, payload: P2pClipboardPayload) -> Result<()> {
        *self.value.lock().expect("clipboard lock") = Some(payload);
        Ok(())
    }
}
