//! Device-scoped, authenticated persistence of validated launch decisions.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use chrono::{DateTime, Utc};
use mp_contract::DistDeviceRegisterRequest;
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN},
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use super::launch::{
    LaunchAllowedDomains, LaunchCacheEntry, LaunchDecision, LaunchInfo, RefusedLaunch,
};
use crate::{SdkError, SdkResult};

const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CachedLaunch {
    pub(crate) timing: LaunchCacheEntry,
    pub(crate) grant: CachedGrant,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum CachedGrant {
    Allowed(Box<OfflineLaunch>),
    Refused(RefusedLaunch),
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct OfflineLaunch {
    pub(crate) app_id: String,
    pub(crate) path: String,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) manifest: CachedManifest,
    pub(crate) capabilities: Vec<String>,
    pub(crate) scopes: Vec<String>,
    pub(crate) allowed_domains: LaunchAllowedDomains,
    pub(crate) info: Option<LaunchInfo>,
}

#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
pub(crate) struct CachedManifest {
    pub(crate) token: String,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    aliases: HashMap<String, String>,
    decisions: HashMap<String, CachedLaunch>,
    #[serde(default)]
    grants_invalidated_at: Option<i64>,
}

impl Snapshot {
    /// Gets the last durable decision under its app ID or known selector.
    pub(crate) fn lookup(&self, selector: &str) -> Option<CachedLaunch> {
        self.decisions.get(self.canonical(selector)).cloned()
    }

    /// Returns the canonical ID for a previously observed alias.
    pub(crate) fn canonical<'a>(&'a self, selector: &'a str) -> &'a str {
        self.aliases.get(selector).map_or(selector, String::as_str)
    }

    /// Atomically replaces the canonical decision and maintains its alias mapping.
    pub(crate) fn publish(&mut self, selector: &str, decision: CachedLaunch) {
        if decision.timing.decision == LaunchDecision::Allowed
            && self
                .grants_invalidated_at
                .is_some_and(|at| decision.timing.checked_at_ms <= at)
        {
            return;
        }
        let canonical = match &decision.grant {
            CachedGrant::Allowed(grant) => grant.app_id.as_str(),
            CachedGrant::Refused(_) => self.canonical(selector),
        }
        .to_owned();
        if self.decisions.get(&canonical).is_some_and(|prior| {
            prior.timing.checked_at_ms > decision.timing.checked_at_ms
                || (prior.timing.checked_at_ms == decision.timing.checked_at_ms
                    && prior.timing.decision != LaunchDecision::Allowed
                    && decision.timing.decision == LaunchDecision::Allowed)
        }) {
            return;
        }
        // Other refusals supersede the last allowance as well, but cannot answer offline.
        self.decisions.insert(canonical.clone(), decision);
        if selector != canonical {
            self.decisions.remove(selector);
            self.aliases.insert(selector.to_owned(), canonical);
        }
    }

    /// Retires positive decisions when the platform has rejected this host or device.
    pub(crate) fn invalidate_grants(&mut self, at: i64) {
        let at = self.grants_invalidated_at.map_or(at, |prior| prior.max(at));
        self.grants_invalidated_at = Some(at);
        self.decisions.retain(|_, record| {
            record.timing.decision != LaunchDecision::Allowed || record.timing.checked_at_ms > at
        });
    }
}

impl CachedLaunch {
    /// Preserves only the online decisions eligible to answer during a network outage.
    pub(crate) fn offline(self, now: DateTime<Utc>) -> Option<CachedGrant> {
        let millis = now.timestamp_millis();
        if !self.timing.usable_offline(millis) {
            return None;
        }
        match &self.grant {
            CachedGrant::Allowed(grant) if grant.expires_at <= now => None,
            _ => Some(self.grant),
        }
    }
}

pub(crate) struct LaunchCache {
    root: PathBuf,
    name: String,
    key: Zeroizing<[u8; 32]>,
    unavailable: AtomicBool,
}

impl LaunchCache {
    /// Derives an independent cache key and name from the configured host and enrolled device identity.
    pub(crate) fn new(
        root: &Path,
        origin: &str,
        host: &str,
        device: &DistDeviceRegisterRequest,
        signing_key: &[u8; 32],
    ) -> Self {
        let scope = serde_json::to_vec(&[
            origin,
            host,
            &device.device,
            &device.public_key,
            &device.platform,
        ])
        .expect("string array serialization is infallible");
        let context = [b"mp-sdk-launch-cache-v1".as_slice()];
        let mut key = Zeroizing::new([0; 32]);
        hkdf::Salt::new(hkdf::HKDF_SHA256, &scope)
            .extract(signing_key)
            .expand(&context, hkdf::HKDF_SHA256)
            .expect("the fixed HKDF length fits")
            .fill(key.as_mut_slice())
            .expect("the output has 32 bytes");
        Self {
            root: root.to_owned(),
            name: format!("launch-cache-v1-{}", hex::encode(Sha256::digest(&scope))),
            key,
            unavailable: AtomicBool::new(false),
        }
    }

    /// Reads without falling back to an older grant after a persistence failure in this instance.
    pub(crate) fn usable(&self) -> bool {
        !self.unavailable.load(Ordering::Relaxed)
    }

    /// Prevents an unwritable cache from overriding a more recent online decision.
    pub(crate) fn record_write(&self, success: bool) {
        self.unavailable.store(!success, Ordering::Relaxed);
    }

    /// Authenticates and encrypts the serialized snapshot before it reaches storage.
    fn seal(&self, snapshot: &Snapshot) -> SdkResult<Vec<u8>> {
        let key = self.aead()?;
        let mut nonce = [0; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| storage_error())?;
        let mut bytes = Zeroizing::new(serde_json::to_vec(snapshot).map_err(|_| storage_error())?);
        if bytes.len() + NONCE_LEN + AES_256_GCM.tag_len() > MAX_BYTES {
            return Err(storage_error());
        }
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut *bytes,
        )
        .map_err(|_| storage_error())?;
        let mut output = nonce.to_vec();
        output.extend_from_slice(&bytes);
        Ok(output)
    }

    /// Rejects invalid or foreign snapshots without using any part of their contents.
    fn open(&self, bytes: &[u8]) -> Option<Snapshot> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let (nonce, ciphertext) = bytes.split_at_checked(NONCE_LEN)?;
        let mut ciphertext = Zeroizing::new(ciphertext.to_vec());
        let plain = self
            .aead()
            .ok()?
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).ok()?,
                Aad::empty(),
                &mut ciphertext,
            )
            .ok()?;
        serde_json::from_slice(plain).ok()
    }

    /// Uses the derived key only for launch-cache AEAD.
    fn aead(&self) -> SdkResult<LessSafeKey> {
        UnboundKey::new(&AES_256_GCM, self.key.as_slice())
            .map(LessSafeKey::new)
            .map_err(|_| storage_error())
    }

    /// Serializes native write transactions across SDK processes using the same scoped cache.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn transact<T: Send + 'static>(
        self: &std::sync::Arc<Self>,
        runtime: &tokio::runtime::Handle,
        write: bool,
        apply: impl FnOnce(&mut Snapshot) -> T + Send + 'static,
    ) -> SdkResult<T> {
        let cache = self.clone();
        runtime
            .spawn_blocking(move || cache.native_transaction(write, apply))
            .await
            .map_err(|_| storage_error())?
    }

    /// Reads and replaces a native snapshot while an advisory lock is held.
    #[cfg(not(target_arch = "wasm32"))]
    fn native_transaction<T>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut Snapshot) -> T,
    ) -> SdkResult<T> {
        use std::{
            fs::{self, File, OpenOptions},
            io::{Read, Write},
        };

        fs::create_dir_all(&self.root).map_err(|_| storage_error())?;
        let destination = self.root.join(format!("{}.bin", self.name));
        let guard = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(format!("{}.lock", self.name)))
            .map_err(|_| storage_error())?;
        #[cfg(target_os = "android")]
        lock_android_guard(&guard).map_err(|_| storage_error())?;
        #[cfg(not(target_os = "android"))]
        guard.lock().map_err(|_| storage_error())?;
        let mut snapshot = match File::open(&destination) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((MAX_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|_| storage_error())?;
                self.open(&bytes).unwrap_or_default()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Snapshot::default(),
            Err(_) => return Err(storage_error()),
        };
        let result = apply(&mut snapshot);
        if write {
            let bytes = self.seal(&snapshot)?;
            let temp = destination.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            let publish = || -> std::io::Result<()> {
                let mut output = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&temp)?;
                output.write_all(&bytes)?;
                output.sync_all()?;
                drop(output);
                fs::rename(&temp, &destination)
            };
            if publish().is_err() {
                let _ = fs::remove_file(&temp);
                return Err(storage_error());
            }
        }
        Ok(result)
    }

    /// Uses a read-write IndexedDB transaction to serialize updates from multiple tabs.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn transact<T>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut Snapshot) -> T,
    ) -> SdkResult<T> {
        use rexie::{ObjectStore, Rexie, TransactionMode};
        use wasm_bindgen::{JsCast, JsValue};
        let name = format!("{}-{}", self.root.to_string_lossy(), self.name);
        const STORE: &str = "decisions";
        let db = Rexie::builder(&name)
            .version(1)
            .add_object_store(ObjectStore::new(STORE))
            .build()
            .await
            .map_err(|_| storage_error())?;
        let mode = if write {
            TransactionMode::ReadWrite
        } else {
            TransactionMode::ReadOnly
        };
        let tx = db
            .transaction(&[STORE], mode)
            .map_err(|_| storage_error())?;
        let store = tx.store(STORE).map_err(|_| storage_error())?;
        let key = JsValue::from_str("snapshot");
        let mut snapshot = store
            .get(key.clone())
            .await
            .map_err(|_| storage_error())?
            .and_then(|value| value.dyn_into::<js_sys::Uint8Array>().ok())
            .filter(|bytes| bytes.length() <= MAX_BYTES as u32)
            .and_then(|bytes| self.open(&bytes.to_vec()))
            .unwrap_or_default();
        let result = apply(&mut snapshot);
        if write {
            let bytes = self.seal(&snapshot)?;
            store
                .put(
                    js_sys::Uint8Array::from(bytes.as_slice()).as_ref(),
                    Some(&key),
                )
                .await
                .map_err(|_| storage_error())?;
        }
        tx.done().await.map_err(|_| storage_error())?;
        db.close();
        Ok(result)
    }
}

/// Android's Rust standard library does not implement `File::lock` on this target.
#[cfg(target_os = "android")]
fn lock_android_guard(guard: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    loop {
        // SAFETY: the borrowed File owns the descriptor for the call and releases the lock on drop.
        if unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Reports persistence errors without carrying a path, identifier, or credential.
fn storage_error() -> SdkError {
    SdkError::StorageError("launch cache unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    /// Builds one approved entry using the same clock and issuer boundaries as the launch facade.
    fn allowed(checked: DateTime<Utc>) -> CachedLaunch {
        CachedLaunch {
            timing: LaunchCacheEntry {
                decision: LaunchDecision::Allowed,
                checked_at_ms: checked.timestamp_millis(),
            },
            grant: CachedGrant::Allowed(Box::new(OfflineLaunch {
                app_id: "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ".into(),
                path: "pages/index".into(),
                expires_at: checked + TimeDelta::hours(24),
                manifest: CachedManifest {
                    token: "private fixture manifest credential".into(),
                },
                capabilities: vec!["request".into()],
                scopes: vec!["openid".into()],
                allowed_domains: LaunchAllowedDomains {
                    request: vec!["api.example".into()],
                    upload: vec![],
                    download: vec![],
                    socket: vec![],
                },
                info: None,
            })),
        }
    }

    /// Verifies the usable allowance window without waking the OS clock or making network requests.
    #[test]
    fn should_reject_stale_or_expired_cached_allowances() {
        let checked = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let mut grant = allowed(checked);
        assert!(grant
            .clone()
            .offline(checked + TimeDelta::hours(20))
            .is_some());
        assert!(grant
            .clone()
            .offline(checked + TimeDelta::hours(25))
            .is_none());
        if let CachedGrant::Allowed(details) = &mut grant.grant {
            details.expires_at = checked + TimeDelta::hours(15);
        }
        assert!(grant.offline(checked + TimeDelta::hours(20)).is_none());
    }

    /// Cache files contain no plaintext credentials and reject changes or a different host key.
    #[test]
    fn should_encrypt_and_authenticate_the_device_cache() {
        let metadata = DistDeviceRegisterRequest {
            device: "fixture".into(),
            public_key: "public".into(),
            platform: "ios".into(),
            sdk: "test".into(),
        };
        let cache = |key: u8| {
            LaunchCache::new(
                Path::new("fixture"),
                "https://platform.example",
                "fixture",
                &metadata,
                &[key; 32],
            )
        };
        let checked = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let entry = allowed(checked);
        let mut snapshot = Snapshot::default();
        snapshot.publish("demo", entry);
        let store = cache(1);
        let mut sealed = store.seal(&snapshot).unwrap();
        let secret = b"private fixture manifest credential";
        assert!(!sealed.windows(secret.len()).any(|window| window == secret));
        assert!(store.open(&sealed).unwrap().lookup("demo").is_some());
        assert!(cache(2).open(&sealed).is_none());
        sealed[NONCE_LEN] ^= 1;
        assert!(store.open(&sealed).is_none());
    }
}
