//! Explicit platform device revocation under a verified host scope.

use std::sync::Arc;

use uuid::Uuid;

use crate::{
    db::DbPool,
    repository::{
        diesel_impl::device_key::{DeviceKeyRepository, DeviceScope},
        RepositoryError,
    },
    worker::Clock,
};

#[cfg(feature = "redis-cache")]
use crate::{monitoring::SystemMetrics, services::CredentialCacheInvalidator};
#[cfg(feature = "redis-cache")]
use mp_infra::cache::CacheClient;

/// Revokes a device and its dependent credentials for an already authorized caller.
pub struct DeviceRevocationService {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    #[cfg(feature = "redis-cache")]
    cache: Option<CredentialCacheInvalidator>,
}

impl DeviceRevocationService {
    /// Uses the authorization role's pool and the platform clock.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Uses the deployment's namespace for credential invalidation.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.cache = Some(CredentialCacheInvalidator::new(client, metrics));
        self
    }

    /// Commits a scoped revocation and returns whether the device changed state.
    pub async fn revoke(
        &self,
        scope: DeviceScope,
        device_key_id: Uuid,
    ) -> Result<bool, RepositoryError> {
        let pool = self.pool.clone();
        let now = self.clock.now();
        let outcome = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            DeviceKeyRepository::revoke_with_effects(&mut conn, scope, device_key_id, now)
        })
        .await
        .map_err(|_| RepositoryError::Internal("device revocation task failed".into()))??;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.cache {
            cache.evict(&outcome.digests).await;
        }
        Ok(outcome.changed)
    }
}
