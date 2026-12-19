//! PostgreSQL envelope RPCs and lifecycle on an independent Wire2 listener.

use super::Wire2WebSocketGateway;
use crate::envelope::activity::spawn_online_envelope_activity;
use crate::envelope::rpc::{
    dialog_pin_handler, dialog_unread_handler, message_handlers_with_durable_dispatch,
    message_search_handler, read_handlers, read_receipt_handler, sync_handlers, PgPool,
};
use crate::groups::GroupStateUpdate;
use crate::protocol::group_admin::edit_chat_admin_handler;
use crate::protocol::group_create::create_chat_handler;
use crate::protocol::group_info::edit_group_info_handlers;
use crate::protocol::group_invite::invite_chat_user_handler;
use crate::protocol::group_read::get_full_chat_handler;
use crate::protocol::group_remove::remove_chat_user_handler;
use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::config::UpdatesConfig;
use crate::updates::types::{UpdateMessage, UpdatesStorageError};
use crate::updates::write::committed::committed_account_state_message;
use im_protocol::server::ServerStorage;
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

    /// Registers v2 messages, synchronization, reads and stable group operations using the serving pool.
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
        let publish_pin = Arc::clone(&publish);
        let publish_unread = Arc::clone(&publish);
        let publish_group = Arc::clone(&publish);
        let publish_invitation = Arc::clone(&publish);
        let publish_removal = Arc::clone(&publish);
        let publish_role = Arc::clone(&publish);
        let publish_info = Arc::clone(&publish);
        let check_quota = Arc::new(check_quota);
        let group_quota = Arc::clone(&check_quota);
        let invitation_quota = Arc::clone(&check_quota);
        let removal_quota = Arc::clone(&check_quota);
        let role_quota = Arc::clone(&check_quota);
        let info_quota = Arc::clone(&check_quota);
        for handler in message_handlers_with_durable_dispatch(
            pool.clone(),
            move |app_id| check_quota(app_id),
            move |message| publish(message),
            self.durable_offline_dispatch,
        )
        .into_iter()
        .chain(sync_handlers(pool.clone(), config))
        .chain(read_handlers(pool.clone()))
        {
            rpc.register_handler(handler);
        }
        rpc.register_handler(message_search_handler(pool.clone()));
        rpc.register_handler(read_receipt_handler(pool.clone(), move |message| {
            publish_receipt(message)
        }));
        rpc.register_handler(dialog_pin_handler(pool.clone(), move |message| {
            publish_pin(message)
        }));
        rpc.register_handler(dialog_unread_handler(pool.clone(), move |message| {
            publish_unread(message)
        }));
        rpc.register_handler(get_full_chat_handler(pool.clone()));
        rpc.register_handler(create_chat_handler(
            pool.clone(),
            move |app_id| group_quota(app_id),
            move |state| publish_group(&account_group_state(state)),
        ));
        rpc.register_handler(invite_chat_user_handler(
            pool.clone(),
            move |app_id| invitation_quota(app_id),
            move |state| publish_invitation(&account_group_state(state)),
        ));
        rpc.register_handler(remove_chat_user_handler(
            pool.clone(),
            move |app_id| removal_quota(app_id),
            move |state| publish_removal(&account_group_state(state)),
        ));
        rpc.register_handler(edit_chat_admin_handler(
            pool.clone(),
            move |app_id| role_quota(app_id),
            move |state| publish_role(&account_group_state(state)),
        ));
        for handler in edit_group_info_handlers(
            pool.clone(),
            move |app_id| info_quota(app_id),
            move |state| publish_info(&account_group_state(state)),
        ) {
            rpc.register_handler(handler);
        }
        self.envelope_pool = Some(pool);
        self
    }

    /// Routes committed account messages or state to eligible connections in the specified app.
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

/// Encodes a committed group entity for the existing account state publication path.
fn account_group_state(state: &GroupStateUpdate) -> UpdateMessage {
    committed_account_state_message(state.app_id, state.user_id, state.entry.clone())
}
