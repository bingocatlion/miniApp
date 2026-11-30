//! Storage-backed updates reads for the compatibility protocol.

use std::time::UNIX_EPOCH;

use im_protocol::error::ProtocolResult;
use im_protocol::protocol::{
    UpdatesChannelDifference, UpdatesDifference, UpdatesGetDifferenceRequest,
};

use crate::routing::update_state::{UpdateSlice, UpdateStateManager};

use super::{
    backends::storage::UpdatesTraitBundle,
    computation::{
        build_fetched_slice_fields, build_fetched_slice_fields_with_counts,
        get_channel_difference::compute_get_channel_difference_with_fetcher,
        get_difference::compute_get_difference_with_fetchers,
        get_state::{compute_get_state, ComputedGetState},
        FetchedSliceFields,
    },
    traits::counters::QtsCounter,
    types::{
        GetStateContext, UpdateMessage, UpdatePartitionKey, UpdateStateSnapshot,
        UpdatesStorageError,
    },
};

/// Reads account, device and channel state through the selected updates backend.
pub struct UpdatesReader<'a> {
    legacy: &'a UpdateStateManager,
    backend: Option<&'a UpdatesTraitBundle>,
    qts_progress: &'a dyn QtsCounter,
}

impl<'a> UpdatesReader<'a> {
    /// Borrows the selected repository and the device progress used by legacy differences.
    pub fn new(
        legacy: &'a UpdateStateManager,
        backend: Option<&'a UpdatesTraitBundle>,
        qts_progress: &'a dyn QtsCounter,
    ) -> Self {
        Self {
            legacy,
            backend,
            qts_progress,
        }
    }

    /// Reads the state of the resolved application, account and device.
    pub fn get_state(
        &self,
        scope: GetStateContext,
        unread: impl FnOnce(GetStateContext) -> i32,
    ) -> ComputedGetState {
        let GetStateContext {
            app_id,
            user_id,
            device_id,
        } = scope;
        let snapshot = if let Some(backend) = self.backend {
            let account = UpdatePartitionKey::User { app_id, user_id };
            let device = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            UpdateStateSnapshot {
                pts: backend.pts_counter.current_pts(account).unwrap_or(0),
                seq: backend
                    .account_seq_counter
                    .current_account_seq(account)
                    .unwrap_or(0),
                qts: backend.qts_counter.current_qts(device).unwrap_or(0),
                date: UNIX_EPOCH
                    .elapsed()
                    .map(|elapsed| elapsed.as_secs() as i64)
                    .unwrap_or(0),
            }
        } else {
            self.legacy
                .get_state_for_app_user_device(app_id, user_id, device_id)
                .unwrap_or_default()
        };
        compute_get_state(scope, snapshot, unread)
    }

    /// Computes a legacy account difference from the scoped PTS and QTS queues.
    pub fn get_difference(
        &self,
        scope: GetStateContext,
        request: &UpdatesGetDifferenceRequest,
        unread: impl FnOnce(GetStateContext) -> i32,
    ) -> ProtocolResult<UpdatesDifference> {
        let state = self.get_state(scope, unread).state;
        let request = self.effective_difference_request(scope, request);
        compute_get_difference_with_fetchers(
            &request,
            state.pts,
            state.qts,
            i64::from(state.date),
            state.seq,
            |from_qts| self.device_qts_slice(scope, from_qts),
            |from_pts| self.account_pts_slice(scope.app_id, scope.user_id, from_pts),
        )
    }

    /// Reads the current channel head and computes its scoped difference.
    pub fn get_channel_difference(
        &self,
        app_id: i64,
        channel_id: i64,
        requested_pts: i64,
        limit: i32,
    ) -> ProtocolResult<UpdatesChannelDifference> {
        let current_pts = if let Some(backend) = self.backend {
            backend
                .pts_counter
                .current_pts(UpdatePartitionKey::Channel { app_id, channel_id })
                .unwrap_or(0)
        } else {
            self.legacy
                .get_channel_state_for_app(app_id, channel_id)
                .unwrap_or_default()
                .pts
        };
        compute_get_channel_difference_with_fetcher(
            app_id,
            channel_id,
            requested_pts,
            current_pts,
            limit,
            |from_pts| self.channel_pts_slice(app_id, channel_id, from_pts),
        )
    }

    /// Reads a device's QTS slice from the selected storage.
    pub fn device_qts_slice(&self, scope: GetStateContext, from_qts: i64) -> FetchedSliceFields {
        let GetStateContext {
            app_id,
            user_id,
            device_id,
        } = scope;
        if let Some(backend) = self.backend {
            let key = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            repository_slice(
                backend
                    .qts_message_store
                    .list_qts_messages_since(key, from_qts),
                "device QTS",
                |message| message.qts,
                |message| message.qts_count,
            )
        } else {
            legacy_slice(
                self.legacy
                    .qts_updates_since_for_app_device(app_id, user_id, device_id, from_qts),
            )
        }
    }

    /// Reads an account's PTS slice in the supplied application.
    pub fn account_pts_slice(
        &self,
        app_id: i64,
        user_id: i64,
        from_pts: i64,
    ) -> FetchedSliceFields {
        if let Some(backend) = self.backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            repository_slice(
                backend
                    .pts_message_store
                    .list_pts_messages_since(key, from_pts),
                "account PTS",
                |message| message.pts,
                |message| message.pts_count,
            )
        } else {
            legacy_slice(
                self.legacy
                    .updates_since_for_app_user(app_id, user_id, from_pts),
            )
        }
    }

    /// Reads a channel's PTS slice in the supplied application.
    pub fn channel_pts_slice(
        &self,
        app_id: i64,
        channel_id: i64,
        from_pts: i64,
    ) -> FetchedSliceFields {
        if let Some(backend) = self.backend {
            let key = UpdatePartitionKey::Channel { app_id, channel_id };
            repository_slice(
                backend
                    .channel_message_store
                    .list_channel_messages_since(key, from_pts),
                "channel PTS",
                |message| message.pts,
                |message| message.pts_count,
            )
        } else {
            legacy_slice(
                self.legacy
                    .channel_updates_since_for_app(app_id, channel_id, from_pts),
            )
        }
    }

    /// Retains the compatibility floor set by confirmed and cleared device positions.
    fn effective_difference_request(
        &self,
        scope: GetStateContext,
        request: &UpdatesGetDifferenceRequest,
    ) -> UpdatesGetDifferenceRequest {
        let partition = UpdatePartitionKey::Device {
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let confirmed = self.qts_progress.get_confirmed_qts(partition).unwrap_or(0);
        let deleted = self.qts_progress.get_deleted_qts(partition).unwrap_or(0);
        let mut effective = request.clone();
        effective.qts = i64::from(request.qts)
            .max(confirmed)
            .max(deleted)
            .min(i64::from(i32::MAX)) as i32;
        effective
    }
}

/// Converts an in-memory slice without dropping its visibility or gap metadata.
fn legacy_slice(slice: UpdateSlice) -> FetchedSliceFields {
    build_fetched_slice_fields(slice.earliest_pts, slice.has_gap, slice.updates)
}

/// Converts ordered repository rows using their full coverage ranges.
fn repository_slice(
    messages: Result<Vec<UpdateMessage>, UpdatesStorageError>,
    queue: &'static str,
    position: impl Fn(&UpdateMessage) -> i64,
    count: impl Fn(&UpdateMessage) -> i32,
) -> FetchedSliceFields {
    let messages = match messages {
        Ok(messages) => messages,
        Err(error) => {
            tracing::error!(queue, %error, "updates repository slice failed");
            return build_fetched_slice_fields(None, true, vec![]);
        }
    };
    if messages.is_empty() {
        return build_fetched_slice_fields(None, false, vec![]);
    }
    let earliest = messages.first().map(&position);
    let has_gap = messages.windows(2).any(|pair| {
        let previous_end = position(&pair[0]);
        let next_end = position(&pair[1]);
        let next_count = i64::from(count(&pair[1]).max(1));
        next_end.saturating_sub(next_count) > previous_end
    });
    let (updates, counts) = messages
        .into_iter()
        .map(|message| {
            let steps = count(&message).max(1);
            (message.update, steps)
        })
        .unzip();
    build_fetched_slice_fields_with_counts(earliest, has_gap, updates, counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::MemoryQtsCounter;

    /// Keeps the oldest position, gap flag and payload from the in-memory queue.
    #[test]
    fn should_preserve_legacy_slice_metadata() {
        let fields = legacy_slice(UpdateSlice {
            updates: vec![im_protocol::protocol::UkUpdate { kind: None }],
            earliest_pts: Some(9),
            has_gap: true,
        });
        assert_eq!(fields.earliest_pts, Some(9));
        assert!(fields.has_gap);
        assert_eq!(fields.updates.len(), 1);
    }

    /// A host can read authoritative app and device state with its own unread callback.
    #[test]
    fn should_read_scoped_state_without_the_platform_server() {
        let legacy = UpdateStateManager::new();
        let scoped = legacy.next_state_for_app_user(9, 42);
        legacy.next_state_for_app_user(10, 42);
        legacy.next_state_for_app_user(10, 42);
        legacy.next_qts_for_app_user_device(9, 42, 7);
        let progress = MemoryQtsCounter::default();
        let reader = UpdatesReader::new(&legacy, None, &progress);
        let scope = GetStateContext {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let result = reader.get_state(scope, |read_scope| {
            assert_eq!(
                (read_scope.app_id, read_scope.user_id, read_scope.device_id),
                (9, 42, 7)
            );
            6
        });
        assert_eq!(
            (result.state.pts, result.state.seq, result.state.qts),
            (scoped.pts, scoped.seq, 1)
        );
        assert_eq!(result.unread_count, 6);
    }

    /// The reader uses the device's persisted progress before fetching updates from the repository.
    #[test]
    fn should_read_repository_qts_from_the_confirmed_and_deleted_floor() {
        use im_protocol::protocol::{updates_difference, UkUpdate};

        use crate::updates::{
            backends::storage::UpdatesStorage,
            config::{UpdatesConfig, UpdatesStorageBackend},
            types::UpdatesEvent,
            write::build_write_qts_event,
        };

        let legacy = UpdateStateManager::new();
        let storage = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..Default::default()
        });
        let backend = storage.build_trait_bundle().expect("memory repository");
        let scope = GetStateContext {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let progress = MemoryQtsCounter::default();
        QtsCounter::update_confirmed_qts(&progress, partition, 1).unwrap();
        progress.set_deleted_qts(partition, 2).unwrap();
        QtsCounter::update_confirmed_qts(
            &progress,
            UpdatePartitionKey::Device {
                app_id: 9,
                user_id: 42,
                device_id: 8,
            },
            99,
        )
        .unwrap();
        backend.qts_counter.advance_qts_to(partition, 3).unwrap();
        for qts in 1..=3 {
            let UpdatesEvent::WriteQts(message) =
                build_write_qts_event(9, 42, 7, qts, 0, UkUpdate { kind: None })
            else {
                unreachable!("device QTS event");
            };
            backend
                .qts_message_store
                .append_qts_message(partition, message)
                .unwrap();
        }
        let difference = UpdatesReader::new(&legacy, Some(&backend), &progress)
            .get_difference(scope, &UpdatesGetDifferenceRequest::default(), |_| 0)
            .unwrap();
        let Some(updates_difference::Kind::UpdatesDifference(difference)) = difference.kind else {
            panic!("expected the unread device update");
        };
        assert_eq!(difference.other_updates.len(), 1);
    }
}
