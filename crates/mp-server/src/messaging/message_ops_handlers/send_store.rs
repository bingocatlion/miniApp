//! Storage adapters for compatibility sends (see `docs/detailed-design/services/mp-im.md`).
//!
//! A handler resolves the peer and the recipients, then hands a [`SendPlan`] to a [`SendStore`]. A plan carries one
//! or more messages (an album or a forward has several) and a target: users (the sender and the recipients each
//! get one update) or a channel (one channel update).
//! - [`DieselSendStore`] (production default: Diesel repositories and Diesel updates with `FollowStorage`
//!   counters, synchronous writes) allocates every id and pts, stores the messages with their dedup rows and outbox
//!   events, and writes the update rows in **one** PostgreSQL transaction. The handler publishes after commit.
//! - [`NonTransactionalSendStore`] (every other backend) cannot share a transaction. It stores the messages first,
//!   so the dedup applies, then writes and publishes the updates.
//!
//! Every message gets its own id: the sender's pts (user targets) or the channel pts (channel targets) is
//! allocated once per message. Both stores deduplicate by the client key (`random_id`, `im_send_dedup`): when every
//! key exists with the same content the send is a retry and returns the first ids; any other overlap is
//! `REQUEST_CONFLICT`.

use super::*;
use crate::messaging::update_state::ChannelStateSnapshot;
use mp_im::routing::send::store::{
    accept_non_transactional, ExistingSendMessage, NonTransactionalSendBackend,
    SendPlan as SharedSendPlan, SendStore as SharedSendStore,
};
use mp_im::updates::types::WritePtsResult;

pub(crate) use mp_im::routing::send::{SendOutcome, UpdateTarget, WrittenUpdate};

/// Native message plan used by the platform repositories.
pub(crate) type SendPlan<'a> = SharedSendPlan<'a, NewMessageEntity>;

/// Platform storage adapter for the shared send contract.
pub(crate) type SendStore = dyn SharedSendStore<NewMessageEntity>;

/// Chooses the transactional store when both the message repository and the updates backend live in
/// PostgreSQL with synchronous counters, and the non-transactional one otherwise.
pub(crate) fn select_send_store(
    message_repo: &Arc<dyn MessageRepository>,
    updates_manager: &Arc<UpdatesManager>,
) -> Arc<SendStore> {
    #[cfg(feature = "diesel-backend")]
    if updates_manager.transactional_send_supported() {
        if let Some(pool) = message_repo.transactional_pool() {
            debug!("send handler uses the transactional send store");
            return Arc::new(DieselSendStore { pool });
        }
    }
    warn!("send handler store is not transactional (updates backend or message repository is not Diesel)");
    Arc::new(NonTransactionalSendStore {
        message_repo: Arc::clone(message_repo),
        updates_manager: Arc::clone(updates_manager),
    })
}

/// Publishes the updates of an accepted send after commit. The messages are durable: a lost publish is
/// recovered by `getDifference`, and an error here would make the client resend stored messages, so failures are
/// logged at `error` and not returned.
pub(crate) fn publish_after_commit(updates_manager: &UpdatesManager, updates: &[WrittenUpdate]) {
    for written in updates {
        if let Err(e) = updates_manager.publish_committed_update(&written.message) {
            error!(
                app_id = written.message.app_id,
                user_id = written.user_id,
                channel_id = written.message.channel_id,
                pts = written.pts,
                "send publish after commit failed: {e}"
            );
        }
    }
}

/// Sets the protocol message id on a message that is about to be stored (metadata).
fn with_protocol_message_id(mut message: NewMessageEntity, message_id: i64) -> NewMessageEntity {
    if let Some(metadata) = message
        .metadata
        .as_mut()
        .and_then(serde_json::Value::as_object_mut)
    {
        metadata.insert(
            "protocol_message_id".to_string(),
            serde_json::json!(message_id),
        );
    }
    message
}

/// Uses the existing message repository and Updates manager for separate writes.
struct NonTransactionalSendStore {
    message_repo: Arc<dyn MessageRepository>,
    updates_manager: Arc<UpdatesManager>,
}

impl SharedSendStore<NewMessageEntity> for NonTransactionalSendStore {
    fn accept(&self, plan: &SendPlan<'_>) -> ProtocolResult<SendOutcome> {
        accept_non_transactional(self, plan)
    }
}

impl NonTransactionalSendBackend<NewMessageEntity> for NonTransactionalSendStore {
    /// Allocates a PTS and SEQ using the configured account counters.
    fn next_user_state(&self, app_id: i64, user_id: i64) -> ProtocolResult<UpdateStateSnapshot> {
        self.updates_manager
            .try_next_user_state_for_app(app_id, user_id)
            .map_err(|error| ProtocolError::InternalError(format!("allocate pts: {error}")))
    }

    /// Allocates the next channel PTS using the existing channel counters.
    fn next_channel_state(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> ProtocolResult<ChannelStateSnapshot> {
        self.updates_manager
            .try_next_channel_state_for_app(app_id, channel_id)
            .map_err(|error| ProtocolError::InternalError(format!("allocate channel pts: {error}")))
    }

    /// Maps repository deduplication back to the original message position and timestamp.
    fn write_message(
        &self,
        message: &NewMessageEntity,
        id: i64,
    ) -> ProtocolResult<Option<ExistingSendMessage>> {
        let message = with_protocol_message_id(message.clone(), id);
        let new_id = message.id;
        let stored = block_on_repo(self.message_repo.create(message))?;
        Ok((stored.id != new_id).then(|| ExistingSendMessage {
            id: stored.protocol_message_id.map(i64::from).unwrap_or(id),
            date: stored.created_at.timestamp(),
        }))
    }

    /// Persists and publishes an account update through the existing manager.
    fn write_user_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        state: UpdateStateSnapshot,
        update: UkUpdate,
    ) -> ProtocolResult<WritePtsResult> {
        self.updates_manager
            .try_write_pts_update(app_id, user_id, device_id, state.pts, state.seq, update)
            .map_err(|error| ProtocolError::InternalError(format!("write pts update: {error}")))
    }

    /// Delegates channel delivery and storage error reporting to the existing manager.
    fn write_channel_update(
        &self,
        app_id: i64,
        channel_id: i64,
        device_id: i64,
        pts: i64,
        update: UkUpdate,
    ) {
        self.updates_manager
            .record_channel_update_for_app_device(app_id, channel_id, device_id, pts, 0, update);
    }
}

#[cfg(feature = "diesel-backend")]
pub(crate) use diesel_store::DieselSendStore;

#[cfg(feature = "diesel-backend")]
mod diesel_store {
    use super::*;
    use crate::repository::diesel_impl::message::{DieselMessageRepository, PreparedMessage};
    use crate::repository::diesel_impl::tenant_tx::TenantTx;
    use crate::updates::backends::diesel_unified_backend::{
        append_channel_message_on, append_pts_message_on, next_counter_on,
        ACCOUNT_SEQ_COUNTERS_TABLE, PTS_COUNTERS_TABLE,
    };
    use crate::updates::manager::normalize_app_id;
    use crate::updates::types::UpdatePartitionKey;
    use crate::updates::write::{delivery_class_for_update, UpdateDeliveryClass};
    use mp_im::routing::send::store::{
        account_written_update, channel_written_update, sorted_recipients,
    };
    use mp_im::routing::send::SendTarget;

    /// Marker of a concurrent retry that committed first; the transaction rolls back and the send is retried.
    const RACE: &str = "SEND_DEDUP_RACE";

    /// One PostgreSQL transaction per send (see the module docs).
    pub(crate) struct DieselSendStore {
        pub(super) pool: crate::db::DbPool,
    }

    impl SharedSendStore<NewMessageEntity> for DieselSendStore {
        fn accept(&self, plan: &SendPlan<'_>) -> ProtocolResult<SendOutcome> {
            if plan.messages.is_empty() {
                return Err(ProtocolError::InternalError(
                    "send plan without messages".to_string(),
                ));
            }
            let prepared = plan
                .messages
                .iter()
                .map(|m| DieselMessageRepository::prepare(m.clone()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_repository_error)?;
            for attempt in 0..2 {
                let mut conn = self.pool.get().map_err(|e| {
                    ProtocolError::InternalError(format!("send store connection: {e}"))
                })?;
                let result = TenantTx::run_for_app(&mut conn, plan.app_id, |c, tenant_id| {
                    accept_in_tx(c, plan, prepared.clone(), tenant_id)
                });
                match result {
                    Err(RepositoryError::AlreadyExists(marker)) if marker == RACE => {
                        debug!(
                            app_id = plan.app_id,
                            sender_id = plan.sender_id,
                            attempt,
                            "send dedup race: retrying"
                        );
                    }
                    other => {
                        if let Err(error) = &other {
                            error!(app_id = plan.app_id, sender_id = plan.sender_id, error = %error, "send transaction rolled back");
                        }
                        return other.map_err(map_repository_error);
                    }
                }
            }
            Err(ProtocolError::InternalError(
                "send dedup race did not settle".to_string(),
            ))
        }
    }

    fn conflict(detail: &str) -> RepositoryError {
        RepositoryError::AlreadyExists(format!("REQUEST_CONFLICT: {detail}"))
    }

    /// Returns `Some(outcome)` when every message of the plan is an earlier send with the same content.
    fn find_retry(
        c: &mut diesel::PgConnection,
        app_id: i64,
        prepared: &[PreparedMessage],
    ) -> Result<Option<SendOutcome>, RepositoryError> {
        let mut priors = Vec::with_capacity(prepared.len());
        for p in prepared {
            priors.push(DieselMessageRepository::find_send_dedup(
                c,
                app_id,
                p.sender(),
                p.client_message_id(),
            )?);
        }
        if priors.iter().all(Option::is_none) {
            return Ok(None);
        }
        let mut ids = Vec::with_capacity(prepared.len());
        let mut date = 0;
        for (p, prior) in prepared.iter().zip(&priors) {
            let Some(prior) = prior else {
                info!(app_id, "send dedup: REQUEST_CONFLICT (partial retry)");
                return Err(conflict("part of the client message ids were already used"));
            };
            if prior.content_hash.as_slice() != p.content_hash() {
                info!(app_id, "send dedup: REQUEST_CONFLICT");
                return Err(conflict(
                    "client_message_id already used with different content",
                ));
            }
            if ids.is_empty() {
                date = prior.accepted_at.timestamp();
            }
            ids.push(i64::from(prior.protocol_message_id));
        }
        debug!(app_id, messages = ids.len(), "send dedup: idempotent retry");
        Ok(Some(SendOutcome::Duplicate {
            message_ids: ids,
            date,
        }))
    }

    /// Allocates `count` values of the pts counter of `key`.
    fn next_pts_values(
        c: &mut diesel::PgConnection,
        key: UpdatePartitionKey,
        count: usize,
    ) -> Result<Vec<i64>, RepositoryError> {
        (0..count)
            .map(|_| next_counter_on(c, PTS_COUNTERS_TABLE, key).map_err(RepositoryError::from))
            .collect()
    }

    /// Stores the messages with their ids; a concurrent retry that committed first rolls the transaction back.
    fn store_messages(
        c: &mut diesel::PgConnection,
        prepared: Vec<PreparedMessage>,
        ids: &[i64],
        tenant_id: uuid::Uuid,
    ) -> Result<(), RepositoryError> {
        for (mut p, id) in prepared.into_iter().zip(ids) {
            let protocol_message_id = i32::try_from(*id).map_err(|_| {
                RepositoryError::Validation(format!("message id {id} exceeds int32"))
            })?;
            p.set_protocol_message_id(protocol_message_id);
            let new_id = p.id();
            let stored = DieselMessageRepository::accept_in_tx(c, p, tenant_id)?;
            if stored.id != new_id {
                return Err(RepositoryError::AlreadyExists(RACE.to_string()));
            }
        }
        Ok(())
    }

    /// Users target: ids and pts in ascending user order (concurrent sends never lock counters in opposite
    /// orders), messages + dedup + outbox, then one update per user; the sender's comes first.
    fn accept_users_in_tx(
        c: &mut diesel::PgConnection,
        plan: &SendPlan<'_>,
        recipients: &[i64],
        prepared: Vec<PreparedMessage>,
        tenant_id: uuid::Uuid,
    ) -> Result<SendOutcome, RepositoryError> {
        let app_id = normalize_app_id(plan.app_id);
        let date = chrono::Utc::now().timestamp();
        let count = prepared.len();
        let user_key = |user_id: i64| UpdatePartitionKey::User { app_id, user_id };
        let mut users = sorted_recipients(plan.sender_id, recipients);
        users.push(plan.sender_id);
        users.sort_unstable();
        let mut allocated = Vec::with_capacity(users.len());
        let mut ids = Vec::new();
        for user_id in &users {
            let is_sender = *user_id == plan.sender_id;
            let values = next_pts_values(c, user_key(*user_id), if is_sender { count } else { 1 })?;
            let seq = next_counter_on(c, ACCOUNT_SEQ_COUNTERS_TABLE, user_key(*user_id))?;
            let pts = *values
                .last()
                .ok_or_else(|| RepositoryError::Internal("no pts allocated".to_string()))?;
            if is_sender {
                ids = values;
            }
            allocated.push((*user_id, pts, seq));
        }
        store_messages(c, prepared, &ids, tenant_id)?;

        let mut updates = Vec::with_capacity(allocated.len());
        for (user_id, pts, seq) in allocated {
            let device_id = if user_id == plan.sender_id {
                plan.sender_device_id.max(0)
            } else {
                0
            };
            let update = (plan.build_update)(&UpdateTarget {
                user_id,
                message_id: ids[0],
                pts,
                date,
            });
            let written = account_written_update(
                WritePtsResult {
                    app_id,
                    user_id,
                    device_id,
                    pts,
                    seq,
                },
                update,
            );
            // Pts-less notifications (`UpdatePtsChanged`) were never part of the update log.
            if written.message.pts_count > 0 {
                append_pts_message_on(c, user_key(user_id), &written.message)?;
            }
            updates.push(written);
        }
        let sender_position = updates
            .iter()
            .position(|w| w.user_id == plan.sender_id)
            .ok_or_else(|| RepositoryError::Internal("sender update missing".to_string()))?;
        let sender = updates.remove(sender_position);
        updates.insert(0, sender);
        info!(
            app_id,
            messages = count,
            recipients = updates.len() - 1,
            "send accepted in one transaction"
        );
        Ok(SendOutcome::Accepted {
            message_ids: ids,
            updates,
            publish_pending: true,
        })
    }

    /// Channel target: channel pts per message, messages + dedup + outbox, then one channel update row.
    fn accept_channel_in_tx(
        c: &mut diesel::PgConnection,
        plan: &SendPlan<'_>,
        channel_id: i64,
        prepared: Vec<PreparedMessage>,
        tenant_id: uuid::Uuid,
    ) -> Result<SendOutcome, RepositoryError> {
        let app_id = normalize_app_id(plan.app_id);
        let date = chrono::Utc::now().timestamp();
        let count = prepared.len();
        let key = UpdatePartitionKey::Channel { app_id, channel_id };
        let ids = next_pts_values(c, key, count)?;
        store_messages(c, prepared, &ids, tenant_id)?;
        let pts = *ids
            .last()
            .ok_or_else(|| RepositoryError::Internal("no channel pts allocated".to_string()))?;
        let update = (plan.build_update)(&UpdateTarget {
            user_id: 0,
            message_id: ids[0],
            pts,
            date,
        });
        let written = channel_written_update(
            app_id,
            channel_id,
            plan.sender_device_id.max(0),
            pts,
            update,
        );
        // The channel log only takes channel-class updates (same rule as `record_channel_update_for_app_device`);
        // `UpdateChannelTooLong` is unclassified, so a plain channel send stores the message and its pts only.
        if delivery_class_for_update(&written.message.update) == UpdateDeliveryClass::ChannelPts {
            append_channel_message_on(c, key, &written.message)?;
        }
        info!(
            app_id,
            channel_id,
            messages = count,
            "channel send accepted in one transaction"
        );
        Ok(SendOutcome::Accepted {
            message_ids: ids,
            updates: vec![written],
            publish_pending: true,
        })
    }

    /// The transaction body: dedup check, then the target-specific writes.
    fn accept_in_tx(
        c: &mut diesel::PgConnection,
        plan: &SendPlan<'_>,
        prepared: Vec<PreparedMessage>,
        tenant_id: uuid::Uuid,
    ) -> Result<SendOutcome, RepositoryError> {
        if let Some(retry) = find_retry(c, plan.app_id, &prepared)? {
            return Ok(retry);
        }
        match &plan.target {
            SendTarget::Users { recipients } => {
                accept_users_in_tx(c, plan, recipients, prepared, tenant_id)
            }
            SendTarget::Channel { channel_id } => {
                accept_channel_in_tx(c, plan, *channel_id, prepared, tenant_id)
            }
        }
    }
}
