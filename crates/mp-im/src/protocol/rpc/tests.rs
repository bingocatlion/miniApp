use super::*;
use crate::protocol::websocket::WsOutboundConnection;
use crate::protocol::{Wire2EnvelopeHost, Wire2EnvelopePolicy};
use im_protocol::protocol::{api_response, ApiRequest};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::{InMemoryServerStorage, RpcItemStream, ServerConfig, StreamRpcHandler};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2};
use im_protocol::wire2::keys::x25519_public;
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::{
    uk, ClientEndpoint, ClientEvent, ClientHandshakeConfig, PinnedServerKey, SealingConnection,
    ServerEndpoint, ServerEvent, ServerKeySet, TransportKind,
};
use im_protocol::ProtocolResult;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

const STREAM_METHOD: i32 = 0x0040_00fe;

struct ByteStream;

impl StreamRpcHandler for ByteStream {
    /// Selects a fixture RPC method.
    fn method_id(&self) -> i32 {
        STREAM_METHOD
    }

    /// Emits one encoded item per request byte and verifies the connection scope.
    fn open(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<RpcItemStream> {
        assert_eq!(context.user_id(), Some(42));
        assert_eq!(context.app_id(), Some(7));
        let items: Vec<_> = params.iter().map(|&byte| Ok(vec![byte])).collect();
        Ok(Box::pin(futures_util::stream::iter(items)))
    }
}

#[derive(Default)]
struct FixtureObserver(Mutex<Option<(Option<ConnectionRole>, ConnectionRole)>>);

#[async_trait]
impl Wire2RpcObserver for FixtureObserver {
    /// Captures the role transition visible to the gateway after admission.
    async fn role_selected(&self, previous: Option<ConnectionRole>, context: &ConnectionContext) {
        *self.0.lock().unwrap() = Some((previous, context.role));
    }
}

/// An admitted v2 stream selects the main role and seals its items and END_STREAM in order.
#[tokio::test]
async fn should_select_the_role_and_finish_a_wire2_stream_without_a_platform_gateway() {
    let tenant = Uuid::from_u128(11);
    let server_key = [0x71; 32];
    let policy = Wire2EnvelopePolicy::new(&[Wire2EnvelopeHost {
        app_ref: "fixture-app".into(),
        app_id: 7,
        tenant_id: tenant,
    }])
    .unwrap();
    let mut endpoint = ServerEndpoint::new(
        Arc::new(ServerKeySet::single_active(server_key, now_us() - 1)),
        Arc::new(policy),
        TransportKind::Wss,
        RekeyPolicy::default(),
    );
    let config = ClientHandshakeConfig {
        server_key: PinnedServerKey::from_public(x25519_public(&server_key)),
        app_ref: "fixture-app".into(),
        client_build: "rpc-contract".into(),
        transport: TransportKind::Wss,
        client_static_private: [0x72; 32],
        offer: ClientOffer {
            capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
            ..Default::default()
        },
        rekey: RekeyPolicy::default(),
    };
    let (mut client, init) = ClientEndpoint::connect(config, ClientAuth::default()).unwrap();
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
    assert!(session.has_capability(MESSAGE_ENVELOPE_V2));
    session.set_authenticated(true);
    let client_session = client.session().unwrap();
    client_session.set_authenticated(true);

    let mut server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    server
        .rpc_server_mut()
        .register_stream_handler(Arc::new(ByteStream));
    let (outbound, mut frames) = mpsc::unbounded_channel();
    server
        .register_device_connection(
            device_id,
            SealingConnection::new(
                WsOutboundConnection::new("fixture".into(), None, outbound.clone()),
                session.clone(),
            ),
        )
        .await
        .unwrap();
    server
        .bind_authenticated_connection(
            "fixture",
            device_id,
            4,
            42,
            7,
            Uuid::from_u128(12).to_string(),
            tenant.to_string(),
        )
        .unwrap();
    let server = RwLock::new(server);
    let dispatcher = Wire2RpcDispatcher::new(&server, "fixture", &outbound);
    let observer = FixtureObserver::default();
    let request = ApiRequest {
        request_id: 15,
        method_id: STREAM_METHOD,
        app_id: 7,
        params: vec![3, 8],
        ..Default::default()
    };
    let request_frames = client_session
        .seal(&uk::request_message(1, &request, 0))
        .unwrap();
    let (ServerEvent::Messages(mut messages), _) =
        endpoint.on_frame(&request_frames[0], now_us()).unwrap()
    else {
        panic!("the request did not reach the server");
    };
    assert_eq!(messages.len(), 1);
    dispatcher
        .dispatch(
            messages.remove(0),
            &session,
            None,
            (device_id, 4),
            &observer,
        )
        .await;

    assert_eq!(
        *observer.0.lock().unwrap(),
        Some((Some(ConnectionRole::Pending), ConnectionRole::Normal))
    );
    for expected in [Some(3), Some(8), None] {
        let frame = tokio::time::timeout(Duration::from_secs(1), frames.recv())
            .await
            .unwrap()
            .unwrap();
        let (ClientEvent::Messages(messages), _) = client.on_frame(&frame).unwrap() else {
            panic!("expected encrypted stream response");
        };
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].end_stream, expected.is_none());
        let reply = uk::decode_response(&messages[0]).unwrap();
        assert_eq!(reply.request_id, request.request_id);
        assert!(reply.success);
        assert_eq!(
            reply.result,
            expected.map(|byte| api_response::Result::Data(vec![byte]))
        );
    }
}
