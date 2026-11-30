//! Maintains quiet, synchronized Wire2 authorizations and expired resume snapshots.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use im_protocol::server::online_registry::OnlineDeviceRegistry;
use tokio::{sync::watch, time::MissedTickBehavior};
use uuid::Uuid;

use super::{
    rpc::PgPool,
    sync::{refresh_online_sync_activity, SyncSessionKey},
    EnvelopeStorageError,
};
use crate::{
    protocol::{auth_scope::envelope_scope_of_connection, PostgresResumeStore},
    runtime::stop_requested,
    PeriodicTask,
};

const ONLINE_REFRESH_INTERVAL: Duration = Duration::from_secs(3600);
const ONLINE_REFRESH_BATCH_SIZE: usize = 500;

/// Starts hourly maintenance against this gateway's local authenticated connection registry.
pub fn spawn_online_envelope_activity(
    pool: PgPool,
    registry: Arc<OnlineDeviceRegistry>,
) -> PeriodicTask {
    PeriodicTask::spawn_with_stop(
        "online-envelope-activity",
        ONLINE_REFRESH_INTERVAL,
        ONLINE_REFRESH_INTERVAL,
        MissedTickBehavior::Skip,
        move |stop| {
            let pool = pool.clone();
            let registry = Arc::clone(&registry);
            async move { maintain(&pool, &registry, &stop).await }
        },
    )
}

/// Refreshes each tenant and app in bounded batches, then prunes expired snapshots.
async fn maintain(pool: &PgPool, registry: &OnlineDeviceRegistry, stop: &watch::Receiver<()>) {
    let mut groups = BTreeMap::<(Uuid, i64), BTreeSet<SyncSessionKey>>::new();
    let connections = registry.pushable_envelope_connections();
    for scope in connections.iter().filter_map(envelope_scope_of_connection) {
        groups
            .entry((scope.tenant_id, scope.app_id))
            .or_default()
            .insert((scope.user_id, scope.device_id, scope.auth_session_id));
    }
    for ((tenant_id, app_id), keys) in groups {
        let keys: Vec<_> = keys.into_iter().collect();
        for batch in keys.chunks(ONLINE_REFRESH_BATCH_SIZE) {
            if stop_requested(Some(stop)) {
                return;
            }
            let pool = pool.clone();
            let batch = batch.to_vec();
            let result = tokio::task::spawn_blocking(move || {
                let mut conn = pool
                    .get()
                    .map_err(|error| EnvelopeStorageError::Internal(error.to_string()))?;
                refresh_online_sync_activity(&mut conn, tenant_id, app_id, &batch)
            })
            .await;
            if !matches!(result, Ok(Ok(()))) {
                tracing::warn!(app_id, "online IM sync session activity batch failed");
            }
        }
    }
    let resume_store = PostgresResumeStore::new(pool.clone());
    while !stop_requested(Some(stop)) {
        match resume_store.purge_expired().await {
            Ok(true) => continue,
            Ok(false) => break,
            Err(_) => {
                tracing::warn!("expired Wire2 resume batch cleanup failed");
                break;
            }
        }
    }
}
