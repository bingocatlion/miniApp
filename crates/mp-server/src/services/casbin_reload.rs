//! Reconciles each replica's Casbin enforcer with committed PostgreSQL policies.

use std::{future, sync::Arc, time::Duration};

use casbin::{CoreApi, DefaultModel, Enforcer};
use mp_infra::cache::{CacheClient, CacheSubscription};
use tokio::{
    sync::RwLock,
    time::{self, Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    db::DbPool,
    repository::{
        diesel_impl::{DieselCasbinRepository, PolicyFingerprint},
        DelegatingCasbinRepository,
    },
};

use super::casbin_adapter::DatabaseAdapter;

/// Redis invalidation address within the configured deployment keyspace.
pub const CHANNEL: &str = "mp:casbin:reload";
const TICK: Duration = Duration::from_secs(1);
const RECONNECT: Duration = Duration::from_secs(3);
const OFFLINE_POLL: Duration = Duration::from_secs(25);
const REDIS_TIMEOUT: Duration = Duration::from_millis(500);

/// Process-local policy synchronizer shared by the receiver and the database checks.
pub struct CasbinReload {
    pool: DbPool,
    model: DefaultModel,
    enforcer: Arc<RwLock<Enforcer>>,
    repository: Arc<DelegatingCasbinRepository>,
    cache: Option<CacheClient>,
    applied: Option<PolicyFingerprint>,
}

impl CasbinReload {
    /// Keeps the original model and adapter so a fresh graph can be loaded atomically.
    pub fn new(
        pool: DbPool,
        model: DefaultModel,
        enforcer: Arc<RwLock<Enforcer>>,
        repository: Arc<DelegatingCasbinRepository>,
        cache: Option<CacheClient>,
    ) -> Self {
        Self {
            pool,
            model,
            enforcer,
            repository,
            cache,
            applied: None,
        }
    }

    /// Runs until server shutdown, cancelling any outstanding subscription.
    pub async fn run(mut self, cancel: CancellationToken) {
        tokio::select! {
            _ = cancel.cancelled() => {},
            _ = self.watch() => {},
        }
    }

    /// Bridges committed revisions to Redis when connected and polls authoritative state offline.
    async fn watch(&mut self) {
        let mut tick = time::interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut subscription = None;
        let mut retry_at = Instant::now();
        let mut scan_at = Instant::now();
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if subscription.is_none() && Instant::now() >= retry_at {
                        subscription = self.subscribe().await;
                        retry_at = Instant::now() + RECONNECT;
                    }
                    let offline = subscription.is_none();
                    if !offline || Instant::now() >= scan_at {
                        if offline {
                            scan_at = Instant::now() + OFFLINE_POLL;
                        }
                        let initialized = self.applied.is_some();
                        if self.reload_changed(offline).await && !offline && initialized {
                            self.publish().await;
                        }
                    }
                }
                notified = next_notification(&mut subscription) => {
                    if notified {
                        self.reload_changed(false).await;
                    } else {
                        subscription = None;
                        retry_at = Instant::now() + RECONNECT;
                        scan_at = Instant::now();
                    }
                }
            }
        }
    }

    /// Opens the namespaced subscription within the cache deadline.
    async fn subscribe(&self) -> Option<CacheSubscription> {
        let cache = self.cache.as_ref()?;
        match time::timeout(REDIS_TIMEOUT, cache.subscribe(CHANNEL)).await {
            Ok(Ok(subscription)) => Some(subscription),
            _ => None,
        }
    }

    /// Publishes an invalidation hint without making Redis the authority.
    async fn publish(&self) {
        let Some(cache) = &self.cache else { return };
        if !matches!(
            time::timeout(REDIS_TIMEOUT, async {
                cache.connect().await?.publish(CHANNEL, b"changed").await
            })
            .await,
            Ok(Ok(()))
        ) {
            tracing::debug!("Casbin Redis invalidation unavailable");
        }
    }

    /// Reads the revision before loading so a concurrent commit remains visible on the next check.
    async fn reload_changed(&mut self, scan: bool) -> bool {
        let current =
            match DieselCasbinRepository::policy_fingerprint(self.pool.clone(), scan).await {
                Ok(current) => current,
                Err(error) => {
                    tracing::warn!(%error, "Casbin policy fingerprint unavailable");
                    return false;
                }
            };
        if let Some(applied) = self.applied {
            let same_rows = current.count.is_none()
                || applied.count.is_none()
                || (current.count, current.max_id) == (applied.count, applied.max_id);
            if current.revision == applied.revision && same_rows {
                if scan {
                    self.applied = Some(current);
                }
                return false;
            }
        }
        let mut live = self.enforcer.write().await;
        let adapter = DatabaseAdapter::new(self.repository.clone());
        match Enforcer::new(self.model.clone(), adapter).await {
            Ok(replacement) => {
                *live = replacement;
                self.applied = Some(current);
                tracing::debug!(
                    revision = current.revision,
                    scan,
                    "Casbin policies reloaded"
                );
                true
            }
            Err(error) => {
                tracing::warn!(%error, "Casbin policy reload failed");
                false
            }
        }
    }
}

/// Treats every Redis message as a hint to check PostgreSQL.
async fn next_notification(subscription: &mut Option<CacheSubscription>) -> bool {
    match subscription {
        Some(subscription) => matches!(subscription.next_payload().await, Ok(Some(_))),
        None => future::pending().await,
    }
}
