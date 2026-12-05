//! Acceptance through the production Wire2 gateway, PostgreSQL and the Rust SDK store.

use super::welcome_acceptance::{issue_test_login, start_socket_server};
use super::{pg_test_db, Base, OTHER_SENDER, RECIPIENT, SENDER};
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::PgConnection;
use im_protocol::client::{ClientConfig, WireClientConfig};
use im_protocol::protocol::{
    geo_point, input_dialog_peer, input_peer, message_content, message_envelope, message_media,
    messages_affected_messages, qts_entry, uk_update, uk_updates, ApiMethodId, ConversationKind,
    ConversationRef, DeviceUpdate, DialogPinnedState, GeoPoint, GeoPointCtor, InputDialogPeer,
    InputDialogPeerCtor, InputPeer, InputPeerUserCtor, MediaContent, MediaType, MessageAnnotations,
    MessageContent, MessageEnvelope, MessageKey, MessageMedia, MessageRelation,
    MessagesAckInboxRequest, MessagesAffectedMessagesCtor, MessagesGetDialogsRequest,
    MessagesGetHistoryRequest, MessagesGetHistoryResponse, MessagesGetPeerDialogsRequest,
    MessagesReadHistoryRequest, MessagesReorderPinnedDialogsRequest,
    MessagesReorderPinnedDialogsResponse, MessagesSendRequest, MessagesToggleDialogPinRequest,
    MessagesToggleDialogPinResponse, PinnedOrderState, QtsEntry, RelationKind, ReplyQuote,
    TextContent, UkUpdate, UkUpdates, UpdateQtsCtor, UpdatesCtor, UpdatesGetStateResponse,
};
use im_protocol::server::{InMemoryServerStorage, MessageServer};
use im_protocol::wire2::{self, control::MESSAGE_ENVELOPE_V2, PinnedServerKey};
use mp_sdk_core::errors::SdkError;
use mp_sdk_core::group_channel_session::{
    AccountSession, ProtocolClientRpcTransport, SessionRpcTransport,
};
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::sdk_api::SdkApi;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::native_storage::RusqliteUpdatesStorage;
use mp_sdk_core::updates::{SdkUpdate, UpdateListener, UpdatesConfig, UpdatesStorage};
use mp_server::messaging::{
    gateway::{rate_limiter::RateLimitConfig, GatewayAuditLogger, MethodRegistry, RateLimiter},
    message_ops_handlers::{
        MessagesGetDialogsHandler, MessagesGetHistoryHandler, MessagesGetPeerDialogsHandler,
        MessagesReadHistoryHandler, MessagesReorderPinnedDialogsHandler,
        MessagesToggleDialogPinHandler,
    },
    messages_stub_handlers::register_messages_with_envelope_runtime,
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    protocol_storage::SharedServerStorage,
    push_bridge::ConnectionManagerPushBridge,
    updates_handlers::{UpdatesGetDifferenceHandler, UpdatesGetStateHandler},
    wire2_auth::Wire2EnvelopeHost,
};
use mp_server::monitoring::SystemMetrics;
use mp_server::repository::diesel_impl::{
    DieselAuthRefreshSessionRepository, DieselChannelParticipantRepository,
    DieselChannelRepository, DieselChatParticipantRepository, DieselChatRepository,
    DieselContactRepository, DieselMessageRepository, DieselTenantAppMappingRepository,
};
use mp_server::repository::{AuthSessionScope, DatabaseManager};
use mp_server::services::auth::AuthService;
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::types::{PushNotification, UpdatePartitionKey};
use prost::Message;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, RwLock};
use tokio::time::timeout;
use uuid::Uuid;

const ENVELOPE_APP_REF: &str = "app_envelope_acceptance";

/// Holds the SDK's authenticated main connection and the API using its receive loop.
struct ConnectedSdk {
    runtime: ProtocolClientRuntime,
    rpc: Arc<ProtocolClientRpcTransport>,
    api: SdkApi,
    store: Arc<RusqliteUpdatesStorage>,
}

/// Can omit one recipient PTS from WebSocket delivery after the event has been persisted.
struct AcceptancePushDelivery {
    bridge: ConnectionManagerPushBridge,
    omit_recipient_pts: AtomicI64,
    #[cfg(feature = "redis-cache")]
    omitted_notification: std::sync::Mutex<Option<PushNotification>>,
}

impl PushDeliveryBridge for AcceptancePushDelivery {
    /// Skips the selected recipient update once and delegates every other notification.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        if notification.user_id == RECIPIENT
            && notification.update_message.as_ref().is_some_and(|message| {
                message.pts > 0
                    && self
                        .omit_recipient_pts
                        .compare_exchange(message.pts, 0, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
            })
        {
            #[cfg(feature = "redis-cache")]
            {
                *self.omitted_notification.lock().unwrap() = Some(notification.clone());
            }
            return Ok(());
        }
        self.bridge.deliver_push(notification)
    }
}

/// Builds the Wire2 offer used by the SDK during enrollment and reconnection.
fn wire_offer(
    pinned: PinnedServerKey,
    app_ref: &str,
    private_key: [u8; 32],
    token: String,
) -> WireClientConfig {
    let mut wire = WireClientConfig::new(pinned, app_ref);
    wire.static_private_key = Some(private_key);
    wire.access_token = Some(token);
    wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
    wire
}

/// Opens the SDK transport so the caller can assert the outcome of authentication.
async fn open_wire_runtime(
    address: &str,
    app_id: i64,
    wire: WireClientConfig,
) -> ProtocolClientRuntime {
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: address.into(),
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        ClientConfig {
            wire: Some(wire),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    runtime.set_app_id(app_id).unwrap();
    runtime
}

/// Connects with a server-side persisted authorization and opens the SDK device store.
async fn connect_sdk(
    address: &str,
    pinned: PinnedServerKey,
    scope: &AuthSessionScope,
    private_key: [u8; 32],
    token: String,
    path: &Path,
) -> ConnectedSdk {
    let wire = wire_offer(pinned, ENVELOPE_APP_REF, private_key, token);
    let runtime = open_wire_runtime(address, scope.app_id, wire).await;
    runtime.client().start().await.unwrap();
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    assert!(rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2));
    let store = Arc::new(
        RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), scope.app_id).unwrap(),
    );
    let api = SdkApi::with_updates_runtime(
        store.clone(),
        rpc.clone(),
        &UpdatesConfig {
            current_user_id: Some(scope.user_id),
            ..Default::default()
        },
    )
    .with_app_id(scope.app_id);
    runtime.start_receive_loop();
    ConnectedSdk {
        runtime,
        rpc,
        api,
        store,
    }
}

/// Reads the same RPC through the legacy projection after completing the Noise handshake.
async fn expect_legacy_state(address: &str, app_id: i64, wire: WireClientConfig) {
    let runtime = open_wire_runtime(address, app_id, wire).await;
    runtime.client().start().await.unwrap();
    let rpc = ProtocolClientRpcTransport::from_runtime(&runtime);
    assert!(!rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2));
    runtime.start_receive_loop();
    let response = rpc
        .call_with_response(ApiMethodId::ApiUpdatesGetstate as i32, Vec::new())
        .await
        .unwrap();
    let response = UpdatesGetStateResponse::decode(response.as_slice()).unwrap();
    assert!(response.result.is_some() && response.sync_state.is_none());
    let error = AccountSession::from_runtime(RECIPIENT, &runtime)
        .messages_send(MessagesSendRequest::default())
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Config(_),
            ..
        }
    ));
    let error = AccountSession::from_runtime(RECIPIENT, &runtime)
        .messages_read_history(private_read_request(1))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Config(_),
            ..
        }
    ));
    runtime.disconnect().await.unwrap();
}

#[derive(Default)]
struct ReceivedMessage(Notify);

impl UpdateListener for ReceivedMessage {
    /// Observes the SDK message after it is committed and can be queried from SQLite.
    fn on_update(&self, update: SdkUpdate) {
        if matches!(update, SdkUpdate::NewMessage { .. }) {
            self.0.notify_one();
        }
    }
}

/// Sends one text envelope through the authenticated SDK transport and returns its assigned sequence.
async fn send_text(sdk: &ConnectedSdk, random_id: i64, text: &str, noforwards: bool) -> i64 {
    send_content(
        sdk,
        random_id,
        MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: text.into(),
                ..Default::default()
            })),
            noforwards,
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap()
}

/// Sends canonical PLAIN content and its optional relation through the authenticated runtime.
async fn send_content(
    sdk: &ConnectedSdk,
    random_id: i64,
    content: MessageContent,
    relation: Option<MessageRelation>,
) -> Result<i64, SdkError> {
    let response = AccountSession::from_runtime(SENDER, &sdk.runtime)
        .messages_send(MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: SENDER,
                    user_hi: RECIPIENT,
                    ..Default::default()
                }),
                random_id,
                relation,
                payload: Some(message_envelope::Payload::Plain(content)),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await?;
    let [result] = response.results.as_slice() else {
        panic!("expected one result from messages.send");
    };
    Ok(result.key.as_ref().unwrap().conv_seq)
}

/// Builds a PLAIN request on the fixture's canonical conversation.
fn private_read_request(position: i64) -> MessagesReadHistoryRequest {
    MessagesReadHistoryRequest {
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: SENDER,
            user_hi: RECIPIENT,
            ..Default::default()
        }),
        max_conv_seq: position,
        ..Default::default()
    }
}

/// Exercises the canonical read RPC through the public account session.
async fn read_private_history(
    sdk: &ConnectedSdk,
    position: i64,
) -> Result<MessagesAffectedMessagesCtor, SdkError> {
    let response = AccountSession::from_runtime(RECIPIENT, &sdk.runtime)
        .messages_read_history(private_read_request(position))
        .await?;
    let Some(messages_affected_messages::Kind::MessagesAffectedMessages(receipt)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("messages.readHistory returned no receipt");
    };
    Ok(receipt)
}

/// Waits for a committed receipt in the SDK's public local dialog view.
async fn expect_private_read(sdk: &ConnectedSdk, peer: i64, seq: i64, outbox: bool) -> i32 {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(dialog) = sdk.api.get_dialog(1, peer).await.unwrap() {
                let read = if outbox {
                    dialog.read_outbox_max
                } else {
                    dialog.read_inbox_max
                };
                if read == seq {
                    return dialog.unread_count;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected the canonical read position in the SDK dialog")
}

/// Drives the real diff and ACK handlers from the SDK and verifies device-scoped deletion.
async fn check_wire2_inbox_confirmation(
    fixture: &Base,
    sdk: &ConnectedSdk,
    scope: &AuthSessionScope,
    message_server: &RwLock<MessageServer<SharedServerStorage>>,
) {
    let AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id,
        ..
    } = *scope;
    let head = (1_i64 << 53) + 64;
    let other_device = if device_id == 1 { 2 } else { 1 };
    fixture.exec(&format!(
        "INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts)
         VALUES ('{tenant_id}', {app_id}, {user_id}, {device_id}, {head}),
                ('{tenant_id}', {app_id}, {user_id}, {other_device}, 1);
         WITH payload AS (
             INSERT INTO ab_im.im_qts_payloads
                 (tenant_id, app_id, kind, sender_user_id, event_type, body, date_ms, expires_at)
             VALUES ('{tenant_id}', {app_id}, 4, 0, 'device.future', decode('0102', 'hex'),
                     1730000000000, now() + interval '1 day')
             RETURNING payload_id
         )
         INSERT INTO ab_im.im_qts_entries
             (tenant_id, app_id, user_id, device_id, qts, kind, payload_id, date_ms, expires_at)
         SELECT '{tenant_id}'::uuid, {app_id}, {user_id}, {device_id}, qts, 4, payload_id,
                1730000000000, now() + interval '1 day'
         FROM payload CROSS JOIN generate_series({head} - 9, {head}) AS series(qts)
         UNION ALL
         SELECT '{tenant_id}'::uuid, {app_id}, {user_id}, {other_device}, 1, 4, payload_id,
                1730000000000, now() + interval '1 day'
         FROM payload"
    ));
    sdk.api.trigger_updates_sync_once().await.unwrap();
    let local_scope = sdk.rpc.envelope_sync_scope().unwrap();
    assert_eq!(
        sdk.store
            .get_envelope_acked_qts(&local_scope)
            .await
            .unwrap(),
        Some(head)
    );
    assert_eq!(
        fixture.count(&format!(
            "SELECT acked_qts AS n FROM ab_im.im_device_qts WHERE tenant_id = '{tenant_id}'
         AND app_id = {app_id} AND user_id = {user_id} AND device_id = {device_id}"
        )),
        head
    );
    assert_eq!(
        fixture.count(&format!(
            "SELECT count(*) AS n FROM ab_im.im_qts_entries WHERE tenant_id = '{tenant_id}'
         AND app_id = {app_id} AND user_id = {user_id} AND device_id = {device_id}"
        )),
        0
    );
    assert_eq!(
        fixture.count(&format!(
            "SELECT count(*) AS n FROM ab_im.im_qts_entries WHERE tenant_id = '{tenant_id}'
         AND app_id = {app_id} AND user_id = {user_id} AND device_id = {other_device}"
        )),
        1
    );

    // A quiet device's next difference has two entries and needs no further network wakeup.
    let add_entries = |last, next| {
        fixture.exec(&format!(
            "UPDATE ab_im.im_device_qts SET last_qts = {next}
             WHERE tenant_id = '{tenant_id}' AND app_id = {app_id}
               AND user_id = {user_id} AND device_id = {device_id};
             INSERT INTO ab_im.im_qts_entries
                 (tenant_id, app_id, user_id, device_id, qts, kind, payload_id, date_ms, expires_at)
             SELECT e.tenant_id, e.app_id, e.user_id, {device_id}, qts_range.qts,
                    e.kind, e.payload_id, e.date_ms, e.expires_at
             FROM ab_im.im_qts_entries AS e
             CROSS JOIN generate_series({last} + 1, {next}) AS qts_range(qts)
             WHERE e.tenant_id = '{tenant_id}' AND e.app_id = {app_id}
               AND e.user_id = {user_id} AND e.device_id = {other_device}"
        ));
    };
    let next_head = head + 2;
    add_entries(head, next_head);
    sdk.api.trigger_updates_sync_once().await.unwrap();
    expect_local_inbox_confirmation(sdk, next_head).await;
    assert_eq!(
        fixture.count(&format!(
            "SELECT acked_qts AS n FROM ab_im.im_device_qts WHERE tenant_id = '{tenant_id}'
         AND app_id = {app_id} AND user_id = {user_id} AND device_id = {device_id}"
        )),
        next_head
    );

    // The next receipt succeeds after a device PUSH without a diff or inbox read on this link.
    let push_qts = next_head + 1;
    add_entries(next_head, push_qts);
    let method = ApiMethodId::ApiMessagesAckInbox as i32;
    let acknowledgment = MessagesAckInboxRequest { max_qts: push_qts }.encode_to_vec();
    let premature = sdk
        .rpc
        .call_with_response(method, acknowledgment)
        .await
        .unwrap_err();
    assert!(
        matches!(premature, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, message }, .. } if message.ends_with("QTS_ACK_BEYOND_DELIVERED"))
    );
    push_device_update(message_server, scope, push_qts).await;
    expect_local_inbox_confirmation(sdk, push_qts).await;
    let before_gap = sdk
        .store
        .get_envelope_sync_state(&local_scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before_gap.qts, push_qts);

    // A missing position in the live queue is covered by the real inbox read.
    let gap_head = push_qts + 2;
    add_entries(push_qts + 1, gap_head);
    push_device_update(message_server, scope, gap_head).await;
    expect_local_inbox_confirmation(sdk, gap_head).await;
    let after_gap = sdk
        .store
        .get_envelope_sync_state(&local_scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after_gap.pts, after_gap.seq, after_gap.qts),
        (before_gap.pts, before_gap.seq, gap_head)
    );
    assert_eq!(
        fixture.count(&format!(
            "SELECT acked_qts AS n FROM ab_im.im_device_qts WHERE tenant_id = '{tenant_id}'
         AND app_id = {app_id} AND user_id = {user_id} AND device_id = {device_id}"
        )),
        gap_head
    );

    // The three pushes close their gap locally within the default hold interval.
    let reordered_head = gap_head + 3;
    add_entries(gap_head, reordered_head);
    for qts in [reordered_head, gap_head + 1, gap_head + 2] {
        push_device_update(message_server, scope, qts).await;
    }
    timeout(Duration::from_secs(1), async {
        loop {
            if sdk
                .store
                .get_envelope_sync_state(&local_scope)
                .await
                .unwrap()
                .unwrap()
                .qts
                == reordered_head
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("the held QTS must apply before a device inbox read is eligible");
    expect_local_inbox_confirmation(sdk, reordered_head).await;
}

/// Sends a persisted device entry through the production Wire2 routing path.
async fn push_device_update(
    message_server: &RwLock<MessageServer<SharedServerStorage>>,
    scope: &AuthSessionScope,
    qts: i64,
) {
    let push = UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![UkUpdate {
                kind: Some(uk_update::Kind::UpdateQts(UpdateQtsCtor {
                    entry: Some(QtsEntry {
                        qts,
                        date_ms: 1730000000000,
                        kind: Some(qts_entry::Kind::DeviceUpdate(DeviceUpdate {
                            r#type: "device.future".into(),
                            data: vec![1, 2],
                        })),
                    }),
                })),
            }],
            ..Default::default()
        })),
    };
    message_server
        .read()
        .await
        .send_update_to_device_for_app_with_msg_id(
            scope.user_id,
            scope.app_id,
            scope.device_id,
            push,
        )
        .await
        .unwrap();
}

/// Waits for the SDK to persist the server's confirmation in the current device store.
async fn expect_local_inbox_confirmation(sdk: &ConnectedSdk, qts: i64) {
    let scope = sdk.rpc.envelope_sync_scope().unwrap();
    timeout(Duration::from_secs(12), async {
        loop {
            if sdk.store.get_envelope_acked_qts(&scope).await.unwrap() == Some(qts) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the default five-second interval confirms a quiet device");
}

/// Reads server-owned reply metadata from the same stored message in both snapshot APIs.
async fn check_reply_annotation_snapshot(
    fixture: &Base,
    account: &AccountSession,
    scope: &AuthSessionScope,
    sequence: i64,
) {
    let tracked = sequence + 1;
    fixture.exec(&format!(
        "UPDATE ab_im.im_messages SET reply_count = 2, as_of_conv_seq = {tracked}
          WHERE tenant_id = '{}' AND app_id = {} AND conversation_id = 'dm:{SENDER}:{RECIPIENT}'
            AND conv_seq = {sequence}",
        scope.tenant_id, scope.app_id,
    ));
    let expected = MessageAnnotations {
        reply_count: 2,
        as_of_conv_seq: tracked,
        ..Default::default()
    };
    let history = account
        .messages_get_history(MessagesGetHistoryRequest {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: SENDER,
                user_hi: RECIPIENT,
                ..Default::default()
            }),
            limit: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(history.messages.len(), 2);
    assert_eq!(history.messages[0].key.as_ref().unwrap().conv_seq, sequence);
    assert_eq!(history.messages[0].annotations.as_ref(), Some(&expected));
    assert!(history.messages[1].annotations.is_none());
    let dialogs = account
        .messages_get_dialogs(MessagesGetDialogsRequest {
            limit: 20,
            ..Default::default()
        })
        .await
        .unwrap();
    let message = dialogs
        .items
        .iter()
        .find(|dialog| dialog.top_conv_seq == sequence)
        .and_then(|dialog| dialog.top_message.as_ref())
        .expect("the top location must appear in the dialog snapshot");
    assert_eq!(message.annotations.as_ref(), Some(&expected));
}

/// Waits for the gateway's asynchronous write for this authenticated device.
async fn expect_device_presence(fixture: &Base, scope: &AuthSessionScope, presence: &str) {
    let query = format!(
        "SELECT count(*) AS n FROM ab_im.admin_user_devices
         WHERE tenant_id = '{}' AND app_id = {} AND user_id = {} AND device_id = {}
           AND status = 'active' AND capabilities::jsonb->>'lifecycle_status' = '{}'",
        scope.tenant_id, scope.app_id, scope.user_id, scope.device_id, presence,
    );
    timeout(Duration::from_secs(4), async {
        while fixture.count(&query) != 1 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected device presence {presence} in PostgreSQL"));
}

/// Checks history against the same wide positions already observed in PUSH and difference.
async fn check_canonical_history(
    fresh: &ConnectedSdk,
    sender: &ConnectedSdk,
    online_seq: i64,
    offline_seq: i64,
) {
    let account = AccountSession::from_runtime(RECIPIENT, &fresh.runtime);
    let conversation = Some(ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: SENDER,
        user_hi: RECIPIENT,
        ..Default::default()
    });
    let history_request = MessagesGetHistoryRequest {
        conversation: conversation.clone(),
        before_conv_seq: offline_seq,
        limit: 1,
        ..Default::default()
    };
    let gate = account
        .messages_get_history(history_request.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(gate, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 428, ref message }, .. } if message.ends_with("SYNC_BASELINE_REQUIRED"))
    );
    fresh.api.trigger_updates_sync_once().await.unwrap();
    let history_result = fresh
        .rpc
        .call_with_response(
            ApiMethodId::ApiMessagesGethistory as i32,
            history_request.encode_to_vec(),
        )
        .await;
    assert!(
        history_result.is_ok(),
        "canonical history must accept the full-width conversation cursor: {history_result:?}"
    );
    let history = MessagesGetHistoryResponse::decode(history_result.unwrap().as_slice()).unwrap();
    assert_eq!(history.top_conv_seq, offline_seq);
    assert!(history.result.is_none());
    let [older] = history.messages.as_slice() else {
        panic!("expected exactly the older canonical message")
    };
    assert_eq!(older.key.as_ref().unwrap().conv_seq, online_seq);
    assert!(!older.out);
    assert_eq!(
        fresh
            .api
            .get_envelope_history(history_request.clone())
            .await
            .unwrap(),
        history
    );

    let positions = |page: &MessagesGetHistoryResponse| {
        page.messages
            .iter()
            .map(|message| message.key.as_ref().unwrap().conv_seq)
            .collect::<Vec<_>>()
    };
    for (before, after, around, limit, expected) in [
        (0, 0, 0, 0, vec![offline_seq, online_seq]),
        (0, online_seq, 0, 1, vec![offline_seq]),
        (0, 0, online_seq, 2, vec![offline_seq, online_seq]),
        (online_seq, 0, 0, 1, vec![]),
        (0, i64::MAX, 0, 1, vec![]),
    ] {
        let page = fresh
            .api
            .get_envelope_history(MessagesGetHistoryRequest {
                conversation: conversation.clone(),
                before_conv_seq: before,
                after_conv_seq: after,
                around_conv_seq: around,
                limit,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(positions(&page), expected);
        assert_eq!(page.top_conv_seq, offline_seq);
        assert!(page.result.is_none());
    }
    let own = AccountSession::from_runtime(SENDER, &sender.runtime)
        .messages_get_history(history_request.clone())
        .await
        .unwrap();
    assert!(own.messages[0].out);
    assert!(
        matches!(own.users[0].kind, Some(im_protocol::protocol::user::Kind::UserEmpty(ref author)) if author.id == SENDER)
    );

    let invalid = account
        .messages_get_history(MessagesGetHistoryRequest {
            after_conv_seq: online_seq,
            ..history_request.clone()
        })
        .await
        .unwrap_err();
    assert!(
        matches!(invalid, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, ref message }, .. } if message.ends_with("LIMIT_INVALID"))
    );

    let missing = account
        .messages_get_history(MessagesGetHistoryRequest {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: RECIPIENT,
                user_hi: 999_999,
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!((missing.top_conv_seq, missing.messages.len()), (0, 0));
    let foreign = AccountSession::from_runtime(SENDER, &sender.runtime)
        .messages_get_history(MessagesGetHistoryRequest {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: OTHER_SENDER,
                user_hi: RECIPIENT,
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        matches!(foreign, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 403, ref message }, .. } if message.ends_with("NOT_A_MEMBER"))
    );
}

/// Maps the fixture accounts to the same host so the real private-message policy admits them.
fn seed_sdk_dm_participants(fixture: &Base, tenant_id: Uuid, app_id: i64) {
    fixture.exec(&format!(
        "WITH participant AS (
             INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,host_app_id,host_user_id)
             SELECT m.tenant_id,'test_v2_sdk_' || u.id,'host',m.ab_app_id,u.id::text
             FROM ab_im.tenant_app_id_mappings m CROSS JOIN (VALUES ({SENDER}), ({RECIPIENT})) AS u(id)
             WHERE m.tenant_id='{tenant_id}' AND m.app_id={app_id}
             RETURNING id,tenant_id,host_user_id
         )
         INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
         SELECT id,tenant_id,host_user_id::bigint FROM participant;"
    ));
}

/// Receives one committed DM live and recovers the next after opening the same device database again.
#[actix_rt::test]
async fn should_apply_postgres_wire2_dm_push_and_offline_difference_in_the_sdk() {
    let (fixture, url) = Base::with_database_url("envelope_sdk_live");
    let tenant_id: Uuid = pg_test_db::DEFAULT_TEST_TENANT.parse().unwrap();
    let app_id = fixture.app_id;
    let initial_pts = i64::from(i32::MAX) + 10;
    let first_conv_seq = (1_i64 << 53) + 7;
    let recipient_partition = UpdatePartitionKey::User {
        app_id,
        user_id: RECIPIENT,
    }
    .to_db_key();
    fixture.exec(&format!(
        "INSERT INTO public.tenants(id,name,domain)
         VALUES ('{tenant_id}','Envelope SDK','envelope-sdk.example') ON CONFLICT DO NOTHING;"
    ));
    seed_sdk_dm_participants(&fixture, tenant_id, app_id);
    fixture.exec(&format!(
        "INSERT INTO ab_im.pts_counters (partition_key, counter_value)
         VALUES ('{recipient_partition}', {initial_pts});
         INSERT INTO ab_im.im_conversations
             (tenant_id, app_id, conversation_id, kind, user_lo, user_hi, next_conv_seq)
         VALUES ('{tenant_id}', {app_id}, 'dm:{SENDER}:{RECIPIENT}', 1,
                 {SENDER}, {RECIPIENT}, {first_conv_seq});"
    ));
    let im_pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::<PgConnection>::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
    let refresh = Arc::new(DieselAuthRefreshSessionRepository::new(
        fixture.pool.clone(),
    ));
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut protocol = ProtocolServer::new_with_storage(
        ProtocolServerConfig {
            wire2_envelope_hosts: vec![Wire2EnvelopeHost {
                app_ref: ENVELOPE_APP_REF.into(),
                app_id,
                tenant_id,
            }],
            ..Default::default()
        },
        storage,
    )
    .await
    .unwrap();
    protocol.set_auth_service(Arc::new(
        AuthService::new().with_refresh_session_repository(refresh.clone()),
    ));
    protocol.set_device_profile_pool(im_pool.clone());
    let mut db = DatabaseManager::with_diesel_pool(im_pool.clone());
    db.set_system_metrics(Arc::new(SystemMetrics::default()));
    let dialog_repo = db.dialog_repository();
    let pinned = {
        let mut server = protocol.message_server().write().await;
        let pinned = server.key_manager().pinned_key().unwrap();
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        register_messages_with_envelope_runtime(
            &mut registry,
            im_pool.clone(),
            fixture.manager.clone(),
        );
        let rpc = server.rpc_server_mut();
        for handler in registry.take_handlers() {
            rpc.register_handler(handler);
        }
        rpc.register_handler(Box::new(
            UpdatesGetStateHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        rpc.register_handler(Box::new(MessagesGetDialogsHandler::new(
            dialog_repo.clone(),
            Arc::new(DieselChatRepository::new(im_pool.clone())),
            Arc::new(DieselChannelRepository::new(im_pool.clone())),
            Arc::new(DieselChannelParticipantRepository::new(im_pool.clone())),
            Arc::new(DieselMessageRepository::new(im_pool.clone())),
            Arc::new(DieselTenantAppMappingRepository::new(im_pool.clone())),
        )));
        rpc.register_handler(Box::new(MessagesGetPeerDialogsHandler::new(
            dialog_repo.clone(),
            Arc::new(DieselChatRepository::new(im_pool.clone())),
            Arc::new(DieselChatParticipantRepository::new(im_pool.clone())),
            Arc::new(DieselChannelRepository::new(im_pool.clone())),
            Arc::new(DieselChannelParticipantRepository::new(im_pool.clone())),
            Arc::new(DieselMessageRepository::new(im_pool.clone())),
            Arc::new(DieselTenantAppMappingRepository::new(im_pool.clone())),
        )));
        rpc.register_handler(Box::new(MessagesGetHistoryHandler::new(
            Arc::new(DieselChatRepository::new(im_pool.clone())),
            Arc::new(DieselChatParticipantRepository::new(im_pool.clone())),
            Arc::new(DieselChannelRepository::new(im_pool.clone())),
            Arc::new(DieselChannelParticipantRepository::new(im_pool.clone())),
            db.message_repository(),
            Arc::new(DieselTenantAppMappingRepository::new(im_pool.clone())),
        )));
        rpc.register_handler(Box::new(MessagesToggleDialogPinHandler::new_with_manager(
            dialog_repo.clone(),
            Arc::new(DieselContactRepository::new(im_pool.clone())),
            fixture.manager.clone(),
        )));
        rpc.register_handler(Box::new(MessagesReadHistoryHandler::new_with_manager(
            dialog_repo.clone(),
            db.message_repository(),
            fixture.manager.clone(),
        )));
        rpc.register_handler(Box::new(
            MessagesReorderPinnedDialogsHandler::new_with_manager(
                dialog_repo,
                Arc::new(DieselContactRepository::new(im_pool.clone())),
                fixture.manager.clone(),
            ),
        ));
        rpc.register_handler(Box::new(
            UpdatesGetDifferenceHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        pinned
    };
    let message_server = Arc::clone(protocol.message_server());
    let bridge = Arc::new(AcceptancePushDelivery {
        bridge: ConnectionManagerPushBridge::new(Arc::clone(&message_server)),
        omit_recipient_pts: AtomicI64::new(0),
        #[cfg(feature = "redis-cache")]
        omitted_notification: std::sync::Mutex::new(None),
    });
    let consumer = fixture
        .manager
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(bridge.clone());
    let protocol = Arc::new(protocol);
    let server = start_socket_server(protocol.clone()).await;
    let address = server.url("/ws").replacen("http://", "ws://", 1);
    let make_scope = |user_id, private_key| AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id: wire2::device_id_for_static_key(&wire2::keys::x25519_public(&private_key)),
        protocol_session_id: user_id,
        auth_session_id: Uuid::now_v7(),
    };
    let sender_key = [0x61; 32];
    let recipient_key = [0x62; 32];
    let sender_scope = make_scope(SENDER, sender_key);
    let recipient_scope = make_scope(RECIPIENT, recipient_key);
    let sender_token = issue_test_login(refresh.as_ref(), &sender_scope).await;
    let recipient_token = issue_test_login(refresh.as_ref(), &recipient_scope).await;
    let other_app = app_id + 1;
    pg_test_db::bind_test_apps(&fixture.pool, &[other_app]);
    let other_scope = AuthSessionScope {
        app_id: other_app,
        auth_session_id: Uuid::now_v7(),
        ..recipient_scope.clone()
    };
    let other_token = issue_test_login(refresh.as_ref(), &other_scope).await;

    let unlisted = wire_offer(pinned, "app_unlisted", recipient_key, other_token.clone());
    expect_legacy_state(&address, other_app, unlisted).await;
    let mismatch = wire_offer(pinned, ENVELOPE_APP_REF, recipient_key, other_token);
    let mismatched = open_wire_runtime(&address, other_app, mismatch).await;
    let error = mismatched.client().start().await.unwrap_err();
    assert!(
        error.to_string().contains("CREDENTIALS_REJECTED"),
        "{error}"
    );
    mismatched.disconnect().await.unwrap();

    let mut old = wire_offer(pinned, ENVELOPE_APP_REF, sender_key, sender_token.clone());
    old.capabilities.clear();
    expect_legacy_state(&address, app_id, old).await;
    let dir = tempfile::tempdir().unwrap();
    let recipient_path = dir.path().join("recipient.sqlite");
    let sender = connect_sdk(
        &address,
        pinned,
        &sender_scope,
        sender_key,
        sender_token,
        &dir.path().join("sender.sqlite"),
    )
    .await;
    let recipient = connect_sdk(
        &address,
        pinned,
        &recipient_scope,
        recipient_key,
        recipient_token.clone(),
        &recipient_path,
    )
    .await;
    let scope = recipient.rpc.envelope_sync_scope().unwrap();
    expect_device_presence(&fixture, &recipient_scope, "online").await;
    let premature = read_private_history(&recipient, first_conv_seq)
        .await
        .unwrap_err();
    assert!(
        matches!(premature, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 428, ref message }, .. } if message.ends_with("SYNC_BASELINE_REQUIRED")),
        "{premature:?}"
    );
    sender.api.trigger_updates_sync_once().await.unwrap();
    recipient.api.trigger_updates_sync_once().await.unwrap();
    let account = AccountSession::from_runtime(SENDER, &sender.runtime);
    for envelopes in [Vec::new(), vec![MessageEnvelope::default(); 31]] {
        let error = account
            .messages_send(MessagesSendRequest {
                envelopes,
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }
    let baseline = recipient
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(baseline.pts, initial_pts);
    let invalid = read_private_history(&recipient, 0).await.unwrap_err();
    assert!(
        matches!(
            invalid,
            mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
                ..
            }
        ),
        "{invalid:?}"
    );
    let canonical_read = MessagesReadHistoryRequest {
        peer: Some(super::user_peer(SENDER)),
        max_id: 1,
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: SENDER,
            user_hi: RECIPIENT,
            ..Default::default()
        }),
        max_conv_seq: first_conv_seq,
        ..Default::default()
    };
    let error = recipient
        .rpc
        .call_with_response(
            ApiMethodId::ApiMessagesReadhistory as i32,
            canonical_read.encode_to_vec(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, ref message }, .. } if message.ends_with("POSITION_INVALID")),
        "{error:?}"
    );
    assert_eq!(fixture.count(&format!(
        "SELECT counter_value AS n FROM ab_im.pts_counters WHERE partition_key = '{recipient_partition}'"
    )), initial_pts);

    let event = Arc::new(ReceivedMessage::default());
    recipient
        .api
        .register_update_listener(event.clone())
        .unwrap();
    let online_seq = send_text(&sender, 1001, "while connected", false).await;
    assert_eq!(online_seq, first_conv_seq);
    assert!(consumer.consume_once_async(32).await > 0);
    timeout(Duration::from_secs(5), event.0.notified())
        .await
        .expect("expected live SDK delivery");
    let online = recipient
        .store
        .get_messages_backward(1, SENDER, i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(online.len(), 1);
    assert_eq!(online[0].message_id, online_seq);
    assert_eq!(online[0].message_text.as_deref(), Some("while connected"));
    assert_eq!(
        recipient
            .store
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        baseline.pts + 1
    );
    recipient.runtime.disconnect().await.unwrap();
    drop(recipient);
    expect_device_presence(&fixture, &recipient_scope, "offline").await;

    let offline_seq = send_text(&sender, 1002, "while disconnected", false).await;
    assert_eq!(offline_seq, online_seq + 1);
    assert!(consumer.consume_once_async(32).await > 0);
    let reopened = connect_sdk(
        &address,
        pinned,
        &recipient_scope,
        recipient_key,
        recipient_token,
        &recipient_path,
    )
    .await;
    assert_eq!(reopened.rpc.envelope_sync_scope(), Some(scope.clone()));
    expect_device_presence(&fixture, &recipient_scope, "online").await;
    assert!(!reopened
        .store
        .message_exists(1, SENDER, offline_seq)
        .await
        .unwrap());
    reopened.api.trigger_updates_sync_once().await.unwrap();
    reopened.api.trigger_updates_sync_once().await.unwrap();
    let messages = reopened
        .store
        .get_messages_backward(1, SENDER, i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|m| (m.message_id, m.message_text.as_deref()))
            .collect::<Vec<_>>(),
        [
            (offline_seq, Some("while disconnected")),
            (online_seq, Some("while connected")),
        ]
    );
    let dialog = reopened.store.get_dialog(1, SENDER).await.unwrap().unwrap();
    assert_eq!((dialog.top_message, dialog.unread_count), (offline_seq, 2));
    let after = reopened
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after.pts, after.seq, after.qts),
        (baseline.pts + 2, baseline.seq, baseline.qts)
    );
    let pin = MessagesToggleDialogPinRequest {
        pinned: Some(true),
        peer: Some(InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                InputDialogPeerCtor {
                    peer: Some(super::user_peer(SENDER)),
                },
            )),
        }),
    };
    let cross_app_pin = MessagesToggleDialogPinRequest {
        pinned: Some(true),
        peer: Some(InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                InputDialogPeerCtor {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id: SENDER,
                            access_hash: 0,
                            app_id: Some(app_id + 1),
                        })),
                    }),
                },
            )),
        }),
    };
    let method = ApiMethodId::ApiMessagesToggledialogpin as i32;
    let error = reopened
        .rpc
        .call_with_response(method, cross_app_pin.encode_to_vec())
        .await
        .unwrap_err();
    assert!(
        matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api {code: 403, ref message}, .. } if message == "RPC error: 403 - APP_ID_MISMATCH"),
        "{error:?}"
    );

    let result = reopened
        .rpc
        .call_with_response(method, pin.encode_to_vec())
        .await
        .unwrap();
    assert!(
        MessagesToggleDialogPinResponse::decode(result.as_slice())
            .unwrap()
            .result
    );
    let conversation = format!("dm:{SENDER}:{RECIPIENT}");
    let state_key = format!("dialog:{conversation}:pinned");
    let account = format!("tenant_id='{tenant_id}' AND app_id={app_id} AND user_id={RECIPIENT}");
    let db_pin_order = || {
        fixture.count(&format!(
            "SELECT coalesce(pinned_order, 0)::bigint AS n FROM ab_im.im_dialogs
          WHERE {account} AND conversation_id='{conversation}'"
        ))
    };
    let db_head = || {
        fixture.count(&format!(
            "SELECT seq AS n FROM ab_im.im_state_counters WHERE {account}"
        ))
    };
    let row_count = || {
        fixture.count(&format!(
        "SELECT count(*) AS n FROM ab_im.im_state_entries WHERE {account} AND entity_key='{state_key}'"
    ))
    };
    assert_eq!(
        (db_pin_order(), db_head(), row_count()),
        (1, after.seq + 1, 1)
    );
    assert!(consumer.consume_once_async(32).await > 0);
    let online_pin = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(entry) = reopened
                .store
                .get_envelope_state_entry(&scope, &state_key)
                .await
                .unwrap()
            {
                break entry;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected live SDK SEQ entry");
    assert_eq!(
        (online_pin.seq, online_pin.rev, online_pin.removed),
        (after.seq + 1, after.seq + 1, false)
    );
    let value = DialogPinnedState::decode(online_pin.data.as_deref().unwrap()).unwrap();
    assert_eq!((value.pinned, value.order), (true, 1));

    let unpin = MessagesToggleDialogPinRequest {
        pinned: Some(false),
        ..pin
    };
    fixture.exec(
        "CREATE FUNCTION mp_test_reject_pin_state() RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN RAISE EXCEPTION 'injected SEQ write failure'; END $$;
         CREATE TRIGGER mp_test_reject_pin_state BEFORE INSERT OR UPDATE ON ab_im.im_state_entries
         FOR EACH ROW EXECUTE FUNCTION mp_test_reject_pin_state();",
    );
    let pending = fixture.published();
    let error = reopened
        .rpc
        .call_with_response(method, unpin.encode_to_vec())
        .await
        .unwrap_err();
    assert!(
        matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api {code: 503, ref message}, .. } if message == "RPC error: 503 - IM_STATE_WRITE_UNAVAILABLE"),
        "{error:?}"
    );
    assert_eq!(
        (db_pin_order(), db_head(), row_count()),
        (1, after.seq + 1, 1)
    );
    assert_eq!(fixture.published(), pending);
    fixture.exec("DROP TRIGGER mp_test_reject_pin_state ON ab_im.im_state_entries");

    reopened
        .rpc
        .call_with_response(method, unpin.encode_to_vec())
        .await
        .unwrap();
    assert_eq!(
        (db_pin_order(), db_head(), row_count()),
        (0, after.seq + 2, 1)
    );
    assert_eq!(
        fixture.count(&format!(
            "SELECT entries::bigint AS n FROM ab_im.im_state_counters WHERE {account}"
        )),
        1
    );
    assert_eq!(
        reopened
            .store
            .get_envelope_state_entry(&scope, &state_key)
            .await
            .unwrap()
            .unwrap()
            .seq,
        after.seq + 1
    );
    // Leave the live event unconsumed and recover through the actual difference RPC.
    reopened.api.trigger_updates_sync_once().await.unwrap();
    let recovered = reopened
        .store
        .get_envelope_state_entry(&scope, &state_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (recovered.seq, recovered.rev, recovered.removed),
        (after.seq + 2, after.seq + 2, false)
    );
    assert_eq!(recovered.data, Some(Vec::new()));
    assert_eq!(
        DialogPinnedState::decode(recovered.data.as_deref().unwrap()).unwrap(),
        DialogPinnedState::default()
    );
    let after_pins = reopened
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after_pins.pts, after_pins.seq, after_pins.qts),
        (after.pts, after.seq + 2, after.qts)
    );
    let second_conversation = format!("dm:{OTHER_SENDER}:{RECIPIENT}");
    fixture.exec(&format!(
        "INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,user_lo,user_hi)
         VALUES ('{tenant_id}',{app_id},'{second_conversation}',1,{OTHER_SENDER},{RECIPIENT});
         INSERT INTO ab_im.im_dialogs (tenant_id,app_id,user_id,conversation_id,sort_date)
         VALUES ('{tenant_id}',{app_id},{RECIPIENT},'{second_conversation}',now());
         UPDATE ab_im.im_dialogs SET pinned_order=17
          WHERE tenant_id='{tenant_id}' AND app_id={app_id} AND user_id={SENDER}
            AND conversation_id='{conversation}';"
    ));
    let mut second_local = reopened.store.get_dialog(1, SENDER).await.unwrap().unwrap();
    second_local.peer_id = OTHER_SENDER;
    second_local.top_message = 0;
    second_local.unread_count = 0;
    reopened.store.upsert_dialog(&second_local).await.unwrap();
    let second_order = || {
        fixture.count(&format!(
            "SELECT coalesce(pinned_order, 0)::bigint AS n FROM ab_im.im_dialogs
         WHERE {account} AND conversation_id='{second_conversation}'"
        ))
    };
    let owner_order = || {
        fixture.count(&format!(
            "SELECT pinned_order::bigint AS n FROM ab_im.im_dialogs
         WHERE tenant_id='{tenant_id}' AND app_id={app_id} AND user_id={SENDER}
           AND conversation_id='{conversation}'"
        ))
    };
    let reorder = MessagesReorderPinnedDialogsRequest {
        force: Some(true),
        folder_id: 0,
        order: [SENDER, OTHER_SENDER]
            .into_iter()
            .map(|user_id| InputDialogPeer {
                kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(super::user_peer(user_id)),
                    },
                )),
            })
            .collect(),
    };
    let reorder_method = ApiMethodId::ApiMessagesReorderpinneddialogs as i32;
    let result = reopened
        .rpc
        .call_with_response(reorder_method, reorder.encode_to_vec())
        .await
        .unwrap();
    assert!(
        MessagesReorderPinnedDialogsResponse::decode(result.as_slice())
            .unwrap()
            .result
    );
    assert_eq!(db_pin_order(), 2, "the first canonical DM must sort first");
    assert_eq!(
        (second_order(), owner_order(), db_head()),
        (1, 17, after_pins.seq + 3)
    );
    let folder_key = "dialogs:0:pinned_order";
    assert!(consumer.consume_once_async(32).await > 0);
    let live_order = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(entry) = reopened
                .store
                .get_envelope_state_entry(&scope, folder_key)
                .await
                .unwrap()
            {
                break entry;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected the live folder SEQ entry");
    assert_eq!(live_order.seq, after_pins.seq + 3);
    assert_eq!(
        PinnedOrderState::decode(live_order.data.as_deref().unwrap())
            .unwrap()
            .conversation_ids,
        [conversation.clone(), second_conversation.clone()]
    );
    let page = reopened.api.get_dialogs_page(0, 2, 0).await.unwrap();
    assert_eq!(
        page.dialogs
            .iter()
            .map(|dialog| (dialog.peer_id, dialog.pinned_order))
            .collect::<Vec<_>>(),
        [(SENDER, 2), (OTHER_SENDER, 1)]
    );

    let fresh_key = [0x63; 32];
    // The paging cursor must break equal millisecond sort keys without skipping an item.
    fixture.exec(&format!(
        "UPDATE ab_im.im_dialogs SET sort_date = statement_timestamp() + interval '1 second'
         WHERE {account}"
    ));
    let fresh_scope = make_scope(RECIPIENT, fresh_key);
    let token = issue_test_login(refresh.as_ref(), &fresh_scope).await;
    let fresh = connect_sdk(
        &address,
        pinned,
        &fresh_scope,
        fresh_key,
        token,
        &dir.path().join("fresh.sqlite"),
    )
    .await;
    let fresh_account = AccountSession::from_runtime(RECIPIENT, &fresh.runtime);
    let dialog_peer = |user_id| InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(super::user_peer(user_id)),
            },
        )),
    };
    let early_peer = fresh_account
        .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![dialog_peer(SENDER)],
        })
        .await
        .unwrap_err();
    assert!(
        matches!(early_peer, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 428, ref message }, .. } if message.ends_with("SYNC_BASELINE_REQUIRED"))
    );
    let before_baseline = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest::default())
        .await
        .unwrap_err();
    assert!(
        matches!(before_baseline, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 428, ref message }, .. } if message.ends_with("SYNC_BASELINE_REQUIRED"))
    );
    check_canonical_history(&fresh, &sender, online_seq, offline_seq).await;
    let cached = fresh.api.get_dialog(1, SENDER).await.unwrap().unwrap();
    assert_eq!(
        (cached.top_message, cached.pinned_order, cached.unread_count),
        (offline_seq, 2, 2)
    );
    let snapshot = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest::default())
        .await
        .unwrap();
    assert_eq!(
        snapshot.items.len(),
        2,
        "a new Wire2 device must read its canonical private dialogs"
    );
    assert!(snapshot.result.is_none());
    let state = snapshot.state.unwrap();
    assert_eq!(
        (state.pts, state.seq, state.qts),
        (after_pins.pts, after_pins.seq + 3, 0)
    );
    let [empty, with_message] = snapshot.items.as_slice() else {
        unreachable!()
    };
    assert_eq!(
        (
            empty.conversation.as_ref().unwrap().user_lo,
            empty.pinned,
            empty.pinned_order
        ),
        (OTHER_SENDER, true, 1)
    );
    assert!(empty.top_message.is_none());
    assert_eq!(
        (
            with_message.conversation.as_ref().unwrap().user_lo,
            with_message.pinned,
            with_message.pinned_order
        ),
        (SENDER, true, 2)
    );
    assert_eq!(
        (with_message.top_conv_seq, with_message.unread_count),
        (offline_seq, 2)
    );
    let top = with_message.top_message.as_ref().unwrap();
    assert_eq!(top.key.as_ref().unwrap().conv_seq, offline_seq);
    assert!(!top.out);
    assert!(matches!(
        top.envelope.as_ref().unwrap().payload.as_ref(),
        Some(message_envelope::Payload::Plain(body))
            if matches!(body.kind.as_ref(), Some(message_content::Kind::Text(text)) if text.text == "while disconnected")
    ));

    #[derive(diesel::QueryableByName)]
    struct PushDialogRef {
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        push_ref: Uuid,
    }
    let conversation_ref = |peer_id: i64| {
        use diesel::RunQueryDsl;
        let row: PushDialogRef = diesel::sql_query(
            "SELECT push_ref FROM ab_im.im_conversations
             WHERE tenant_id = $1 AND app_id = $2 AND user_lo = $3 AND user_hi = $4",
        )
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .bind::<diesel::sql_types::BigInt, _>(app_id)
        .bind::<diesel::sql_types::BigInt, _>(peer_id.min(RECIPIENT))
        .bind::<diesel::sql_types::BigInt, _>(peer_id.max(RECIPIENT))
        .get_result(&mut fixture.pool.get().unwrap())
        .unwrap();
        row.push_ref
    };
    let push_ref = conversation_ref(SENDER);
    let opaque = |id: Uuid| mp_kernel::ids::PublicIdKind::ImConversation.encode(id.as_u128());
    let request = MessagesGetPeerDialogsRequest {
        peers: Vec::new(),
        session_ref: Some(opaque(push_ref)),
    };
    let reply = fresh
        .rpc
        .call_with_response(
            ApiMethodId::ApiMessagesGetpeerdialogs as i32,
            request.encode_to_vec(),
        )
        .await
        .expect(
            "the receiver must be able to open the notified private dialog by opaque reference",
        );
    let resolved = im_protocol::protocol::MessagesGetPeerDialogsResponse::decode(reply.as_slice())
        .expect("canonical dialog response");
    assert_eq!(
        resolved.items.as_slice(),
        std::slice::from_ref(with_message)
    );
    assert!(resolved.result.is_none());
    assert_eq!(
        fresh_account
            .resolve_push_dialog(&opaque(push_ref))
            .await
            .unwrap(),
        Some(mp_sdk_core::DialogId::new(
            app_id,
            mp_sdk_core::DialogPeerType::User,
            SENDER
        ))
    );
    let sender_account = AccountSession::from_runtime(SENDER, &sender.runtime);
    assert_eq!(
        sender_account
            .resolve_push_dialog(&opaque(conversation_ref(OTHER_SENDER)))
            .await
            .unwrap(),
        None,
        "an authenticated account must not resolve another participant's dialog"
    );
    assert_eq!(
        fresh_account
            .resolve_push_dialog(&opaque(Uuid::now_v7()))
            .await
            .unwrap(),
        None
    );
    let foreign_tenant = Uuid::now_v7();
    let foreign_app = other_app + 1;
    fixture.exec(&format!(
        "INSERT INTO public.tenants (id, name, domain)
         VALUES ('{foreign_tenant}', 'Foreign push fixture', 'foreign-push.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{foreign_tenant}', {foreign_app}, mp_platform.uuid_v7(), 'sandbox');"
    ));
    for (tenant_id, app_id) in [(tenant_id, other_app), (foreign_tenant, foreign_app)] {
        let scoped = AuthSessionScope {
            tenant_id,
            app_id,
            ..fresh_scope.clone()
        };
        assert!(db
            .dialog_repository()
            .read_envelope_peer_dialogs(&scoped, &[], Some(push_ref))
            .unwrap()
            .unwrap()
            .items
            .is_empty());
    }
    let malformed = fresh_account
        .resolve_push_dialog("mp_ses_wrong_kind")
        .await
        .unwrap_err();
    assert!(
        matches!(malformed, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, ref message }, .. } if message.ends_with("SESSION_REF_INVALID"))
    );
    let conflicting = fresh_account
        .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
            peers: vec![dialog_peer(SENDER)],
            ..request
        })
        .await
        .unwrap_err();
    assert!(
        matches!(conflicting, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, ref message }, .. } if message.ends_with("DIALOG_SELECTOR_CONFLICT"))
    );

    fixture.exec(&format!(
        "INSERT INTO ab_im.protocol_messages (
             id, app_id, sender_protocol_user_id, target_type, target_id, message_type,
             protocol_message_id, client_message_id, content, content_hash, created_at
         )
         SELECT mp_platform.uuid_v7(), {app_id}, sender, 'user', recipient, 'text',
             position, body, body, sha256(body::bytea), now() + position * interval '1 second'
         FROM (VALUES
             ({RECIPIENT}, '{SENDER}', 6001, 'compat outbound'),
             ({SENDER}, '{RECIPIENT}', 6002, 'compat inbound top'),
             ({OTHER_SENDER}, '{SENDER}', 6003, 'other conversation')
         ) AS fixture(sender, recipient, position, body)"
    ));
    let selected = fresh_account
        .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![
                dialog_peer(SENDER),
                dialog_peer(SENDER),
                dialog_peer(100_001),
            ],
        })
        .await
        .unwrap();
    assert_eq!(
        selected.items.as_slice(),
        std::slice::from_ref(with_message),
        "targeted refresh must return the same full-width canonical dialog, once"
    );
    assert_eq!(
        selected
            .state
            .map(|state| (state.pts, state.seq, state.qts)),
        Some((state.pts, state.seq, state.qts))
    );
    assert!(!selected.has_more);
    let Some(im_protocol::protocol::messages_peer_dialogs::Kind::MessagesPeerDialogs(legacy)) =
        selected.result.and_then(|result| result.kind)
    else {
        panic!("legacy draft readers still use result");
    };
    assert_eq!(legacy.messages.len(), 1);
    assert!(matches!(legacy.messages[0].kind.as_ref(),
        Some(im_protocol::protocol::uk_message::Kind::MessageZymix(message))
            if message.id == 6002 && message.payload == "compat inbound top"));
    let allowed = fresh_account
        .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![dialog_peer(SENDER); 100],
        })
        .await
        .unwrap();
    assert_eq!(allowed.items, std::slice::from_ref(with_message));
    let too_many = fresh_account
        .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![dialog_peer(SENDER); 101],
        })
        .await
        .unwrap_err();
    assert!(
        matches!(too_many, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, ref message }, .. } if message.ends_with("LIMIT_INVALID"))
    );
    let foreign_peer = InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(InputPeer {
                    kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                        user_id: SENDER,
                        app_id: Some(app_id + 1),
                        ..Default::default()
                    })),
                }),
            },
        )),
    };
    let foreign = fresh_account
        .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![foreign_peer],
        })
        .await
        .unwrap_err();
    assert!(
        matches!(foreign, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 403, ref message }, .. } if message.ends_with("PEER_APP_SCOPE_MISMATCH"))
    );

    let first = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest {
            limit: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(first.items, [empty.clone()]);
    assert!(first.has_more);
    assert!(!first.next_cursor.is_empty());
    let last = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest {
            limit: 1,
            cursor: first.next_cursor,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(last.items, [with_message.clone()]);
    assert!(!last.has_more && last.next_cursor.is_empty());
    let filtered = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest {
            exclude_pinned: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(filtered.items.is_empty());
    let other_folder = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest {
            folder_id: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(other_folder.items.is_empty());
    let malformed = fresh_account
        .messages_get_dialogs(MessagesGetDialogsRequest {
            cursor: "invalid!?".into(),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        matches!(malformed, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api {code: 400, ref message}, .. } if message.ends_with("LIMIT_INVALID"))
    );
    let sender_snapshot = AccountSession::from_runtime(SENDER, &sender.runtime)
        .messages_get_dialogs(MessagesGetDialogsRequest::default())
        .await
        .unwrap();
    let [sender_item] = sender_snapshot.items.as_slice() else {
        panic!("other account sees only its own dialog")
    };
    assert_eq!(sender_item.pinned_order, 17);
    assert!(sender_item.top_message.as_ref().unwrap().out);
    fresh.runtime.disconnect().await.unwrap();

    let pending = fixture.published();
    let unsupported_folder = MessagesReorderPinnedDialogsRequest {
        folder_id: 1,
        ..reorder.clone()
    };
    let error = reopened
        .rpc
        .call_with_response(reorder_method, unsupported_folder.encode_to_vec())
        .await
        .unwrap_err();
    assert!(
        matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api {code: 409, ref message}, .. } if message.ends_with("IM_DIALOG_FOLDER_UNAVAILABLE")),
        "{error:?}"
    );
    let mixed = MessagesReorderPinnedDialogsRequest {
        order: vec![
            reorder.order[0].clone(),
            InputDialogPeer {
                kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(super::user_peer(999)),
                    },
                )),
            },
        ],
        ..reorder.clone()
    };
    let error = reopened
        .rpc
        .call_with_response(reorder_method, mixed.encode_to_vec())
        .await
        .unwrap_err();
    assert!(
        matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api {code: 409, ref message}, .. } if message.ends_with("IM_PIN_ORDER_MIXED_DIALOGS")),
        "{error:?}"
    );
    assert_eq!(
        (
            db_pin_order(),
            second_order(),
            db_head(),
            fixture.published()
        ),
        (2, 1, after_pins.seq + 3, pending)
    );

    let merge = MessagesReorderPinnedDialogsRequest {
        force: Some(false),
        order: vec![reorder.order[1].clone(), reorder.order[1].clone()],
        ..reorder.clone()
    };
    reopened
        .rpc
        .call_with_response(reorder_method, merge.encode_to_vec())
        .await
        .unwrap();
    assert_eq!(
        (db_pin_order(), second_order(), db_head()),
        (1, 2, after_pins.seq + 6)
    );
    reopened.api.trigger_updates_sync_once().await.unwrap();
    let page = reopened.api.get_dialogs_page(0, 2, 0).await.unwrap();
    assert_eq!(
        page.dialogs
            .iter()
            .map(|dialog| dialog.peer_id)
            .collect::<Vec<_>>(),
        [OTHER_SENDER, SENDER]
    );

    let replace = MessagesReorderPinnedDialogsRequest {
        order: vec![reorder.order[0].clone()],
        ..reorder.clone()
    };
    fixture.exec(
        "CREATE TRIGGER mp_test_reject_pin_order BEFORE INSERT OR UPDATE ON ab_im.im_state_entries
         FOR EACH ROW WHEN (NEW.entity_key = 'dialogs:0:pinned_order')
         EXECUTE FUNCTION mp_test_reject_pin_state();",
    );
    let pending = fixture.published();
    let error = reopened
        .rpc
        .call_with_response(reorder_method, replace.encode_to_vec())
        .await
        .unwrap_err();
    assert!(
        matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api {code: 503, ref message}, .. } if message.ends_with("IM_STATE_WRITE_UNAVAILABLE")),
        "{error:?}"
    );
    assert_eq!(
        (
            db_pin_order(),
            second_order(),
            db_head(),
            fixture.published()
        ),
        (1, 2, after_pins.seq + 6, pending)
    );
    fixture.exec("DROP TRIGGER mp_test_reject_pin_order ON ab_im.im_state_entries");
    reopened
        .rpc
        .call_with_response(reorder_method, replace.encode_to_vec())
        .await
        .unwrap();
    assert_eq!(
        (db_pin_order(), second_order(), db_head()),
        (1, 0, after_pins.seq + 8)
    );
    reopened.api.trigger_updates_sync_once().await.unwrap();
    assert!(
        !reopened
            .api
            .get_dialog(1, OTHER_SENDER)
            .await
            .unwrap()
            .unwrap()
            .is_pinned
    );

    let clear = MessagesReorderPinnedDialogsRequest {
        order: Vec::new(),
        ..reorder
    };
    let account_session = AccountSession::from_runtime(RECIPIENT, &reopened.runtime);
    assert!(account_session
        .messages_reorder_pinned_dialogs(clear)
        .await
        .unwrap());
    assert_eq!(
        (db_pin_order(), second_order(), owner_order(), db_head()),
        (0, 0, 17, after_pins.seq + 10)
    );
    reopened.api.trigger_updates_sync_once().await.unwrap();
    let cleared = reopened
        .store
        .get_envelope_state_entry(&scope, folder_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cleared.seq, cleared.data),
        (after_pins.seq + 10, Some(Vec::new()))
    );
    let after_reorders = reopened
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after_reorders.pts, after_reorders.qts),
        (after_pins.pts, after_pins.qts)
    );

    let protected_event = Arc::new(ReceivedMessage::default());
    reopened
        .api
        .register_update_listener(protected_event.clone())
        .unwrap();
    let protected_seq = send_text(&sender, 1003, "forwarding disabled", true).await;
    assert!(consumer.consume_once_async(32).await > 0);
    timeout(Duration::from_secs(5), protected_event.0.notified())
        .await
        .expect("protected text should commit its live Wire2 update");
    let protected = reopened
        .api
        .get_envelope_history(MessagesGetHistoryRequest {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: SENDER,
                user_hi: RECIPIENT,
                ..Default::default()
            }),
            before_conv_seq: protected_seq + 1,
            limit: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let [message] = protected.messages.as_slice() else {
        panic!("expected one protected message");
    };
    let Some(message_envelope::Payload::Plain(content)) =
        message.envelope.as_ref().unwrap().payload.as_ref()
    else {
        panic!("expected PLAIN content");
    };
    assert_eq!(message.key.as_ref().unwrap().conv_seq, protected_seq);
    assert!(content.noforwards);
    assert_eq!(
        reopened
            .store
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        after_reorders.pts + 1
    );

    let location_event = Arc::new(ReceivedMessage::default());
    reopened
        .api
        .register_update_listener(location_event.clone())
        .unwrap();
    let point = GeoPoint {
        kind: Some(geo_point::Kind::GeoPoint(GeoPointCtor {
            lat: 12.25,
            long: -54.5,
            accuracy_radius: Some(7),
            ..Default::default()
        })),
    };
    let location = MediaContent {
        r#type: MediaType::Location as i32,
        caption: "meeting point".into(),
        geo: Some(point.clone()),
        ..Default::default()
    };
    let location_seq = send_content(
        &sender,
        1004,
        MessageContent {
            kind: Some(message_content::Kind::Media(location.clone())),
            ..Default::default()
        },
        None,
    )
    .await
    .expect("send a static PLAIN location through the real Wire2 gateway");
    assert_eq!(location_seq, protected_seq + 1);
    assert!(consumer.consume_once_async(32).await > 0);
    timeout(Duration::from_secs(5), location_event.0.notified())
        .await
        .expect("location should commit its live Wire2 update");
    let stored = reopened
        .store
        .get_messages_backward(1, SENDER, location_seq + 1, 1)
        .await
        .unwrap();
    assert_eq!(stored[0].message_id, location_seq);
    assert_eq!(stored[0].message_text.as_deref(), Some("meeting point"));
    let projected = MessageMedia::decode(stored[0].media_data.as_deref().unwrap()).unwrap();
    let Some(message_media::Kind::MessageMediaGeo(projected)) = projected.kind else {
        panic!("expected the SDK to project static location media");
    };
    assert_eq!(projected.geo.as_ref(), Some(&point));
    let location_history = MessagesGetHistoryRequest {
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: SENDER,
            user_hi: RECIPIENT,
            ..Default::default()
        }),
        before_conv_seq: location_seq + 1,
        limit: 1,
        ..Default::default()
    };
    let cached = reopened
        .api
        .get_envelope_history(location_history.clone())
        .await
        .unwrap();
    let remote = account_session
        .messages_get_history(location_history)
        .await
        .unwrap();
    for page in [cached, remote] {
        let [message] = page.messages.as_slice() else {
            panic!("expected one location message");
        };
        let Some(message_envelope::Payload::Plain(content)) =
            message.envelope.as_ref().unwrap().payload.as_ref()
        else {
            panic!("expected PLAIN location content");
        };
        assert_eq!(message.key.as_ref().unwrap().conv_seq, location_seq);
        assert_eq!(
            content.kind.as_ref(),
            Some(&message_content::Kind::Media(location.clone()))
        );
    }
    assert_eq!(
        reopened
            .store
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        after_reorders.pts + 2
    );
    let published = fixture.published();
    let replay = send_content(
        &sender,
        1004,
        MessageContent {
            kind: Some(message_content::Kind::Media(location.clone())),
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(replay, location_seq);
    let mut invalid_point = point;
    let Some(geo_point::Kind::GeoPoint(invalid_coordinates)) = invalid_point.kind.as_mut() else {
        unreachable!();
    };
    invalid_coordinates.lat = f64::NAN;
    for (invalid, reason) in [
        (
            MediaContent {
                geo: None,
                ..location.clone()
            },
            "ENVELOPE_INVALID",
        ),
        (
            MediaContent {
                geo: Some(invalid_point),
                ..location.clone()
            },
            "ENVELOPE_INVALID",
        ),
        (
            MediaContent {
                caption: "界".repeat(1_025),
                ..location.clone()
            },
            "MESSAGE_TOO_LARGE",
        ),
    ] {
        let error = send_content(
            &sender,
            1005,
            MessageContent {
                kind: Some(message_content::Kind::Media(invalid)),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 400, ref message }, .. } if message.ends_with(reason)),
            "{error:?}"
        );
    }
    assert_eq!(fixture.published(), published);
    let difference_seq = send_content(
        &sender,
        1005,
        MessageContent {
            kind: Some(message_content::Kind::Media(location)),
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(difference_seq, location_seq + 1);
    assert!(!reopened
        .store
        .message_exists(1, SENDER, difference_seq)
        .await
        .unwrap());
    reopened.api.trigger_updates_sync_once().await.unwrap();
    let recovered = reopened
        .store
        .get_messages_backward(1, SENDER, difference_seq + 1, 1)
        .await
        .unwrap();
    assert_eq!(recovered[0].message_id, difference_seq);
    assert_eq!(recovered[0].media_data, stored[0].media_data);
    check_reply_annotation_snapshot(&fixture, &account_session, &recipient_scope, difference_seq)
        .await;

    let reply_event = Arc::new(ReceivedMessage::default());
    reopened
        .api
        .register_update_listener(reply_event.clone())
        .unwrap();
    let relation = MessageRelation {
        kind: RelationKind::Reply as i32,
        target: Some(MessageKey {
            conv_seq: location_seq,
            ..Default::default()
        }),
    };
    let reply = MessageContent {
        kind: Some(message_content::Kind::Text(TextContent {
            text: "I can meet there".into(),
            ..Default::default()
        })),
        reply_quote: Some(ReplyQuote {
            text: "meeting".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let reply_seq = send_content(&sender, 1006, reply.clone(), Some(relation.clone()))
        .await
        .expect("send canonical PLAIN reply through the actual Wire2 server");
    assert_eq!(reply_seq, difference_seq + 1);
    assert!(consumer.consume_once_async(32).await > 0);
    timeout(Duration::from_secs(5), reply_event.0.notified())
        .await
        .expect("the recipient should commit the reply after PUSH");
    let local = reopened
        .store
        .get_messages_backward(1, SENDER, reply_seq + 1, 1)
        .await
        .unwrap();
    assert_eq!(
        (local[0].message_id, local[0].reply_to_msg_id),
        (reply_seq, Some(location_seq))
    );

    let original_history = MessagesGetHistoryRequest {
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: SENDER,
            user_hi: RECIPIENT,
            ..Default::default()
        }),
        before_conv_seq: location_seq + 1,
        limit: 1,
        ..Default::default()
    };
    let offline = reopened
        .api
        .get_envelope_history(original_history.clone())
        .await
        .unwrap();
    let online = account_session
        .messages_get_history(original_history.clone())
        .await
        .unwrap();
    for page in [offline, online] {
        let [original] = page.messages.as_slice() else {
            panic!("expected the original location");
        };
        let annotations = original.annotations.as_ref().unwrap();
        assert_eq!(original.key.as_ref().unwrap().conv_seq, location_seq);
        assert_eq!(
            (annotations.reply_count, annotations.as_of_conv_seq),
            (1, reply_seq)
        );
    }
    assert_eq!(
        reopened
            .store
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        after_reorders.pts + 4,
    );
    let reply_history = account_session
        .messages_get_history(MessagesGetHistoryRequest {
            before_conv_seq: reply_seq + 1,
            ..original_history.clone()
        })
        .await
        .unwrap();
    let saved_reply = reply_history.messages[0].envelope.as_ref().unwrap();
    assert_eq!(
        saved_reply.relation.as_ref().unwrap().target,
        Some(MessageKey {
            conv_seq: location_seq,
            author_user_id: SENDER,
            random_id: 1004,
        })
    );
    let Some(message_envelope::Payload::Plain(saved_content)) = saved_reply.payload.as_ref() else {
        panic!("expected a PLAIN reply");
    };
    assert_eq!(saved_content.reply_quote, reply.reply_quote);

    let published = fixture.published();
    assert_eq!(
        send_content(&sender, 1006, reply.clone(), Some(relation.clone()))
            .await
            .unwrap(),
        reply_seq
    );
    let other_target = MessageRelation {
        target: Some(MessageKey {
            conv_seq: difference_seq,
            ..Default::default()
        }),
        ..relation.clone()
    };
    let conflict = send_content(&sender, 1006, reply.clone(), Some(other_target))
        .await
        .unwrap_err();
    assert!(
        matches!(conflict, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 409, ref message }, .. } if message.contains("REQUEST_CONFLICT")),
        "{conflict:?}"
    );
    let absent_target = MessageRelation {
        target: Some(MessageKey {
            conv_seq: 1,
            ..Default::default()
        }),
        ..relation.clone()
    };
    let absent = send_content(&sender, 1007, reply.clone(), Some(absent_target))
        .await
        .unwrap_err();
    assert!(
        matches!(absent, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, ref message }, .. } if message.ends_with("MESSAGE_NOT_FOUND")),
        "{absent:?}"
    );
    fixture.fail_inserts("pts_messages", &format!("NEW.user_id = {RECIPIENT}"));
    let failed = send_content(&sender, 1007, reply.clone(), Some(relation.clone()))
        .await
        .unwrap_err();
    assert!(
        matches!(failed, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 503, ref message }, .. } if message.ends_with("IM_SEND_UNAVAILABLE")),
        "{failed:?}"
    );
    assert_eq!(fixture.published(), published);
    let before_retry = account_session
        .messages_get_history(original_history.clone())
        .await
        .unwrap();
    let annotations = before_retry.messages[0].annotations.as_ref().unwrap();
    assert_eq!(
        (annotations.reply_count, annotations.as_of_conv_seq),
        (1, reply_seq)
    );

    fixture.exec("DROP TRIGGER mp_test_fail_pts_messages ON ab_im.pts_messages");
    let retried_seq = send_content(&sender, 1007, reply, Some(relation))
        .await
        .unwrap();
    assert_eq!(retried_seq, reply_seq + 1);
    let after_retry = account_session
        .messages_get_history(original_history)
        .await
        .unwrap();
    let annotations = after_retry.messages[0].annotations.as_ref().unwrap();
    assert_eq!(
        (annotations.reply_count, annotations.as_of_conv_seq),
        (2, retried_seq)
    );
    assert!(consumer.consume_once_async(32).await > 0);
    let current = reopened.api.get_dialog(1, SENDER).await.unwrap().unwrap();
    assert_eq!(current.read_inbox_max, 0);

    // The reader's receipt uses its full-width account counter, independently of message positions.
    let before = fixture.count(&format!(
        "SELECT counter_value AS n FROM ab_im.pts_counters WHERE partition_key = '{recipient_partition}'"
    ));
    let first_read = read_private_history(&reopened, location_seq).await.unwrap();
    assert_eq!((first_read.pts, first_read.pts_count), (before + 1, 1));
    assert!(consumer.consume_once_async(32).await > 0);
    assert_eq!(
        expect_private_read(&reopened, SENDER, location_seq, false).await,
        3
    );
    expect_private_read(&sender, RECIPIENT, location_seq, true).await;

    let pushes = fixture.published();
    let duplicate = read_private_history(&reopened, location_seq).await.unwrap();
    assert_eq!(duplicate.pts_count, 0);
    assert_eq!(fixture.published(), pushes);

    // Fail the reader's PTS write after the sender's update has been staged and verify all effects roll back.
    fixture.fail_inserts("pts_messages", &format!("NEW.user_id = {RECIPIENT}"));
    let failed = read_private_history(&reopened, i64::MAX).await.unwrap_err();
    assert!(
        matches!(
            failed,
            mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 503, .. },
                ..
            }
        ),
        "{failed:?}"
    );
    assert_eq!(fixture.published(), pushes);
    assert_eq!(
        fixture.count(&format!(
            "SELECT read_inbox_max_conv_seq AS n FROM ab_im.im_dialogs
         WHERE tenant_id = '{tenant_id}' AND app_id = {app_id}
           AND user_id = {RECIPIENT} AND conversation_id = 'dm:{SENDER}:{RECIPIENT}'"
        )),
        location_seq
    );
    fixture.exec("DROP TRIGGER mp_test_fail_pts_messages ON ab_im.pts_messages");

    sender.runtime.disconnect().await.unwrap();
    let end_read = read_private_history(&reopened, i64::MAX).await.unwrap();
    assert_eq!((end_read.pts, end_read.pts_count), (first_read.pts + 1, 1));
    assert!(consumer.consume_once_async(32).await > 0);
    assert_eq!(
        expect_private_read(&reopened, SENDER, retried_seq, false).await,
        0
    );
    let resumed_sender = connect_sdk(
        &address,
        pinned,
        &sender_scope,
        sender_key,
        issue_test_login(refresh.as_ref(), &sender_scope).await,
        &dir.path().join("sender.sqlite"),
    )
    .await;
    resumed_sender
        .api
        .trigger_updates_sync_once()
        .await
        .unwrap();
    expect_private_read(&resumed_sender, RECIPIENT, retried_seq, true).await;
    check_wire2_inbox_confirmation(&fixture, &reopened, &recipient_scope, &message_server).await;
    let before_offline = reopened
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    reopened.runtime.disconnect().await.unwrap();
    drop(reopened);
    expect_device_presence(&fixture, &recipient_scope, "offline").await;
    let mut offline_messages = Vec::new();
    for index in 0..5 {
        let text = format!("offline batch {index}");
        let seq = send_text(&resumed_sender, 20_001 + index, &text, false).await;
        offline_messages.push((seq, text));
    }
    assert!(consumer.consume_once_async(32).await > 0);
    let caught_up = connect_sdk(
        &address,
        pinned,
        &recipient_scope,
        recipient_key,
        issue_test_login(refresh.as_ref(), &recipient_scope).await,
        &recipient_path,
    )
    .await;
    should_catch_up_all_messages_when_reconnect_with_old_pts(
        &caught_up,
        before_offline.pts,
        &offline_messages,
    )
    .await;

    let before_gap = before_offline.pts + 5;
    bridge
        .omit_recipient_pts
        .store(before_gap + 1, Ordering::Release);
    let missed = send_text(&resumed_sender, 20_006, "missing live push", false).await;
    assert!(consumer.consume_once_async(32).await > 0);
    assert_eq!(
        bridge.omit_recipient_pts.load(Ordering::Acquire),
        0,
        "the first recipient PTS must be withheld"
    );
    assert!(!caught_up
        .store
        .message_exists(1, SENDER, missed)
        .await
        .unwrap());
    let delivered = send_text(&resumed_sender, 20_007, "next live push", false).await;
    assert!(consumer.consume_once_async(32).await > 0);
    should_fill_the_message_gap_when_a_live_push_is_missing(
        &caught_up, before_gap, missed, delivered,
    )
    .await;
    caught_up.runtime.disconnect().await.unwrap();
    drop(caught_up);
    // Keep the database shared while Redis refuses connections from both protocol servers.
    #[cfg(feature = "redis-cache")]
    {
        use mp_infra::cache::{CacheClient, CacheKeyspace};
        use mp_server::cluster::InMemoryClusterRegistry;
        use mp_server::updates::types::UpdatesEvent;

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let unavailable_url = format!("redis://{}/0", listener.local_addr().unwrap());
        let rejected = Arc::new(Notify::new());
        let reject_connections = tokio::spawn({
            let rejected = rejected.clone();
            async move {
                while let Ok((socket, _)) = listener.accept().await {
                    drop(socket);
                    rejected.notify_one();
                }
            }
        });
        let cache =
            CacheClient::open(&unavailable_url, CacheKeyspace::new("test", None).unwrap()).unwrap();
        let source_registry = Arc::new(InMemoryClusterRegistry::new(10, "source".into(), 2));
        protocol.set_redis_cluster_push(10, cache.clone(), source_registry);
        protocol.start_shared().await.unwrap();

        let storage = Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        )));
        let mut peer = ProtocolServer::new_with_storage(
            ProtocolServerConfig {
                wire2_envelope_hosts: vec![Wire2EnvelopeHost {
                    app_ref: ENVELOPE_APP_REF.into(),
                    app_id,
                    tenant_id,
                }],
                ..Default::default()
            },
            storage,
        )
        .await
        .unwrap();
        peer.set_auth_service(Arc::new(
            AuthService::new().with_refresh_session_repository(refresh.clone()),
        ));
        peer.set_device_profile_pool(im_pool.clone());
        let peer_key = {
            let mut server = peer.message_server().write().await;
            let rpc_server = server.rpc_server_mut();
            rpc_server.register_handler(Box::new(
                UpdatesGetStateHandler::new(fixture.manager.clone())
                    .with_envelope_pool(im_pool.clone()),
            ));
            rpc_server.register_handler(Box::new(
                UpdatesGetDifferenceHandler::new(fixture.manager.clone())
                    .with_envelope_pool(im_pool.clone()),
            ));
            server.key_manager().pinned_key().unwrap()
        };
        let peer_registry = Arc::new(InMemoryClusterRegistry::new(11, "peer".into(), 2));
        peer.set_redis_cluster_push(11, cache, peer_registry);
        let peer = Arc::new(peer);
        peer.start_shared().await.unwrap();
        let peer_socket = start_socket_server(peer.clone()).await;
        let peer_url = peer_socket.url("/ws").replacen("http://", "ws://", 1);
        let remote = connect_sdk(
            &peer_url,
            peer_key,
            &recipient_scope,
            recipient_key,
            issue_test_login(refresh.as_ref(), &recipient_scope).await,
            &recipient_path,
        )
        .await;
        timeout(Duration::from_secs(3), rejected.notified())
            .await
            .expect("the Redis endpoint must reject an actual connection");

        let old_pts = before_gap + 2;
        assert_eq!(
            remote
                .store
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .pts,
            old_pts
        );
        bridge
            .omit_recipient_pts
            .store(old_pts + 1, Ordering::Release);
        let seq = send_text(
            &resumed_sender,
            20_008,
            "Redis unavailable across nodes",
            false,
        )
        .await;
        assert!(consumer.consume_once_async(32).await > 0);
        let notification = bridge.omitted_notification.lock().unwrap().take().unwrap();
        assert_eq!(
            notification.update_message.as_ref().unwrap().pts,
            old_pts + 1
        );
        protocol
            .updates_manager()
            .event_bus_producer()
            .expect("local IM event bus")
            .publish(UpdatesEvent::PushNotification(notification))
            .unwrap();
        assert!(!remote.store.message_exists(1, SENDER, seq).await.unwrap());
        remote.api.trigger_updates_sync_once().await.unwrap();
        assert_eq!(
            remote
                .store
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .pts,
            old_pts + 1
        );
        let messages = remote
            .store
            .get_messages_backward(1, SENDER, i64::MAX, 1)
            .await
            .unwrap();
        assert_eq!(
            (messages[0].message_id, messages[0].message_text.as_deref()),
            (seq, Some("Redis unavailable across nodes"))
        );
        remote.runtime.disconnect().await.unwrap();
        peer.request_shutdown().await.unwrap();
        protocol.request_shutdown().await.unwrap();
        reject_connections.abort();
    }
    resumed_sender.runtime.disconnect().await.unwrap();

    // Simulate restarting the node with the host removed from the startup allowlist.
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut disabled = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
        .await
        .unwrap();
    disabled.set_auth_service(Arc::new(
        AuthService::new().with_refresh_session_repository(refresh.clone()),
    ));
    let disabled_key = {
        let mut message = disabled.message_server().write().await;
        message
            .rpc_server_mut()
            .register_handler(Box::new(UpdatesGetStateHandler::new(
                fixture.manager.clone(),
            )));
        message.key_manager().pinned_key().unwrap()
    };
    let disabled = start_socket_server(Arc::new(disabled)).await;
    let disabled_url = disabled.url("/ws").replacen("http://", "ws://", 1);
    let token = issue_test_login(refresh.as_ref(), &recipient_scope).await;
    expect_legacy_state(
        &disabled_url,
        app_id,
        wire_offer(disabled_key, ENVELOPE_APP_REF, recipient_key, token),
    )
    .await;
}

/// Checks that reconnect pulls each of the five missing messages exactly once from the old PTS.
async fn should_catch_up_all_messages_when_reconnect_with_old_pts(
    sdk: &ConnectedSdk,
    old_pts: i64,
    expected: &[(i64, String)],
) {
    let scope = sdk.rpc.envelope_sync_scope().unwrap();
    let read_pts = || async {
        sdk.store
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts
    };
    assert_eq!(read_pts().await, old_pts);
    assert_eq!(expected.len(), 5);
    for (seq, _) in expected {
        assert!(!sdk.store.message_exists(1, SENDER, *seq).await.unwrap());
    }
    sdk.api.trigger_updates_sync_once().await.unwrap();
    sdk.api.trigger_updates_sync_once().await.unwrap();
    let messages = sdk
        .store
        .get_messages_backward(1, SENDER, i64::MAX, 5)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|message| (message.message_id, message.message_text.as_deref()))
            .collect::<Vec<_>>(),
        expected
            .iter()
            .rev()
            .map(|(seq, text)| (*seq, Some(text.as_str())))
            .collect::<Vec<_>>(),
    );
    assert_eq!(read_pts().await, old_pts + 5);
    assert_eq!(
        sdk.api
            .get_dialog(1, SENDER)
            .await
            .unwrap()
            .unwrap()
            .unread_count,
        5
    );
}

/// Waits for live input to detect the gap and fetch the missed message without an app request.
async fn should_fill_the_message_gap_when_a_live_push_is_missing(
    sdk: &ConnectedSdk,
    old_pts: i64,
    missed: i64,
    delivered: i64,
) {
    let scope = sdk.rpc.envelope_sync_scope().unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            if sdk
                .store
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .pts
                == old_pts + 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the later real-time update must trigger a difference from the original PTS");
    let messages = sdk
        .store
        .get_messages_backward(1, SENDER, i64::MAX, 2)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|message| (message.message_id, message.message_text.as_deref()))
            .collect::<Vec<_>>(),
        [
            (delivered, Some("next live push")),
            (missed, Some("missing live push"))
        ],
    );
    assert_eq!(
        sdk.api
            .get_dialog(1, SENDER)
            .await
            .unwrap()
            .unwrap()
            .unread_count,
        7
    );
}

/// Shares the restricted PostgreSQL and production Wire2 setup across lifecycle contracts.
struct PushLifecycleFixture {
    db: Base,
    tenant_id: Uuid,
    endpoints: Arc<mp_server::repository::diesel_impl::DieselDeviceTokenEndpointRepository>,
    refresh: Arc<DieselAuthRefreshSessionRepository>,
    protocol: Arc<ProtocolServer>,
    server: actix_test::TestServer,
    pinned: PinnedServerKey,
    vault: Option<actix_test::TestServer>,
    vault_available: Arc<AtomicBool>,
}

impl PushLifecycleFixture {
    /// Opens the native binding using a real persisted login for a shared device.
    async fn open_native(
        &self,
        server: &actix_test::TestServer,
        user_id: i64,
        key: [u8; 32],
    ) -> (AuthSessionScope, mp_sdk_ffi::ImClient) {
        let scope = AuthSessionScope {
            tenant_id: self.tenant_id,
            app_id: self.db.app_id,
            user_id,
            device_id: wire2::device_id_for_static_key(&wire2::keys::x25519_public(&key)),
            protocol_session_id: user_id,
            auth_session_id: Uuid::now_v7(),
        };
        let credentials = serde_json::json!({
            "token": issue_test_login(self.refresh.as_ref(), &scope).await,
            "wire2_app_ref": ENVELOPE_APP_REF,
            "wire2_device_key": hex::encode(key),
            "wire2_server_public_key": hex::encode(self.pinned.public),
        })
        .to_string();
        let address = server.url("/ws");
        let app_id = self.db.app_id;
        let client = tokio::spawn(async move {
            mp_sdk_ffi::ImClient::create(app_id, address, credentials)
                .await
                .unwrap()
        })
        .await
        .unwrap();
        (scope, client)
    }
}

/// Builds a restricted PostgreSQL and Wire2 fixture for push lifecycle tests.
async fn push_lifecycle_fixture(label: &str) -> PushLifecycleFixture {
    push_lifecycle_fixture_with_gateway(label, false).await
}

/// Selects the public gateway for release acceptance and the narrow registry for fault injection.
async fn push_lifecycle_fixture_with_gateway(
    label: &str,
    public_gateway: bool,
) -> PushLifecycleFixture {
    use mp_server::messaging::{
        auth_handlers::register_auth_handlers,
        device_token_handlers::register_postgres_device_token_handlers,
    };
    use mp_server::repository::diesel_impl::DieselDialogRepository;
    use mp_server::services::device_token_envelope::{
        DeviceTokenEnvelopeKeyError, DeviceTokenEnvelopeKeyProvider,
        VaultDeviceTokenEnvelopeKeyProvider,
    };

    struct FixturePushKey;

    impl DeviceTokenEnvelopeKeyProvider for FixturePushKey {
        /// Supplies the ephemeral envelope key used by the acceptance registrar.
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((1, [0x6f; 32]))
        }

        /// Resolves the same key for idempotent token registration.
        fn resolve_key(&self, version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (version == 1)
                .then_some([0x6f; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    let (fixture, url) = Base::with_database_url(label);
    let tenant_id: Uuid = pg_test_db::DEFAULT_TEST_TENANT.parse().unwrap();
    let app_id = fixture.app_id;
    fixture.exec(&format!(
        "INSERT INTO public.tenants(id,name,domain)
         VALUES ('{tenant_id}','Push SDK','push-sdk.example') ON CONFLICT DO NOTHING"
    ));
    let im_pool = Pool::builder()
        .max_size(3)
        .build(ConnectionManager::<PgConnection>::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
    // The identity pool writes the public tables while the gateway resolves
    // the IM tables through the database's ab_im, public search path.
    let auth_pool = Pool::builder()
        .max_size(3)
        .build(ConnectionManager::<PgConnection>::new(format!(
            "{url}&options=-c%20search_path%3Dpublic"
        )))
        .unwrap();
    let refresh = Arc::new(DieselAuthRefreshSessionRepository::new(auth_pool));
    let endpoints = Arc::new(
        mp_server::repository::diesel_impl::DieselDeviceTokenEndpointRepository::new(
            im_pool.clone(),
        ),
    );
    let auth = Arc::new(
        AuthService::new()
            .with_refresh_session_repository(refresh.clone())
            .with_auth_session_outbox_repository(refresh.clone())
            .with_device_token_endpoint_cleanup(endpoints.clone()),
    );
    let mut protocol = ProtocolServer::new_with_storage(
        ProtocolServerConfig {
            wire2_envelope_hosts: vec![Wire2EnvelopeHost {
                app_ref: ENVELOPE_APP_REF.into(),
                app_id,
                tenant_id,
            }],
            ..Default::default()
        },
        Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        ))),
    )
    .await
    .unwrap();
    let db = Arc::new(DatabaseManager::with_diesel_pool(fixture.pool.clone()));
    let vault_available = Arc::new(AtomicBool::new(true));
    let vault = public_gateway.then(|| {
        use actix_web::{web, App, HttpRequest, HttpResponse};
        use base64::Engine as _;
        let key = base64::engine::general_purpose::STANDARD.encode([0x6f; 32]);
        let available = vault_available.clone();
        actix_test::start(move || {
            let key = key.clone();
            let available = available.clone();
            App::new().route(
                "/v1/secret/data/fixture-device-tokens",
                web::get().to(move |request: HttpRequest| {
                    let key = key.clone();
                    let available = available.clone();
                    async move {
                        assert_eq!(
                            request
                                .headers()
                                .get("x-vault-token")
                                .unwrap()
                                .to_str()
                                .unwrap(),
                            "fixture-vault-token"
                        );
                        if !available.load(Ordering::Relaxed) {
                            return HttpResponse::ServiceUnavailable().finish();
                        }
                        HttpResponse::Ok().json(serde_json::json!({
                            "data": { "data": { "current_version": 1, "keys": { "1": key } } }
                        }))
                    }
                }),
            )
        })
    });
    let pinned = if public_gateway {
        protocol.set_device_profile_pool(im_pool.clone());
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &vault.as_ref().unwrap().url("/"),
            "secret",
            "fixture-device-tokens",
            "fixture-vault-token",
            None,
        )
        .unwrap();
        protocol.set_device_token_key_provider(Arc::new(provider));
        super::wire2_socket::register_public_gateway(&mut protocol, db).await;
        protocol
            .message_server()
            .read()
            .await
            .key_manager()
            .pinned_key()
            .unwrap()
    } else {
        protocol.set_auth_service(auth.clone());
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        assert!(register_postgres_device_token_handlers(
            &mut registry,
            im_pool.clone(),
            Arc::new(FixturePushKey),
        ));
        register_auth_handlers(&mut registry, auth);
        let mut server = protocol.message_server().write().await;
        let pinned = server.key_manager().pinned_key().unwrap();
        for handler in registry.take_handlers() {
            server.rpc_server_mut().register_handler(handler);
        }
        server.rpc_server_mut().register_handler(Box::new(
            UpdatesGetStateHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        server.rpc_server_mut().register_handler(Box::new(
            UpdatesGetDifferenceHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        server
            .rpc_server_mut()
            .register_handler(Box::new(MessagesGetDialogsHandler::new(
                Arc::new(DieselDialogRepository::new(im_pool.clone())),
                Arc::new(DieselChatRepository::new(im_pool.clone())),
                Arc::new(DieselChannelRepository::new(im_pool.clone())),
                Arc::new(DieselChannelParticipantRepository::new(im_pool.clone())),
                Arc::new(DieselMessageRepository::new(im_pool.clone())),
                Arc::new(DieselTenantAppMappingRepository::new(im_pool)),
            )));
        pinned
    };
    let protocol = Arc::new(protocol);
    let server = start_socket_server(protocol.clone()).await;
    PushLifecycleFixture {
        db: fixture,
        tenant_id,
        endpoints,
        refresh,
        protocol,
        server,
        pinned,
        vault,
        vault_available,
    }
}

/// Uses the SDK's real socket to register, rotate and remove a device token before logout.
#[actix_rt::test]
async fn should_unregister_rotated_push_token_via_sdk_before_wire2_logout() {
    use mp_sdk_core::PushTokenProvider;
    use mp_server::repository::{
        AuthRefreshSessionRepository, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
        DeviceTokenOwnerRelation,
    };
    use sha2::{Digest, Sha256};
    let PushLifecycleFixture {
        db,
        tenant_id,
        endpoints: repository,
        refresh,
        server,
        pinned,
        vault,
        vault_available,
        ..
    } = push_lifecycle_fixture_with_gateway("sdk_push_logout", true).await;
    let app_id = db.app_id;
    let private_key = [0x6c; 32];
    let scope = AuthSessionScope {
        tenant_id,
        app_id,
        user_id: RECIPIENT,
        device_id: wire2::device_id_for_static_key(&wire2::keys::x25519_public(&private_key)),
        protocol_session_id: RECIPIENT,
        auth_session_id: Uuid::now_v7(),
    };
    let token = issue_test_login(refresh.as_ref(), &scope).await;
    let dir = tempfile::tempdir().unwrap();
    let connected = connect_sdk(
        &server.url("/ws").replacen("http://", "ws://", 1),
        pinned,
        &scope,
        private_key,
        token,
        &dir.path().join("push.sqlite"),
    )
    .await;

    let provider = PushTokenProvider::Fcm;
    let first = "wire2-sdk-push-original";
    let replacement = "wire2-sdk-push-replacement";
    connected
        .api
        .register_push_token(provider, first.into())
        .await
        .unwrap();
    connected
        .api
        .register_push_token(provider, replacement.into())
        .await
        .unwrap();
    let owner = DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id,
        owner: DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        },
    };
    let endpoints = repository.list_for_owner(&owner).await.unwrap();
    let [current] = endpoints.as_slice() else {
        panic!("the SDK rotation leaves exactly one current endpoint");
    };
    assert_eq!(
        current.key.token_hash,
        format!("{:x}", Sha256::digest(replacement.as_bytes()))
    );
    assert!(!current
        .encrypted_token
        .windows(replacement.len())
        .any(|bytes| bytes == replacement.as_bytes()));

    vault_available.store(false, Ordering::Relaxed);
    let unavailable = connected
        .api
        .register_push_token(provider, "wire2-sdk-push-during-vault-outage".into())
        .await
        .unwrap_err();
    assert!(
        matches!(unavailable, mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 503, ref message }, .. } if message.ends_with("DEVICE_TOKEN_KEY_UNAVAILABLE")),
        "{unavailable:?}"
    );
    let after_failure = repository.list_for_owner(&owner).await.unwrap();
    assert_eq!(after_failure.len(), 1);
    assert_eq!(after_failure[0].key.token_hash, current.key.token_hash);

    connected
        .store
        .insert_pending_request(1, "messages.sendMessage", &[1], 10, None)
        .await
        .unwrap();
    connected
        .api
        .logout()
        .await
        .expect("the SDK must accept the server's successful logout acknowledgement");
    assert!(connected
        .store
        .get_pending_requests()
        .await
        .unwrap()
        .is_empty());
    assert!(repository.list_for_owner(&owner).await.unwrap().is_empty());
    assert!(refresh
        .find_active_by_scope(&scope)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        db.count("SELECT count(*) AS n WHERE pg_catalog.to_regclass('ab_im.auth_refresh_sessions') IS NOT NULL"),
        0,
        "IM must not create a second copy of the identity refresh-session table"
    );
    connected.runtime.disconnect().await.unwrap();
    vault_available.store(true, Ordering::Relaxed);
    // Drive the exported native host object on the same WebSocket gateway with a new login.
    let host_key = [0x6d; 32];
    let host_scope = AuthSessionScope {
        device_id: wire2::device_id_for_static_key(&wire2::keys::x25519_public(&host_key)),
        protocol_session_id: RECIPIENT + 1,
        auth_session_id: Uuid::now_v7(),
        ..scope
    };
    let credentials = serde_json::json!({
        "token": issue_test_login(refresh.as_ref(), &host_scope).await,
        "wire2_app_ref": ENVELOPE_APP_REF,
        "wire2_device_key": hex::encode(host_key),
        "wire2_server_public_key": hex::encode(pinned.public),
    })
    .to_string();
    let address = server.url("/ws");
    let host = tokio::spawn(async move {
        mp_sdk_ffi::ImClient::create(app_id, address, credentials)
            .await
            .unwrap()
    })
    .await
    .unwrap();
    let host = Arc::new(host);
    let owner = DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id,
        owner: DeviceTokenOwnerRelation {
            user_id: host_scope.user_id,
            device_id: host_scope.device_id,
        },
    };
    let register = |token: &'static str| {
        let host = host.clone();
        tokio::spawn(async move {
            host.register_push_token(mp_sdk_ffi::ImPushTokenProvider::Fcm, token.into())
                .await
                .unwrap();
        })
    };
    register("native-host-first-token").await.unwrap();
    let first = repository
        .list_for_owner(&owner)
        .await
        .unwrap()
        .pop()
        .unwrap();
    register("native-host-current-token").await.unwrap();
    let rows = repository.list_for_owner(&owner).await.unwrap();
    let [current] = rows.as_slice() else {
        panic!("one current native host token");
    };
    assert_eq!(
        current.key.token_hash,
        format!("{:x}", Sha256::digest(b"native-host-current-token"))
    );
    assert!(repository.find(&first.key).await.unwrap().is_none());
    tokio::spawn(async move {
        host.on_host_logout().await.unwrap();
        host.on_host_logout().await.unwrap();
        assert!(matches!(
            host.register_push_token(mp_sdk_ffi::ImPushTokenProvider::Fcm, "after-logout".into())
                .await,
            Err(mp_sdk_ffi::SdkError::NotInitialized { .. })
        ));
    })
    .await
    .unwrap();
    assert!(repository.list_for_owner(&owner).await.unwrap().is_empty());
    assert!(refresh
        .find_active_by_scope(&host_scope)
        .await
        .unwrap()
        .is_none());

    // One host credential per account, with the same authenticated physical device.
    let primary_scope = AuthSessionScope {
        protocol_session_id: host_scope.protocol_session_id + 3,
        auth_session_id: Uuid::now_v7(),
        ..host_scope
    };
    let sibling_scope = AuthSessionScope {
        user_id: SENDER,
        protocol_session_id: primary_scope.protocol_session_id + 1,
        auth_session_id: Uuid::now_v7(),
        ..primary_scope
    };
    let connect_host = |token: String| {
        let address = server.url("/ws");
        let credentials = serde_json::json!({
            "token": token,
            "wire2_app_ref": ENVELOPE_APP_REF,
            "wire2_device_key": hex::encode(host_key),
            "wire2_server_public_key": hex::encode(pinned.public),
        })
        .to_string();
        tokio::spawn(async move {
            Arc::new(
                mp_sdk_ffi::ImClient::create(app_id, address, credentials)
                    .await
                    .unwrap(),
            )
        })
    };
    let primary = connect_host(issue_test_login(refresh.as_ref(), &primary_scope).await)
        .await
        .unwrap();
    let sibling_owner = DeviceTokenEndpointOwnerScope {
        owner: DeviceTokenOwnerRelation {
            user_id: sibling_scope.user_id,
            device_id: sibling_scope.device_id,
        },
        ..owner
    };
    let register_shared = |host: Arc<mp_sdk_ffi::ImClient>, provider, token: &'static str| {
        tokio::spawn(async move {
            host.register_push_token(provider, token.into())
                .await
                .expect("the SDK must use the server-verified same-device owners");
        })
    };
    let fcm = mp_sdk_ffi::ImPushTokenProvider::Fcm;
    register_shared(primary.clone(), fcm, "native-shared-host-first-token")
        .await
        .unwrap();
    let before_sibling = repository
        .list_for_owner(&owner)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(before_sibling.owner_snapshot, [owner.owner].into());
    let sibling = connect_host(issue_test_login(refresh.as_ref(), &sibling_scope).await)
        .await
        .unwrap();
    register_shared(primary.clone(), fcm, "native-shared-host-first-token")
        .await
        .unwrap();
    let first = repository
        .list_for_owner(&owner)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        first.owner_snapshot,
        [owner.owner, sibling_owner.owner].into_iter().collect()
    );
    assert_eq!(before_sibling.key, first.key);
    assert!(first.version > before_sibling.version);
    register_shared(sibling.clone(), fcm, "native-shared-host-current-token")
        .await
        .unwrap();
    let shared = repository
        .list_for_owner(&sibling_owner)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        shared.key.token_hash,
        format!("{:x}", Sha256::digest(b"native-shared-host-current-token"))
    );
    assert_eq!(shared.owner_snapshot, first.owner_snapshot);
    assert!(repository.find(&first.key).await.unwrap().is_none());
    register_shared(
        primary.clone(),
        mp_sdk_ffi::ImPushTokenProvider::ApnsSandbox,
        "native-shared-host-sandbox-token",
    )
    .await
    .unwrap();

    tokio::spawn(async move { primary.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    assert!(repository.list_for_owner(&owner).await.unwrap().is_empty());
    let remaining = repository.find(&shared.key).await.unwrap().unwrap();
    assert_eq!(
        remaining.owner_snapshot,
        [sibling_owner.owner].into_iter().collect()
    );
    assert!(refresh
        .find_active_by_scope(&primary_scope)
        .await
        .unwrap()
        .is_none());
    assert!(refresh
        .find_active_by_scope(&sibling_scope)
        .await
        .unwrap()
        .is_some());
    tokio::spawn(async move { sibling.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    assert!(repository.find(&shared.key).await.unwrap().is_none());
    assert!(repository
        .list_for_owner(&sibling_owner)
        .await
        .unwrap()
        .is_empty());
    assert!(refresh
        .find_active_by_scope(&sibling_scope)
        .await
        .unwrap()
        .is_none());

    let dart = std::env::var_os("MP_TEST_NATIVE_IM_DART");
    let browser = std::env::var_os("MP_TEST_WASM_IM_WEB_PKG");
    if dart.is_some() || browser.is_some() {
        seed_sdk_dm_participants(&db, tenant_id, app_id);
    }
    if let Some(dart) = dart {
        use std::{path::Path, process::Stdio};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::process::{ChildStdin, ChildStdout, Command};

        async fn exchange(
            input: &mut ChildStdin,
            output: &mut tokio::io::Lines<BufReader<ChildStdout>>,
            request: serde_json::Value,
            expected: &str,
        ) {
            input
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let line = tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while let Some(line) = output.next_line().await.unwrap() {
                    if let Some(result) = line.strip_prefix("IM_HOST_RESULT ") {
                        return Some(result.to_owned());
                    }
                }
                None
            })
            .await
            .expect("Dart host must answer before the timeout");
            assert_eq!(line.as_deref(), Some(expected));
        }

        let dart_scope = AuthSessionScope {
            protocol_session_id: host_scope.protocol_session_id + 1,
            auth_session_id: Uuid::now_v7(),
            ..host_scope
        };
        let dart_sibling_scope = AuthSessionScope {
            user_id: SENDER,
            protocol_session_id: dart_scope.protocol_session_id + 1,
            auth_session_id: Uuid::now_v7(),
            ..dart_scope
        };
        let dart_sibling =
            connect_host(issue_test_login(refresh.as_ref(), &dart_sibling_scope).await)
                .await
                .unwrap();
        let config = serde_json::json!({
            "appId": app_id,
            "serverUrl": server.url("/ws"),
            "credentials": {
                "token": issue_test_login(refresh.as_ref(), &dart_scope).await,
                "wire2_app_ref": ENVELOPE_APP_REF,
                "wire2_device_key": hex::encode(host_key),
                "wire2_server_public_key": hex::encode(pinned.public),
            },
        });
        let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/bindings-dart");
        let mut child = Command::new(dart)
            .current_dir(package)
            .args([
                "--packages=.dart_tool/package_config.json",
                "tool/im_push_token_smoke.dart",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start the real Dart SDK host");
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        exchange(&mut input, &mut output, config, "ready").await;
        exchange(
            &mut input,
            &mut output,
            serde_json::json!({
                "action":"outbox",
                "conversation":format!("dm:{SENDER}:{RECIPIENT}"),
                "messages":{
                    "019a0000-0000-7000-8000-000000000001":"dart-offline-first",
                    "019a0000-0000-7000-8000-000000000002":"dart-offline-second",
                    "019a0000-0000-7000-8000-000000000003":"dart-offline-third"
                }
            }),
            "outbox-sent",
        )
        .await;
        assert_eq!(
            db.count(&format!(
                "SELECT count(*) AS n FROM ab_im.im_messages
                 WHERE app_id = {app_id} AND sender_user_id = {RECIPIENT}
                   AND conversation_id = 'dm:{SENDER}:{RECIPIENT}'"
            )),
            3,
            "the refreshed Dart host commits each submitted message once"
        );
        exchange(
            &mut input,
            &mut output,
            serde_json::json!({"action":"register","token":"dart-host-original"}),
            "registered",
        )
        .await;
        let first = repository
            .list_for_owner(&owner)
            .await
            .unwrap()
            .pop()
            .unwrap();
        exchange(
            &mut input,
            &mut output,
            serde_json::json!({"action":"register","token":"dart-host-replacement"}),
            "registered",
        )
        .await;
        let endpoints = repository.list_for_owner(&owner).await.unwrap();
        let [current] = endpoints.as_slice() else {
            panic!("one current Dart host endpoint");
        };
        assert_eq!(
            current.owner_snapshot,
            [owner.owner, sibling_owner.owner].into()
        );
        assert_eq!(
            current.key.token_hash,
            format!("{:x}", Sha256::digest(b"dart-host-replacement"))
        );
        assert!(repository.find(&first.key).await.unwrap().is_none());
        exchange(
            &mut input,
            &mut output,
            serde_json::json!({"action":"logout"}),
            "logged-out",
        )
        .await;
        drop(input);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(repository.list_for_owner(&owner).await.unwrap().is_empty());
        let remaining = repository.find(&current.key).await.unwrap().unwrap();
        assert_eq!(remaining.owner_snapshot, [sibling_owner.owner].into());
        assert!(refresh
            .find_active_by_scope(&dart_scope)
            .await
            .unwrap()
            .is_none());
        assert!(refresh
            .find_active_by_scope(&dart_sibling_scope)
            .await
            .unwrap()
            .is_some());
        // This native account only inherited the binding through Dart and never registered locally.
        tokio::spawn(async move { dart_sibling.on_host_logout().await.unwrap() })
            .await
            .unwrap();
        assert!(repository.find(&current.key).await.unwrap().is_none());
    }
    if let Some(package) = browser {
        verify_browser_push_lifecycle(
            &server,
            pinned,
            &refresh,
            repository.as_ref(),
            tenant_id,
            app_id,
            &package,
        )
        .await;
        assert_eq!(
            db.count(&format!(
                "SELECT count(*) AS n FROM ab_im.im_messages
                 WHERE app_id = {app_id} AND sender_user_id = {SENDER}
                   AND conversation_id = 'dm:{SENDER}:{RECIPIENT}'"
            )),
            3,
            "the refreshed browser commits each submitted message once"
        );
    }
    server.stop().await;
    if let Some(vault) = vault {
        vault.stop().await;
    }
}

/// Drives the browser exports against Wire2 and inspects the database after every action.
async fn verify_browser_push_lifecycle(
    server: &actix_test::TestServer,
    pinned: PinnedServerKey,
    refresh: &DieselAuthRefreshSessionRepository,
    endpoints: &dyn mp_server::repository::DeviceTokenEndpointRepository,
    tenant_id: Uuid,
    app_id: i64,
    package: &std::ffi::OsStr,
) {
    use mp_server::repository::{
        AuthRefreshSessionRepository, DeviceTokenEndpointOwnerScope, DeviceTokenOwnerRelation,
    };
    use sha2::{Digest, Sha256};
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::{ChildStdin, ChildStdout, Command};

    /// Checks a single browser result while keeping the fixture alive on the same Wire2 server.
    async fn expect_step(output: &mut tokio::io::Lines<BufReader<ChildStdout>>, step: &str) {
        let line = timeout(Duration::from_secs(30), output.next_line())
            .await
            .expect("browser scenario timed out")
            .unwrap()
            .expect("browser exited without replying");
        let result: serde_json::Value = serde_json::from_str(
            line.strip_prefix("WASM_PUSH_RESULT ")
                .expect("browser result prefix"),
        )
        .unwrap();
        assert_eq!(result["step"], step, "browser operation result {result}");
    }

    /// Sends a single action after checking the previous action's database effects.
    async fn send(input: &mut ChildStdin, request: serde_json::Value) {
        input
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
    }

    let key = [0x73; 32];
    let device_id = wire2::device_id_for_static_key(&wire2::keys::x25519_public(&key));
    let scope = |user_id| AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id,
        protocol_session_id: user_id + 100,
        auth_session_id: Uuid::now_v7(),
    };
    let scopes = [scope(RECIPIENT), scope(SENDER)];
    let mut accounts = Vec::with_capacity(scopes.len());
    for scope in &scopes {
        let auth = serde_json::json!({
            "token": issue_test_login(refresh, scope).await,
            "wire2_app_ref": ENVELOPE_APP_REF,
            "wire2_device_key": hex::encode(key),
            "wire2_server_public_key": hex::encode(pinned.public),
            "wire2_message_envelope_v2": true,
            "device_id": scope.device_id,
            "session_id": scope.protocol_session_id,
            "protocol_user_id": scope.user_id,
            "app_id": scope.app_id,
        });
        accounts.push(serde_json::json!({
            "userId": scope.user_id.to_string(),
            "auth": format!("AUTH_JSON:{auth}"),
        }));
    }
    let harness = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/bindings-wasm/tests/im-push-token-browser.mjs");
    let mut child = Command::new("node")
        .arg(harness)
        .env("MP_TEST_WASM_IM_WEB_PKG", package)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start Web SDK harness");
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    send(
        &mut input,
        serde_json::json!({
            "appId": app_id.to_string(),
            "serverUrl": server.url("/"),
            "accounts": accounts,
        }),
    )
    .await;
    expect_step(&mut output, "ready").await;

    let conversation = format!("dm:{SENDER}:{RECIPIENT}");
    let messages = serde_json::json!([
        [
            "019a0000-0000-7000-8000-000000000001",
            "browser-offline-first"
        ],
        [
            "019a0000-0000-7000-8000-000000000002",
            "browser-offline-second"
        ],
        [
            "019a0000-0000-7000-8000-000000000003",
            "browser-offline-third"
        ]
    ]);
    send(
        &mut input,
        serde_json::json!({"account":1,"action":"queue-offline","conversation":conversation,"messages":messages}),
    )
    .await;
    expect_step(&mut output, "queued").await;
    expect_step(&mut output, "ready").await;
    send(
        &mut input,
        serde_json::json!({"account":1,"action":"verify-outbox","conversation":conversation,"messages":messages}),
    )
    .await;
    expect_step(&mut output, "outbox-sent").await;

    let owners = scopes
        .each_ref()
        .map(|scope| DeviceTokenEndpointOwnerScope {
            tenant_id,
            app_id,
            owner: DeviceTokenOwnerRelation {
                user_id: scope.user_id,
                device_id,
            },
        });
    send(
        &mut input,
        serde_json::json!({"account":0,"action":"register","token":"browser-push-first"}),
    )
    .await;
    expect_step(&mut output, "registered").await;
    let first = endpoints
        .list_for_owner(&owners[0])
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        first.owner_snapshot,
        [owners[0].owner, owners[1].owner].into()
    );

    send(
        &mut input,
        serde_json::json!({"account":1,"action":"register","token":"browser-push-current"}),
    )
    .await;
    expect_step(&mut output, "registered").await;
    let active = endpoints.list_for_owner(&owners[1]).await.unwrap();
    let [current] = active.as_slice() else {
        panic!("one current browser endpoint");
    };
    assert_eq!(
        current.key.token_hash,
        format!("{:x}", Sha256::digest(b"browser-push-current"))
    );
    assert!(endpoints.find(&first.key).await.unwrap().is_none());

    send(
        &mut input,
        serde_json::json!({"account":0,"action":"logout"}),
    )
    .await;
    expect_step(&mut output, "logged-out").await;
    assert!(endpoints
        .list_for_owner(&owners[0])
        .await
        .unwrap()
        .is_empty());
    let surviving = endpoints.find(&current.key).await.unwrap().unwrap();
    assert_eq!(surviving.owner_snapshot, [owners[1].owner].into());
    assert!(refresh
        .find_active_by_scope(&scopes[0])
        .await
        .unwrap()
        .is_none());
    assert!(refresh
        .find_active_by_scope(&scopes[1])
        .await
        .unwrap()
        .is_some());
    send(
        &mut input,
        serde_json::json!({"account":1,"action":"logout"}),
    )
    .await;
    expect_step(&mut output, "logged-out").await;
    assert!(endpoints.find(&current.key).await.unwrap().is_none());
    assert!(refresh
        .find_active_by_scope(&scopes[1])
        .await
        .unwrap()
        .is_none());
    drop(input);
    expect_step(&mut output, "finished").await;
    assert!(timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}

/// Holds the replacement after owner verification while the sibling logs out through Wire2.
#[actix_rt::test]
async fn should_not_restore_logged_out_owner_when_wire2_registration_was_in_flight() {
    use diesel::{connection::SimpleConnection, prelude::*};
    use mp_sdk_ffi::{ImClient, ImPushTokenProvider};
    use mp_server::repository::{
        AuthRefreshSessionRepository, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
        DeviceTokenOwnerRelation,
    };

    #[derive(QueryableByName)]
    struct LockState {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        waiting: bool,
    }

    let PushLifecycleFixture {
        db,
        tenant_id,
        endpoints,
        refresh,
        server,
        pinned,
        ..
    } = push_lifecycle_fixture("sdk_push_logout_race").await;
    let app_id = db.app_id;
    let key = [0x6e; 32];
    let device_id = wire2::device_id_for_static_key(&wire2::keys::x25519_public(&key));
    let scope = |user_id| AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id,
        protocol_session_id: user_id,
        auth_session_id: Uuid::now_v7(),
    };
    let owner = |user_id| DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id,
        owner: DeviceTokenOwnerRelation { user_id, device_id },
    };
    let connect = |token| {
        let address = server.url("/ws");
        let credentials = serde_json::json!({
            "token": token,
            "wire2_app_ref": ENVELOPE_APP_REF,
            "wire2_device_key": hex::encode(key),
            "wire2_server_public_key": hex::encode(pinned.public),
        })
        .to_string();
        tokio::spawn(async move {
            ImClient::create(app_id, address, credentials)
                .await
                .unwrap()
        })
    };
    let departing_scope = scope(RECIPIENT);
    let keeping_scope = scope(SENDER);
    let departing = connect(issue_test_login(refresh.as_ref(), &departing_scope).await)
        .await
        .unwrap();
    let keeping = connect(issue_test_login(refresh.as_ref(), &keeping_scope).await)
        .await
        .unwrap();
    let keeping = tokio::spawn(async move {
        keeping
            .register_push_token(ImPushTokenProvider::Fcm, "shared-original".into())
            .await
            .unwrap();
        keeping
    })
    .await
    .unwrap();
    assert_eq!(
        endpoints
            .list_for_owner(&owner(RECIPIENT))
            .await
            .unwrap()
            .len(),
        1
    );

    let mut blocker = db.pool.get().unwrap();
    let mut observer = db.pool.get().unwrap();
    blocker.batch_execute("BEGIN").unwrap();
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind::<diesel::sql_types::Text, _>(format!(
            "im:device-token:{tenant_id}:{app_id}:{device_id}:2:false"
        ))
        .execute(&mut blocker)
        .unwrap();
    let rotation = tokio::spawn(async move {
        keeping
            .register_push_token(ImPushTokenProvider::Fcm, "shared-rotated".into())
            .await
            .unwrap();
        keeping
    });
    timeout(Duration::from_secs(3), async {
        loop {
            let state: LockState = diesel::sql_query(
                "SELECT EXISTS (SELECT 1 FROM pg_locks
                 WHERE locktype = 'advisory' AND NOT granted
                   AND pid IN (SELECT pid FROM pg_stat_activity WHERE datname = current_database())
                ) AS waiting",
            )
            .get_result(&mut observer)
            .unwrap();
            if state.waiting {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the real PostgreSQL rotation reached the device slot after verifying its owners");
    tokio::spawn(async move { departing.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    assert!(refresh
        .find_active_by_scope(&departing_scope)
        .await
        .unwrap()
        .is_none());
    blocker.batch_execute("COMMIT").unwrap();
    let keeping = rotation.await.unwrap();
    let rows = endpoints.list_for_owner(&owner(SENDER)).await.unwrap();
    let [active] = rows.as_slice() else {
        panic!("the remaining account must have one current endpoint");
    };
    assert_eq!(
        active.owner_snapshot,
        [owner(SENDER).owner].into(),
        "registration must not restore a sibling whose logout completed before the rotation"
    );
    assert!(endpoints
        .list_for_owner(&owner(RECIPIENT))
        .await
        .unwrap()
        .is_empty());
    tokio::spawn(async move { keeping.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    server.stop().await;
}

/// Forces a shared token rotation to finish while the departing account's revoke is blocked.
#[actix_rt::test]
async fn should_remove_owner_when_wire2_rotation_finishes_before_revocation() {
    use diesel::{connection::SimpleConnection, prelude::*, sql_types};
    use mp_sdk_ffi::ImPushTokenProvider;
    use mp_server::repository::{
        AuthRefreshSessionRepository, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
        DeviceTokenOwnerRelation,
    };

    #[derive(QueryableByName)]
    struct BackendPid {
        #[diesel(sql_type = sql_types::Integer)]
        pid: i32,
    }

    #[derive(QueryableByName)]
    struct LockState {
        #[diesel(sql_type = sql_types::Bool)]
        waiting: bool,
    }

    let fixture = push_lifecycle_fixture("sdk_push_revoke_race").await;
    // Separate Wire2 listeners run the two requests independently.
    let other_server = start_socket_server(fixture.protocol.clone()).await;
    let (departing_scope, departing) = fixture
        .open_native(&fixture.server, RECIPIENT, [0x6f; 32])
        .await;
    let (_, keeping) = fixture.open_native(&other_server, SENDER, [0x6f; 32]).await;
    let owner = |user_id| DeviceTokenEndpointOwnerScope {
        tenant_id: departing_scope.tenant_id,
        app_id: departing_scope.app_id,
        owner: DeviceTokenOwnerRelation {
            user_id,
            device_id: departing_scope.device_id,
        },
    };
    let keeping = tokio::spawn(async move {
        keeping
            .register_push_token(ImPushTokenProvider::Fcm, "shared-original".into())
            .await
            .unwrap();
        keeping
    })
    .await
    .unwrap();
    assert_eq!(
        fixture
            .endpoints
            .list_for_owner(&owner(RECIPIENT))
            .await
            .unwrap()
            .len(),
        1
    );

    let mut blocker = fixture.db.pool.get().unwrap();
    let mut observer = fixture.db.pool.get().unwrap();
    blocker.batch_execute("BEGIN").unwrap();
    let pid: BackendPid = diesel::sql_query("SELECT pg_backend_pid() AS pid")
        .get_result(&mut blocker)
        .unwrap();
    assert_eq!(
        diesel::sql_query(
            "SELECT auth_session_id FROM public.auth_refresh_sessions
             WHERE auth_session_id = $1 AND revoked_at IS NULL FOR UPDATE",
        )
        .bind::<sql_types::Uuid, _>(departing_scope.auth_session_id)
        .execute(&mut blocker)
        .unwrap(),
        1
    );
    let logout = tokio::spawn(async move { departing.on_host_logout().await.unwrap() });
    timeout(Duration::from_secs(3), async {
        loop {
            let state: LockState = diesel::sql_query(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                 WHERE datname = current_database() AND $1 = ANY(pg_blocking_pids(pid))
                ) AS waiting",
            )
            .bind::<sql_types::Integer, _>(pid.pid)
            .get_result(&mut observer)
            .unwrap();
            if state.waiting {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the host exit must reach the refresh session row locked by the fixture");
    let keeping = tokio::spawn(async move {
        keeping
            .register_push_token(ImPushTokenProvider::Fcm, "shared-while-exiting".into())
            .await
            .unwrap();
        keeping
    })
    .await
    .unwrap();
    blocker.batch_execute("COMMIT").unwrap();
    logout.await.unwrap();
    assert!(fixture
        .refresh
        .find_active_by_scope(&departing_scope)
        .await
        .unwrap()
        .is_none());
    let rows = fixture
        .endpoints
        .list_for_owner(&owner(SENDER))
        .await
        .unwrap();
    let [current] = rows.as_slice() else {
        panic!("the active sibling has exactly one current endpoint");
    };
    assert_eq!(
        current.owner_snapshot,
        [owner(SENDER).owner].into(),
        "logout must remove an owner included by a registration that finished before revocation"
    );
    assert!(fixture
        .endpoints
        .list_for_owner(&owner(RECIPIENT))
        .await
        .unwrap()
        .is_empty());
    tokio::spawn(async move { keeping.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    other_server.stop().await;
    fixture.server.stop().await;
}

/// Recovers the device relation after an interruption directly after durable revocation.
#[actix_rt::test]
async fn should_recover_push_unbind_from_pending_session_logout() {
    use mp_sdk_ffi::ImPushTokenProvider;
    use mp_server::repository::{
        AuthSessionOutboxEventKind, AuthSessionOutboxRepository, AuthSessionOutboxStatus,
        DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
    };
    use mp_server::services::AuthSessionOutboxDispatcher;

    let fixture = push_lifecycle_fixture("sdk_push_logout_recovery").await;
    let (departing_scope, departing) = fixture
        .open_native(&fixture.server, RECIPIENT, [0x70; 32])
        .await;
    let (_, keeping) = fixture
        .open_native(&fixture.server, SENDER, [0x70; 32])
        .await;
    let owner = |user_id| DeviceTokenEndpointOwnerScope {
        tenant_id: departing_scope.tenant_id,
        app_id: departing_scope.app_id,
        owner: DeviceTokenOwnerRelation {
            user_id,
            device_id: departing_scope.device_id,
        },
    };
    let keeping = tokio::spawn(async move {
        keeping
            .register_push_token(ImPushTokenProvider::Fcm, "shared-pending-cleanup".into())
            .await
            .unwrap();
        keeping
    })
    .await
    .unwrap();

    // This is the same transaction as a host logout. A process interrupted at
    // its return has persisted revocation and has yet to unbind the endpoint.
    assert!(fixture
        .refresh
        .revoke_current_session_with_outbox(&departing_scope, "self_logout")
        .await
        .unwrap());
    let events = fixture
        .refresh
        .list_by_authorization_session(departing_scope.app_id, departing_scope.auth_session_id)
        .await
        .unwrap();
    assert!(events.iter().any(|event| event.event_kind
        == AuthSessionOutboxEventKind::DeviceLogout
        && event.status == AuthSessionOutboxStatus::Pending));
    assert_eq!(
        fixture
            .endpoints
            .list_for_owner(&owner(RECIPIENT))
            .await
            .unwrap()
            .len(),
        1
    );

    let dispatcher =
        AuthSessionOutboxDispatcher::new(fixture.refresh.clone(), fixture.db.manager.clone())
            .with_device_token_logout_cleanup(fixture.endpoints.clone(), fixture.refresh.clone());
    let now = chrono::Utc::now() + chrono::Duration::seconds(1);
    fixture
        .db
        .exec("REVOKE SELECT ON ab_im.device_token_endpoint_owners FROM ab_im_app");
    assert_eq!(dispatcher.dispatch_due(now, 8).await.unwrap(), 1);
    let retry = fixture
        .refresh
        .list_by_authorization_session(departing_scope.app_id, departing_scope.auth_session_id)
        .await
        .unwrap()
        .into_iter()
        .find(|event| event.event_kind == AuthSessionOutboxEventKind::DeviceLogout)
        .unwrap();
    assert_eq!(retry.status, AuthSessionOutboxStatus::Pending);
    assert_eq!(retry.retry_count, 1);
    fixture
        .db
        .exec("GRANT SELECT ON ab_im.device_token_endpoint_owners TO ab_im_app");
    assert_eq!(dispatcher.dispatch_due(now, 8).await.unwrap(), 0);
    let retry_at = now + chrono::Duration::seconds(6);
    assert_eq!(dispatcher.dispatch_due(retry_at, 8).await.unwrap(), 1);
    assert!(
        fixture.endpoints.list_for_owner(&owner(RECIPIENT)).await.unwrap().is_empty(),
        "the restarted dispatcher must detach the revoked account before acknowledging device logout"
    );
    let owners = fixture
        .endpoints
        .list_for_owner(&owner(SENDER))
        .await
        .unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner_snapshot, [owner(SENDER).owner].into());
    assert_eq!(dispatcher.dispatch_due(retry_at, 8).await.unwrap(), 0);
    drop(departing);
    tokio::spawn(async move { keeping.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    fixture.server.stop().await;
}

/// A pending historical logout must preserve an endpoint used by a new login.
#[actix_rt::test]
async fn should_preserve_replacement_login_when_replaying_device_logout() {
    use mp_sdk_ffi::ImPushTokenProvider;
    use mp_server::repository::{
        AuthSessionOutboxRepository, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
        DeviceTokenOwnerRelation,
    };
    use mp_server::services::AuthSessionOutboxDispatcher;

    let fixture = push_lifecycle_fixture("sdk_push_replacement_login").await;
    let key = [0x71; 32];
    let (old_scope, old_client) = fixture.open_native(&fixture.server, RECIPIENT, key).await;
    tokio::spawn(async move {
        old_client
            .register_push_token(ImPushTokenProvider::Fcm, "before-relogin".into())
            .await
            .unwrap();
    })
    .await
    .unwrap();
    assert!(fixture
        .refresh
        .revoke_current_session_with_outbox(&old_scope, "self_logout")
        .await
        .unwrap());
    let (replacement_scope, replacement) =
        fixture.open_native(&fixture.server, RECIPIENT, key).await;
    assert_ne!(old_scope.auth_session_id, replacement_scope.auth_session_id);
    let replacement = tokio::spawn(async move {
        replacement
            .register_push_token(ImPushTokenProvider::Fcm, "replacement-login".into())
            .await
            .unwrap();
        replacement
    })
    .await
    .unwrap();
    let owner = DeviceTokenEndpointOwnerScope {
        tenant_id: replacement_scope.tenant_id,
        app_id: replacement_scope.app_id,
        owner: DeviceTokenOwnerRelation {
            user_id: replacement_scope.user_id,
            device_id: replacement_scope.device_id,
        },
    };
    let before_replay = fixture.endpoints.list_for_owner(&owner).await.unwrap();
    assert_eq!(before_replay.len(), 1);
    let dispatcher =
        AuthSessionOutboxDispatcher::new(fixture.refresh.clone(), fixture.db.manager.clone())
            .with_device_token_logout_cleanup(fixture.endpoints.clone(), fixture.refresh.clone());
    let now = chrono::Utc::now() + chrono::Duration::seconds(1);
    assert_eq!(dispatcher.dispatch_due(now, 8).await.unwrap(), 2);
    assert_eq!(
        fixture.endpoints.list_for_owner(&owner).await.unwrap(),
        before_replay
    );
    tokio::spawn(async move { replacement.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    fixture.server.stop().await;
}

/// Replays a registration that committed after its owner proof became stale.
#[actix_rt::test]
async fn should_recover_stale_registration_from_endpoint_outbox() {
    use mp_sdk_ffi::ImPushTokenProvider;
    use mp_server::repository::{
        AuthSessionOutboxRepository, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
        DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint,
    };
    use mp_server::services::{
        AuthSessionOutboxDispatcher, DeviceTokenEndpointInvalidation,
        DeviceTokenEndpointInvalidationPublisher, DeviceTokenEndpointOutboxDispatcher,
    };

    struct TestInvalidationPublisher;
    #[async_trait::async_trait]
    impl DeviceTokenEndpointInvalidationPublisher for TestInvalidationPublisher {
        /// Acknowledges the test invalidation after its durable preparation.
        async fn publish(&self, _event: DeviceTokenEndpointInvalidation) -> Result<(), String> {
            Ok(())
        }
    }

    let fixture = push_lifecycle_fixture("sdk_push_register_recovery").await;
    let (departing_scope, departing) = fixture
        .open_native(&fixture.server, RECIPIENT, [0x72; 32])
        .await;
    let (_, keeping) = fixture
        .open_native(&fixture.server, SENDER, [0x72; 32])
        .await;
    let owner = |user_id| DeviceTokenEndpointOwnerScope {
        tenant_id: departing_scope.tenant_id,
        app_id: departing_scope.app_id,
        owner: DeviceTokenOwnerRelation {
            user_id,
            device_id: departing_scope.device_id,
        },
    };
    let keeping = tokio::spawn(async move {
        keeping
            .register_push_token(
                ImPushTokenProvider::Fcm,
                "shared-before-registration-interruption".into(),
            )
            .await
            .unwrap();
        keeping
    })
    .await
    .unwrap();
    let captured = fixture
        .endpoints
        .list_for_owner(&owner(SENDER))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(captured.owner_snapshot.len(), 2);

    assert!(fixture
        .refresh
        .revoke_current_session_with_outbox(&departing_scope, "self_logout")
        .await
        .unwrap());
    let auth_dispatcher =
        AuthSessionOutboxDispatcher::new(fixture.refresh.clone(), fixture.db.manager.clone())
            .with_device_token_logout_cleanup(fixture.endpoints.clone(), fixture.refresh.clone());
    let dispatcher = DeviceTokenEndpointOutboxDispatcher::new_for_registration_recovery(
        fixture.endpoints.clone(),
        fixture.refresh.clone(),
        Ok(Some(Arc::new(TestInvalidationPublisher))),
    );
    let now = chrono::Utc::now() + chrono::Duration::seconds(1);
    assert_eq!(auth_dispatcher.dispatch_due(now, 8).await.unwrap(), 2);
    assert_eq!(dispatcher.dispatch_due(now, 8).await.unwrap(), 2);
    let current = fixture
        .endpoints
        .find(&captured.key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.owner_snapshot, [owner(SENDER).owner].into());

    // The native register transaction publishes the old proof after logout has
    // been fully dispatched. Simulate interruption before the RPC's recheck.
    let stale = fixture
        .endpoints
        .register_for_device(RegisterDeviceTokenEndpoint {
            key: current.key.clone(),
            encrypted_token: current.encrypted_token,
            token_key_version: current.token_key_version,
            encrypted_secret: current.encrypted_secret,
            secret_key_version: current.secret_key_version,
            no_muted: current.no_muted,
            caller: owner(SENDER).owner,
            owner_snapshot: captured.owner_snapshot,
            expected_version: Some(current.version),
        })
        .await
        .unwrap();
    assert!(stale.owner_snapshot.contains(&owner(RECIPIENT).owner));

    let now = chrono::Utc::now() + chrono::Duration::seconds(1);
    assert_eq!(dispatcher.dispatch_due(now, 8).await.unwrap(), 1);
    let reconciled = fixture.endpoints.find(&stale.key).await.unwrap().unwrap();
    assert_eq!(
        reconciled.owner_snapshot,
        [owner(SENDER).owner].into(),
        "a committed registration must remove any owner revoked before its interrupted recheck"
    );
    assert!(reconciled.version > stale.version);
    assert_eq!(auth_dispatcher.dispatch_due(now, 8).await.unwrap(), 0);
    drop(departing);
    tokio::spawn(async move { keeping.on_host_logout().await.unwrap() })
        .await
        .unwrap();
    fixture.server.stop().await;
}
