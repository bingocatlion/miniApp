//! Storage-independent rules for accepting a send within one tenant transaction.

use super::{
    account_written_update, channel_written_update, sorted_recipients, ExistingSendMessage,
    SendOutcome, SendPlan, SendTarget, UpdateTarget,
};
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, WritePtsResult};
use crate::updates::write::{delivery_class_for_update, UpdateDeliveryClass};

/// An earlier message and whether it matches the current request's content.
pub struct PriorTransactionSend {
    pub message: ExistingSendMessage,
    pub same_content: bool,
}

/// Failures returned to the host so it can roll back the transaction before retrying.
#[derive(Debug)]
pub enum TransactionSendError<E> {
    Storage(E),
    Conflict(&'static str),
    ConcurrentRetry,
    MessageIdOverflow(i64),
    InvalidPlan(&'static str),
}

/// Database operations on the same open transaction throughout a send attempt.
pub trait SendTransaction<Prepared> {
    type Error;

    /// Looks up the scoped client key and compares the prepared content with the stored hash.
    fn find_prior(
        &mut self,
        app_id: i64,
        message: &Prepared,
    ) -> Result<Option<PriorTransactionSend>, Self::Error>;

    /// Locks and advances a PTS counter in the given partition.
    fn next_pts(&mut self, key: UpdatePartitionKey) -> Result<i64, Self::Error>;

    /// Advances the account's sequence counter.
    fn next_account_seq(&mut self, key: UpdatePartitionKey) -> Result<i64, Self::Error>;

    /// Persists message, deduplication key and outbox. Returns false if an earlier commit won.
    fn insert_message(&mut self, message: Prepared, id: i32) -> Result<bool, Self::Error>;

    /// Appends one durable update in the same transaction.
    fn append_update(
        &mut self,
        key: UpdatePartitionKey,
        update: &UpdateMessage,
    ) -> Result<(), Self::Error>;
}

/// Applies the shared ordering and idempotency rules inside an open transaction.
pub fn accept_in_transaction<Message, Prepared, Tx: SendTransaction<Prepared>>(
    tx: &mut Tx,
    plan: &SendPlan<'_, Message>,
    storage_app_id: i64,
    prepared: Vec<Prepared>,
) -> Result<SendOutcome, TransactionSendError<Tx::Error>> {
    if prepared.is_empty() || prepared.len() != plan.messages.len() {
        return Err(TransactionSendError::InvalidPlan(
            "invalid prepared send batch",
        ));
    }
    if let Some(retry) = find_retry(tx, plan.app_id, &prepared)? {
        return Ok(retry);
    }
    match &plan.target {
        SendTarget::Users { recipients } => {
            accept_users(tx, plan, storage_app_id, recipients, prepared)
        }
        SendTarget::Channel { channel_id } => {
            accept_channel(tx, plan, storage_app_id, *channel_id, prepared)
        }
    }
}

/// Starts at most two fresh transactions, and only retries a dedup race that rolled back.
pub fn accept_with_concurrent_retry<E>(
    app_id: i64,
    sender_id: i64,
    mut attempt: impl FnMut() -> Result<SendOutcome, TransactionSendError<E>>,
) -> Result<SendOutcome, TransactionSendError<E>> {
    for attempt_number in 0..2 {
        match attempt() {
            Err(TransactionSendError::ConcurrentRetry) => {
                tracing::debug!(
                    app_id,
                    sender_id,
                    attempt = attempt_number,
                    "send dedup race"
                );
            }
            result => return result,
        }
    }
    Err(TransactionSendError::ConcurrentRetry)
}

/// Reads all prior client keys before distinguishing new, duplicate and conflicting sends.
fn find_retry<Prepared, Tx: SendTransaction<Prepared>>(
    tx: &mut Tx,
    app_id: i64,
    prepared: &[Prepared],
) -> Result<Option<SendOutcome>, TransactionSendError<Tx::Error>> {
    let priors = prepared
        .iter()
        .map(|message| tx.find_prior(app_id, message))
        .collect::<Result<Vec<_>, _>>()
        .map_err(TransactionSendError::Storage)?;
    if priors.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut ids = Vec::with_capacity(prepared.len());
    let mut date = 0;
    for prior in priors {
        let Some(prior) = prior else {
            tracing::info!(app_id, "send conflict: partial retry");
            return Err(TransactionSendError::Conflict(
                "part of the client message ids were already used",
            ));
        };
        if !prior.same_content {
            tracing::info!(
                app_id,
                "send conflict: client key reused with different content"
            );
            return Err(TransactionSendError::Conflict(
                "client_message_id already used with different content",
            ));
        }
        if ids.is_empty() {
            date = prior.message.date;
        }
        ids.push(prior.message.id);
    }
    tracing::debug!(app_id, messages = ids.len(), "idempotent send retry");
    Ok(Some(SendOutcome::Duplicate {
        message_ids: ids,
        date,
    }))
}

/// Allocates consecutive positions inside one counter partition.
fn allocate_pts<Prepared, Tx: SendTransaction<Prepared>>(
    tx: &mut Tx,
    key: UpdatePartitionKey,
    count: usize,
) -> Result<Vec<i64>, TransactionSendError<Tx::Error>> {
    (0..count)
        .map(|_| tx.next_pts(key).map_err(TransactionSendError::Storage))
        .collect()
}

/// Stores messages in request order. Losing a dedup race requires rolling back every write.
fn store_messages<Prepared, Tx: SendTransaction<Prepared>>(
    tx: &mut Tx,
    prepared: Vec<Prepared>,
    ids: &[i64],
) -> Result<(), TransactionSendError<Tx::Error>> {
    for (message, id) in prepared.into_iter().zip(ids.iter().copied()) {
        let protocol_id =
            i32::try_from(id).map_err(|_| TransactionSendError::MessageIdOverflow(id))?;
        if !tx
            .insert_message(message, protocol_id)
            .map_err(TransactionSendError::Storage)?
        {
            return Err(TransactionSendError::ConcurrentRetry);
        }
    }
    Ok(())
}

/// Locks account counters in ascending order, then persists messages and delivery updates.
fn accept_users<Message, Prepared, Tx: SendTransaction<Prepared>>(
    tx: &mut Tx,
    plan: &SendPlan<'_, Message>,
    app_id: i64,
    recipients: &[i64],
    prepared: Vec<Prepared>,
) -> Result<SendOutcome, TransactionSendError<Tx::Error>> {
    let date = chrono::Utc::now().timestamp();
    let count = prepared.len();
    let user_key = |user_id| UpdatePartitionKey::User { app_id, user_id };
    let mut users = sorted_recipients(plan.sender_id, recipients);
    let sender_position = users.partition_point(|user_id| *user_id < plan.sender_id);
    users.insert(sender_position, plan.sender_id);
    let mut allocated = Vec::with_capacity(users.len());
    let mut ids = Vec::new();
    for user_id in users {
        let is_sender = user_id == plan.sender_id;
        let key = user_key(user_id);
        let values = allocate_pts(tx, key, if is_sender { count } else { 1 })?;
        let seq = tx
            .next_account_seq(key)
            .map_err(TransactionSendError::Storage)?;
        let pts = *values
            .last()
            .ok_or(TransactionSendError::InvalidPlan("no pts allocated"))?;
        if is_sender {
            ids = values;
        }
        let device_id = if is_sender {
            plan.sender_device_id.max(0)
        } else {
            0
        };
        allocated.push(WritePtsResult {
            app_id,
            user_id,
            device_id,
            pts,
            seq,
        });
    }
    store_messages(tx, prepared, &ids)?;

    let mut updates = Vec::with_capacity(allocated.len());
    for position in allocated {
        let update = (plan.build_update)(&UpdateTarget {
            user_id: position.user_id,
            message_id: ids[0],
            pts: position.pts,
            date,
        });
        let written = account_written_update(position, update);
        if written.message.pts_count > 0 {
            tx.append_update(user_key(written.user_id), &written.message)
                .map_err(TransactionSendError::Storage)?;
        }
        updates.push(written);
    }
    updates[..=sender_position].rotate_right(1);
    tracing::info!(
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

/// Persists channel messages and any channel-class update at the final batch position.
fn accept_channel<Message, Prepared, Tx: SendTransaction<Prepared>>(
    tx: &mut Tx,
    plan: &SendPlan<'_, Message>,
    app_id: i64,
    channel_id: i64,
    prepared: Vec<Prepared>,
) -> Result<SendOutcome, TransactionSendError<Tx::Error>> {
    let date = chrono::Utc::now().timestamp();
    let count = prepared.len();
    let key = UpdatePartitionKey::Channel { app_id, channel_id };
    let ids = allocate_pts(tx, key, count)?;
    store_messages(tx, prepared, &ids)?;
    let pts = *ids.last().ok_or(TransactionSendError::InvalidPlan(
        "no channel pts allocated",
    ))?;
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
    if delivery_class_for_update(&written.message.update) == UpdateDeliveryClass::ChannelPts {
        tx.append_update(key, &written.message)
            .map_err(TransactionSendError::Storage)?;
    }
    tracing::info!(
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
