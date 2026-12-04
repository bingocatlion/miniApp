//! Shared release snapshot reader for manifests and launch checks.

use std::{future::Future, sync::Arc, time::Duration};

use moka::{
    future::Cache,
    ops::compute::{CompResult, Op},
};
use uuid::Uuid;

#[cfg(feature = "redis-cache")]
use mp_infra::cache::{CacheClient, CacheOperationError, CacheSubscription};
#[cfg(feature = "redis-cache")]
use serde::{Deserialize, Serialize};

#[cfg(feature = "redis-cache")]
use crate::{
    cache::TenantCache,
    monitoring::{redis_metrics::CacheOperation, SystemMetrics},
    repository::diesel_impl::release_snapshot::tenant_snapshot_keys,
};

use crate::{
    db::DbPool,
    middleware::TenantContext,
    repository::{
        diesel_impl::release_snapshot::{
            load_release_snapshot, resolve_manifest_app, ReleaseSnapshot,
        },
        RepositoryError,
    },
};

type Snapshot = Option<Arc<ReleaseSnapshot>>;
type SnapshotKey = (Uuid, Uuid);
type LocalSnapshots = Cache<SnapshotKey, Snapshot>;

const LOCAL_CAPACITY: u64 = 100_000;
const LOCAL_TTL: Duration = Duration::from_secs(10);
#[cfg(feature = "redis-cache")]
const REDIS_TTL_SECONDS: u64 = 300;
#[cfg(feature = "redis-cache")]
const REDIS_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(feature = "redis-cache")]
const INVALIDATION_CHANNEL: &str = "mp:manifest:inval";

/// Reads release snapshots through tenant-scoped caches and PostgreSQL.
#[derive(Clone)]
pub struct SnapshotReader {
    pool: DbPool,
    local: LocalSnapshots,
    #[cfg(feature = "redis-cache")]
    redis: Option<SharedCache>,
}

#[cfg(feature = "redis-cache")]
#[derive(Clone)]
struct SharedCache {
    client: CacheClient,
    metrics: Arc<SystemMetrics>,
}

/// Receives shared invalidations and applies them to one reader's local cache.
#[cfg(feature = "redis-cache")]
pub struct SnapshotInvalidations {
    subscription: CacheSubscription,
    local: LocalSnapshots,
}

#[cfg(feature = "redis-cache")]
#[derive(Deserialize, Serialize)]
struct Invalidation {
    tenant: Uuid,
    miniapp_id: Uuid,
}

#[cfg(feature = "redis-cache")]
impl SnapshotInvalidations {
    /// Apply the next notification, returning false after the subscription closes.
    pub async fn apply_next(&mut self) -> Result<bool, CacheOperationError> {
        let Some(payload) = self.subscription.next_payload().await? else {
            return Ok(false);
        };
        if let Ok(event) = serde_json::from_slice::<Invalidation>(&payload) {
            let key = (event.tenant, event.miniapp_id);
            self.local
                .entry(key)
                .and_compute_with(|_| async { Op::Remove })
                .await;
        }
        Ok(true)
    }
}

impl SnapshotReader {
    /// Create a reader with no configured Redis cache.
    pub fn new(pool: DbPool) -> Self {
        Self {
            pool,
            local: Cache::builder()
                .max_capacity(LOCAL_CAPACITY)
                .time_to_live(LOCAL_TTL)
                .build(),
            #[cfg(feature = "redis-cache")]
            redis: None,
        }
    }

    /// Enable the shared cache in the client's namespace and account for errors in process metrics.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.redis = Some(SharedCache { client, metrics });
        self
    }

    /// Subscribe to other instances' invalidations.
    #[cfg(feature = "redis-cache")]
    pub async fn subscribe_invalidations(
        &self,
    ) -> Result<Option<SnapshotInvalidations>, CacheOperationError> {
        let Some(redis) = &self.redis else {
            return Ok(None);
        };
        Ok(Some(SnapshotInvalidations {
            subscription: redis.client.subscribe(INVALIDATION_CHANNEL).await?,
            local: self.local.clone(),
        }))
    }

    /// Keeps the local cache subscribed until shutdown, reconnecting after an outage.
    #[cfg(feature = "redis-cache")]
    pub async fn run_invalidations(&self, shutdown: tokio_util::sync::CancellationToken) {
        let receive = async {
            loop {
                match tokio::time::timeout(REDIS_TIMEOUT, self.subscribe_invalidations()).await {
                    Ok(Ok(Some(mut subscription))) => {
                        while matches!(subscription.apply_next().await, Ok(true)) {}
                    }
                    Ok(Ok(None)) => return,
                    _ => tracing::debug!("release snapshot cache subscription unavailable"),
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        };
        tokio::select! {
            _ = shutdown.cancelled() => {},
            _ = receive => {},
        }
    }

    /// Read a release snapshot in the authenticated request tenant.
    pub async fn read(
        &self,
        context: &TenantContext,
        miniapp_id: Uuid,
    ) -> Result<Snapshot, RepositoryError> {
        let key = (context.tenant_id, miniapp_id);
        self.read_with(key, self.load(context, miniapp_id)).await
    }

    /// Resolve the external identifier, then load the canonical snapshot in the same tenant.
    pub async fn read_manifest(
        &self,
        context: &TenantContext,
        app_id: String,
    ) -> Result<Snapshot, RepositoryError> {
        let tenant_id = context.tenant_id;
        let pool = self.pool.clone();
        let miniapp_id = tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            resolve_manifest_app(&mut connection, tenant_id, &app_id)
        })
        .await
        .map_err(|error| {
            RepositoryError::Internal(format!("manifest ID query task failed: {error}"))
        })??;
        match miniapp_id {
            Some(id) => self.read(context, id).await,
            None => Ok(None),
        }
    }

    /// Invalidate the snapshot after the source transaction commits.
    pub async fn invalidate(&self, context: &TenantContext, miniapp_id: Uuid) {
        self.invalidate_key(context.tenant_id, miniapp_id).await;
    }

    /// Evicts every snapshot addressed by a committed tenant state change.
    #[cfg(feature = "redis-cache")]
    pub async fn invalidate_tenant(&self, tenant: Uuid) -> Result<(), RepositoryError> {
        let pool = self.pool.clone();
        let keys = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            tenant_snapshot_keys(&mut conn, tenant)
        })
        .await
        .map_err(|error| {
            RepositoryError::Internal(format!("tenant snapshot invalidation failed: {error}"))
        })??;
        for key in keys {
            self.invalidate_key(tenant, key).await;
        }
        Ok(())
    }

    /// Serializes eviction with a local cache fill for the same key.
    async fn invalidate_key(&self, tenant: Uuid, miniapp_id: Uuid) {
        let key = (tenant, miniapp_id);
        self.local
            .entry(key)
            .and_compute_with(|_| async {
                #[cfg(feature = "redis-cache")]
                self.invalidate_shared(tenant, miniapp_id).await;
                Op::Remove
            })
            .await;
    }

    /// Coalesce requests for the same tenant and miniapp.
    async fn read_with(
        &self,
        key: SnapshotKey,
        load: impl Future<Output = Result<Snapshot, RepositoryError>>,
    ) -> Result<Snapshot, RepositoryError> {
        if let Some(snapshot) = self.local.get(&key).await {
            return Ok(snapshot);
        }
        // Use the same per-key lock as invalidate so a cold fill cannot outlive local eviction.
        let result = self
            .local
            .entry(key)
            .and_try_compute_with(|entry| async move {
                match entry {
                    Some(_) => Ok(Op::Nop),
                    None => load.await.map(Op::Put),
                }
            })
            .await?;
        match result {
            CompResult::Inserted(entry)
            | CompResult::Unchanged(entry)
            | CompResult::ReplacedWith(entry) => Ok(entry.into_value()),
            CompResult::StillNone(_) | CompResult::Removed(_) => Ok(None),
        }
    }

    /// Consult Redis for a scoped hit, then cache a successful database result.
    async fn load(
        &self,
        context: &TenantContext,
        miniapp_id: Uuid,
    ) -> Result<Snapshot, RepositoryError> {
        #[cfg(feature = "redis-cache")]
        let shared = match &self.redis {
            Some(redis) => redis
                .attempt(CacheOperation::Get, redis.client.connect())
                .await
                .map(|connection| (redis, connection)),
            None => None,
        };
        #[cfg(feature = "redis-cache")]
        if let Some((redis, mut connection)) = shared {
            let cache = TenantCache::for_tenant(context);
            let resource = miniapp_id.to_string();
            if let Some(Some(payload)) = redis
                .attempt(
                    CacheOperation::Get,
                    cache.get(&mut connection, "manifest", &resource),
                )
                .await
            {
                match serde_json::from_slice::<ReleaseSnapshot>(&payload) {
                    Ok(snapshot)
                        if snapshot.tenant_id == context.tenant_id
                            && snapshot.miniapp_id == miniapp_id =>
                    {
                        return Ok(Some(Arc::new(snapshot)));
                    }
                    _ => {
                        redis.metrics.redis.record_cache_error(CacheOperation::Get);
                        tracing::debug!("ignoring invalid release snapshot cache data");
                    }
                }
            }
            let snapshot = self.load_postgres(context.tenant_id, miniapp_id).await?;
            if let Some(value) = snapshot.as_deref() {
                match serde_json::to_vec(value) {
                    Ok(payload) => {
                        redis
                            .attempt(
                                CacheOperation::Set,
                                cache.set(
                                    &mut connection,
                                    "manifest",
                                    &resource,
                                    &payload,
                                    REDIS_TTL_SECONDS,
                                ),
                            )
                            .await;
                    }
                    Err(_) => {
                        redis.metrics.redis.record_cache_error(CacheOperation::Set);
                        tracing::debug!("release snapshot cache serialization failed");
                    }
                }
            }
            return Ok(snapshot);
        }
        self.load_postgres(context.tenant_id, miniapp_id).await
    }

    /// Read through a restricted pool without blocking the async runtime.
    async fn load_postgres(
        &self,
        tenant_id: Uuid,
        miniapp_id: Uuid,
    ) -> Result<Snapshot, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = pool.get()?;
            load_release_snapshot(&mut connection, tenant_id, miniapp_id)
                .map(|snapshot| snapshot.map(Arc::new))
        })
        .await
        .map_err(|err| RepositoryError::Internal(format!("snapshot query task failed: {err}")))?
    }

    /// Delete the shared entry before notifying peers to evict their process entries.
    #[cfg(feature = "redis-cache")]
    async fn invalidate_shared(&self, tenant: Uuid, miniapp_id: Uuid) {
        let Some(redis) = &self.redis else {
            return;
        };
        let Some(mut connection) = redis
            .attempt(CacheOperation::Delete, redis.client.connect())
            .await
        else {
            return;
        };
        let cache = TenantCache::for_tenant_id(tenant);
        let resource = miniapp_id.to_string();
        if redis
            .attempt(
                CacheOperation::Delete,
                cache.delete(&mut connection, "manifest", &resource),
            )
            .await
            .is_none()
        {
            return;
        }
        let event = Invalidation { tenant, miniapp_id };
        if let Ok(payload) = serde_json::to_vec(&event) {
            redis
                .attempt(
                    CacheOperation::Publish,
                    connection.publish(INVALIDATION_CHANNEL, &payload),
                )
                .await;
        }
    }
}

#[cfg(feature = "redis-cache")]
impl SharedCache {
    /// Bound and count a Redis attempt without changing the caller's database result.
    async fn attempt<T>(
        &self,
        operation: CacheOperation,
        future: impl Future<Output = Result<T, CacheOperationError>>,
    ) -> Option<T> {
        match tokio::time::timeout(REDIS_TIMEOUT, future).await {
            Ok(Ok(value)) => return Some(value),
            Ok(Err(error)) => {
                tracing::debug!(operation = operation.label(), %error, "release snapshot cache operation failed");
            }
            Err(_) => {
                tracing::debug!(
                    operation = operation.label(),
                    "release snapshot cache operation timed out"
                );
            }
        }
        self.metrics.redis.record_cache_error(operation);
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use diesel::r2d2::{ConnectionManager, Pool};
    use tokio::sync::{oneshot, Barrier};

    use super::*;

    /// Construct a lazy pool. Cache unit tests use injected loads.
    fn reader() -> SnapshotReader {
        SnapshotReader::new(
            Pool::builder()
                .max_size(1)
                .min_idle(Some(0))
                .build_unchecked(ConnectionManager::new(
                    "postgres://127.0.0.1:1/cache_unused",
                )),
        )
    }

    /// Share the result of a cold miss across callers and keep other tenants independent.
    #[tokio::test]
    async fn should_coalesce_cold_snapshot_loads_by_tenant_and_miniapp() {
        let reader = reader();
        let count = AtomicUsize::new(0);
        let start = Barrier::new(16);
        let miniapp = Uuid::new_v4();
        let key = (Uuid::new_v4(), miniapp);
        let requests = (0..16).map(|_| async {
            start.wait().await;
            reader
                .read_with(key, async {
                    count.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok(None)
                })
                .await
                .unwrap()
        });
        for snapshot in futures_util::future::join_all(requests).await {
            assert!(snapshot.is_none());
        }
        assert_eq!(count.load(Ordering::SeqCst), 1);

        reader
            .read_with((Uuid::new_v4(), miniapp), async {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            })
            .await
            .unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    /// A temporary source failure is returned, and the next call retries the source.
    #[tokio::test]
    async fn should_retry_a_failed_snapshot_load() {
        let reader = reader();
        let key = (Uuid::new_v4(), Uuid::new_v4());
        assert!(matches!(
            reader
                .read_with(key, async {
                    Err(RepositoryError::Connection("offline".into()))
                })
                .await,
            Err(RepositoryError::Connection(_))
        ));
        assert!(reader
            .read_with(key, async { Ok(None) })
            .await
            .unwrap()
            .is_none());
    }

    /// Eviction waits for the current fill, so a later request must query again.
    #[tokio::test]
    async fn should_evict_a_snapshot_that_was_loading_during_invalidation() {
        let reader = reader();
        let context = TenantContext {
            tenant_id: Uuid::new_v4(),
            tenant_domain: "example.test".into(),
            tenant_status: "active".into(),
            is_system_admin: false,
        };
        let miniapp = Uuid::new_v4();
        let key = (context.tenant_id, miniapp);
        let (started, entered) = oneshot::channel();
        let (resume, ready) = oneshot::channel();
        let load = reader.read_with(key, async {
            started.send(()).unwrap();
            ready.await.unwrap();
            Ok(None)
        });
        let invalidate = async {
            entered.await.unwrap();
            let invalidate = reader.invalidate(&context, miniapp);
            tokio::pin!(invalidate);
            assert!(futures_util::poll!(invalidate.as_mut()).is_pending());
            resume.send(()).unwrap();
            invalidate.await;
        };
        let (value, ()) = tokio::join!(load, invalidate);
        assert!(value.unwrap().is_none());

        assert!(matches!(
            reader
                .read_with(key, async {
                    Err(RepositoryError::Connection("fresh load".into()))
                })
                .await,
            Err(RepositoryError::Connection(_))
        ));
    }
}
