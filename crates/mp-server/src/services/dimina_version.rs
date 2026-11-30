//! Last reported Dimina versions used for distribution release eligibility.

use std::time::Duration;

use mp_infra::cache::{CacheClient, CacheOperationError};
use mp_miniapp::distribution::DiminaVersion;
use uuid::Uuid;

const CACHE_TIMEOUT: Duration = Duration::from_millis(500);
const VERSION_TTL_SECONDS: u64 = 30 * 24 * 60 * 60;

/// Failure reading or writing the device version cache.
#[derive(Debug, thiserror::Error)]
pub enum DiminaVersionCacheError {
    #[error("Dimina version cache timed out")]
    Timeout,
    #[error(transparent)]
    Redis(#[from] CacheOperationError),
}

/// Reads and records the version reported for an authenticated device.
pub struct DiminaVersionCache {
    redis: CacheClient,
}

impl DiminaVersionCache {
    /// Uses the same deployment cache and keyspace as the manifest.
    pub fn new(redis: CacheClient) -> Self {
        Self { redis }
    }

    /// Remembers a validated version for a device already checked by the caller.
    pub async fn record(
        &self,
        device_key_id: Uuid,
        version: &DiminaVersion,
    ) -> Result<(), DiminaVersionCacheError> {
        let key = device_version_key(device_key_id);
        let value = version.to_string();
        tokio::time::timeout(CACHE_TIMEOUT, async {
            self.redis
                .connect()
                .await?
                .set(&key, value.as_bytes(), Some(VERSION_TTL_SECONDS))
                .await
        })
        .await
        .map_err(|_| DiminaVersionCacheError::Timeout)??;
        tracing::debug!(
            ttl_seconds = VERSION_TTL_SECONDS,
            "device runtime version recorded"
        );
        Ok(())
    }

    /// Reads a reported runtime version in the same deployment.
    pub async fn read(
        &self,
        device_key_id: Uuid,
    ) -> Result<Option<DiminaVersion>, DiminaVersionCacheError> {
        let key = device_version_key(device_key_id);
        let value = tokio::time::timeout(CACHE_TIMEOUT, async {
            self.redis
                .connect()
                .await?
                .get::<Option<String>>(&key)
                .await
        })
        .await
        .map_err(|_| DiminaVersionCacheError::Timeout)??;
        let version = value.and_then(|value| value.parse().ok());
        tracing::debug!(found = version.is_some(), "device runtime version read");
        Ok(version)
    }
}

/// Returns the logical Redis key shared by launch and manifest lookups.
fn device_version_key(device_key_id: Uuid) -> String {
    format!("mp:dimina:{device_key_id}")
}
