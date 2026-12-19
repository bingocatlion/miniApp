//! Authenticated PLAIN messaging over loopback Wire2.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures::{SinkExt, StreamExt};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, uk_update, uk_updates, updates_difference,
    updates_state, user, ApiMethodId, ApiResponse, ConversationKind, ConversationRef,
    MessageEnvelope, MessageKey, MessagesGetDialogsResponse, MessagesGetHistoryRequest,
    MessagesGetHistoryResponse, MessagesSendRequest, MessagesSendResponse, SendResult,
    StoredMessage, SyncState, UkUpdate, UkUpdates, UpdateMessageCtor, UpdatesCtor,
    UpdatesDifference, UpdatesDifferenceEmptyCtor, UpdatesGetDifferenceRequest,
    UpdatesGetDifferenceResponse, UpdatesGetStateResponse, UpdatesState, UpdatesStateCtor, User,
    UserEmptyCtor,
};
use im_protocol::wire2::{
    auth::session_message,
    channel::now_us,
    control::{session_state, SessionState},
    keys::x25519_public,
    uk, Fields, ServerEvent,
};
use mp_sdk_core::{
    im::{
        adapter::ProtocolClientRuntime,
        group::{AccountSession, ProtocolClientRpcTransport},
        outbox::{AppOutboxStatus, NativeImOutbox},
        transport::manager::TransportConfig,
    },
    platform_adapter::TransportType,
};
use prost::Message;
use tokio::{
    net::{TcpListener, TcpStream},
    runtime::Handle,
    sync::{mpsc, oneshot},
    time::sleep,
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        handshake::server::{Request, Response},
        http::StatusCode,
        Message as WsMessage,
    },
};
use uuid::Uuid;

use super::wire2_fixture::{
    connect_fixture_client, connect_fixture_client_with_transport, fixture_endpoint,
    FIXTURE_APP_ID, FIXTURE_APP_REF, FIXTURE_TOKEN,
};

pub(super) const SENDER: i64 = 3301;
pub(super) const RECIPIENT: i64 = 8801;
pub(super) const SENDER_DEVICE: [u8; 32] = [0x52; 32];
pub(super) const RECIPIENT_DEVICE: [u8; 32] = [0x53; 32];
const DM: &str = "dm:3301:8801";

/// Returns the fixture conversation shared by both authenticated endpoints.
pub(super) fn conversation() -> ConversationRef {
    ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: SENDER,
        user_hi: RECIPIENT,
        ..Default::default()
    }
}

/// Rejects exactly the selected number of WebSocket handshakes on a loopback listener.
pub(super) async fn reject_upgrades(listener: &TcpListener, attempts: u32) {
    for _ in 0..attempts {
        let (connection, _) = listener.accept().await.unwrap();
        let rejected = accept_hdr_async(connection, |_: &Request, _: Response| {
            Err(Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .body(None)
                .unwrap())
        })
        .await;
        assert!(rejected.is_err());
    }
}

#[derive(Default)]
pub(super) struct DeliveryLedger {
    submissions: Vec<MessageEnvelope>,
    committed: Vec<StoredMessage>,
    pub(super) live_updates: Option<mpsc::UnboundedSender<StoredMessage>>,
}

impl DeliveryLedger {
    /// Commits once per wire ID and returns the stored receipt for a replay.
    fn submit(&mut self, mut envelope: MessageEnvelope) -> SendResult {
        assert_eq!(envelope.conversation, Some(conversation()));
        self.submissions.push(envelope.clone());
        envelope.sender_user_id = SENDER;
        let recorded = self
            .committed
            .iter()
            .find(|message| message.key.as_ref().unwrap().random_id == envelope.random_id);
        if let Some(stored) = recorded {
            assert_eq!(stored.envelope.as_ref(), Some(&envelope));
            return SendResult {
                key: stored.key.clone(),
                date_ms: stored.date_ms,
                pts: stored.key.as_ref().unwrap().conv_seq,
                duplicate: true,
            };
        }

        let seq = self.committed.len() as i64 + 1;
        let receipt = SendResult {
            key: Some(MessageKey {
                conv_seq: seq,
                random_id: envelope.random_id,
                author_user_id: SENDER,
            }),
            date_ms: 1000 + seq,
            pts: seq,
            duplicate: false,
        };
        let stored = StoredMessage {
            key: receipt.key.clone(),
            envelope: Some(envelope),
            date_ms: receipt.date_ms,
            ..Default::default()
        };
        if let Some(live_updates) = &self.live_updates {
            live_updates.send(stored.clone()).unwrap();
        }
        self.committed.push(stored);
        receipt
    }

    /// Reads a newest-first history page with the server's exclusive position and limit.
    fn history(&self, request: MessagesGetHistoryRequest) -> MessagesGetHistoryResponse {
        assert_eq!(request.conversation, Some(conversation()));
        assert_eq!((request.after_conv_seq, request.around_conv_seq), (0, 0));
        let limit = if request.limit == 0 {
            50
        } else {
            request.limit.clamp(1, 100)
        };
        let messages: Vec<_> = self
            .committed
            .iter()
            .rev()
            .filter(|message| {
                request.before_conv_seq == 0
                    || message.key.as_ref().unwrap().conv_seq < request.before_conv_seq
            })
            .take(limit as usize)
            .cloned()
            .collect();
        let users = if messages.is_empty() {
            Vec::new()
        } else {
            vec![User {
                kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id: SENDER })),
            }]
        };
        MessagesGetHistoryResponse {
            messages,
            users,
            top_conv_seq: self.committed.len() as i64,
            ..Default::default()
        }
    }
}

/// Offers the recipient the committed message and its contiguous account position.
fn message_update(message: StoredMessage) -> UkUpdates {
    let pts = message.key.as_ref().unwrap().conv_seq;
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![UkUpdate {
                kind: Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
                    message: Some(message),
                    pts,
                    pts_count: 1,
                })),
            }],
            ..Default::default()
        })),
    }
}

/// Serves one device using its real Noise key and optionally loses a committed send's reply.
pub(super) async fn serve_delivery_connection(
    stream: TcpStream,
    ledger: &Mutex<DeliveryLedger>,
    user: i64,
    device: [u8; 32],
    lose_receipt_at: Option<usize>,
    mut pushes: Option<mpsc::UnboundedReceiver<StoredMessage>>,
) {
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let mut endpoint = fixture_endpoint(true);
    let baseline = SyncState {
        date: 1,
        ..Default::default()
    };
    loop {
        let incoming = tokio::select! {
            frame = socket.next() => frame,
            Some(stored) = async { pushes.as_mut()?.recv().await } => {
                let session = endpoint.session().expect("live update requires a Noise channel");
                let message = uk::push_message(&message_update(stored));
                for frame in session.seal(&message).unwrap() {
                    socket.send(WsMessage::Binary(frame.into())).await.unwrap();
                }
                continue;
            }
        };
        let Some(Ok(WsMessage::Binary(frame))) = incoming else {
            break;
        };
        let (event, frames) = endpoint.on_frame(&frame, now_us()).unwrap();
        for frame in frames {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        match event {
            ServerEvent::Established {
                session,
                auth,
                app_ref,
                client_static,
                device_id,
                ..
            } => {
                assert_eq!(auth.access_token, FIXTURE_TOKEN);
                assert_eq!(app_ref, FIXTURE_APP_REF);
                assert_eq!(client_static, x25519_public(&device));
                session.set_authenticated(true);
                let ready = session_message(
                    session_state::AUTHENTICATED,
                    &SessionState {
                        account_ref: format!("acct_{user}"),
                        device_ref: format!("dev_{device_id}"),
                        ..Default::default()
                    },
                );
                for frame in session.seal(&ready).unwrap() {
                    socket.send(WsMessage::Binary(frame.into())).await.unwrap();
                }
            }
            ServerEvent::Messages(messages) => {
                let session = endpoint.session().unwrap();
                for message in messages {
                    let Fields::Request { request_id, .. } = message.fields else {
                        continue;
                    };
                    let (_, request) = uk::decode_request(&message).unwrap();
                    assert_eq!(request.app_id, FIXTURE_APP_ID);
                    let body = match ApiMethodId::try_from(request.method_id).unwrap() {
                        ApiMethodId::ApiMessagesSend => {
                            assert_eq!(user, SENDER);
                            let send =
                                MessagesSendRequest::decode(request.params.as_slice()).unwrap();
                            let [envelope]: [MessageEnvelope; 1] =
                                send.envelopes.try_into().unwrap();
                            let (receipt, count) = {
                                let mut ledger = ledger.lock().unwrap();
                                let receipt = ledger.submit(envelope);
                                (receipt, ledger.committed.len())
                            };
                            if lose_receipt_at == Some(count) {
                                socket.close(None).await.unwrap();
                                return;
                            }
                            MessagesSendResponse {
                                results: vec![receipt],
                            }
                            .encode_to_vec()
                        }
                        ApiMethodId::ApiMessagesGethistory => {
                            assert_eq!(user, RECIPIENT);
                            let history =
                                MessagesGetHistoryRequest::decode(request.params.as_slice())
                                    .unwrap();
                            ledger.lock().unwrap().history(history).encode_to_vec()
                        }
                        ApiMethodId::ApiUpdatesGetstate => UpdatesGetStateResponse {
                            result: Some(UpdatesState {
                                kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                                    date: 1,
                                    has_im_state: true,
                                    ..Default::default()
                                })),
                            }),
                            sync_state: Some(baseline.clone()),
                        }
                        .encode_to_vec(),
                        ApiMethodId::ApiUpdatesGetdifference => {
                            let cursor =
                                UpdatesGetDifferenceRequest::decode(request.params.as_slice())
                                    .unwrap();
                            assert_eq!(cursor.from_state, Some(baseline.clone()));
                            UpdatesGetDifferenceResponse {
                                result: Some(UpdatesDifference {
                                    kind: Some(updates_difference::Kind::UpdatesDifferenceEmpty(
                                        UpdatesDifferenceEmptyCtor { date: 1, seq: 0 },
                                    )),
                                }),
                                sync_state: Some(baseline.clone()),
                            }
                            .encode_to_vec()
                        }
                        ApiMethodId::ApiMessagesGetdialogs => MessagesGetDialogsResponse {
                            state: Some(baseline.clone()),
                            ..Default::default()
                        }
                        .encode_to_vec(),

                        other => panic!("unexpected delivery test RPC {other:?}"),
                    };
                    let reply = uk::response_message(
                        request_id,
                        request.method_id,
                        &ApiResponse {
                            request_id: request.request_id,
                            success: true,
                            result: Some(api_response::Result::Data(body)),
                            ..Default::default()
                        },
                    );
                    for frame in session.seal(&reply).unwrap() {
                        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
                    }
                }
            }
            _ => {}
        }
    }
    assert!(
        lose_receipt_at.is_none(),
        "first channel must lose a committed receipt"
    );
}

/// Waits for a retained send result and checks the original position and replay flag.
async fn require_receipt(outbox: &NativeImOutbox, id: Uuid, seq: i64, duplicate: bool) -> i64 {
    loop {
        match outbox.status(id).await.unwrap().unwrap() {
            AppOutboxStatus::Sent(receipt) => {
                assert_eq!(receipt.duplicate, duplicate);
                let key = receipt.key.unwrap();
                assert_eq!(key.conv_seq, seq);
                assert_eq!(key.author_user_id, SENDER);
                return key.random_id;
            }
            AppOutboxStatus::Queued => sleep(Duration::from_millis(5)).await,
            state => panic!("unexpected outbox state {state:?}"),
        }
    }
}

/// Opens the same durable host queue on an authenticated Wire2 runtime.
async fn attach_queue(
    runtime: &ProtocolClientRuntime,
    storage: &tempfile::TempDir,
) -> Arc<NativeImOutbox> {
    runtime.start_receive_loop();
    NativeImOutbox::attach(
        runtime,
        Handle::current(),
        storage.path().to_owned(),
        &["delivery-fixture"],
    )
    .await
    .unwrap()
}

/// Reopens the host queue after a lost receipt and reads the final history from the recipient.
pub(super) async fn verify_delivery(
    before: &[String],
    after: &[String],
    rejected_reconnect_upgrades: u32,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let lost = before.len();
    let (lost_tx, lost_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let ledger = Mutex::new(DeliveryLedger::default());
        let first = listener.accept().await.unwrap().0;
        serve_delivery_connection(first, &ledger, SENDER, SENDER_DEVICE, Some(lost + 1), None)
            .await;
        lost_tx.send(()).unwrap();
        reject_upgrades(&listener, rejected_reconnect_upgrades).await;
        let resumed = listener.accept().await.unwrap().0;
        serve_delivery_connection(resumed, &ledger, SENDER, SENDER_DEVICE, None, None).await;
        let receiver = listener.accept().await.unwrap().0;
        serve_delivery_connection(receiver, &ledger, RECIPIENT, RECIPIENT_DEVICE, None, None).await;
        ledger.into_inner().unwrap()
    });
    let storage = tempfile::tempdir().unwrap();
    let entries: Vec<_> = before
        .iter()
        .map(String::as_str)
        .chain(["committed before losing the receipt"])
        .chain(after.iter().map(String::as_str))
        .chain(["sent live after reconnect"])
        .map(|text| (Uuid::now_v7(), text))
        .collect();
    let (live, replay) = entries.split_last().unwrap();

    let first = connect_fixture_client(url.clone(), SENDER_DEVICE).await;
    let outbox = attach_queue(&first, &storage).await;
    for (index, &(id, text)) in replay[..=lost].iter().enumerate() {
        outbox.queue_text(DM, id, text.to_owned()).await.unwrap();
        if index < lost {
            require_receipt(&outbox, id, (index + 1) as i64, false).await;
        }
    }
    lost_rx.await.unwrap();
    first.disconnect().await.unwrap();
    assert_eq!(
        outbox.status(replay[lost].0).await.unwrap(),
        Some(AppOutboxStatus::Queued)
    );
    for &(id, text) in &replay[lost + 1..] {
        outbox.queue_text(DM, id, text.to_owned()).await.unwrap();
        assert_eq!(
            outbox.status(id).await.unwrap(),
            Some(AppOutboxStatus::Queued)
        );
    }
    drop(outbox);
    drop(first);

    let resumed = connect_fixture_client_with_transport(
        TransportConfig {
            server_url: url.clone(),
            connection_timeout_ms: 1000,
            max_retry_attempts: rejected_reconnect_upgrades + 1,
            initial_retry_delay_ms: 3,
            max_retry_delay_ms: 5,
            enable_fallback: false,
            preferred_transport: Some(TransportType::WebSocket),
            ..TransportConfig::default()
        },
        SENDER_DEVICE,
    )
    .await;
    let reopened = attach_queue(&resumed, &storage).await;
    let mut receipts = Vec::new();
    for (index, &(id, _)) in replay.iter().enumerate() {
        receipts.push(require_receipt(&reopened, id, (index + 1) as i64, index == lost).await);
    }
    let (id, text) = replay[lost];
    reopened.queue_text(DM, id, text.to_owned()).await.unwrap();
    assert_eq!(
        require_receipt(&reopened, id, (lost + 1) as i64, true).await,
        receipts[lost]
    );
    assert!(matches!(
        reopened.queue_text(DM, id, format!("{text}-changed")).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 409, .. },
            ..
        })
    ));
    reopened
        .queue_text(DM, live.0, live.1.to_owned())
        .await
        .unwrap();
    receipts.push(require_receipt(&reopened, live.0, entries.len() as i64, false).await);
    resumed.disconnect().await.unwrap();

    let receiver = connect_fixture_client(url, RECIPIENT_DEVICE).await;
    receiver.start_receive_loop();
    let account = AccountSession::with_transport(
        RECIPIENT,
        Arc::new(ProtocolClientRpcTransport::from_runtime(&receiver)),
    );
    let history = account
        .messages_get_history(MessagesGetHistoryRequest {
            conversation: Some(conversation()),
            limit: 30,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(history.top_conv_seq, entries.len() as i64);
    assert_eq!(history.messages.len(), entries.len());
    for (index, message) in history.messages.into_iter().rev().enumerate() {
        let key = message.key.unwrap();
        assert_eq!(key.conv_seq, (index + 1) as i64);
        assert_eq!(key.random_id, receipts[index]);
        let envelope = message.envelope.unwrap();
        assert_eq!(envelope.sender_user_id, SENDER);
        let Some(message_envelope::Payload::Plain(content)) = envelope.payload else {
            panic!("recipient must receive a PLAIN envelope");
        };
        let Some(message_content::Kind::Text(text)) = content.kind else {
            panic!("recipient must receive the original text");
        };
        assert_eq!(text.text, entries[index].1);
    }
    receiver.disconnect().await.unwrap();

    let ledger = server.await.unwrap();
    assert_eq!(ledger.submissions[lost], ledger.submissions[lost + 1]);
    receipts.insert(lost, receipts[lost]);
    assert_eq!(
        ledger
            .submissions
            .iter()
            .map(|m| m.random_id)
            .collect::<Vec<_>>(),
        receipts
    );
}
