//! End-to-end contract across the deployed Auth and Wire2 executables.

use super::{discover, prepare_tls, wire2_socket, Node, NodeOptions, TransitFixture};
use crate::{GatewayRepository, FIXTURE_TENANT_WRAP_KEY, FIXTURE_TENANT_WRAP_REF};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    Connection, PgConnection, RunQueryDsl,
};
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{Sink, SinkExt, Stream};
use im_protocol::protocol::{
    api_response, input_dialog_peer, input_peer, input_user, message_content, message_envelope,
    messages_affected_messages, uk_update, uk_updates, updates_difference, user, users_user_full,
    AccountRegisterDeviceRequest, AccountRegisterDeviceResponse, AccountUnregisterDeviceRequest,
    AccountUnregisterDeviceResponse, ApiMethodId, ApiRequest, ApiResponse, ConversationKind,
    ConversationRef, InputDialogPeer, InputDialogPeerCtor, InputPeer, InputPeerUserCtor, InputUser,
    InputUserCtor, MessageContent, MessageEnvelope, MessagesGetDialogsResponse,
    MessagesGetHistoryRequest, MessagesGetHistoryResponse, MessagesGetPeerDialogsRequest,
    MessagesGetPeerDialogsResponse, MessagesReadHistoryRequest, MessagesReadHistoryResponse,
    MessagesSendRequest, MessagesSendResponse, P2pCallAcceptRequest, P2pCallAcceptResponse,
    P2pCallDeviceTarget, P2pCallGetStateRequest, P2pCallGetStateResponse, P2pCallHangupRequest,
    P2pCallHangupResponse, P2pCallRequestRequest, P2pCallRequestResponse, P2pCallSendSignalRequest,
    P2pCallSendSignalResponse, P2pCallSignal, P2pCallSignalTypeValue, P2pDevicePeer,
    P2pEndpointInfo, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse,
    P2pMailboxGetStateRequest, P2pMailboxGetStateResponse, P2pMailboxItem, P2pMailboxPullRequest,
    P2pMailboxPullResponse, P2pMailboxPutBatchRequest, P2pMailboxPutBatchResponse,
    P2pPayloadTypeValue, P2pPeerGetEndpointRequest, P2pPeerGetEndpointResponse, P2pPeerListRequest,
    P2pPeerListResponse, P2pPeerRegisterRequest, P2pPeerRegisterResponse, P2pPeerUnregisterRequest,
    P2pPeerUnregisterResponse, P2pRouteValue, TextContent, UkUpdate, UpdateP2pCallStateCtor,
    UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse, UpdatesGetStateResponse,
    UsersGetFullUserRequest, UsersGetFullUserResponse,
};
use im_protocol::protocol::{
    send_message_action, user_status, MessagesSetTypingRequest, MessagesSetTypingResponse,
    SendMessageAction, SendMessageTypingActionCtor,
};
use im_protocol::wire2::control::{
    error_code, session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2,
};
use im_protocol::wire2::{
    keys::x25519_public, uk, ClientHandshakeConfig, Fields, PinnedServerKey, SessionHandle,
    TransportKind, WireMessage,
};
use mp_im::cluster::{ClusterRegistry, RedisClusterRegistry};
use mp_im::push::{
    cluster::PUSH_CHANNEL,
    endpoint_contract::{
        DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointOutboxStatus,
        DeviceTokenEndpointOwnerScope, DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint,
    },
    external_push_failure_store::{
        ExternalPushEndpointIdentity, ExternalPushFailureRecord, ExternalPushFailureStore,
        ExternalPushRetryOutcome,
    },
    plain_dm::retry_event_id,
    postgres_endpoints::PostgresDeviceTokenEndpoints,
};
use mp_im::updates::{backends::diesel_unified_backend::DieselUpdatesBackend, types::PushType};
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_kernel::device_certificate::SignedDeviceCertificate;
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_server::oauth_revocation::{OAuthRevocationWorker, IM_REVOCATION_CHANNEL};
use mp_server::repository::diesel_impl::{
    device_binding::DeviceBindingRepository,
    device_certificate_keys::DeviceCertificateKeyRepository,
    device_key::DeviceScope,
    host_session::{HostSessionRepository, HostSessionRequest},
};
use mp_server::security::kms::{KmsEnvelope, LocalKmsEnvelope};
use mp_server::services::device_certificate::{
    DeviceCertificateStatus, DeviceCertificateStatusService,
};
use mp_server::worker::{lease, SystemClock, Worker, WorkerCtx};
use prost::Message;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::{net::TcpListener, path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::process::{Child, Command};
use uuid::Uuid;

const APP_ID: i64 = 714;
const APP_REF: &str = "standalone-process-delivery";
const WRAP_REF: &str = "fixture-im-jwt";
const ONLINE_CALL_ID: &str = "standalone-certified-call";
const OFFLINE_CALL_ID: &str = "standalone-offline-call";
type Ws = awc::ws::Message;

#[path = "standalone_delivery/g3.rs"]
mod g3;
#[path = "standalone_delivery/load.rs"]
mod load;
#[path = "standalone_delivery/readiness.rs"]
mod readiness;
#[cfg(feature = "scylla-backend")]
#[path = "standalone_delivery/scylla.rs"]
mod scylla;

/// Runs G4 with the relocated Auth and Wire2 executables.
pub(crate) struct PackagedG4 {
    directory: tempfile::TempDir,
    auth: Auth,
    node: Node,
    gateway_mode: &'static str,
    pub(crate) interrupted_link: Option<crate::InterruptedWssLink>,
    _logins: [Login; 2],
}

impl PackagedG4 {
    /// Starts both packaged services against the same disposable database and Redis.
    pub(crate) async fn start(
        repository: GatewayRepository,
        database: &str,
        tenant: Uuid,
        app_id: i64,
        app_ref: &str,
        secret: &[u8; 32],
        interrupt_first_link: bool,
    ) -> Self {
        assert!(
            std::env::var_os("MP_TEST_STANDALONE_AUTH_BIN").is_some(),
            "packaged G4 requires the exported Auth binary"
        );
        let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis");
        let mut db = PgConnection::establish(database).unwrap();
        let auth_login = Login::create(database, &mut db);
        let (directory, https, _) = prepare_tls(secret).await;
        let telemetry = directory.path().join("gateway-mobile.log");
        let hosts =
            serde_json::json!([{ "app_ref": app_ref, "app_id": app_id, "tenant_id": tenant }]);
        let root = SigningKey::from_bytes(&[0x72; 32]);
        let prefix = format!("mp:test-packaged-g4-{}:", Uuid::now_v7());
        let (mut node, im_login, gateway_mode, readiness) = match repository {
            GatewayRepository::Postgres => {
                let binary = std::env::var_os("MP_TEST_STANDALONE_GATEWAY_BIN")
                    .expect("packaged G4 requires the exported gateway binary");
                let im_login = Login::create_im(database, &mut db);
                let gateway_db = format!(
                    "{}&options=-c%20role%3Dab_im_app%20-c%20search_path%3Dab_im%2Cpublic",
                    im_login.url
                );
                let node = Node::start(
                    &binary,
                    directory.path(),
                    &gateway_db,
                    &redis,
                    &prefix,
                    &hosts.to_string(),
                    0x81,
                    &root,
                    NodeOptions {
                        telemetry: interrupt_first_link.then_some(telemetry.as_path()),
                        ..Default::default()
                    },
                );
                (node, im_login, "packaged", "redis")
            }
            #[cfg(feature = "scylla-backend")]
            GatewayRepository::Scylla => {
                let (node, login) = scylla::start(
                    database,
                    &mut db,
                    directory.path(),
                    &redis,
                    &prefix,
                    &hosts,
                    &root,
                    secret,
                )
                .await;
                (node, login, "packaged-scylla", "mq")
            }
        };
        node.wait_ready_for(&https, readiness).await;
        let key = discover(&https, &node, &root.verifying_key()).await;
        let endpoint = format!("wss://{}/ws/integrated", node.address);
        let interrupted_link = if interrupt_first_link {
            Some(crate::InterruptedWssLink::relay(&endpoint).await)
        } else {
            None
        };
        let mut auth = Auth::start(
            directory.path(),
            &auth_login.url,
            secret,
            interrupted_link
                .as_ref()
                .map_or(endpoint.as_str(), |link| &link.endpoint),
            &key,
            None,
            None,
        )
        .await;
        auth.wait_live(&https).await;
        Self {
            directory,
            auth,
            node,
            gateway_mode,
            interrupted_link,
            _logins: [auth_login, im_login],
        }
    }

    /// Returns the packaged Auth destination for the launch fixture's credential forwarding.
    pub(crate) fn credential_endpoint(&self) -> String {
        format!("{}/oauth2/im:credentials", self.auth.origin)
    }

    /// Identifies the actual Wire2 listener used by the packaged gate.
    pub(crate) fn gateway_endpoint(&self) -> String {
        format!("wss://{}/ws/integrated", self.node.address)
    }

    /// Returns the public TLS certificate that the native test adapters should trust.
    pub(crate) fn tls_certificate(&self) -> std::path::PathBuf {
        self.directory.path().join("cert.pem")
    }

    /// Confirms the independent gateway delivered messages and stops the child processes.
    pub(crate) async fn finish_host_pair(self, receipt: &str) {
        self.node.stop().await;
        let mut auth = self.auth;
        auth.process.kill().await.unwrap();
        let log =
            std::fs::read_to_string(self.directory.path().join("gateway-mobile.log")).unwrap();
        let enqueues = log
            .lines()
            .filter(|line| line.contains("push_enqueue_us="))
            .count();
        assert!(
            enqueues >= 2,
            "the standalone gateway must enqueue both online deliveries"
        );
        println!("{receipt} gateway_push_enqueues={enqueues}");
    }

    /// Runs the operator probe with the gateway's TLS trust and then stops both processes.
    pub(crate) async fn run(self, fixture: serde_json::Value) -> serde_json::Value {
        let output = load::execute_probe(self.directory.path(), "g4-im.sh", fixture).await;
        self.node.stop().await;
        let mut auth = self.auth;
        auth.process.kill().await.unwrap();
        assert!(
            output.status.success(),
            "packaged G4 failed: {}",
            load::probe_diagnostic(&output.stderr)
        );
        let mut receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        receipt["gatewayMode"] = serde_json::json!(self.gateway_mode);
        receipt
    }
}

struct Account {
    private: [u8; 32],
    signer: SigningKey,
    device_session: OpaqueToken,
}

impl Account {
    /// Seeds a bound account using the platform repositories and a distinct Noise key.
    fn seed(db: &mut PgConnection, scope: DeviceScope, label: &str, seed: u8) -> Self {
        let signer = SigningKey::from_bytes(&[seed; 32]);
        let public = signer.verifying_key().to_bytes();
        let device = Uuid::now_v7();
        db.batch_execute(&format!(
            "INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key)
             VALUES ('{device}','{}','{}',decode(repeat('{seed:02x}',32),'hex'),decode('{}','hex'))",
            scope.tenant_id, scope.host_app_id, hex::encode(public)
        )).unwrap();
        let now = chrono::Utc::now() - chrono::Duration::seconds(1);
        let host = HostSessionRepository::issue(
            db,
            scope,
            HostSessionRequest {
                host_user_id: label,
                profile: None,
                ttl_secs: None,
            },
            now,
        )
        .unwrap();
        let session = DeviceBindingRepository::issue(
            db,
            scope,
            device,
            &public,
            Some(&host.token.hash()),
            "production",
            now,
        )
        .unwrap();
        assert!(session.user_id.is_some());
        Self {
            private: [seed + 0x10; 32],
            signer,
            device_session: session.token,
        }
    }

    /// Obtains an IM credential from the Auth process using the production proof format.
    async fn issue(
        &self,
        client: &reqwest::Client,
        auth: &Auth,
        endpoint: &str,
        key: &PinnedServerKey,
    ) -> Credential {
        let public = x25519_public(&self.private);
        let token = self.device_session.expose();
        let digest = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, token).unwrap();
        let proof = mp_kernel::im_device_proof::signing_input(&digest, &public);
        let response = client
            .post(format!("{}/oauth2/im:credentials", auth.origin))
            .header("Authorization", format!("Device {token}"))
            .header("X-Wire2-Device-Key", hex::encode(public))
            .header(
                "X-Wire2-Device-Proof",
                hex::encode(self.signer.sign(&proof).to_bytes()),
            )
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(
            status.as_u16(),
            200,
            "Auth credential rejected: {}",
            body["code"]
        );
        let data = &body["data"];
        assert_eq!(data["endpoint"], endpoint);
        assert_eq!(data["server_static_key"], hex::encode(key.public));
        assert_eq!(data["im_app_id"], APP_ID.to_string());
        if let Some(key) = &auth.transit_certificate_key {
            let certificate = mp_kernel::device_certificate::SignedDeviceCertificate::decode(
                data["device_certificate"].as_str().unwrap(),
            )
            .unwrap();
            key.verify_strict(
                &certificate.payload.signing_input(),
                &ed25519_dalek::Signature::from_bytes(&certificate.signature),
            )
            .unwrap();
        }
        serde_json::from_value(data.clone()).unwrap()
    }

    /// Reuses the same device key when switching servers.
    fn handshake(&self, server_key: PinnedServerKey) -> ClientHandshakeConfig {
        ClientHandshakeConfig {
            server_key,
            app_ref: APP_REF.into(),
            client_build: APP_REF.into(),
            transport: TransportKind::Wss,
            client_static_private: self.private,
            offer: ClientOffer {
                capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
                ..Default::default()
            },
            rekey: Default::default(),
        }
    }
}

#[derive(Deserialize)]
struct Credential {
    im_user_id: String,
    im_device_id: String,
    protocol_token: String,
    device_certificate: Option<String>,
}

/// Reads online status for certificates returned by the Auth process using a restricted login.
struct CertificateStatusProbe {
    authority: DeviceCertificateStatusService,
    scope: DeviceScope,
    issuer: [u8; 32],
    _reader: Login,
}

impl CertificateStatusProbe {
    /// Verifies the original credential's issuer and scope before consulting the live primary.
    async fn status(&self, certificate: &str) -> DeviceCertificateStatus {
        let signed = SignedDeviceCertificate::decode(certificate).unwrap();
        let verified = signed
            .verify(
                &self.issuer,
                &PublicIdKind::Tenant.encode(self.scope.tenant_id.as_u128()),
                &PublicIdKind::Host.encode(self.scope.host_app_id.as_u128()),
                chrono::Utc::now().timestamp(),
            )
            .unwrap();
        self.authority.status_from_primary(&verified).await.unwrap()
    }

    /// Checks the committed change against the original certificate within the G4 deadline.
    async fn revocation_latency(
        &self,
        certificate: &str,
        committed_at: tokio::time::Instant,
    ) -> Duration {
        let deadline = Duration::from_secs(5);
        let status = tokio::time::timeout_at(committed_at + deadline, self.status(certificate))
            .await
            .expect("certificate status must be available within five seconds of commit");
        assert_eq!(status, DeviceCertificateStatus::Revoked);
        let elapsed = committed_at.elapsed();
        assert!(elapsed <= deadline);
        elapsed
    }
}

struct Auth {
    process: Child,
    origin: String,
    transit_certificate_key: Option<ed25519_dalek::VerifyingKey>,
}

impl Auth {
    /// Starts the Auth role using restricted database login and its configured KMS.
    async fn start(
        directory: &Path,
        database: &str,
        secret: &[u8; 32],
        endpoint: &str,
        key: &PinnedServerKey,
        transit: Option<&TransitFixture>,
        http_requests_per_window: Option<usize>,
    ) -> Self {
        let executable = std::env::var_os("MP_TEST_STANDALONE_AUTH_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_mp-server").into());
        let mut command = Command::new(executable);
        command.env_clear();
        if let Some(limit) = http_requests_per_window {
            command.env("HTTP_RATE_LIMIT_MAX_REQUESTS", limit.to_string());
        }
        let (encrypted, jwt_ref, transit_certificate_key) = if let Some(transit) = transit {
            let writer = transit.writer();
            let jwt_ref = "vault:im-jwt";
            transit.configure(&mut command, &transit.writer_token);
            command
                .env("KMS_TENANT_KEY_WRAP_REF", "vault:im-tenant")
                .env("DEVICE_CERT_SIGNING_KEY_REF", "vault:im-device-cert#1");
            let public_key = writer
                .ed25519_public_key("im-device-cert", 1)
                .await
                .unwrap();
            (
                writer.wrap(jwt_ref, secret).await.unwrap(),
                jwt_ref,
                Some(ed25519_dalek::VerifyingKey::from_bytes(&public_key).unwrap()),
            )
        } else {
            let wrapping = directory.join("wrap-key");
            let signer = directory.join("device-cert-key");
            std::fs::write(&wrapping, FIXTURE_TENANT_WRAP_KEY).unwrap();
            std::fs::write(&signer, [0x21; 32]).unwrap();
            command
                .env("KMS_BACKEND", "local")
                .env("KMS_LOCAL_KEY_FILE", &wrapping)
                .env("KMS_TENANT_KEY_WRAP_REF", FIXTURE_TENANT_WRAP_REF)
                .env(
                    "DEVICE_CERT_SIGNING_KEY_REF",
                    format!("local:{}", signer.display()),
                );
            let kms = LocalKmsEnvelope::from_file("development", &wrapping).unwrap();
            (kms.wrap(WRAP_REF, secret).await.unwrap(), WRAP_REF, None)
        };
        let crate_root = std::env::var_os("MP_TEST_STANDALONE_AUTH_SOURCE_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
        std::fs::create_dir(directory.join("locales")).unwrap();
        for name in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
            std::fs::copy(
                crate_root.join("locales").join(name),
                directory.join("locales").join(name),
            )
            .unwrap();
        }
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let process = command
            .current_dir(directory)
            .env("RUN_MODE", "development")
            .env("MP_ROLE", "auth")
            .env("DATABASE_URL", database)
            .env("RUST_LOG", "warn")
            .env("LOG_FILE_ENABLED", "false")
            .env("CASBIN_MODEL_PATH", crate_root.join("casbin/model.conf"))
            .env("IM_JWT_WRAP_KEY_REF", jwt_ref)
            .env("JWT_SECRET_IM", STANDARD.encode(encrypted))
            .env("IM_WIRE2_ENDPOINT", endpoint)
            .env("IM_WIRE2_SERVER_PUBLIC_KEY", hex::encode(key.public))
            .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Self {
            process,
            origin: format!("http://127.0.0.1:{port}"),
            transit_certificate_key,
        }
    }

    /// Waits for the actual HTTP listener and observes startup exits.
    async fn wait_live(&mut self, client: &reqwest::Client) {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                assert!(
                    self.process.try_wait().unwrap().is_none(),
                    "Auth process exited before listening"
                );
                if client
                    .get(format!("{}/api/v1/health/live", self.origin))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("separate Auth process listening");
    }
}

struct Login {
    name: String,
    admin: String,
    url: String,
}

impl Login {
    /// Creates a unique, non-owner Auth role on the disposable PostgreSQL cluster.
    fn create(admin: &str, db: &mut PgConnection) -> Self {
        Self::create_with_grants(
            admin,
            db,
            "GRANT mp_auth_app, mp_auth_worker, mp_identity_app, mp_audit_app, mp_file_app,
                   mp_ops_readonly, mp_platform_app TO",
        )
    }

    /// Creates an IM login with a transaction-local grant for outbox leasing.
    fn create_im(admin: &str, db: &mut PgConnection) -> Self {
        let login = Self::create_with_grants(admin, db, "GRANT ab_im_app TO");
        db.batch_execute(&format!(
            "GRANT ab_im_worker TO {} WITH INHERIT FALSE, SET TRUE",
            login.name
        ))
        .unwrap();
        login
    }

    /// Creates a disposable login and grants exactly the supplied runtime roles.
    fn create_with_grants(admin: &str, db: &mut PgConnection, grants: &str) -> Self {
        let name = format!("im_fixture_{}", Uuid::new_v4().simple());
        let password = Uuid::new_v4().simple().to_string();
        db.batch_execute(&format!(
            "CREATE ROLE {name} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD '{password}';
             {grants} {name}"
        ))
        .unwrap();
        let mut url = url::Url::parse(admin).unwrap();
        url.set_username(&name).unwrap();
        url.set_password(Some(&password)).unwrap();
        Self {
            name,
            admin: admin.into(),
            url: url.to_string(),
        }
    }
}

/// Waits for every intent written for the endpoint to be durably acknowledged.
async fn wait_for_endpoint_events(
    observation: &PostgresDeviceTokenEndpoints,
    key: &DeviceTokenEndpointKey,
    expected_count: usize,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let events = observation.list_outbox(key).await.unwrap();
        let acknowledged = events
            .iter()
            .filter(|event| event.status == DeviceTokenEndpointOutboxStatus::Delivered)
            .count();
        if acknowledged == expected_count && events.len() == expected_count {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "standalone endpoint outbox acknowledged {acknowledged} of {} events, expected {expected_count}",
            events.len()
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// Reads one durable retry until the independently deployed worker settles it.
async fn wait_for_retry_status(db: &mut PgConnection, key: &str, expected: &str) -> i32 {
    #[derive(diesel::QueryableByName)]
    struct RetryRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        next_retry_at_or_status: String,
        #[diesel(sql_type = diesel::sql_types::Integer)]
        attempt_count: i32,
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let row = diesel::sql_query(
            "SELECT next_retry_at_or_status, attempt_count
             FROM ab_im.external_push_failures WHERE failure_id = $1",
        )
        .bind::<diesel::sql_types::Text, _>(key)
        .get_result::<RetryRow>(db)
        .unwrap();
        if row.next_retry_at_or_status == expected {
            return row.attempt_count;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected {expected}, actual {} after {} attempts",
            row.next_retry_at_or_status,
            row.attempt_count
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Queries the production peer wire format and records each responding node's devices.
async fn probe_peer_presence(
    cache: &CacheClient,
    app_id: i64,
    user_id: i64,
    expected_nodes: usize,
) -> HashMap<u64, HashSet<i64>> {
    let mut replies = cache.subscribe(PUSH_CHANNEL).await.unwrap();
    let request = Uuid::now_v7();
    let payload = serde_json::to_vec(&serde_json::json!({
        "presence": "Query",
        "request": request,
        "origin": (1u64 << 53) - 1,
        "app_id": app_id,
        "user_id": user_id,
    }))
    .unwrap();
    cache
        .connect()
        .await
        .unwrap()
        .publish(PUSH_CHANNEL, &payload)
        .await
        .unwrap();
    let mut present = HashMap::new();
    let received = tokio::time::timeout(Duration::from_secs(2), async {
        while present.len() < expected_nodes {
            let payload = replies.next_payload().await.unwrap().unwrap();
            let message: serde_json::Value = serde_json::from_slice(&payload).unwrap();
            if message["presence"] == "Reply" && message["request"] == request.to_string() {
                let node = message["node"].as_u64().unwrap();
                let devices = serde_json::from_value(message["devices"].clone()).unwrap();
                present.insert(node, devices);
            }
        }
    })
    .await;
    assert!(
        received.is_ok(),
        "received {} of {expected_nodes} standalone peer presence replies",
        present.len()
    );
    present
}

/// Replays a committed registration using the original encrypted material.
fn replay_endpoint(
    stored: &DeviceTokenEndpoint,
    key: DeviceTokenEndpointKey,
    owner: DeviceTokenOwnerRelation,
) -> RegisterDeviceTokenEndpoint {
    RegisterDeviceTokenEndpoint {
        key,
        encrypted_token: stored.encrypted_token.clone(),
        token_key_version: stored.token_key_version,
        encrypted_secret: stored.encrypted_secret.clone(),
        secret_key_version: stored.secret_key_version,
        no_muted: stored.no_muted,
        caller: owner,
        owner_snapshot: [owner].into(),
        expected_version: None,
    }
}

/// Builds an encrypted mailbox item with independent sender and target device scopes.
fn mailbox_item(id: &str, sender: (i64, i64), target: (i64, i64)) -> P2pMailboxItem {
    let timestamp = chrono::Utc::now().timestamp_millis();
    P2pMailboxItem {
        item_id: id.into(),
        app_id: APP_ID,
        sender_account_id: sender.0,
        sender_device_id: sender.1,
        target_account_id: target.0,
        target_device_id: target.1,
        payload_type: P2pPayloadTypeValue::P2pPayloadEncryptedMessage as i32,
        route: P2pRouteValue::P2pRouteMailbox as i32,
        encrypted_payload: vec![0x91, 0x19, 0x32, 0xF2],
        size_bytes: 1,
        created_at: timestamp,
        expires_at: timestamp + 60_000,
        ..Default::default()
    }
}

/// Seeds expired, active and unserved rows before a gateway starts its first sweep.
fn seed_p2p_expiry(db: &mut PgConnection, tenant: Uuid, unserved: (Uuid, i64)) {
    let now = chrono::Utc::now().timestamp_millis();
    for (id, tenant, app, expiry) in [
        ("standalone-expiry-due", tenant, APP_ID, now - 1),
        ("standalone-expiry-live", tenant, APP_ID, now + 120_000),
        (
            "standalone-expiry-unserved",
            unserved.0,
            unserved.1,
            now - 1,
        ),
    ] {
        diesel::sql_query(
            "INSERT INTO ab_im.p2p_mailbox_items (
                tenant_id, app_id, item_id, sender_account_id, sender_device_id,
                target_account_id, target_device_id, payload_type, encrypted_payload,
                size_bytes, route, delivery_state, trace_id, created_at, expires_at)
             VALUES ($1,$2,$3,901,902,903,904,1,'\\x01',1,3,0,'expiry-fixture',$4,$5)",
        )
        .bind::<diesel::sql_types::Uuid, _>(tenant)
        .bind::<diesel::sql_types::BigInt, _>(app)
        .bind::<diesel::sql_types::Text, _>(id)
        .bind::<diesel::sql_types::BigInt, _>(now - 2)
        .bind::<diesel::sql_types::BigInt, _>(expiry)
        .execute(db)
        .unwrap();
        let updated = if expiry < now {
            now - 25 * 60 * 60 * 1_000
        } else {
            now
        };
        diesel::sql_query(
            "INSERT INTO ab_im.p2p_call_states (
                tenant_id, app_id, call_id, caller_account_id, caller_device_id,
                targets_proto, state, updated_at)
             VALUES ($1,$2,$3,901,902,decode('', 'hex'),'ended',$4)",
        )
        .bind::<diesel::sql_types::Uuid, _>(tenant)
        .bind::<diesel::sql_types::BigInt, _>(app)
        .bind::<diesel::sql_types::Text, _>(id)
        .bind::<diesel::sql_types::BigInt, _>(updated)
        .execute(db)
        .unwrap();
    }
}

/// Expects automatic deletion of the expired mailbox item and call in the configured host only.
async fn verify_p2p_expiry(db: &mut PgConnection) {
    #[derive(diesel::QueryableByName)]
    struct ExpiryItem {
        #[diesel(sql_type = diesel::sql_types::Text)]
        item_id: String,
    }
    let remaining = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let rows = diesel::sql_query(
                "SELECT item_id FROM ab_im.p2p_mailbox_items
                 WHERE item_id LIKE 'standalone-expiry-%'
                 UNION ALL SELECT call_id FROM ab_im.p2p_call_states
                 WHERE call_id LIKE 'standalone-expiry-%' ORDER BY item_id",
            )
            .load::<ExpiryItem>(db)
            .unwrap();
            let ids: Vec<_> = rows.into_iter().map(|row| row.item_id).collect();
            if !ids.iter().any(|id| id == "standalone-expiry-due") {
                break ids;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("standalone expiry workers removed the configured host's expired rows");
    assert_eq!(
        remaining,
        [
            "standalone-expiry-live",
            "standalone-expiry-live",
            "standalone-expiry-unserved",
            "standalone-expiry-unserved",
        ]
    );
}

/// Checks exact-device reads, redelivery before acknowledgement and duplicate acknowledgement.
async fn verify_mailbox_delivery<S, E>(
    socket: &mut S,
    wire: &SessionHandle,
    first: u64,
    item: &P2pMailboxItem,
) where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let size = item.encrypted_payload.len() as i64;
    let state: P2pMailboxGetStateResponse = rpc(
        socket,
        wire,
        first,
        ApiMethodId::ApiP2pMailboxgetstate,
        P2pMailboxGetStateRequest {
            app_id: item.app_id,
            account_id: item.target_account_id,
            device_id: item.target_device_id,
        }
        .encode_to_vec(),
    )
    .await;
    let state = state.state.unwrap();
    assert_eq!((state.pending_count, state.total_size_bytes), (1, size));
    let pull = P2pMailboxPullRequest {
        app_id: item.app_id,
        account_id: item.target_account_id,
        device_id: item.target_device_id,
        ..Default::default()
    };
    let denied = rpc_response(
        socket,
        wire,
        first + 1,
        ApiMethodId::ApiP2pMailboxpull,
        P2pMailboxPullRequest {
            device_id: pull.device_id.wrapping_add(1),
            ..pull.clone()
        }
        .encode_to_vec(),
    )
    .await;
    assert!(
        matches!(denied.result, Some(api_response::Result::Error(err))
        if err.code == error_code::PERMISSION_DENIED)
    );
    for id in [first + 2, first + 3] {
        let received: P2pMailboxPullResponse = rpc(
            socket,
            wire,
            id,
            ApiMethodId::ApiP2pMailboxpull,
            pull.encode_to_vec(),
        )
        .await;
        assert_eq!(received.items.len(), 1);
        let actual = &received.items[0];
        assert_eq!(actual.item_id, item.item_id);
        assert_eq!(actual.sender_device_id, item.sender_device_id);
        assert_eq!(actual.encrypted_payload, item.encrypted_payload);
        assert_eq!(actual.size_bytes, size);
    }
    let ack = P2pMailboxAckDeleteRequest {
        app_id: item.app_id,
        account_id: item.target_account_id,
        device_id: item.target_device_id,
        item_ids: vec![item.item_id.clone(), item.item_id.clone()],
    };
    let deleted: P2pMailboxAckDeleteResponse = rpc(
        socket,
        wire,
        first + 4,
        ApiMethodId::ApiP2pMailboxackdelete,
        ack.encode_to_vec(),
    )
    .await;
    assert_eq!(deleted.deleted_item_ids, [item.item_id.clone()]);
    assert!(deleted.missing_item_ids.is_empty());
    let repeated: P2pMailboxAckDeleteResponse = rpc(
        socket,
        wire,
        first + 5,
        ApiMethodId::ApiP2pMailboxackdelete,
        ack.encode_to_vec(),
    )
    .await;
    assert!(repeated.deleted_item_ids.is_empty());
    assert_eq!(repeated.missing_item_ids, [item.item_id.clone()]);
    let empty: P2pMailboxPullResponse = rpc(
        socket,
        wire,
        first + 6,
        ApiMethodId::ApiP2pMailboxpull,
        pull.encode_to_vec(),
    )
    .await;
    assert!(empty.items.is_empty());
}

/// Constructs the endpoint-bound device proof for a fixture registration.
fn peer_registration(
    account: (i64, i64),
    endpoint_id: &str,
    certificate: String,
    signer: &SigningKey,
) -> P2pPeerRegisterRequest {
    P2pPeerRegisterRequest {
        peer: Some(P2pDevicePeer {
            app_id: APP_ID,
            account_id: account.0,
            device_id: account.1,
            endpoint: Some(P2pEndpointInfo {
                endpoint_id: endpoint_id.into(),
                endpoint_ticket: "standalone-p2p-ticket".into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ttl_seconds: 60,
        device_cert: certificate,
        endpoint_sig: signer.sign(endpoint_id.as_bytes()).to_bytes().to_vec(),
    }
}

/// Builds a call offer addressed to one certified IM device.
fn call_offer(caller: (i64, i64), target: (i64, i64)) -> P2pCallRequestRequest {
    P2pCallRequestRequest {
        app_id: APP_ID,
        call_id: ONLINE_CALL_ID.into(),
        caller_account_id: caller.0,
        caller_device_id: caller.1,
        targets: vec![P2pCallDeviceTarget {
            peer: Some(P2pDevicePeer {
                app_id: APP_ID,
                account_id: target.0,
                device_id: target.1,
                ..Default::default()
            }),
            ..Default::default()
        }],
        encrypted_offer: vec![0xb1, 0x0d, 0xf0, 0x17],
    }
}

/// Reads a call signal from the authenticated Wire2 socket for the target device.
async fn next_call_signal<S, E>(socket: &mut S, wire: &SessionHandle) -> P2pCallSignal
where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let message = next_message(socket, wire).await;
            if !matches!(message.fields, Fields::Push { .. }) {
                continue;
            }
            let Some(uk_updates::Kind::UpdateShort(short)) =
                uk::decode_push(&message).unwrap().kind
            else {
                continue;
            };
            if let Some(uk_update::Kind::UpdateP2pCallSignal(update)) =
                short.update.and_then(|update| update.kind)
            {
                return update.signal.unwrap();
            }
        }
    })
    .await
    .expect("call signal arrives on the target gateway")
}

/// Reads and acknowledges the two call items before checking the ordinary mailbox.
async fn verify_offline_calls<S, E>(
    socket: &mut S,
    wire: &SessionHandle,
    account: (i64, i64),
    offer: &[u8],
) where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let state: P2pCallGetStateResponse = rpc(
        socket,
        wire,
        12,
        ApiMethodId::ApiP2pCallgetstate,
        P2pCallGetStateRequest {
            call_id: ONLINE_CALL_ID.into(),
            app_id: APP_ID,
            account_id: account.0,
        }
        .encode_to_vec(),
    )
    .await;
    assert_eq!(state.state, "ended");
    let mut pull = P2pMailboxPullRequest {
        app_id: APP_ID,
        account_id: account.0,
        device_id: account.1,
        ..Default::default()
    };
    let legacy: P2pMailboxPullResponse = rpc(
        socket,
        wire,
        13,
        ApiMethodId::ApiP2pMailboxpull,
        pull.encode_to_vec(),
    )
    .await;
    assert_eq!(legacy.items.len(), 2);
    assert!(legacy
        .items
        .iter()
        .all(|item| item.payload_type != P2pPayloadTypeValue::P2pPayloadCallState as i32));
    pull.include_call_state = true;
    let pending: P2pMailboxPullResponse = rpc(
        socket,
        wire,
        14,
        ApiMethodId::ApiP2pMailboxpull,
        pull.encode_to_vec(),
    )
    .await;
    assert_eq!(pending.items.len(), 3);
    let invitation = pending
        .items
        .iter()
        .find(|item| item.payload_type == P2pPayloadTypeValue::P2pPayloadCallSignal as i32)
        .unwrap();
    let signal = P2pCallSignal::decode(invitation.encrypted_payload.as_slice()).unwrap();
    assert_eq!(signal.call_id, OFFLINE_CALL_ID);
    assert_eq!(signal.encrypted_signal, offer);
    assert_eq!((signal.target_account_id, signal.target_device_id), account);
    let ended = pending
        .items
        .iter()
        .find(|item| item.payload_type == P2pPayloadTypeValue::P2pPayloadCallState as i32)
        .unwrap();
    let terminal = UpdateP2pCallStateCtor::decode(ended.encrypted_payload.as_slice()).unwrap();
    assert_eq!(
        (terminal.call_id.as_str(), terminal.state.as_str()),
        (ONLINE_CALL_ID, "ended")
    );
    let item_ids = vec![invitation.item_id.clone(), ended.item_id.clone()];
    let ack: P2pMailboxAckDeleteResponse = rpc(
        socket,
        wire,
        15,
        ApiMethodId::ApiP2pMailboxackdelete,
        P2pMailboxAckDeleteRequest {
            app_id: APP_ID,
            account_id: account.0,
            device_id: account.1,
            item_ids: item_ids.clone(),
        }
        .encode_to_vec(),
    )
    .await;
    assert_eq!(ack.deleted_item_ids, item_ids);
    assert!(ack.missing_item_ids.is_empty());
}

/// Registers a signed endpoint on one gateway and discovers it through another.
async fn verify_peer_registry<S, E>(
    left: (&mut S, &SessionHandle),
    right: (&mut S, &SessionHandle),
    (account_id, device_id): (i64, i64),
    target: (i64, i64),
    certificate: String,
    signer: &SigningKey,
) where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let (left, left_wire) = left;
    let (right, right_wire) = right;
    let endpoint_id = "standalone-p2p-endpoint";
    let registration = peer_registration((account_id, device_id), endpoint_id, certificate, signer);
    let saved: P2pPeerRegisterResponse = rpc(
        right,
        right_wire,
        2,
        ApiMethodId::ApiP2pPeerregister,
        registration.encode_to_vec(),
    )
    .await;
    assert!(saved.success);

    let mut forged = registration;
    forged
        .peer
        .as_mut()
        .unwrap()
        .endpoint
        .as_mut()
        .unwrap()
        .endpoint_id = "unsigned-replacement".into();
    let denied = rpc_response(
        right,
        right_wire,
        3,
        ApiMethodId::ApiP2pPeerregister,
        forged.encode_to_vec(),
    )
    .await;
    assert!(
        matches!(denied.result, Some(api_response::Result::Error(err))
        if err.code == error_code::PERMISSION_DENIED)
    );

    let mut list_request = P2pPeerListRequest {
        app_id: APP_ID,
        account_id,
        online_only: true,
    };
    let listed: P2pPeerListResponse = rpc(
        left,
        left_wire,
        2,
        ApiMethodId::ApiP2pPeerlist,
        list_request.encode_to_vec(),
    )
    .await;
    assert_eq!(listed.peers.len(), 1);
    assert_eq!(listed.peers[0].device_id, device_id);
    assert!(!listed.peers[0].same_user);
    assert_eq!(
        listed.peers[0].endpoint.as_ref().unwrap().endpoint_id,
        endpoint_id
    );
    list_request.app_id += 1;
    let wrong_app = rpc_response(
        left,
        left_wire,
        3,
        ApiMethodId::ApiP2pPeerlist,
        list_request.encode_to_vec(),
    )
    .await;
    assert!(
        matches!(wrong_app.result, Some(api_response::Result::Error(err))
        if err.code == error_code::PERMISSION_DENIED)
    );

    let get = P2pPeerGetEndpointRequest {
        app_id: APP_ID,
        account_id,
        device_id,
    };
    let found: P2pPeerGetEndpointResponse = rpc(
        left,
        left_wire,
        4,
        ApiMethodId::ApiP2pPeergetendpoint,
        get.encode_to_vec(),
    )
    .await;
    assert!(found.online);
    assert_eq!(
        found.endpoint.unwrap().endpoint_ticket,
        "standalone-p2p-ticket"
    );
    let item = mailbox_item("p2p-across-gateways", (account_id, device_id), target);
    let placed: P2pMailboxPutBatchResponse = rpc(
        right,
        right_wire,
        4,
        ApiMethodId::ApiP2pMailboxputbatch,
        P2pMailboxPutBatchRequest {
            items: vec![item.clone()],
        }
        .encode_to_vec(),
    )
    .await;
    assert!(placed.success);
    assert_eq!(placed.accepted_item_ids, [item.item_id.clone()]);
    let removed: P2pPeerUnregisterResponse = rpc(
        right,
        right_wire,
        5,
        ApiMethodId::ApiP2pPeerunregister,
        P2pPeerUnregisterRequest {
            app_id: APP_ID,
            account_id,
            device_id,
            endpoint_id: endpoint_id.into(),
        }
        .encode_to_vec(),
    )
    .await;
    assert!(removed.success);
    let absent: P2pPeerGetEndpointResponse = rpc(
        left,
        left_wire,
        5,
        ApiMethodId::ApiP2pPeergetendpoint,
        get.encode_to_vec(),
    )
    .await;
    assert!(!absent.online);
    assert!(absent.endpoint.is_none());
    verify_mailbox_delivery(left, left_wire, 6, &item).await;
}

impl Drop for Login {
    /// Removes the generated fixture role after the Auth child has exited.
    fn drop(&mut self) {
        if let Ok(mut db) = PgConnection::establish(&self.admin) {
            let _ = db.batch_execute(&format!("DROP ROLE {}", self.name));
        }
    }
}

/// Receives an application message and handles Wire2-generated replies.
async fn next_message<S, E>(socket: &mut S, session: &SessionHandle) -> WireMessage
where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let opened = session
                .open(&wire2_socket::read_binary(socket).await)
                .unwrap();
            for frame in opened.outbound {
                socket.send(Ws::Binary(frame.into())).await.unwrap();
            }
            if let Some(message) = opened.messages.into_iter().next() {
                return message;
            }
        }
    })
    .await
    .expect("Wire2 application message in time")
}

/// Sends a scoped encrypted request and decodes its reply, allowing push frames to interleave.
async fn rpc<S, E, T>(
    socket: &mut S,
    session: &SessionHandle,
    id: u64,
    method: ApiMethodId,
    params: Vec<u8>,
) -> T
where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
    T: Message + Default,
{
    let response = rpc_response(socket, session, id, method, params).await;
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("standalone RPC failed: {response:?}");
    };
    T::decode(bytes.as_slice()).unwrap()
}

/// Reads the full RPC reply to assert both successful and refused requests.
async fn rpc_response<S, E>(
    socket: &mut S,
    session: &SessionHandle,
    id: u64,
    method: ApiMethodId,
    params: Vec<u8>,
) -> ApiResponse
where
    S: Sink<Ws> + Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let request = uk::request_message(
        id,
        &ApiRequest {
            request_id: id as i64,
            method_id: method as i32,
            app_id: APP_ID,
            params,
            ..Default::default()
        },
        5_000,
    );
    for frame in session.seal(&request).unwrap() {
        socket.send(Ws::Binary(frame.into())).await.unwrap();
    }
    loop {
        let reply = next_message(socket, session).await;
        match reply.fields {
            Fields::Response { request_id, .. } if request_id == id => {
                return uk::decode_response(&reply).unwrap();
            }
            Fields::Push { .. } => {}
            _ => panic!("unexpected Wire2 response: {:?}", reply.fields),
        }
    }
}

/// Reads the persisted notification reference from the same row used by push delivery.
fn dialog_push_ref(db: &mut PgConnection, tenant: Uuid, user_lo: i64, user_hi: i64) -> String {
    #[derive(diesel::QueryableByName)]
    struct Reference {
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        push_ref: Uuid,
    }
    use diesel::sql_types::{BigInt, Uuid as SqlUuid};
    let row: Reference = diesel::sql_query(
        "SELECT push_ref FROM ab_im.im_conversations
          WHERE tenant_id = $1 AND app_id = $2 AND user_lo = $3 AND user_hi = $4",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(APP_ID)
    .bind::<BigInt, _>(user_lo)
    .bind::<BigInt, _>(user_hi)
    .get_result(db)
    .unwrap();
    PublicIdKind::ImConversation.encode(row.push_ref.as_u128())
}

/// Selects a specific private account, optionally carrying its explicit application scope.
fn dialog_peer(user_id: i64, app_id: Option<i64>) -> InputDialogPeer {
    InputDialogPeer {
        kind: Some(input_dialog_peer::Kind::InputDialogPeer(
            InputDialogPeerCtor {
                peer: Some(InputPeer {
                    kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                        user_id,
                        app_id,
                        ..Default::default()
                    })),
                }),
            },
        )),
    }
}

/// Builds canonical batches for the same direct conversation.
fn batch(left: i64, right: i64, positions: std::ops::RangeInclusive<i64>) -> Vec<u8> {
    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: left.min(right),
        user_hi: left.max(right),
        ..Default::default()
    };
    MessagesSendRequest {
        envelopes: positions
            .map(|position| MessageEnvelope {
                version: 1,
                conversation: Some(conversation.clone()),
                random_id: 100 + position,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text: format!("standalone-message-{position}"),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            })
            .collect(),
        e2ee: None,
    }
    .encode_to_vec()
}

/// Reads position and content from either a Redis-routed or a stored update.
fn position(update: &UkUpdate) -> (i64, String) {
    let Some(uk_update::Kind::UpdateMessage(update)) = &update.kind else {
        panic!("expected canonical update");
    };
    let Some(message_envelope::Payload::Plain(content)) = update
        .message
        .as_ref()
        .and_then(|message| message.envelope.as_ref())
        .and_then(|envelope| envelope.payload.as_ref())
    else {
        panic!("expected plaintext envelope");
    };
    let Some(message_content::Kind::Text(text)) = &content.kind else {
        panic!("expected text payload");
    };
    (update.pts, text.text.clone())
}

/// Exercises the platform Auth route, cross-node delivery and durable catch-up in separate processes.
#[actix_web::test]
#[ignore = "requires a built MP_TEST_STANDALONE_GATEWAY_BIN and isolated PostgreSQL and Redis"]
async fn should_deliver_and_catch_up_with_separate_auth_and_gateway_processes() {
    Box::pin(exercise_separate_im_processes(OfflineExit::Continue, None)).await;
}

/// Interrupts the real gateway while the database is holding an offline provider lookup.
#[actix_web::test]
#[ignore = "requires a built MP_TEST_STANDALONE_GATEWAY_BIN and isolated PostgreSQL and Redis"]
async fn should_finish_offline_push_when_the_gateway_stops() {
    Box::pin(exercise_separate_im_processes(OfflineExit::Drain, None)).await;
}

/// Delegates endpoint settlements to a broker without dropping locally committed alerts.
#[actix_web::test]
#[ignore = "requires a built MP_TEST_STANDALONE_GATEWAY_BIN and isolated PostgreSQL and Redis"]
async fn should_finish_offline_push_with_external_endpoint_broker() {
    Box::pin(exercise_separate_im_processes(
        OfflineExit::Drain,
        Some("nats"),
    ))
    .await;
}

/// Replays the gateway's unacknowledged intents when another process claims the expired lease.
#[actix_web::test]
#[ignore = "requires a built MP_TEST_STANDALONE_GATEWAY_BIN and isolated PostgreSQL and Redis"]
async fn should_recover_offline_intents_after_a_gateway_crashes() {
    Box::pin(exercise_separate_im_processes(OfflineExit::Crash, None)).await;
}

/// A failed write for one channel must leave completed channels settled on replay.
#[actix_web::test]
#[ignore = "requires a built MP_TEST_STANDALONE_GATEWAY_BIN and isolated PostgreSQL and Redis"]
async fn should_retry_only_unsettled_offline_push_endpoints() {
    Box::pin(exercise_separate_im_processes(
        OfflineExit::PartialDispatch,
        None,
    ))
    .await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OfflineExit {
    Continue,
    Drain,
    Crash,
    PartialDispatch,
}

/// Runs the common Auth, WSS and Redis contract until the selected offline delivery check.
async fn exercise_separate_im_processes(
    offline_exit: OfflineExit,
    sender_event_bus_backend: Option<&str>,
) {
    let drain_shutdown = offline_exit != OfflineExit::Continue;
    let transit = (!drain_shutdown).then(TransitFixture::from_env).flatten();
    let p2p_enabled = !drain_shutdown
        && (transit.is_some() || std::env::var("MP_TEST_STANDALONE_P2P").as_deref() == Ok("1"));
    let binary = std::env::var_os("MP_TEST_STANDALONE_GATEWAY_BIN").expect("build the gateway");
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis");
    let database = super::super::pg_test_db::fresh_database_url_with_runner("im_process_delivery");
    let mut db = PgConnection::establish(&database).unwrap();
    let login = Login::create(&database, &mut db);
    let im_login = Login::create_im(&database, &mut db);
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let auth_policy = if p2p_enabled {
        "{}"
    } else {
        r#"{"disabled_scopes":["p2p"]}"#
    };
    db.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Standalone E2E','standalone.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
         VALUES ('{host}','{tenant}','hosts_standalone_e2e','Standalone E2E',ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', {APP_ID}, '{host}', 'production');
         INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy)
         VALUES ('{tenant}', '{auth_policy}');"
    )).unwrap();
    if let Some(transit) = &transit {
        // An invalid provider document proves decryption without an outbound vendor request.
        let ciphertext = transit.writer().wrap("vault:im-push", b"{}").await.unwrap();
        diesel::sql_query(
            "INSERT INTO mp_identity.push_credential (host_app_id, provider, credential_enc)
             VALUES ($1, 'fcm', $2)",
        )
        .bind::<diesel::sql_types::Uuid, _>(host)
        .bind::<diesel::sql_types::Binary, _>(ciphertext)
        .execute(&mut db)
        .unwrap();
    }
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let sender = Account::seed(&mut db, scope, "standalone-sender", 0x42);
    let receiver = Account::seed(&mut db, scope, "standalone-receiver", 0x43);
    let secret = [0x29; 32];
    let (directory, https, wss) = prepare_tls(&secret).await;
    let prefix = format!("mp:test-standalone-{}:", Uuid::now_v7());
    let hosts = serde_json::json!([{ "app_ref": APP_REF, "app_id": APP_ID, "tenant_id": tenant }])
        .to_string();
    let root = SigningKey::from_bytes(&[0x72; 32]);
    let gateway_db = format!(
        "{}&options=-c%20role%3Dab_im_app%20-c%20search_path%3Dab_im%2Cpublic",
        im_login.url
    );
    let vault = TcpListener::bind("127.0.0.1:0").unwrap();
    let vault_origin = format!("http://{}", vault.local_addr().unwrap());
    let vault_server = actix_web::HttpServer::new(|| {
        actix_web::App::new().route(
            "/v1/secret/data/mp/device-token-envelope",
            actix_web::web::get().to(|request: actix_web::HttpRequest| async move {
                assert_eq!(
                    request.headers().get("X-Vault-Token").unwrap(),
                    "fixture-vault-token"
                );
                actix_web::web::Json(serde_json::json!({
                    "data": {
                        "data": { "current_version": 1, "keys": { "1": STANDARD.encode([0x68; 32]) } },
                        "metadata": { "version": 1 }
                    }
                }))
            }),
        )
    })
    .workers(1)
    .disable_signals()
    .listen(vault)
    .unwrap()
    .run();
    let vault_handle = vault_server.handle();
    actix_web::rt::spawn(vault_server);
    let left_telemetry = directory.path().join("left-telemetry.log");
    let start = |seed, retry_enabled| {
        Node::start(
            &binary,
            directory.path(),
            &gateway_db,
            &redis,
            &prefix,
            &hosts,
            seed,
            &root,
            NodeOptions {
                vault: (seed == 0x83).then_some(vault_origin.as_str()),
                retry_enabled,
                transit: transit.as_ref(),
                telemetry: (drain_shutdown && seed == 0x81).then_some(left_telemetry.as_path()),
                event_bus_backend: if seed == 0x81 {
                    sender_event_bus_backend
                } else {
                    None
                },
                heartbeat_interval_seconds: (offline_exit == OfflineExit::Crash).then_some(1),
            },
        )
    };
    let mut left = start(0x81, false);
    let mut right = start(0x83, false);
    left.wait_ready(&https).await;
    right.wait_ready(&https).await;
    let left_key = discover(&https, &left, &root.verifying_key()).await;
    let right_key = discover(&https, &right, &root.verifying_key()).await;
    assert_ne!(left_key.key_id, right_key.key_id);
    let left_url = format!("wss://{}/ws/integrated", left.address);
    let right_url = format!("wss://{}/ws/integrated", right.address);
    let mut auth = Auth::start(
        directory.path(),
        &login.url,
        &secret,
        &left_url,
        &left_key,
        transit.as_ref(),
        None,
    )
    .await;
    auth.wait_live(&https).await;
    let certificate_status = p2p_enabled.then(|| {
        let issuer = auth
            .transit_certificate_key
            .unwrap_or_else(|| SigningKey::from_bytes(&[0x21; 32]).verifying_key())
            .to_bytes();
        DeviceCertificateKeyRepository::activate(
            &mut db,
            "fixture:standalone-p2p",
            &issuer,
            chrono::Utc::now(),
        )
        .unwrap();
        let reader = Login::create_with_grants(&database, &mut db, "GRANT mp_auth_readonly TO");
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::new(reader.url.as_str()))
            .unwrap();
        CertificateStatusProbe {
            authority: DeviceCertificateStatusService::new(pool, Arc::new(SystemClock)),
            scope,
            issuer,
            _reader: reader,
        }
    });
    let sending = sender.issue(&https, &auth, &left_url, &left_key).await;
    let receiving = receiver.issue(&https, &auth, &left_url, &left_key).await;
    if let Some(probe) = &certificate_status {
        for credential in [&sending, &receiving] {
            assert_eq!(
                probe
                    .status(credential.device_certificate.as_deref().unwrap())
                    .await,
                DeviceCertificateStatus::Valid
            );
        }
        println!("G4_DEVICE_CERTIFICATE_STATUS sender=valid receiver=valid");
    }
    let sender_id = sending.im_user_id.parse().unwrap();
    let sender_device = sending.im_device_id.parse().unwrap();
    let receiver_id = receiving.im_user_id.parse().unwrap();
    let receiver_device = receiving.im_device_id.parse().unwrap();
    assert_ne!(sender_id, receiver_id);
    let (_, mut send_socket) = wss.ws(left_url.as_str()).connect().await.unwrap();
    let (status, session, send_wire) = wire2_socket::open_wire_with_state(
        &mut send_socket,
        sender.handshake(left_key.clone()),
        ClientAuth {
            access_token: sending.protocol_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::AUTHENTICATED, "{:?}", session.reason);
    let (_, mut recv_socket) = wss.ws(right_url.as_str()).connect().await.unwrap();
    let (status, receiver_open, recv_wire) = wire2_socket::open_wire_with_state(
        &mut recv_socket,
        receiver.handshake(right_key),
        ClientAuth {
            access_token: receiving.protocol_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        status,
        session_state::AUTHENTICATED,
        "{:?}",
        receiver_open.reason
    );

    let send_start: UpdatesGetStateResponse = rpc(
        &mut send_socket,
        &send_wire,
        1,
        ApiMethodId::ApiUpdatesGetstate,
        Vec::new(),
    )
    .await;
    let recv_start: UpdatesGetStateResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        1,
        ApiMethodId::ApiUpdatesGetstate,
        Vec::new(),
    )
    .await;
    let mut local = recv_start.sync_state.unwrap();
    if p2p_enabled {
        verify_peer_registry(
            (&mut send_socket, &send_wire),
            (&mut recv_socket, &recv_wire),
            (receiver_id, receiver_device),
            (sender_id, sender_device),
            receiving.device_certificate.clone().unwrap(),
            &receiver.signer,
        )
        .await;
    }
    let keyspace = CacheKeyspace::new("test", Some(&prefix)).unwrap();
    let cache = CacheClient::open(&redis, keyspace.clone()).unwrap();
    let presence = probe_peer_presence(&cache, APP_ID, receiver_id, 2).await;
    let online: HashSet<_> = presence
        .values()
        .flat_map(|devices| devices.iter().copied())
        .collect();
    assert_eq!(online, [receiver_device].into());
    assert_eq!(
        presence
            .values()
            .filter(|devices| !devices.is_empty())
            .count(),
        1
    );
    let other_app_presence = probe_peer_presence(&cache, APP_ID + 1, receiver_id, 2).await;
    assert!(other_app_presence.values().all(HashSet::is_empty));

    let profile_request = |user_id| {
        UsersGetFullUserRequest {
            id: Some(InputUser {
                kind: Some(input_user::Kind::InputUser(InputUserCtor {
                    user_id,
                    ..Default::default()
                })),
            }),
        }
        .encode_to_vec()
    };
    let receiver_profile = |profile: UsersGetFullUserResponse| {
        let Some(users_user_full::Kind::UsersUserFull(full)) = profile.result.unwrap().kind else {
            panic!("expected an on-demand IM profile");
        };
        let Some(user::Kind::User(display)) = full.users.into_iter().next().unwrap().kind else {
            panic!("expected a mapped user");
        };
        assert_eq!(display.id, receiver_id);
        display
    };
    let token = "standalone-process-fcm-fixture";
    let register_request = AccountRegisterDeviceRequest {
        token_type: 2,
        token: token.into(),
        use_verified_device_owners: true,
        ..Default::default()
    };
    let registration: AccountRegisterDeviceResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        6,
        ApiMethodId::ApiAccountRegisterdevice,
        register_request.encode_to_vec(),
    )
    .await;
    assert!(registration.result);
    assert!(registration.endpoint_version.unwrap() > 0);

    let endpoints = PostgresDeviceTokenEndpoints::new(
        Pool::builder()
            .max_size(1)
            .build(ConnectionManager::new(gateway_db.clone()))
            .unwrap(),
    );
    let ownership = DeviceTokenEndpointOwnerScope {
        tenant_id: tenant,
        app_id: APP_ID,
        owner: DeviceTokenOwnerRelation {
            user_id: receiver_id,
            device_id: receiver_device,
        },
    };
    let stored = endpoints.list_for_owner(&ownership).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].owner_snapshot, [ownership.owner].into());
    assert_eq!(stored[0].token_key_version, 1);
    assert_ne!(stored[0].encrypted_token, token.as_bytes());
    let observation = PostgresDeviceTokenEndpoints::new(
        Pool::builder()
            .max_size(1)
            .build(ConnectionManager::new(database.clone()))
            .unwrap(),
    );
    let other_app = APP_ID + 1;
    let other_tenant = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{other_tenant}','Another tenant','other.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
         VALUES ('{other_host}','{other_tenant}','hosts_other_e2e','Other E2E',ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{other_tenant}', {other_app}, '{other_host}', 'production');"
    ))
    .unwrap();
    let other_key = DeviceTokenEndpointKey {
        tenant_id: other_tenant,
        app_id: other_app,
        ..stored[0].key.clone()
    };
    let other_endpoint = endpoints
        .register_for_device(replay_endpoint(
            &stored[0],
            other_key.clone(),
            ownership.owner,
        ))
        .await
        .unwrap();
    wait_for_endpoint_events(&observation, &stored[0].key, 1).await;
    assert_eq!(endpoints.list_for_owner(&ownership).await.unwrap(), stored);

    let replay: AccountRegisterDeviceResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        7,
        ApiMethodId::ApiAccountRegisterdevice,
        register_request.encode_to_vec(),
    )
    .await;
    assert_eq!(replay, registration);

    let unrelated: AccountUnregisterDeviceResponse = rpc(
        &mut send_socket,
        &send_wire,
        13,
        ApiMethodId::ApiAccountUnregisterdevice,
        AccountUnregisterDeviceRequest {
            token_type: 2,
            token: token.into(),
            expected_version: registration.endpoint_version,
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    assert!(!unrelated.result);

    let stale = rpc_response(
        &mut recv_socket,
        &recv_wire,
        8,
        ApiMethodId::ApiAccountUnregisterdevice,
        AccountUnregisterDeviceRequest {
            token_type: 2,
            token: token.into(),
            expected_version: Some(registration.endpoint_version.unwrap() + 1),
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    assert!(matches!(
        stale.result,
        Some(api_response::Result::Error(error)) if error.code == 409
    ));

    let removed: AccountUnregisterDeviceResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        9,
        ApiMethodId::ApiAccountUnregisterdevice,
        AccountUnregisterDeviceRequest {
            token_type: 2,
            token: token.into(),
            expected_version: registration.endpoint_version,
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    assert!(removed.result);
    assert!(endpoints
        .list_for_owner(&ownership)
        .await
        .unwrap()
        .is_empty());
    let replacement: AccountRegisterDeviceResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        10,
        ApiMethodId::ApiAccountRegisterdevice,
        register_request.encode_to_vec(),
    )
    .await;
    assert!(replacement.result);
    assert!(replacement.endpoint_version.unwrap() > registration.endpoint_version.unwrap());
    let first: MessagesSendResponse = rpc(
        &mut send_socket,
        &send_wire,
        14,
        ApiMethodId::ApiMessagesSend,
        batch(sender_id, receiver_id, 1..=1),
    )
    .await;
    assert_eq!(first.results[0].pts, send_start.sync_state.unwrap().pts + 1);
    let live = next_message(&mut recv_socket, &recv_wire).await;
    assert!(matches!(live.fields, Fields::Push { .. }));
    let Some(uk_updates::Kind::Updates(packet)) = uk::decode_push(&live).unwrap().kind else {
        panic!("expected a Redis-routed update packet");
    };
    local.pts += 1;
    assert_eq!(
        packet.updates.iter().map(position).collect::<Vec<_>>(),
        [(local.pts, "standalone-message-1".into())]
    );

    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: sender_id.min(receiver_id),
        user_hi: sender_id.max(receiver_id),
        ..Default::default()
    };
    let first_seq = first.results[0].key.as_ref().unwrap().conv_seq;
    let mark_read = MessagesReadHistoryRequest {
        conversation: Some(conversation.clone()),
        max_conv_seq: first_seq,
        ..Default::default()
    }
    .encode_to_vec();
    let receipt: MessagesReadHistoryResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        11,
        ApiMethodId::ApiMessagesReadhistory,
        mark_read.clone(),
    )
    .await;
    let Some(messages_affected_messages::Kind::MessagesAffectedMessages(receipt)) =
        receipt.result.unwrap().kind
    else {
        panic!("expected the reader PTS receipt");
    };
    local.pts += 1;
    assert_eq!((receipt.pts, receipt.pts_count), (local.pts, 1));
    let outbox = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let push = next_message(&mut send_socket, &send_wire).await;
            let Some(uk_updates::Kind::Updates(packet)) = uk::decode_push(&push).unwrap().kind
            else {
                continue;
            };
            if let Some(receipt) = packet
                .updates
                .into_iter()
                .find_map(|update| match update.kind {
                    Some(uk_update::Kind::UpdateReadHistoryOutbox(receipt)) => Some(receipt),
                    _ => None,
                })
            {
                return receipt;
            }
        }
    })
    .await
    .expect("sender on the other gateway receives the read receipt");
    assert_eq!(outbox.conversation, Some(conversation.clone()));
    assert_eq!(outbox.max_conv_seq, first_seq);
    assert_eq!(outbox.pts, first.results[0].pts + 1);
    let sender_dialogs: MessagesGetDialogsResponse = rpc(
        &mut send_socket,
        &send_wire,
        15,
        ApiMethodId::ApiMessagesGetdialogs,
        Vec::new(),
    )
    .await;
    assert_eq!(sender_dialogs.items[0].read_outbox_max_conv_seq, first_seq);
    let repeated: MessagesReadHistoryResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        12,
        ApiMethodId::ApiMessagesReadhistory,
        mark_read,
    )
    .await;
    let Some(messages_affected_messages::Kind::MessagesAffectedMessages(repeated)) =
        repeated.result.unwrap().kind
    else {
        panic!("expected the repeated reader PTS receipt");
    };
    assert_eq!((repeated.pts, repeated.pts_count), (local.pts, 0));
    println!("STANDALONE_READ_RECEIPT_PASS remote=1 replay_pts=0");

    let action = SendMessageAction {
        kind: Some(send_message_action::Kind::SendMessageTypingAction(
            SendMessageTypingActionCtor {},
        )),
    };
    let typing_request = |user_id, app_id| {
        MessagesSetTypingRequest {
            peer: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                    user_id,
                    app_id,
                    ..Default::default()
                })),
            }),
            top_msg_id: None,
            action: Some(action.clone()),
        }
        .encode_to_vec()
    };
    let typing: MessagesSetTypingResponse = rpc(
        &mut send_socket,
        &send_wire,
        16,
        ApiMethodId::ApiMessagesSettyping,
        typing_request(receiver_id, None),
    )
    .await;
    assert!(typing.result);
    let push = next_message(&mut recv_socket, &recv_wire).await;
    let Some(uk_updates::Kind::Updates(packet)) = uk::decode_push(&push).unwrap().kind else {
        panic!("expected a realtime typing packet from the other gateway");
    };
    assert_eq!(packet.seq, 0);
    assert!(matches!(
        packet.updates.as_slice(),
        [UkUpdate { kind: Some(uk_update::Kind::UpdateUserTyping(typing)) }]
            if typing.user_id == sender_id && typing.action.as_ref() == Some(&action)
    ));
    let after_typing: UpdatesGetStateResponse = rpc(
        &mut recv_socket,
        &recv_wire,
        13,
        ApiMethodId::ApiUpdatesGetstate,
        Vec::new(),
    )
    .await;
    assert_eq!(after_typing.sync_state.unwrap().pts, local.pts);
    let denied = rpc_response(
        &mut send_socket,
        &send_wire,
        17,
        ApiMethodId::ApiMessagesSettyping,
        typing_request(receiver_id, Some(APP_ID + 1)),
    )
    .await;
    assert!(matches!(denied.result, Some(api_response::Result::Error(error)) if error.code == 403));

    let online_profile = receiver_profile(
        rpc(
            &mut send_socket,
            &send_wire,
            18,
            ApiMethodId::ApiUsersGetfulluser,
            profile_request(receiver_id),
        )
        .await,
    );
    let receiver_username = online_profile
        .username
        .expect("a registered contact has a public username");
    assert_eq!(receiver_username.len(), 16);
    assert!(receiver_username
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric()));
    let now = chrono::Utc::now().timestamp();
    assert!(
        matches!(online_profile.status.and_then(|status| status.kind),
        Some(user_status::Kind::UserStatusOnline(status))
            if (now + 1..=now + 30).contains(&i64::from(status.expires)))
    );

    if p2p_enabled {
        for (socket, wire, account, certificate, signer, endpoint) in [
            (
                &mut send_socket,
                &send_wire,
                (sender_id, sender_device),
                sending.device_certificate.clone().unwrap(),
                &sender.signer,
                "standalone-call-left",
            ),
            (
                &mut recv_socket,
                &recv_wire,
                (receiver_id, receiver_device),
                receiving.device_certificate.clone().unwrap(),
                &receiver.signer,
                "standalone-call-right",
            ),
        ] {
            let registered: P2pPeerRegisterResponse = rpc(
                socket,
                wire,
                20,
                ApiMethodId::ApiP2pPeerregister,
                peer_registration(account, endpoint, certificate, signer).encode_to_vec(),
            )
            .await;
            assert!(registered.success);
        }
        let invited: P2pCallRequestResponse = rpc(
            &mut send_socket,
            &send_wire,
            21,
            ApiMethodId::ApiP2pCallrequest,
            call_offer((sender_id, sender_device), (receiver_id, receiver_device)).encode_to_vec(),
        )
        .await;
        assert!(invited.success);
        assert_eq!(invited.delivery_acks.len(), 1);
        assert_eq!(
            invited.delivery_acks[0].route,
            P2pRouteValue::P2pRouteRelay as i32
        );
        let offer = next_call_signal(&mut recv_socket, &recv_wire).await;
        assert_eq!(offer.call_id, ONLINE_CALL_ID);
        assert_eq!(
            offer.signal_type,
            P2pCallSignalTypeValue::P2pCallSignalOffer as i32
        );
        assert_eq!(
            offer.encrypted_signal,
            call_offer((sender_id, sender_device), (receiver_id, receiver_device)).encrypted_offer
        );
        assert_eq!(
            (offer.target_account_id, offer.target_device_id),
            (receiver_id, receiver_device)
        );
        let answer = P2pCallSignal {
            call_id: ONLINE_CALL_ID.into(),
            app_id: APP_ID,
            sender_account_id: receiver_id,
            sender_device_id: receiver_device,
            target_account_id: sender_id,
            target_device_id: sender_device,
            signal_type: P2pCallSignalTypeValue::P2pCallSignalAnswer as i32,
            encrypted_signal: vec![0x27, 0x8b, 0x15],
            ..Default::default()
        };
        let accepted: P2pCallAcceptResponse = rpc(
            &mut recv_socket,
            &recv_wire,
            21,
            ApiMethodId::ApiP2pCallaccept,
            P2pCallAcceptRequest {
                call_id: ONLINE_CALL_ID.into(),
                answer_signal: Some(answer.clone()),
            }
            .encode_to_vec(),
        )
        .await;
        assert!(accepted.success);
        let received = next_call_signal(&mut send_socket, &send_wire).await;
        assert_eq!(received.signal_type, answer.signal_type);
        assert_eq!(received.encrypted_signal, answer.encrypted_signal);
        assert_eq!(
            (received.target_account_id, received.target_device_id),
            (sender_id, sender_device)
        );

        let ice = P2pCallSignal {
            call_id: ONLINE_CALL_ID.into(),
            app_id: APP_ID,
            sender_account_id: sender_id,
            sender_device_id: sender_device,
            target_account_id: receiver_id,
            target_device_id: receiver_device,
            signal_type: P2pCallSignalTypeValue::P2pCallSignalIce as i32,
            encrypted_signal: vec![0x42, 0x9b, 0x16],
            ..Default::default()
        };
        let denied = rpc_response(
            &mut send_socket,
            &send_wire,
            22,
            ApiMethodId::ApiP2pCallsendsignal,
            P2pCallSendSignalRequest {
                signal: Some(P2pCallSignal {
                    target_device_id: receiver_device.wrapping_add(1),
                    ..ice.clone()
                }),
            }
            .encode_to_vec(),
        )
        .await;
        assert!(
            matches!(denied.result, Some(api_response::Result::Error(err))
            if err.code == error_code::PERMISSION_DENIED)
        );
        let ice_ack: P2pCallSendSignalResponse = rpc(
            &mut send_socket,
            &send_wire,
            23,
            ApiMethodId::ApiP2pCallsendsignal,
            P2pCallSendSignalRequest {
                signal: Some(ice.clone()),
            }
            .encode_to_vec(),
        )
        .await;
        assert_eq!(
            ice_ack.ack.unwrap().route,
            P2pRouteValue::P2pRouteRelay as i32
        );
        let received = next_call_signal(&mut recv_socket, &recv_wire).await;
        assert_eq!(received.signal_type, ice.signal_type);
        assert_eq!(received.encrypted_signal, ice.encrypted_signal);
        let state: P2pCallGetStateResponse = rpc(
            &mut recv_socket,
            &recv_wire,
            22,
            ApiMethodId::ApiP2pCallgetstate,
            P2pCallGetStateRequest {
                call_id: ONLINE_CALL_ID.into(),
                app_id: APP_ID,
                account_id: receiver_id,
            }
            .encode_to_vec(),
        )
        .await;
        assert_eq!(state.state, "connecting");
    }

    if offline_exit == OfflineExit::PartialDispatch {
        let second_endpoint: AccountRegisterDeviceResponse = rpc(
            &mut recv_socket,
            &recv_wire,
            35,
            ApiMethodId::ApiAccountRegisterdevice,
            AccountRegisterDeviceRequest {
                token_type: mp_im::push::token_registration::HARMONY_TOKEN_TYPE,
                token: "standalone-harmony-fixture".into(),
                use_verified_device_owners: true,
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await;
        assert!(second_endpoint.result);
    }
    recv_socket.send(Ws::Close(None)).await.unwrap();
    drop(recv_socket);
    right.stop().await;
    let disconnected = probe_peer_presence(&cache, APP_ID, receiver_id, 1).await;
    assert!(disconnected.values().all(HashSet::is_empty));
    let offline_profile = receiver_profile(
        rpc(
            &mut send_socket,
            &send_wire,
            24,
            ApiMethodId::ApiUsersGetfulluser,
            profile_request(receiver_id),
        )
        .await,
    );
    assert_eq!(
        offline_profile.username.as_deref(),
        Some(receiver_username.as_str())
    );
    assert!(
        matches!(offline_profile.status.and_then(|status| status.kind),
        Some(user_status::Kind::UserStatusOffline(status)) if status.was_online == 0)
    );

    // A registered node without a presence subscriber must prevent an offline claim.
    let unresponsive_node_id = u64::MAX;
    let registry_key = keyspace.key("mp:im:cluster").unwrap();
    let unresponsive_node = RedisClusterRegistry::new(
        &redis,
        registry_key.as_str(),
        unresponsive_node_id,
        "http://127.0.0.1:0".into(),
        2,
    )
    .unwrap();
    assert!(unresponsive_node
        .push_presence_members()
        .unwrap()
        .contains(&unresponsive_node_id));
    let unknown_profile = receiver_profile(
        rpc(
            &mut send_socket,
            &send_wire,
            25,
            ApiMethodId::ApiUsersGetfulluser,
            profile_request(receiver_id),
        )
        .await,
    );
    unresponsive_node.unregister_node(unresponsive_node_id);
    assert_eq!(
        unknown_profile.username.as_deref(),
        Some(receiver_username.as_str())
    );
    assert!(unknown_profile.status.is_none());
    println!("STANDALONE_PEER_PRESENCE_PASS peers=2 remote_devices=1 scope_isolated=1 stopped=1 unanswered=1");
    println!("STANDALONE_PEER_PRESENCE_PASS peers=2 remote_devices=1 scope_isolated=1 stopped=1");
    if offline_exit == OfflineExit::PartialDispatch {
        // Given: FCM can record its outcome and the first Harmony write is interrupted.
        db.batch_execute(
            "CREATE SEQUENCE public.fcm_outcome_writes;
             CREATE SEQUENCE public.harmony_outcome_writes;
             CREATE FUNCTION public.interrupt_first_harmony_outcome() RETURNS trigger
             LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
             BEGIN
                 IF NEW.provider = 'fcm' THEN
                     PERFORM nextval('public.fcm_outcome_writes');
                 ELSIF NEW.provider = 'harmony' THEN
                     IF nextval('public.harmony_outcome_writes') = 1 THEN
                         RAISE EXCEPTION 'fixture interrupts the first Harmony outcome write';
                     END IF;
                 END IF;
                 RETURN NEW;
             END $$;
             CREATE TRIGGER interrupt_first_harmony_outcome
             BEFORE INSERT ON ab_im.external_push_failures
             FOR EACH ROW EXECUTE FUNCTION public.interrupt_first_harmony_outcome();",
        )
        .unwrap();
        // When: the recipient is offline and the real gateway dispatches a message.
        let sent: MessagesSendResponse = rpc(
            &mut send_socket,
            &send_wire,
            34,
            ApiMethodId::ApiMessagesSend,
            batch(sender_id, receiver_id, 2..=2),
        )
        .await;
        assert_eq!(sent.results.len(), 1);
        // Then: the intent is cleared after retrying Harmony, with one FCM outcome write.
        #[derive(diesel::QueryableByName)]
        struct Writes {
            #[diesel(sql_type = diesel::sql_types::Bool)]
            unsettled: bool,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            fcm: i64,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            harmony: i64,
        }
        let writes = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let writes: Writes = diesel::sql_query(
                    "SELECT EXISTS (SELECT FROM ab_im.im_offline_push_intents
                       WHERE user_id=$1 AND pts>$2) AS unsettled,
                       (SELECT CASE WHEN is_called THEN last_value ELSE 0 END
                          FROM public.fcm_outcome_writes) AS fcm,
                       (SELECT CASE WHEN is_called THEN last_value ELSE 0 END
                          FROM public.harmony_outcome_writes) AS harmony",
                )
                .bind::<diesel::sql_types::BigInt, _>(receiver_id)
                .bind::<diesel::sql_types::BigInt, _>(local.pts)
                .get_result(&mut db)
                .unwrap();
                if !writes.unsettled && writes.harmony >= 2 {
                    break writes;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("gateway must complete the offline intent after the injected write failure");
        assert_eq!(writes.fcm, 1, "completed FCM outcome must not be repeated");
        assert_eq!(
            writes.harmony, 2,
            "only unsettled Harmony outcome may repeat"
        );
        send_socket.send(Ws::Close(None)).await.unwrap();
        drop(send_socket);
        left.stop().await;
        vault_handle.stop(false).await;
        println!("STANDALONE_OFFLINE_ENDPOINT_SETTLEMENT_PASS fcm=1 harmony=2");
        return;
    }

    let offline_mailbox = mailbox_item(
        "p2p-offline-after-node-shutdown",
        (sender_id, sender_device),
        (receiver_id, receiver_device),
    );
    let offline_offer = P2pCallRequestRequest {
        call_id: OFFLINE_CALL_ID.into(),
        ..call_offer((sender_id, sender_device), (receiver_id, receiver_device))
    };
    if p2p_enabled {
        let ended: P2pCallHangupResponse = rpc(
            &mut send_socket,
            &send_wire,
            30,
            ApiMethodId::ApiP2pCallhangup,
            P2pCallHangupRequest {
                call_id: ONLINE_CALL_ID.into(),
                app_id: APP_ID,
                account_id: sender_id,
                device_id: sender_device,
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await;
        assert!(ended.success);
        let offline_invited: P2pCallRequestResponse = rpc(
            &mut send_socket,
            &send_wire,
            31,
            ApiMethodId::ApiP2pCallrequest,
            offline_offer.encode_to_vec(),
        )
        .await;
        assert!(offline_invited.success);
        assert_eq!(offline_invited.delivery_acks.len(), 1);
        assert_eq!(
            offline_invited.delivery_acks[0].route,
            P2pRouteValue::P2pRouteMailbox as i32
        );
        let registration: P2pPeerRegisterResponse = rpc(
            &mut send_socket,
            &send_wire,
            32,
            ApiMethodId::ApiP2pPeerregister,
            peer_registration(
                (sender_id, sender_device),
                "standalone-p2p-offline-sender",
                sending.device_certificate.clone().unwrap(),
                &sender.signer,
            )
            .encode_to_vec(),
        )
        .await;
        assert!(registration.success);
        let queued: P2pMailboxPutBatchResponse = rpc(
            &mut send_socket,
            &send_wire,
            33,
            ApiMethodId::ApiP2pMailboxputbatch,
            P2pMailboxPutBatchRequest {
                items: vec![offline_mailbox.clone()],
            }
            .encode_to_vec(),
        )
        .await;
        assert_eq!(queued.accepted_item_ids, [offline_mailbox.item_id.clone()]);
    }
    let mut credential_lock = drain_shutdown.then(|| {
        let mut connection = PgConnection::establish(&database).unwrap();
        connection
            .batch_execute("BEGIN; LOCK TABLE mp_identity.push_credential IN ACCESS EXCLUSIVE MODE")
            .unwrap();
        connection
    });
    let offline: MessagesSendResponse = rpc(
        &mut send_socket,
        &send_wire,
        34,
        ApiMethodId::ApiMessagesSend,
        batch(sender_id, receiver_id, 2..=6),
    )
    .await;
    assert_eq!(offline.results.len(), 5);
    #[derive(diesel::QueryableByName)]
    struct OfflineAttempt {
        #[diesel(sql_type = diesel::sql_types::Text)]
        next_retry_at_or_status: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        provider_error: String,
    }
    use diesel::{
        sql_types::{BigInt, Uuid as SqlUuid},
        OptionalExtension,
    };
    if let Some(mut lock) = credential_lock.take() {
        #[derive(diesel::QueryableByName)]
        struct Flag {
            #[diesel(sql_type = diesel::sql_types::Bool)]
            present: bool,
        }
        let durable_queue: Flag = diesel::sql_query(
            "SELECT to_regclass('ab_im.im_offline_push_intents') IS NOT NULL AS present",
        )
        .get_result(&mut db)
        .unwrap();
        assert!(
            durable_queue.present,
            "committed offline messages require a durable dispatch queue"
        );
        #[derive(diesel::QueryableByName)]
        struct IntentCount {
            #[diesel(sql_type = BigInt)]
            total: i64,
        }
        let count_intents = |conn: &mut PgConnection| {
            diesel::sql_query(
                "SELECT count(*) AS total FROM ab_im.im_offline_push_intents
                 WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3 AND pts>$4",
            )
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(APP_ID)
            .bind::<BigInt, _>(receiver_id)
            .bind::<BigInt, _>(local.pts)
            .get_result::<IntentCount>(conn)
            .unwrap()
            .total
        };
        assert_eq!(
            count_intents(&mut db),
            5,
            "one durable intent per committed message"
        );
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let waiting: Flag = diesel::sql_query(
                    "SELECT EXISTS (SELECT FROM pg_locks
                       WHERE relation = 'mp_identity.push_credential'::regclass
                         AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                         AND NOT granted) AS present",
                )
                .get_result(&mut db)
                .unwrap();
                if waiting.present {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("first offline attempt must be waiting for the provider lookup");
        if offline_exit == OfflineExit::Crash {
            for (request_id, first) in (60..).zip((7..=301).step_by(25)) {
                let last = (first + 24).min(301);
                let sent: MessagesSendResponse = rpc(
                    &mut send_socket,
                    &send_wire,
                    request_id,
                    ApiMethodId::ApiMessagesSend,
                    batch(sender_id, receiver_id, first..=last),
                )
                .await;
                assert_eq!(sent.results.len(), (last - first + 1) as usize);
            }
            let replay: MessagesSendResponse = rpc(
                &mut send_socket,
                &send_wire,
                99,
                ApiMethodId::ApiMessagesSend,
                batch(sender_id, receiver_id, 2..=6),
            )
            .await;
            assert_eq!(replay.results.len(), 5);
            assert!(replay.results.iter().all(|entry| entry.duplicate));
            assert_eq!(
                count_intents(&mut db),
                300,
                "every new message has one intent"
            );
            left.process.kill().await.unwrap();
            drop(send_socket);
            lock.batch_execute("COMMIT").unwrap();
            assert_eq!(
                count_intents(&mut db),
                300,
                "a killed process cannot acknowledge intents"
            );
            let expired = diesel::sql_query(
                "UPDATE ab_im.im_offline_push_intents
                    SET next_attempt_at=now() - interval '1 second'
                  WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3 AND pts>$4
                    AND claim_id IS NOT NULL AND next_attempt_at>now()",
            )
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(APP_ID)
            .bind::<BigInt, _>(receiver_id)
            .bind::<BigInt, _>(local.pts)
            .execute(&mut db)
            .unwrap();
            assert_eq!(expired, 5, "the interrupted gateway leased the full batch");
            let mut replacement = start(0x83, false);
            replacement.wait_ready(&https).await;
            tokio::time::timeout(Duration::from_secs(20), async {
                while count_intents(&mut db) != 0 {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
            .await
            .expect("the replacement gateway must settle the full recovered backlog");
            let outcome: Flag = diesel::sql_query(
                "SELECT EXISTS (SELECT FROM ab_im.external_push_failures
                   WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3
                     AND device_id=$4 AND next_retry_at_or_status='terminal:provider_unavailable'
                     AND endpoint_identity IS NOT NULL) AS present",
            )
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(APP_ID)
            .bind::<BigInt, _>(receiver_id)
            .bind::<BigInt, _>(receiver_device)
            .get_result(&mut db)
            .unwrap();
            assert!(
                outcome.present,
                "recovery must dispatch to the offline endpoint"
            );
            replacement.stop().await;
            vault_handle.stop(false).await;
            println!("STANDALONE_OFFLINE_INTENT_RECOVERY_PASS expired=5 settled=300");
            return;
        }
        send_socket.send(Ws::Close(None)).await.unwrap();
        drop(send_socket);
        let stop = left.stop();
        tokio::pin!(stop);
        let stop_requested = async {
            while !std::fs::read_to_string(&left_telemetry)
                .unwrap()
                .contains("IM background stop requested")
            {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        };
        let exited = tokio::select! {
            () = &mut stop => true,
            result = tokio::time::timeout(Duration::from_secs(7), stop_requested) => {
                result.expect("gateway requests background shutdown");
                false
            }
        };
        lock.batch_execute("COMMIT").unwrap();
        if !exited {
            stop.await;
        }
        let recorded: Flag = diesel::sql_query(
            "SELECT EXISTS (SELECT FROM ab_im.external_push_failures
               WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
                 AND provider = 'fcm' AND next_retry_at_or_status = 'terminal:provider_unavailable'
                 AND endpoint_identity IS NOT NULL) AS present",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(APP_ID)
        .bind::<BigInt, _>(receiver_id)
        .bind::<BigInt, _>(receiver_device)
        .get_result(&mut db)
        .unwrap();
        assert!(
            recorded.present,
            "shutdown must finish the first offline push attempt"
        );
        let has_claims: Flag = diesel::sql_query(
            "SELECT EXISTS (SELECT FROM ab_im.im_offline_push_intents
               WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3 AND pts>$4
                 AND claim_id IS NOT NULL) AS present",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(APP_ID)
        .bind::<BigInt, _>(receiver_id)
        .bind::<BigInt, _>(local.pts)
        .get_result(&mut db)
        .unwrap();
        assert!(
            !has_claims.present,
            "shutdown must settle or release every claim"
        );
        if count_intents(&mut db) > 0 {
            let mut replacement = start(0x83, false);
            replacement.wait_ready(&https).await;
            tokio::time::timeout(Duration::from_secs(12), async {
                while count_intents(&mut db) != 0 {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
            .await
            .expect("a replacement gateway must finish any delayed intents");
            replacement.stop().await;
        }
        assert_eq!(
            count_intents(&mut db),
            0,
            "all intents are settled after shutdown and any needed recovery"
        );
        vault_handle.stop(false).await;
        println!("STANDALONE_OFFLINE_PUSH_DRAIN_PASS provider_outcome=1");
        return;
    }
    let attempt = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let attempt = diesel::sql_query(
                "SELECT next_retry_at_or_status, provider_error
                 FROM ab_im.external_push_failures
                 WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
                   AND provider = 'fcm' AND endpoint_identity IS NOT NULL",
            )
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(APP_ID)
            .bind::<BigInt, _>(receiver_id)
            .bind::<BigInt, _>(receiver_device)
            .get_result::<OfflineAttempt>(&mut db)
            .optional()
            .unwrap();
            if let Some(attempt) = attempt {
                break attempt;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("independent gateway assessed the offline device's host provider");
    assert_eq!(
        attempt.next_retry_at_or_status,
        "terminal:provider_unavailable"
    );
    if transit.is_some() {
        assert!(
            attempt.provider_error.contains("credential format"),
            "{}",
            attempt.provider_error
        );
        println!("STANDALONE_VAULT_TRANSIT_PASS tls=1 device_cert=1 scoped_push_decryption=1");
    } else {
        assert_eq!(attempt.provider_error, "host push provider unconfigured");
    }

    let (_, mut resumed_socket) = wss.ws(left_url.as_str()).connect().await.unwrap();
    let (status, resumed, resume_wire) = wire2_socket::open_wire_with_state(
        &mut resumed_socket,
        receiver.handshake(left_key.clone()),
        ClientAuth {
            resume_token: receiver_open.resume_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::RESUMED, "{:?}", resumed.reason);
    let unavailable = rpc_response(
        &mut resumed_socket,
        &resume_wire,
        1,
        ApiMethodId::ApiAccountRegisterdevice,
        register_request.encode_to_vec(),
    )
    .await;
    assert!(
        matches!(
            &unavailable.result,
            Some(api_response::Result::Error(error))
                if error.code == 503 && error.message == "RPC error: 503 - DEVICE_TOKEN_KEY_UNAVAILABLE"
        ),
        "unexpected response from keyless gateway: {unavailable:?}"
    );
    let retained = endpoints.list_for_owner(&ownership).await.unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(Some(retained[0].version), replacement.endpoint_version);
    let online = probe_peer_presence(&cache, APP_ID, receiver_id, 1).await;
    assert!(online
        .values()
        .any(|devices| devices.contains(&receiver_device)));
    let retry_store = DieselUpdatesBackend::new(
        Pool::builder()
            .max_size(1)
            .build(ConnectionManager::new(gateway_db.clone()))
            .unwrap(),
        Duration::from_secs(60),
    );
    let now = chrono::Utc::now().timestamp();
    let mut retry = ExternalPushFailureRecord::terminal(
        APP_ID,
        receiver_id,
        vec![receiver_device],
        Some(receiver_device),
        PushType::PtsUpdate,
        "fcm",
        "fixture HTTP 503",
        now - 2,
        "transient",
    );
    retry.endpoint_identity = Some(ExternalPushEndpointIdentity::new(
        retained[0].key.clone(),
        retained[0].version,
    ));
    let queued = retry
        .clone()
        .schedule_retry(retry_event_id(local.pts + 1), now - 2);
    let key = queued.failure_key();
    retry_store.enqueue_retry(queued).unwrap();
    assert!(retry_store.claim_retrying(&key, 0, 1, now - 1).unwrap());

    let legacy = retry
        .clone()
        .schedule_retry("legacy-msg-503".into(), now - 20);
    let legacy_key = legacy.failure_key();
    retry_store.enqueue_retry(legacy).unwrap();
    let other = ExternalPushFailureRecord {
        app_id: other_app,
        endpoint_identity: Some(ExternalPushEndpointIdentity::new(
            other_key.clone(),
            other_endpoint.version,
        )),
        ..retry.clone()
    }
    .schedule_retry(retry_event_id(local.pts + 1), now - 20);
    let other_retry_key = other.failure_key();
    retry_store.enqueue_retry(other).unwrap();

    let stale = ExternalPushFailureRecord {
        endpoint_identity: Some(ExternalPushEndpointIdentity::new(
            retained[0].key.clone(),
            registration.endpoint_version.unwrap(),
        )),
        ..retry
    }
    .schedule_retry(retry_event_id(local.pts + 2), now);
    let stale_key = stale.failure_key();
    retry_store.enqueue_retry(stale).unwrap();
    if p2p_enabled {
        seed_p2p_expiry(&mut db, tenant, (other_tenant, other_app));
    }
    let mut restarted = start(0x83, true);
    restarted.wait_ready(&https).await;
    if p2p_enabled {
        verify_p2p_expiry(&mut db).await;
    }
    assert_eq!(
        wait_for_retry_status(&mut db, &key, "terminal:device_online").await,
        2
    );
    assert_eq!(
        wait_for_retry_status(&mut db, &stale_key, "terminal:stale_endpoint_identity").await,
        1
    );
    restarted.stop().await;
    for key in [&legacy_key, &other_retry_key] {
        assert_eq!(
            wait_for_retry_status(&mut db, key, &format!("pending:{}", now - 20)).await,
            0
        );
    }
    assert!(!retry_store
        .settle_attempt(&key, 1, ExternalPushRetryOutcome::Succeeded)
        .unwrap());
    assert_eq!(
        wait_for_retry_status(&mut db, &key, "terminal:device_online").await,
        2
    );
    // Simulate two lease owners finishing out of order while the new lease is still active.
    assert!(retry_store
        .claim_retrying(&legacy_key, 0, 1, now - 1)
        .unwrap());
    assert!(retry_store
        .recover_expired_retrying(&legacy_key, 1, now)
        .unwrap());
    assert!(retry_store
        .claim_retrying(&legacy_key, 1, 2, now + 60)
        .unwrap());
    assert!(!retry_store
        .settle_attempt(&legacy_key, 1, ExternalPushRetryOutcome::Succeeded)
        .unwrap());
    let due = now + 240;
    assert!(retry_store
        .settle_attempt(
            &legacy_key,
            2,
            ExternalPushRetryOutcome::Pending {
                due,
                error: "fixture HTTP 503"
            },
        )
        .unwrap());
    assert_eq!(
        wait_for_retry_status(&mut db, &legacy_key, &format!("pending:{due}")).await,
        2
    );
    assert!(retry_store
        .claim_retrying(&legacy_key, 2, 3, due + 60)
        .unwrap());
    assert!(retry_store
        .settle_attempt(&legacy_key, 3, ExternalPushRetryOutcome::Succeeded)
        .unwrap());
    assert_eq!(
        wait_for_retry_status(&mut db, &legacy_key, "succeeded").await,
        3
    );
    println!("STANDALONE_OFFLINE_RETRY_PASS recovered=1 online=1 stale=1 untouched=2");

    let logout: AccountUnregisterDeviceResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        2,
        ApiMethodId::ApiAccountUnregisterdevice,
        AccountUnregisterDeviceRequest {
            unregister_current_device: true,
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    assert!(logout.result);
    assert!(endpoints
        .list_for_owner(&ownership)
        .await
        .unwrap()
        .is_empty());

    let from = local.pts;
    let difference: UpdatesGetDifferenceResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        3,
        ApiMethodId::ApiUpdatesGetdifference,
        UpdatesGetDifferenceRequest {
            from_state: Some(local),
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    assert_eq!(difference.sync_state.unwrap().pts, from + 5);
    let Some(updates_difference::Kind::UpdatesDifference(page)) = difference.result.unwrap().kind
    else {
        panic!("expected a complete difference");
    };
    assert_eq!(
        page.other_updates.iter().map(position).collect::<Vec<_>>(),
        (1..=5)
            .map(|i| (from + i, format!("standalone-message-{}", i + 1)))
            .collect::<Vec<_>>()
    );

    let dialogs: MessagesGetDialogsResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        4,
        ApiMethodId::ApiMessagesGetdialogs,
        Vec::new(),
    )
    .await;
    assert_eq!(dialogs.state.unwrap().pts, from + 5);
    assert_eq!(dialogs.items.len(), 1);
    let dialog = &dialogs.items[0];
    let head = offline
        .results
        .last()
        .unwrap()
        .key
        .as_ref()
        .unwrap()
        .conv_seq;
    assert_eq!(dialog.top_conv_seq, head);
    assert_eq!(dialog.unread_count, 5);
    assert_eq!(dialog.read_inbox_max_conv_seq, first_seq);
    assert_eq!(
        dialog
            .top_message
            .as_ref()
            .unwrap()
            .key
            .as_ref()
            .unwrap()
            .author_user_id,
        sender_id
    );
    let history: MessagesGetHistoryResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        5,
        ApiMethodId::ApiMessagesGethistory,
        MessagesGetHistoryRequest {
            conversation: dialog.conversation.clone(),
            before_conv_seq: head,
            limit: 2,
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    assert_eq!(history.top_conv_seq, head);
    assert_eq!(
        history
            .messages
            .iter()
            .map(|message| (
                message.key.as_ref().unwrap().conv_seq,
                message.key.as_ref().unwrap().author_user_id,
                message.out,
            ))
            .collect::<Vec<_>>(),
        [(head - 1, sender_id, false), (head - 2, sender_id, false)]
    );
    println!("STANDALONE_CONVERSATION_VIEW_PASS dialogs=1 history=2");

    let conversation = dialog.conversation.as_ref().unwrap();
    let session_ref = dialog_push_ref(&mut db, tenant, conversation.user_lo, conversation.user_hi);
    let resolve = MessagesGetPeerDialogsRequest {
        session_ref: Some(session_ref),
        peers: Vec::new(),
    };
    let by_ref: MessagesGetPeerDialogsResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        6,
        ApiMethodId::ApiMessagesGetpeerdialogs,
        resolve.encode_to_vec(),
    )
    .await;
    assert_eq!(by_ref.items.as_slice(), std::slice::from_ref(dialog));
    assert_eq!(by_ref.state.unwrap().pts, from + 5);
    assert!(!by_ref.has_more);
    let peer = dialog_peer(sender_id, Some(APP_ID));
    let by_peers: MessagesGetPeerDialogsResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        7,
        ApiMethodId::ApiMessagesGetpeerdialogs,
        MessagesGetPeerDialogsRequest {
            peers: vec![peer.clone(), peer.clone(), dialog_peer(i64::MAX, None)],
            session_ref: None,
        }
        .encode_to_vec(),
    )
    .await;
    assert_eq!(by_peers.items.as_slice(), std::slice::from_ref(dialog));
    for (request_id, request, code, reason) in [
        (
            8,
            MessagesGetPeerDialogsRequest {
                peers: vec![peer],
                ..resolve.clone()
            },
            400,
            "DIALOG_SELECTOR_CONFLICT",
        ),
        (
            9,
            MessagesGetPeerDialogsRequest {
                session_ref: Some("mp_ses_wrong_kind".into()),
                peers: Vec::new(),
            },
            400,
            "SESSION_REF_INVALID",
        ),
        (
            10,
            MessagesGetPeerDialogsRequest {
                peers: vec![dialog_peer(sender_id, Some(APP_ID + 1))],
                session_ref: None,
            },
            403,
            "PEER_APP_SCOPE_MISMATCH",
        ),
    ] {
        let response = rpc_response(
            &mut resumed_socket,
            &resume_wire,
            request_id,
            ApiMethodId::ApiMessagesGetpeerdialogs,
            request.encode_to_vec(),
        )
        .await;
        assert!(matches!(
            response.result,
            Some(api_response::Result::Error(error)) if error.code == code && error.message.ends_with(reason)
        ));
    }

    let outsider = Account::seed(&mut db, scope, "standalone-outsider", 0x44);
    let credential = outsider.issue(&https, &auth, &left_url, &left_key).await;
    let (_, mut outsider_socket) = wss.ws(left_url.as_str()).connect().await.unwrap();
    let (status, opened, outsider_wire) = wire2_socket::open_wire_with_state(
        &mut outsider_socket,
        outsider.handshake(left_key),
        ClientAuth {
            access_token: credential.protocol_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::AUTHENTICATED, "{:?}", opened.reason);
    let _: UpdatesGetStateResponse = rpc(
        &mut outsider_socket,
        &outsider_wire,
        1,
        ApiMethodId::ApiUpdatesGetstate,
        Vec::new(),
    )
    .await;
    for (request_id, request) in [
        (2, resolve),
        (
            3,
            MessagesGetPeerDialogsRequest {
                session_ref: Some(PublicIdKind::ImConversation.encode(Uuid::now_v7().as_u128())),
                peers: Vec::new(),
            },
        ),
    ] {
        let invisible: MessagesGetPeerDialogsResponse = rpc(
            &mut outsider_socket,
            &outsider_wire,
            request_id,
            ApiMethodId::ApiMessagesGetpeerdialogs,
            request.encode_to_vec(),
        )
        .await;
        assert!(invisible.items.is_empty() && invisible.state.is_some() && !invisible.has_more);
    }
    outsider_socket.send(Ws::Close(None)).await.unwrap();
    drop(outsider_socket);
    println!("STANDALONE_PEER_DIALOG_PASS reference=1 peers=1 isolation=1");

    cache
        .connect()
        .await
        .unwrap()
        .publish(IM_REVOCATION_CHANNEL, b"{}")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let still_active: UpdatesGetStateResponse = rpc(
        &mut resumed_socket,
        &resume_wire,
        11,
        ApiMethodId::ApiUpdatesGetstate,
        Vec::new(),
    )
    .await;
    assert_eq!(still_active.sync_state.unwrap().pts, from + 5);
    if p2p_enabled {
        verify_offline_calls(
            &mut resumed_socket,
            &resume_wire,
            (receiver_id, receiver_device),
            &offline_offer.encrypted_offer,
        )
        .await;
        verify_mailbox_delivery(&mut resumed_socket, &resume_wire, 16, &offline_mailbox).await;
        #[derive(diesel::QueryableByName)]
        struct RetentionRow {
            #[diesel(sql_type = BigInt)]
            app_id: i64,
        }
        let stale_events = "SELECT app_id FROM ab_im.p2p_peer_revocation_events
            WHERE account_id = 1 AND device_id = 1 ORDER BY app_id";
        diesel::sql_query(
            "INSERT INTO ab_im.p2p_peer_revocation_events
             (tenant_id, app_id, account_id, device_id, created_at)
             VALUES ($1, $2, 1, 1, now() - interval '6 minutes'),
                    ($3, $4, 1, 1, now() - interval '6 minutes')",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(APP_ID)
        .bind::<SqlUuid, _>(other_tenant)
        .bind::<BigInt, _>(other_app)
        .execute(&mut db)
        .unwrap();
        let mut serving = PgConnection::establish(&gateway_db).unwrap();
        let denied =
            diesel::sql_query("SELECT * FROM mp_im.purge_revoked_p2p_peers_for_host($1,$2,1000)")
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(APP_ID)
                .execute(&mut serving)
                .unwrap_err();
        assert!(denied.to_string().contains("permission denied"));
        let replacement = SigningKey::from_bytes(&[0x6b; 32]).verifying_key();
        let changed = diesel::sql_query(
            "UPDATE mp_auth.device_key SET public_key = $1
             WHERE tenant_id = $2 AND public_key = $3",
        )
        .bind::<diesel::sql_types::Binary, _>(replacement.as_bytes().as_slice())
        .bind::<SqlUuid, _>(tenant)
        .bind::<diesel::sql_types::Binary, _>(sender.signer.verifying_key().as_bytes().as_slice())
        .execute(&mut db)
        .unwrap();
        let committed_at = tokio::time::Instant::now();
        assert_eq!(changed, 1);
        let probe = certificate_status.as_ref().unwrap();
        let elapsed = probe
            .revocation_latency(sending.device_certificate.as_deref().unwrap(), committed_at)
            .await;
        assert_eq!(
            probe
                .status(receiving.device_certificate.as_deref().unwrap())
                .await,
            DeviceCertificateStatus::Valid
        );
        println!(
            "G4_DEVICE_CERTIFICATE_REVOCATION cause=device_rekey status=revoked peer=valid elapsed_ms={}",
            elapsed.as_millis()
        );
        let mut revocation_node = start(0x83, false);
        revocation_node.wait_ready(&https).await;
        let message = next_message(&mut resumed_socket, &resume_wire).await;
        let Some(uk_updates::Kind::UpdateShort(update)) = uk::decode_push(&message).unwrap().kind
        else {
            panic!("expected a standalone peer revocation update");
        };
        let Some(uk_update::Kind::UpdateP2pPeerExpired(expired)) = update.update.unwrap().kind
        else {
            panic!("expected a standalone peer revocation update");
        };
        let peer = expired.peer.unwrap();
        assert_eq!(
            (peer.app_id, peer.account_id, peer.device_id),
            (APP_ID, sender_id, sender_device)
        );
        assert_eq!(expired.reason, "device_revoked");
        assert!(!peer.same_user && peer.endpoint.is_none());
        assert_eq!(
            diesel::sql_query(stale_events)
                .load::<RetentionRow>(&mut db)
                .unwrap()
                .into_iter()
                .map(|row| row.app_id)
                .collect::<Vec<_>>(),
            [other_app]
        );
        let discovered: P2pPeerListResponse = rpc(
            &mut resumed_socket,
            &resume_wire,
            23,
            ApiMethodId::ApiP2pPeerlist,
            P2pPeerListRequest {
                app_id: APP_ID,
                account_id: sender_id,
                online_only: false,
            }
            .encode_to_vec(),
        )
        .await;
        assert!(discovered.peers.is_empty());
        let denied = rpc_response(
            &mut send_socket,
            &send_wire,
            35,
            ApiMethodId::ApiP2pPeerregister,
            peer_registration(
                (sender_id, sender_device),
                "old-proof-after-rekey",
                sending.device_certificate.unwrap(),
                &sender.signer,
            )
            .encode_to_vec(),
        )
        .await;
        assert!(
            matches!(denied.result, Some(api_response::Result::Error(err))
            if err.code == error_code::PERMISSION_DENIED)
        );
        let denied = rpc_response(
            &mut send_socket,
            &send_wire,
            36,
            ApiMethodId::ApiP2pMailboxputbatch,
            P2pMailboxPutBatchRequest {
                items: vec![mailbox_item(
                    "after-device-rekey",
                    (sender_id, sender_device),
                    (receiver_id, receiver_device),
                )],
            }
            .encode_to_vec(),
        )
        .await;
        assert!(
            matches!(denied.result, Some(api_response::Result::Error(err))
            if err.code == error_code::PERMISSION_DENIED)
        );
        revocation_node.stop().await;
        println!("STANDALONE_P2P_PEER_REVOCATION_PASS delivered=1 removed=1 scope_isolated=1 old_proof_denied=2");
    }

    let mut receipts = cache.subscribe(IM_REVOCATION_CHANNEL).await.unwrap();
    let (worker, context) = attach_revocation_worker(&login.url, cache).await;
    assert!(HostSessionRepository::revoke(
        &mut db,
        scope,
        "standalone-receiver",
        chrono::Utc::now()
    )
    .unwrap());
    let committed_at = tokio::time::Instant::now();
    if let Some(probe) = &certificate_status {
        let elapsed = probe
            .revocation_latency(
                receiving.device_certificate.as_deref().unwrap(),
                committed_at,
            )
            .await;
        println!(
            "G4_DEVICE_CERTIFICATE_REVOCATION cause=host_session_revoked status=revoked elapsed_ms={}",
            elapsed.as_millis()
        );
    }
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    let receipt = tokio::time::timeout(Duration::from_secs(2), receipts.next_payload())
        .await
        .expect("worker posted committed revocation receipt")
        .unwrap()
        .unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    assert!(receipt["job_id"].as_i64().unwrap() > 0);
    assert_eq!(receipt["reason"], "host_session_revoked");
    expect_revoked(&mut resumed_socket, &resume_wire, Duration::from_secs(5)).await;
    assert!(endpoints
        .list_for_owner(&ownership)
        .await
        .unwrap()
        .is_empty());
    // A delayed commit can outlive its authorization. The surviving gateway must reconcile it.
    let delayed = endpoints
        .register_for_device(replay_endpoint(
            &stored[0],
            stored[0].key.clone(),
            ownership.owner,
        ))
        .await
        .unwrap();
    assert!(delayed.version > replacement.endpoint_version.unwrap());
    wait_for_endpoint_events(&observation, &stored[0].key, 6).await;
    assert!(endpoints
        .list_for_owner(&ownership)
        .await
        .unwrap()
        .is_empty());
    let other_events = observation.list_outbox(&other_key).await.unwrap();
    assert_eq!(other_events.len(), 1);
    assert_eq!(
        other_events[0].status,
        DeviceTokenEndpointOutboxStatus::Pending
    );
    assert_eq!(
        endpoints.find(&other_key).await.unwrap(),
        Some(other_endpoint)
    );
    println!("STANDALONE_ENDPOINT_OUTBOX_PASS acknowledged=6 revoked_owner=1 tenant_isolated=1");

    let unaffected: UpdatesGetStateResponse = rpc(
        &mut send_socket,
        &send_wire,
        37,
        ApiMethodId::ApiUpdatesGetstate,
        Vec::new(),
    )
    .await;
    assert!(unaffected.sync_state.is_some());

    for (request_id, nickname) in [(38, "First Display"), (39, "Updated Display")] {
        diesel::sql_query(
            "UPDATE mp_auth.mp_user AS u SET nickname = $1 FROM mp_im.user_map AS m
             WHERE u.id = m.mp_user_id AND u.tenant_id = m.tenant_id
               AND m.tenant_id = $2 AND m.im_user_id = $3",
        )
        .bind::<diesel::sql_types::Text, _>(nickname)
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(receiver_id)
        .execute(&mut db)
        .map(|changed| assert_eq!(changed, 1))
        .unwrap();
        let profile: UsersGetFullUserResponse = rpc(
            &mut send_socket,
            &send_wire,
            request_id,
            ApiMethodId::ApiUsersGetfulluser,
            profile_request(receiver_id),
        )
        .await;
        let display = receiver_profile(profile);
        assert_eq!(
            display.first_name.as_deref(),
            nickname.split_whitespace().next()
        );
        assert_eq!(display.last_name.as_deref(), Some("Display"));
        assert_eq!(
            display.username.as_deref(),
            Some(receiver_username.as_str())
        );
    }
    let private_host = Uuid::now_v7();
    let private_user = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
         VALUES ('{private_host}','{tenant}','hosts_other_profile','Other profile',ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', {}, '{private_host}', 'production');
         INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source,host_app_id,host_user_id,nickname)
         VALUES ('{private_user}','{tenant}','other-profile-user','host','{private_host}','other','Private Name');",
        APP_ID + 2,
    )).unwrap();
    let private_id = super::super::allocate_protocol_user(&mut db, tenant, private_user);
    let private = rpc_response(
        &mut send_socket,
        &send_wire,
        40,
        ApiMethodId::ApiUsersGetfulluser,
        profile_request(private_id),
    )
    .await;
    assert!(
        matches!(private.result, Some(api_response::Result::Error(error)) if error.code == 404)
    );
    let private_typing = rpc_response(
        &mut send_socket,
        &send_wire,
        41,
        ApiMethodId::ApiMessagesSettyping,
        typing_request(private_id, None),
    )
    .await;
    assert!(
        matches!(private_typing.result, Some(api_response::Result::Error(error)) if error.code == 404)
    );
    println!("STANDALONE_TYPING_PASS remote=1 pts_unchanged=1 foreign_host_denied=1");

    // Repeated requests through the independent listener must hit its normal RPC window.
    let mut rate_limited = false;
    for request_id in 100..=160 {
        let reply = rpc_response(
            &mut send_socket,
            &send_wire,
            request_id,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await;
        match reply.result {
            Some(api_response::Result::Data(_)) => {}
            Some(api_response::Result::Error(error))
                if error.code == 429 && error.message.contains("FLOOD_WAIT_") =>
            {
                rate_limited = true;
                break;
            }
            other => panic!("unexpected getState response before rate limiting: {other:?}"),
        }
    }
    assert!(
        rate_limited,
        "standalone RPC rate window should refuse excess requests"
    );

    // Stop the publisher before revoking the second session to exercise the PostgreSQL sweep.
    drop((worker, context, receipts));
    assert!(
        HostSessionRepository::revoke(&mut db, scope, "standalone-sender", chrono::Utc::now())
            .unwrap()
    );
    expect_revoked(&mut send_socket, &send_wire, Duration::from_secs(35)).await;
    drop((send_socket, resumed_socket));
    left.stop().await;
    vault_handle.stop(false).await;
    auth.process.kill().await.unwrap();
    println!("STANDALONE_AUTH_REDIS_WSS_DELIVERY_PASS live=1 caught_up=5");
    println!("STANDALONE_PLATFORM_REVOCATION_PASS redis=1 sweep=1");
}

/// Activates the production receipt publisher using the restricted fixture login.
async fn attach_revocation_worker(
    url: &str,
    cache: CacheClient,
) -> (OAuthRevocationWorker, WorkerCtx) {
    let worker =
        OAuthRevocationWorker::new(Arc::new(SystemClock)).with_notifications(url.to_owned(), cache);
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(url.to_owned()))
        .unwrap();
    let holder = "standalone-im-revocation";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let context = WorkerCtx {
        pool,
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    (worker, context)
}

/// Requires the encrypted terminal state to precede the WebSocket policy close.
async fn expect_revoked<S, E>(socket: &mut S, session: &SessionHandle, deadline: Duration)
where
    S: Stream<Item = Result<awc::ws::Frame, E>> + Unpin,
    E: std::fmt::Debug,
{
    use futures_util::StreamExt;
    let confirmed = tokio::time::timeout(deadline, async {
        let mut revoked = false;
        while let Some(frame) = socket.next().await {
            match frame.unwrap() {
                awc::ws::Frame::Binary(frame) => {
                    for message in session.open(&frame).unwrap().messages {
                        if let Some((session_state::REVOKED, state)) =
                            im_protocol::wire2::auth::decode_session_state(&message)
                        {
                            assert_eq!(state.reason.unwrap().safe_message, "SESSION_REVOKED");
                            revoked = true;
                        }
                    }
                }
                awc::ws::Frame::Close(reason) => {
                    assert_eq!(reason.unwrap().code, awc::ws::CloseCode::Policy);
                    return revoked;
                }
                _ => {}
            }
        }
        false
    })
    .await;
    assert_eq!(
        confirmed.ok(),
        Some(true),
        "online connection did not receive REVOKED followed by policy close"
    );
}
