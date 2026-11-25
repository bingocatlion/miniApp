//! Fenced expiration of host keys past their rotation grace period.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::json;

#[cfg(feature = "redis-cache")]
use mp_infra::cache::CacheClient;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditLogManager},
    repository::diesel_impl::{host_app::expire_rotating_keys, TenantTx},
    worker::{Clock, Worker, WorkerCtx, WorkerError},
};

#[cfg(feature = "redis-cache")]
use crate::{monitoring::SystemMetrics, services::host_key_cache::HostKeyCache};

pub(crate) const LEASE_NAME: &str = "host_key_expirer";

// Eviction uses at most two Redis operations per key. Keep a full batch within the drain window.
const BATCH_LIMIT: u16 = 16;

/// Expires rotating host credentials and audits the state transitions.
pub struct HostKeyExpirer {
    clock: Arc<dyn Clock>,
    audit: Arc<AuditLogManager>,
    #[cfg(feature = "redis-cache")]
    cache: Option<HostKeyCache>,
}

impl HostKeyExpirer {
    /// Bind the worker clock and transactional audit manager.
    pub fn new(clock: Arc<dyn Clock>, audit: Arc<AuditLogManager>) -> Self {
        Self {
            clock,
            audit,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Publish committed expirations in the same cache namespace as explicit revocations.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.cache = Some(HostKeyCache::new(client, metrics));
        self
    }
}

#[async_trait]
impl Worker for HostKeyExpirer {
    /// Return the worker's registered lease name.
    fn name(&self) -> &'static str {
        LEASE_NAME
    }

    /// Use the identity domain's restricted cross-tenant worker role.
    fn domain(&self) -> &'static str {
        "identity"
    }

    /// Poll for newly expired grace periods each minute.
    fn interval(&self) -> Duration {
        Duration::from_secs(60)
    }

    /// Bound lease hold time and cache eviction time for this tick.
    fn batch_limit(&self) -> usize {
        usize::from(BATCH_LIMIT)
    }

    /// Revoke one due batch and record an audit per key before committing.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let now = self.clock.now();
        let audit = self.audit.clone();
        tracing::debug!(worker = LEASE_NAME, cutoff = %now, batch_limit = BATCH_LIMIT, "host key expiry batch started");
        let keys = ctx
            .tx_blocking(move |conn| {
                let expired = expire_rotating_keys(conn, now, i64::from(BATCH_LIMIT))?;
                for row in &expired {
                    TenantTx::run_outbox(conn, row.tenant_id, |tx| {
                        audit.write_in(
                            tx,
                            AuditEntry {
                                surface: "worker".into(),
                                actor_kind: "system".into(),
                                actor_id: LEASE_NAME.into(),
                                action: "host_key.revoke".into(),
                                resource_ref: format!("host_key:{}", row.key.id),
                                created_at: now,
                                details: AuditDetails::State {
                                    before: json!({"from": "rotating"}),
                                    after: json!({"to": "revoked", "reason": "grace_expired"}),
                                },
                            },
                        )
                    })?;
                }
                Ok(expired.into_iter().map(|row| row.key).collect::<Vec<_>>())
            })
            .await?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.cache {
            cache.evict(&keys).await;
        }
        tracing::debug!(
            worker = LEASE_NAME,
            expired = keys.len(),
            "host key expiry batch committed"
        );
        Ok(keys.len())
    }
}
