use super::*;
use im_protocol::server::session_auth::{AuthFuture, SessionAuthenticator};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::ClientAuth;
use im_protocol::wire2::endpoint::{ClientEndpoint, ClientEvent};
use im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::session::{ClientHandshakeConfig, DefaultAcceptPolicy};
use im_protocol::wire2::{device_id_for_static_key, TransportKind};

const SERVER_KEY: [u8; 32] = [0x71; 32];
const CLIENT_KEY: [u8; 32] = [0x72; 32];

struct FixtureAuthority;

impl SessionAuthenticator for FixtureAuthority {
    /// Binds the synthetic credential to the Noise device proved by the test client.
    fn verify_access_token<'a>(&'a self, token: &'a str) -> AuthFuture<'a, AuthenticatedIdentity> {
        Box::pin(async move {
            assert_eq!(token, "fixture");
            Ok(AuthenticatedIdentity {
                user_id: 42,
                device_id: device_id_for_static_key(&x25519_public(&CLIENT_KEY)),
                session_id: 1,
                account_ref: "acct_42".into(),
                ..Default::default()
            })
        })
    }
}

struct FixtureHost {
    auth: Arc<Wire2SessionAuth>,
    pending_device: Option<i64>,
    bound_identity: Option<AuthenticatedIdentity>,
}

#[async_trait]
impl Wire2ConnectionHost for FixtureHost {
    async fn endpoint(&self) -> ServerEndpoint {
        ServerEndpoint::new(
            Arc::new(ServerKeySet::single_active(SERVER_KEY, now_us() - 1)),
            Arc::new(DefaultAcceptPolicy::default()),
            TransportKind::Wss,
            RekeyPolicy::default(),
        )
    }

    fn session_auth(&self) -> Arc<Wire2SessionAuth> {
        self.auth.clone()
    }

    fn requires_platform_credentials(&self) -> bool {
        false
    }

    fn unavailable_methods(&self) -> &'static [u32] {
        &[]
    }

    async fn register_pending(&mut self, device_id: i64, _: &SessionHandle) {
        self.pending_device = Some(device_id);
    }

    async fn install_identity(
        &mut self,
        identity: &AuthenticatedIdentity,
        _: &SessionHandle,
        resume_gate: Option<ResumeGate>,
    ) -> Result<(), String> {
        assert_eq!(self.pending_device, Some(identity.device_id));
        assert!(resume_gate.is_none());
        self.bound_identity = Some(identity.clone());
        Ok(())
    }

    async fn dispatch(&self, _: WireMessage, _: &SessionHandle, _: Option<&AuthenticatedIdentity>) {
        panic!("handshake frames must not be routed as RPCs");
    }

    fn notify(&self, event: Wire2TransportEvent) {
        assert!(matches!(
            event,
            Wire2TransportEvent::Authentication {
                authenticated: true
            }
        ));
    }
}

/// A transport can finish Noise and install an authenticated Wire2 session without the platform host.
#[tokio::test]
async fn should_authenticate_a_noise_client_without_the_platform_socket_actor() {
    let mut host = FixtureHost {
        auth: Arc::new(Wire2SessionAuth::new(Arc::new(FixtureAuthority))),
        pending_device: None,
        bound_identity: None,
    };
    let cfg = ClientHandshakeConfig {
        server_key: PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
        app_ref: "fixture-app".into(),
        client_build: "connection-contract".into(),
        transport: TransportKind::Wss,
        client_static_private: CLIENT_KEY,
        offer: Default::default(),
        rekey: RekeyPolicy::default(),
    };
    let (mut client, init) = ClientEndpoint::connect(
        cfg,
        ClientAuth {
            access_token: "fixture".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut connection = Wire2Connection::default();
    let (outbound, mut frames) = mpsc::unbounded_channel();

    connection
        .receive("fixture", &init, &outbound, &mut host)
        .await;
    assert!(host.bound_identity.is_none());
    let (_, finish) = client.on_frame(&frames.try_recv().unwrap()).unwrap();
    connection
        .receive("fixture", &finish[0], &outbound, &mut host)
        .await;

    assert_eq!(host.bound_identity.unwrap().user_id, 42);
    let (event, _) = client.on_frame(&frames.try_recv().unwrap()).unwrap();
    assert!(matches!(event, ClientEvent::Messages(messages) if messages.len() == 1));
}
