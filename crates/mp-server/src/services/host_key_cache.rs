//! Post-commit eviction of host signing metadata and peer signing material.

use std::{future::Future, sync::Arc, time::Duration};

use mp_infra::cache::{CacheClient, CacheOperationError};

use crate::{
    monitoring::{redis_metrics::CacheOperation, SystemMetrics},
    repository::HostKey,
};

pub(crate) const HOST_KEY_EVICTION_CHANNEL: &str = "mp:hostkey:evict";
const REDIS_TIMEOUT: Duration = Duration::from_millis(500);

/// Drops shared metadata and tells peer processes to evict the same keys.
pub(crate) struct HostKeyCache {
    client: CacheClient,
    metrics: Arc<SystemMetrics>,
}

impl HostKeyCache {
    /// Use the deployment's cache client and bounded cache failure labels.
    pub(crate) fn new(client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        Self { client, metrics }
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
                    "host key cache eviction failed"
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
