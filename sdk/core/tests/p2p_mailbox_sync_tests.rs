// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use im_protocol::protocol::{
    ApiMethodId, P2pCallSignal, P2pCallSignalTypeValue, P2pMailboxAckDeleteRequest,
    P2pMailboxAckDeleteResponse, P2pMailboxItem, P2pMailboxPullRequest, P2pMailboxPullResponse,
    P2pPayloadTypeValue, UpdateP2pCallStateCtor,
};
use mp_sdk_core::errors::{Result, SdkError};
use mp_sdk_core::group_channel_session::SessionRpcTransport;
use mp_sdk_core::p2p::{
    MemoryP2pStorage, MockP2pE2eeBridge, MockP2pTransport, P2pCallSignalCodec, P2pCallSignalKind,
    P2pCallSignalPayload, P2pCallSignalType, P2pCallState, P2pCallStateRecord, P2pConfig,
    P2pLocalIdentity, P2pMailboxSyncConfig, P2pMailboxSyncService, P2pPeerId, P2pPeerType,
    P2pService, P2pStorage, P2pTransport,
};
use mp_sdk_core::sdk_api::SdkApi;
use mp_sdk_core::updates::{UpdatesConfig, UpdatesStorageBackend, UpdatesStorageFactory};
use prost::Message;

#[derive(Default)]
struct RecordingMailboxRpc {
    calls: Mutex<Vec<(i32, Vec<u8>)>>,
    responses: Mutex<VecDeque<Result<Vec<u8>>>>,
}

impl RecordingMailboxRpc {
    fn push_response(&self, response: Result<Vec<u8>>) {
        self.responses.lock().unwrap().push_back(response);
    }

    fn calls(&self) -> Vec<(i32, Vec<u8>)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait(?Send)]
impl SessionRpcTransport for RecordingMailboxRpc {
    async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> Result<i64> {
        Ok(1)
    }

    async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
        self.calls.lock().unwrap().push((method_id, payload));
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(SdkError::InternalError("missing mock response".into())))
    }
}

fn mailbox_item(item_id: &str, trace_id: &str) -> P2pMailboxItem {
    P2pMailboxItem {
        item_id: item_id.to_string(),
        app_id: 7,
        sender_account_id: 9,
        sender_device_id: 9001,
        target_account_id: 42,
        target_device_id: 1001,
        payload_type: 1,
        encrypted_payload: b"ciphertext".to_vec(),
        encrypted_file_refs: Vec::new(),
        created_at: 100,
        expires_at: 10_000,
        size_bytes: 10,
        route: 2,
        delivery_state: 0,
        trace_id: trace_id.to_string(),
    }
}

#[tokio::test]
async fn mailbox_sync_pulls_persists_then_ack_deletes_items() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![mailbox_item("item-a", "trace-a")],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["item-a".to_string()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));

    let storage = MemoryP2pStorage::new(7);
    let service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage.clone(),
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 200,
        },
    );

    let summary = service.sync_once().await.expect("mailbox sync succeeds");

    assert_eq!(summary.pulled_count, 1);
    assert_eq!(summary.acked_count, 1);
    let messages = storage
        .list_p2p_messages_by_conversation(42, "p2p:private:9", 10)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].trace_id, "trace-a");
    assert_eq!(messages[0].peer_type, P2pPeerType::Private);

    let cursor = storage.get_mailbox_cursor(42, 1001).await.unwrap().unwrap();
    assert_eq!(cursor.pulled_count, 1);
    assert_eq!(cursor.acked_count, 1);
    assert_eq!(cursor.updated_at, 200);

    let calls = rpc.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiP2pMailboxpull as i32);
    let pull = P2pMailboxPullRequest::decode(calls[0].1.as_slice()).unwrap();
    assert_eq!(pull.app_id, 7);
    assert_eq!(pull.account_id, 42);
    assert_eq!(pull.device_id, 1001);

    assert_eq!(calls[1].0, ApiMethodId::ApiP2pMailboxackdelete as i32);
    let ack = P2pMailboxAckDeleteRequest::decode(calls[1].1.as_slice()).unwrap();
    assert_eq!(ack.item_ids, vec!["item-a"]);
}

#[tokio::test]
async fn mailbox_sync_never_confirms_qts_received_queue() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![mailbox_item("item-no-qts", "trace-no-qts")],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["item-no-qts".to_string()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));

    let storage = MemoryP2pStorage::new(7);
    let service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage,
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 200,
        },
    );

    let summary = service
        .sync_once()
        .await
        .expect("mailbox sync should use mailbox ack path only");
    assert_eq!(summary.pulled_count, 1);
    assert_eq!(summary.acked_count, 1);

    let method_ids = rpc
        .calls()
        .into_iter()
        .map(|(method_id, _)| method_id)
        .collect::<Vec<_>>();
    assert_eq!(
        method_ids,
        vec![
            ApiMethodId::ApiP2pMailboxpull as i32,
            ApiMethodId::ApiP2pMailboxackdelete as i32,
        ],
        "P2P mailbox sync must never acknowledge encrypted QTS via messages.receivedQueue"
    );
    assert!(
        !method_ids.contains(&(ApiMethodId::ApiMessagesReceivedqueue as i32)),
        "P2P mailbox envelopes are not QTS encrypted updates"
    );
}

#[tokio::test]
async fn mailbox_sync_dispatches_call_signal_payload_into_call_store_then_acks() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    let call_signal_payload_type = P2pPayloadTypeValue::P2pPayloadCallSignal as i32;
    let call_signal = P2pCallSignal {
        call_id: "call-mailbox-1".to_string(),
        app_id: 7,
        sender_account_id: 9,
        sender_device_id: 9001,
        target_account_id: 42,
        target_device_id: 1001,
        signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
        encrypted_signal: b"encrypted sdp offer from mailbox".to_vec(),
        created_at: 100,
    };
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![P2pMailboxItem {
            payload_type: call_signal_payload_type,
            encrypted_payload: call_signal.encode_to_vec(),
            ..mailbox_item("item-call", "trace-call")
        }],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["item-call".to_string()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));

    let storage = MemoryP2pStorage::new(7);
    let service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage.clone(),
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 200,
        },
    );

    let summary = service
        .sync_once()
        .await
        .expect("call signal mailbox sync succeeds");

    assert_eq!(summary.deleted_item_ids, vec!["item-call"]);
    let messages = storage
        .list_p2p_messages_by_conversation(42, "p2p:private:9", 10)
        .await
        .unwrap();
    assert!(messages.is_empty());

    let signals = storage
        .list_call_signals("call-mailbox-1", 10)
        .await
        .expect("list call signals");
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].app_id, 7);
    assert_eq!(signals[0].call_id, "call-mailbox-1");
    assert_eq!(signals[0].signal_type, P2pCallSignalType::Offer);
    assert_eq!(
        signals[0].encrypted_signal,
        b"encrypted sdp offer from mailbox"
    );

    let calls = rpc.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiP2pMailboxpull as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiP2pMailboxackdelete as i32);
}

#[tokio::test]
async fn mailbox_sync_applies_and_acks_server_terminal_call_state() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    let state = UpdateP2pCallStateCtor {
        call_id: "offline-rejection".into(),
        state: "rejected".into(),
        date: 100,
        ..Default::default()
    };
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![P2pMailboxItem {
            payload_type: P2pPayloadTypeValue::P2pPayloadCallState as i32,
            encrypted_payload: state.encode_to_vec(),
            ..mailbox_item("terminal-1", "terminal-trace")
        }],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["terminal-1".into()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));
    let storage = MemoryP2pStorage::new(7);
    storage
        .upsert_call_state(P2pCallStateRecord {
            app_id: 7,
            call_id: "offline-rejection".into(),
            state: P2pCallState::Ringing,
            targets: Vec::new(),
            updated_at: 100,
        })
        .await
        .unwrap();
    let service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage.clone(),
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 200,
        },
    );
    assert_eq!(
        service.sync_once().await.unwrap().deleted_item_ids,
        ["terminal-1"]
    );
    let terminal = storage
        .get_call_state("offline-rejection")
        .await
        .unwrap()
        .expect("terminal payload belongs to the SDK call store");
    assert_eq!(
        (terminal.state, terminal.updated_at),
        (P2pCallState::Rejected, 100)
    );
    let requests = rpc.calls();
    let pull = P2pMailboxPullRequest::decode(requests[0].1.as_slice()).unwrap();
    assert!(pull.include_call_state);
    assert!(storage
        .list_p2p_messages_by_conversation(42, "p2p:private:9", 10)
        .await
        .unwrap()
        .is_empty());
}

/// Older inbox replay cannot overwrite an already observed newer call state.
#[tokio::test]
async fn mailbox_sync_acks_stale_terminal_state_without_regressing_the_call() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![P2pMailboxItem {
            payload_type: P2pPayloadTypeValue::P2pPayloadCallState as i32,
            encrypted_payload: UpdateP2pCallStateCtor {
                call_id: "call-replay".into(),
                state: "rejected".into(),
                date: 100,
                ..Default::default()
            }
            .encode_to_vec(),
            ..mailbox_item("stale-terminal", "stale-trace")
        }],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["stale-terminal".into()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));
    let storage = MemoryP2pStorage::new(7);
    storage
        .upsert_call_state(P2pCallStateRecord {
            app_id: 7,
            call_id: "call-replay".into(),
            state: P2pCallState::Ended,
            targets: Vec::new(),
            updated_at: 150,
        })
        .await
        .unwrap();
    let service = P2pMailboxSyncService::new(
        rpc,
        storage.clone(),
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 10,
            now_ms: 200,
        },
    );
    assert_eq!(service.sync_once().await.unwrap().acked_count, 1);
    let terminal = storage
        .get_call_state("call-replay")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (terminal.state, terminal.updated_at),
        (P2pCallState::Ended, 150)
    );
}

#[tokio::test]
async fn mailbox_call_signal_can_be_drained_for_platform_dispatch_after_sync() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    let bridge = Arc::new(MockP2pE2eeBridge::default());
    let codec = P2pCallSignalCodec::new(bridge.clone());
    let sender = mp_sdk_core::p2p::P2pDeviceTarget::new(7, 9, 9001);
    let local = mp_sdk_core::p2p::P2pDeviceTarget::new(7, 42, 1001);
    let encrypted_record = codec
        .encrypt_signal(
            "call-mailbox-platform",
            &sender,
            &local,
            P2pCallSignalType::Offer,
            P2pCallSignalPayload::sdp(P2pCallSignalKind::Offer, "v=0\r\nplatform-offer"),
            300,
        )
        .await
        .expect("encrypt platform-bound call signal");
    let call_signal = P2pCallSignal {
        call_id: encrypted_record.call_id.clone(),
        app_id: encrypted_record.app_id,
        sender_account_id: encrypted_record.sender_account_id,
        sender_device_id: encrypted_record.sender_device_id,
        target_account_id: encrypted_record.target_account_id,
        target_device_id: encrypted_record.target_device_id,
        signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
        encrypted_signal: encrypted_record.encrypted_signal.clone(),
        created_at: encrypted_record.created_at as i64,
    };
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![P2pMailboxItem {
            payload_type: P2pPayloadTypeValue::P2pPayloadCallSignal as i32,
            encrypted_payload: call_signal.encode_to_vec(),
            ..mailbox_item("item-call-platform", "trace-call-platform")
        }],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["item-call-platform".to_string()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));

    let storage = MemoryP2pStorage::new(7);
    let sync_service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage.clone(),
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 400,
        },
    );

    let summary = sync_service
        .sync_once()
        .await
        .expect("mailbox sync persists call signal before ack");
    assert_eq!(summary.deleted_item_ids, vec!["item-call-platform"]);

    let service_storage: Arc<dyn P2pStorage> = Arc::new(storage.clone());
    let transport: Arc<dyn P2pTransport> = Arc::new(MockP2pTransport::default());
    let p2p_service = P2pService::new(
        P2pConfig::enabled(),
        P2pLocalIdentity::new(P2pPeerId::new(7, 42, 1001, "endpoint-local")),
        service_storage,
        transport,
    );
    let platform_signals = p2p_service
        .drain_platform_call_signals(&codec, "call-mailbox-platform", 10)
        .await
        .expect("drain platform call signals after mailbox sync");

    assert_eq!(platform_signals.len(), 1);
    assert_eq!(platform_signals[0].sender_device, sender);
    assert_eq!(platform_signals[0].target_device, local);
    assert_eq!(platform_signals[0].signal_type, P2pCallSignalType::Offer);
    assert_eq!(platform_signals[0].payload.kind, P2pCallSignalKind::Offer);
    assert_eq!(platform_signals[0].payload.body, "v=0\r\nplatform-offer");

    let calls = rpc.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiP2pMailboxpull as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiP2pMailboxackdelete as i32);
}

#[tokio::test]
async fn mailbox_sync_does_not_ack_when_call_signal_payload_is_invalid() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![P2pMailboxItem {
            payload_type: P2pPayloadTypeValue::P2pPayloadCallSignal as i32,
            encrypted_payload: b"not a p2p call signal protobuf".to_vec(),
            ..mailbox_item("item-invalid-call", "trace-invalid-call")
        }],
        next_cursor: None,
    }
    .encode_to_vec()));

    let storage = MemoryP2pStorage::new(7);
    let service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage,
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 200,
        },
    );

    let err = service
        .sync_once()
        .await
        .expect_err("invalid call signal payload must fail before ack");
    assert_eq!(err.error_type(), "InvalidInput");
    assert_eq!(rpc.calls().len(), 1);
}

#[tokio::test]
async fn mailbox_sync_does_not_ack_when_persist_fails() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![P2pMailboxItem {
            app_id: 8,
            ..mailbox_item("item-b", "trace-b")
        }],
        next_cursor: None,
    }
    .encode_to_vec()));

    let storage = MemoryP2pStorage::new(7);
    let service = P2pMailboxSyncService::new(
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        storage,
        P2pMailboxSyncConfig {
            app_id: 7,
            account_id: 42,
            device_id: 1001,
            limit: 100,
            now_ms: 200,
        },
    );

    let err = service
        .sync_once()
        .await
        .expect_err("cross-app mailbox item must fail before ack");
    assert_eq!(err.error_type(), "InvalidInput");
    assert_eq!(rpc.calls().len(), 1);
}

#[tokio::test]
async fn sdk_api_sync_p2p_mailbox_once_uses_injected_storage_and_acks_after_persist() {
    let rpc = Arc::new(RecordingMailboxRpc::default());
    rpc.push_response(Ok(P2pMailboxPullResponse {
        items: vec![mailbox_item("item-sdk", "trace-sdk")],
        next_cursor: None,
    }
    .encode_to_vec()));
    rpc.push_response(Ok(P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["item-sdk".to_string()],
        missing_item_ids: Vec::new(),
    }
    .encode_to_vec()));

    let updates_storage = UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, 7)
        .expect("create updates storage");
    let p2p_storage = Arc::new(MemoryP2pStorage::new(7));
    let api = SdkApi::with_updates_runtime(
        updates_storage,
        Arc::clone(&rpc) as Arc<dyn SessionRpcTransport>,
        &UpdatesConfig::default(),
    )
    .with_app_id(7)
    .with_p2p_storage(p2p_storage.clone());

    let summary = api
        .sync_p2p_mailbox_once(42, 1001, 50, 300)
        .await
        .expect("sdk api mailbox sync succeeds");

    assert_eq!(summary.pulled_count, 1);
    assert_eq!(summary.acked_count, 1);
    let messages = p2p_storage
        .list_p2p_messages_by_conversation(42, "p2p:private:9", 10)
        .await
        .expect("load persisted p2p messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].trace_id, "trace-sdk");
    let calls = rpc.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, ApiMethodId::ApiP2pMailboxpull as i32);
    assert_eq!(calls[1].0, ApiMethodId::ApiP2pMailboxackdelete as i32);
}
