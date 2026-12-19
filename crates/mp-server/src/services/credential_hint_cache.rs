//! Short-lived positive hints for credentials that PostgreSQL revalidates.

use std::{future::Future, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use futures_util::{stream, TryStreamExt};
use mp_infra::cache::{CacheClient, CacheOperationError};
use serde::Serialize;

use crate::{
    monitoring::{redis_metrics::CacheOperation, SystemMetrics},
    repository::diesel_impl::revocation::RevokedCredentialDigests,
};

const REDIS_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_TTL_SECS: i64 = 60;
const DELETE_CONCURRENCY: usize = 32;

/// Deletes affected credential hints after a service commits their revocation.
pub struct CredentialCacheInvalidator {
    manifests: CredentialHintCache,
    device_sessions: CredentialHintCache,
    access_tokens: CredentialHintCache,
}

impl CredentialCacheInvalidator {
    /// Uses the deployment's shared Redis namespace independently of the metrics HTTP endpoint.
    pub fn new(client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        Self {
            manifests: CredentialHintCache::new(
                CredentialHintKind::ManifestToken,
                client.clone(),
                metrics.clone(),
            ),
            device_sessions: CredentialHintCache::new(
                CredentialHintKind::DeviceSession,
                client.clone(),
                metrics.clone(),
            ),
            access_tokens: CredentialHintCache::new(
                CredentialHintKind::AccessToken,
                client,
                metrics,
            ),
        }
    }

    /// Shares the bearer hint namespace with the read path.
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub(crate) fn access_tokens(&self) -> &CredentialHintCache {
        &self.access_tokens
    }

    /// Shares the device-session hint cache with the verifier.
    pub(crate) fn device_sessions(&self) -> &CredentialHintCache {
        &self.device_sessions
    }

    /// Waits for exact-key invalidation of the credentials affected by the transaction.
    pub(crate) async fn evict(&self, revoked: &RevokedCredentialDigests) {
        tokio::join!(
            self.manifests.evict(&revoked.manifests),
            self.device_sessions.evict(&revoked.device_sessions),
            self.access_tokens.evict(&revoked.access_tokens),
        );
    }
}

/// Distinct cache keys and metric names for each credential format.
#[derive(Clone, Copy)]
pub(crate) enum CredentialHintKind {
    ManifestToken,
    DeviceSession,
    AccessToken,
}

impl CredentialHintKind {
    /// Returns the stable cache type used by metrics.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ManifestToken => "manifest_token",
            Self::DeviceSession => "device_session",
            Self::AccessToken => "access_token",
        }
    }

    /// Uses the credential digest as the only per-credential part of the key.
    fn address(self, digest: &[u8; 32]) -> String {
        let prefix = match self {
            Self::ManifestToken => "mp:mt",
            Self::DeviceSession => "mp:dv",
            Self::AccessToken => "mp:at",
        };
        format!("{prefix}:{}", hex::encode(digest))
    }
}

/// Keeps short-lived bindings in the deployment's Redis keyspace.
#[derive(Clone)]
pub(crate) struct CredentialHintCache {
    kind: CredentialHintKind,
    client: CacheClient,
    metrics: Arc<SystemMetrics>,
}

impl CredentialHintCache {
    /// Uses the shared deployment cache and process metrics.
    pub(crate) fn new(
        kind: CredentialHintKind,
        client: CacheClient,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            kind,
            client,
            metrics,
        }
    }

    /// Returns the raw hint for compare-and-delete when PostgreSQL invalidates it.
    pub(crate) async fn read(&self, digest: &[u8; 32]) -> Option<Vec<u8>> {
        self.attempt(CacheOperation::Get, async {
            self.client
                .connect()
                .await?
                .get(&self.kind.address(digest))
                .await
        })
        .await
        .flatten()
    }

    /// Counts a hit only when the database actually confirms the supplied hint.
    pub(crate) fn record_lookup(&self, confirmed: bool) {
        if confirmed {
            self.metrics.record_redis_cache_hit(self.kind.name());
        } else {
            self.metrics.record_redis_cache_miss(self.kind.name());
        }
    }

    /// Stores only the confirmed binding for up to one minute or the remaining lifetime.
    pub(crate) async fn remember(
        &self,
        digest: &[u8; 32],
        binding: &impl Serialize,
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) {
        let ttl = (expires_at - now).num_seconds().clamp(0, MAX_TTL_SECS) as u64;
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
                .set(&self.kind.address(digest), &value, Some(ttl))
                .await
        })
        .await;
    }

    /// Drops the observed stale entry without deleting a concurrent refresh.
    pub(crate) async fn forget_observed(&self, digest: &[u8; 32], observed: &[u8]) {
        self.attempt(CacheOperation::Delete, async {
            self.client
                .connect()
                .await?
                .delete_if_value(&self.kind.address(digest), observed)
                .await
        })
        .await;
    }

    /// Attempts exact-key eviction after a committed change.
    pub(crate) async fn evict(&self, digests: &[[u8; 32]]) {
        if digests.is_empty() {
            return;
        }
        self.attempt(
            CacheOperation::Delete,
            delete_hints(&self.client, self.kind, digests),
        )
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
                    kind = self.kind.name(),
                    operation = operation.label(),
                    "credential hint cache unavailable"
                );
                None
            }
        }
    }
}

/// Overlaps individual scoped deletes so a batch can span Redis Cluster slots.
pub(crate) async fn delete_hints(
    client: &CacheClient,
    kind: CredentialHintKind,
    digests: &[[u8; 32]],
) -> Result<(), CacheOperationError> {
    let connection = client.connect().await?;
    stream::iter(digests.iter().map(Ok::<_, CacheOperationError>))
        .try_for_each_concurrent(DELETE_CONCURRENCY, |digest| {
            let mut connection = connection.clone();
            async move { connection.delete(&kind.address(digest)).await }
        })
        .await
}
