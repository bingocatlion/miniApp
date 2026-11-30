//! Process fixture for the relocated ScyllaDB compatibility host.

use super::{Login, Node, WRAP_REF};
use crate::{FIXTURE_TENANT_WRAP_KEY, FIXTURE_TENANT_WRAP_REF};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use diesel::PgConnection;
use ed25519_dalek::SigningKey;
use im_protocol::server::ServerKeyManager;
use mp_server::security::kms::{KmsEnvelope, LocalKmsEnvelope};
use std::{net::TcpListener, path::Path, process::Stdio};
use tokio::process::Command;

/// Starts the archive's IM role with Scylla repositories and shared platform authorization.
pub(super) async fn start(
    database: &str,
    db: &mut PgConnection,
    directory: &Path,
    redis: &str,
    prefix: &str,
    hosts: &serde_json::Value,
    root: &SigningKey,
    secret: &[u8; 32],
) -> (Node, Login) {
    let binary = std::env::var_os("MP_TEST_PACKAGED_SCYLLA_BIN")
        .expect("relocated ScyllaDB compatibility binary");
    let crate_root = std::env::var_os("MP_TEST_STANDALONE_AUTH_SOURCE_DIR")
        .expect("relocated compatibility host resources");
    let points = std::env::var("SCYLLA_CONTACT_POINTS").expect("isolated ScyllaDB");
    let keyspace = std::env::var("SCYLLA_KEYSPACE").expect("isolated ScyllaDB keyspace");
    let nats = std::env::var("MP_TEST_NATS_URL").expect("isolated NATS JetStream");

    let login = Login::create_im(database, db);
    let postgres = format!("{}&options=-c%20search_path%3Dab_im%2Cpublic", login.url);
    let wrapping = directory.join("scylla-wrap-key");
    std::fs::write(&wrapping, FIXTURE_TENANT_WRAP_KEY).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &wrapping).unwrap();
    let encrypted = kms.wrap(WRAP_REF, secret).await.unwrap();
    let noise = hex::encode([0x81; 32]);
    let keys = ServerKeyManager::from_hex_list(&noise).unwrap();
    let keyset = directory.join("scylla-wire2.json");
    std::fs::write(
        &keyset,
        serde_json::to_vec(&keys.signed_key_set(1, root)).unwrap(),
    )
    .unwrap();

    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let wire = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = http.local_addr().unwrap();
    let wire_port = wire.local_addr().unwrap().port().to_string();
    drop((http, wire));
    let process = Command::new(binary)
        .env_clear()
        .current_dir(crate_root)
        .env("RUN_MODE", "development")
        .env("MP_ROLE", "im")
        .env("RUST_LOG", "warn")
        .env("LOG_FILE_ENABLED", "false")
        .env("APP_TLS_ENABLED", "true")
        .env("TLS_CERT_PATH", directory.join("cert.pem"))
        .env("TLS_KEY_PATH", directory.join("tls.key"))
        .env("DATABASE_URL", postgres)
        .env("DATABASE_BACKEND", "scylla")
        .env("SCYLLA_CONTACT_POINTS", &points)
        .env("SCYLLA_KEYSPACE", &keyspace)
        .env("UPDATES_STORAGE_BACKEND", "scylla")
        .env("UPDATES_SCYLLA_CONTACT_POINTS", points)
        .env("UPDATES_SCYLLA_KEYSPACE", keyspace)
        .env("UPDATES_EVENT_BUS_BACKEND", "nats")
        .env("EVENT_BUS_NATS_URL", nats)
        .env("UPDATES_CLUSTER_TOTAL_SHARDS", "2")
        .env("REDIS_URL", redis)
        .env("REDIS_KEY_PREFIX", prefix)
        .env("PROTOCOL_STORAGE_BACKEND", "postgres")
        .env("PROTOCOL_SERVER_HOST", "127.0.0.1")
        .env("PROTOCOL_SERVER_PORT", wire_port)
        .env("AUDIT_BACKEND", "none")
        .env("STORAGE_BACKEND", "local")
        .env("KMS_BACKEND", "local")
        .env("KMS_LOCAL_KEY_FILE", wrapping)
        .env("KMS_TENANT_KEY_WRAP_REF", FIXTURE_TENANT_WRAP_REF)
        .env("IM_JWT_WRAP_KEY_REF", WRAP_REF)
        .env("JWT_SECRET_IM", STANDARD.encode(encrypted))
        .env("MP_WIRE2_SERVER_STATIC_KEYS", noise)
        .env("MP_WIRE2_SIGNED_KEYSET", keyset)
        .env("MP_WIRE2_ENVELOPE_V2_HOSTS", hosts.to_string())
        .args([
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            &address.port().to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    (
        Node {
            process,
            address: address.to_string(),
        },
        login,
    )
}
