//! Compatibility account PTS writes over shared Updates storage.

use im_protocol::protocol::UkUpdate;

use crate::routing::update_state::UpdateStateManager;
#[cfg(feature = "postgres")]
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::traits::event_dedup::event_dedup_expiry;
use crate::updates::{
    backends::storage::UpdatesTraitBundle,
    types::{UpdateMessage, UpdatePartitionKey, UpdatesStorageError, WritePtsResult},
};

use super::{
    build_account_pts_message, delivery_class_for_update, pts_count_for_update,
    requires_immediate_difference_visibility, UpdateDeliveryClass,
};

/// Writes account updates through the selected repository or compatibility state.
pub struct AccountPtsWriter<'a> {
    legacy: &'a UpdateStateManager,
    backend: Option<&'a UpdatesTraitBundle>,
    #[cfg(feature = "postgres")]
    postgres: Option<&'a DieselUpdatesBackend>,
}

impl<'a> AccountPtsWriter<'a> {
    /// Borrows the same storage used by the caller's Updates reader.
    pub fn new(legacy: &'a UpdateStateManager, backend: Option<&'a UpdatesTraitBundle>) -> Self {
        Self {
            legacy,
            backend,
            #[cfg(feature = "postgres")]
            postgres: None,
        }
    }

    /// Uses native transactions when the journal and counter stores share PostgreSQL.
    #[cfg(feature = "postgres")]
    pub fn with_postgres(mut self, postgres: Option<&'a DieselUpdatesBackend>) -> Self {
        self.postgres = postgres;
        self
    }

    /// Validates and builds a compatibility write event with the legacy SEQ shape.
    pub fn prepare(
        position: WritePtsResult,
        update: UkUpdate,
    ) -> Result<UpdateMessage, UpdateDeliveryClass> {
        let class = delivery_class_for_update(&update);
        if class != UpdateDeliveryClass::AccountPts {
            return Err(class);
        }
        let mut message = build_account_pts_message(
            position.app_id,
            position.user_id,
            position.device_id,
            position.pts,
            position.seq,
            update,
        );
        message.account_seq = None;
        Ok(message)
    }

    /// Persists a positive-count account event and returns the stored update for the caller to publish.
    /// The legacy state backend and zero-count updates use the compatibility event path.
    pub fn persist(
        &self,
        position: WritePtsResult,
        update: &UkUpdate,
    ) -> Option<Result<UpdateMessage, UpdatesStorageError>> {
        let backend = self.backend?;
        let count = pts_count_for_update(update);
        if count <= 0 {
            return None;
        }
        #[cfg(feature = "postgres")]
        if let Some(postgres) = self.postgres {
            return Some(postgres.persist_account_update(position, count, update));
        }
        Some((|| {
            let WritePtsResult {
                app_id,
                user_id,
                device_id,
                pts,
                seq,
            } = position;
            let partition = UpdatePartitionKey::User { app_id, user_id };
            let pts = if pts > 0 {
                backend.pts_counter.advance_pts_to(partition, pts)?;
                pts
            } else {
                backend.pts_counter.advance_pts(partition, count)?
            };
            let seq = if seq > 0 {
                seq
            } else {
                backend.account_seq_counter.next_account_seq(partition)?
            };
            let message =
                build_account_pts_message(app_id, user_id, device_id, pts, seq, update.clone());
            backend
                .pts_message_store
                .append_pts_message(partition, message.clone())?;
            tracing::debug!(app_id, user_id, pts, seq, "stored account PTS update");
            Ok(message)
        })())
    }

    /// Records an already-positioned event when required by the compatibility write policy.
    pub fn record(
        &self,
        message: &UpdateMessage,
        asynchronous: bool,
    ) -> Result<(), UpdatesStorageError> {
        if asynchronous && !requires_immediate_difference_visibility(&message.update) {
            return Ok(());
        }
        match self.backend {
            Some(backend) if message.pts_count > 0 => {
                let key = UpdatePartitionKey::User {
                    app_id: message.app_id,
                    user_id: message.user_id,
                };
                let mut stored = message.clone();
                if !asynchronous {
                    stored.account_seq = (message.seq > 0).then_some(message.seq);
                }
                let expires_at = asynchronous.then(event_dedup_expiry);
                #[cfg(feature = "postgres")]
                if let Some(postgres) = self.postgres {
                    return postgres
                        .apply_fixed_update(key, &stored, expires_at)
                        .map(|_| ());
                }
                if asynchronous {
                    backend.pts_counter.advance_pts_to(key, message.pts)?;
                }
                backend.pts_message_store.append_pts_message(key, stored)?;
                if let (Some(event_id), Some(expires_at)) =
                    (message.event_id.as_deref(), expires_at)
                {
                    backend
                        .event_dedup_store
                        .claim_event(event_id, expires_at)?;
                }
            }
            None if !asynchronous || message.pts_count > 0 => {
                self.legacy.record_update_for_app_user(
                    message.app_id,
                    message.user_id,
                    message.pts,
                    message.update.clone(),
                )
            }
            _ => {}
        }
        tracing::debug!(
            app_id = message.app_id,
            user_id = message.user_id,
            pts = message.pts,
            asynchronous,
            "recorded account PTS update"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{uk_update, UpdateDeleteMessagesCtor};

    use crate::updates::{
        backends::storage::UpdatesStorage,
        config::{UpdatesConfig, UpdatesStorageBackend},
    };

    /// Both allocation and the returned committed payload belong to the supplied application.
    #[test]
    fn should_persist_a_complete_account_update_without_the_platform_server() {
        let legacy = UpdateStateManager::new();
        let backend = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..Default::default()
        })
        .build_trait_bundle()
        .unwrap();
        let writer = AccountPtsWriter::new(&legacy, Some(&backend));
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                UpdateDeleteMessagesCtor {
                    messages: vec![42, 43],
                    pts_count: 2,
                    ..Default::default()
                },
            )),
        };
        let message = writer
            .persist(
                WritePtsResult {
                    app_id: 9,
                    user_id: 42,
                    device_id: 7,
                    pts: 10,
                    seq: 4,
                },
                &update,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            (message.pts, message.seq, message.account_seq),
            (10, 4, Some(4))
        );
        assert_eq!(message.update, update);
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let other = UpdatePartitionKey::User {
            app_id: 10,
            user_id: 42,
        };
        assert_eq!(backend.pts_counter.current_pts(partition).unwrap(), 10);
        assert_eq!(backend.pts_counter.current_pts(other).unwrap(), 0);
        let stored = backend
            .pts_message_store
            .list_pts_messages_since(partition, 0)
            .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].event_id, message.event_id);
        assert_eq!(stored[0].update, update);
    }

    /// A later async consumer must deduplicate an event already made visible to getDifference.
    #[test]
    fn should_store_an_immediately_visible_update_once_across_the_async_consumer() {
        use crate::updates::event_bus::write_events::{WriteEventApplier, WriteEventStorage};

        let legacy = UpdateStateManager::new();
        let backend = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..Default::default()
        })
        .build_trait_bundle()
        .unwrap();
        let writer = AccountPtsWriter::new(&legacy, Some(&backend));
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                UpdateDeleteMessagesCtor {
                    messages: vec![42],
                    pts: 1,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        };
        let message = AccountPtsWriter::prepare(
            WritePtsResult {
                app_id: 9,
                user_id: 42,
                device_id: 7,
                pts: 1,
                seq: 2,
            },
            update,
        )
        .unwrap();
        assert_eq!(message.account_seq, None);
        writer.record(&message, true).unwrap();
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        assert_eq!(backend.pts_counter.current_pts(partition).unwrap(), 1);
        let stored = backend
            .pts_message_store
            .list_pts_messages_since(partition, 0)
            .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].account_seq, None);
        let observed = std::cell::Cell::new(None);
        let observe = |claimed| observed.set(Some(claimed));
        WriteEventApplier::new(WriteEventStorage::Repository(&backend), None, &observe)
            .write_pts(&message)
            .unwrap();
        assert_eq!(observed.get(), Some(Ok(false)));
        assert_eq!(backend.pts_message_store.count_pts(partition).unwrap(), 1);
    }
}
