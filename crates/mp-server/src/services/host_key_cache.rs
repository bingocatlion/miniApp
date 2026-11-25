//! Shared host signing metadata and post-commit invalidation notices.

use std::{future::Future, sync::Arc, time::Duration};

use mp_infra::cache::{CacheClient, CacheOperationError, CacheSubscription};

use crate::{
    monitoring::{redis_metrics::CacheOperation, SystemMetrics},
    repository::{HostKey, HostSigningKey, HostSigningMetadata},
};

pub(crate) const HOST_KEY_EVICTION_CHANNEL: &str = "mp:hostkey:evict";
const REDIS_TIMEOUT: Duration = Duration::from_millis(500);
const METADATA_TTL_SECS: u64 = 60;

/// Reads shared metadata and tells peer processes when to evict signing material.
#[derive(Clone)]
pub(crate) struct HostKeyCache {
    client: CacheClient,
    metrics: Arc<SystemMetrics>,
}

impl HostKeyCache {
    /// Use the deployment's cache client and bounded cache failure labels.
    pub(crate) fn new(client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        Self { client, metrics }
    }

    /// Read a lookup hint. Redis and decoding failures leave PostgreSQL in charge.
    pub(crate) async fn lookup(&self, host_key: &str) -> Option<HostSigningMetadata> {
        let mut connection = self
            .attempt(CacheOperation::Get, self.client.connect())
            .await?;
        let value = self
            .attempt(
                CacheOperation::Get,
                connection.get::<Option<Vec<u8>>>(&metadata_key(host_key)),
            )
            .await
            .flatten()?;
        match serde_json::from_slice(&value) {
            Ok(metadata) => Some(metadata),
            Err(_) => {
                self.metrics.redis.record_cache_error(CacheOperation::Get);
                tracing::debug!("host signing metadata could not be decoded");
                None
            }
        }
    }

    /// Keep only confirmed metadata for one minute in the current namespace.
    pub(crate) async fn remember(&self, live: &HostSigningKey) {
        let Ok(metadata) = serde_json::to_vec(&HostSigningMetadata::from(live)) else {
            self.metrics.redis.record_cache_error(CacheOperation::Set);
            return;
        };
        let Some(mut connection) = self
            .attempt(CacheOperation::Set, self.client.connect())
            .await
        else {
            return;
        };
        self.attempt(
            CacheOperation::Set,
            connection.set(
                &metadata_key(&live.key.host_key),
                &metadata,
                Some(METADATA_TTL_SECS),
            ),
        )
        .await;
    }

    /// Subscribe to invalidations from services that commit key transitions.
    pub(crate) async fn subscribe(&self) -> Result<CacheSubscription, CacheOperationError> {
        self.client.subscribe(HOST_KEY_EVICTION_CHANNEL).await
    }

    /// Reserve a verified signature once. A Redis failure preserves the verified request.
    pub(crate) async fn is_replay(&self, signature: &str, ttl_secs: u64) -> bool {
        let reserved = if let Some(mut connection) = self
            .attempt(CacheOperation::Set, self.client.connect())
            .await
        {
            let address = format!("mp:hostsig:{signature}");
            self.attempt(
                CacheOperation::Set,
                connection.set_if_absent(&address, b"1", Some(ttl_secs)),
            )
            .await
        } else {
            None
        };
        match reserved {
            Some(first) => !first,
            None => {
                self.metrics.record_host_sig_replay_skipped();
                false
            }
        }
    }

    /// Delete shared metadata and publish only the key UUID after a committed change.
    pub(crate) async fn evict(&self, keys: &[HostKey]) {
        if keys.is_empty() {
            return;
        }
        let Some(mut connection) = self
            .attempt(CacheOperation::Delete, self.client.connect())
            .await
        else {
            return;
        };
        for key in keys {
            self.attempt(
                CacheOperation::Delete,
                connection.delete(&metadata_key(&key.host_key)),
            )
            .await;
            let id = key.id.as_hyphenated().to_string();
            self.attempt(
                CacheOperation::Publish,
                connection.publish(HOST_KEY_EVICTION_CHANNEL, id.as_bytes()),
            )
            .await;
        }
    }

    /// Bound each Redis call and retain the committed database outcome if propagation fails.
    async fn attempt<T>(
        &self,
        operation: CacheOperation,
        future: impl Future<Output = Result<T, CacheOperationError>>,
    ) -> Option<T> {
        match tokio::time::timeout(REDIS_TIMEOUT, future).await {
            Ok(Ok(value)) => Some(value),
            outcome => {
                self.metrics.redis.record_cache_error(operation);
                tracing::warn!(
                    operation = operation.label(),
                    timed_out = outcome.is_err(),
                    "host key cache operation failed"
                );
                None
            }
        }
    }
}

/// Logical metadata address, scoped by the Redis client to the deployment.
pub(crate) fn metadata_key(host_key: &str) -> String {
    format!("mp:hostkey:{host_key}")
}
