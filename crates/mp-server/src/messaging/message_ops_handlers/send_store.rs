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
    use crate::updates::backends::diesel_unified_backend::{
        append_channel_message_on, append_pts_message_on, next_counter_on,
        ACCOUNT_SEQ_COUNTERS_TABLE, PTS_COUNTERS_TABLE,
    };
    use crate::updates::manager::normalize_app_id;
    use crate::updates::types::{UpdateMessage, UpdatePartitionKey};
    use mp_im::routing::send::store::transaction::{
        accept_in_transaction, accept_with_concurrent_retry, PriorTransactionSend, SendTransaction,
        TransactionSendError,
    };

    /// Runs each batch attempt within one PostgreSQL tenant transaction.
    pub(crate) struct DieselSendStore {
        pub(super) pool: crate::db::DbPool,
    }

    /// Carries typed send failures through Diesel's transaction and rollback boundary.
    struct PgSendFailure(TransactionSendError<ProtocolError>);

    impl From<diesel::result::Error> for PgSendFailure {
        fn from(error: diesel::result::Error) -> Self {
            Self(TransactionSendError::Storage(map_repository_error(
                error.into(),
            )))
        }
    }

    impl SharedSendStore<NewMessageEntity> for DieselSendStore {
        fn accept(&self, plan: &SendPlan<'_>) -> ProtocolResult<SendOutcome> {
            if plan.messages.is_empty() {
                return Err(ProtocolError::InternalError(
                    "send plan without messages".into(),
                ));
            }
            let prepared = plan
                .messages
                .iter()
                .map(|message| DieselMessageRepository::prepare(message.clone()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_repository_error)?;
            let result = accept_with_concurrent_retry(plan.app_id, plan.sender_id, || {
                let mut conn = self.pool.get().map_err(|error| {
                    TransactionSendError::Storage(ProtocolError::InternalError(format!(
                        "send store connection: {error}"
                    )))
                })?;
                mp_im::tenancy::run_for_app(
                    &mut conn,
                    plan.app_id,
                    |app_id| {
                        PgSendFailure(TransactionSendError::Storage(map_repository_error(
                            RepositoryError::Validation(format!(
                                "app_id {app_id} is not bound to a tenant"
                            )),
                        )))
                    },
                    |conn, tenant_id| {
                        accept_in_transaction(
                            &mut PgSendTransaction { conn, tenant_id },
                            plan,
                            normalize_app_id(plan.app_id),
                            prepared.clone(),
                        )
                        .map_err(PgSendFailure)
                    },
                )
                .map_err(|error| error.0)
            });
            result.map_err(|error| {
                let error = map_send_failure(error);
                error!(app_id = plan.app_id, sender_id = plan.sender_id, error = %error, "send transaction rolled back");
                error
            })
        }
    }

    /// Maps the shared outcome to the platform's legacy RPC errors.
    fn map_send_failure(error: TransactionSendError<ProtocolError>) -> ProtocolError {
        match error {
            TransactionSendError::Storage(error) => error,
            TransactionSendError::Conflict(detail) => map_repository_error(
                RepositoryError::AlreadyExists(format!("REQUEST_CONFLICT: {detail}")),
            ),
            TransactionSendError::ConcurrentRetry => {
                ProtocolError::InternalError("send dedup race did not settle".into())
            }
            TransactionSendError::MessageIdOverflow(id) => map_repository_error(
                RepositoryError::Validation(format!("message id {id} exceeds int32")),
            ),
            TransactionSendError::InvalidPlan(message) => {
                map_repository_error(RepositoryError::Internal(message.into()))
            }
        }
    }

    /// Binds each shared storage operation to the same transaction and tenant.
    struct PgSendTransaction<'a> {
        conn: &'a mut diesel::PgConnection,
        tenant_id: uuid::Uuid,
    }

    impl SendTransaction<PreparedMessage> for PgSendTransaction<'_> {
        type Error = ProtocolError;

        /// Checks for a previously committed message under the original client key.
        fn find_prior(
            &mut self,
            app_id: i64,
            message: &PreparedMessage,
        ) -> ProtocolResult<Option<PriorTransactionSend>> {
            let prior = DieselMessageRepository::find_send_dedup(
                self.conn,
                app_id,
                message.sender(),
                message.client_message_id(),
            )
            .map_err(map_repository_error)?;
            Ok(prior.map(|prior| PriorTransactionSend {
                message: ExistingSendMessage {
                    id: i64::from(prior.protocol_message_id),
                    date: prior.accepted_at.timestamp(),
                },
                same_content: prior.content_hash.as_slice() == message.content_hash(),
            }))
        }

        /// Advances the PTS counter inside the current transaction.
        fn next_pts(&mut self, key: UpdatePartitionKey) -> ProtocolResult<i64> {
            next_counter_on(self.conn, PTS_COUNTERS_TABLE, key)
                .map_err(|error| map_repository_error(error.into()))
        }

        /// Advances the account SEQ counter inside the current transaction.
        fn next_account_seq(&mut self, key: UpdatePartitionKey) -> ProtocolResult<i64> {
            next_counter_on(self.conn, ACCOUNT_SEQ_COUNTERS_TABLE, key)
                .map_err(|error| map_repository_error(error.into()))
        }

        /// Delegates message, dedup and outbox writes to the native repository.
        fn insert_message(
            &mut self,
            mut message: PreparedMessage,
            id: i32,
        ) -> ProtocolResult<bool> {
            message.set_protocol_message_id(id);
            let proposed_id = message.id();
            let stored = DieselMessageRepository::accept_in_tx(self.conn, message, self.tenant_id)
                .map_err(map_repository_error)?;
            Ok(stored.id == proposed_id)
        }

        /// Appends to the appropriate PTS log in the same transaction.
        fn append_update(
            &mut self,
            key: UpdatePartitionKey,
            update: &UpdateMessage,
        ) -> ProtocolResult<()> {
            let stored = match key {
                UpdatePartitionKey::User { .. } => append_pts_message_on(self.conn, key, update),
                UpdatePartitionKey::Channel { .. } => {
                    append_channel_message_on(self.conn, key, update)
                }
                _ => {
                    return Err(ProtocolError::InternalError(
                        "invalid send update partition".into(),
                    ))
                }
            };
            stored.map_err(|error| map_repository_error(error.into()))
        }
    }
}
