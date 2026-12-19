//! Terminal-user state transitions and post-commit credential effects.

use std::sync::Arc;

use uuid::Uuid;

use crate::{
    db::DbPool,
    repository::{
        diesel_impl::terminal_user::{TerminalUserRepository, TerminalUserState},
        RepositoryError,
    },
    worker::Clock,
};

#[cfg(feature = "redis-cache")]
use crate::{monitoring::SystemMetrics, services::CredentialCacheInvalidator};
#[cfg(feature = "redis-cache")]
use mp_infra::cache::CacheClient;

/// Applies an authorized terminal-user state change with its credential revocation.
pub struct TerminalUserService {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    #[cfg(feature = "redis-cache")]
    cache: Option<CredentialCacheInvalidator>,
}

impl TerminalUserService {
    /// Uses a pool authorized for the tenant's terminal-user updates.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Binds revocations to the namespace shared by the deployment's credential verifiers.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.cache = Some(CredentialCacheInvalidator::new(client, metrics));
        self
    }

    /// Commits the already authorized state transition and evicts its affected credential hints.
    pub async fn transition(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        target: TerminalUserState,
    ) -> Result<bool, RepositoryError> {
        let pool = self.pool.clone();
        let now = self.clock.now();
        let (changed, _revoked) = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TerminalUserRepository::transition_with_effects(
                &mut conn, tenant_id, user_id, target, now,
            )
        })
        .await
        .map_err(|_| RepositoryError::Internal("terminal user transition task failed".into()))??;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.cache {
            cache.evict(&_revoked).await;
        }
        Ok(changed)
    }
}
