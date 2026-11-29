//! Persistent Store operations owned by the application binding.

#[cfg(not(target_arch = "wasm32"))]
use crate::storage::RusqliteSdkStorage as StoreBackend;
use crate::{app_kv::AppKv, app_session::AppSession, AppNamespace, MpSdk, SdkError, SdkResult};
#[cfg(target_arch = "wasm32")]
use crate::{storage::IndexedDbSdkStorage as StoreBackend, SdkStorage};

pub(crate) type StoreSlot = tokio::sync::OnceCell<StoreBackend>;

/// KV facade authorized for one application and one launch ticket.
#[derive(Clone)]
pub struct StoreClient {
    session: AppSession,
}

enum Command {
    Read,
    Write {
        value: Vec<u8>,
        ttl_secs: Option<u64>,
    },
    Delete,
}

impl StoreClient {
    /// Retains the app's authority without extending the lifetime of the SDK.
    pub(crate) fn new(session: AppSession) -> Self {
        Self { session }
    }

    /// Retrieves an unexpired value for this application.
    pub async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>> {
        self.execute(key, Command::Read).await
    }

    /// Persists a value for this application with an optional TTL in seconds.
    pub async fn set(&self, key: &str, value: Vec<u8>, ttl_secs: Option<u64>) -> SdkResult<()> {
        self.execute(key, Command::Write { value, ttl_secs })
            .await
            .map(|_| ())
    }

    /// Removes a value from this application's storage.
    pub async fn delete(&self, key: &str) -> SdkResult<()> {
        self.execute(key, Command::Delete).await.map(|_| ())
    }

    /// Lets accepted storage work finish before unbind may clear the app.
    async fn execute(&self, key: &str, command: Command) -> SdkResult<Option<Vec<u8>>> {
        let sdk = self.session.require_capability("store")?;
        let session = self.session.clone();
        let key = key.to_owned();
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = sdk.runtime().clone();
        let operation = async move {
            let _turn = sdk.bindings.device_gate().lock_owned().await;
            session.require_capability("store")?;
            let slot = sdk.bindings.store_slot(&session)?;
            let namespace = session.namespace();
            let storage = slot
                .get_or_try_init(|| open_backend(&sdk, namespace))
                .await?;
            session.require_capability("store")?;
            tracing::debug!(
                app_id = namespace.app_id(),
                "executing application Store operation"
            );
            let kv = AppKv::from_backend(storage, namespace);
            match command {
                Command::Read => kv.get(&key).await,
                Command::Write { value, ttl_secs } => {
                    if let Some(ttl) = ttl_secs {
                        kv.set_with_ttl(&key, &value, ttl).await?;
                    } else {
                        kv.set(&key, &value).await?;
                    }
                    Ok(None)
                }
                Command::Delete => {
                    kv.delete(&key).await?;
                    Ok(None)
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        return runtime
            .spawn(operation)
            .await
            .map_err(|_| SdkError::NotInitialized)?;
        #[cfg(target_arch = "wasm32")]
        {
            let (complete, result) = tokio::sync::oneshot::channel();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = complete.send(operation.await);
            });
            result.await.map_err(|_| SdkError::NotInitialized)?
        }
    }
}

/// Opens a SQLite database inside the canonical instance and application directory.
#[cfg(not(target_arch = "wasm32"))]
async fn open_backend(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<StoreBackend> {
    let root = sdk.storage_root().to_owned();
    let namespace = namespace.clone();
    sdk.runtime()
        .spawn_blocking(move || {
            let path = namespace
                .prepare_database_path(&root, "app-kv.sqlite3")
                .map_err(|_| open_error())?;
            StoreBackend::open_with_app_id(path, 0).map_err(|_| open_error())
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
