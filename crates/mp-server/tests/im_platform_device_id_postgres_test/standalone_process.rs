//! Standalone gateway process contract using credentials issued by the platform test app.

use super::wire2_socket;
use awc::ws::Message as WsMessage;
use futures_util::SinkExt;
use im_protocol::protocol::{
    api_response, ApiMethodId, ApiRequest, InitConnectionRequest, InitConnectionResponse,
    MessagesGetDhConfigRequest, MessagesGetDhConfigResponse, UpdatesGetStateResponse,
};
use im_protocol::server::ServerKeyManager;
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{session_state, ClientAuth};
use im_protocol::wire2::{uk, ClientHandshakeConfig, SignedKeySet};
use prost::Message;
use std::{ffi::OsString, net::TcpListener, path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::process::{Child, Command};
use uuid::Uuid;

struct Node {
    process: Child,
    address: String,
}

#[derive(Default)]
struct NodeOptions<'a> {
    vault: Option<&'a str>,
    retry_enabled: bool,
    transit: Option<&'a TransitFixture>,
    telemetry: Option<&'a Path>,
    event_bus_backend: Option<&'a str>,
    heartbeat_interval_seconds: Option<u64>,
}

struct TransitFixture {
    address: String,
    ca_file: std::path::PathBuf,
    writer_token: String,
    reader_token: String,
}

impl TransitFixture {
    /// Enables the real TLS Transit contract when the local fixture is provisioned.
    fn from_env() -> Option<Self> {
        let address = std::env::var("MP_TEST_VAULT_TRANSIT_ADDR").ok()?;
        Some(Self {
            address,
            ca_file: std::env::var_os("MP_TEST_VAULT_TRANSIT_CA_FILE")
                .unwrap()
                .into(),
            writer_token: std::env::var("MP_TEST_VAULT_TRANSIT_WRITER").unwrap(),
            reader_token: std::env::var("MP_TEST_VAULT_TRANSIT_READER").unwrap(),
        })
    }

    /// Configures only the token assigned to this child process.
    fn configure(&self, command: &mut Command, token: &str) {
        command
            .env("KMS_BACKEND", "vault")
            .env("KMS_VAULT_ADDR", &self.address)
            .env("KMS_VAULT_CA_FILE", &self.ca_file)
            .env("KMS_VAULT_TOKEN", token);
    }

    /// Uses the writer policy to prepare durable test credentials.
    fn writer(&self) -> mp_kernel::kms::vault::VaultTransit {
        mp_kernel::kms::vault::VaultTransit::new(
            "staging",
            &self.address,
            &self.writer_token,
            None,
            None,
            Some(&self.ca_file),
        )
        .unwrap()
    }
}

impl Node {
    /// Launches an independently linked gateway with a mounted key set and distinct Pod UID.
    fn start(
        binary: &OsString,
        directory: &Path,
        database: &str,
        redis: &str,
        prefix: &str,
        hosts: &str,
        seed: u8,
        root: &ed25519_dalek::SigningKey,
        options: NodeOptions<'_>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let pod_uid = Uuid::from_u128(u128::from(seed));
        let noise = hex::encode([seed; 32]);
        let keys = ServerKeyManager::from_hex_list(&noise).unwrap();
        let document = serde_json::to_string(&keys.signed_key_set(1, root)).unwrap();
        let keyset = directory.join(format!("wire2-{pod_uid}.json"));
        std::fs::write(&keyset, document).unwrap();
        let mut command = Command::new(binary);
        command
            .env_clear()
            .env("RUN_MODE", "development")
            .env("RUST_LOG", "warn")
            .env("SERVER_PORT", address.port().to_string())
            .env("APP_TLS_ENABLED", "true")
            .env("TLS_CERT_PATH", directory.join("cert.pem"))
            .env("TLS_KEY_PATH", directory.join("tls.key"))
            .env("IM_JWT_KEY_FILE", directory.join("im-jwt"))
            .env("DATABASE_URL", database)
            .env("REDIS_URL", redis)
            .env("REDIS_KEY_PREFIX", prefix)
            .env("MP_IM_POD_UID", pod_uid.to_string())
            .env("UPDATES_CLUSTER_TOTAL_SHARDS", "2")
            .env("MP_WIRE2_SERVER_STATIC_KEYS", noise)
            .env("MP_WIRE2_SIGNED_KEYSET", keyset)
            .env("MP_WIRE2_ENVELOPE_V2_HOSTS", hosts)
            .env(
                "EXTERNAL_PUSH_RETRY_WORKER_ENABLED",
                options.retry_enabled.to_string(),
            )
            .env("EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS", "1")
            .env("EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE", "1");
        if let Some(backend) = options.event_bus_backend {
            command.env("UPDATES_EVENT_BUS_BACKEND", backend);
        }
        if let Some(seconds) = options.heartbeat_interval_seconds {
            command.env("UPDATES_HEARTBEAT_INTERVAL_SECONDS", seconds.to_string());
        }
        if let Some(image) = std::env::var_os("MP_TEST_STANDALONE_GATEWAY_IMAGE") {
            command.env("MP_TEST_STANDALONE_GATEWAY_IMAGE", image);
        }
        if let Some(vault) = options.vault {
            command
                .env("DEVICE_TOKEN_KEY_PROVIDER", "vault")
                .env("DEVICE_TOKEN_VAULT_ADDR", vault)
                .env("DEVICE_TOKEN_VAULT_TOKEN", "fixture-vault-token");
        }
        if let Some(transit) = options.transit {
            transit.configure(&mut command, &transit.reader_token);
            command.env("KMS_PUSH_CREDENTIAL_WRAP_REF", "vault:im-push");
        }
        if let Some(path) = options.telemetry {
            command
                .env(
                    "RUST_LOG",
                    "warn,mp_im::gateway_telemetry=debug,actix_server::builder=info",
                )
                .env("NO_COLOR", "1")
                .stderr(Stdio::from(std::fs::File::create(path).unwrap()));
        } else {
            command.stderr(Stdio::inherit());
        }
        let process = command.kill_on_drop(true).spawn().unwrap();
        Self {
            process,
            address: address.to_string(),
        }
    }

    /// Waits for both PostgreSQL and the Redis subscription before attempting WSS.
    async fn wait_ready(&mut self, client: &reqwest::Client) {
        self.wait_ready_for(client, "redis").await;
    }

    /// Checks that the IM runtime and its selected transport dependency are ready.
    async fn wait_ready_for(&mut self, client: &reqwest::Client, dependency: &str) {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                assert!(
                    self.process.try_wait().unwrap().is_none(),
                    "gateway exited before readiness"
                );
                if let Ok(response) = client
                    .get(format!("https://{}/api/v1/health/ready", self.address))
                    .send()
                    .await
                {
                    if let Ok(body) = response.json::<serde_json::Value>().await {
                        if body["checks"]["im"]["status"] == "ok"
                            && body["checks"][dependency]["status"] == "ok"
                        {
                            return;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("gateway WSS readiness");
    }

    /// Waits for controlled shutdown and for the process to finish persisting detached sockets.
    async fn stop(mut self) {
        let pid = self.process.id().unwrap().to_string();
        assert!(Command::new("kill")
            .args(["-TERM", pid.as_str()])
            .status()
            .await
            .unwrap()
            .success());
        assert!(
            tokio::time::timeout(Duration::from_secs(12), self.process.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

/// Generates a trusted loopback TLS fixture and mounts the gateway's Auth key.
async fn prepare_tls(jwt_key: &[u8; 32]) -> (tempfile::TempDir, reqwest::Client, awc::Client) {
    let directory = tempfile::tempdir().unwrap();
    let key_path = directory.path().join("im-jwt");
    let mut key = std::fs::OpenOptions::new();
    key.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        key.mode(0o600);
    }
    use std::io::Write as _;
    key.open(&key_path).unwrap().write_all(jwt_key).unwrap();
    let openssl = directory.path().join("tls.conf");
    std::fs::write(&openssl,
        "[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n[dn]\nCN = localhost\n[ext]\nsubjectAltName = IP:127.0.0.1\nbasicConstraints = critical,CA:FALSE\n").unwrap();
    let cert_path = directory.path().join("cert.pem");
    let generated = Command::new("openssl")
        .args([
            "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config",
        ])
        .arg(openssl)
        .arg("-out")
        .arg(&cert_path)
        .arg("-keyout")
        .arg(directory.path().join("tls.key"))
        .output()
        .await
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let pem = std::fs::read(cert_path).unwrap();
    let https = reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&pem).unwrap())
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    let mut trusted = rustls::RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
        trusted.add(cert.unwrap()).unwrap();
    }
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(trusted)
    .with_no_client_auth();
    let wss = awc::Client::builder()
        .connector(awc::Connector::new().rustls_0_23(Arc::new(tls)))
        .finish();

    (directory, https, wss)
}

/// Validates a node's advertised Noise key using the fixture's pinned root.
async fn discover(
    https: &reqwest::Client,
    node: &Node,
    root: &ed25519_dalek::VerifyingKey,
) -> im_protocol::wire2::PinnedServerKey {
    let keys: SignedKeySet = https
        .get(format!("https://{}/v2/wire/keyset", node.address))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    keys.select_active(root, now_us()).unwrap()
}

/// Exercises real platform JWT authentication, durable baseline and cross-process WSS resume.
pub(super) async fn verify(
    binary: OsString,
    database: &str,
    jwt_key: &[u8; 32],
    app_ref: &str,
    app_id: i64,
    tenant: Uuid,
    mut handshake: ClientHandshakeConfig,
    credential: &str,
) {
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis for standalone gateway");
    let (directory, https, wss) = prepare_tls(jwt_key).await;
    let prefix = format!("mp:test-standalone-{}:", Uuid::now_v7());
    let hosts =
        serde_json::json!([{"app_ref":app_ref,"app_id":app_id,"tenant_id":tenant}]).to_string();
    let root = ed25519_dalek::SigningKey::from_bytes(&[0x82; 32]);
    let start = |seed| {
        Node::start(
            &binary,
            directory.path(),
            database,
            &redis,
            &prefix,
            &hosts,
            seed,
            &root,
            NodeOptions::default(),
        )
    };
    let mut origin = start(0x81);
    let mut target = start(0x83);
    origin.wait_ready(&https).await;
    target.wait_ready(&https).await;

    let mut observer = mp_infra::redis_state::RedisStateClient::open(&redis)
        .unwrap()
        .connect()
        .unwrap();
    let node_key = format!("{prefix}im:cluster:nodes");
    let nodes = observer.hash_entries(&node_key).unwrap();
    assert_eq!(nodes.len(), 2, "distinct standalone node IDs");
    handshake.server_key = discover(&https, &origin, &root.verifying_key()).await;
    let (_, mut socket) = wss
        .ws(format!("wss://{}/ws/integrated", origin.address))
        .connect()
        .await
        .unwrap();
    let (status, established, session) = wire2_socket::open_wire_with_state(
        &mut socket,
        handshake.clone(),
        ClientAuth {
            access_token: credential.into(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        status,
        session_state::AUTHENTICATED,
        "{:?}",
        established.reason
    );
    let request = uk::request_message(
        1,
        &ApiRequest {
            request_id: 1,
            method_id: ApiMethodId::ApiUpdatesGetstate as i32,
            app_id,
            ..Default::default()
        },
        5_000,
    );
    for frame in session.seal(&request).unwrap() {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    let received = session
        .open(&wire2_socket::read_binary(&mut socket).await)
        .unwrap();
    let response = uk::decode_response(&received.messages[0]).unwrap();
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("standalone getState failed: {response:?}");
    };
    assert!(UpdatesGetStateResponse::decode(bytes.as_slice())
        .unwrap()
        .sync_state
        .is_some());

    let init = InitConnectionRequest {
        api_id: 1,
        device_model: "standalone-wss-fixture".into(),
        system_version: "17.1".into(),
        app_version: "1.0".into(),
        lang_code: "zh-CN".into(),
        query: ApiRequest {
            request_id: 91,
            method_id: ApiMethodId::ApiMessagesGetdhconfig as i32,
            method: "messages.getDhConfig".into(),
            app_id: app_id + 1,
            params: MessagesGetDhConfigRequest {
                version: 1,
                random_length: 16,
            }
            .encode_to_vec(),
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let request = uk::request_message(
        2,
        &ApiRequest {
            request_id: 2,
            method_id: ApiMethodId::ApiInitconnection as i32,
            method: "initConnection".into(),
            app_id,
            params: init.encode_to_vec(),
            ..Default::default()
        },
        5_000,
    );
    for frame in session.seal(&request).unwrap() {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    let received = session
        .open(&wire2_socket::read_binary(&mut socket).await)
        .unwrap();
    let response = uk::decode_response(&received.messages[0]).unwrap();
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("standalone initConnection failed: {response:?}");
    };
    let init = InitConnectionResponse::decode(bytes.as_slice()).unwrap();
    let dh = MessagesGetDhConfigResponse::decode(init.result.as_slice()).unwrap();
    let Some(im_protocol::protocol::messages_dh_config::Kind::MessagesDhConfigNotModified(dh)) =
        dh.result.and_then(|config| config.kind)
    else {
        panic!("standalone nested DH query must honor the cached version");
    };
    assert_eq!(dh.random.len(), 16);

    let pool = diesel::r2d2::Pool::builder()
        .max_size(1)
        .build(diesel::r2d2::ConnectionManager::<mp_server::db::DbConnection>::new(database))
        .unwrap();
    let repository = mp_server::repository::DatabaseManager::with_diesel_pool(pool)
        .device_profile_repository()
        .unwrap();
    let scope = mp_server::repository::DeviceProfileScope {
        tenant_id: tenant,
        app_id,
        user_id: established
            .account_ref
            .strip_prefix("acct_")
            .unwrap()
            .parse()
            .unwrap(),
        device_id: established
            .device_ref
            .strip_prefix("dev_")
            .unwrap()
            .parse()
            .unwrap(),
    };
    let profile = repository
        .find_exact(&scope)
        .await
        .unwrap()
        .expect("profile persisted by the standalone gateway");
    assert_eq!(profile.device_model, "standalone-wss-fixture");
    assert_eq!(profile.locale, "zh-CN");
    assert_eq!(profile.version, 1);

    socket.send(WsMessage::Close(None)).await.unwrap();
    drop(socket);
    origin.stop().await;
    let remaining = observer.hash_entries(&node_key).unwrap();
    assert_eq!(remaining.len(), 1, "only the stopped replica unregisters");
    assert!(remaining.keys().all(|id| nodes.contains_key(id)));
    let new_key = discover(&https, &target, &root.verifying_key()).await;
    assert_ne!(handshake.server_key.key_id, new_key.key_id);
    handshake.server_key = new_key;
    let (_, mut socket) = wss
        .ws(format!("wss://{}/ws/integrated", target.address))
        .connect()
        .await
        .unwrap();
    let (status, resumed, _) = wire2_socket::open_wire_with_state(
        &mut socket,
        handshake,
        ClientAuth {
            resume_token: established.resume_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::RESUMED, "{:?}", resumed.reason);
    socket.send(WsMessage::Close(None)).await.unwrap();
    drop(socket);
    target.stop().await;
    assert!(observer.hash_entries(&node_key).unwrap().is_empty());
    println!("STANDALONE_PLATFORM_WSS_PROCESS_PASS");
}

#[path = "standalone_delivery.rs"]
mod standalone_delivery;

pub(super) use standalone_delivery::PackagedG4;
