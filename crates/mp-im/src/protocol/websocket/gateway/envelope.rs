//! PostgreSQL envelope RPCs and lifecycle on an independent Wire2 listener.

use super::{GatewayConnection, Wire2WebSocketGateway};
use crate::envelope::activity::spawn_online_envelope_activity;
use crate::envelope::rpc::{
    message_handlers, read_handlers, read_receipt_handler, sync_handlers, PgPool,
};
use crate::envelope::sync::{
    record_sync_authentication, refresh_main_connection_activity, release_device_ready,
};
use crate::envelope::EnvelopeStorageError;
use crate::protocol::auth_scope::{envelope_scope_of_connection, AuthSessionScope};
use crate::protocol::rpc::Wire2RpcObserver;
use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::config::UpdatesConfig;
use crate::updates::types::{UpdateMessage, UpdatesStorageError};
use async_trait::async_trait;
use diesel::PgConnection;
use im_protocol::server::{ConnectionContext, ConnectionRole, ServerStorage};
use im_protocol::ProtocolResult;
use std::sync::Arc;
use std::time::Instant;

impl<S: ServerStorage + 'static> Wire2WebSocketGateway<S> {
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
        for handler in message_handlers(pool.clone(), check_quota, move |message| publish(message))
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

impl<S: ServerStorage + 'static> GatewayConnection<'_, S> {
    /// Persists activity only for authenticated v2 sessions on this listener.
    pub(super) async fn observe_authentication(&self) {
        if self.gateway.envelope_pool.is_none() {
            return;
        }
        let context = self
            .gateway
            .server
            .read()
            .await
            .online_registry()
            .get_connection_context(&self.link.connection_id);
        if let Some(context) = context {
            self.record_activity(&context, record_sync_authentication)
                .await;
        }
    }

    /// Runs the idempotent authorization update on a blocking database worker.
    async fn record_activity(
        &self,
        context: &ConnectionContext,
        action: fn(&mut PgConnection, &AuthSessionScope) -> Result<(), EnvelopeStorageError>,
    ) {
        let (Some(pool), Some(scope)) = (
            self.gateway.envelope_pool.clone(),
            envelope_scope_of_connection(context),
        ) else {
            return;
        };
        let app_id = scope.app_id;
        let saved = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().ok()?;
            action(&mut conn, &scope).ok()
        })
        .await;
        if !matches!(saved, Ok(Some(()))) {
            tracing::warn!(app_id, "IM envelope session activity write failed");
        }
    }
}

#[async_trait]
impl<S: ServerStorage + 'static> Wire2RpcObserver for GatewayConnection<'_, S> {
    /// Refreshes activity when this connection first assumes the main role.
    async fn role_selected(&self, previous: Option<ConnectionRole>, context: &ConnectionContext) {
        if previous == Some(ConnectionRole::Pending) && context.role == ConnectionRole::Normal {
            self.record_activity(context, refresh_main_connection_activity)
                .await;
        }
    }

    /// Releases the durable DeviceReady job after the successful getState reply enters the writer queue.
    async fn sync_response_enqueued(&self, context: &ConnectionContext) {
        self.record_activity(context, release_device_ready).await;
    }
}
