#![cfg(feature = "websocket")]

use std::{sync::Arc, time::Duration};

use im_protocol::protocol::{
    api_response, input_dialog_peer, input_peer, ApiMethodId, ApiRequest, InputDialogPeer,
    InputDialogPeerCtor, InputPeer, InputPeerChatCtor, InputPeerUserCtor,
    MessagesGetHistoryRequest, MessagesGetPeerDialogsRequest, MessagesReadHistoryRequest,
};
use im_protocol::server::{
    InMemoryServerStorage, MessageServer, RpcHandler, ServerConfig, ServerKeyManager,
};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2};
use im_protocol::wire2::{
    ClientEndpoint, ClientHandshakeConfig, SealingConnection, ServerEvent, ServerKeySet,
    TransportKind,
};
use im_protocol::{ProtocolResult, RpcContext};
use mp_im::protocol::websocket::WsOutboundConnection;
use mp_im::protocol::{Wire2EnvelopeHost, Wire2Gateway};
use mp_im::routing::envelope_read::EnvelopeReadRouter;
use prost::Message;
use tokio::sync::mpsc;
use uuid::Uuid;

const APP: i64 = 7;
const SESSION: i64 = 3;
const LEGACY: u8 = 1;
const ENVELOPE: u8 = 2;

struct Reader(ApiMethodId, u8, Duration);

impl RpcHandler for Reader {
    /// Echoes the payload with a marker that identifies the invoked storage path.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Ok([&[self.1], params].concat())
    }

    fn method_id(&self) -> i32 {
        self.0 as i32
    }

    fn timeout(&self) -> Duration {
        self.2
    }
}

/// Establishes Noise and verifies the resulting connection binding before dispatch.
async fn register(
    server: &MessageServer<InMemoryServerStorage>,
    connection: &str,
    v2: bool,
) -> i64 {
    let tenant = Uuid::from_u128(11);
    let keys = server.key_manager();
    let mut endpoint = keys.endpoint(TransportKind::Wss);
    let (mut client, init) = ClientEndpoint::connect(
        ClientHandshakeConfig {
            server_key: keys.pinned_key().unwrap(),
            app_ref: "router-fixture".into(),
            client_build: "router-contract".into(),
            transport: TransportKind::Wss,
            client_static_private: [if v2 { 0x72 } else { 0x73 }; 32],
            offer: ClientOffer {
                capabilities: if v2 {
                    vec![MESSAGE_ENVELOPE_V2.into()]
                } else {
                    vec![]
                },
                ..Default::default()
            },
            rekey: Default::default(),
        },
        ClientAuth::default(),
    )
    .unwrap();
    let (_, response) = endpoint.on_frame(&init, now_us()).unwrap();
    let (_, finish) = client.on_frame(&response[0]).unwrap();
    let (
        ServerEvent::Established {
            session, device_id, ..
        },
        _,
    ) = endpoint.on_frame(&finish[0], now_us()).unwrap()
    else {
        panic!("Noise did not establish a session");
    };
    let (outbound, _inbound) = mpsc::unbounded_channel();
    server
        .register_device_connection(
            device_id,
            SealingConnection::new(
                WsOutboundConnection::new(connection.into(), None, outbound),
                session,
            ),
        )
        .await
        .unwrap();
    server
        .bind_authenticated_connection(
            connection,
            device_id,
            SESSION,
            42,
            APP,
            Uuid::from_u128(12).to_string(),
            tenant.to_string(),
        )
        .unwrap();
    device_id
}

/// Builds a compatibility peer selector without encoding any datastore details.
fn dialog(kind: input_peer::Kind) -> InputDialogPeer {
    InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(InputPeer { kind: Some(kind) }),
            },
        )),
    }
}

#[tokio::test]
async fn should_select_the_read_store_using_the_bound_wire2_connection_and_payload() {
    use ApiMethodId::{
        ApiMessagesGetdialogs as Dialogs, ApiMessagesGethistory as History,
        ApiMessagesGetpeerdialogs as Peers, ApiMessagesReadhistory as Read,
    };
    let mut server = MessageServer::with_key_manager(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
        ServerKeyManager::new(ServerKeySet::single_active([0x71; 32], now_us() - 1)),
    );
    Wire2Gateway::default()
        .install_envelope_policy(
            &[Wire2EnvelopeHost {
                app_ref: "router-fixture".into(),
                app_id: APP,
                tenant_id: Uuid::from_u128(11),
            }],
            server.key_manager(),
        )
        .unwrap();
    for method in [Dialogs, History, Peers, Read] {
        let timeout = Duration::from_secs(4);
        let handler = EnvelopeReadRouter::new(
            Box::new(Reader(method, LEGACY, timeout)),
            Box::new(Reader(method, ENVELOPE, Duration::from_secs(2))),
        );
        assert_eq!(handler.method_id(), method as i32);
        assert_eq!(handler.timeout(), timeout);
        server.rpc_server_mut().register_handler(Box::new(handler));
    }
    let legacy = register(&server, "legacy", false).await;
    let v2 = register(&server, "envelope", true).await;
    let canonical_history = MessagesGetHistoryRequest {
        before_conv_seq: 1 << 34,
        ..Default::default()
    }
    .encode_to_vec();
    let canonical_read = MessagesReadHistoryRequest {
        still_unread: Some(0),
        ..Default::default()
    }
    .encode_to_vec();
    let user = dialog(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
        user_id: 11,
        ..Default::default()
    }));
    let chat = dialog(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
        chat_id: 12,
        ..Default::default()
    }));
    let peers =
        |peers, session_ref| MessagesGetPeerDialogsRequest { peers, session_ref }.encode_to_vec();

    for (connection, device, method, params, expected) in [
        ("legacy", legacy, Dialogs, vec![], Some(LEGACY)),
        (
            "legacy",
            legacy,
            History,
            canonical_history.clone(),
            Some(LEGACY),
        ),
        ("legacy", legacy, History, vec![0xff], Some(LEGACY)),
        ("envelope", v2, Dialogs, vec![], Some(ENVELOPE)),
        ("envelope", v2, History, canonical_history, Some(ENVELOPE)),
        ("envelope", v2, History, vec![], Some(LEGACY)),
        ("envelope", v2, History, vec![0xff], None),
        ("envelope", v2, Read, canonical_read, Some(ENVELOPE)),
        ("envelope", v2, Read, vec![], Some(LEGACY)),
        (
            "envelope",
            v2,
            Peers,
            peers(vec![user.clone()], None),
            Some(ENVELOPE),
        ),
        (
            "envelope",
            v2,
            Peers,
            peers(vec![user, chat.clone()], None),
            Some(LEGACY),
        ),
        (
            "envelope",
            v2,
            Peers,
            peers(vec![chat], Some("conflicting-selector".into())),
            Some(ENVELOPE),
        ),
    ] {
        let response = server
            .dispatch_api_request(
                ApiRequest {
                    request_id: 1,
                    app_id: APP,
                    method_id: method as i32,
                    params: params.clone(),
                    ..Default::default()
                },
                device,
                SESSION,
                connection.into(),
            )
            .await
            .unwrap();
        if let Some(store) = expected {
            assert!(response.success, "{method:?}: {response:?}");
            assert_eq!(
                response.result,
                Some(api_response::Result::Data(
                    [&[store], params.as_slice()].concat()
                ))
            );
        } else {
            assert!(
                !response.success,
                "malformed selectors must fail before storage dispatch"
            );
        }
    }
}
