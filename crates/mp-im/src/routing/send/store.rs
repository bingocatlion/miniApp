//! Storage contracts and compatibility send sequencing.

pub mod transaction;

use im_protocol::protocol::UkUpdate;
use im_protocol::{ProtocolError, ProtocolResult};

use super::{SendOutcome, SendTarget, UpdateBuilder, UpdateTarget, WrittenUpdate};
use crate::routing::update_state::ChannelStateSnapshot;
use crate::updates::types::{UpdateStateSnapshot, WritePtsResult};
use crate::updates::write::{build_account_pts_message, build_channel_pts_message};

/// A compatibility send with host-native messages in request order.
pub struct SendPlan<'a, Message> {
    /// Protocol application of the send.
    pub app_id: i64,
    /// Protocol account sending every message in the plan.
    pub sender_id: i64,
    /// Originating device for the sender's update or the channel update.
    pub sender_device_id: i64,
    /// The account or channel streams affected by this send.
    pub target: SendTarget,
    /// The original message batch, with the host's client deduplication keys.
    pub messages: Vec<Message>,
    /// Projects the update after the storage backend assigns its position.
    pub build_update: &'a UpdateBuilder<'a>,
}

/// Accepts a prepared send using the configured message and update stores.
pub trait SendStore<Message>: Send + Sync {
    /// Writes the send or returns the positions of an earlier idempotent request.
    fn accept(&self, plan: &SendPlan<'_, Message>) -> ProtocolResult<SendOutcome>;
}

/// Positions of a previously accepted message returned by repository deduplication.
pub struct ExistingSendMessage {
    pub id: i64,
    pub date: i64,
}

/// Storage operations available when messages and counters cannot share a transaction.
pub trait NonTransactionalSendBackend<Message> {
    /// Advances the account state in the send's application.
    fn next_user_state(&self, app_id: i64, user_id: i64) -> ProtocolResult<UpdateStateSnapshot>;

    /// Advances the channel state in the send's application.
    fn next_channel_state(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> ProtocolResult<ChannelStateSnapshot>;

    /// Writes one message, returning its earlier positions when the repository deduplicates it.
    fn write_message(
        &self,
        message: &Message,
        id: i64,
    ) -> ProtocolResult<Option<ExistingSendMessage>>;

    /// Writes and publishes an account update at the allocated state.
    fn write_user_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        state: UpdateStateSnapshot,
        update: UkUpdate,
    ) -> ProtocolResult<WritePtsResult>;

    /// Records the compatibility channel update using the backend's channel delivery policy.
    fn write_channel_update(
        &self,
        app_id: i64,
        channel_id: i64,
        device_id: i64,
        pts: i64,
        update: UkUpdate,
    );
}

/// Accepts a send using compatibility repositories with separate message and Updates writes.
pub fn accept_non_transactional<Message>(
    backend: &impl NonTransactionalSendBackend<Message>,
    plan: &SendPlan<'_, Message>,
) -> ProtocolResult<SendOutcome> {
    if plan.messages.is_empty() {
        return Err(ProtocolError::InternalError(
            "send plan without messages".into(),
        ));
    }
    match &plan.target {
        SendTarget::Users { recipients } => accept_users(backend, plan, recipients),
        SendTarget::Channel { channel_id } => accept_channel(backend, plan, *channel_id),
    }
}

/// Returns distinct recipients in ascending order, excluding the sender's own update.
pub fn sorted_recipients(sender_id: i64, recipients: &[i64]) -> Vec<i64> {
    let mut users: Vec<i64> = recipients
        .iter()
        .copied()
        .filter(|user_id| *user_id != sender_id)
        .collect();
    users.sort_unstable();
    users.dedup();
    users
}

/// Builds the committed account event using the backend's final PTS and SEQ.
pub fn account_written_update(position: WritePtsResult, update: UkUpdate) -> WrittenUpdate {
    let WritePtsResult {
        app_id,
        user_id,
        device_id,
        pts,
        seq,
    } = position;
    WrittenUpdate {
        user_id,
        pts,
        seq,
        message: build_account_pts_message(app_id, user_id, device_id, pts, seq, update),
    }
}

/// Builds a channel write at its committed PTS. Channel updates have no account SEQ.
pub fn channel_written_update(
    app_id: i64,
    channel_id: i64,
    device_id: i64,
    pts: i64,
    update: UkUpdate,
) -> WrittenUpdate {
    WrittenUpdate {
        user_id: 0,
        pts,
        seq: 0,
        message: build_channel_pts_message(app_id, channel_id, device_id, pts, 0, update),
    }
}

/// Writes messages in request order and classifies duplicates before writing any updates.
fn write_messages<Message>(
    backend: &impl NonTransactionalSendBackend<Message>,
    plan: &SendPlan<'_, Message>,
    ids: &[i64],
) -> ProtocolResult<Option<SendOutcome>> {
    let mut duplicates = Vec::new();
    for (message, id) in plan.messages.iter().zip(ids) {
        if let Some(existing) = backend.write_message(message, *id)? {
            duplicates.push(existing);
        }
    }
    match duplicates.len() {
        0 => Ok(None),
        count if count == plan.messages.len() => {
            tracing::debug!(
                app_id = plan.app_id,
                sender_id = plan.sender_id,
                count,
                "idempotent send retry in separate stores"
            );
            let date = duplicates[0].date;
            Ok(Some(SendOutcome::Duplicate {
                message_ids: duplicates.into_iter().map(|message| message.id).collect(),
                date,
            }))
        }
        _ => Err(ProtocolError::RpcError {
            code: 409,
            message: "REQUEST_CONFLICT: part of the client message ids were already used".into(),
        }),
    }
}

/// Persists the ordered batch before recording sender and recipient account updates.
fn accept_users<Message>(
    backend: &impl NonTransactionalSendBackend<Message>,
    plan: &SendPlan<'_, Message>,
    recipients: &[i64],
) -> ProtocolResult<SendOutcome> {
    let next_state = |user_id| backend.next_user_state(plan.app_id, user_id);
    let sender_states = (0..plan.messages.len())
        .map(|_| next_state(plan.sender_id))
        .collect::<ProtocolResult<Vec<_>>>()?;
    let ids: Vec<_> = sender_states.iter().map(|state| state.pts).collect();
    if let Some(retry) = write_messages(backend, plan, &ids)? {
        return Ok(retry);
    }
    let last = *sender_states
        .last()
        .ok_or_else(|| ProtocolError::InternalError("empty send".into()))?;
    let mut updates = vec![write_user_update(
        backend,
        plan,
        plan.sender_id,
        plan.sender_device_id,
        last,
        ids[0],
    )?];
    for user_id in sorted_recipients(plan.sender_id, recipients) {
        updates.push(write_user_update(
            backend,
            plan,
            user_id,
            0,
            next_state(user_id)?,
            ids[0],
        )?);
    }
    Ok(SendOutcome::Accepted {
        message_ids: ids,
        updates,
        publish_pending: false,
    })
}

/// Records one update using the already allocated account state and the first message ID.
fn write_user_update<Message>(
    backend: &impl NonTransactionalSendBackend<Message>,
    plan: &SendPlan<'_, Message>,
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
    let written =
        backend.write_user_update(plan.app_id, user_id, device_id, state, update.clone())?;
    Ok(account_written_update(
        WritePtsResult { user_id, ..written },
        update,
    ))
}

/// Persists the channel batch before recording one update at its final allocated PTS.
fn accept_channel<Message>(
    backend: &impl NonTransactionalSendBackend<Message>,
    plan: &SendPlan<'_, Message>,
    channel_id: i64,
) -> ProtocolResult<SendOutcome> {
    let states = (0..plan.messages.len())
        .map(|_| backend.next_channel_state(plan.app_id, channel_id))
        .collect::<ProtocolResult<Vec<_>>>()?;
    let ids: Vec<_> = states.iter().map(|state| state.pts).collect();
    if let Some(retry) = write_messages(backend, plan, &ids)? {
        return Ok(retry);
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
    backend.write_channel_update(
        plan.app_id,
        channel_id,
        plan.sender_device_id,
        last.pts,
        update.clone(),
    );
    Ok(SendOutcome::Accepted {
        message_ids: ids,
        updates: vec![channel_written_update(
            plan.app_id,
            channel_id,
            plan.sender_device_id,
            last.pts,
            update,
        )],
        publish_pending: false,
    })
}
