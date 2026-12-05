//! Trusted host port for device-scoped OAuth refresh grants.

use std::{collections::BTreeMap, sync::Arc};

use mp_contract::DistDeviceRegisterRequest;
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

use crate::{app_session::AppSession, MpSdk, SdkError, SdkResult};

/// Key used by native host ports for the device's protected refresh record.
pub const APP_REFRESH_RECORD_KEY: &str = "grants";

/// Storage backed by the host's protected credential store. For each namespace the
/// host must grant one live SDK process exclusive access to the record. Dropping a
/// storage future must not allow its mutation to overtake later operations.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait SecureCredentialStore: Send + Sync {
    /// Reads one opaque SDK record by its namespace.
    async fn get(&self, namespace: &str) -> SdkResult<Option<Zeroizing<Vec<u8>>>>;
    /// Atomically replaces the complete record and returns after it is durable.
    async fn put(&self, namespace: &str, value: &[u8]) -> SdkResult<()>;
    /// Removes a record if present and returns after the deletion is durable.
    async fn delete(&self, namespace: &str) -> SdkResult<()>;
}

pub(crate) struct CredentialVault {
    store: Arc<dyn SecureCredentialStore>,
    namespace: String,
    turn: Mutex<()>,
}

impl CredentialVault {
    /// Partitions the protected record by issuer, host, local profile and device enrollment.
    pub(crate) fn new(
        store: Arc<dyn SecureCredentialStore>,
        host: &str,
        distribution: &url::Url,
        issuer: &url::Url,
        storage_root: &std::path::Path,
        device: Option<&DistDeviceRegisterRequest>,
    ) -> Self {
        let mut hash = Sha256::new();
        let metadata = device.map(|d| [&d.device, &d.platform, &d.public_key]);
        for value in [
            host.as_bytes(),
            distribution.as_str().as_bytes(),
            issuer.as_str().as_bytes(),
            storage_root.as_os_str().as_encoded_bytes(),
        ]
        .into_iter()
        .chain(metadata.into_iter().flatten().map(|entry| entry.as_bytes()))
        {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value);
        }
        Self {
            namespace: format!("app-refresh-v1-{}", hex::encode(hash.finalize())),
            store,
            turn: Mutex::new(()),
        }
    }

    /// Matches the host's provider for idempotent foundation creation.
    pub(crate) fn uses(&self, store: &Arc<dyn SecureCredentialStore>) -> bool {
        Arc::ptr_eq(&self.store, store)
    }

    /// Consumes the exact grant locally before it may be spent at the issuer.
    pub(crate) async fn take(
        &self,
        app: &AppSession,
        scopes: &[String],
    ) -> SdkResult<Option<Zeroizing<String>>> {
        let _turn = self.turn.lock().await;
        let (sdk, user) = app.oauth_context(scopes)?;
        sdk.ensure_open()?;
        let Some(mut record) = self.load().await? else {
            return Ok(None);
        };
        if record.account != user {
            self.store.delete(&self.namespace).await?;
            return Ok(None);
        }
        let Some(tokens) = record.apps.get_mut(app.namespace().app_id()) else {
            return Ok(None);
        };
        let Some(mut token) = tokens.remove(&scopes.join(" ")) else {
            return Ok(None);
        };
        record.apps.retain(|_, tokens| !tokens.is_empty());
        self.save(&record).await?;
        if OpaqueToken::presented_hash(TokenPrefix::RefreshToken, &token.0).is_none() {
            return Err(invalid_record());
        }
        Ok(Some(Zeroizing::new(std::mem::take(&mut token.0))))
    }

    /// Saves a validated replacement only for a still-authorized application generation.
    pub(crate) async fn save_refresh(
        &self,
        app: &AppSession,
        scopes: &[String],
        token: &str,
    ) -> SdkResult<()> {
        let _turn = self.turn.lock().await;
        let (sdk, user) = app.oauth_context(scopes)?;
        sdk.ensure_open()?;
        let mut record = self
            .load()
            .await?
            .filter(|r| r.account == user)
            .unwrap_or(Record {
                account: user,
                apps: BTreeMap::new(),
            });
        record
            .apps
            .entry(app.namespace().app_id().into())
            .or_default()
            .insert(scopes.join(" "), StoredRefresh(token.into()));
        self.save(&record).await
    }

    /// Clears either the entire host's vault or the named application's credentials.
    pub(crate) async fn clear(&self, sdk: &MpSdk, app_id: Option<&str>) -> SdkResult<()> {
        let _turn = self.turn.lock().await;
        sdk.ensure_open()?;
        let Some(app_id) = app_id else {
            return self.store.delete(&self.namespace).await;
        };
        self.clear_app(app_id, None).await
    }

    /// Deletes a revoked grant only from the still-bound account's protected record.
    pub(crate) async fn clear_revoked_app(&self, sdk: &MpSdk, app: &AppSession) -> SdkResult<()> {
        let _turn = self.turn.lock().await;
        let account = app.bound_account(sdk)?;
        self.clear_app(app.namespace().app_id(), Some(&account))
            .await
    }

    /// Rewrites the protected record after removing an application's refresh tokens.
    async fn clear_app(&self, app_id: &str, account: Option<&str>) -> SdkResult<()> {
        if let Some(mut record) = self
            .load()
            .await?
            .filter(|record| account.is_none_or(|account| record.account == account))
        {
            if record.apps.remove(app_id).is_some() {
                self.save(&record).await?;
            }
        }
        Ok(())
    }

    /// Clears a previous account and fences writes until the new binding is published.
    pub(crate) async fn lock_account(
        &self,
        sdk: &MpSdk,
        user: &str,
    ) -> SdkResult<tokio::sync::MutexGuard<'_, ()>> {
        let turn = self.turn.lock().await;
        sdk.ensure_open()?;
        if self
            .load()
            .await?
            .is_some_and(|record| record.account != user)
        {
            self.store.delete(&self.namespace).await?;
        }
        Ok(turn)
    }

    /// Fences a pending durable write before the foundation can release the profile.
    pub(crate) async fn lock_for_shutdown(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    /// Loads protected bytes only after a validated, account-scoped operation.
    async fn load(&self) -> SdkResult<Option<Record>> {
        self.store
            .get(&self.namespace)
            .await?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| invalid_record()))
            .transpose()
    }

    /// Removes an empty record and otherwise atomically writes the new protected state.
    async fn save(&self, record: &Record) -> SdkResult<()> {
        if record.apps.is_empty() {
            return self.store.delete(&self.namespace).await;
        }
        let bytes = Zeroizing::new(serde_json::to_vec(record).map_err(|_| invalid_record())?);
        self.store.put(&self.namespace, &bytes).await
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    account: String,
    apps: BTreeMap<String, BTreeMap<String, StoredRefresh>>,
}

/// Erases a deserialized refresh value when removed, replaced or dropped.
#[derive(Deserialize, Serialize, Zeroize, zeroize::ZeroizeOnDrop)]
#[serde(transparent)]
struct StoredRefresh(String);

fn invalid_record() -> SdkError {
    SdkError::StorageError("invalid SDK refresh credential record".into())
}
