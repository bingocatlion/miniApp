//! Runs platform credential IO off the host UI thread.

use std::sync::Arc;

use mp_sdk_core::{credential_store::SecureCredentialStore, SdkError, SdkResult};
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
