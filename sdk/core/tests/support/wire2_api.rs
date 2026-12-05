//! Public send, live message events and canonical history on a loopback account pair.

use std::sync::{Arc, Mutex};

use im_protocol::protocol::{
    message_content, message_envelope, MessageContent, MessageEnvelope, MessagesGetHistoryRequest,
    MessagesSendRequest, SendResult, TextContent,
};
use mp_sdk_core::{
    im::{
        group::{AccountSession, ProtocolClientRpcTransport},
        sync::updates::{
            native_storage::RusqliteUpdatesStorage, LocalMessage, SdkUpdate, UpdateListener,
            UpdatesConfig, UpdatesStorage,
        },
    },
    sdk_api::SdkApi,
};
use tokio::{net::TcpListener, sync::mpsc};

use super::wire2_delivery::{
    conversation, serve_delivery_connection, DeliveryLedger, RECIPIENT, RECIPIENT_DEVICE, SENDER,
    SENDER_DEVICE,
};
use super::wire2_fixture::{connect_fixture_client, FIXTURE_APP_ID};

/// Captures the public SDK event emitted after the recipient commits the incoming message.
struct LiveMessageEvents(mpsc::UnboundedSender<LocalMessage>);

impl UpdateListener for LiveMessageEvents {
    /// Emits only committed message events for the assertions.
    fn on_update(&self, update: SdkUpdate) {
        if let SdkUpdate::NewMessage { message } = update {
            self.0.send(message).unwrap();
        }
    }
}

/// Uses the public account and updates APIs from authentication through send, push and history.
pub(super) async fn verify_public_messaging_api(texts: &[String], history_limit: i32) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (live_updates, pushes) = mpsc::unbounded_channel();
    let mut ledger = DeliveryLedger::default();
    ledger.live_updates = Some(live_updates);
    let ledger = Mutex::new(ledger);
    let serve = async {
        let receiver = listener.accept().await.unwrap().0;
        let sender = async {
            let stream = listener.accept().await.unwrap().0;
            serve_delivery_connection(stream, &ledger, SENDER, SENDER_DEVICE, None, None).await;
        };
        tokio::join!(
            sender,
            serve_delivery_connection(
                receiver,
                &ledger,
                RECIPIENT,
                RECIPIENT_DEVICE,
                None,
                Some(pushes)
            ),
        );
    };
    let exercise = async {
        let receiver = connect_fixture_client(url.clone(), RECIPIENT_DEVICE).await;
        let storage =
            Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", FIXTURE_APP_ID).unwrap());
        let api = SdkApi::with_updates_runtime(
            storage.clone(),
            Arc::new(ProtocolClientRpcTransport::from_runtime(&receiver)),
            &UpdatesConfig {
                current_user_id: Some(RECIPIENT),
                ..Default::default()
            },
        )
        .with_app_id(FIXTURE_APP_ID);
        let (events, mut received) = mpsc::unbounded_channel();
        let subscription: Arc<dyn UpdateListener> = Arc::new(LiveMessageEvents(events));
        api.register_update_listener(subscription.clone()).unwrap();
        receiver.start_receive_loop();
        api.trigger_updates_sync_once().await.unwrap();

        let sender = connect_fixture_client(url, SENDER_DEVICE).await;
        sender.start_receive_loop();
        let account = AccountSession::from_runtime(SENDER, &sender);
        assert!(account
            .messages_send(MessagesSendRequest::default())
            .await
            .is_err());
        for (index, text) in texts.iter().enumerate() {
            let seq = (index + 1) as i64;
            let envelope = MessageEnvelope {
                version: 1,
                conversation: Some(conversation()),
                random_id: seq,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text: text.clone(),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            };
            let receipt = account
                .messages_send(MessagesSendRequest {
                    envelopes: vec![envelope],
                    ..Default::default()
                })
                .await
                .unwrap();
            let [result]: [SendResult; 1] = receipt.results.try_into().unwrap();
            let key = result.key.unwrap();
            assert_eq!(
                (key.conv_seq, key.random_id, key.author_user_id),
                (seq, seq, SENDER)
            );
            assert!(!result.duplicate);
            let live = received.recv().await.unwrap();
            assert_eq!(
                (live.app_id, live.message_id, live.from_id),
                (FIXTURE_APP_ID, seq, SENDER)
            );
            assert_eq!(live.message_text.as_deref(), Some(text.as_str()));
            assert!(!live.is_outgoing);
            assert!(storage.message_exists(1, SENDER, seq).await.unwrap());
        }

        let request = MessagesGetHistoryRequest {
            conversation: Some(conversation()),
            limit: history_limit,
            ..Default::default()
        };
        let remote = AccountSession::from_runtime(RECIPIENT, &receiver)
            .messages_get_history(request.clone())
            .await
            .unwrap();
        let page = api.get_envelope_history(request.clone()).await.unwrap();
        assert_eq!(page, remote);
        assert_eq!(page.top_conv_seq, texts.len() as i64);
        assert_eq!(page.messages.len(), texts.len().min(history_limit as usize));
        for (position, message) in page.messages.into_iter().enumerate() {
            let index = texts.len() - 1 - position;
            assert_eq!(message.key.unwrap().conv_seq, (index + 1) as i64);
            let envelope = message.envelope.unwrap();
            let Some(message_envelope::Payload::Plain(content)) = envelope.payload else {
                panic!("expected a PLAIN history envelope");
            };
            let Some(message_content::Kind::Text(text)) = content.kind else {
                panic!("expected a text history envelope");
            };
            assert_eq!(text.text, texts[index]);
        }

        api.unregister_update_listener(&subscription).unwrap();
        sender.disconnect().await.unwrap();
        receiver.disconnect().await.unwrap();
        assert!(matches!(
            api.get_envelope_history(request).await,
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Config(_),
                ..
            })
        ));
        assert!(matches!(
            received.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    };
    tokio::join!(serve, exercise);
}
