//! Loads or initializes the tenant's permanent derivation key.

use std::sync::Arc;

use diesel::sql_types::{Binary, Bool, Nullable, Uuid as SqlUuid};
use diesel::{OptionalExtension, PgConnection, QueryableByName, RunQueryDsl};
use moka::future::Cache;
use mp_observability::types::Secret;
use rand::{rngs::OsRng, RngCore};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    repository::{diesel_impl::TenantTx, RepositoryError},
    security::kms::KmsEnvelope,
};

const CACHED_TENANT_KEYS: u64 = 1024;

/// The tenant key is shared in process and cleared when the last reference is dropped.
pub type TenantDerivationKey = Arc<Secret<Zeroizing<[u8; 32]>>>;

/// Errors returned by the tenant key store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TenantKeyError {
    /// The tenant does not exist.
    #[error("tenant not found")]
    NotFound,
    /// The key cannot be read, wrapped or saved at this time.
    #[error("tenant derivation key unavailable")]
    Unavailable,
}

/// Coordinates durable key initialization and a local cache.
pub struct TenantKeyService {
    pool: DbPool,
    kms: Arc<dyn KmsEnvelope>,
    key_ref: String,
    keys: Cache<Uuid, TenantDerivationKey>,
}

#[derive(QueryableByName)]
struct TenantEnvelope {
    #[diesel(sql_type = Nullable<Binary>)]
    tenant_key_enc: Option<Vec<u8>>,
}

#[derive(QueryableByName)]
struct Initialized {
    #[diesel(sql_type = Bool)]
    written: bool,
}

impl TenantKeyService {
    /// Creates a service with the configured KMS envelope and key reference.
    pub fn new(pool: DbPool, kms: Arc<dyn KmsEnvelope>, key_ref: impl Into<String>) -> Self {
        Self {
            pool,
            kms,
            key_ref: key_ref.into(),
            keys: Cache::new(CACHED_TENANT_KEYS),
        }
    }

    /// Returns the key belonging to a verified tenant.
    pub async fn get_or_init(
        &self,
        tenant_id: Uuid,
    ) -> Result<TenantDerivationKey, TenantKeyError> {
        if tenant_id.is_nil() {
            return Err(TenantKeyError::NotFound);
        }
        self.keys
            .try_get_with(tenant_id, self.load_or_initialize(tenant_id))
            .await
            .map_err(|error| *error)
    }

    /// Reads the current envelope or saves a candidate and reopens the durable winner.
    async fn load_or_initialize(
        &self,
        tenant_id: Uuid,
    ) -> Result<TenantDerivationKey, TenantKeyError> {
        tracing::debug!(%tenant_id, "loading tenant derivation key");
        if let Some(envelope) = self.read_envelope(tenant_id).await? {
            return self.open_key(&envelope).await;
        }

        let mut candidate = Zeroizing::new([0_u8; 32]);
        OsRng
            .try_fill_bytes(candidate.as_mut_slice())
            .map_err(|_| TenantKeyError::Unavailable)?;
        let envelope = self
            .kms
            .wrap(&self.key_ref, candidate.as_slice())
            .await
            .map_err(|_| TenantKeyError::Unavailable)?;
        let saved = self
            .database(tenant_id, "initialize", move |conn| {
                diesel::sql_query("SELECT mp_auth.initialize_tenant_key($1, $2) AS written")
                    .bind::<SqlUuid, _>(tenant_id)
                    .bind::<Binary, _>(envelope)
                    .get_result::<Initialized>(conn)
                    .map(|row| row.written)
                    .map_err(RepositoryError::from)
            })
            .await?;
        tracing::debug!(%tenant_id, saved, "resolved tenant derivation key initialization");
        if saved {
            return Ok(Arc::new(Secret::from(candidate)));
        }
        let envelope = self
            .read_envelope(tenant_id)
            .await?
            .ok_or(TenantKeyError::Unavailable)?;
        self.open_key(&envelope).await
    }

    /// Reads only the authenticated tenant's encrypted key.
    async fn read_envelope(&self, tenant_id: Uuid) -> Result<Option<Vec<u8>>, TenantKeyError> {
        let row = self
            .database(tenant_id, "read", move |conn| {
                Ok(
                    diesel::sql_query("SELECT tenant_key_enc FROM public.tenants WHERE id = $1")
                        .bind::<SqlUuid, _>(tenant_id)
                        .get_result::<TenantEnvelope>(conn)
                        .optional()?,
                )
            })
            .await?;
        Ok(row.ok_or(TenantKeyError::NotFound)?.tenant_key_enc)
    }

    /// Authenticates the KMS envelope and retains the plaintext only in zeroizing memory.
    async fn open_key(&self, envelope: &[u8]) -> Result<TenantDerivationKey, TenantKeyError> {
        let key = self
            .kms
            .unwrap(&self.key_ref, envelope)
            .await
            .map_err(|_| TenantKeyError::Unavailable)?;
        let bytes =
            <[u8; 32]>::try_from(key.as_slice()).map_err(|_| TenantKeyError::Unavailable)?;
        Ok(Arc::new(Secret::from(Zeroizing::new(bytes))))
    }

    /// Runs a key-store query under the existing tenant policy and reports bounded error metadata.
    async fn database<T: Send + 'static>(
        &self,
        tenant_id: Uuid,
        operation: &'static str,
        query: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError> + Send + 'static,
    ) -> Result<T, TenantKeyError> {
        let pool = self.pool.clone();
        let result = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, tenant_id, query)
        })
        .await;
        match result {
            Ok(Ok(value)) => Ok(value),
            _ => {
                tracing::warn!(%tenant_id, operation, "tenant derivation key database operation failed");
                Err(TenantKeyError::Unavailable)
            }
        }
    }
}
