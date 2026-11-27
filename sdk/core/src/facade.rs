//! Foundation for platform SDK instances.

use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mp_kernel::host_key::derive_sign_key;
use subtle::ConstantTimeEq;
use url::{Host, Url};
use zeroize::{Zeroize, Zeroizing};

use crate::{SdkError, SdkResult};

#[cfg(not(target_arch = "wasm32"))]
use tokio::runtime::{Handle, Runtime};

static INSTANCES: LazyLock<Mutex<HashMap<PathBuf, Weak<MpSdk>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Host configuration consumed when building the SDK.
pub struct MpConfig {
    /// Public host key ID.
    pub host_key: String,
    /// Host secret issued with the key ID.
    pub host_secret: Zeroizing<String>,
    /// Base URL of the platform.
    pub base_url: String,
    /// Private SDK storage root or browser database name.
    pub storage_root: PathBuf,
}

/// Platform SDK instance.
pub struct MpSdk {
    host_key: String,
    base_url: Url,
    storage_root: PathBuf,
    sign_key: Zeroizing<[u8; 32]>,
    #[cfg(not(target_arch = "wasm32"))]
    runtime: NativeRuntime,
}

impl MpSdk {
    /// Platform origin to which the instance is bound.
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    /// Resolved native storage root or the browser database name.
    pub fn storage_root(&self) -> &Path {
        &self.storage_root
    }

    /// The native executor for work owned by this SDK instance.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn runtime(&self) -> &Handle {
        &self.runtime.handle
    }
}

/// Assembles the platform SDK without opening an application session.
pub struct MpSdkBuilder {
    config: MpConfig,
    #[cfg(not(target_arch = "wasm32"))]
    runtime: Option<Handle>,
}

impl MpSdkBuilder {
    /// Create a builder from the host configuration.
    pub fn new(config: MpConfig) -> Self {
        Self {
            config,
            #[cfg(not(target_arch = "wasm32"))]
            runtime: None,
        }
    }

    /// Use a host executor in place of an SDK-owned native runtime.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn runtime(mut self, runtime: Handle) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// Initialize the SDK foundation and reuse an identical live instance.
    pub async fn build(self) -> SdkResult<Arc<MpSdk>> {
        let MpConfig {
            host_key,
            mut host_secret,
            base_url,
            storage_root,
        } = self.config;
        let base_url = parse_origin(&base_url)?;
        validate_host_credentials(&host_key, &host_secret)?;
        let storage_root = normalize_storage_root(&storage_root)?;
        let sign_key = derive_and_clear_host_secret(&host_key, &mut host_secret);
        drop(host_secret);

        let mut instances = INSTANCES
            .lock()
            .map_err(|_| SdkError::Internal("SDK instance registry unavailable".into()))?;
        if let Some(instance) = instances.get(&storage_root).and_then(Weak::upgrade) {
            #[cfg(not(target_arch = "wasm32"))]
            let same_runtime =
                self.runtime.as_ref().map(Handle::id) == instance.runtime.borrowed_id();
            #[cfg(target_arch = "wasm32")]
            let same_runtime = true;
            if same_runtime
                && host_key == instance.host_key
                && base_url == instance.base_url
                && bool::from(sign_key.as_slice().ct_eq(instance.sign_key.as_slice()))
            {
                tracing::debug!("reused platform SDK foundation");
                return Ok(instance);
            }
            return Err(SdkError::AlreadyInitialized);
        }
        instances.retain(|_, instance| instance.strong_count() != 0);
        let instance = Arc::new(MpSdk {
            host_key,
            base_url,
            storage_root: storage_root.clone(),
            sign_key,
            #[cfg(not(target_arch = "wasm32"))]
            runtime: NativeRuntime::new(self.runtime)?,
        });
        instances.insert(storage_root, Arc::downgrade(&instance));
        tracing::debug!("initialized platform SDK foundation");
        Ok(instance)
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct NativeRuntime {
    handle: Handle,
    owned: Option<Runtime>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeRuntime {
    /// Attach the host executor or create a bounded worker pool for a new instance.
    fn new(borrowed: Option<Handle>) -> SdkResult<Self> {
        if let Some(handle) = borrowed {
            return Ok(Self {
                handle,
                owned: None,
            });
        }
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(1);

        let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
        let number = NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .thread_name(format!("mp-sdk-{number}"))
            .enable_all()
            .build()
            .map_err(|_| SdkError::Internal("could not create SDK runtime".into()))?;
        Ok(Self {
            handle: runtime.handle().clone(),
            owned: Some(runtime),
        })
    }

    /// Identify an injected executor across repeated build requests.
    fn borrowed_id(&self) -> Option<tokio::runtime::Id> {
        if self.owned.is_none() {
            Some(self.handle.id())
        } else {
            None
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for NativeRuntime {
    /// Let native callers drop a foundation from inside a Tokio task.
    fn drop(&mut self) {
        if let Some(runtime) = self.owned.take() {
            runtime.shutdown_background();
        }
    }
}

/// Resolve the nearest existing directory without creating or enumerating files.
#[cfg(not(target_arch = "wasm32"))]
fn normalize_storage_root(input: &Path) -> SdkResult<PathBuf> {
    if input.as_os_str().is_empty() || input.components().any(|part| part == Component::ParentDir) {
        return Err(SdkError::ConfigurationError(
            "invalid SDK storage root".into(),
        ));
    }
    let absolute = std::path::absolute(input)
        .map_err(|_| SdkError::ConfigurationError("invalid SDK storage root".into()))?;
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(path) if path.is_dir() => {
                return Ok(missing
                    .into_iter()
                    .rev()
                    .fold(path, |root, part| root.join(part)));
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(existing)
                        .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
            {
                match (existing.file_name(), existing.parent()) {
                    (Some(name), Some(parent)) => {
                        missing.push(name);
                        existing = parent;
                    }
                    _ => break,
                }
            }
            _ => break,
        }
    }
    Err(SdkError::ConfigurationError(
        "invalid SDK storage root".into(),
    ))
}

/// Browser storage is scoped by a single database name.
#[cfg(target_arch = "wasm32")]
fn normalize_storage_root(input: &Path) -> SdkResult<PathBuf> {
    match (input.components().next(), input.components().count()) {
        (Some(Component::Normal(name)), 1) if input.as_os_str() == name => Ok(input.to_owned()),
        _ => Err(SdkError::ConfigurationError(
            "invalid SDK database name".into(),
        )),
    }
}

/// Parse a platform origin with the loopback exception for local development.
pub(crate) fn parse_origin(input: &str) -> SdkResult<Url> {
    let invalid = || SdkError::ConfigurationError("invalid platform origin".into());
    let url = Url::parse(input).map_err(|_| invalid())?;
    let loopback = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
    {
        return Err(invalid());
    }
    Ok(url)
}

/// Validate the issued wire strings without retaining decoded secret bytes.
fn validate_host_credentials(host_key: &str, host_secret: &str) -> SdkResult<()> {
    let valid_id = host_key.strip_prefix("hk_").is_some_and(|id| {
        id.len() == 24 && id.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
    });
    let mut decoded = Zeroizing::new([0; 32]);
    if !valid_id
        || host_secret.len() != 43
        || URL_SAFE_NO_PAD.decode_slice(host_secret, decoded.as_mut_slice()) != Ok(32)
    {
        return Err(SdkError::ConfigurationError(
            "invalid host credentials".into(),
        ));
    }
    Ok(())
}

/// Convert the issued credential into the key used for request signing.
fn derive_and_clear_host_secret(
    host_key: &str,
    host_secret: &mut Zeroizing<String>,
) -> Zeroizing<[u8; 32]> {
    let sign_key = derive_sign_key(host_key, host_secret);
    host_secret.zeroize();
    sign_key
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SDK retains the fixture's signing key and wipes the original credential buffer.
    #[test]
    fn should_clear_the_original_host_secret_buffer_after_hkdf() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/contracts/fixtures/host-key-kdf.json"
        ))
        .unwrap();
        let raw_host_key: Vec<u8> =
            serde_json::from_value(fixture["host_key_bytes"].clone()).unwrap();
        let host_key = format!("hk_{}", data_encoding::BASE32_NOPAD.encode(&raw_host_key));
        let secret: Vec<u8> =
            serde_json::from_value(fixture["secret_random_bytes"].clone()).unwrap();
        let expected: [u8; 32] = serde_json::from_value(fixture["sign_key_bytes"].clone()).unwrap();
        let mut input = Zeroizing::new(URL_SAFE_NO_PAD.encode(secret));
        let original_len = input.len();
        let original_buffer = input.as_ptr();

        let derived = derive_and_clear_host_secret(&host_key, &mut input);

        assert_eq!(*derived, expected);
        assert_eq!(input.as_ptr(), original_buffer);
        assert!(input.capacity() >= original_len);
        // SAFETY: The original bytes were initialized, the allocation is still live and
        // unchanged, and reading the backing Vec does not rely on the String's new length.
        let snapshot = unsafe {
            let buffer = input.as_mut_vec();
            std::slice::from_raw_parts(buffer.as_ptr(), original_len)
        };
        assert!(snapshot.iter().all(|byte| *byte == 0));
        assert!(input.is_empty());
    }
}
