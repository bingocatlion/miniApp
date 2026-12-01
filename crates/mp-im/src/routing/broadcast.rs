//! Compatibility notice preparation and application-scoped fanout.

use im_protocol::protocol::{
    peer, uk_message, uk_update, uk_updates, MessageZymixCtor, Peer, PeerChannelCtor, PeerUserCtor,
    UkMessage, UkUpdate, UkUpdates, UpdateNewChannelMessageCtor, UpdateNewMessageCtor, UpdatesCtor,
};
use im_protocol::server::{MessageServer, ServerStorage};
use im_protocol::{ProtocolError, ProtocolResult};

use super::router::PreparedUserDelivery;
use super::topic::ChannelTopic;
use super::update_state::{ChannelStateSnapshot, UpdateStateSnapshot};

/// Supplies the counters and difference queues used by compatibility notices.
pub trait NoticeUpdates {
    /// Allocates one account PTS and sequence in the given application.
    fn allocate_account(&self, app_id: i64, user_id: i64) -> ProtocolResult<UpdateStateSnapshot>;

    /// Records the notice in the same account partition used for allocation.
    fn record_account(
        &self,
        app_id: i64,
        user_id: i64,
        state: UpdateStateSnapshot,
        update: UkUpdate,
    );

    /// Allocates one channel PTS in the given application.
    fn allocate_channel(&self, topic: ChannelTopic) -> ProtocolResult<ChannelStateSnapshot>;

    /// Records the notice in the same channel partition used for allocation.
    fn record_channel(&self, topic: ChannelTopic, pts: i64, update: UkUpdate);
}

/// Records an account notice and builds its reusable delivery packet.
pub fn prepare_user_notice(
    store: &impl NoticeUpdates,
    app_id: i64,
    user_id: i64,
    content: &str,
) -> ProtocolResult<PreparedUserDelivery> {
    if app_id <= 0 {
        return Err(ProtocolError::InternalError(
            "app_id must be positive".into(),
        ));
    }
    let state = store.allocate_account(app_id, user_id)?;
    let pts = legacy_value(state.pts);
    let date = legacy_value(state.date);
    let message = notice_message(
        peer::Kind::PeerUser(PeerUserCtor {
            user_id,
            app_id: None,
        }),
        pts,
        date,
        content,
    );
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: Some(message),
            pts,
            pts_count: 1,
        })),
    };
    let updates = notice_batch(update.clone(), date, legacy_value(state.seq));
    store.record_account(app_id, user_id, state, update);
    tracing::debug!(
        app_id,
        user_id,
        pts = state.pts,
        seq = state.seq,
        "prepared account notice"
    );
    Ok(PreparedUserDelivery {
        app_id,
        protocol_user_id: user_id,
        updates,
    })
}

/// Records and delivers account notices within one application.
pub async fn broadcast_user_notices<S: ServerStorage>(
    server: &MessageServer<S>,
    store: &impl NoticeUpdates,
    app_id: i64,
    user_ids: &[i64],
    content: &str,
) -> ProtocolResult<usize> {
    let mut reached = 0;
    for &user_id in user_ids {
        let delivery = prepare_user_notice(store, app_id, user_id, content)?;
        match server
            .broadcast_update_to_user_for_app_with_msg_ids(
                delivery.protocol_user_id,
                delivery.app_id,
                delivery.updates,
            )
            .await
        {
            Ok(devices) => reached += usize::from(devices > 0),
            Err(error) => {
                tracing::warn!(app_id, user_id, %error, "account notice broadcast failed")
            }
        }
    }
    tracing::debug!(
        app_id,
        reached,
        requested = user_ids.len(),
        "account notice broadcast finished"
    );
    Ok(reached)
}

/// Records one channel update and delivers it within the channel's application.
pub async fn broadcast_channel_notice<S: ServerStorage>(
    server: &MessageServer<S>,
    store: &impl NoticeUpdates,
    topic: ChannelTopic,
    user_ids: &[i64],
    content: &str,
) -> ProtocolResult<usize> {
    let ChannelTopic { app_id, channel_id } = topic;
    if ChannelTopic::new(app_id, channel_id).is_none() {
        return Err(ProtocolError::InternalError(
            "app_id and channel_id must be positive".into(),
        ));
    }
    let state = store.allocate_channel(topic)?;
    let pts = legacy_value(state.pts);
    let date = legacy_value(state.date);
    let message = notice_message(
        peer::Kind::PeerChannel(PeerChannelCtor {
            channel_id,
            app_id: Some(app_id),
        }),
        pts,
        date,
        content,
    );
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewChannelMessage(
            UpdateNewChannelMessageCtor {
                message: Some(message),
                pts,
                pts_count: 1,
            },
        )),
    };
    let updates = notice_batch(update.clone(), date, 0);
    store.record_channel(topic, state.pts, update);

    let mut reached = 0;
    for &user_id in user_ids {
        match server
            .broadcast_update_to_user_for_app(user_id, app_id, updates.clone())
            .await
        {
            Ok(connections) => reached += usize::from(connections > 0),
            Err(error) => {
                tracing::warn!(app_id, channel_id, user_id, %error, "channel notice broadcast failed")
            }
        }
    }
    tracing::debug!(
        app_id,
        channel_id,
        pts = state.pts,
        reached,
        requested = user_ids.len(),
        "channel notice broadcast finished"
    );
    Ok(reached)
}

/// Creates the legacy notice payload addressed to the selected peer.
fn notice_message(peer: peer::Kind, id: i32, date: i32, content: &str) -> UkMessage {
    UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id,
            from_id: None,
            peer_id: Some(Peer { kind: Some(peer) }),
            date,
            payload: content.to_owned(),
        })),
    }
}

/// Wraps one notice in a compatibility batch.
fn notice_batch(update: UkUpdate, date: i32, seq: i32) -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![update],
            users: Vec::new(),
            chats: Vec::new(),
            date,
            seq,
        })),
    }
}

/// Narrows a cursor only at the compatibility wire boundary.
fn legacy_value(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
