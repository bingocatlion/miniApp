#![cfg(all(feature = "im", not(target_arch = "wasm32")))]

use futures::{SinkExt, StreamExt};
use im_protocol::client::{ClientConfig, WireClientConfig};
use im_protocol::protocol::{
    api_response, peer, uk_message, updates_difference, updates_state, ApiMethodId, ApiResponse,
    MessageZymixCtor, Peer, PeerUserCtor, StateEntry, SyncState, UkMessage, UpdatesDifference,
    UpdatesDifferenceCtor, UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    UpdatesGetStateResponse, UpdatesState, UpdatesStateCtor,
};
use im_protocol::wire2::auth::session_message;
use im_protocol::wire2::control::{session_state, SessionState, MESSAGE_ENVELOPE_V2};
use im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::session::DefaultAcceptPolicy;
use im_protocol::wire2::{uk, Fields, ServerEndpoint, ServerEvent, TransportKind};
use mp_sdk_core::errors::SdkError;
use mp_sdk_core::group_channel_session::ProtocolClientRpcTransport;
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::native_storage::RusqliteUpdatesStorage;
use mp_sdk_core::updates::{UpdatesConfig, UpdatesStorage, UpdatesSyncManager};
use prost::Message;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message as WsMessage;

const SERVER_KEY: [u8; 32] = [0x51; 32];
const DEVICE_KEY: [u8; 32] = [0x52; 32];

/// Selects the contents of the difference response after a successful baseline.
#[derive(Clone, Copy)]
enum FixturePage {
    Plain,
    StateQueue,
    MissingCursor,
}

/// Returns a baseline with positions that cannot be represented by the legacy wire fields.
fn wide_baseline() -> SyncState {
    SyncState {
        pts: i64::from(i32::MAX) + 21,
        qts: (1_i64 << 53) + 1,
        seq: i64::from(i32::MAX) + 41,
        date: i64::from(i32::MAX) + 55,
    }
}

/// Builds the legacy projection that accompanies a v2 position on the service response.
fn legacy_projection() -> UpdatesState {
    UpdatesState {
        kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
            pts: i32::MAX,
            qts: i32::MAX,
            seq: i32::MAX,
            date: i32::MAX,
            has_im_state: true,
            ..Default::default()
        })),
    }
}

/// Encodes the fixture state and one ordinary message using the server's legacy projection and v2 fields.
fn response_for(method: i32, baseline: &SyncState, negotiated: bool, page: FixturePage) -> Vec<u8> {
    if method == ApiMethodId::ApiUpdatesGetstate as i32 {
        return UpdatesGetStateResponse {
            result: Some(legacy_projection()),
            sync_state: negotiated.then(|| baseline.clone()),
        }
        .encode_to_vec();
    }
    assert_eq!(method, ApiMethodId::ApiUpdatesGetdifference as i32);
    let peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: 8801,
            ..Default::default()
        })),
    };
    let state_entries = match page {
        FixturePage::StateQueue => vec![StateEntry {
            seq: baseline.seq + 1,
            entity_key: "state-fixture".into(),
            ..Default::default()
        }],
        _ => Vec::new(),
    };
    let seq = if state_entries.is_empty() {
        baseline.seq
    } else {
        baseline.seq + 1
    };
    UpdatesGetDifferenceResponse {
        result: Some(UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    new_messages: vec![UkMessage {
                        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                            id: 601,
                            from_id: Some(peer.clone()),
                            peer_id: Some(peer),
                            date: 123,
                            payload: "welcome".into(),
                        })),
                    }],
                    state: Some(legacy_projection()),
                    state_entries,
                    ..Default::default()
                },
            )),
        }),
        sync_state: (negotiated && !matches!(page, FixturePage::MissingCursor)).then(|| {
            SyncState {
                pts: baseline.pts + 1,
                seq,
                date: baseline.date + 1,
                ..baseline.clone()
            }
        }),
    }
    .encode_to_vec()
}

/// Runs a real Noise handshake and captures one difference request over a local WebSocket.
async fn serve_ws(
    listener: TcpListener,
    select_envelope: bool,
    page: FixturePage,
    observed: oneshot::Sender<UpdatesGetDifferenceRequest>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let mut endpoint = ServerEndpoint::new(
        Arc::new(ServerKeySet::single_active(
            SERVER_KEY,
            im_protocol::wire2::channel::now_us() - 1,
        )),
        Arc::new(DefaultAcceptPolicy {
            capabilities: if select_envelope {
                vec![MESSAGE_ENVELOPE_V2.into()]
            } else {
                vec![]
            },
            ..Default::default()
        }),
        TransportKind::Wss,
        RekeyPolicy::default(),
    );
    let mut observed = Some(observed);
    let baseline = wide_baseline();
    while let Some(Ok(WsMessage::Binary(frame))) = socket.next().await {
        let (event, frames) = endpoint
            .on_frame(&frame, im_protocol::wire2::channel::now_us())
            .expect("fixture wire2 frame should be valid");
        for outgoing in frames {
            socket
                .send(WsMessage::Binary(outgoing.into()))
                .await
                .unwrap();
        }
        match event {
            ServerEvent::Established { session, auth, .. } => {
                assert_eq!(auth.access_token, "test-token");
                session.set_authenticated(true);
                let ready = session_message(
                    session_state::AUTHENTICATED,
                    &SessionState {
                        account_ref: "test-account".into(),
                        ..Default::default()
                    },
                );
                for outgoing in session.seal(&ready).unwrap() {
                    socket
                        .send(WsMessage::Binary(outgoing.into()))
                        .await
                        .unwrap();
                }
            }
            ServerEvent::Messages(messages) => {
                let session = endpoint.session().unwrap();
                for message in messages {
                    let Fields::Request { request_id, .. } = message.fields else {
                        continue;
                    };
                    let (_, request) = uk::decode_request(&message).unwrap();
                    assert_eq!(request.app_id, 91);
                    let method_id = request.method_id;
                    if method_id == ApiMethodId::ApiUpdatesGetdifference as i32 {
                        observed
                            .take()
                            .unwrap()
                            .send(
                                UpdatesGetDifferenceRequest::decode(request.params.as_slice())
                                    .unwrap(),
                            )
                            .unwrap();
                    }
                    let body = response_for(
                        method_id,
                        &baseline,
                        session.has_capability(MESSAGE_ENVELOPE_V2),
                        page,
                    );
                    let response = uk::response_message(
                        request_id,
                        method_id,
                        &ApiResponse {
                            request_id: request.request_id,
                            success: true,
                            result: Some(api_response::Result::Data(body)),
                            ..Default::default()
                        },
                    );
                    for outgoing in session.seal(&response).unwrap() {
                        socket
                            .send(WsMessage::Binary(outgoing.into()))
                            .await
                            .unwrap();
                    }
                }
            }
            ServerEvent::Offered { .. } => {}
        }
    }
}

/// Starts the production SDK client and storage manager over one negotiated connection.
async fn synchronize_over_wire2(
    select_envelope: bool,
    page: FixturePage,
) -> (
    Result<(), SdkError>,
    UpdatesGetDifferenceRequest,
    Arc<RusqliteUpdatesStorage>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, rx) = oneshot::channel();
    let server = tokio::spawn(serve_ws(listener, select_envelope, page, tx));
    let mut wire = WireClientConfig::new(
        PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
        "test-host",
    );
    wire.static_private_key = Some(DEVICE_KEY);
    wire.access_token = Some("test-token".into());
    wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: url,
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
    runtime.set_app_id(91).unwrap();
    let client = runtime.client();
    client.start().await.unwrap();
    assert_eq!(
        client
            .session_handle()
            .unwrap()
            .has_capability(MESSAGE_ENVELOPE_V2),
        select_envelope
    );
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let manager = UpdatesSyncManager::new(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        UpdatesConfig::default(),
    );
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            result = manager.initialize() => result,
            result = client.receive_loop() => panic!("wire receive loop ended during sync: {result:?}"),
        }
    }).await.expect("SDK sync must finish on the authenticated wire2 connection");

    let request = rx.await.unwrap();
    server.abort();
    (result, request, storage)
}

/// Uses the negotiated mode on the real socket and atomically persists the server's full-width positions.
#[tokio::test]
async fn should_send_and_commit_full_positions_when_wire2_selects_envelope_v2() {
    let (result, request, storage) = synchronize_over_wire2(true, FixturePage::Plain).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    let cursor = storage.get_updates_state().await.unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts, cursor.seq, cursor.date),
        (
            baseline.pts + 1,
            baseline.qts,
            baseline.seq,
            baseline.date + 1
        )
    );
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
}

/// An offered capability that the server declines leaves the connection on the legacy contract.
#[tokio::test]
async fn should_use_legacy_positions_when_wire2_declines_the_envelope_offer() {
    let (result, request, storage) = synchronize_over_wire2(false, FixturePage::Plain).await;
    result.unwrap();
    assert_eq!(request.from_state, None);
    assert_eq!(request.pts, i32::MAX);
    assert_eq!(
        storage.get_updates_state().await.unwrap().pts,
        i64::from(i32::MAX)
    );
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
}

/// Preserves the baseline and the message cache when the v2 page carries unsupported queue entries.
#[tokio::test]
async fn should_keep_the_baseline_when_the_negotiated_page_contains_state_entries() {
    let (result, request, storage) = synchronize_over_wire2(true, FixturePage::StateQueue).await;
    assert_eq!(request.from_state, Some(wide_baseline()));
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("outside the supported plain-message page contract"));
    assert_baseline_unchanged(storage.as_ref()).await;
}

/// Requires the full-width response field after negotiation.
#[tokio::test]
async fn should_keep_the_baseline_when_the_negotiated_page_lacks_sync_state() {
    let (result, request, storage) = synchronize_over_wire2(true, FixturePage::MissingCursor).await;
    assert_eq!(request.from_state, Some(wide_baseline()));
    assert!(result.unwrap_err().to_string().contains("lacks sync_state"));
    assert_baseline_unchanged(storage.as_ref()).await;
}

/// Verifies that rejection occurred before any page write.
async fn assert_baseline_unchanged(storage: &dyn UpdatesStorage) {
    let baseline = wide_baseline();
    let cursor = storage.get_updates_state().await.unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts, cursor.seq, cursor.date),
        (baseline.pts, baseline.qts, baseline.seq, baseline.date)
    );
    assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
}
