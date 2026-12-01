//! Wires native repositories into the gateway's managed dispatch workers.

use std::{future::Future, time::Duration};

use tokio::sync::broadcast;
use tracing::{info, warn};

use super::ProtocolServer;

const AUTH_SESSION_OUTBOX: &str = "authorization-session outbox";
pub(super) const AUTHORIZATION_POLICY_OUTBOX: &str = "authorization-policy event outbox";
pub(super) const AUTHORIZATION_POLICY_EXPIRY: &str = "authorization-policy expiry";
pub(super) const MODERATION_REPORT_OUTBOX: &str = "moderation-report outbox";
#[cfg(feature = "scylla-backend")]
pub(super) const SCYLLA_POLICY_REPAIR: &str = "Scylla authorization-policy repair";

const BATCH_LIMIT: usize = 64;

impl ProtocolServer {
    /// Registers only the dispatchers configured for this host and its native repositories.
    pub(super) fn start_dispatcher_workers(&self) {
        if let Some(dispatcher) = self.auth_session_outbox_dispatcher.clone() {
            self.start_dispatcher(
                AUTH_SESSION_OUTBOX,
                "AUTH_SESSION_OUTBOX_POLL_INTERVAL_MS",
                move |shutdown, interval| async move {
                    dispatcher
                        .run_until_shutdown(shutdown, interval, BATCH_LIMIT)
                        .await;
                },
            );
        }
        if let Some(dispatcher) = self.authorization_policy_event_outbox_dispatcher.clone() {
            self.start_dispatcher(
                AUTHORIZATION_POLICY_OUTBOX,
                "AUTHORIZATION_POLICY_EVENT_OUTBOX_POLL_INTERVAL_MS",
                move |shutdown, interval| async move {
                    dispatcher
                        .run_until_shutdown(shutdown, interval, BATCH_LIMIT)
                        .await;
                },
            );
        }
        if let Some(dispatcher) = self.authorization_policy_expiry_dispatcher.clone() {
            self.start_dispatcher(
                AUTHORIZATION_POLICY_EXPIRY,
                "AUTHORIZATION_POLICY_EXPIRY_POLL_INTERVAL_MS",
                move |shutdown, interval| async move {
                    dispatcher
                        .run_until_shutdown(shutdown, interval, BATCH_LIMIT)
                        .await;
                },
            );
        }
        #[cfg(feature = "scylla-backend")]
        if let Some(dispatcher) = self.scylla_authorization_policy_repair_dispatcher.clone() {
            self.start_dispatcher(
                SCYLLA_POLICY_REPAIR,
                "SCYLLA_AUTHORIZATION_POLICY_REPAIR_POLL_INTERVAL_MS",
                move |shutdown, interval| async move {
                    dispatcher
                        .run_until_shutdown(shutdown, interval, BATCH_LIMIT)
                        .await;
                },
            );
        }
        if let Some(dispatcher) = self.moderation_report_outbox_dispatcher.clone() {
            self.start_dispatcher(
                MODERATION_REPORT_OUTBOX,
                "MODERATION_REPORT_OUTBOX_POLL_INTERVAL_MS",
                move |shutdown, interval| async move {
                    dispatcher
                        .run_until_shutdown(shutdown, interval, BATCH_LIMIT)
                        .await;
                },
            );
        }
    }

    /// Registers a worker and hands it the current gateway cycle's shutdown receiver.
    fn start_dispatcher<F: Future<Output = ()> + Send + 'static>(
        &self,
        name: &'static str,
        interval_env: &str,
        run: impl FnOnce(broadcast::Receiver<()>, Duration) -> F,
    ) {
        let Some(shutdown) = self.shutdown_tx.as_ref() else {
            warn!(worker = name, "dispatcher requires a shutdown signal");
            return;
        };
        let interval = std::env::var(interval_env)
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(1));
        if self
            .dispatcher_workers
            .spawn(name, run(shutdown.subscribe(), interval))
        {
            info!(worker = name, "dispatcher started");
        }
    }
}
