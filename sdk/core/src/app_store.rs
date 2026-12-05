//! Store operations authorized by the application binding.

pub(crate) mod quota;
mod sync;

pub use quota::StoreInfo;
use quota::{StoreQuota, CLOUD_PREFIX};

use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use crate::storage::RusqliteSdkStorage as StoreBackend;
use crate::{
    app_kv::{decode_envelope, encode_envelope, now_ms, validate_user_key, AppKv, AppKvEnvelope},
    app_session::AppSession,
    AppNamespace, MpSdk, SdkError, SdkResult,
};
#[cfg(target_arch = "wasm32")]
use crate::{storage::IndexedDbSdkStorage as StoreBackend, SdkStorage};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(crate) struct StoreSlot {
    storage: tokio::sync::OnceCell<StoreBackend>,
    sync: tokio::sync::Mutex<()>,
}

pub(crate) const SYNC_SCOPE: &str = "store.sync";

#[cfg(not(target_arch = "wasm32"))]
type StoreTask<'a, T> = futures::future::BoxFuture<'a, SdkResult<T>>;
#[cfg(target_arch = "wasm32")]
type StoreTask<'a, T> = futures::future::LocalBoxFuture<'a, SdkResult<T>>;

const DEFAULT_PAGE_SIZE: u32 = 50;
const MAX_PAGE_SIZE: u32 = 100;

/// Storage mode for native application Store values and synchronization checkpoints.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AppStoreBackend {
    /// Stores data in the private, persistent SQLite database for the application.
    #[default]
    Sqlite,
    /// Keeps app Store data in an in-memory SQLite database for the SDK instance's lifetime.
    Memory,
}

#[derive(Clone, Copy)]
enum StoreAccess {
    Read,
    Write,
}

impl StoreAccess {
    /// Applies the Store capability and the binding fence required by this operation.
    fn authorize(self, session: &AppSession) -> SdkResult<Arc<MpSdk>> {
        match self {
            Self::Read => session.require_capability("store"),
            Self::Write => session.require_store_write(),
        }
    }
}

/// KV facade authorized for one application and one launch ticket.
#[derive(Clone)]
pub struct StoreClient {
    session: AppSession,
    cloud: Option<String>,
    quota: StoreQuota,
}

/// An unexpired entry in the current application's Store.
#[derive(Debug)]
pub struct KvEntry {
    pub key: String,
    pub value: Vec<u8>,
    pub updated_at_ms: i64,
}

/// A page of entries and its optional continuation cursor.
#[derive(Debug)]
pub struct KvPage {
    pub items: Vec<KvEntry>,
    pub next_cursor: Option<String>,
}

/// Counts confirmed cloud Store writes, imported values, and reconciled conflicts.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub pushed: u64,
    pub pulled: u64,
    pub conflicts: u64,
}

impl StoreClient {
    /// Synchronizes this authorized Store with the issuer's Open API.
    pub async fn sync(&self) -> SdkResult<SyncReport> {
        let sdk = self.session.require_store_write()?;
        let account = self
            .cloud
            .as_deref()
            .ok_or_else(|| crate::app_token::auth_rejected(3413))?;
        let slot = sdk.bindings.store_slot(&self.session)?;
        let _turn = slot.sync.lock().await;
        self.synchronize(account).await
    }

    /// Retains the app's authority without extending the lifetime of the SDK.
    pub(crate) fn new(session: AppSession, cloud_user: Option<&str>, limit_bytes: u64) -> Self {
        let cloud = cloud_user.map(|user| {
            let account = Sha256::digest(user.as_bytes());
            format!(
                "{CLOUD_PREFIX}::{}::{account:x}::",
                session.namespace().app_id()
            )
        });
        let quota = StoreQuota::new(session.namespace(), limit_bytes);
        Self {
            session,
            cloud,
            quota,
        }
    }

    /// Namespaces cloud values by the bound user and preserves local-only records.
    fn prefix(&self) -> String {
        self.cloud
            .clone()
            .unwrap_or_else(|| self.session.namespace().kv_prefix())
    }

    /// Retrieves an unexpired value for this application.
    pub async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        let key = key.to_owned();
        let prefix = self.prefix();
        self.execute(StoreAccess::Read, move |storage| {
            Box::pin(async move { AppKv::from_backend(storage, &prefix).get(&key).await })
        })
        .await
    }

    /// Persists a value for this application with an optional TTL in seconds.
    pub async fn set(&self, key: &str, value: Vec<u8>, ttl_secs: Option<u64>) -> SdkResult<()> {
        let key = key.to_owned();
        let prefix = self.prefix();
        let cloud = self.cloud.is_some();
        let quota = self.quota.clone();
        self.execute(StoreAccess::Write, move |storage| {
            Box::pin(async move {
                if cloud {
                    sync::local_set(storage, &prefix, key, value, ttl_secs, quota).await
                } else {
                    validate_user_key(&key)?;
                    let value = encode_envelope(&AppKvEnvelope::new(value, ttl_secs)?)?;
                    storage
                        .update_store_rows(
                            None,
                            vec![(format!("{prefix}{key}"), Some(value))],
                            Some(quota),
                        )
                        .await?;
                    Ok(())
                }
            })
        })
        .await
    }

    /// Removes a value from this application's storage.
    pub async fn delete(&self, key: &str) -> SdkResult<()> {
        let key = key.to_owned();
        let prefix = self.prefix();
        let cloud = self.cloud.is_some();
        self.execute(StoreAccess::Write, move |storage| {
            Box::pin(async move {
                if cloud {
                    sync::local_delete(storage, &prefix, key).await
                } else {
                    AppKv::from_backend(storage, &prefix).delete(&key).await
                }
            })
        })
        .await
    }

    /// Lists unexpired entries with the literal prefix in key order.
    pub async fn query(&self, prefix: &str, limit: u32, cursor: Option<&str>) -> SdkResult<KvPage> {
        let prefix = prefix.to_owned();
        let app_prefix = self.prefix();
        let cursor = cursor.map(str::to_owned);
        self.execute(StoreAccess::Read, move |storage| {
            Box::pin(async move {
                query_page(storage, &app_prefix, &prefix, limit, cursor.as_deref()).await
            })
        })
        .await
    }

    /// Deletes all records in the bound Store and returns the number removed, including expired rows.
    pub async fn clear(&self) -> SdkResult<u64> {
        let prefix = self.prefix();
        let cloud = self.cloud.is_some();
        self.execute(StoreAccess::Write, move |storage| {
            Box::pin(async move {
                if cloud {
                    sync::local_clear(storage, &prefix).await
                } else {
                    Ok(storage.clear_store_rows(&prefix).await?)
                }
            })
        })
        .await
    }

    /// Reports live byte usage and the configured limit for the application.
    pub async fn info(&self) -> SdkResult<StoreInfo> {
        let quota = self.quota.clone();
        self.execute(StoreAccess::Read, move |storage| {
            Box::pin(async move { storage.store_info(quota).await })
        })
        .await
    }

    /// Lets accepted storage work finish before unbind may clear the app.
    async fn execute<T: Send + 'static>(
        &self,
        access: StoreAccess,
        operation: impl for<'a> FnOnce(&'a StoreBackend) -> StoreTask<'a, T> + Send + 'static,
    ) -> SdkResult<T> {
        let sdk = access.authorize(&self.session)?;
        let session = self.session.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = sdk.runtime().clone();
        let operation = async move {
            let _turn = sdk.bindings.device_gate().lock_owned().await;
            access.authorize(&session)?;
            let slot = sdk.bindings.store_slot(&session)?;
            let namespace = session.namespace();
            let storage = slot
                .storage
                .get_or_try_init(|| open_backend(&sdk, namespace))
                .await?;
            access.authorize(&session)?;
            tracing::debug!(
                app_id = namespace.app_id(),
                "executing application Store operation"
            );
            operation(storage).await
        };
        #[cfg(not(target_arch = "wasm32"))]
        return runtime
            .spawn(operation)
            .await
            .map_err(|_| crate::SdkError::not_initialized())?;
        #[cfg(target_arch = "wasm32")]
        {
            let (complete, result) = tokio::sync::oneshot::channel();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = complete.send(operation.await);
            });
            result
                .await
                .map_err(|_| crate::SdkError::not_initialized())?
        }
    }
}

/// Collects a bounded page of live entries, moving past expired rows between batches.
async fn query_page(
    storage: &StoreBackend,
    app_prefix: &str,
    prefix: &str,
    limit: u32,
    cursor: Option<&str>,
) -> SdkResult<KvPage> {
    if prefix.contains('\0') || limit > MAX_PAGE_SIZE {
        return Err(SdkError::invalid_input(
            "invalid Store query prefix or limit",
        ));
    }
    let limit = if limit == 0 { DEFAULT_PAGE_SIZE } else { limit };
    let physical_prefix = format!("{app_prefix}{prefix}");
    let mut after = cursor
        .map(|cursor| decode_cursor(cursor, app_prefix, &physical_prefix))
        .transpose()?;
    let now = now_ms();
    let mut items: Vec<KvEntry> = Vec::new();
    let batch_size = limit + 1;
    loop {
        let rows = storage
            .scan_store_rows(&physical_prefix, after.as_deref(), batch_size)
            .await?;
        let exhausted = rows.len() < batch_size as usize;
        for (key, bytes) in rows {
            let entry = decode_envelope(&bytes)?;
            if !entry.expired_at(now) {
                if let Some(last) = items.last().filter(|_| items.len() == limit as usize) {
                    let cursor = serde_json::to_vec(&(&physical_prefix, &last.key))
                        .map_err(|_| SdkError::storage("could not encode Store cursor"))?;
                    return Ok(KvPage {
                        items,
                        next_cursor: Some(URL_SAFE_NO_PAD.encode(cursor)),
                    });
                }
                let logical = key.strip_prefix(app_prefix).ok_or_else(open_error)?;
                items.push(KvEntry {
                    key: logical.to_owned(),
                    value: entry.payload,
                    updated_at_ms: entry.updated_at_ms,
                });
            }
            after = Some(key);
        }
        if exhausted {
            return Ok(KvPage {
                items,
                next_cursor: None,
            });
        }
    }
}

/// Restores a continuation only for the same application and literal query prefix.
fn decode_cursor(cursor: &str, app_prefix: &str, physical_prefix: &str) -> SdkResult<String> {
    let invalid = || SdkError::invalid_input("invalid Store query cursor");
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| invalid())?;
    let (scope, last): (String, String) = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let key = format!("{app_prefix}{last}");
    if scope != physical_prefix || !key.starts_with(physical_prefix) || last.contains('\0') {
        return Err(invalid());
    }
    Ok(key)
}

/// Opens the selected SQLite backend on a worker without touching disk in memory mode.
#[cfg(not(target_arch = "wasm32"))]
async fn open_backend(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<StoreBackend> {
    let backend = sdk.bindings.store_backend();
    let root = sdk.storage_root().to_owned();
    let namespace = namespace.clone();
    sdk.runtime()
        .spawn_blocking(move || match backend {
            AppStoreBackend::Sqlite => {
                let path = namespace
                    .prepare_database_path(&root, "app-kv.sqlite3")
                    .map_err(|_| open_error())?;
                StoreBackend::open_with_app_id(path, 0).map_err(|_| open_error())
            }
            AppStoreBackend::Memory => {
                StoreBackend::open_ephemeral_store().map_err(|_| open_error())
            }
        })
        .await
        .map_err(|_| open_error())?
}

/// Opens the application's IndexedDB database for this browser instance.
#[cfg(target_arch = "wasm32")]
async fn open_backend(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<StoreBackend> {
    let database_name = format!(
        "{}::{}",
        sdk.storage_root().display(),
        namespace.kv_prefix()
    );
    StoreBackend::new(&database_name)
        .await
        .map_err(|_| open_error())
}

/// Clears only the browser application's Store records during unbind.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn clear_browser_store(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<()> {
    open_backend(sdk, namespace)
        .await?
        .clear_all()
        .await
        .map_err(SdkError::from)
}

/// Reports backend initialization failure without a filesystem path.
fn open_error() -> SdkError {
    SdkError::StorageError("could not open application Store".into())
}
