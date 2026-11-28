//! Authenticated PLAIN delivery over loopback Wire2 with one lost receipt.

use std::{sync::Arc, time::Duration};

use futures::{SinkExt, StreamExt};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, ApiMethodId, ApiResponse, ConversationKind,
    ConversationRef, MessageEnvelope, MessageKey, MessagesGetHistoryRequest,
    MessagesGetHistoryResponse, MessagesSendRequest, MessagesSendResponse, SendResult,
    StoredMessage,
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
    SdkError,
};
use prost::Message;
use tokio::{net::TcpListener, runtime::Handle, sync::oneshot, time::sleep};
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

const SENDER: i64 = 3301;
const RECIPIENT: i64 = 8801;
const SENDER_DEVICE: [u8; 32] = [0x52; 32];
const RECIPIENT_DEVICE: [u8; 32] = [0x53; 32];
const DM: &str = "dm:3301:8801";

/// Returns the fixture conversation shared by both authenticated endpoints.
fn conversation() -> ConversationRef {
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
struct DeliveryLedger {
    submissions: Vec<MessageEnvelope>,
    committed: Vec<StoredMessage>,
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
        self.committed.push(StoredMessage {
            key: receipt.key.clone(),
            envelope: Some(envelope),
            date_ms: receipt.date_ms,
            ..Default::default()
        });
        receipt
    }
}

/// Serves one device using its real Noise key and optionally loses a committed send's reply.
async fn serve_delivery_connection(
    listener: &TcpListener,
    ledger: &mut DeliveryLedger,
    user: i64,
    device: [u8; 32],
    lose_receipt_at: Option<usize>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let mut endpoint = fixture_endpoint(true);
    while let Some(Ok(WsMessage::Binary(frame))) = socket.next().await {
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
                            let receipt = ledger.submit(envelope);
                            if lose_receipt_at == Some(ledger.committed.len()) {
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
                            assert_eq!(history.conversation, Some(conversation()));
                            MessagesGetHistoryResponse {
                                messages: ledger.committed.iter().rev().cloned().collect(),
                                top_conv_seq: ledger.committed.len() as i64,
                                ..Default::default()
                            }
                            .encode_to_vec()
                        }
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
        let mut ledger = DeliveryLedger::default();
        serve_delivery_connection(
            &listener,
            &mut ledger,
            SENDER,
            SENDER_DEVICE,
            Some(lost + 1),
        )
        .await;
        lost_tx.send(()).unwrap();
        reject_upgrades(&listener, rejected_reconnect_upgrades).await;
        serve_delivery_connection(&listener, &mut ledger, SENDER, SENDER_DEVICE, None).await;
        serve_delivery_connection(&listener, &mut ledger, RECIPIENT, RECIPIENT_DEVICE, None).await;
        ledger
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
        Err(SdkError::Api { code: 409, .. })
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
