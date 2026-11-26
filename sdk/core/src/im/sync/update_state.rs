use std::collections::HashMap;

use crate::lock::Mutex;
use im_protocol::protocol::{
    dialog, uk_update, uk_updates, updates_channel_difference, updates_difference, updates_state,
    UkUpdate, UkUpdates, UpdatesChannelDifference, UpdatesDifference, UpdatesGetDifferenceRequest,
    UpdatesState,
};
use im_protocol::{
    client::{StateManager, UpdateHandler, UpdateProcessor},
    error::{ProtocolError, ProtocolResult},
};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateApplyOutcome {
    Applied,
    GapDetected,
    NeedDifference,
    NeedChannelDifference,
}

/// Account-level positions stored by the synchronization engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpdatesStateSnapshot {
    pub pts: i64,
    pub qts: i64,
    pub date: i64,
    pub seq: i64,
}

impl UpdatesStateSnapshot {
    /// Builds a legacy difference request using the widths of its protobuf fields.
    pub fn legacy_difference_request(self) -> UpdatesGetDifferenceRequest {
        UpdatesGetDifferenceRequest {
            pts: legacy_position(self.pts),
            qts: legacy_position(self.qts),
            date: legacy_position(self.date),
            seq: self.seq,
            ..Default::default()
        }
    }
}

/// Projects a position to the signed 32-bit representation used by legacy protobuf fields.
fn legacy_position(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[derive(Debug, Clone, Default)]
pub struct UpdateStateMachine {
    state: UpdatesStateSnapshot,
    channel_pts: HashMap<i64, i32>,
}

impl UpdateStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> UpdatesStateSnapshot {
        self.state
    }

    /// Restores account positions from durable storage without passing through a legacy response.
    pub fn restore_account_state(&mut self, state: UpdatesStateSnapshot) {
        self.state = state;
    }

    pub fn channel_pts(&self, channel_id: i64) -> i32 {
        self.channel_pts.get(&channel_id).copied().unwrap_or(0)
    }

    /// Tracks protocol updates without applying the SDK store's account message cursor rules.
    pub fn apply_updates(&mut self, updates: &UkUpdates) -> UpdateApplyOutcome {
        self.apply_updates_with_message_pts(updates, false)
    }

    /// Checks live account message PTS after the SDK store has filtered covered messages.
    pub(crate) fn apply_live_updates(&mut self, updates: &UkUpdates) -> UpdateApplyOutcome {
        self.apply_updates_with_message_pts(updates, true)
    }

    /// Applies a push using the caller's account message PTS policy.
    fn apply_updates_with_message_pts(
        &mut self,
        updates: &UkUpdates,
        check_message_pts: bool,
    ) -> UpdateApplyOutcome {
        match &updates.kind {
            Some(uk_updates::Kind::UpdatesTooLong(_)) => UpdateApplyOutcome::NeedDifference,
            Some(uk_updates::Kind::UpdateShortMessage(update)) => {
                self.apply_pts(update.pts, update.pts_count, i64::from(update.date))
            }
            Some(uk_updates::Kind::UpdateShortChatMessage(update)) => {
                self.apply_pts(update.pts, update.pts_count, i64::from(update.date))
            }
            Some(uk_updates::Kind::UpdateShortSentMessage(update)) => {
                self.apply_pts(update.pts, update.pts_count, i64::from(update.date))
            }
            Some(uk_updates::Kind::UpdateShort(update)) => self.apply_single_update(
                update.update.as_ref(),
                i64::from(update.date),
                check_message_pts,
            ),
            Some(uk_updates::Kind::UpdatesCombined(update)) => self.apply_seq_and_updates(
                Some(update.seq_start),
                update.seq,
                update.date,
                &update.updates,
                check_message_pts,
            ),
            Some(uk_updates::Kind::Updates(update)) => self.apply_seq_and_updates(
                None,
                update.seq,
                update.date,
                &update.updates,
                check_message_pts,
            ),
            None => UpdateApplyOutcome::Applied,
        }
    }

    /// Applies a difference page which supplies the resulting account message PTS in its state.
    pub fn apply_difference(&mut self, diff: &UpdatesDifference) -> UpdateApplyOutcome {
        match &diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(empty)) => {
                self.state.date = i64::from(empty.date);
                self.state.seq = i64::from(empty.seq);
                UpdateApplyOutcome::Applied
            }
            Some(updates_difference::Kind::UpdatesDifference(update)) => {
                let fallback_date = update
                    .state
                    .as_ref()
                    .and_then(|state| state.kind.as_ref())
                    .map(|state| match state {
                        updates_state::Kind::UpdatesState(inner) => i64::from(inner.date),
                    })
                    .unwrap_or(self.state.date);
                let updates_outcome =
                    self.apply_updates_list(&update.other_updates, fallback_date, false);
                if updates_outcome != UpdateApplyOutcome::Applied {
                    return updates_outcome;
                }
                self.apply_state(update.state.as_ref())
            }
            Some(updates_difference::Kind::UpdatesDifferenceSlice(update)) => {
                let fallback_date = update
                    .intermediate_state
                    .as_ref()
                    .and_then(|state| state.kind.as_ref())
                    .map(|state| match state {
                        updates_state::Kind::UpdatesState(inner) => i64::from(inner.date),
                    })
                    .unwrap_or(self.state.date);
                let updates_outcome =
                    self.apply_updates_list(&update.other_updates, fallback_date, false);
                if updates_outcome != UpdateApplyOutcome::Applied {
                    return updates_outcome;
                }

                let outcome = self.apply_state(update.intermediate_state.as_ref());
                if outcome == UpdateApplyOutcome::Applied {
                    UpdateApplyOutcome::NeedDifference
                } else {
                    outcome
                }
            }
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(update)) => {
                self.state.pts = i64::from(update.pts);
                UpdateApplyOutcome::NeedDifference
            }
            None => UpdateApplyOutcome::Applied,
        }
    }

    pub fn apply_channel_difference(
        &mut self,
        channel_id: i64,
        diff: &UpdatesChannelDifference,
    ) -> UpdateApplyOutcome {
        match &diff.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(empty)) => {
                self.channel_pts.insert(channel_id, empty.pts);
                UpdateApplyOutcome::Applied
            }
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(update)) => {
                self.channel_pts.insert(channel_id, update.pts);
                if update.r#final.unwrap_or(false) {
                    UpdateApplyOutcome::Applied
                } else {
                    UpdateApplyOutcome::NeedChannelDifference
                }
            }
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(update)) => {
                if let Some(pts) = update
                    .dialog
                    .as_ref()
                    .and_then(|dialog| dialog.kind.as_ref())
                    .and_then(|kind| match kind {
                        dialog::Kind::Dialog(inner) => inner.pts,
                        _ => None,
                    })
                {
                    self.channel_pts.insert(channel_id, pts);
                }
                UpdateApplyOutcome::NeedChannelDifference
            }
            None => UpdateApplyOutcome::Applied,
        }
    }

    pub fn apply_state(&mut self, state: Option<&UpdatesState>) -> UpdateApplyOutcome {
        let state = match state.and_then(|s| s.kind.as_ref()) {
            Some(updates_state::Kind::UpdatesState(state)) => state,
            None => return UpdateApplyOutcome::Applied,
        };

        self.restore_account_state(UpdatesStateSnapshot {
            pts: i64::from(state.pts),
            qts: i64::from(state.qts),
            date: i64::from(state.date),
            seq: i64::from(state.seq),
        });
        UpdateApplyOutcome::Applied
    }

    /// Applies a legacy PTS update, including the legacy wire range limit.
    fn apply_pts(&mut self, pts: i32, pts_count: i32, date: i64) -> UpdateApplyOutcome {
        let expected = legacy_position(self.state.pts).saturating_add(pts_count);
        if self.state.pts != 0 && pts != expected {
            return UpdateApplyOutcome::GapDetected;
        }

        self.state.pts = i64::from(pts);
        self.state.date = date;
        UpdateApplyOutcome::Applied
    }

    /// A receipt outside the legacy cursor range must be handled by negotiated sync.
    fn apply_legacy_read_pts(&mut self, pts: i64, pts_count: i32, date: i64) -> UpdateApplyOutcome {
        match i32::try_from(pts) {
            Ok(pts) => self.apply_pts(pts, pts_count, date),
            Err(_) => UpdateApplyOutcome::GapDetected,
        }
    }

    /// Validates packet sequence continuity and preserves SEQ on unsequenced packets.
    fn apply_seq(&mut self, seq_start: Option<i32>, seq: i32, date: i32) -> UpdateApplyOutcome {
        if seq == 0 {
            self.state.date = i64::from(date);
            return UpdateApplyOutcome::Applied;
        }
        let expected = legacy_position(self.state.seq).saturating_add(1);
        if self.state.seq != 0 && seq_start.unwrap_or(seq) != expected {
            return UpdateApplyOutcome::GapDetected;
        }

        self.state.seq = i64::from(seq);
        self.state.date = i64::from(date);
        UpdateApplyOutcome::Applied
    }

    /// Applies a container's sequence before inspecting the enclosed updates.
    fn apply_seq_and_updates(
        &mut self,
        seq_start: Option<i32>,
        seq: i32,
        date: i32,
        updates: &[UkUpdate],
        check_message_pts: bool,
    ) -> UpdateApplyOutcome {
        let seq_outcome = self.apply_seq(seq_start, seq, date);
        if seq_outcome != UpdateApplyOutcome::Applied {
            return seq_outcome;
        }

        self.apply_updates_list(updates, i64::from(date), check_message_pts)
    }

    /// Applies the updates in order, returning the first synchronization action needed.
    fn apply_updates_list(
        &mut self,
        updates: &[UkUpdate],
        fallback_date: i64,
        check_message_pts: bool,
    ) -> UpdateApplyOutcome {
        for update in updates {
            let outcome = self.apply_single_update(Some(update), fallback_date, check_message_pts);
            if outcome != UpdateApplyOutcome::Applied {
                return outcome;
            }
        }

        UpdateApplyOutcome::Applied
    }

    /// Applies the cursor effects of one update.
    fn apply_single_update(
        &mut self,
        update: Option<&UkUpdate>,
        fallback_date: i64,
        check_message_pts: bool,
    ) -> UpdateApplyOutcome {
        let Some(update) = update else {
            self.state.date = fallback_date;
            return UpdateApplyOutcome::Applied;
        };

        let (outcome, use_fallback_date) = match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateNewMessage(message))
                if check_message_pts && message.pts > 0 =>
            {
                (
                    self.apply_pts(message.pts, message.pts_count.max(1), fallback_date),
                    false,
                )
            }
            Some(uk_update::Kind::UpdateReadHistoryInbox(read)) => (
                self.apply_legacy_read_pts(read.pts, read.pts_count, fallback_date),
                false,
            ),
            Some(uk_update::Kind::UpdateReadHistoryOutbox(read)) => (
                self.apply_legacy_read_pts(read.pts, read.pts_count, fallback_date),
                false,
            ),
            Some(uk_update::Kind::UpdateReadMessagesContents(read)) => (
                self.apply_pts(
                    read.pts,
                    read.pts_count,
                    read.date.map(i64::from).unwrap_or(fallback_date),
                ),
                false,
            ),
            Some(uk_update::Kind::UpdateNewEncryptedMessage(update)) => {
                (self.apply_qts(update.qts, 1), true)
            }
            Some(uk_update::Kind::UpdateBotNewBusinessMessage(update)) => {
                (self.apply_qts(update.qts, 1), true)
            }
            Some(uk_update::Kind::UpdateEncryption(_)) => (UpdateApplyOutcome::Applied, true),
            Some(uk_update::Kind::UpdateReadChannelInbox(read)) => (
                self.apply_channel_pts_monotonic(read.channel_id, read.pts),
                true,
            ),
            Some(uk_update::Kind::UpdateChannelReadMessagesContents(_)) => {
                (UpdateApplyOutcome::Applied, true)
            }
            Some(uk_update::Kind::UpdateChannelTooLong(update)) => {
                if let Some(pts) = update.pts {
                    self.channel_pts.insert(update.channel_id, pts);
                }
                (UpdateApplyOutcome::NeedChannelDifference, true)
            }
            Some(uk_update::Kind::UpdatePtsChanged(_)) => {
                (UpdateApplyOutcome::NeedDifference, true)
            }
            _ => (UpdateApplyOutcome::Applied, true),
        };

        if outcome == UpdateApplyOutcome::Applied && use_fallback_date {
            self.state.date = fallback_date;
        }

        outcome
    }

    fn apply_channel_pts_monotonic(&mut self, channel_id: i64, pts: i32) -> UpdateApplyOutcome {
        let current = self.channel_pts(channel_id);
        if current != 0 && pts < current {
            return UpdateApplyOutcome::GapDetected;
        }

        self.channel_pts.insert(channel_id, pts);
        UpdateApplyOutcome::Applied
    }

    /// Applies the QTS field of a legacy push.
    fn apply_qts(&mut self, qts: i32, qts_count: i32) -> UpdateApplyOutcome {
        if qts <= 0 || qts_count <= 0 {
            return UpdateApplyOutcome::Applied;
        }

        let expected = legacy_position(self.state.qts).saturating_add(qts_count);
        if self.state.qts != 0 && qts != expected {
            return UpdateApplyOutcome::GapDetected;
        }

        self.state.qts = i64::from(qts);
        UpdateApplyOutcome::Applied
    }
}

/// Update handler that feeds UkUpdates into UpdateStateMachine.
pub struct StateSyncHandler {
    state: Arc<Mutex<UpdateStateMachine>>,
}

impl StateSyncHandler {
    pub fn new(state: Arc<Mutex<UpdateStateMachine>>) -> Self {
        Self { state }
    }

    pub fn state(&self) -> Arc<Mutex<UpdateStateMachine>> {
        self.state.clone()
    }
}

impl UpdateHandler for StateSyncHandler {
    fn handle(&self, updates: &UkUpdates) -> ProtocolResult<()> {
        let outcome = self.state.lock().apply_updates(updates);
        match outcome {
            UpdateApplyOutcome::Applied => Ok(()),
            UpdateApplyOutcome::GapDetected => Err(ProtocolError::UpdateProcessingError(
                "gap detected in updates stream".to_string(),
            )),
            UpdateApplyOutcome::NeedDifference => Err(ProtocolError::UpdateProcessingError(
                "difference required for updates stream".to_string(),
            )),
            UpdateApplyOutcome::NeedChannelDifference => Err(ProtocolError::UpdateProcessingError(
                "channel difference required for updates stream".to_string(),
            )),
        }
    }
}

pub fn attach_state_sync_handler<S: StateManager>(
    processor: &mut UpdateProcessor<S>,
) -> Arc<Mutex<UpdateStateMachine>> {
    let state = Arc::new(Mutex::new(UpdateStateMachine::new()));
    processor.register_handler(Box::new(StateSyncHandler::new(state.clone())));
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::client::{InMemoryStateManager, UpdateProcessor};
    use im_protocol::protocol::{
        encrypted_chat, encrypted_message, uk_update, updates_channel_difference,
        updates_difference, updates_state, Dialog, DialogCtor, EncryptedChat,
        EncryptedChatEmptyCtor, EncryptedMessage, EncryptedMessageCtor,
        UpdateBotNewBusinessMessageCtor, UpdateChannelReadMessagesContentsCtor,
        UpdateChannelTooLongCtor, UpdateDeleteMessagesCtor, UpdateEncryptionCtor,
        UpdateNewEncryptedMessageCtor, UpdateNewMessageCtor, UpdatePtsChangedCtor,
        UpdateReadChannelInboxCtor, UpdateReadHistoryInboxCtor, UpdateReadMessagesContentsCtor,
        UpdateShortMessageCtor, UpdatesChannelDifference, UpdatesChannelDifferenceCtor,
        UpdatesChannelDifferenceTooLongCtor, UpdatesCtor, UpdatesDifference, UpdatesDifferenceCtor,
        UpdatesDifferenceEmptyCtor, UpdatesDifferenceSliceCtor, UpdatesDifferenceTooLongCtor,
        UpdatesGetChannelDifferenceResponse, UpdatesGetDifferenceResponse, UpdatesState,
        UpdatesStateCtor,
    };
    use prost::Message;

    fn short_message(pts: i32, pts_count: i32, date: i32) -> UkUpdates {
        let update = UpdateShortMessageCtor {
            out: None,
            mentioned: None,
            media_unread: None,
            silent: None,
            id: 1,
            user_id: 100,
            message: "hello".to_string(),
            pts,
            pts_count,
            date,
            fwd_from: None,
            via_bot_id: None,
            reply_to: None,
            entities: vec![],
            ttl_period: None,
        };

        UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortMessage(update)),
        }
    }

    fn updates_with_single(update: UkUpdate, seq: i32, date: i32) -> UkUpdates {
        UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: vec![],
                chats: vec![],
                date,
                seq,
            })),
        }
    }

    fn read_history_inbox_update(pts: i64, pts_count: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                UpdateReadHistoryInboxCtor {
                    folder_id: None,
                    peer: None,
                    top_msg_id: None,
                    max_id: 10,
                    still_unread_count: 0,
                    pts,
                    pts_count,
                    ..Default::default()
                },
            )),
        }
    }

    fn read_messages_contents_update(pts: i32, pts_count: i32, date: Option<i32>) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadMessagesContents(
                UpdateReadMessagesContentsCtor {
                    messages: vec![1, 2],
                    pts,
                    pts_count,
                    date,
                },
            )),
        }
    }

    fn read_channel_inbox_update(channel_id: i64, pts: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadChannelInbox(
                UpdateReadChannelInboxCtor {
                    folder_id: None,
                    channel_id,
                    max_id: 99,
                    still_unread_count: 0,
                    pts,
                },
            )),
        }
    }

    fn read_channel_contents_update(channel_id: i64, max_id: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                UpdateChannelReadMessagesContentsCtor {
                    channel_id,
                    top_msg_id: Some(max_id),
                    saved_peer_id: None,
                    messages: vec![max_id],
                },
            )),
        }
    }

    fn channel_too_long_update(channel_id: i64, pts: Option<i32>) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateChannelTooLong(
                UpdateChannelTooLongCtor { channel_id, pts },
            )),
        }
    }

    fn pts_changed_update() -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
        }
    }

    fn new_encrypted_message_update(qts: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: Some(EncryptedMessage {
                        kind: Some(encrypted_message::Kind::EncryptedMessage(
                            EncryptedMessageCtor {
                                random_id: 1,
                                chat_id: 5001,
                                date: 100,
                                bytes: vec![1, 2, 3],
                                file: None,
                            },
                        )),
                    }),
                    qts,
                },
            )),
        }
    }

    fn bot_new_business_message_update(qts: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateBotNewBusinessMessage(
                UpdateBotNewBusinessMessageCtor {
                    connection_id: "state-sync-biz".to_string(),
                    message: None,
                    reply_to_message: None,
                    qts,
                },
            )),
        }
    }

    fn encryption_update(chat_id: i32, date: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateEncryption(UpdateEncryptionCtor {
                chat: Some(EncryptedChat {
                    kind: Some(encrypted_chat::Kind::EncryptedChatEmpty(
                        EncryptedChatEmptyCtor { id: chat_id },
                    )),
                }),
                date,
            })),
        }
    }

    #[test]
    fn test_apply_update_short_message() {
        let mut machine = UpdateStateMachine::new();
        let updates = short_message(1, 1, 10);
        let outcome = machine.apply_updates(&updates);
        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().pts, 1);
    }

    #[test]
    fn test_gap_detection() {
        let mut machine = UpdateStateMachine::new();
        let updates = short_message(1, 1, 10);
        machine.apply_updates(&updates);

        let gap = short_message(3, 1, 11);
        let outcome = machine.apply_updates(&gap);
        assert_eq!(outcome, UpdateApplyOutcome::GapDetected);
    }

    #[test]
    fn test_updates_too_long() {
        let mut machine = UpdateStateMachine::new();
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::UpdatesTooLong(
                im_protocol::protocol::UpdatesTooLongCtor {},
            )),
        };

        let outcome = machine.apply_updates(&updates);
        assert_eq!(outcome, UpdateApplyOutcome::NeedDifference);
    }

    #[test]
    fn test_state_sync_handler() {
        let machine = Arc::new(Mutex::new(UpdateStateMachine::new()));
        let handler = StateSyncHandler::new(machine.clone());

        let updates = short_message(1, 1, 10);
        assert!(handler.handle(&updates).is_ok());
        assert_eq!(machine.lock().state().pts, 1);

        let gap = short_message(3, 1, 11);
        assert!(handler.handle(&gap).is_err());
    }

    #[test]
    fn test_attach_state_sync_handler() {
        let state_manager = Arc::new(InMemoryStateManager::new());
        let mut processor = UpdateProcessor::new(state_manager);
        let machine = attach_state_sync_handler(&mut processor);

        let updates = short_message(1, 1, 10);
        assert!(processor.process_update_list(updates).is_ok());
        assert_eq!(machine.lock().state().pts, 1);
    }

    #[test]
    fn test_apply_updates_read_history_inbox_in_updates_container() {
        let mut machine = UpdateStateMachine::new();
        machine.apply_updates(&short_message(1, 1, 10));

        let updates = updates_with_single(read_history_inbox_update(2, 1), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().pts, 2);
        assert_eq!(machine.state().seq, 1);
        assert_eq!(machine.state().date, 20);
    }

    /// Confirms a wide read receipt cannot truncate the legacy cursor.
    #[test]
    fn test_legacy_sync_rejects_wide_read_history_pts() {
        let mut machine = UpdateStateMachine::new();
        machine.apply_updates(&short_message(1, 1, 10));
        let before = machine.state();
        let wide = i64::from(u32::MAX) + 3;
        let updates = updates_with_single(read_history_inbox_update(wide, 1), 1, 20);

        assert_eq!(
            machine.apply_updates(&updates),
            UpdateApplyOutcome::GapDetected
        );
        assert_eq!(machine.state().pts, before.pts);
    }

    #[test]
    fn test_apply_updates_read_messages_contents_tracks_pts() {
        let mut machine = UpdateStateMachine::new();
        machine.apply_updates(&short_message(1, 1, 10));

        let updates = updates_with_single(read_messages_contents_update(2, 1, Some(30)), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().pts, 2);
        assert_eq!(machine.state().date, 30);
    }

    #[test]
    fn test_apply_updates_read_channel_inbox_tracks_channel_pts() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 777;

        let updates = updates_with_single(read_channel_inbox_update(channel_id, 9), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.channel_pts(channel_id), 9);
    }

    #[test]
    fn test_apply_updates_channel_read_messages_contents_is_applied() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 779;

        let updates = updates_with_single(read_channel_contents_update(channel_id, 66), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.channel_pts(channel_id), 0);
        assert_eq!(machine.state().date, 20);
    }

    #[test]
    fn test_apply_updates_channel_too_long_requests_channel_difference() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 778;

        let updates = updates_with_single(channel_too_long_update(channel_id, Some(15)), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::NeedChannelDifference);
        assert_eq!(machine.channel_pts(channel_id), 15);
    }

    #[test]
    fn test_apply_updates_pts_changed_requests_difference() {
        let mut machine = UpdateStateMachine::new();

        let updates = updates_with_single(pts_changed_update(), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::NeedDifference);
    }

    #[test]
    fn test_apply_updates_new_encrypted_message_tracks_qts() {
        let mut machine = UpdateStateMachine::new();
        let updates = updates_with_single(new_encrypted_message_update(1), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().qts, 1);
        assert_eq!(machine.state().seq, 1);
    }

    #[test]
    fn test_apply_updates_qts_gap_detection() {
        let mut machine = UpdateStateMachine::new();
        let first = updates_with_single(new_encrypted_message_update(1), 1, 20);
        assert_eq!(machine.apply_updates(&first), UpdateApplyOutcome::Applied);

        let gap = updates_with_single(new_encrypted_message_update(3), 2, 21);
        let outcome = machine.apply_updates(&gap);

        assert_eq!(outcome, UpdateApplyOutcome::GapDetected);
        assert_eq!(machine.state().qts, 1);
    }

    #[test]
    fn test_apply_updates_business_qts_tracks_qts() {
        let mut machine = UpdateStateMachine::new();
        let updates = updates_with_single(bot_new_business_message_update(2), 1, 20);
        let outcome = machine.apply_updates(&updates);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().qts, 2);
    }

    #[test]
    fn test_apply_updates_encryption_metadata_does_not_create_qts_gap() {
        let mut machine = UpdateStateMachine::new();
        let first = updates_with_single(new_encrypted_message_update(1), 1, 20);
        assert_eq!(machine.apply_updates(&first), UpdateApplyOutcome::Applied);

        let metadata = updates_with_single(encryption_update(9905, 30), 2, 30);
        let outcome = machine.apply_updates(&metadata);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().qts, 1);
        assert_eq!(machine.state().seq, 2);
        assert_eq!(machine.state().date, 30);
    }

    fn state(pts: i32, seq: i32, date: i32) -> UpdatesState {
        state_with_qts(pts, 0, seq, date)
    }

    fn state_with_qts(pts: i32, qts: i32, seq: i32, date: i32) -> UpdatesState {
        UpdatesState {
            kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                pts,
                qts,
                date,
                seq,
                unread_count: 0,
                ..Default::default()
            })),
        }
    }

    #[test]
    fn test_apply_difference_updates_channel_pts_from_other_updates() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9001;
        let diff = UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    new_messages: vec![],
                    new_encrypted_messages: vec![],
                    other_updates: vec![read_channel_inbox_update(channel_id, 11)],
                    chats: vec![],
                    users: vec![],
                    state: Some(state_with_qts(11, 4, 3, 30)),
                    ..Default::default()
                },
            )),
        };

        let outcome = machine.apply_difference(&diff);
        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.channel_pts(channel_id), 11);
        assert_eq!(machine.state().pts, 11);
        assert_eq!(machine.state().qts, 4);
        assert_eq!(machine.state().seq, 3);
        assert_eq!(machine.state().date, 30);
    }

    /// Legacy difference pages can include a deletion before a new message.
    #[test]
    fn test_apply_difference_uses_page_pts_after_mixed_legacy_updates() {
        let mut machine = UpdateStateMachine::new();
        machine.apply_state(Some(&state(1, 6, 122)));
        let diff = UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    other_updates: vec![
                        UkUpdate {
                            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                                UpdateDeleteMessagesCtor {
                                    messages: vec![600],
                                    pts: 2,
                                    pts_count: 1,
                                    app_id: None,
                                },
                            )),
                        },
                        UkUpdate {
                            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                                pts: 3,
                                pts_count: 1,
                                ..Default::default()
                            })),
                        },
                    ],
                    state: Some(state(3, 7, 123)),
                    ..Default::default()
                },
            )),
        };

        assert_eq!(machine.apply_difference(&diff), UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().pts, 3);
        assert_eq!(machine.state().seq, 7);
    }

    #[test]
    fn test_apply_difference_slice_requests_next_difference_and_applies_state() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9002;
        let diff = UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifferenceSlice(
                UpdatesDifferenceSliceCtor {
                    new_messages: vec![],
                    new_encrypted_messages: vec![],
                    other_updates: vec![read_channel_inbox_update(channel_id, 6)],
                    chats: vec![],
                    users: vec![],
                    intermediate_state: Some(state(6, 2, 40)),
                    ..Default::default()
                },
            )),
        };

        let outcome = machine.apply_difference(&diff);
        assert_eq!(outcome, UpdateApplyOutcome::NeedDifference);
        assert_eq!(machine.channel_pts(channel_id), 6);
        assert_eq!(machine.state().pts, 6);
        assert_eq!(machine.state().seq, 2);
        assert_eq!(machine.state().date, 40);
    }

    #[test]
    fn test_apply_difference_too_long_sets_pts_and_requests_difference() {
        let mut machine = UpdateStateMachine::new();
        let diff = UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifferenceTooLong(
                UpdatesDifferenceTooLongCtor {
                    pts: 77,
                    ..Default::default()
                },
            )),
        };

        let outcome = machine.apply_difference(&diff);
        assert_eq!(outcome, UpdateApplyOutcome::NeedDifference);
        assert_eq!(machine.state().pts, 77);
    }

    #[test]
    fn test_apply_difference_from_encoded_server_response() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9011;
        let wire = UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![read_channel_inbox_update(channel_id, 5)],
                        chats: vec![],
                        users: vec![],
                        state: Some(state(5, 2, 50)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec();

        let decoded = UpdatesGetDifferenceResponse::decode(wire.as_slice()).expect("decode failed");
        let diff = decoded.result.expect("missing difference");
        let outcome = machine.apply_difference(&diff);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.channel_pts(channel_id), 5);
        assert_eq!(machine.state().pts, 5);
        assert_eq!(machine.state().seq, 2);
        assert_eq!(machine.state().date, 50);
    }

    #[test]
    fn test_apply_difference_empty_from_encoded_server_response_updates_date_seq_only() {
        let mut machine = UpdateStateMachine::new();
        let _ = machine.apply_updates(&short_message(3, 3, 10));
        let wire = UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifferenceEmpty(
                    UpdatesDifferenceEmptyCtor { date: 88, seq: 9 },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec();

        let decoded = UpdatesGetDifferenceResponse::decode(wire.as_slice()).expect("decode failed");
        let diff = decoded.result.expect("missing difference");
        let outcome = machine.apply_difference(&diff);

        assert_eq!(outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.state().pts, 3);
        assert_eq!(machine.state().seq, 9);
        assert_eq!(machine.state().date, 88);
    }

    #[test]
    fn test_apply_channel_difference_from_encoded_server_response() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9012;
        let wire = UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
                    UpdatesChannelDifferenceCtor {
                        r#final: Some(false),
                        pts: 8,
                        timeout: None,
                        new_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                    },
                )),
            }),
        }
        .encode_to_vec();

        let decoded =
            UpdatesGetChannelDifferenceResponse::decode(wire.as_slice()).expect("decode failed");
        let diff = decoded.result.expect("missing channel difference");
        let outcome = machine.apply_channel_difference(channel_id, &diff);

        assert_eq!(outcome, UpdateApplyOutcome::NeedChannelDifference);
        assert_eq!(machine.channel_pts(channel_id), 8);
    }

    #[test]
    fn test_apply_channel_difference_too_long_from_encoded_response_uses_dialog_pts() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9013;
        let wire = UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(
                    updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(
                        UpdatesChannelDifferenceTooLongCtor {
                            r#final: Some(true),
                            timeout: None,
                            dialog: Some(Dialog {
                                kind: Some(dialog::Kind::Dialog(DialogCtor {
                                    pts: Some(15),
                                    ..Default::default()
                                })),
                            }),
                            messages: vec![],
                            chats: vec![],
                            users: vec![],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec();

        let decoded =
            UpdatesGetChannelDifferenceResponse::decode(wire.as_slice()).expect("decode failed");
        let diff = decoded.result.expect("missing channel difference");
        let outcome = machine.apply_channel_difference(channel_id, &diff);

        assert_eq!(outcome, UpdateApplyOutcome::NeedChannelDifference);
        assert_eq!(machine.channel_pts(channel_id), 15);
    }

    #[test]
    fn test_apply_difference_slice_then_difference_roundtrip_flow_encoded() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9021;

        let slice_wire = UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifferenceSlice(
                    UpdatesDifferenceSliceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![read_channel_inbox_update(channel_id, 1)],
                        chats: vec![],
                        users: vec![],
                        intermediate_state: Some(state(1, 1, 20)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec();
        let slice_decoded =
            UpdatesGetDifferenceResponse::decode(slice_wire.as_slice()).expect("decode failed");
        let slice_diff = slice_decoded.result.expect("missing difference");
        let slice_outcome = machine.apply_difference(&slice_diff);
        assert_eq!(slice_outcome, UpdateApplyOutcome::NeedDifference);
        assert_eq!(machine.channel_pts(channel_id), 1);
        assert_eq!(machine.state().pts, 1);
        assert_eq!(machine.state().seq, 1);
        assert_eq!(machine.state().date, 20);

        let final_wire = UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![read_channel_inbox_update(channel_id, 2)],
                        chats: vec![],
                        users: vec![],
                        state: Some(state(2, 2, 30)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec();
        let final_decoded =
            UpdatesGetDifferenceResponse::decode(final_wire.as_slice()).expect("decode failed");
        let final_diff = final_decoded.result.expect("missing difference");
        let final_outcome = machine.apply_difference(&final_diff);
        assert_eq!(final_outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.channel_pts(channel_id), 2);
        assert_eq!(machine.state().pts, 2);
        assert_eq!(machine.state().seq, 2);
        assert_eq!(machine.state().date, 30);
    }

    #[test]
    fn test_apply_channel_difference_multi_step_flow_encoded() {
        let mut machine = UpdateStateMachine::new();
        let channel_id = 9022;

        let first_wire = UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
                    UpdatesChannelDifferenceCtor {
                        r#final: Some(false),
                        pts: 3,
                        timeout: None,
                        new_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                    },
                )),
            }),
        }
        .encode_to_vec();
        let first_decoded = UpdatesGetChannelDifferenceResponse::decode(first_wire.as_slice())
            .expect("decode failed");
        let first_diff = first_decoded.result.expect("missing channel difference");
        let first_outcome = machine.apply_channel_difference(channel_id, &first_diff);
        assert_eq!(first_outcome, UpdateApplyOutcome::NeedChannelDifference);
        assert_eq!(machine.channel_pts(channel_id), 3);

        let too_long_wire = UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(
                    updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(
                        UpdatesChannelDifferenceTooLongCtor {
                            r#final: Some(true),
                            timeout: None,
                            dialog: Some(Dialog {
                                kind: Some(dialog::Kind::Dialog(DialogCtor {
                                    pts: Some(5),
                                    ..Default::default()
                                })),
                            }),
                            messages: vec![],
                            chats: vec![],
                            users: vec![],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec();
        let too_long_decoded =
            UpdatesGetChannelDifferenceResponse::decode(too_long_wire.as_slice())
                .expect("decode failed");
        let too_long_diff = too_long_decoded.result.expect("missing channel difference");
        let too_long_outcome = machine.apply_channel_difference(channel_id, &too_long_diff);
        assert_eq!(too_long_outcome, UpdateApplyOutcome::NeedChannelDifference);
        assert_eq!(machine.channel_pts(channel_id), 5);

        let final_wire = UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
                    UpdatesChannelDifferenceCtor {
                        r#final: Some(true),
                        pts: 7,
                        timeout: None,
                        new_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                    },
                )),
            }),
        }
        .encode_to_vec();
        let final_decoded = UpdatesGetChannelDifferenceResponse::decode(final_wire.as_slice())
            .expect("decode failed");
        let final_diff = final_decoded.result.expect("missing channel difference");
        let final_outcome = machine.apply_channel_difference(channel_id, &final_diff);
        assert_eq!(final_outcome, UpdateApplyOutcome::Applied);
        assert_eq!(machine.channel_pts(channel_id), 7);
    }
}
