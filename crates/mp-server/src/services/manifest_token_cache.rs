//! Shared positive hints for manifest credential bindings.

use std::{future::Future, sync::Arc, time::Duration};

use mp_infra::cache::{CacheClient, CacheOperationError};

use crate::monitoring::{redis_metrics::CacheOperation, SystemMetrics};

#[cfg(feature = "miniapp-distribution")]
use {
    crate::repository::diesel_impl::manifest_token::ManifestTokenBinding,
    chrono::{DateTime, Utc},
};

#[cfg(feature = "miniapp-distribution")]
const CACHE_NAME: &str = "manifest_token";
const REDIS_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(feature = "miniapp-distribution")]
const MAX_TTL_SECS: i64 = 60;

/// Keeps short-lived routing hints in the deployment's Redis keyspace.
#[derive(Clone)]
pub(crate) struct ManifestTokenCache {
    client: CacheClient,
    metrics: Arc<SystemMetrics>,
}

impl ManifestTokenCache {
    /// Uses the shared deployment cache and process metrics.
    pub(crate) fn new(client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        Self { client, metrics }
    }

    /// Returns the raw hint for compare-and-delete when PostgreSQL invalidates it.
    #[cfg(feature = "miniapp-distribution")]
    pub(crate) async fn read(&self, digest: &[u8; 32]) -> Option<Vec<u8>> {
        self.attempt(CacheOperation::Get, async {
            self.client.connect().await?.get(&address(digest)).await
        })
        .await
        .flatten()
    }

    /// Counts a hit only when the database actually confirms the supplied hint.
    #[cfg(feature = "miniapp-distribution")]
    pub(crate) fn record_lookup(&self, confirmed: bool) {
        if confirmed {
            self.metrics.record_redis_cache_hit(CACHE_NAME);
        } else {
            self.metrics.record_redis_cache_miss(CACHE_NAME);
        }
    }

    /// Stores only the confirmed binding for up to one minute or the remaining lifetime.
    #[cfg(feature = "miniapp-distribution")]
    pub(crate) async fn remember(
        &self,
        digest: &[u8; 32],
        binding: &ManifestTokenBinding,
        now: DateTime<Utc>,
    ) {
        let ttl = (binding.expires_at - now)
            .num_seconds()
            .clamp(0, MAX_TTL_SECS) as u64;
        if ttl == 0 {
            return;
        }
        let Ok(value) = serde_json::to_vec(binding) else {
            self.metrics.redis.record_cache_error(CacheOperation::Set);
            return;
        };
        self.attempt(CacheOperation::Set, async {
            self.client
                .connect()
                .await?
                .set(&address(digest), &value, Some(ttl))
                .await
        })
        .await;
    }

    /// Drops the observed stale entry without deleting a concurrent refresh.
    #[cfg(feature = "miniapp-distribution")]
    pub(crate) async fn forget_observed(&self, digest: &[u8; 32], observed: &[u8]) {
        self.attempt(CacheOperation::Delete, async {
            self.client
                .connect()
                .await?
                .delete_if_value(&address(digest), observed)
                .await
        })
        .await;
    }

    /// Attempts exact-key eviction after a committed change.
    pub(crate) async fn evict(&self, digests: &[[u8; 32]]) {
        if digests.is_empty() {
            return;
        }
        self.attempt(CacheOperation::Delete, delete_hints(&self.client, digests))
            .await;
    }

    /// Bounds Redis overhead and leaves PostgreSQL authoritative on cache failure.
    async fn attempt<T>(
        &self,
        operation: CacheOperation,
        future: impl Future<Output = Result<T, CacheOperationError>>,
    ) -> Option<T> {
        match tokio::time::timeout(REDIS_TIMEOUT, future).await {
            Ok(Ok(value)) => Some(value),
            _ => {
                self.metrics.redis.record_cache_error(operation);
                tracing::debug!(
                    operation = operation.label(),
                    "manifest token cache unavailable"
                );
                None
            }
        }
    }
}

/// Deletes only the supplied manifest digests in the client's deployment namespace.
pub(crate) async fn delete_hints(
    client: &CacheClient,
    digests: &[[u8; 32]],
) -> Result<(), CacheOperationError> {
    let mut connection = client.connect().await?;
    for digest in digests {
        connection.delete(&address(digest)).await?;
    }
    Ok(())
}

/// Keys derive from SHA-256 digests of the presented token.
fn address(digest: &[u8; 32]) -> String {
    format!("mp:mt:{}", hex::encode(digest))
}
