#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use im_protocol::protocol::{
        messages_messages, peer, uk_message, updates_difference, updates_state, ApiMethodId,
        InputPeerUserCtor, MessageCtor, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
        MessagesMessages, MessagesMessagesCtor, Peer, PeerUserCtor, UkMessage, UpdatesDifference,
        UpdatesDifferenceCtor, UpdatesGetDifferenceResponse, UpdatesState, UpdatesStateCtor,
    };
    use prost::Message as ProstMessage;
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;
    use mp_sdk_core::errors::{Result as CoreResult, SdkError as CoreSdkError};
    use mp_sdk_core::group_channel_session::SessionRpcTransport;
    use mp_sdk_core::sdk_api::SdkApi;
    use mp_sdk_core::updates::{LocalDialog, UpdatesConfig, UpdatesStorageFactory};
    use wasm_bindgen::JsValue;
    use wasm_bindgen_futures::JsFuture;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// Rejects E2EE before interpreting connection parameters or replacing a runtime.
    #[wasm_bindgen_test]
    async fn should_reject_browser_im_e2ee_before_configuring_the_runtime() {
        let origin = "https://auth.example.test";
        let auth = AuthManager::new(origin.into());
        let client = MessagingClient::new(origin.into(), &auth);
        let error = JsFuture::from(client.configure_protocol_runtime_with_encryption(
            "invalid-user".into(),
            "invalid-token".into(),
            None,
            ImEncryption::E2ee,
            None,
        ))
        .await
        .expect_err("reserved encryption must reject");
        let code = js_sys::Reflect::get(&error, &JsValue::from_str("code"))
            .expect("read error code");
        assert_eq!(code.as_f64(), Some(9012.0));
        assert!(client.protocol_runtime.lock().await.is_none());
    }

    /// Rejects an invalid signature from the platform host before contacting Auth.
    #[wasm_bindgen_test]
    async fn should_reject_invalid_browser_im_device_proof_before_exchange() {
        let origin = "http://127.0.0.1:1";
        let auth = AuthManager::new(origin.into());
        let client = MessagingClient::new(origin.into(), &auth);
        let signer = js_sys::Function::new_with_args(
            "input",
            "return Promise.resolve(new Uint8Array(input.length === 0 ? 0 : 63));",
        );
        let error = JsFuture::from(client.configure_protocol_runtime_from_platform(
            origin.into(),
            "app_test".into(),
            format!("mpdv_{}", "A".repeat(43)),
            None,
            vec![42; 32],
            signer,
            ImEncryption::Plain,
        ))
        .await
        .expect_err("a malformed device proof must reject");
        let message = js_sys::Reflect::get(&error, &JsValue::from_str("message"))
            .unwrap()
            .as_string()
            .unwrap();
        assert!(message.contains("64-byte"), "{message}");
        assert!(client.protocol_runtime.lock().await.is_none());
    }

    #[wasm_bindgen_test]
    fn protocol_runtime_keys_include_app_id_partition() {
        let server_url = "ws://127.0.0.1:18082/ws/integrated";
        assert_ne!(
            protocol_runtime_updates_db_name(9, 42002, server_url),
            protocol_runtime_updates_db_name(10, 42002, server_url),
            "IndexedDB updates database must not be shared across app_id partitions"
        );
        assert_ne!(
            updates_state_storage_key(server_url, 9, 42002),
            updates_state_storage_key(server_url, 10, 42002),
            "persisted pts/qts state must not be shared across app_id partitions"
        );
        assert_ne!(
            e2ee_peer_map_storage_key(server_url, 9, 42002),
            e2ee_peer_map_storage_key(server_url, 10, 42002),
            "persisted E2EE peer mapping must not be shared across app_id partitions"
        );
    }

    async fn expect_promise_error_kind(promise: js_sys::Promise, expected_kind: &str) {
        let error = JsFuture::from(promise)
            .await
            .expect_err("promise should reject");
        let kind = js_sys::Reflect::get(&error, &JsValue::from_str("kind"))
            .expect("read error kind")
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&error, &JsValue::from_str("type"))
                    .ok()
                    .and_then(|value| value.as_string())
            });
        assert_eq!(kind.as_deref(), Some(expected_kind));
    }

    #[derive(Default)]
    struct WasmHistoryMockRpc {
        calls: Mutex<Vec<(i32, Vec<u8>)>>,
        responses: Mutex<HashMap<i32, VecDeque<Vec<u8>>>>,
        response_gate: Mutex<Option<Arc<Notify>>>,
        envelope_scope: Option<EnvelopeSyncScope>,
        bearer_lost: AtomicBool,
    }

    impl WasmHistoryMockRpc {
        fn enqueue_response(&self, method_id: i32, payload: Vec<u8>) {
            self.responses
                .lock()
                .expect("mock rpc responses lock")
                .entry(method_id)
                .or_default()
                .push_back(payload);
        }

        fn calls_snapshot(&self) -> Vec<(i32, Vec<u8>)> {
            self.calls.lock().expect("mock rpc calls lock").clone()
        }

        fn call_count(&self) -> usize {
            self.calls.lock().expect("mock rpc calls lock").len()
        }

        fn block_next_response_until(&self, gate: Arc<Notify>) {
            *self.response_gate.lock().expect("mock rpc gate lock") = Some(gate);
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for WasmHistoryMockRpc {
        /// Selects Wire2 history only for the authenticated canonical fixture.
        fn has_negotiated_capability(&self, name: &str) -> bool {
            self.envelope_scope.is_some()
                && !self.bearer_lost.load(Ordering::Acquire)
                && name == im_protocol::wire2::control::MESSAGE_ENVELOPE_V2
        }

        /// Returns the same identity used to seed first-sync progress.
        fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
            if self.bearer_lost.load(Ordering::Acquire) {
                None
            } else {
                self.envelope_scope.clone()
            }
        }

        /// Preserves the same verified local scope after simulating a transport-only loss.
        fn envelope_history_scope(&self) -> Option<EnvelopeSyncScope> {
            self.envelope_scope.clone()
        }

        async fn call(&self, method_id: i32, payload: Vec<u8>) -> CoreResult<i64> {
            let mut calls = self.calls.lock().expect("mock rpc calls lock");
            calls.push((method_id, payload));
            Ok(calls.len() as i64)
        }

        async fn call_with_response(
            &self,
            method_id: i32,
            payload: Vec<u8>,
        ) -> CoreResult<Vec<u8>> {
            self.calls
                .lock()
                .expect("mock rpc calls lock")
                .push((method_id, payload));
            let gate = self
                .response_gate
                .lock()
                .expect("mock rpc gate lock")
                .take();
            if let Some(gate) = gate {
                gate.notified().await;
            }
            self.responses
                .lock()
                .expect("mock rpc responses lock")
                .get_mut(&method_id)
                .and_then(|queue| queue.pop_front())
                .ok_or_else(|| {
                    CoreSdkError::InternalError(format!(
                        "missing mock rpc response for method_id={}",
                        method_id
                    ))
                })
        }
    }

    fn unique_test_db_name(prefix: &str) -> String {
        format!("{}_{}", prefix, js_sys::Date::now() as u64)
    }

    fn history_response_for_user(peer_user_id: i64, current_user_id: i64) -> Vec<u8> {
        MessagesGetHistoryResponse {
            result: Some(MessagesMessages {
                kind: Some(messages_messages::Kind::MessagesMessages(
                    MessagesMessagesCtor {
                        messages: vec![UkMessage {
                            kind: Some(uk_message::Kind::Message(MessageCtor {
                                id: 140,
                                peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: peer_user_id,
                                        app_id: None,
                                    })),
                                }),
                                from_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: current_user_id,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_100_100,
                                message: "from wasm history rpc".to_string(),
                                ..Default::default()
                            })),
                        }],
                        topics: Vec::new(),
                        chats: Vec::new(),
                        users: Vec::new(),
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn difference_response_for_user(
        peer_user_id: i64,
        current_user_id: i64,
        message_id: i32,
        text: &str,
    ) -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![UkMessage {
                            kind: Some(uk_message::Kind::Message(MessageCtor {
                                id: message_id,
                                peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: peer_user_id,
                                        app_id: None,
                                    })),
                                }),
                                from_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: current_user_id,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_100_200,
                                message: text.to_string(),
                                ..Default::default()
                            })),
                        }],
                        new_encrypted_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                        state: Some(UpdatesState {
                            kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                                pts: message_id,
                                qts: 0,
                                date: 1_700_100_200,
                                seq: 1,
                                unread_count: 0,
                                ..Default::default()
                            })),
                        }),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn empty_difference_response() -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                        state: Some(UpdatesState {
                            kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                                pts: 0,
                                qts: 0,
                                date: 1_700_100_000,
                                seq: 0,
                                unread_count: 0,
                                ..Default::default()
                            })),
                        }),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    async fn install_test_history_runtime(
        current_user_id: i64,
        peer_user_id: i64,
    ) -> (
        Arc<WasmHistoryMockRpc>,
        Arc<dyn mp_sdk_core::updates::UpdatesStorage>,
    ) {
        install_test_history_runtime_with_app_id(current_user_id, current_user_id, peer_user_id)
            .await
    }

    async fn install_test_history_runtime_with_app_id(
        app_id: i64,
        current_user_id: i64,
        peer_user_id: i64,
    ) -> (
        Arc<WasmHistoryMockRpc>,
        Arc<dyn mp_sdk_core::updates::UpdatesStorage>,
    ) {
        install_test_history_runtime_with_app_id_and_empty_difference(
            app_id,
            current_user_id,
            peer_user_id,
            true,
        )
        .await
    }

    async fn install_test_history_runtime_with_app_id_and_empty_difference(
        app_id: i64,
        current_user_id: i64,
        peer_user_id: i64,
        seed_empty_difference: bool,
    ) -> (
        Arc<WasmHistoryMockRpc>,
        Arc<dyn mp_sdk_core::updates::UpdatesStorage>,
    ) {
        install_test_history_runtime_with_app_id_and_seeded_dialog(
            app_id,
            current_user_id,
            peer_user_id,
            seed_empty_difference,
            true,
        )
        .await
    }

    async fn install_test_history_runtime_with_app_id_and_seeded_dialog(
        app_id: i64,
        current_user_id: i64,
        peer_user_id: i64,
        seed_empty_difference: bool,
        seed_dialog_and_hole: bool,
    ) -> (
        Arc<WasmHistoryMockRpc>,
        Arc<dyn mp_sdk_core::updates::UpdatesStorage>,
    ) {
        let storage_backend =
            UpdatesStorageBackend::default_wasm(&unique_test_db_name("uak_wasm_history_runtime"));
        let storage =
            UpdatesStorageFactory::create(&storage_backend, app_id).expect("open storage");
        if seed_dialog_and_hole {
            storage
                .upsert_dialog(&LocalDialog {
                    app_id,
                    peer_type: CORE_PEER_TYPE_USER,
                    peer_id: peer_user_id,
                    top_message: 150,
                    read_inbox_max: 0,
                    read_outbox_max: 0,
                    unread_count: 0,
                    unread_mentions: 0,
                    unread_reactions: 0,
                    pts: 0,
                    folder_id: 0,
                    ttl_period: None,
                    has_draft: false,
                    pinned_order: 0,
                    is_pinned: false,
                    is_unread_mark: false,
                    notify_mute_until: None,
                    notify_settings: None,
                    updated_at: 1_700_100_000,
                })
                .await
                .expect("seed dialog top message");
            storage
                .create_first_holes(CORE_PEER_TYPE_USER, peer_user_id, 150)
                .await
                .expect("create user history hole");
        }

        let rpc = Arc::new(WasmHistoryMockRpc::default());
        if seed_empty_difference {
            rpc.enqueue_response(
                ApiMethodId::ApiUpdatesGetdifference as i32,
                empty_difference_response(),
            );
        }
        rpc.enqueue_response(
            ApiMethodId::ApiMessagesGethistory as i32,
            history_response_for_user(peer_user_id, current_user_id),
        );

        let api =
            SdkApi::with_updates_runtime(storage.clone(), rpc.clone(), &UpdatesConfig::default())
                .with_app_id(app_id);
        set_test_protocol_runtime_sdk_api(Some(Rc::new(api)), Some(current_user_id));
        let runtime_state = protocol_runtime_state();
        *runtime_state.lock().await = None;
        (rpc, storage)
    }

    fn clear_test_history_runtime() {
        set_test_protocol_runtime_sdk_api(None, None);
    }

    /// Reads an `i64` field from a dialog object produced by `to_js_value`.
    ///
    /// SDK-FIX 2: `to_js_value` uses
    /// `serialize_large_number_types_as_bigints(true)`, so every Rust
    /// `i64` field (`peer_id`, `top_message`, `read_*_max`) reaches JS as a
    /// `BigInt`. `i32` fields such as `unread_count` stay a `number`. Upstream
    /// switched the serializer but left these assertions on `as_f64()`. This
    /// helper asserts the exact BigInt value and returns `None` for a plain
    /// number, so a regression back to lossy numbers still fails.
    fn js_i64_bigint(value: &JsValue) -> Option<i64> {
        if !value.is_bigint() {
            return None;
        }
        js_sys::BigInt::unchecked_from_js_ref(value)
            .to_string(10)
            .ok()?
            .as_string()?
            .parse()
            .ok()
    }

    /// Binds the `SdkApi` installed by `install_test_history_runtime*` to `client`.
    ///
    /// SDK-FIX 2: upstream moved `get_message_history` from the process-global
    /// runtime to a per-instance runtime (`MessagingClient::protocol_sdk_api`,
    /// filled by `configure_protocol_runtime`). These tests still installed
    /// only the global, so every call was rejected with `NotReady`. The dedupe
    /// test then spun forever waiting for an RPC that never happened (the
    /// webdriver timeout). Binding the same test API to the instance restores
    /// what the tests are meant to check. All their assertions are unchanged.
    async fn bind_test_runtime_to_client(client: &MessagingClient) {
        let api = runtime_sdk_api().expect("test history runtime must be installed first");
        *client.protocol_sdk_api.lock().await = Some(api);
    }

    #[wasm_bindgen_test]
    fn test_message_creation() {
        let message = Message::new(
            "msg1".to_string(),
            "Hello".to_string(),
            "user1".to_string(),
            "user2".to_string(),
            1234567890,
        );
        assert_eq!(message.id(), "msg1");
        assert_eq!(message.content(), "Hello");
    }

    #[wasm_bindgen_test]
    fn test_messaging_client_creation() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let messaging_client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        assert_eq!(messaging_client.api_endpoint, "https://api.example.com");
        let metrics = messaging_client.get_hole_metrics_snapshot();
        let hole_open_total = js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_open_total"))
            .expect("read hole_open_total")
            .as_f64();
        assert_eq!(hole_open_total, Some(0.0));
        let e2ee_metrics = messaging_client.get_e2ee_metrics_snapshot();
        let e2ee_sync_batch_total =
            js_sys::Reflect::get(&e2ee_metrics, &JsValue::from_str("e2ee_sync_batch_total"))
                .expect("read e2ee_sync_batch_total")
                .as_f64();
        assert_eq!(e2ee_sync_batch_total, Some(0.0));
    }

    #[wasm_bindgen_test]
    fn test_authorization_ttl_raw_api_is_exposed_on_messaging_client() {
        let _call: fn(&MessagingClient, Vec<u8>) -> js_sys::Promise =
            MessagingClient::account_set_authorization_ttl_raw;
    }

    #[wasm_bindgen_test(async)]
    async fn account_set_authorization_ttl_raw_rejects_malformed_request_before_runtime_lookup() {
        *protocol_runtime_state().lock().await = None;
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);

        expect_promise_error_kind(
            client.account_set_authorization_ttl_raw(vec![0x80]),
            "InvalidInput",
        )
        .await;
    }

    #[wasm_bindgen_test]
    fn init_connection_raw_api_is_exposed_on_messaging_client() {
        let _call: fn(&MessagingClient, Vec<u8>) -> js_sys::Promise =
            MessagingClient::init_connection_raw;
    }

    #[wasm_bindgen_test(async)]
    async fn init_connection_raw_rejects_malformed_request_before_runtime_lookup() {
        *protocol_runtime_state().lock().await = None;
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);

        expect_promise_error_kind(client.init_connection_raw(vec![0x80]), "InvalidInput").await;
    }

    #[wasm_bindgen_test]
    fn messages_get_dh_config_raw_api_is_exposed_on_messaging_client() {
        let _call: fn(&MessagingClient, Vec<u8>) -> js_sys::Promise =
            MessagingClient::messages_get_dh_config_raw;
    }

    #[wasm_bindgen_test(async)]
    async fn messages_get_dh_config_raw_rejects_malformed_request_before_runtime_lookup() {
        *protocol_runtime_state().lock().await = None;
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);

        expect_promise_error_kind(
            client.messages_get_dh_config_raw(vec![0x80]),
            "InvalidInput",
        )
        .await;
    }

    #[wasm_bindgen_test]
    fn test_peer_id_creation() {
        let peer = PeerId::new(PeerType::Channel, 1001, 2002);
        assert_eq!(peer.peer_type(), PeerType::Channel);
        assert_eq!(peer.id(), 1001);
        assert_eq!(peer.access_hash(), 2002);
    }

    #[wasm_bindgen_test]
    fn test_dialog_id_key_roundtrip() {
        let dialog_id = DialogId::new(2001, DialogPeerType::Channel, 9988);
        let key = dialog_id.to_key();
        assert_eq!(key, "2001:channel:9988");

        let parsed = DialogId::from_key(key).expect("dialog key should parse");
        assert_eq!(parsed.app_id(), 2001);
        assert_eq!(parsed.peer_type(), DialogPeerType::Channel);
        assert_eq!(parsed.peer_id(), 9988);
    }

    #[wasm_bindgen_test]
    fn test_require_chat_or_channel_peer_rejects_user() {
        let peer = PeerId::new(PeerType::User, 1001, 0);
        assert!(require_chat_or_channel_peer(&peer, "peer").is_err());
    }

    #[wasm_bindgen_test]
    fn test_feed_compat_usage_stats_reset() {
        FEED_COMPAT_SEND_MEDIA_CALLS.store(11, Ordering::Relaxed);
        FEED_COMPAT_FORWARD_CALLS.store(13, Ordering::Relaxed);
        FEED_COMPAT_SEND_MEDIA_CALLS.store(0, Ordering::Relaxed);
        FEED_COMPAT_FORWARD_CALLS.store(0, Ordering::Relaxed);
        assert_eq!(FEED_COMPAT_SEND_MEDIA_CALLS.load(Ordering::Relaxed), 0);
        assert_eq!(FEED_COMPAT_FORWARD_CALLS.load(Ordering::Relaxed), 0);
    }

    #[wasm_bindgen_test]
    fn test_to_js_safe_positive_user_id_bounds() {
        assert_eq!(to_js_safe_positive_user_id(1), Some(1));
        assert_eq!(
            to_js_safe_positive_user_id(JS_MAX_SAFE_INTEGER_I64),
            Some(JS_MAX_SAFE_INTEGER_I64)
        );
        assert_eq!(to_js_safe_positive_user_id(0), None);
        assert_eq!(to_js_safe_positive_user_id(-1), None);
        assert_eq!(
            to_js_safe_positive_user_id(JS_MAX_SAFE_INTEGER_I64 + 1),
            None
        );
    }

    #[wasm_bindgen_test]
    fn test_contacts_search_id_filter_drops_unsafe_values() {
        let filtered: Vec<i64> = vec![1, JS_MAX_SAFE_INTEGER_I64 + 1, 2]
            .into_iter()
            .filter_map(to_js_safe_positive_user_id)
            .collect();
        assert_eq!(filtered, vec![1, 2]);
    }

    #[wasm_bindgen_test]
    fn test_parse_e2ee_one_time_prekeys_js_success() {
        let payload = serde_wasm_bindgen::to_value(&vec![E2eeOneTimePreKeyInput {
            key_id: 1,
            public_key: vec![7; 32],
        }])
        .expect("serialize payload");
        let parsed = parse_e2ee_one_time_prekeys_js(payload).expect("parse payload");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].key_id, 1);
        assert_eq!(parsed[0].public_key.len(), 32);
    }

    #[wasm_bindgen_test]
    fn test_parse_e2ee_one_time_prekeys_js_rejects_invalid_key_length() {
        let payload = serde_wasm_bindgen::to_value(&vec![E2eeOneTimePreKeyInput {
            key_id: 1,
            public_key: vec![7; 31],
        }])
        .expect("serialize payload");
        let error = parse_e2ee_one_time_prekeys_js(payload).expect_err("invalid key length");
        let message = js_sys::Reflect::get(&error, &JsValue::from_str("message"))
            .ok()
            .and_then(|value| value.as_string())
            .unwrap_or_default();
        assert!(message.contains("public_key must be 32 bytes"));
    }

    #[wasm_bindgen_test(async)]
    async fn test_message_query_promises_reject_with_stable_errors_without_runtime() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        let chat_peer = PeerId::new(PeerType::Chat, 1001, 0);

        expect_promise_error_kind(
            client.get_history(chat_peer.clone(), 10, 0),
            "PermissionDenied",
        )
        .await;
        let mut client = client;
        client.set_raw_history_diagnostic_enabled(true);
        expect_promise_error_kind(client.get_history(chat_peer.clone(), 0, 0), "InvalidInput")
            .await;
        expect_promise_error_kind(client.get_history(chat_peer.clone(), 10, 0), "NotReady").await;
        client.set_raw_history_diagnostic_enabled(false);
        expect_promise_error_kind(
            client.read_peer_history(chat_peer.clone(), 0),
            "InvalidInput",
        )
        .await;
        expect_promise_error_kind(client.read_peer_history(chat_peer.clone(), 10), "NotReady")
            .await;
        expect_promise_error_kind(
            client.read_peer_message_contents(chat_peer.clone(), vec![]),
            "InvalidInput",
        )
        .await;
        expect_promise_error_kind(
            client.received_peer_messages(chat_peer.clone(), 0),
            "InvalidInput",
        )
        .await;
        expect_promise_error_kind(
            client.get_peer_message_views_summary(chat_peer.clone(), vec![], false),
            "InvalidInput",
        )
        .await;
        expect_promise_error_kind(client.get_messages(vec![1]), "NotReady").await;
        expect_promise_error_kind(client.get_top_reactions_summary(10, 0), "NotReady").await;
        expect_promise_error_kind(client.get_recent_reactions_summary(10, 0), "NotReady").await;
        expect_promise_error_kind(client.get_default_tag_reactions_summary(0), "NotReady").await;
    }

    /// Offers the canonical protocol only for a Web host that opted in.
    #[wasm_bindgen_test]
    fn should_offer_wire2_history_only_when_enabled_in_web_auth() {
        use im_protocol::wire2::{control::MESSAGE_ENVELOPE_V2, keys::x25519_public};

        let secret = [0x25; 32];
        let device_id = im_protocol::wire2::device_id_for_static_key(&x25519_public(&secret));
        let mut auth = serde_json::json!({
            "device_id": device_id,
            "session_id": 1,
            "token": "fixture-token",
            "wire2_device_key": "25".repeat(32),
            "wire2_server_public_key": "33".repeat(32),
        });
        for flag in [None, Some(false), Some(true)] {
            if let Some(enabled) = flag {
                auth["wire2_message_envelope_v2"] = enabled.into();
            }
            let (document, session) =
                parse_preauthenticated_protocol_session(&format!("AUTH_JSON:{auth}"))
                    .unwrap()
                    .unwrap();
            let offer = session.wire2_config(&document, 0).unwrap();
            assert_eq!(
                offer
                    .capabilities
                    .iter()
                    .any(|name| name == MESSAGE_ENVELOPE_V2),
                flag == Some(true)
            );
        }
    }

    /// Reads full-width positions and reuses the first page through the public Web entrypoint.
    #[wasm_bindgen_test(async)]
    async fn get_history_preserves_wire2_positions_and_reuses_covered_cache() {
        use im_protocol::protocol::{
            message_content, message_envelope, ConversationKind, ConversationRef, MessageAnnotations, MessageContent,
            MessageEnvelope, MessageKey, MessagesGetDialogsResponse, SenderKind, StoredMessage,
            SyncState, TextContent, UpdatesDifferenceEmptyCtor, UpdatesGetStateResponse,
        };

        let app_id = 91;
        let reader = 3301;
        let author = (1_i64 << 53) + 11;
        let pos = (1_i64 << 53) + 7;
        let random_id = -(pos + 10);
        let conversation = format!("dm:{reader}:{author}");
        let scope = EnvelopeSyncScope {
            app_id,
            account_ref: "reader".into(),
            device_ref: "device".into(),
        };
        let rpc = Arc::new(WasmHistoryMockRpc {
            envelope_scope: Some(scope.clone()),
            ..Default::default()
        });
        let store = Arc::new(
            mp_sdk_core::updates::wasm_storage::WasmUpdatesStorage::open_sync_with_app_id(
                ":memory:", app_id,
            )
            .unwrap(),
        );
        let sync_state = SyncState {
            pts: pos,
            date: 1_700_100_100,
            ..Default::default()
        };
        rpc.enqueue_response(
            ApiMethodId::ApiUpdatesGetstate as i32,
            UpdatesGetStateResponse {
                result: Some(UpdatesState {
                    kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                        has_im_state: true,
                        ..Default::default()
                    })),
                }),
                sync_state: Some(sync_state.clone()),
            }
            .encode_to_vec(),
        );
        rpc.enqueue_response(
            ApiMethodId::ApiUpdatesGetdifference as i32,
            UpdatesGetDifferenceResponse {
                result: Some(UpdatesDifference {
                    kind: Some(updates_difference::Kind::UpdatesDifferenceEmpty(
                        UpdatesDifferenceEmptyCtor::default(),
                    )),
                }),
                sync_state: Some(sync_state.clone()),
                ..Default::default()
            }
            .encode_to_vec(),
        );
        rpc.enqueue_response(
            ApiMethodId::ApiMessagesGetdialogs as i32,
            MessagesGetDialogsResponse {
                state: Some(sync_state),
                ..Default::default()
            }
            .encode_to_vec(),
        );
        let dm = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: reader,
            user_hi: author,
            ..Default::default()
        };
        let message = StoredMessage {
            key: Some(MessageKey {
                conv_seq: pos,
                author_user_id: author,
                random_id,
            }),
            date_ms: 1_700_100_100_001,
            envelope: Some(MessageEnvelope {
                version: 1,
                conversation: Some(dm.clone()),
                random_id,
                sender_user_id: author,
                sender_device_id: i64::MAX,
                sender_kind: SenderKind::Human as i32,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text: "hello Wire2".into(),
                        ..Default::default()
                    })),
                    group_id: i64::MAX,
                    ..Default::default()
                })),
                ..Default::default()
            }),
            annotations: Some(MessageAnnotations {
                reply_count: 2,
                as_of_conv_seq: pos + 1,
                ..Default::default()
            }),
            ..Default::default()
        };
        rpc.enqueue_response(
            ApiMethodId::ApiMessagesGethistory as i32,
            MessagesGetHistoryResponse {
                messages: vec![message],
                top_conv_seq: pos + 1,
                ..Default::default()
            }
            .encode_to_vec(),
        );
        let core = SdkApi::with_updates_runtime(
            store,
            rpc.clone(),
            &UpdatesConfig {
                current_user_id: Some(reader),
                ..Default::default()
            },
        )
        .with_app_id(app_id);
        core.trigger_updates_sync_once()
            .await
            .expect("first Wire2 sync should establish history readiness");
        let auth = crate::auth::AuthManager::new("https://api.example.com".into());
        let client = MessagingClient::new("https://api.example.com".into(), &auth);
        *client.protocol_sdk_api.lock().await = Some(Rc::new(core));

        let input = |limit| {
            js_sys::JSON::parse(
                &serde_json::json!({ "before": (pos + 1).to_string(), "limit": limit }).to_string(),
            )
            .unwrap()
        };
        let page = JsFuture::from(client.get_envelope_history(conversation.clone(), input(2)))
            .await
            .expect("canonical history should resolve");
        let page: serde_json::Value = serde_wasm_bindgen::from_value(page).unwrap();
        assert_eq!(page["topConvSeq"], (pos + 1).to_string());
        let first = &page["messages"][0];
        assert_eq!(first["convSeq"], pos.to_string());
        assert_eq!(first["ref"]["conversation"], conversation);
        assert_eq!(first["ref"]["authorUserId"], author.to_string());
        assert_eq!(first["ref"]["randomId"], random_id.to_string());
        assert_eq!(first["sender"]["deviceId"], i64::MAX.to_string());
        assert_eq!(first["content"]["text"]["text"], "hello Wire2");
        assert_eq!(first["content"]["groupId"], i64::MAX.to_string());
        assert_eq!(first["replyCount"], 2);
        let cached = JsFuture::from(client.get_envelope_history(conversation.clone(), input(1)))
            .await
            .unwrap();
        assert_eq!(
            serde_wasm_bindgen::from_value::<serde_json::Value>(cached).unwrap(),
            page
        );
        use im_protocol::protocol::{
            messages_affected_messages, MessagesAffectedMessages, MessagesAffectedMessagesCtor,
            MessagesReadHistoryRequest, MessagesReadHistoryResponse,
        };
        let method = ApiMethodId::ApiMessagesReadhistory as i32;
        let pts = pos + 5;
        rpc.enqueue_response(
            method,
            MessagesReadHistoryResponse {
                result: Some(MessagesAffectedMessages {
                    kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                        MessagesAffectedMessagesCtor { pts, pts_count: 1 },
                    )),
                }),
            }
            .encode_to_vec(),
        );
        expect_promise_error_kind(
            client.mark_envelope_history_read(conversation.clone(), "0".into()),
            "InvalidInput",
        )
        .await;
        let other_client = MessagingClient::new("https://other.example.com".into(), &auth);
        expect_promise_error_kind(
            other_client.mark_envelope_history_read(conversation.clone(), pos.to_string()),
            "NotReady",
        )
        .await;
        let receipt = JsFuture::from(
            client.mark_envelope_history_read(conversation.clone(), pos.to_string()),
        )
        .await
        .expect("canonical markRead should resolve");
        let receipt: serde_json::Value = serde_wasm_bindgen::from_value(receipt).unwrap();
        assert_eq!(receipt["pts"], pts.to_string());
        assert_eq!(receipt["ptsCount"], 1);
        rpc.bearer_lost.store(true, Ordering::Release);
        expect_promise_error_kind(
            client.mark_envelope_history_read(conversation.clone(), pos.to_string()),
            "NotConnected",
        )
        .await;
        let offline = JsFuture::from(client.get_envelope_history(conversation.clone(), input(1)))
            .await
            .unwrap();
        assert_eq!(
            serde_wasm_bindgen::from_value::<serde_json::Value>(offline).unwrap(),
            page
        );
        let latest = js_sys::JSON::parse(r#"{"limit":20}"#).unwrap();
        expect_promise_error_kind(client.get_envelope_history(conversation, latest), "NotConnected")
            .await;
        let calls = rpc.calls_snapshot();
        assert_eq!(
            calls.iter().map(|call| call.0).collect::<Vec<_>>(),
            [
                ApiMethodId::ApiUpdatesGetstate as i32,
                ApiMethodId::ApiUpdatesGetdifference as i32,
                ApiMethodId::ApiMessagesGetdialogs as i32,
                ApiMethodId::ApiMessagesGethistory as i32,
                method,
            ]
        );
        let request = MessagesReadHistoryRequest::decode(calls.last().unwrap().1.as_slice()).unwrap();
        assert_eq!(request.max_conv_seq, pos);
        assert_eq!(request.conversation.as_ref().unwrap().user_hi, author);
        assert!(request.peer.is_none());
        let request = MessagesGetHistoryRequest::decode(calls[3].1.as_slice()).unwrap();
        assert_eq!(request.before_conv_seq, pos + 1);
        assert_eq!(request.conversation, Some(dm));
        assert!(request.peer.is_none());
    }

    /// Rejects ambiguous or lossy JavaScript queries before they reach the protocol runtime.
    #[wasm_bindgen_test(async)]
    async fn should_reject_invalid_web_history_coordinates() {
        let auth = crate::auth::AuthManager::new("https://api.example.com".into());
        let client = MessagingClient::new("https://api.example.com".into(), &auth);
        for (conversation, query) in [
            ("dm:30:11", r#"{"limit":20}"#),
            ("dm:0:30", r#"{"limit":20}"#),
            ("chat:11", r#"{"limit":20}"#),
            ("dm:11:30", r#"{"before":9007199254741001,"limit":20}"#),
            ("dm:11:30", r#"{"before":"9223372036854775808","limit":20}"#),
            ("dm:11:30", r#"{"before":"001","limit":20}"#),
            ("dm:11:30", r#"{"before":"2","after":"1","limit":20}"#),
            ("dm:11:30", r#"{"limit":-1}"#),
        ] {
            expect_promise_error_kind(
                client
                    .get_envelope_history(conversation.into(), js_sys::JSON::parse(query).unwrap()),
                "InvalidInput",
            )
            .await;
        }
        expect_promise_error_kind(
            client.get_envelope_history(
                "dm:11:30".into(),
                js_sys::JSON::parse(r#"{"after":"9223372036854775807","limit":20}"#).unwrap(),
            ),
            "NotReady",
        )
        .await;
    }

    #[wasm_bindgen_test(async)]
    async fn get_message_history_uses_core_hole_aware_api_and_closes_indexeddb_hole() {
        let current_user_id = 1001;
        let peer_user_id = 9001;
        let (rpc, storage) = install_test_history_runtime(current_user_id, peer_user_id).await;
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        bind_test_runtime_to_client(&client).await;

        let value = JsFuture::from(client.get_message_history(20, Some(peer_user_id.to_string())))
            .await
            .expect("get_message_history should resolve");
        let messages = js_sys::Array::from(&value);
        assert_eq!(messages.length(), 1);
        let first = messages.get(0);
        let content = js_sys::Reflect::get(&first, &JsValue::from_str("content"))
            .expect("read content")
            .as_string();
        assert_eq!(content.as_deref(), Some("from wasm history rpc"));
        let peer_id = js_sys::Reflect::get(&first, &JsValue::from_str("peer_id"))
            .expect("read peer_id")
            .as_string();
        assert_eq!(peer_id.as_deref(), Some("9001"));

        let calls = rpc.calls_snapshot();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, ApiMethodId::ApiUpdatesGetdifference as i32);
        assert_eq!(calls[1].0, ApiMethodId::ApiMessagesGethistory as i32);
        let request =
            MessagesGetHistoryRequest::decode(calls[1].1.as_slice()).expect("decode request");
        assert_eq!(request.offset_id, 150);
        assert_eq!(request.limit, 20);
        assert!(matches!(
            request.peer.as_ref().and_then(|peer| peer.kind.as_ref()),
            Some(im_protocol::protocol::input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id,
                ..
            })) if *user_id == peer_user_id
        ));

        let holes = storage
            .get_holes(CORE_PEER_TYPE_USER, peer_user_id)
            .await
            .expect("read holes after history fetch");
        assert!(
            holes
                .iter()
                .all(|hole| !(hole.hole_start <= 140 && hole.hole_end >= 140)),
            "history message id must be removed from IndexedDB hole range"
        );
        let metrics = client.get_hole_metrics_snapshot();
        let hole_hit_total = js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_hit_total"))
            .expect("read hole_hit_total")
            .as_f64();
        let history_fetch_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("history_fetch_total"))
                .expect("read history_fetch_total")
                .as_f64();
        let hole_close_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_close_total"))
                .expect("read hole_close_total")
                .as_f64();
        assert_eq!(hole_hit_total, Some(1.0));
        assert_eq!(history_fetch_total, Some(1.0));
        assert_eq!(hole_close_total, Some(1.0));
        clear_test_history_runtime();
    }

    #[wasm_bindgen_test(async)]
    async fn get_local_dialogs_page_reads_core_dialog_api() {
        let app_id = 2026;
        let current_user_id = 1001;
        let peer_user_id = 9101;
        let top_position = (1_i64 << 53) + 11;
        let inbox_position = top_position - 2;
        let outbox_position = top_position - 1;
        let (_rpc, storage) =
            install_test_history_runtime_with_app_id(app_id, current_user_id, peer_user_id).await;
        storage
            .upsert_dialog(&LocalDialog {
                app_id,
                peer_type: CORE_PEER_TYPE_CHAT,
                peer_id: 7701,
                top_message: top_position,
                read_inbox_max: inbox_position,
                read_outbox_max: outbox_position,
                unread_count: 3,
                unread_mentions: 1,
                unread_reactions: 0,
                pts: 12,
                folder_id: 0,
                ttl_period: None,
                has_draft: true,
                pinned_order: 50,
                is_pinned: true,
                is_unread_mark: true,
                notify_mute_until: Some(1_700_200_000),
                notify_settings: None,
                updated_at: 1_700_100_100,
            })
            .await
            .expect("seed pinned chat dialog");

        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let mut client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        bind_test_runtime_to_client(&client).await;
        let second = MessagingClient::new("https://api.example.com".to_string(), &auth);
        install_test_history_runtime_with_app_id(app_id + 1, current_user_id + 1, peer_user_id + 1)
            .await;
        bind_test_runtime_to_client(&second).await;
        let page_value = JsFuture::from(client.get_local_dialogs_page(0, 1, 0))
            .await
            .expect("local dialog page should resolve");
        let next_offset = js_sys::Reflect::get(&page_value, &JsValue::from_str("next_offset"))
            .expect("read next_offset")
            .as_f64()
            .expect("the continuation must be a JavaScript number");
        assert_eq!(next_offset, 1.0);
        for (field, expected) in [("limit", 1.0), ("offset", 0.0)] {
            assert_eq!(
                js_sys::Reflect::get(&page_value, &JsValue::from_str(field)).unwrap().as_f64(),
                Some(expected)
            );
        }
        let next_page = JsFuture::from(client.get_local_dialogs_page(0, 1, next_offset as u32))
            .await
            .expect("the continuation must work with the same public method");
        let next_dialogs = js_sys::Array::from(
            &js_sys::Reflect::get(&next_page, &JsValue::from_str("dialogs")).unwrap(),
        );
        assert_eq!(next_dialogs.length(), 1);
        assert_eq!(
            js_i64_bigint(
                &js_sys::Reflect::get(&next_dialogs.get(0), &JsValue::from_str("peer_id")).unwrap()
            ),
            Some(peer_user_id)
        );
        let dialogs = js_sys::Array::from(
            &js_sys::Reflect::get(&page_value, &JsValue::from_str("dialogs"))
                .expect("read dialogs"),
        );
        assert_eq!(dialogs.length(), 1);
        let first = dialogs.get(0);
        assert_eq!(
            js_sys::Reflect::get(&first, &JsValue::from_str("peer_type_name"))
                .expect("read peer_type_name")
                .as_string()
                .as_deref(),
            Some("chat")
        );
        assert_eq!(
            js_i64_bigint(
                &js_sys::Reflect::get(&first, &JsValue::from_str("peer_id"))
                    .expect("read peer_id")
            ),
            Some(7701)
        );
        assert_eq!(
            js_sys::Reflect::get(&first, &JsValue::from_str("unread_count"))
                .expect("read unread_count")
                .as_f64(),
            Some(3.0)
        );
        assert_eq!(
            js_sys::Reflect::get(&first, &JsValue::from_str("has_draft"))
                .expect("read has_draft")
                .as_bool(),
            Some(true)
        );

        let dialog_id =
            js_sys::Reflect::get(&first, &JsValue::from_str("dialog_id")).expect("read dialog_id");
        assert_eq!(
            js_sys::Reflect::get(&dialog_id, &JsValue::from_str("key"))
                .expect("read dialog key")
                .as_string()
                .as_deref(),
            Some("2026:chat:7701")
        );

        let by_peer = JsFuture::from(client.get_local_dialog(PeerId::new(PeerType::Chat, 7701, 0)))
            .await
            .expect("local dialog by peer should resolve");
        assert_eq!(
            js_i64_bigint(
                &js_sys::Reflect::get(&by_peer, &JsValue::from_str("top_message"))
                    .expect("read top_message")
            ),
            Some(top_position)
        );

        let by_id = JsFuture::from(client.get_local_dialog_by_id(DialogId::new(
            app_id,
            DialogPeerType::Chat,
            7701,
        )))
        .await
        .expect("local dialog by id should resolve");
        assert_eq!(
            js_i64_bigint(
                &js_sys::Reflect::get(&by_id, &JsValue::from_str("read_inbox_max"))
                    .expect("read read_inbox_max")
            ),
            Some(inbox_position)
        );
        assert_eq!(
            js_i64_bigint(
                &js_sys::Reflect::get(&by_id, &JsValue::from_str("read_outbox_max")).unwrap()
            ),
            Some(outbox_position)
        );
        let local = storage
            .get_dialog(CORE_PEER_TYPE_CHAT, 7701)
            .await
            .unwrap()
            .unwrap();
        let update = SdkUpdate::DialogUpdated { dialog: local };
        let received = Rc::new(std::cell::RefCell::new(JsValue::UNDEFINED));
        let event_sink = received.clone();
        let capture = wasm_bindgen::closure::Closure::<dyn FnMut(JsValue)>::new(move |event| {
            event_sink.replace(event);
        });
        let function = capture.as_ref().unchecked_ref::<js_sys::Function>().clone();
        let shared = SharedWasmUpdateListener::new(Arc::new(Mutex::new(Some(function.clone()))));
        let generic = crate::callbacks::WasmUpdateListener::new(function);
        for listener in [&shared as &dyn mp_sdk_core::updates::UpdateListener, &generic] {
            listener.on_update(update.clone());
            let raw = js_sys::Reflect::get(&received.borrow(), &JsValue::from_str("payloadJson"))
                .unwrap()
                .as_string()
                .unwrap();
            let payload = js_sys::JSON::parse(&raw).unwrap();
            let positions = js_sys::Reflect::get(&payload, &JsValue::from_str("positions")).unwrap();
            assert!(!positions.is_undefined(), "callback JSON must include exact dialog positions");
            for (field, position) in [
                ("top_message", top_position),
                ("read_inbox_max", inbox_position),
                ("read_outbox_max", outbox_position),
            ] {
                assert_eq!(
                    js_sys::Reflect::get(&positions, &JsValue::from_str(field))
                        .unwrap()
                        .as_string()
                        .as_deref(),
                    Some(position.to_string().as_str())
                );
            }
        }
        let other_dialog = JsFuture::from(second.get_local_dialog(PeerId::new(PeerType::Chat, 7701, 0)))
            .await
            .expect("second client must query its own cache");
        assert!(other_dialog.is_null() || other_dialog.is_undefined());
        let unconfigured = MessagingClient::new("https://api.example.com".to_string(), &auth);
        expect_promise_error_kind(unconfigured.get_local_dialogs_page(0, 1, 0), "NotReady").await;
        let shared = client.duplicate();
        JsFuture::from(client.disconnect()).await.unwrap();
        expect_promise_error_kind(shared.get_local_dialogs_page(0, 1, 0), "NotReady").await;
        JsFuture::from(second.get_local_dialogs_page(0, 1, 0))
            .await
            .expect("closing the first client must leave the second cache available");

        clear_test_history_runtime();
    }

    #[wasm_bindgen_test(async)]
    async fn get_message_history_uses_explicit_app_id_partition_for_indexeddb_holes() {
        let app_id = 9;
        let current_user_id = 1003;
        let peer_user_id = 9003;
        let (rpc, storage) =
            install_test_history_runtime_with_app_id(app_id, current_user_id, peer_user_id).await;
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        bind_test_runtime_to_client(&client).await;

        let value = JsFuture::from(client.get_message_history(20, Some(peer_user_id.to_string())))
            .await
            .expect("get_message_history should resolve with explicit app partition");
        let messages = js_sys::Array::from(&value);
        assert_eq!(messages.length(), 1);

        let calls = rpc.calls_snapshot();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, ApiMethodId::ApiUpdatesGetdifference as i32);
        assert_eq!(calls[1].0, ApiMethodId::ApiMessagesGethistory as i32);

        let holes = storage
            .get_holes(CORE_PEER_TYPE_USER, peer_user_id)
            .await
            .expect("read explicit app partition holes after history fetch");
        assert!(
            holes
                .iter()
                .all(|hole| !(hole.hole_start <= 140 && hole.hole_end >= 140)),
            "explicit app_id partition hole should close through WASM scoped history"
        );
        let metrics = client.get_hole_metrics_snapshot();
        let hole_close_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_close_total"))
                .expect("read hole_close_total")
                .as_f64();
        assert_eq!(hole_close_total, Some(1.0));
        clear_test_history_runtime();
    }

    #[wasm_bindgen_test(async)]
    async fn get_message_history_applies_difference_to_core_storage_before_reading_cache() {
        let app_id = 13;
        let current_user_id = 1004;
        let peer_user_id = 9004;
        let recovered_message_id = 149;
        let (rpc, storage) = install_test_history_runtime_with_app_id_and_empty_difference(
            app_id,
            current_user_id,
            peer_user_id,
            false,
        )
        .await;
        rpc.enqueue_response(
            ApiMethodId::ApiUpdatesGetdifference as i32,
            difference_response_for_user(
                peer_user_id,
                current_user_id,
                recovered_message_id,
                "from wasm difference rpc",
            ),
        );
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        bind_test_runtime_to_client(&client).await;

        let value = JsFuture::from(client.get_message_history(1, Some(peer_user_id.to_string())))
            .await
            .expect("get_message_history should resolve from difference-applied storage");
        let messages = js_sys::Array::from(&value);
        assert_eq!(messages.length(), 1);
        let first = messages.get(0);
        let content = js_sys::Reflect::get(&first, &JsValue::from_str("content"))
            .expect("read content")
            .as_string();
        assert_eq!(content.as_deref(), Some("from wasm difference rpc"));
        let id = js_sys::Reflect::get(&first, &JsValue::from_str("id"))
            .expect("read id")
            .as_string();
        assert_eq!(id.as_deref(), Some("149"));

        let calls = rpc.calls_snapshot();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, ApiMethodId::ApiUpdatesGetdifference as i32);
        assert!(storage
            .message_exists(
                CORE_PEER_TYPE_USER,
                peer_user_id,
                i64::from(recovered_message_id)
            )
            .await
            .expect("difference message should be persisted"));
        let holes = storage
            .get_holes(CORE_PEER_TYPE_USER, peer_user_id)
            .await
            .expect("read holes after difference sync");
        assert!(
            holes.iter().all(|hole| {
                !(hole.hole_start <= i64::from(recovered_message_id)
                    && hole.hole_end >= i64::from(recovered_message_id))
            }),
            "difference message id must be removed from IndexedDB hole range"
        );
        let metrics = client.get_hole_metrics_snapshot();
        let hole_open_total = js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_open_total"))
            .expect("read hole_open_total")
            .as_f64();
        let history_fetch_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("history_fetch_total"))
                .expect("read history_fetch_total")
                .as_f64();
        let hole_close_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_close_total"))
                .expect("read hole_close_total")
                .as_f64();
        assert_eq!(hole_open_total, Some(0.0));
        assert_eq!(history_fetch_total, Some(0.0));
        assert_eq!(hole_close_total, Some(1.0));
        clear_test_history_runtime();
    }

    #[wasm_bindgen_test(async)]
    async fn get_message_history_opens_hole_before_difference_on_empty_indexeddb_profile() {
        let app_id = 14;
        let current_user_id = 1005;
        let peer_user_id = 9005;
        let recovered_message_id = 151;
        let (rpc, storage) = install_test_history_runtime_with_app_id_and_seeded_dialog(
            app_id,
            current_user_id,
            peer_user_id,
            false,
            false,
        )
        .await;
        rpc.enqueue_response(
            ApiMethodId::ApiUpdatesGetdifference as i32,
            difference_response_for_user(
                peer_user_id,
                current_user_id,
                recovered_message_id,
                "from empty profile difference",
            ),
        );
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        bind_test_runtime_to_client(&client).await;

        let value = JsFuture::from(client.get_message_history(20, Some(peer_user_id.to_string())))
            .await
            .expect("get_message_history should resolve from empty profile difference");
        let messages = js_sys::Array::from(&value);
        assert_eq!(messages.length(), 1);
        let first = messages.get(0);
        let content = js_sys::Reflect::get(&first, &JsValue::from_str("content"))
            .expect("read content")
            .as_string();
        assert_eq!(content.as_deref(), Some("from empty profile difference"));

        let calls = rpc.calls_snapshot();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, ApiMethodId::ApiUpdatesGetdifference as i32);
        assert!(storage
            .message_exists(
                CORE_PEER_TYPE_USER,
                peer_user_id,
                i64::from(recovered_message_id)
            )
            .await
            .expect("difference message should be persisted"));
        let holes = storage
            .get_holes(CORE_PEER_TYPE_USER, peer_user_id)
            .await
            .expect("read holes after empty profile difference sync");
        assert!(
            holes.iter().all(|hole| {
                !(hole.hole_start <= i64::from(recovered_message_id)
                    && hole.hole_end >= i64::from(recovered_message_id))
            }),
            "difference message id must close the opened empty-profile hole range"
        );
        let metrics = client.get_hole_metrics_snapshot();
        let hole_open_total = js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_open_total"))
            .expect("read hole_open_total")
            .as_f64();
        let hole_close_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("hole_close_total"))
                .expect("read hole_close_total")
                .as_f64();
        let history_fetch_total =
            js_sys::Reflect::get(&metrics, &JsValue::from_str("history_fetch_total"))
                .expect("read history_fetch_total")
                .as_f64();
        assert_eq!(hole_open_total, Some(1.0));
        assert_eq!(hole_close_total, Some(1.0));
        assert_eq!(history_fetch_total, Some(0.0));
        clear_test_history_runtime();
    }

    #[wasm_bindgen_test(async)]
    async fn concurrent_get_message_history_dedupes_same_indexeddb_hole_fetch() {
        let current_user_id = 1002;
        let peer_user_id = 9002;
        let (rpc, storage) = install_test_history_runtime(current_user_id, peer_user_id).await;
        let response_gate = Arc::new(Notify::new());
        rpc.block_next_response_until(response_gate.clone());
        let auth = crate::auth::AuthManager::new("https://api.example.com".to_string());
        let client = MessagingClient::new("https://api.example.com".to_string(), &auth);
        bind_test_runtime_to_client(&client).await;

        let first = JsFuture::from(client.get_message_history(20, Some(peer_user_id.to_string())));
        let second = JsFuture::from(client.get_message_history(20, Some(peer_user_id.to_string())));
        let third = JsFuture::from(client.get_message_history(20, Some(peer_user_id.to_string())));
        let releaser = {
            let rpc = rpc.clone();
            let response_gate = response_gate.clone();
            async move {
                // Bounded wait: if no RPC is ever issued (for example the client is
                // not bound to a runtime), fail with a message instead of spinning
                // the browser task queue until the webdriver times out.
                let mut yields = 0u32;
                while rpc.call_count() == 0 {
                    yields += 1;
                    assert!(
                        yields <= 10_000,
                        "get_message_history never issued an RPC (runtime not bound?)"
                    );
                    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(
                        &JsValue::UNDEFINED,
                    ))
                    .await
                    .expect("yield to browser task queue");
                }
                wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                    .await
                    .expect("yield after first rpc");
                assert_eq!(
                    rpc.call_count(),
                    1,
                    "same in-flight WASM history hole should share one messages.getHistory RPC"
                );
                response_gate.notify_waiters();
            }
        };

        let (first, second, third, _) = futures::join!(first, second, third, releaser);
        for value in [first, second, third] {
            let value = value.expect("get_message_history should resolve");
            let messages = js_sys::Array::from(&value);
            assert_eq!(messages.length(), 1);
            let first = messages.get(0);
            let content = js_sys::Reflect::get(&first, &JsValue::from_str("content"))
                .expect("read content")
                .as_string();
            assert_eq!(content.as_deref(), Some("from wasm history rpc"));
        }

        let calls = rpc.calls_snapshot();
        let history_calls = calls
            .iter()
            .filter(|(method_id, _)| *method_id == ApiMethodId::ApiMessagesGethistory as i32)
            .collect::<Vec<_>>();
        assert_eq!(history_calls.len(), 1);

        let holes = storage
            .get_holes(CORE_PEER_TYPE_USER, peer_user_id)
            .await
            .expect("read holes after deduped history fetch");
        assert!(
            holes
                .iter()
                .all(|hole| !(hole.hole_start <= 140 && hole.hole_end >= 140)),
            "deduped history message id must be removed from IndexedDB hole range"
        );
        clear_test_history_runtime();
    }

    #[test]
    fn test_collect_private_messages_from_short_chat_update_includes_peer_meta() {
        use im_protocol::protocol::{uk_updates, UkUpdates, UpdateShortChatMessageCtor};

        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortChatMessage(
                UpdateShortChatMessageCtor {
                    out: Some(false),
                    mentioned: Some(false),
                    media_unread: Some(false),
                    silent: Some(false),
                    id: 9003,
                    from_id: 1001,
                    chat_id: 77,
                    message: "group message".to_string(),
                    pts: 2,
                    pts_count: 1,
                    date: 1_710_000_000,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: vec![],
                    ttl_period: None,
                },
            )),
        };

        let messages = collect_private_messages_from_uk_updates(&updates, 1);
        assert_eq!(messages.len(), 1);
        let message = &messages[0];
        assert_eq!(message.id(), "9003");
        assert_eq!(message.content(), "group message");
        assert_eq!(message.peer_type.as_deref(), Some("chat"));
        assert_eq!(message.peer_id.as_deref(), Some("77"));
    }

    fn sample_core_local_message(
        peer_type: i32,
        peer_id: i64,
        message_id: i64,
        from_id: i64,
        is_outgoing: bool,
        text: &str,
    ) -> LocalMessage {
        LocalMessage {
            app_id: 7,
            message_id,
            peer_type,
            peer_id,
            from_id_type: CORE_PEER_TYPE_USER,
            from_id,
            date: 1_710_000_000,
            message_text: Some(text.to_string()),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period: None,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: None,
            created_at: 1_710_000_000,
        }
    }

    #[test]
    fn test_local_message_to_wasm_message_preserves_peer_meta() {
        let incoming_user = local_message_to_wasm_message(
            sample_core_local_message(
                CORE_PEER_TYPE_USER,
                9001,
                41,
                9001,
                false,
                "hello from peer",
            ),
            100,
        );
        assert_eq!(incoming_user.id(), "41");
        assert_eq!(incoming_user.sender(), "9001");
        assert_eq!(incoming_user.recipient(), "100");
        assert_eq!(incoming_user.peer_type.as_deref(), Some("user"));
        assert_eq!(incoming_user.peer_id.as_deref(), Some("9001"));

        let chat_message = local_message_to_wasm_message(
            sample_core_local_message(CORE_PEER_TYPE_CHAT, 77, 42, 9002, false, "group hello"),
            100,
        );
        assert_eq!(chat_message.sender(), "9002");
        assert_eq!(chat_message.recipient(), "77");
        assert_eq!(chat_message.peer_type.as_deref(), Some("chat"));
        assert_eq!(chat_message.peer_id.as_deref(), Some("77"));
    }

    #[test]
    fn test_collect_plain_private_messages_from_difference_reads_new_messages() {
        use im_protocol::protocol::{
            peer, uk_message, updates_difference, MessageCtor, Peer, PeerChatCtor, UkMessage,
            UpdatesDifference, UpdatesDifferenceCtor,
        };

        let difference = UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    new_messages: vec![UkMessage {
                        kind: Some(uk_message::Kind::Message(MessageCtor {
                            id: 5001,
                            peer_id: Some(Peer {
                                kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                    chat_id: 99,
                                    app_id: None,
                                })),
                            }),
                            from_id: Some(Peer {
                                kind: Some(peer::Kind::PeerUser(
                                    im_protocol::protocol::PeerUserCtor {
                                        user_id: 2001,
                                        app_id: None,
                                    },
                                )),
                            }),
                            date: 1_700_000_001,
                            message: "from difference new_messages".to_string(),
                            ..Default::default()
                        })),
                    }],
                    new_encrypted_messages: vec![],
                    other_updates: vec![],
                    chats: vec![],
                    users: vec![],
                    state: None,
                    ..Default::default()
                },
            )),
        };

        let recovered = collect_plain_private_messages_from_difference(&difference, 1001);
        assert_eq!(recovered.len(), 1);
        let message = &recovered[0];
        assert_eq!(message.id(), "5001");
        assert_eq!(message.content(), "from difference new_messages");
        assert_eq!(message.sender(), "2001");
        assert_eq!(message.recipient(), "99");
        assert_eq!(message.peer_type.as_deref(), Some("chat"));
        assert_eq!(message.peer_id.as_deref(), Some("99"));
    }
}
