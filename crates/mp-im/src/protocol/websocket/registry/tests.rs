use super::*;
use crate::protocol::websocket::WsOutboundConnection;
use crate::protocol::{Wire2EnvelopeHost, Wire2EnvelopePolicy};
use im_protocol::server::{InMemoryServerStorage, ServerConfig};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2};
use im_protocol::wire2::keys::x25519_public;
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::{
    ClientEndpoint, ClientHandshakeConfig, PinnedServerKey, SealingConnection, ServerEndpoint,
    ServerEvent, ServerKeySet, TransportKind,
};
use std::sync::Arc;
use uuid::Uuid;

/// Rebinding replaces the provisional Noise device and restores the redeemed delivery gate.
#[tokio::test]
async fn should_rebind_the_provisional_device_and_restore_the_synchronized_gate() {
    let tenant = Uuid::from_u128(11);
    let authorization = Uuid::from_u128(12);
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
        client_build: "binding-contract".into(),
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
    let verified_device = 42;
    assert_ne!(device_id, verified_device);
    let (outbound, _wire) = mpsc::unbounded_channel();
    let server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    let mut metadata = ConnectionMetadata::new(None);
    let connection_id = metadata.connection_id.clone();
    server
        .register_device_connection(
            device_id,
            SealingConnection::new(
                WsOutboundConnection::new(connection_id.clone(), None, outbound.clone()),
                session.clone(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        server.online_registry().connection_role(&connection_id),
        Some(ConnectionRole::Pending)
    );
    assert!(server.get_device_context(device_id).is_some());

    metadata.authenticate(Uuid::from_u128(4), 4, verified_device, 9);
    metadata.app_id = Some(7);
    metadata.auth_session_id = Some(authorization.to_string());
    metadata.tenant_id = Some(tenant.to_string());
    let metadata = RwLock::new(metadata);
    let server = RwLock::new(server);
    let mut binding = Wire2SocketBinding::default();
    assert_eq!(
        binding
            .bind(
                &server,
                &metadata,
                &outbound,
                &session,
                Some(ResumeGate::Synchronized)
            )
            .await
            .unwrap(),
        ConnectionRole::Normal
    );
    // Calling bind again must keep the existing authorized and synchronized registry entry.
    assert_eq!(
        binding
            .bind(
                &server,
                &metadata,
                &outbound,
                &session,
                Some(ResumeGate::Synchronized)
            )
            .await
            .unwrap(),
        ConnectionRole::Normal
    );
    let server = server.read().await;
    let context = server
        .online_registry()
        .get_connection_context(&connection_id)
        .unwrap();
    assert_eq!(context.device_id, verified_device);
    assert_eq!(
        context.auth_session_id.as_deref(),
        Some(authorization.to_string().as_str())
    );
    assert!(context.accepts_updates());
    assert_eq!(context.delivered_inbox_qts(), None);
    assert!(server.get_device_context(device_id).is_none());
    assert!(server.get_device_context(verified_device).is_some());
}
