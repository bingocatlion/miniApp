//! Runs platform credential IO off the host UI thread.

use std::sync::Arc;

use mp_sdk_core::{
    credential_store::{SecureCredentialStore, APP_REFRESH_RECORD_KEY},
    SdkError, SdkResult,
};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use crate::error::FfiResult;

/// Protected store for the SDK's device-scoped application refresh record.
pub trait PlatformSecureCredentialStore: Send + Sync {
    /// Returns a copy of the record, or None for an absent entry.
    fn read_credential(&self, namespace: String) -> FfiResult<Option<Vec<u8>>>;

    /// Replaces the record atomically and returns when it is committed.
    fn write_credential(&self, namespace: String, value: Vec<u8>) -> FfiResult<()>;

    /// Removes the record, succeeding if it was already absent.
    fn delete_credential(&self, namespace: String) -> FfiResult<()>;
}

/// Trusted host storage keyed by an opaque SDK namespace and a record name.
pub trait SecureStorage: Send + Sync {
    /// Loads a copy of the record, returning None for a missing key.
    fn get(&self, namespace: String, key: String) -> FfiResult<Option<Vec<u8>>>;

    /// Atomically replaces a value and returns after the replacement is committed.
    fn put(&self, namespace: String, key: String, value: Vec<u8>) -> FfiResult<()>;

    /// Removes a value and succeeds when the record was already absent.
    fn delete(&self, namespace: String, key: String) -> FfiResult<()>;
}

pub(super) struct KeyedRefreshStore(pub(super) Arc<dyn SecureStorage>);

impl PlatformSecureCredentialStore for KeyedRefreshStore {
    /// Loads the refresh record under the same key used by the shared C ABI.
    fn read_credential(&self, namespace: String) -> FfiResult<Option<Vec<u8>>> {
        self.0.get(namespace, APP_REFRESH_RECORD_KEY.into())
    }

    /// Stores the SDK's complete serialized refresh record under its reserved key.
    fn write_credential(&self, namespace: String, value: Vec<u8>) -> FfiResult<()> {
        self.0.put(namespace, APP_REFRESH_RECORD_KEY.into(), value)
    }

    /// Clears the refresh slot while preserving other host records.
    fn delete_credential(&self, namespace: String) -> FfiResult<()> {
        self.0.delete(namespace, APP_REFRESH_RECORD_KEY.into())
    }
}

pub(super) struct NativeCredentialStore {
    callback: Arc<dyn PlatformSecureCredentialStore>,
    turn: Arc<Mutex<()>>,
}

impl NativeCredentialStore {
    /// Retains the platform port without loading data during SDK initialization.
    pub(super) fn new(callback: Arc<dyn PlatformSecureCredentialStore>) -> Self {
        Self {
            callback,
            turn: Arc::new(Mutex::new(())),
        }
    }

    /// Preserves callback order even when the SDK cancels the waiting operation.
    async fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&dyn PlatformSecureCredentialStore) -> FfiResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let turn = self.turn.clone().lock_owned().await;
        let callback = self.callback.clone();
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            operation(callback.as_ref()).map_err(|_| storage_error())
        })
        .await
        .map_err(|_| storage_error())?
    }
}

#[async_trait::async_trait]
impl SecureCredentialStore for NativeCredentialStore {
    /// Loads opaque bytes into zeroizing SDK memory.
    async fn get(&self, namespace: &str) -> SdkResult<Option<Zeroizing<Vec<u8>>>> {
        let namespace = namespace.to_owned();
        self.call(move |port| {
            port.read_credential(namespace)
                .map(|bytes| bytes.map(Zeroizing::new))
        })
        .await
    }

    /// Saves the opaque application grants through the host's protected storage.
    async fn put(&self, namespace: &str, value: &[u8]) -> SdkResult<()> {
        let namespace = namespace.to_owned();
        let mut bytes = Zeroizing::new(value.to_vec());
        self.call(move |port| port.write_credential(namespace, std::mem::take(&mut *bytes)))
            .await
    }

    /// Removes the device's application grants through the host backend.
    async fn delete(&self, namespace: &str) -> SdkResult<()> {
        let namespace = namespace.to_owned();
        self.call(move |port| port.delete_credential(namespace))
            .await
    }
}

/// Reports provider failures without including a namespace or credential in the error.
fn storage_error() -> SdkError {
    SdkError::StorageError("native secure credential store unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct KeyedStore(std::sync::Mutex<Option<Vec<u8>>>);

    impl SecureStorage for KeyedStore {
        /// Returns the fixture's raw bytes for the shared refresh slot.
        fn get(&self, namespace: String, key: String) -> FfiResult<Option<Vec<u8>>> {
            assert_eq!(
                (namespace.as_str(), key.as_str()),
                ("device-vault", "grants")
            );
            Ok(self.0.lock().unwrap().clone())
        }

        /// Saves a complete opaque record under the shared refresh slot.
        fn put(&self, namespace: String, key: String, value: Vec<u8>) -> FfiResult<()> {
            assert_eq!(
                (namespace.as_str(), key.as_str()),
                ("device-vault", "grants")
            );
            *self.0.lock().unwrap() = Some(value);
            Ok(())
        }

        /// Clears the record under the shared refresh slot.
        fn delete(&self, namespace: String, key: String) -> FfiResult<()> {
            assert_eq!(
                (namespace.as_str(), key.as_str()),
                ("device-vault", "grants")
            );
            self.0.lock().unwrap().take();
            Ok(())
        }
    }

    /// All three operations preserve the key and binary data across the callback.
    #[tokio::test]
    async fn should_preserve_key_and_binary_value_on_the_native_refresh_port() {
        let backend = Arc::new(KeyedStore::default());
        let store = NativeCredentialStore::new(Arc::new(KeyedRefreshStore(backend)));
        let record = [0, 0xff, 0x80];
        assert!(store.get("device-vault").await.unwrap().is_none());
        store.put("device-vault", &record).await.unwrap();
        assert_eq!(
            &**store.get("device-vault").await.unwrap().as_ref().unwrap(),
            &record
        );
        store.delete("device-vault").await.unwrap();
        assert!(store.get("device-vault").await.unwrap().is_none());
    }
}
