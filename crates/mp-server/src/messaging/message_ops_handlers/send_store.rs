//! Accepting one send (AB-H-23 / AB-H-24, `detailed-design/services/ab-im-legacy-send-fix.md`).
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
use crate::updates::types::{UpdateMessage, UpdatesEvent};
use crate::updates::write::{
    build_write_channel_event, build_write_pts_event, delivery_class_for_update,
    UpdateDeliveryClass,
};

/// Where a send goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SendTarget {
    /// The sender and each recipient get one account update.
    Users {
        /// Other users that get an update (the sender is not listed).
        recipients: Vec<i64>,
    },
    /// One channel update.
    Channel {
        /// Channel id.
        channel_id: i64,
    },
}

/// Who an update is for, with the numbers it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UpdateTarget {
    /// User whose update stream gets the update; `0` for the channel update.
    pub(crate) user_id: i64,
    /// Id of the first message of the send (`MessageZymix.id`).
    pub(crate) message_id: i64,
    /// Pts of this update (for a channel: the last message's channel pts).
    pub(crate) pts: i64,
    /// Unix seconds of the send.
    pub(crate) date: i64,
}

/// Builds the update of one target.
pub(crate) type UpdateBuilder<'a> = dyn Fn(&UpdateTarget) -> UkUpdate + Send + Sync + 'a;

/// One send, as resolved by the handler.
pub(crate) struct SendPlan<'a> {
    /// Protocol app id.
    pub(crate) app_id: i64,
    /// Sender protocol user id.
    pub(crate) sender_id: i64,
    /// Device of the sender (its own update and the channel update carry it).
    pub(crate) sender_device_id: i64,
    /// Users or channel.
    pub(crate) target: SendTarget,
    /// Messages to store, in order (at least one). `metadata` carries each client key; the store sets the ids.
    pub(crate) messages: Vec<NewMessageEntity>,
    /// Builds each target's update.
    pub(crate) build_update: &'a UpdateBuilder<'a>,
}

/// One update that is stored (or, for `pts_count == 0`, only to be published).
#[derive(Debug, Clone)]
pub(crate) struct WrittenUpdate {
    /// Target user (`0` for a channel update).
    pub(crate) user_id: i64,
    /// Pts of the update.
    pub(crate) pts: i64,
    /// Account seq of the update (`0` for a channel update).
    pub(crate) seq: i64,
    /// The update row (also the publish payload).
    pub(crate) message: UpdateMessage,
}

/// Result of [`SendStore::accept`].
#[derive(Debug, Clone)]
pub(crate) enum SendOutcome {
    /// New messages: everything is stored.
    Accepted {
        /// Message ids, in plan order.
        message_ids: Vec<i64>,
        /// Users: the sender's update first, then one per recipient in ascending user id. Channel: one update.
        updates: Vec<WrittenUpdate>,
        /// True when the caller still has to publish the updates (transactional store, after commit).
        publish_pending: bool,
    },
    /// An idempotent retry: nothing was written.
    Duplicate {
        /// Ids of the first send, in plan order.
        message_ids: Vec<i64>,
        /// Unix seconds of the first send.
        date: i64,
    },
}

/// Accepts one send.
pub(crate) trait SendStore: Send + Sync {
    /// Stores the messages and their updates, or reports a retry or a conflict. Every failure is returned.
    fn accept(&self, plan: &SendPlan<'_>) -> ProtocolResult<SendOutcome>;
}

/// Chooses the transactional store when both the message repository and the updates backend live in
/// PostgreSQL with synchronous counters, and the non-transactional one otherwise.
pub(crate) fn select_send_store(
    message_repo: &Arc<dyn MessageRepository>,
    updates_manager: &Arc<UpdatesManager>,
) -> Arc<dyn SendStore> {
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

/// Recipients without the sender, ascending, without duplicates.
fn sorted_recipients(sender_id: i64, recipients: &[i64]) -> Vec<i64> {
    let mut users: Vec<i64> = recipients
        .iter()
        .copied()
        .filter(|u| *u != sender_id)
        .collect();
    users.sort_unstable();
    users.dedup();
    users
}

/// Store for backends that cannot share one transaction (memory, cached or Redis counters, Scylla, tests).
pub(crate) struct NonTransactionalSendStore {
    message_repo: Arc<dyn MessageRepository>,
    updates_manager: Arc<UpdatesManager>,
}

impl NonTransactionalSendStore {
    /// Stores the messages with the given ids. Returns the first ids when every message is a retry.
    fn store_messages(
        &self,
        plan: &SendPlan<'_>,
        ids: &[i64],
    ) -> ProtocolResult<Option<SendOutcome>> {
        let mut duplicates = Vec::new();
        for (message, id) in plan.messages.iter().zip(ids) {
            let message = with_protocol_message_id(message.clone(), *id);
            let new_id = message.id;
            let stored = block_on_repo(self.message_repo.create(message))?;
            if stored.id != new_id {
                duplicates.push((
                    stored.protocol_message_id.map(i64::from).unwrap_or(*id),
                    stored.created_at.timestamp(),
                ));
            }
        }
        match duplicates.len() {
            0 => Ok(None),
            n if n == plan.messages.len() => {
                debug!(
                    app_id = plan.app_id,
                    sender_id = plan.sender_id,
                    "send dedup: idempotent retry (non-transactional)"
                );
                let date = duplicates[0].1;
                Ok(Some(SendOutcome::Duplicate {
                    message_ids: duplicates.into_iter().map(|d| d.0).collect(),
                    date,
                }))
            }
            _ => Err(ProtocolError::RpcError {
                code: 409,
                message: "REQUEST_CONFLICT: part of the client message ids were already used"
                    .to_string(),
            }),
        }
    }

    /// Writes and publishes the update of one user target.
    fn write_user_update(
        &self,
        plan: &SendPlan<'_>,
        user_id: i64,
        device_id: i64,
        state: UpdateStateSnapshot,
        message_id: i64,
    ) -> ProtocolResult<WrittenUpdate> {
        let update = (plan.build_update)(&UpdateTarget {
            user_id,
            message_id,
            pts: state.pts,
            date: state.date,
        });
        let written = self
            .updates_manager
            .try_write_pts_update(
                plan.app_id,
                user_id,
                device_id,
                state.pts,
                state.seq,
                update.clone(),
            )
            .map_err(|e| ProtocolError::InternalError(format!("write pts update: {e}")))?;
        let message = match build_write_pts_event(
            written.app_id,
            user_id,
            written.device_id,
            written.pts,
            written.seq,
            update,
        ) {
            UpdatesEvent::WritePts(message) => message,
            _ => unreachable!("build_write_pts_event must return WritePts"),
        };
        Ok(WrittenUpdate {
            user_id,
            pts: written.pts,
            seq: written.seq,
            message,
        })
    }

    fn accept_users(&self, plan: &SendPlan<'_>, recipients: &[i64]) -> ProtocolResult<SendOutcome> {
        let next_state = |user_id: i64| {
            self.updates_manager
                .try_next_user_state_for_app(plan.app_id, user_id)
                .map_err(|e| ProtocolError::InternalError(format!("allocate pts: {e}")))
        };
        let sender_states = (0..plan.messages.len())
            .map(|_| next_state(plan.sender_id))
            .collect::<ProtocolResult<Vec<_>>>()?;
        let ids: Vec<i64> = sender_states.iter().map(|s| s.pts).collect();
        if let Some(duplicate) = self.store_messages(plan, &ids)? {
            return Ok(duplicate);
        }
        let last = *sender_states
            .last()
            .ok_or_else(|| ProtocolError::InternalError("empty send".into()))?;
        let mut updates = vec![self.write_user_update(
            plan,
            plan.sender_id,
            plan.sender_device_id,
            last,
            ids[0],
        )?];
        for user_id in sorted_recipients(plan.sender_id, recipients) {
            let state = next_state(user_id)?;
            updates.push(self.write_user_update(plan, user_id, 0, state, ids[0])?);
        }
        Ok(SendOutcome::Accepted {
            message_ids: ids,
            updates,
            publish_pending: false,
        })
    }

    fn accept_channel(&self, plan: &SendPlan<'_>, channel_id: i64) -> ProtocolResult<SendOutcome> {
        let states = (0..plan.messages.len())
            .map(|_| {
                self.updates_manager
                    .try_next_channel_state_for_app(plan.app_id, channel_id)
                    .map_err(|e| ProtocolError::InternalError(format!("allocate channel pts: {e}")))
            })
            .collect::<ProtocolResult<Vec<ChannelStateSnapshot>>>()?;
        let ids: Vec<i64> = states.iter().map(|s| s.pts).collect();
        if let Some(duplicate) = self.store_messages(plan, &ids)? {
            return Ok(duplicate);
        }
        let last = *states
            .last()
            .ok_or_else(|| ProtocolError::InternalError("empty send".into()))?;
        let update = (plan.build_update)(&UpdateTarget {
            user_id: 0,
            message_id: ids[0],
            pts: last.pts,
            date: last.date,
        });
        // Not transactional: this writer logs its own storage failures (legacy behaviour of non-PG backends).
        self.updates_manager.record_channel_update_for_app_device(
            plan.app_id,
            channel_id,
            plan.sender_device_id,
            last.pts,
            0,
            update.clone(),
        );
        let message = match build_write_channel_event(
            plan.app_id,
            channel_id,
            plan.sender_device_id,
            last.pts,
            0,
            update,
        ) {
            UpdatesEvent::WriteChannel(message) => message,
            _ => unreachable!("build_write_channel_event must return WriteChannel"),
        };
        Ok(SendOutcome::Accepted {
            message_ids: ids,
            updates: vec![WrittenUpdate {
                user_id: 0,
                pts: last.pts,
                seq: 0,
                message,
            }],
            publish_pending: false,
        })
    }
}

impl SendStore for NonTransactionalSendStore {
    fn accept(&self, plan: &SendPlan<'_>) -> ProtocolResult<SendOutcome> {
        if plan.messages.is_empty() {
            return Err(ProtocolError::InternalError(
                "send plan without messages".to_string(),
            ));
        }
        match &plan.target {
            SendTarget::Users { recipients } => self.accept_users(plan, recipients),
            SendTarget::Channel { channel_id } => self.accept_channel(plan, *channel_id),
        }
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

    /// Marker of a concurrent retry that committed first; the transaction rolls back and the send is retried.
    const RACE: &str = "SEND_DEDUP_RACE";

    /// One PostgreSQL transaction per send (see the module docs).
    pub(crate) struct DieselSendStore {
        pub(super) pool: crate::db::DbPool,
    }

    impl SendStore for DieselSendStore {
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
            let message = match build_write_pts_event(app_id, user_id, device_id, pts, seq, update)
            {
                UpdatesEvent::WritePts(message) => message,
                _ => unreachable!("build_write_pts_event must return WritePts"),
            };
            // Pts-less notifications (`UpdatePtsChanged`) were never part of the update log.
            if message.pts_count > 0 {
                append_pts_message_on(c, user_key(user_id), &message)?;
            }
            updates.push(WrittenUpdate {
                user_id,
                pts,
                seq,
                message,
            });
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
        let message = match build_write_channel_event(
            app_id,
            channel_id,
            plan.sender_device_id.max(0),
            pts,
            0,
            update,
        ) {
            UpdatesEvent::WriteChannel(message) => message,
            _ => unreachable!("build_write_channel_event must return WriteChannel"),
        };
        // The channel log only takes channel-class updates (same rule as `record_channel_update_for_app_device`);
        // `UpdateChannelTooLong` is unclassified, so a plain channel send stores the message and its pts only.
        if delivery_class_for_update(&message.update) == UpdateDeliveryClass::ChannelPts {
            append_channel_message_on(c, key, &message)?;
        }
        info!(
            app_id,
            channel_id,
            messages = count,
            "channel send accepted in one transaction"
        );
        Ok(SendOutcome::Accepted {
            message_ids: ids,
            updates: vec![WrittenUpdate {
                user_id: 0,
                pts,
                seq: 0,
                message,
            }],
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
