//! Publishes compatibility updates that have already committed.

use im_protocol::protocol::{uk_update, StateEntry, UkUpdate, UpdateStateCtor};

use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatesEvent, UpdatesStorageError,
};

use super::{delivery_class_for_update, UpdateDeliveryClass};

/// Connects committed Updates to the host's transport, retention, and legacy writers.
pub trait CommittedUpdatesHost {
    /// Publishes one account push and propagates a transport failure to the caller.
    fn publish_account_push(
        &self,
        notification: PushNotification,
    ) -> Result<(), UpdatesStorageError>;

    /// Publishes a compatibility channel or state event through the host's best-effort path.
    fn publish_best_effort(&self, event: UpdatesEvent);

    /// Checks retention for an account PTS after its publication step succeeds.
    fn retain_account_history(&self, app_id: i64, user_id: i64, pts: i64);

    /// Checks retention for a committed entry in an active channel.
    fn retain_channel_history(&self, app_id: i64, channel_id: i64, pts: i64);

    /// Handles a PTS-less account notification through the existing writer.
    fn record_unpositioned_account(&self, message: &UpdateMessage);
}

/// Applies the publication policy for a persisted compatibility update.
pub fn publish_committed_update(
    host: &impl CommittedUpdatesHost,
    message: &UpdateMessage,
) -> Result<(), UpdatesStorageError> {
    if let Some(channel_id) = message.channel_id {
        if delivery_class_for_update(&message.update) != UpdateDeliveryClass::ChannelPts {
            tracing::debug!(
                target: "updates.manager",
                app_id = message.app_id,
                channel_id,
                "committed channel update is not channel-class; nothing to publish"
            );
            return Ok(());
        }
        host.publish_best_effort(UpdatesEvent::WriteChannel(message.clone()));
        host.retain_channel_history(message.app_id, channel_id, message.pts);
    } else if message.pts_count > 0 {
        return publish_account_pts(host, message);
    } else {
        host.record_unpositioned_account(message);
    }
    Ok(())
}

/// Publishes a stored account PTS update and requests history retention on success.
pub fn publish_account_pts(
    host: &impl CommittedUpdatesHost,
    message: &UpdateMessage,
) -> Result<(), UpdatesStorageError> {
    host.publish_account_push(PushNotification {
        app_id: message.app_id,
        user_id: message.user_id,
        device_ids: Vec::new(),
        push_type: PushType::PtsUpdate,
        update_message: Some(message.clone()),
        seq: message.account_seq,
    })?;
    host.retain_account_history(message.app_id, message.user_id, message.pts);
    tracing::debug!(
        target: "updates.manager", app_id = message.app_id, user_id = message.user_id,
        pts = message.pts, "pts push published"
    );
    Ok(())
}

/// Wraps a committed account SEQ entry for the shared online delivery pipeline.
pub fn committed_account_state_message(
    app_id: i64,
    user_id: i64,
    entry: StateEntry,
) -> UpdateMessage {
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateState(UpdateStateCtor {
            entry: Some(entry),
        })),
    };
    UpdateMessage::with_legacy_defaults(app_id, None, user_id, 0, 0, 0, 0, update)
}

/// Builds an online-only notice for the SEQ entry committed by an account mutation.
pub fn committed_account_state_event(app_id: i64, user_id: i64, entry: StateEntry) -> UpdatesEvent {
    UpdatesEvent::PushNotification(PushNotification {
        app_id,
        user_id,
        device_ids: Vec::new(),
        push_type: PushType::Realtime,
        update_message: Some(committed_account_state_message(app_id, user_id, entry)),
        seq: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{UpdateDeleteChannelMessagesCtor, UpdatePtsChangedCtor};
    use std::cell::{Cell, RefCell};

    #[derive(Debug, PartialEq, Eq)]
    enum Action {
        AccountPush(i64, i64, i64, Option<i64>),
        AccountRetention(i64, i64, i64),
        ChannelWrite(i64, i64, i64),
        ChannelRetention(i64, i64, i64),
        Unpositioned(i64, i64, i64),
    }

    #[derive(Default)]
    struct Host {
        actions: RefCell<Vec<Action>>,
        fail_push: Cell<bool>,
    }

    impl CommittedUpdatesHost for Host {
        /// Asserts that a committed account update is carried by an account-wide PTS push.
        fn publish_account_push(
            &self,
            notification: PushNotification,
        ) -> Result<(), UpdatesStorageError> {
            assert_eq!(notification.push_type, PushType::PtsUpdate);
            assert!(notification.device_ids.is_empty());
            self.actions.borrow_mut().push(Action::AccountPush(
                notification.app_id,
                notification.user_id,
                notification.update_message.unwrap().pts,
                notification.seq,
            ));
            if self.fail_push.get() {
                return Err(UpdatesStorageError::Unavailable("test broker".into()));
            }
            Ok(())
        }

        /// Asserts that the host receives the original channel event in the committed partition.
        fn publish_best_effort(&self, event: UpdatesEvent) {
            let UpdatesEvent::WriteChannel(message) = event else {
                panic!("expected channel write");
            };
            self.actions.borrow_mut().push(Action::ChannelWrite(
                message.app_id,
                message.channel_id.unwrap(),
                message.pts,
            ));
        }

        /// Records the account history retention request.
        fn retain_account_history(&self, app_id: i64, user_id: i64, pts: i64) {
            self.actions
                .borrow_mut()
                .push(Action::AccountRetention(app_id, user_id, pts));
        }

        /// Records the channel history retention request.
        fn retain_channel_history(&self, app_id: i64, channel_id: i64, pts: i64) {
            self.actions
                .borrow_mut()
                .push(Action::ChannelRetention(app_id, channel_id, pts));
        }

        /// Records the scope and sender device supplied to the legacy writer.
        fn record_unpositioned_account(&self, message: &UpdateMessage) {
            self.actions.borrow_mut().push(Action::Unpositioned(
                message.app_id,
                message.user_id,
                message.device_id,
            ));
        }
    }

    /// Checks post-commit routing, original scopes, and retention ordering on success and failure.
    #[test]
    fn should_publish_committed_positions_without_duplicating_legacy_or_mismatched_events() {
        let host = Host::default();
        let mut account =
            UpdateMessage::with_legacy_defaults(9, None, 42, 7, 17, 0, 100, UkUpdate::default());
        account.account_seq = Some(12);
        publish_committed_update(&host, &account).unwrap();

        let channel = UpdateMessage {
            channel_id: Some(77),
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                    UpdateDeleteChannelMessagesCtor {
                        channel_id: 77,
                        messages: vec![1],
                        pts: 17,
                        pts_count: 1,
                    },
                )),
            },
            ..account.clone()
        };
        publish_committed_update(&host, &channel).unwrap();
        let zero = UpdateMessage {
            pts_count: 0,
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
            ..account.clone()
        };
        publish_committed_update(&host, &zero).unwrap();
        publish_committed_update(
            &host,
            &UpdateMessage {
                channel_id: Some(77),
                ..zero
            },
        )
        .unwrap();
        host.fail_push.set(true);
        assert!(
            matches!(publish_committed_update(&host, &account), Err(UpdatesStorageError::Unavailable(msg)) if msg == "test broker")
        );

        assert_eq!(
            host.actions.into_inner(),
            [
                Action::AccountPush(9, 42, 17, Some(12)),
                Action::AccountRetention(9, 42, 17),
                Action::ChannelWrite(9, 77, 17),
                Action::ChannelRetention(9, 77, 17),
                Action::Unpositioned(9, 42, 7),
                Action::AccountPush(9, 42, 17, Some(12)),
            ]
        );
    }
}
