//! PostgreSQL envelope RPCs and lifecycle on an independent Wire2 listener.

use super::Wire2WebSocketGateway;
use crate::envelope::activity::spawn_online_envelope_activity;
use crate::envelope::rpc::{
    message_handlers_with_durable_dispatch, read_handlers, read_receipt_handler, sync_handlers,
    PgPool,
};
use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::config::UpdatesConfig;
use crate::updates::types::{UpdateMessage, UpdatesStorageError};
use im_protocol::server::ServerStorage;
use im_protocol::ProtocolResult;
use std::sync::Arc;
use std::time::Instant;

impl<S: ServerStorage + 'static> Wire2WebSocketGateway<S> {
    /// Enables transactional first-push intents for a host running a durable dispatch worker.
    pub fn with_durable_offline_dispatch(mut self) -> Self {
        self.durable_offline_dispatch = true;
        self
    }

    /// Starts periodic activity maintenance for authorized v2 connections on this gateway.
    pub async fn start_online_envelope_activity(&self) -> Option<crate::PeriodicTask> {
        let pool = self.envelope_pool.clone()?;
        let registry = self.server.read().await.online_registry().clone();
        Some(spawn_online_envelope_activity(pool, registry))
    }

    /// Registers v2 send, inbox, sync, conversation reads and read receipts using the serving pool.
    pub fn with_postgres_envelope(
        mut self,
        pool: PgPool,
        config: UpdatesConfig,
        check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
        publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
    ) -> Self {
        let rpc = self.server.get_mut().rpc_server_mut();
        let publish = Arc::new(publish);
        let publish_receipt = Arc::clone(&publish);
        for handler in message_handlers_with_durable_dispatch(
            pool.clone(),
            check_quota,
            move |message| publish(message),
            self.durable_offline_dispatch,
        )
        .into_iter()
        .chain(sync_handlers(pool.clone(), config))
        .chain(read_handlers(pool.clone()))
        {
            rpc.register_handler(handler);
        }
        rpc.register_handler(read_receipt_handler(pool.clone(), move |message| {
            publish_receipt(message)
        }));
        self.envelope_pool = Some(pool);
        self
    }

    /// Routes a committed account PTS to eligible connections for the specified protocol app.
    pub async fn deliver_committed_pts(&self, message: UpdateMessage) -> ProtocolResult<usize> {
        let started = tracing::enabled!(target: "mp_im::gateway_telemetry", tracing::Level::DEBUG)
            .then(Instant::now);
        let packet = build_updates_packet(
            vec![message.update],
            chrono::Utc::now().timestamp(),
            message.account_seq.unwrap_or(0),
        );
        let enqueued = self
            .server
            .read()
            .await
            .broadcast_update_to_user_for_app_with_msg_ids(message.user_id, message.app_id, packet)
            .await?;
        if let Some(started) = started.filter(|_| enqueued > 0) {
            tracing::debug!(
                target: "mp_im::gateway_telemetry",
                push_enqueue_us = started.elapsed().as_secs_f64() * 1_000_000.0,
                enqueued,
                "IM local WebSocket push enqueued"
            );
        }
        Ok(enqueued)
    }
}
