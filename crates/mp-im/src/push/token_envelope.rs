//! Backend-owned envelope encryption boundary for device-token material.

use super::token_key_retirement::DeviceTokenKeyRetirementAuthorization;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use mp_kernel::im_push::DevicePushTokenScope;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::time::Duration;
use thiserror::Error;

const ENVELOPE_VERSION: u16 = 1;
const ALGORITHM_AES_256_GCM: u8 = 1;
const NONCE_LENGTH: usize = 12;
const HEADER_LENGTH: usize = 2 + 1 + 4 + NONCE_LENGTH;
const GCM_TAG_LENGTH: usize = 16;

/// Versioned material kind bound into the envelope AAD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTokenMaterialKind {
    Token,
    Secret,
}

impl DeviceTokenMaterialKind {
    fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::Token => b"token",
            Self::Secret => b"secret",
        }
    }
}

/// Canonical context authenticated by every device-token envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenEnvelopeContext {
    pub scope: DevicePushTokenScope,
    pub token_type: i32,
    pub app_sandbox: bool,
    pub token_hash: String,
}

/// Backend-owned key provider contract.
#[async_trait::async_trait]
pub trait DeviceTokenEnvelopeKeyProvider: Send + Sync {
    /// Return the key version and 32-byte key used for new envelopes.
    fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError>;

    /// Resolve a non-retired historical key by version.
    fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError>;

    /// Resolves the write key without blocking the gateway's async dispatcher.
    async fn current_key_async(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
        self.current_key()
    }

    /// Resolves a historical key without blocking the gateway's async dispatcher.
    async fn resolve_key_async(
        &self,
        key_version: u32,
    ) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
        self.resolve_key(key_version)
    }
}

/// Keeps synchronous Vault callers outside the executor on which they were invoked.
fn run_vault_blocking<T: Send>(
    operation: impl FnOnce() -> Result<T, DeviceTokenEnvelopeKeyError> + Send,
) -> Result<T, DeviceTokenEnvelopeKeyError> {
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|scope| {
            scope
                .spawn(operation)
                .join()
                .unwrap_or(Err(DeviceTokenEnvelopeKeyError::Unavailable))
        })
    } else {
        operation()
    }
}

/// Vault KV v2-backed provider for production envelope keys.
///
/// The Vault document is expected to contain `current_version`, a `keys` map
/// whose values are base64-encoded 32-byte AES keys, and optional
/// `retired_versions`. The provider never logs the Vault token or key material.
#[derive(Clone)]
pub struct VaultDeviceTokenEnvelopeKeyProvider {
    client: Client,
    endpoint: String,
    token: String,
    namespace: Option<String>,
}

impl fmt::Debug for VaultDeviceTokenEnvelopeKeyProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultDeviceTokenEnvelopeKeyProvider")
            .field("endpoint", &self.endpoint)
            .field("namespace_configured", &self.namespace.is_some())
            .finish_non_exhaustive()
    }
}

impl VaultDeviceTokenEnvelopeKeyProvider {
    /// Build a provider from an explicit Vault endpoint and authentication token.
    pub fn new(
        vault_addr: &str,
        mount: &str,
        path: &str,
        token: &str,
        namespace: Option<String>,
    ) -> Result<Self, DeviceTokenEnvelopeKeyError> {
        if token.trim().is_empty()
            || mount.trim().is_empty()
            || path.trim().is_empty()
            || mount.contains('?')
            || mount.contains('#')
            || path.contains('?')
            || path.contains('#')
        {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        let mut endpoint = reqwest::Url::parse(vault_addr.trim())
            .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?;
        if !matches!(endpoint.scheme(), "http" | "https") {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        let mount = mount.trim_matches('/');
        let path = path.trim_matches('/');
        if mount.is_empty()
            || path.is_empty()
            || mount.split('/').any(|segment| segment == "..")
            || path.split('/').any(|segment| segment == "..")
        {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        endpoint.set_path(&format!("/v1/{mount}/data/{path}"));
        endpoint.set_query(None);
        endpoint.set_fragment(None);
        let client = run_vault_blocking(|| {
            Client::builder()
                .timeout(Duration::from_secs(3))
                .no_proxy()
                .build()
                .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)
        })?;
        Ok(Self {
            client,
            endpoint: endpoint.to_string(),
            token: token.to_string(),
            namespace,
        })
    }

    /// Build the provider only when the protected Vault source is explicitly selected.
    ///
    /// Plain HTTP is accepted only in test/development mode; production must use
    /// TLS so the Vault token and key document are not sent over cleartext.
    pub fn from_env() -> Option<Self> {
        if !env::var("DEVICE_TOKEN_KEY_PROVIDER")
            .ok()
            .is_some_and(|value| value.eq_ignore_ascii_case("vault"))
        {
            return None;
        }
        let addr = env::var("DEVICE_TOKEN_VAULT_ADDR").ok()?;
        let token = env::var("DEVICE_TOKEN_VAULT_TOKEN").ok()?;
        let mount = env::var("DEVICE_TOKEN_VAULT_MOUNT").unwrap_or_else(|_| "secret".into());
        let path = env::var("DEVICE_TOKEN_VAULT_PATH")
            .unwrap_or_else(|_| "mp/device-token-envelope".into());
        let provider = Self::new(
            &addr,
            &mount,
            &path,
            &token,
            env::var("VAULT_NAMESPACE").ok(),
        )
        .ok()?;
        if provider.endpoint.starts_with("http://")
            && !matches!(env::var("RUN_MODE").as_deref(), Ok("test" | "development"))
        {
            return None;
        }
        Some(provider)
    }

    fn fetch_document(
        &self,
    ) -> Result<VaultDeviceTokenEnvelopeDocument, DeviceTokenEnvelopeKeyError> {
        self.fetch_document_with_metadata()
            .map(|(document, _)| document)
    }

    fn fetch_document_with_metadata(
        &self,
    ) -> Result<(VaultDeviceTokenEnvelopeDocument, Option<u64>), DeviceTokenEnvelopeKeyError> {
        run_vault_blocking(|| self.fetch_document_from_worker())
    }

    /// Reads and decodes the KV response on a worker that may block.
    fn fetch_document_from_worker(
        &self,
    ) -> Result<(VaultDeviceTokenEnvelopeDocument, Option<u64>), DeviceTokenEnvelopeKeyError> {
        let mut request = self
            .client
            .get(&self.endpoint)
            .header("X-Vault-Token", &self.token);
        if let Some(namespace) = &self.namespace {
            request = request.header("X-Vault-Namespace", namespace);
        }
        let response = request
            .send()
            .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?;
        if !response.status().is_success() {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        let response = response
            .json::<VaultDeviceTokenEnvelopeResponse>()
            .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?;
        let metadata_version = response.data.metadata.map(|metadata| metadata.version);
        let document = response.data.data.validate()?;
        Ok((document, metadata_version))
    }

    /// Retire one historical key only after the internal control plane has authorized it.
    pub fn retire_key_version(
        &self,
        authorization: &DeviceTokenKeyRetirementAuthorization,
    ) -> Result<(), DeviceTokenEnvelopeKeyError> {
        if authorization.freeze_generation == 0
            || authorization.audit_event_id.is_nil()
            || authorization.scope.validate().is_err()
        {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }

        let key_version = authorization.scope.key_version;
        let (mut document, metadata_version) = self.fetch_document_with_metadata()?;
        if !document.keys.contains_key(&key_version.to_string())
            || document.current_version == key_version
        {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        if document.retired_versions.contains(&key_version) {
            return Ok(());
        }
        let cas = metadata_version
            .filter(|version| *version > 0)
            .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)?;
        document.retired_versions.push(key_version);
        document.retired_versions.sort_unstable();
        document.retired_versions.dedup();
        let payload = VaultDeviceTokenEnvelopeWriteRequest {
            options: VaultDeviceTokenEnvelopeWriteOptions { cas },
            data: document,
        };
        let mut request = self
            .client
            .post(&self.endpoint)
            .header("X-Vault-Token", &self.token)
            .json(&payload);
        if let Some(namespace) = &self.namespace {
            request = request.header("X-Vault-Namespace", namespace);
        }
        let acknowledged = run_vault_blocking(|| {
            request
                .send()
                .map(|response| response.status().is_success())
                .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)
        })?;
        if !acknowledged {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        log::debug!(
            "device-token Vault key retirement committed: key_version={}, cas_version={}, freeze_generation={}, audit_event_id={}",
            key_version,
            cas,
            authorization.freeze_generation,
            authorization.audit_event_id
        );
        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceTokenEnvelopeKeyProvider for VaultDeviceTokenEnvelopeKeyProvider {
    fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
        let document = self.fetch_document()?;
        let version = document.current_version;
        Ok((version, document.key(version)?))
    }

    fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
        self.fetch_document()?.key(key_version)
    }

    async fn current_key_async(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
        let provider = self.clone();
        tokio::task::spawn_blocking(move || {
            let (document, _) = provider.fetch_document_from_worker()?;
            let version = document.current_version;
            Ok((version, document.key(version)?))
        })
        .await
        .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?
    }

    async fn resolve_key_async(
        &self,
        key_version: u32,
    ) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
        let provider = self.clone();
        tokio::task::spawn_blocking(move || {
            let (document, _) = provider.fetch_document_from_worker()?;
            document.key(key_version)
        })
        .await
        .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?
    }
}

/// Construct the configured production provider, retaining fail-closed behavior otherwise.
pub fn configured_device_token_envelope_key_provider(
) -> std::sync::Arc<dyn DeviceTokenEnvelopeKeyProvider> {
    VaultDeviceTokenEnvelopeKeyProvider::from_env()
        .map(|provider| {
            std::sync::Arc::new(provider) as std::sync::Arc<dyn DeviceTokenEnvelopeKeyProvider>
        })
        .unwrap_or_else(|| {
            std::sync::Arc::new(UnavailableDeviceTokenEnvelopeKeyProvider)
                as std::sync::Arc<dyn DeviceTokenEnvelopeKeyProvider>
        })
}

#[derive(Debug, Deserialize)]
struct VaultDeviceTokenEnvelopeResponse {
    data: VaultDeviceTokenEnvelopeResponseData,
}

#[derive(Debug, Deserialize)]
struct VaultDeviceTokenEnvelopeResponseData {
    data: VaultDeviceTokenEnvelopeDocument,
    #[serde(default)]
    metadata: Option<VaultDeviceTokenEnvelopeMetadata>,
}

#[derive(Debug, Deserialize)]
struct VaultDeviceTokenEnvelopeMetadata {
    version: u64,
}

#[derive(Debug, Serialize)]
struct VaultDeviceTokenEnvelopeWriteRequest {
    options: VaultDeviceTokenEnvelopeWriteOptions,
    data: VaultDeviceTokenEnvelopeDocument,
}

#[derive(Debug, Serialize)]
struct VaultDeviceTokenEnvelopeWriteOptions {
    cas: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct VaultDeviceTokenEnvelopeDocument {
    current_version: u32,
    keys: BTreeMap<String, String>,
    #[serde(default)]
    retired_versions: Vec<u32>,
}

impl VaultDeviceTokenEnvelopeDocument {
    fn validate(self) -> Result<Self, DeviceTokenEnvelopeKeyError> {
        if self.current_version == 0
            || self.retired_versions.contains(&self.current_version)
            || self.keys.is_empty()
        {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        for version in self.keys.keys() {
            if version.parse::<u32>().ok().is_none_or(|value| value == 0) {
                return Err(DeviceTokenEnvelopeKeyError::Unavailable);
            }
        }
        for encoded in self.keys.values() {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?;
            if decoded.len() != 32 {
                return Err(DeviceTokenEnvelopeKeyError::Unavailable);
            }
        }
        if self
            .retired_versions
            .iter()
            .any(|version| !self.keys.contains_key(&version.to_string()))
        {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        Ok(self)
    }

    fn key(&self, version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
        if version == 0 || self.retired_versions.contains(&version) {
            return Err(DeviceTokenEnvelopeKeyError::Unavailable);
        }
        let encoded = self
            .keys
            .get(&version.to_string())
            .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)?;
        decoded
            .try_into()
            .map_err(|_| DeviceTokenEnvelopeKeyError::Unavailable)
    }
}

/// Explicit fail-closed provider used until a protected KMS/Vault/HSM source is configured.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableDeviceTokenEnvelopeKeyProvider;

impl DeviceTokenEnvelopeKeyProvider for UnavailableDeviceTokenEnvelopeKeyProvider {
    fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
        Err(DeviceTokenEnvelopeKeyError::Unavailable)
    }

    fn resolve_key(&self, _key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
        Err(DeviceTokenEnvelopeKeyError::Unavailable)
    }
}

/// Key-provider failures are intentionally opaque at the public boundary.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeviceTokenEnvelopeKeyError {
    #[error("device-token envelope key is unavailable")]
    Unavailable,
}

/// Envelope failures that callers can map to fail-closed service-unavailable behavior.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum DeviceTokenEnvelopeError {
    #[error("device-token envelope key is unavailable")]
    KeyUnavailable,
    #[error("device-token envelope is malformed")]
    Malformed,
    #[error("device-token envelope authentication failed")]
    AuthenticationFailed,
}

/// Freshly sealed opaque material with its authoritative key-version metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedDeviceTokenEnvelope {
    pub key_version: u32,
    pub envelope: Vec<u8>,
}

/// Encrypt material and return the durable key version without reparsing its envelope.
pub fn seal_with_key_version<P: DeviceTokenEnvelopeKeyProvider + ?Sized>(
    provider: &P,
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
    plaintext: &[u8],
) -> Result<SealedDeviceTokenEnvelope, DeviceTokenEnvelopeError> {
    let (key_version, key) = provider
        .current_key()
        .map_err(|_| DeviceTokenEnvelopeError::KeyUnavailable)?;
    seal_with_key(key_version, key, context, material_kind, plaintext)
}

/// Seals device-token material using the asynchronous key lookup for RPC traffic.
pub(crate) async fn seal_with_key_version_async<P: DeviceTokenEnvelopeKeyProvider + ?Sized>(
    provider: &P,
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
    plaintext: &[u8],
) -> Result<SealedDeviceTokenEnvelope, DeviceTokenEnvelopeError> {
    let (key_version, key) = provider
        .current_key_async()
        .await
        .map_err(|_| DeviceTokenEnvelopeError::KeyUnavailable)?;
    seal_with_key(key_version, key, context, material_kind, plaintext)
}

/// Builds the authenticated envelope with a resolved key.
fn seal_with_key(
    key_version: u32,
    key: [u8; 32],
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
    plaintext: &[u8],
) -> Result<SealedDeviceTokenEnvelope, DeviceTokenEnvelopeError> {
    if key_version == 0 {
        return Err(DeviceTokenEnvelopeError::KeyUnavailable);
    }

    let nonce_bytes = {
        let mut bytes = [0u8; NONCE_LENGTH];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
        bytes
    };
    let aad = canonical_aad(context, material_kind)?;
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|_| DeviceTokenEnvelopeError::KeyUnavailable)?;
    let ciphertext_and_tag = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| DeviceTokenEnvelopeError::AuthenticationFailed)?;

    let mut envelope = Vec::with_capacity(HEADER_LENGTH + ciphertext_and_tag.len());
    envelope.extend_from_slice(&ENVELOPE_VERSION.to_be_bytes());
    envelope.push(ALGORITHM_AES_256_GCM);
    envelope.extend_from_slice(&key_version.to_be_bytes());
    envelope.extend_from_slice(&nonce_bytes);
    envelope.extend_from_slice(&ciphertext_and_tag);
    Ok(SealedDeviceTokenEnvelope {
        key_version,
        envelope,
    })
}

/// Encrypt one token or secret value into the versioned binary envelope.
pub fn seal<P: DeviceTokenEnvelopeKeyProvider + ?Sized>(
    provider: &P,
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
    plaintext: &[u8],
) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
    Ok(seal_with_key_version(provider, context, material_kind, plaintext)?.envelope)
}

/// Decrypt one token or secret value after authenticating its context.
pub fn open<P: DeviceTokenEnvelopeKeyProvider + ?Sized>(
    provider: &P,
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
    envelope: &[u8],
) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
    let (key_version, nonce_bytes, ciphertext_and_tag) = parse_envelope(envelope)?;
    let key = provider
        .resolve_key(key_version)
        .map_err(|_| DeviceTokenEnvelopeError::KeyUnavailable)?;
    open_with_key(key, nonce_bytes, ciphertext_and_tag, context, material_kind)
}

/// Opens device-token material using the asynchronous historical key lookup for RPC traffic.
pub(crate) async fn open_async<P: DeviceTokenEnvelopeKeyProvider + ?Sized>(
    provider: &P,
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
    envelope: &[u8],
) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
    let (key_version, nonce_bytes, ciphertext_and_tag) = parse_envelope(envelope)?;
    let key = provider
        .resolve_key_async(key_version)
        .await
        .map_err(|_| DeviceTokenEnvelopeError::KeyUnavailable)?;
    open_with_key(key, nonce_bytes, ciphertext_and_tag, context, material_kind)
}

/// Authenticates ciphertext and scope with the resolved historical key.
fn open_with_key(
    key: [u8; 32],
    nonce_bytes: [u8; NONCE_LENGTH],
    ciphertext_and_tag: &[u8],
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
    let aad = canonical_aad(context, material_kind)?;
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|_| DeviceTokenEnvelopeError::KeyUnavailable)?;
    cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: ciphertext_and_tag,
                aad: &aad,
            },
        )
        .map_err(|_| DeviceTokenEnvelopeError::AuthenticationFailed)
}

/// Encode the stable context tuple used to authenticate an envelope.
fn canonical_aad(
    context: &DeviceTokenEnvelopeContext,
    material_kind: DeviceTokenMaterialKind,
) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
    context
        .scope
        .validate()
        .map_err(|_| DeviceTokenEnvelopeError::Malformed)?;
    let mut aad = Vec::new();
    append_length_delimited(&mut aad, context.scope.tenant_id.as_bytes());
    append_length_delimited(&mut aad, &context.scope.app_id.to_be_bytes());
    append_length_delimited(&mut aad, &context.token_type.to_be_bytes());
    append_length_delimited(&mut aad, &[u8::from(context.app_sandbox)]);
    append_length_delimited(&mut aad, context.token_hash.as_bytes());
    append_length_delimited(&mut aad, material_kind.as_bytes());
    Ok(aad)
}

/// Append one canonical length-delimited AAD field.
fn append_length_delimited(output: &mut Vec<u8>, value: &[u8]) {
    output.extend_from_slice(&(value.len() as u32).to_be_bytes());
    output.extend_from_slice(value);
}

/// Parse and validate the fixed envelope header before resolving any key.
fn parse_envelope(
    envelope: &[u8],
) -> Result<(u32, [u8; NONCE_LENGTH], &[u8]), DeviceTokenEnvelopeError> {
    if envelope.len() < HEADER_LENGTH + GCM_TAG_LENGTH {
        return Err(DeviceTokenEnvelopeError::Malformed);
    }
    let version = u16::from_be_bytes([envelope[0], envelope[1]]);
    if version != ENVELOPE_VERSION || envelope[2] != ALGORITHM_AES_256_GCM {
        return Err(DeviceTokenEnvelopeError::Malformed);
    }
    let key_version = u32::from_be_bytes([envelope[3], envelope[4], envelope[5], envelope[6]]);
    if key_version == 0 {
        return Err(DeviceTokenEnvelopeError::Malformed);
    }
    let mut nonce = [0u8; NONCE_LENGTH];
    nonce.copy_from_slice(&envelope[7..HEADER_LENGTH]);
    Ok((key_version, nonce, &envelope[HEADER_LENGTH..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_kernel::im_push::DevicePushTokenScope;
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::thread;
    use uuid::Uuid;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct TestKeyProvider {
        current_version: u32,
        keys: BTreeMap<u32, [u8; 32]>,
    }

    impl TestKeyProvider {
        fn with_current(current_version: u32, current_key: [u8; 32]) -> Self {
            let mut keys = BTreeMap::new();
            keys.insert(current_version, current_key);
            Self {
                current_version,
                keys,
            }
        }

        fn with_keys(
            current_version: u32,
            current_key: [u8; 32],
            historical: impl IntoIterator<Item = (u32, [u8; 32])>,
        ) -> Self {
            let mut provider = Self::with_current(current_version, current_key);
            provider.keys.extend(historical);
            provider
        }
    }

    impl DeviceTokenEnvelopeKeyProvider for TestKeyProvider {
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            self.keys
                .get(&self.current_version)
                .copied()
                .map(|key| (self.current_version, key))
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }

        fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            self.keys
                .get(&key_version)
                .copied()
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    fn context() -> DeviceTokenEnvelopeContext {
        DeviceTokenEnvelopeContext {
            scope: DevicePushTokenScope {
                tenant_id: Uuid::from_u128(0x11111111111111111111111111111111),
                app_id: 11,
                user_id: 22,
                device_id: 33,
            },
            token_type: 2,
            app_sandbox: false,
            token_hash: "token-hash".to_string(),
        }
    }

    fn retirement_authorization(key_version: u32) -> DeviceTokenKeyRetirementAuthorization {
        DeviceTokenKeyRetirementAuthorization {
            scope: crate::push::endpoint_contract::DeviceTokenEndpointKeyVersionScope {
                tenant_id: Uuid::from_u128(1),
                app_id: 11,
                key_version,
            },
            audit_event_id: Uuid::from_u128(2),
            freeze_generation: 1,
        }
    }

    #[test]
    fn should_round_trip_token_material_with_current_key() {
        // given
        let provider = TestKeyProvider::with_current(7, [0x11; 32]);
        let context = context();
        let plaintext = b"fcm-token";

        // when
        let envelope = seal(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            plaintext,
        )
        .expect("token material should seal");
        let decrypted = open(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            &envelope,
        )
        .expect("token material should open");

        // then
        assert_eq!(decrypted, plaintext);
        assert!(!envelope
            .windows(plaintext.len())
            .any(|window| window == plaintext));
    }

    #[test]
    fn should_return_key_version_with_sealed_token_material() {
        // given
        let provider = TestKeyProvider::with_current(7, [0x11; 32]);
        let context = context();

        // when
        let sealed = seal_with_key_version(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"fcm-token",
        )
        .expect("token material should seal");

        // then
        assert_eq!(sealed.key_version, 7);
        assert_eq!(
            open(
                &provider,
                &context,
                DeviceTokenMaterialKind::Token,
                &sealed.envelope,
            )
            .expect("sealed token should decrypt"),
            b"fcm-token"
        );
    }

    #[test]
    fn should_keep_token_and_secret_material_in_separate_authenticated_envelopes() {
        // given
        let provider = TestKeyProvider::with_current(7, [0x11; 32]);
        let context = context();

        // when
        let token_envelope = seal(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"fcm-token",
        )
        .expect("token material should seal");
        let secret_envelope = seal(
            &provider,
            &context,
            DeviceTokenMaterialKind::Secret,
            b"fcm-secret",
        )
        .expect("secret material should seal");

        // then
        assert_ne!(token_envelope, secret_envelope);
        assert_eq!(
            open(
                &provider,
                &context,
                DeviceTokenMaterialKind::Token,
                &token_envelope,
            )
            .expect("token material should open"),
            b"fcm-token"
        );
        assert_eq!(
            open(
                &provider,
                &context,
                DeviceTokenMaterialKind::Secret,
                &secret_envelope,
            )
            .expect("secret material should open"),
            b"fcm-secret"
        );
    }

    #[test]
    fn should_reject_context_tampering_as_authentication_failure() {
        // given
        let provider = TestKeyProvider::with_current(7, [0x11; 32]);
        let context = context();
        let envelope = seal(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"fcm-token",
        )
        .expect("token material should seal");
        let mut tampered_context = context;
        tampered_context.token_hash = "different-token-hash".to_string();

        // when
        let result = open(
            &provider,
            &tampered_context,
            DeviceTokenMaterialKind::Token,
            &envelope,
        );

        // then
        assert_eq!(result, Err(DeviceTokenEnvelopeError::AuthenticationFailed));
    }

    #[test]
    fn should_reject_malformed_envelope_header_before_key_resolution() {
        // given
        let provider = TestKeyProvider::with_current(7, [0x11; 32]);
        let context = context();

        // when
        let empty = open(&provider, &context, DeviceTokenMaterialKind::Token, &[]);
        let bad_version = open(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            &[
                0,
                2,
                ALGORITHM_AES_256_GCM,
                0,
                0,
                0,
                7,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ],
        );
        let bad_algorithm = open(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            &[
                0, 1, 99, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0,
            ],
        );

        // then
        assert_eq!(empty, Err(DeviceTokenEnvelopeError::Malformed));
        assert_eq!(bad_version, Err(DeviceTokenEnvelopeError::Malformed));
        assert_eq!(bad_algorithm, Err(DeviceTokenEnvelopeError::Malformed));
    }

    #[test]
    fn should_map_unknown_key_version_to_key_unavailable() {
        // given
        let writer = TestKeyProvider::with_current(7, [0x11; 32]);
        let reader = TestKeyProvider::with_current(8, [0x22; 32]);
        let context = context();
        let envelope = seal(
            &writer,
            &context,
            DeviceTokenMaterialKind::Token,
            b"fcm-token",
        )
        .expect("token material should seal");

        // when
        let result = open(&reader, &context, DeviceTokenMaterialKind::Token, &envelope);

        // then
        assert_eq!(result, Err(DeviceTokenEnvelopeError::KeyUnavailable));
    }

    #[test]
    fn should_read_old_key_and_write_new_key_after_rotation() {
        // given
        let old_provider = TestKeyProvider::with_current(7, [0x11; 32]);
        let rotated_provider = TestKeyProvider::with_keys(8, [0x22; 32], [(7, [0x11; 32])]);
        let context = context();
        let old_envelope = seal(
            &old_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"old-token",
        )
        .expect("old token should seal");

        // when
        let old_value = open(
            &rotated_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            &old_envelope,
        )
        .expect("old key should remain readable");
        let new_envelope = seal(
            &rotated_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"new-token",
        )
        .expect("new token should use current key");

        // then
        assert_eq!(old_value, b"old-token");
        assert_eq!(
            u32::from_be_bytes([
                new_envelope[3],
                new_envelope[4],
                new_envelope[5],
                new_envelope[6],
            ]),
            8
        );
        assert_eq!(
            open(
                &rotated_provider,
                &context,
                DeviceTokenMaterialKind::Token,
                &new_envelope,
            )
            .expect("new key should be readable"),
            b"new-token"
        );
    }

    #[test]
    fn should_fail_closed_when_current_key_is_unavailable() {
        // given
        let provider = TestKeyProvider {
            current_version: 7,
            keys: BTreeMap::new(),
        };

        // when
        let result = seal(
            &provider,
            &context(),
            DeviceTokenMaterialKind::Token,
            b"fcm-token",
        );

        // then
        assert_eq!(result, Err(DeviceTokenEnvelopeError::KeyUnavailable));
    }

    #[test]
    fn should_reject_invalid_vault_configuration() {
        assert!(matches!(
            VaultDeviceTokenEnvelopeKeyProvider::new(
                "ftp://vault.example",
                "secret",
                "device-token",
                "vault-test",
                None,
            ),
            Err(DeviceTokenEnvelopeKeyError::Unavailable)
        ));
        assert!(matches!(
            VaultDeviceTokenEnvelopeKeyProvider::new(
                "https://vault.example",
                "secret",
                "../device-token",
                "vault-test",
                None,
            ),
            Err(DeviceTokenEnvelopeKeyError::Unavailable)
        ));
    }

    #[test]
    fn should_retire_historical_key_with_vault_cas_and_authorization() {
        // given
        let key7 = base64::engine::general_purpose::STANDARD.encode([0x11; 32]);
        let key8 = base64::engine::general_purpose::STANDARD.encode([0x22; 32]);
        let read_body = serde_json::json!({
            "data": {
                "data": {
                    "current_version": 8,
                    "keys": { "7": key7, "8": key8 },
                    "retired_versions": []
                },
                "metadata": { "version": 3 }
            }
        })
        .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept Vault read request");
            let mut request = [0u8; 4096];
            let length = stream.read(&mut request).expect("read Vault read request");
            assert!(String::from_utf8_lossy(&request[..length]).starts_with("GET "));
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                read_body.len(),
                read_body
            )
            .expect("write Vault document");

            let (mut stream, _) = listener.accept().expect("accept Vault write request");
            let mut request = [0u8; 4096];
            let length = stream.read(&mut request).expect("read Vault write request");
            let request = String::from_utf8_lossy(&request[..length]);
            assert!(request.starts_with("POST "));
            assert!(request.contains("\"cas\":3"));
            assert!(request.contains("\"retired_versions\":[7]"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .expect("write Vault acknowledgement");
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");
        let authorization = retirement_authorization(7);

        // when
        let result = provider.retire_key_version(&authorization);

        // then
        assert_eq!(result, Ok(()));
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_reject_invalid_retirement_authorization_before_vault_request() {
        // given
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            "https://vault.example",
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");
        let authorization = DeviceTokenKeyRetirementAuthorization {
            scope: crate::push::endpoint_contract::DeviceTokenEndpointKeyVersionScope {
                tenant_id: Uuid::nil(),
                app_id: 11,
                key_version: 7,
            },
            audit_event_id: Uuid::nil(),
            freeze_generation: 0,
        };

        // when
        let result = provider.retire_key_version(&authorization);

        // then
        assert_eq!(result, Err(DeviceTokenEnvelopeKeyError::Unavailable));
    }

    #[test]
    fn should_fail_closed_when_vault_metadata_cas_is_missing() {
        // given
        let read_body = serde_json::json!({
            "data": {
                "data": {
                    "current_version": 8,
                    "keys": {
                        "7": base64::engine::general_purpose::STANDARD.encode([0x11; 32]),
                        "8": base64::engine::general_purpose::STANDARD.encode([0x22; 32])
                    },
                    "retired_versions": []
                }
            }
        })
        .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept Vault read request");
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).expect("read Vault read request");
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                read_body.len(),
                read_body
            )
            .expect("write Vault document");
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");
        let authorization = retirement_authorization(7);

        // when
        let result = provider.retire_key_version(&authorization);

        // then
        assert_eq!(result, Err(DeviceTokenEnvelopeKeyError::Unavailable));
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_fail_closed_when_vault_rejects_retirement_cas() {
        // given
        let read_body = serde_json::json!({
            "data": {
                "data": {
                    "current_version": 8,
                    "keys": {
                        "7": base64::engine::general_purpose::STANDARD.encode([0x11; 32]),
                        "8": base64::engine::general_purpose::STANDARD.encode([0x22; 32])
                    },
                    "retired_versions": []
                },
                "metadata": { "version": 3 }
            }
        })
        .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept Vault read request");
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).expect("read Vault read request");
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                read_body.len(),
                read_body
            )
            .expect("write Vault document");

            let (mut stream, _) = listener.accept().expect("accept Vault write request");
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).expect("read Vault write request");
            stream
                .write_all(
                    b"HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .expect("write Vault conflict");
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");

        // when
        let result = provider.retire_key_version(&retirement_authorization(7));

        // then
        assert_eq!(result, Err(DeviceTokenEnvelopeKeyError::Unavailable));
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_treat_already_retired_key_as_idempotent() {
        // given
        let read_body = serde_json::json!({
            "data": {
                "data": {
                    "current_version": 8,
                    "keys": {
                        "7": base64::engine::general_purpose::STANDARD.encode([0x11; 32]),
                        "8": base64::engine::general_purpose::STANDARD.encode([0x22; 32])
                    },
                    "retired_versions": [7]
                }
            }
        })
        .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept Vault read request");
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).expect("read Vault read request");
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                read_body.len(),
                read_body
            )
            .expect("write Vault document");
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");

        // when
        let result = provider.retire_key_version(&retirement_authorization(7));

        // then
        assert_eq!(result, Ok(()));
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_fail_closed_for_http_vault_in_production_from_env() {
        let _environment_lock = ENV_LOCK.lock().expect("device-token env lock poisoned");
        let keys = [
            "DEVICE_TOKEN_KEY_PROVIDER",
            "DEVICE_TOKEN_VAULT_ADDR",
            "DEVICE_TOKEN_VAULT_TOKEN",
            "DEVICE_TOKEN_VAULT_MOUNT",
            "DEVICE_TOKEN_VAULT_PATH",
            "RUN_MODE",
        ];
        let previous = keys
            .iter()
            .map(|key| (*key, env::var(key).ok()))
            .collect::<Vec<_>>();
        env::set_var("DEVICE_TOKEN_KEY_PROVIDER", "vault");
        env::set_var("DEVICE_TOKEN_VAULT_ADDR", "http://127.0.0.1:8200");
        env::set_var("DEVICE_TOKEN_VAULT_TOKEN", "vault-test");
        env::set_var("RUN_MODE", "production");

        assert!(VaultDeviceTokenEnvelopeKeyProvider::from_env().is_none());

        for (key, value) in previous {
            if let Some(value) = value {
                env::set_var(key, value);
            } else {
                env::remove_var(key);
            }
        }
    }

    #[test]
    fn should_fail_closed_for_malformed_vault_document() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept Vault request");
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).expect("read Vault request");
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .expect("write malformed Vault response");
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");

        assert_eq!(
            provider.current_key(),
            Err(DeviceTokenEnvelopeKeyError::Unavailable)
        );
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_reject_retirement_metadata_without_matching_key() {
        // given
        let document = VaultDeviceTokenEnvelopeDocument {
            current_version: 8,
            keys: BTreeMap::from([(
                String::from("8"),
                base64::engine::general_purpose::STANDARD.encode([0x22; 32]),
            )]),
            retired_versions: vec![7],
        };

        // when
        let result = document.validate();

        // then
        assert!(matches!(
            result,
            Err(DeviceTokenEnvelopeKeyError::Unavailable)
        ));
    }

    #[test]
    fn should_load_current_and_historical_keys_from_protected_vault_document() {
        // given
        let key7 = base64::engine::general_purpose::STANDARD.encode([0x11; 32]);
        let key8 = base64::engine::general_purpose::STANDARD.encode([0x22; 32]);
        let key9 = base64::engine::general_purpose::STANDARD.encode([0x33; 32]);
        let body = serde_json::json!({
            "data": {
                "data": {
                    "current_version": 8,
                    "keys": { "7": key7, "8": key8, "9": key9 },
                    "retired_versions": [9]
                }
            }
        })
        .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().expect("accept Vault request");
                let mut request = [0_u8; 2048];
                let length = stream.read(&mut request).expect("read Vault request");
                let request = String::from_utf8_lossy(&request[..length]);
                assert!(request
                    .to_ascii_lowercase()
                    .contains("x-vault-token: vault-test"));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .expect("write Vault response");
            }
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            Some("tenant-a".to_string()),
        )
        .expect("Vault provider should construct");

        // when
        let current = provider.current_key().expect("current key should resolve");
        let historical = provider
            .resolve_key(7)
            .expect("non-retired historical key should resolve");
        let retired = provider.resolve_key(9);

        // then
        assert_eq!(current, (8, [0x22; 32]));
        assert_eq!(historical, [0x11; 32]);
        assert_eq!(retired, Err(DeviceTokenEnvelopeKeyError::Unavailable));
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_read_rotated_key_across_provider_restart_until_retirement() {
        // given
        let key7 = base64::engine::general_purpose::STANDARD.encode([0x11; 32]);
        let key8 = base64::engine::general_purpose::STANDARD.encode([0x22; 32]);
        let documents = vec![
            serde_json::json!({
                "data": { "data": { "current_version": 7, "keys": { "7": key7 } } }
            })
            .to_string(),
            serde_json::json!({
                "data": { "data": { "current_version": 8, "keys": { "7": key7, "8": key8 } } }
            })
            .to_string(),
            serde_json::json!({
                "data": { "data": { "current_version": 8, "keys": { "7": key7, "8": key8 } } }
            })
            .to_string(),
            serde_json::json!({
                "data": {
                    "data": {
                        "current_version": 8,
                        "keys": { "8": key8 },
                        "retired_versions": [7]
                    }
                }
            })
            .to_string(),
        ];
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Vault fixture");
        let address = listener.local_addr().expect("Vault fixture address");
        let server = thread::spawn(move || {
            for body in documents {
                let (mut stream, _) = listener.accept().expect("accept Vault request");
                let mut request = [0_u8; 2048];
                let length = stream.read(&mut request).expect("read Vault request");
                let request = String::from_utf8_lossy(&request[..length]);
                assert!(request
                    .to_ascii_lowercase()
                    .contains("x-vault-token: vault-test"));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .expect("write Vault response");
            }
        });
        let provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("Vault provider should construct");
        let context = context();

        // when
        let old_envelope = seal(
            &provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"old-token",
        )
        .expect("old token should seal");
        let rotated_provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("rotated provider should construct");
        let old_value = open(
            &rotated_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            &old_envelope,
        )
        .expect("old key should remain readable after rotation");
        let new_envelope = seal(
            &rotated_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            b"new-token",
        )
        .expect("new token should use the rotated key");
        let restarted_provider = VaultDeviceTokenEnvelopeKeyProvider::new(
            &format!("http://{address}"),
            "secret",
            "mp/device-token-envelope",
            "vault-test",
            None,
        )
        .expect("restarted provider should construct");
        let retired_value = open(
            &restarted_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            &old_envelope,
        );

        // then
        assert_eq!(old_value, b"old-token");
        assert_eq!(
            u32::from_be_bytes([
                new_envelope[3],
                new_envelope[4],
                new_envelope[5],
                new_envelope[6],
            ]),
            8
        );
        assert_eq!(retired_value, Err(DeviceTokenEnvelopeError::KeyUnavailable));
        server.join().expect("Vault fixture should finish");
    }

    #[test]
    fn should_reject_malformed_historical_key_before_lookup() {
        // given
        let document = VaultDeviceTokenEnvelopeDocument {
            current_version: 8,
            keys: BTreeMap::from([
                (String::from("7"), String::from("not-base64")),
                (
                    String::from("8"),
                    base64::engine::general_purpose::STANDARD.encode([0x22; 32]),
                ),
            ]),
            retired_versions: Vec::new(),
        };

        // when
        let result = document.validate();

        // then
        assert!(matches!(
            result,
            Err(DeviceTokenEnvelopeKeyError::Unavailable)
        ));
    }
}
