//! Periodic activity refresh for pushable envelope connections on this node.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast::error::TryRecvError;
use tokio::time::{self, Instant, MissedTickBehavior};
use tracing::{debug, warn};
use uuid::Uuid;

use super::ProtocolServer;
use crate::messaging::wire2_auth::envelope_scope_of_connection;
use crate::repository::diesel_impl::envelope_sync::{refresh_online_sync_activity, SyncSessionKey};
use crate::repository::RepositoryError;
use mp_im::protocol::PostgresResumeStore;

const ONLINE_REFRESH_INTERVAL: Duration = Duration::from_secs(3600);
const ONLINE_REFRESH_BATCH_SIZE: usize = 500;

impl ProtocolServer {
    /// Starts one refresh loop for this server's local online registry.
    pub(super) fn start_online_envelope_activity(&self) {
        let Some(pool) = self.device_profile_pool.clone() else {
            return;
        };
        let Some(mut shutdown) = self.shutdown_tx.as_ref().map(|sender| sender.subscribe()) else {
            warn!("online IM sync refresh has no shutdown channel");
            return;
        };
        let mut task = self.online_envelope_activity_task.lock();
        if task.is_some() {
            return;
        }
        let message_server = Arc::clone(&self.message_server);
        let resume_store = PostgresResumeStore::new(pool.clone());
        let mut interval = time::interval_at(
            Instant::now() + ONLINE_REFRESH_INTERVAL,
            ONLINE_REFRESH_INTERVAL,
        );
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        *task = Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.recv() => break,
                    _ = interval.tick() => {}
                }
                let contexts = message_server
                    .read()
                    .await
                    .online_registry()
                    .pushable_envelope_connections();
                let mut groups = BTreeMap::<(Uuid, i64), BTreeSet<SyncSessionKey>>::new();
                for scope in contexts.iter().filter_map(envelope_scope_of_connection) {
                    groups
                        .entry((scope.tenant_id, scope.app_id))
                        .or_default()
                        .insert((scope.user_id, scope.device_id, scope.auth_session_id));
                }
                for ((tenant_id, app_id), keys) in groups {
                    let keys: Vec<_> = keys.into_iter().collect();
                    for batch in keys.chunks(ONLINE_REFRESH_BATCH_SIZE) {
                        if !matches!(shutdown.try_recv(), Err(TryRecvError::Empty)) {
                            return;
                        }
                        let pool = pool.clone();
                        let batch = batch.to_vec();
                        let result = tokio::task::spawn_blocking(move || {
                            let mut conn = pool
                                .get()
                                .map_err(|error| RepositoryError::Connection(error.to_string()))?;
                            refresh_online_sync_activity(&mut conn, tenant_id, app_id, &batch)
                        })
                        .await;
                        if !matches!(result, Ok(Ok(()))) {
                            warn!(app_id, "online IM sync session activity batch failed");
                        }
                    }
                }
                loop {
                    if !matches!(shutdown.try_recv(), Err(TryRecvError::Empty)) {
                        return;
                    }
                    match resume_store.purge_expired().await {
                        Ok(true) => continue,
                        Ok(false) => break,
                        Err(_) => {
                            warn!("expired Wire2 resume batch cleanup failed");
                            break;
                        }
                    }
                }
            }
        }));
        debug!(
            interval_secs = ONLINE_REFRESH_INTERVAL.as_secs(),
            "online IM sync refresh started"
        );
    }

    /// Waits for the signaled refresh loop to finish its in-flight batch.
    pub(super) async fn drain_online_envelope_activity(&self) {
        let task = self.online_envelope_activity_task.lock().take();
        if let Some(task) = task {
            if let Err(error) = task.await {
                warn!(%error, "online IM sync refresh task join failed");
            }
        }
    }
}
