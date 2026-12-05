//! wire2 client configuration for the SDK (ADR-0019, wire2-spec §4.3/§11).
//!
//! The server static key is **never** read from the environment by the SDK: it comes from configuration the
//! host application supplies —
//! * a signed key-set document (fetched from the backend `GET /v2/wire/keyset` or shipped with the app) verified
//!   with the pinned offline Ed25519 wire root key, or
//! * a directly pinned server public key (trusted SDK configuration, development).
//!
//! The device Noise static key is the device identity: the backend binds the access token's device id to the id
//! derived from this key ([`device_id_for_static_key`]), so the host must persist it and log in with it (HTTP
//! header `X-Wire2-Device-Key` = its public key). Credentials travel only in msg3 (`ClientAuth`).

use crate::errors::SdkError;
use im_protocol::client::WireClientConfig;
use im_protocol::wire2::keys::{x25519_public, PinnedServerKey, SignedKeySet};

pub use im_protocol::wire2::device_id_for_static_key;

/// Path of the backend endpoint serving the signed key-set.
pub const KEYSET_PATH: &str = "/v2/wire/keyset";

/// Storage identity of a negotiated IM envelope cursor.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct EnvelopeSyncScope {
    /// Application that owns the local updates database.
    pub app_id: i64,
    /// Opaque account reference confirmed during Wire2 authentication.
    pub account_ref: String,
    /// Opaque device reference confirmed during Wire2 authentication.
    pub device_ref: String,
}

impl EnvelopeSyncScope {
    /// Returns the numeric identity in the account reference confirmed by the platform.
    pub fn account_user_id(&self) -> Option<i64> {
        self.account_ref
            .strip_prefix("acct_")?
            .parse()
            .ok()
            .filter(|&id| id > 0)
    }

    /// Verifies that this cursor belongs to the active storage application.
    pub(crate) fn validate(&self, app_id: i64) -> Result<(), SdkError> {
        if app_id <= 0
            || self.app_id != app_id
            || self.account_ref.is_empty()
            || self.device_ref.is_empty()
        {
            return Err(SdkError::Config(
                "envelope sync identity does not match the scoped updates store".into(),
            ));
        }
        Ok(())
    }
}

/// Where the pinned server key comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerKeySource {
    /// Signed key-set verified with the pinned Ed25519 root public key.
    SignedKeySet {
        /// Key-set document.
        key_set: SignedKeySet,
        /// Offline wire root public key (pinned in the app).
        root_public_key: [u8; 32],
    },
    /// Directly pinned server X25519 public key (trusted configuration).
    Pinned([u8; 32]),
}

/// wire2 settings of one SDK client.
#[derive(Clone)]
pub struct Wire2Settings {
    /// Server key source.
    pub server_key: ServerKeySource,
    /// Application ref for the prologue.
    pub app_ref: String,
    /// Device Noise static private key (persisted by the host; the device identity).
    pub device_static_key: [u8; 32],
    /// Access token sent in msg3 (optional: without it the channel stays PENDING_AUTH).
    pub access_token: Option<String>,
}

impl std::fmt::Debug for Wire2Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wire2Settings")
            .field("app_ref", &self.app_ref)
            .field("device_id", &self.device_id())
            .field("has_access_token", &self.access_token.is_some())
            .finish_non_exhaustive()
    }
}

fn hex32(field: &str, value: &str) -> Result<[u8; 32], SdkError> {
    hex::decode(value.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| SdkError::Config(format!("{field} must be 64 hex characters")))
}

impl Wire2Settings {
    /// Device id the server derives from the device static key (the token must name this device).
    pub fn device_id(&self) -> i64 {
        device_id_for_static_key(&x25519_public(&self.device_static_key))
    }

    /// Settings from an auth JSON document (`AUTH_JSON:` harness tokens and host configuration):
    /// `token`, `wire2_device_key` (hex private key), `wire2_app_ref` (default `app_default`) and either
    /// `wire2_key_set` (signed document) + `wire2_root_public_key`, or `wire2_server_public_key`.
    pub fn from_auth_json(value: &serde_json::Value) -> Result<Self, SdkError> {
        let field = |name: &str| value.get(name).and_then(|v| v.as_str());
        let device_static_key = hex32(
            "wire2_device_key",
            field("wire2_device_key").ok_or_else(|| {
                SdkError::Config("wire2_device_key is required (device identity)".into())
            })?,
        )?;
        let server_key =
            match (
                value.get("wire2_key_set"),
                field("wire2_root_public_key"),
                field("wire2_server_public_key"),
            ) {
                (Some(doc), Some(root), _) => ServerKeySource::SignedKeySet {
                    key_set: serde_json::from_value(doc.clone()).map_err(|e| {
                        SdkError::Config(format!("wire2_key_set is not a signed key-set: {e}"))
                    })?,
                    root_public_key: hex32("wire2_root_public_key", root)?,
                },
                (Some(_), None, _) => {
                    return Err(SdkError::Config(
                        "wire2_key_set needs wire2_root_public_key".into(),
                    ))
                }
                (None, _, Some(public)) => {
                    ServerKeySource::Pinned(hex32("wire2_server_public_key", public)?)
                }
                (None, _, None) => return Err(SdkError::Config(
                    "wire2 server key missing (wire2_key_set + root, or wire2_server_public_key)"
                        .into(),
                )),
            };
        let declared_device = value.get("device_id").and_then(|v| v.as_i64());
        let settings = Self {
            server_key,
            app_ref: field("wire2_app_ref").unwrap_or("app_default").to_string(),
            device_static_key,
            access_token: field("token")
                .map(str::to_string)
                .filter(|t| !t.trim().is_empty()),
        };
        if let Some(declared) = declared_device {
            if declared != settings.device_id() {
                return Err(SdkError::Config(format!(
                    "device_id {declared} is not the wire2 device of wire2_device_key ({})",
                    settings.device_id()
                )));
            }
        }
        tracing::debug!(app_ref = %settings.app_ref, device_id = settings.device_id(), "wire2 settings parsed");
        Ok(settings)
    }

    /// Pinned server key at `now_us` (signature verified for key-sets; never trusts unsigned documents).
    pub fn pinned_server_key(&self, now_us: i64) -> Result<PinnedServerKey, SdkError> {
        match &self.server_key {
            ServerKeySource::Pinned(public) => Ok(PinnedServerKey::from_public(*public)),
            ServerKeySource::SignedKeySet {
                key_set,
                root_public_key,
            } => key_set
                .select_active_with_root(root_public_key, now_us)
                .map_err(|e| {
                    SdkError::Crypto(format!("wire2 key-set rejected: {}", e.reason.name()))
                }),
        }
    }

    /// `ClientConfig.wire` for im-protocol's `MessageClient`.
    pub fn wire_client_config(&self, now_us: i64) -> Result<WireClientConfig, SdkError> {
        let mut wire = WireClientConfig::new(self.pinned_server_key(now_us)?, self.app_ref.clone());
        wire.static_private_key = Some(self.device_static_key);
        wire.access_token = self.access_token.clone();
        Ok(wire)
    }
}

/// Fetch the signed key-set from `base_url` (`http(s)://host[:port]`) and verify it with `root_public_key`;
/// returns the document (verified) so callers can cache it.
pub async fn fetch_signed_key_set(
    base_url: &str,
    root_public_key: &[u8; 32],
    now_us: i64,
) -> Result<SignedKeySet, SdkError> {
    let url = format!("{}{}", base_url.trim_end_matches('/'), KEYSET_PATH);
    let response = reqwest::get(&url)
        .await
        .map_err(|e| SdkError::Network(format!("wire2 key-set fetch failed: {e}")))?;
    if !response.status().is_success() {
        return Err(SdkError::Network(format!(
            "wire2 key-set fetch returned HTTP {}",
            response.status()
        )));
    }
    let key_set: SignedKeySet = response
        .json()
        .await
        .map_err(|e| SdkError::Crypto(format!("wire2 key-set is not a signed document: {e}")))?;
    key_set
        .select_active_with_root(root_public_key, now_us)
        .map_err(|e| SdkError::Crypto(format!("wire2 key-set rejected: {}", e.reason.name())))?;
    tracing::info!(
        version = key_set.version,
        "wire2 signed key-set fetched and verified"
    );
    Ok(key_set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::wire2::keys::ServerKeySet;

    const SERVER: [u8; 32] = [0x33; 32];
    const ROOT_SEED: [u8; 32] = [0x44; 32];
    const DEVICE: [u8; 32] = [0x55; 32];

    fn now() -> i64 {
        im_protocol::wire2::channel::now_us()
    }

    fn signed(root_seed: [u8; 32]) -> SignedKeySet {
        let set = ServerKeySet::single_active(SERVER, now() - 1);
        SignedKeySet::sign(3, now(), set.entries(), &ed25519_root(root_seed))
    }

    fn ed25519_root(seed: [u8; 32]) -> im_protocol::wire2::keys::Ed25519SigningKey {
        im_protocol::wire2::keys::Ed25519SigningKey::from_bytes(&seed)
    }

    fn root_public(seed: [u8; 32]) -> [u8; 32] {
        ed25519_root(seed).verifying_key().to_bytes()
    }

    #[test]
    fn signed_key_set_from_auth_json_pins_the_active_server_key() {
        let doc = serde_json::json!({
            "token": "TEST-ONLY",
            "wire2_device_key": hex::encode(DEVICE),
            "wire2_key_set": signed(ROOT_SEED),
            "wire2_root_public_key": hex::encode(root_public(ROOT_SEED)),
            "wire2_app_ref": "app_x",
        });
        let settings = Wire2Settings::from_auth_json(&doc).unwrap();
        let wire = settings.wire_client_config(now()).unwrap();
        assert_eq!(
            wire.server_key,
            PinnedServerKey::from_public(x25519_public(&SERVER))
        );
        assert_eq!(wire.static_private_key, Some(DEVICE));
        assert_eq!(wire.access_token.as_deref(), Some("TEST-ONLY"));
        assert_eq!(wire.app_ref, "app_x");
        assert!(
            !format!("{settings:?}").contains("TEST-ONLY"),
            "debug output never shows the token"
        );
    }

    #[test]
    fn key_sets_signed_by_another_root_are_rejected() {
        let doc = serde_json::json!({
            "wire2_device_key": hex::encode(DEVICE),
            "wire2_key_set": signed([0x99; 32]),
            "wire2_root_public_key": hex::encode(root_public(ROOT_SEED)),
        });
        let settings = Wire2Settings::from_auth_json(&doc).unwrap();
        assert!(matches!(
            settings.wire_client_config(now()),
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Crypto(_),
                ..
            })
        ));
    }

    #[test]
    fn auth_json_validation_fails_closed() {
        let base = |extra: serde_json::Value| {
            let mut v = serde_json::json!({"wire2_device_key": hex::encode(DEVICE), "wire2_server_public_key": hex::encode([1u8; 32])});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            v
        };
        assert!(Wire2Settings::from_auth_json(&base(serde_json::json!({}))).is_ok());
        assert!(
            Wire2Settings::from_auth_json(
                &serde_json::json!({"wire2_server_public_key": hex::encode([1u8; 32])})
            )
            .is_err(),
            "device key required"
        );
        assert!(
            Wire2Settings::from_auth_json(
                &serde_json::json!({"wire2_device_key": hex::encode(DEVICE)})
            )
            .is_err(),
            "server key required"
        );
        assert!(Wire2Settings::from_auth_json(&base(
            serde_json::json!({"wire2_device_key": "zz"})
        ))
        .is_err());
        assert!(
            Wire2Settings::from_auth_json(&base(
                serde_json::json!({"wire2_key_set": signed(ROOT_SEED)})
            ))
            .is_err(),
            "a key-set without the pinned root is refused (never trusted unsigned)"
        );
    }

    #[test]
    fn declared_device_must_be_the_static_key_device() {
        let device = device_id_for_static_key(&x25519_public(&DEVICE));
        let ok = serde_json::json!({"wire2_device_key": hex::encode(DEVICE), "wire2_server_public_key": hex::encode([1u8; 32]), "device_id": device});
        assert_eq!(
            Wire2Settings::from_auth_json(&ok).unwrap().device_id(),
            device
        );
        let bad = serde_json::json!({"wire2_device_key": hex::encode(DEVICE), "wire2_server_public_key": hex::encode([1u8; 32]), "device_id": 2001});
        assert!(matches!(
            Wire2Settings::from_auth_json(&bad),
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Config(_),
                ..
            })
        ));
    }

    /// Serve one HTTP response on a local port (TEST ONLY).
    #[cfg(not(target_arch = "wasm32"))]
    async fn serve_once(status: &'static str, body: String) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).starts_with("GET /v2/wire/keyset "));
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        format!("http://{addr}")
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn fetched_key_sets_are_verified_with_the_pinned_root() {
        let url = serve_once("200 OK", serde_json::to_string(&signed(ROOT_SEED)).unwrap()).await;
        let doc = fetch_signed_key_set(&url, &root_public(ROOT_SEED), now())
            .await
            .unwrap();
        assert_eq!(doc.version, 3);
        let url = serve_once(
            "200 OK",
            serde_json::to_string(&signed([0x98; 32])).unwrap(),
        )
        .await;
        assert!(matches!(
            fetch_signed_key_set(&url, &root_public(ROOT_SEED), now()).await,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Crypto(_),
                ..
            })
        ));
        let url = serve_once(
            "503 Service Unavailable",
            "{\"code\":\"WIRE_KEYSET_UNAVAILABLE\"}".into(),
        )
        .await;
        assert!(matches!(
            fetch_signed_key_set(&url, &root_public(ROOT_SEED), now()).await,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::Network(_),
                ..
            })
        ));
    }
}
