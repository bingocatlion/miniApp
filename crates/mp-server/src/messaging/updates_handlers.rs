use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    input_channel, updates_difference, updates_state, ApiMethodId, InputChannel,
    InputExtendedChannelCtor, SyncState, UpdatesDifference, UpdatesGetChannelDifferenceRequest,
    UpdatesGetChannelDifferenceResponse, UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    UpdatesGetStateResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::RpcHandler;

#[cfg(test)]
use crate::messaging::update_state::UpdateStateManager;
use crate::updates::manager::UpdatesManager;

fn classify_updates_request(elapsed: Duration, slow_request_ms: u64) -> (bool, &'static str) {
    let slow = elapsed >= Duration::from_millis(slow_request_ms);
    (slow, if slow { "slow" } else { "normal" })
}

fn record_updates_request_observability(started_at: Instant, slow_request_ms: u64) {
    let elapsed = started_at.elapsed();
    let (slow, class) = classify_updates_request(elapsed, slow_request_ms);
    let span = tracing::Span::current();
    span.record("request.slow", slow);
    span.record("request.class", class);
    span.record("request.duration_ms", elapsed.as_secs_f64() * 1_000.0);
}

#[cfg(test)]
use im_protocol::protocol::{dialog, UpdatesChannelDifference, UpdatesState};

fn normalized_context_app_id(context: &RpcContext) -> i64 {
    context
        .app_id()
        .filter(|value| *value > 0)
        .unwrap_or_else(crate::config::get_default_app_id)
}

pub struct UpdatesGetStateHandler {
    updates_manager: Arc<UpdatesManager>,
    #[cfg(feature = "diesel-backend")]
    envelope_pool: Option<crate::db::DbPool>,
}

impl UpdatesGetStateHandler {
    /// Builds the legacy state handler, with v2 storage supplied by the IM runtime.
    pub fn new(updates_manager: Arc<UpdatesManager>) -> Self {
        Self {
            updates_manager,
            #[cfg(feature = "diesel-backend")]
            envelope_pool: None,
        }
    }

    /// Adds the PostgreSQL pool used to establish the v2 synchronization baseline.
    #[cfg(feature = "diesel-backend")]
    pub fn with_envelope_pool(mut self, pool: crate::db::DbPool) -> Self {
        self.envelope_pool = Some(pool);
        self
    }

    /// Reads the three positions in the authenticated tenant scope and records its baseline.
    #[cfg(feature = "diesel-backend")]
    fn envelope_state(&self, context: &RpcContext) -> ProtocolResult<SyncState> {
        use crate::messaging::auth_handlers::auth_session_scope_from_context;
        use crate::repository::diesel_impl::envelope_sync::begin_envelope_sync;
        use crate::repository::RepositoryError;

        let scope = auth_session_scope_from_context(context)?;
        context.open_envelope_sync_gate()?;
        let pool = self
            .envelope_pool
            .as_ref()
            .ok_or_else(envelope_unavailable)?;
        let mut conn = pool.get().map_err(|_| envelope_unavailable())?;
        let positions = begin_envelope_sync(&mut conn, &scope).map_err(|error| match error {
            RepositoryError::Validation(_) | RepositoryError::NotFound(_) => {
                ProtocolError::RpcError {
                    code: 401,
                    message: "IM_ENVELOPE_SYNC_SCOPE_INVALID".to_owned(),
                }
            }
            _ => envelope_unavailable(),
        })?;
        if !positions.established_baseline {
            refresh_envelope_activity(&mut conn, &scope);
        }
        Ok(SyncState {
            pts: positions.pts,
            seq: positions.seq,
            qts: positions.acked_qts,
            date: chrono::Utc::now().timestamp(),
        })
    }

    /// Reports unavailable v2 storage on builds without the PostgreSQL backend.
    #[cfg(not(feature = "diesel-backend"))]
    fn envelope_state(&self, _context: &RpcContext) -> ProtocolResult<SyncState> {
        Err(envelope_unavailable())
    }
}

/// Report a storage failure without exposing database details in the RPC response.
fn envelope_unavailable() -> ProtocolError {
    tracing::debug!("IM envelope sync storage unavailable");
    ProtocolError::RpcError {
        code: 503,
        message: "IM_ENVELOPE_SYNC_UNAVAILABLE".to_owned(),
    }
}

/// Records sync activity on a separate write after the successful synchronization read.
#[cfg(feature = "diesel-backend")]
fn refresh_envelope_activity(
    conn: &mut crate::db::DbConnection,
    scope: &crate::repository::AuthSessionScope,
) {
    use crate::repository::diesel_impl::envelope_sync::refresh_sync_activity;

    if refresh_sync_activity(conn, scope).is_err() {
        tracing::warn!(app_id = scope.app_id, "IM sync activity refresh failed");
    }
}

impl RpcHandler for UpdatesGetStateHandler {
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(skip_all, fields(method = "updates.getState"))
    )]
    fn handle(&self, context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let user_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let app_id = normalized_context_app_id(context);
        let device_id = context.device_id();

        tracing::info!(method = "updates.getState", "updates audit");

        let mut state = self
            .updates_manager
            .compute_get_state_protocol(app_id, user_id, device_id);
        let sync_state = if context.message_envelope_v2() {
            let positions = self.envelope_state(context)?;
            if let Some(updates_state::Kind::UpdatesState(legacy)) = &mut state.kind {
                legacy.has_im_state = true;
            }
            Some(positions)
        } else {
            None
        };

        let response = UpdatesGetStateResponse {
            result: Some(state),
            sync_state,
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUpdatesGetstate as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct UpdatesGetDifferenceHandler {
    updates_manager: Arc<UpdatesManager>,
    slow_request_ms: u64,
    #[cfg(feature = "diesel-backend")]
    envelope_pool: Option<crate::db::DbPool>,
}

impl UpdatesGetDifferenceHandler {
    /// Adds the serving PostgreSQL pool for v2 difference requests.
    #[cfg(feature = "diesel-backend")]
    pub fn with_envelope_pool(mut self, pool: crate::db::DbPool) -> Self {
        self.envelope_pool = Some(pool);
        self
    }

    pub fn new(updates_manager: Arc<UpdatesManager>) -> Self {
        Self::with_slow_request_ms(
            updates_manager,
            crate::observability::config::ObservabilityConfig::from_env().slow_request_ms,
        )
    }

    pub fn with_slow_request_ms(
        updates_manager: Arc<UpdatesManager>,
        slow_request_ms: u64,
    ) -> Self {
        Self {
            updates_manager,
            slow_request_ms,
            #[cfg(feature = "diesel-backend")]
            envelope_pool: None,
        }
    }

    /// Reads the negotiated difference from authenticated, tenant-scoped storage.
    #[cfg(feature = "diesel-backend")]
    fn envelope_difference(
        &self,
        context: &RpcContext,
        request: &UpdatesGetDifferenceRequest,
        from: &SyncState,
    ) -> ProtocolResult<UpdatesGetDifferenceResponse> {
        use crate::messaging::auth_handlers::auth_session_scope_from_context;
        use crate::repository::diesel_impl::envelope_difference::{
            read_envelope_difference, EnvelopeDifferenceLimits, EnvelopeDifferenceRead,
        };
        use crate::repository::diesel_impl::envelope_sync::has_sync_baseline;
        use crate::repository::RepositoryError;

        let scope = auth_session_scope_from_context(context)?;
        let limits = EnvelopeDifferenceLimits {
            pts: request.pts_limit,
            seq: request.seq_limit,
            qts: request.qts_limit,
        };
        limits
            .validate(from)
            .map_err(|reason| ProtocolError::RpcError {
                code: 400,
                message: reason.to_owned(),
            })?;
        let _difference_guard = context.begin_envelope_difference()?;
        let pool = self
            .envelope_pool
            .as_ref()
            .ok_or_else(envelope_unavailable)?;
        let mut conn = pool.get().map_err(|_| envelope_unavailable())?;
        let map_error = |error| match error {
            RepositoryError::Validation(reason)
                if matches!(
                    reason.as_str(),
                    "PERSISTENT_TIMESTAMP_INVALID" | "LIMIT_INVALID"
                ) =>
            {
                ProtocolError::RpcError {
                    code: 400,
                    message: reason,
                }
            }
            RepositoryError::Validation(_) | RepositoryError::NotFound(_) => {
                ProtocolError::RpcError {
                    code: 401,
                    message: "IM_ENVELOPE_SYNC_SCOPE_INVALID".to_owned(),
                }
            }
            _ => envelope_unavailable(),
        };
        let difference = if has_sync_baseline(&mut conn, &scope).map_err(map_error)? {
            // The repeatable-read snapshot must begin after live delivery is eligible.
            context.open_envelope_sync_gate()?;
            read_envelope_difference(
                &mut conn,
                &scope,
                from,
                limits,
                &self.updates_manager.config(),
            )
            .map_err(map_error)?
        } else {
            EnvelopeDifferenceRead::BaselineRequired
        };
        let response = super::envelope_difference_response::compose(
            difference,
            from,
            chrono::Utc::now().timestamp(),
        )?;
        refresh_envelope_activity(&mut conn, &scope);
        Ok(response)
    }

    /// Reports unavailable v2 storage on builds without the PostgreSQL backend.
    #[cfg(not(feature = "diesel-backend"))]
    fn envelope_difference(
        &self,
        _context: &RpcContext,
        _request: &UpdatesGetDifferenceRequest,
        _from: &SyncState,
    ) -> ProtocolResult<UpdatesGetDifferenceResponse> {
        Err(envelope_unavailable())
    }
}

impl RpcHandler for UpdatesGetDifferenceHandler {
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(
            skip_all,
            fields(
                method = "updates.getDifference",
                request.slow = tracing::field::Empty,
                request.class = tracing::field::Empty,
                request.duration_ms = tracing::field::Empty
            )
        )
    )]
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let started_at = Instant::now();
        let user_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let app_id = normalized_context_app_id(context);
        let device_id = context.device_id();

        let request = UpdatesGetDifferenceRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        tracing::info!(method = "updates.getDifference", "updates audit");

        let response = match request.from_state.as_ref() {
            Some(from) if context.message_envelope_v2() => {
                self.envelope_difference(context, &request, from)
            }
            Some(_) => Err(ProtocolError::RpcError {
                code: 501,
                message: "IM_ENVELOPE_DIFFERENCE_V2_NOT_IMPLEMENTED".to_owned(),
            }),
            None => self
                .updates_manager
                .compute_get_difference(app_id, user_id, device_id, &request)
                .map(|difference| UpdatesGetDifferenceResponse {
                    result: Some(legacy_read_projection(difference)),
                    sync_state: None,
                }),
        };
        record_updates_request_observability(started_at, self.slow_request_ms);
        Ok(response?.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUpdatesGetdifference as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Leaves the covered legacy PTS unchanged while omitting canonical-only read payloads.
fn legacy_read_projection(mut difference: UpdatesDifference) -> UpdatesDifference {
    let updates = match difference.kind.as_mut() {
        Some(updates_difference::Kind::UpdatesDifference(page)) => &mut page.other_updates,
        Some(updates_difference::Kind::UpdatesDifferenceSlice(page)) => &mut page.other_updates,
        _ => return difference,
    };
    updates.retain(|update| !update.is_canonical_read_receipt());
    difference
}

pub struct UpdatesGetChannelDifferenceHandler {
    updates_manager: Arc<UpdatesManager>,
    slow_request_ms: u64,
}

impl UpdatesGetChannelDifferenceHandler {
    pub fn new(updates_manager: Arc<UpdatesManager>) -> Self {
        Self::with_slow_request_ms(
            updates_manager,
            crate::observability::config::ObservabilityConfig::from_env().slow_request_ms,
        )
    }

    pub fn with_slow_request_ms(
        updates_manager: Arc<UpdatesManager>,
        slow_request_ms: u64,
    ) -> Self {
        Self {
            updates_manager,
            slow_request_ms,
        }
    }
}

impl RpcHandler for UpdatesGetChannelDifferenceHandler {
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(
            skip_all,
            fields(
                method = "updates.getChannelDifference",
                request.slow = tracing::field::Empty,
                request.class = tracing::field::Empty,
                request.duration_ms = tracing::field::Empty
            )
        )
    )]
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let started_at = Instant::now();
        context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;

        let request = UpdatesGetChannelDifferenceRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if request.pts < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "PERSISTENT_TIMESTAMP_INVALID".to_string(),
            });
        }
        if request.limit < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "LIMIT_INVALID".to_string(),
            });
        }

        let channel = request
            .channel
            .as_ref()
            .ok_or(ProtocolError::InvalidMessageFormat)?;
        let channel_id = extract_channel_id(channel).ok_or(ProtocolError::InvalidMessageFormat)?;
        let app_id = normalized_context_app_id(context);

        tracing::info!(method = "updates.getChannelDifference", "updates audit");

        let difference = self.updates_manager.compute_get_channel_difference_for_app(
            app_id,
            channel_id,
            request.pts as i64,
            request.limit,
        );
        record_updates_request_observability(started_at, self.slow_request_ms);
        let difference = difference?;

        let response = UpdatesGetChannelDifferenceResponse {
            result: Some(difference),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUpdatesGetchanneldifference as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn extract_channel_id(channel: &InputChannel) -> Option<i64> {
    match channel.kind.as_ref()? {
        input_channel::Kind::InputChannel(inner) => Some(inner.channel_id),
        input_channel::Kind::InputChannelFromMessage(inner) => Some(inner.channel_id),
        input_channel::Kind::InputExtendedChannel(InputExtendedChannelCtor {
            channel_id, ..
        }) => channel_id.parse::<i64>().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{
        MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
        MemoryDevicePushProgress, MemoryPtsCounter, MemoryPtsMessageStore, MemoryQtsCounter,
        MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
    };
    use crate::updates::backends::UpdatesTraitBundle;
    use crate::updates::config::UpdatesConfig;
    use crate::updates::traits::cleanup::CleanupTaskStore;
    use crate::updates::traits::counters::{
        AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
    };
    use crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
    use crate::updates::traits::event_dedup::EventDedupStore;
    use crate::updates::traits::message_stores::{
        ChannelMessageStore, PtsMessageStore, QtsMessageStore,
    };
    use crate::updates::traits::push_progress::DevicePushProgress;
    use crate::updates::traits::seq_queue::SeqQueueStore;
    use crate::updates::types::{UpdateMessage, UpdatePartitionKey};
    use im_protocol::protocol::{
        input_channel, uk_update, updates_channel_difference, updates_difference, InputChannel,
        InputChannelCtor, UkUpdate, UpdateDeleteChannelMessagesCtor, UpdatePtsChangedCtor,
    };
    use im_protocol::RpcContext;
    use prost::Message;

    /// Confirms legacy pages retain their covered cursor and omit only canonical read payloads.
    #[test]
    fn legacy_difference_skips_canonical_read_receipts() {
        use im_protocol::protocol::{
            ConversationRef, UpdateReadHistoryInboxCtor, UpdateReadHistoryOutboxCtor,
            UpdatesDifferenceCtor,
        };
        let legacy = UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                UpdateReadHistoryInboxCtor {
                    max_id: 17,
                    pts: 20,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        };
        let canonical = UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryOutbox(
                UpdateReadHistoryOutboxCtor {
                    conversation: Some(ConversationRef::default()),
                    max_conv_seq: (1_i64 << 53) + 18,
                    pts: 21,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        };
        let state = crate::updates::computation::build_updates_state(21, 0, 88, 0);
        let result = legacy_read_projection(UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    other_updates: vec![legacy.clone(), canonical],
                    state: Some(state.clone()),
                    ..Default::default()
                },
            )),
        });
        let Some(updates_difference::Kind::UpdatesDifference(page)) = result.kind else {
            panic!("expected a complete difference");
        };
        assert_eq!(page.other_updates, vec![legacy]);
        assert_eq!(page.state, Some(state));
    }

    #[test]
    fn updates_request_classification_marks_threshold_boundary_as_slow() {
        assert_eq!(
            classify_updates_request(Duration::from_millis(499), 500),
            (false, "normal")
        );
        assert_eq!(
            classify_updates_request(Duration::from_millis(500), 500),
            (true, "slow")
        );
    }

    fn context_for_user(user_id: i64) -> RpcContext {
        context_for_user_app_device(user_id, 0, 1)
    }

    fn context_for_user_app_device(user_id: i64, app_id: i64, device_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(1)
            .device_id(device_id)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
            .build()
    }

    fn local_default_app_id() -> i64 {
        crate::config::get_default_app_id()
    }

    fn state_handler(manager: Arc<UpdateStateManager>) -> UpdatesGetStateHandler {
        UpdatesGetStateHandler::new(Arc::new(UpdatesManager::with_legacy_backend_forced(
            manager,
        )))
    }

    fn difference_handler(manager: Arc<UpdateStateManager>) -> UpdatesGetDifferenceHandler {
        UpdatesGetDifferenceHandler::new(Arc::new(UpdatesManager::with_legacy_backend_forced(
            manager,
        )))
    }

    /// An explicit v2 cursor cannot be handled by the legacy difference computation.
    #[test]
    fn difference_rejects_explicit_v2_positions_until_the_runtime_is_available() {
        let handler = difference_handler(Arc::new(UpdateStateManager::new()));
        let request = UpdatesGetDifferenceRequest {
            from_state: Some(SyncState {
                pts: 1_i64 << 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        let result = handler.handle(&context_for_user(42), &request.encode_to_vec());
        assert!(
            matches!(result, Err(ProtocolError::RpcError { code: 501, message })
            if message == "IM_ENVELOPE_DIFFERENCE_V2_NOT_IMPLEMENTED")
        );
    }

    fn channel_difference_handler(
        manager: Arc<UpdateStateManager>,
    ) -> UpdatesGetChannelDifferenceHandler {
        UpdatesGetChannelDifferenceHandler::new(Arc::new(
            UpdatesManager::with_legacy_backend_forced(manager),
        ))
    }

    fn channel_difference_handler_for_updates_manager(
        manager: UpdatesManager,
    ) -> UpdatesGetChannelDifferenceHandler {
        UpdatesGetChannelDifferenceHandler::new(Arc::new(manager))
    }

    fn shared_memory_trait_bundle() -> UpdatesTraitBundle {
        let legacy_seq_counter = Arc::new(MemorySeqCounter::default());
        let account_seq_counter = Arc::new(MemorySeqCounter::default());
        let delivery_seq_counter = Arc::new(MemorySeqCounter::default());
        UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: legacy_seq_counter as Arc<dyn SeqCounter>,
            account_seq_counter: account_seq_counter as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: delivery_seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(crate::updates::backends::memory::MemoryEventDedupStore::default())
                as Arc<dyn EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(
                    crate::updates::push::external_push_failure_store::InMemoryExternalPushFailureStore::new(2000),
                )
                    as Arc<
                        dyn crate::updates::push::external_push_failure_store::ExternalPushFailureStore,
                    >,
            ),
        }
    }

    fn decode_difference(bytes: Vec<u8>) -> UpdatesDifference {
        let response = UpdatesGetDifferenceResponse::decode(bytes.as_slice()).unwrap();
        response.result.expect("missing difference")
    }

    fn decode_channel_difference(bytes: Vec<u8>) -> UpdatesChannelDifference {
        let response = UpdatesGetChannelDifferenceResponse::decode(bytes.as_slice()).unwrap();
        response.result.expect("missing channel difference")
    }

    fn decode_state(bytes: Vec<u8>) -> UpdatesState {
        let response = UpdatesGetStateResponse::decode(bytes.as_slice()).unwrap();
        response.result.expect("missing state")
    }

    fn channel_difference_deleted_message_ids(difference: UpdatesChannelDifference) -> Vec<i32> {
        let updates = match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                value.other_updates
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        };
        updates
            .into_iter()
            .flat_map(|update| match update.kind {
                Some(uk_update::Kind::UpdateDeleteChannelMessages(inner)) => inner.messages,
                _ => Vec::new(),
            })
            .collect()
    }

    fn make_input_channel(channel_id: i64) -> InputChannel {
        InputChannel {
            kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                channel_id,
                access_hash: 0,
                app_id: None,
            })),
        }
    }

    #[test]
    fn get_state_returns_current_pts_qts_seq_date() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager.clone());
        let user_id = 44;

        let _ = manager.next_state_for_user(user_id);
        let _ = manager.next_state_for_user(user_id);
        let snapshot = manager.next_qts_for_user(user_id);

        let response = handler.handle(&context_for_user(user_id), &[]).unwrap();
        let state = decode_state(response);
        let state_kind = state.kind.expect("missing state kind");
        match state_kind {
            updates_state::Kind::UpdatesState(inner) => {
                assert_eq!(inner.pts, snapshot.pts as i32);
                assert_eq!(inner.qts, snapshot.qts as i32);
                assert_eq!(inner.seq, snapshot.seq as i32);
                assert_eq!(inner.date, snapshot.date as i32);
            }
        }
    }

    #[test]
    fn get_state_method_id_matches_protocol() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager);
        assert_eq!(handler.method_id(), ApiMethodId::ApiUpdatesGetstate as i32);
    }

    #[test]
    fn get_state_uses_device_id_from_context() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager.clone());
        let user_id = 99;
        let app_id = 7;

        let snap_d1 = manager.next_qts_for_app_user_device(app_id, user_id, 1001);
        let snap_d2 = manager.next_qts_for_app_user_device(app_id, user_id, 2002);
        assert_eq!(snap_d1.qts, snap_d2.qts);

        let state_d1 = handler
            .handle(&context_for_user_app_device(user_id, app_id, 1001), &[])
            .unwrap();
        let state_d2 = handler
            .handle(&context_for_user_app_device(user_id, app_id, 2002), &[])
            .unwrap();

        let s1 = decode_state(state_d1);
        let s2 = decode_state(state_d2);
        let qts1 = match s1.kind.expect("missing kind") {
            updates_state::Kind::UpdatesState(inner) => inner.qts,
        };
        let qts2 = match s2.kind.expect("missing kind") {
            updates_state::Kind::UpdatesState(inner) => inner.qts,
        };
        assert_eq!(qts1, snap_d1.qts as i32);
        assert_eq!(qts2, snap_d2.qts as i32);
    }

    #[test]
    fn get_state_normalizes_non_positive_device_id_to_default_scope() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager.clone());
        let user_id = 199;
        let app_id = 11;

        let default_scope = manager.next_qts_for_app_user_device(app_id, user_id, 0);
        manager.next_qts_for_app_user_device(app_id, user_id, -7);
        manager.next_qts_for_app_user_device(app_id, user_id, -7);

        let response = handler
            .handle(&context_for_user_app_device(user_id, app_id, -7), &[])
            .unwrap();

        let state = decode_state(response);
        let qts = match state.kind.expect("missing kind") {
            updates_state::Kind::UpdatesState(inner) => inner.qts,
        };
        assert_eq!(qts, default_scope.qts as i32);
    }

    #[test]
    fn get_state_normalizes_non_positive_app_id_to_default_scope() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager.clone());
        let user_id = 299;
        let default_app_id = local_default_app_id();

        let default_scope = manager.next_qts_for_app_user_device(default_app_id, user_id, 1);
        manager.next_qts_for_app_user_device(0, user_id, 1);
        manager.next_qts_for_app_user_device(0, user_id, 1);

        let response = handler
            .handle(&context_for_user_app_device(user_id, 0, 1), &[])
            .unwrap();

        let state = decode_state(response);
        let qts = match state.kind.expect("missing kind") {
            updates_state::Kind::UpdatesState(inner) => inner.qts,
        };
        assert_eq!(qts, default_scope.qts as i32);
    }

    #[test]
    fn get_state_normalizes_non_positive_app_and_device_to_default_scopes() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager.clone());
        let user_id = 399;
        let default_app_id = local_default_app_id();

        manager.next_qts_for_app_user_device(default_app_id, user_id, 0);
        let default_scope = manager.next_qts_for_app_user_device(default_app_id, user_id, 0);

        // Noise scopes: should not affect app<=0 + device<=0 normalized reads.
        manager.next_qts_for_app_user_device(default_app_id, user_id, 9);
        manager.next_qts_for_app_user_device(default_app_id + 100, user_id, 0);

        let response = handler
            .handle(&context_for_user_app_device(user_id, 0, -7), &[])
            .unwrap();

        let state = decode_state(response);
        let qts = match state.kind.expect("missing kind") {
            updates_state::Kind::UpdatesState(inner) => inner.qts,
        };
        assert_eq!(qts, default_scope.qts as i32);
    }

    #[test]
    fn get_state_keeps_positive_app_and_device_scope_ids() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = state_handler(manager.clone());
        let user_id = 499;
        let app_id = 9;
        let device_id = 5;

        manager.next_qts_for_app_user_device(app_id, user_id, device_id);
        let target_scope = manager.next_qts_for_app_user_device(app_id, user_id, device_id);

        manager.next_qts_for_app_user_device(app_id, user_id, 0);
        manager.next_qts_for_app_user_device(app_id + 1, user_id, device_id);
        manager.next_qts_for_app_user_device(0, user_id, 0);
        manager.next_qts_for_app_user_device(-7, user_id, -3);

        let response = handler
            .handle(
                &context_for_user_app_device(user_id, app_id, device_id),
                &[],
            )
            .unwrap();

        let state = decode_state(response);
        let qts = match state.kind.expect("missing kind") {
            updates_state::Kind::UpdatesState(inner) => inner.qts,
        };
        assert_eq!(qts, target_scope.qts as i32);
    }

    #[test]
    fn difference_empty_when_pts_is_current() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 42;

        // Advance state so current pts == 2
        manager.next_state_for_user(user_id);
        manager.next_state_for_user(user_id);
        manager.next_state_for_user(user_id);
        let snapshot = manager.next_state_for_user(user_id);

        let request = UpdatesGetDifferenceRequest {
            pts: snapshot.pts as i32,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_empty_contains_current_seq_and_date() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 43;

        manager.next_state_for_user(user_id);
        manager.next_state_for_user(user_id);
        let snapshot = manager.next_state_for_user(user_id);

        let request = UpdatesGetDifferenceRequest {
            pts: snapshot.pts as i32,
            pts_limit: None,
            pts_total_limit: None,
            date: snapshot.date as i32,
            qts: snapshot.qts as i32,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(payload)) => {
                assert_eq!(payload.seq, snapshot.seq as i32);
                assert_eq!(payload.date, snapshot.date as i32);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_contains_updates_within_window() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 7;

        // Advance to pts=3
        for _ in 0..3 {
            let _ = manager.next_state_for_user(user_id);
        }
        let _ = manager.next_state_for_user(user_id);

        let update = UkUpdate { kind: None };
        manager.record_update(user_id, 2, update.clone());
        manager.record_update(user_id, 3, update);

        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 2);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_too_long_when_gap_exceeds_window() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 9;

        for _ in 0..10 {
            let _ = manager.next_state_for_user(user_id);
        }
        let _ = manager.next_state_for_user(user_id);

        let update = UkUpdate { kind: None };
        manager.record_update(user_id, 10, update);

        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(_)) => {}
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_rejects_negative_timestamps_and_limits() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager);

        let bad_timestamp = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let err = handler
            .handle(&context_for_user(42), &bad_timestamp.encode_to_vec())
            .expect_err("expected bad timestamp to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }

        let bad_limit = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: Some(-1),
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let err = handler
            .handle(&context_for_user(42), &bad_limit.encode_to_vec())
            .expect_err("expected bad limit to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "LIMIT_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn difference_rejects_date_ahead_of_server_state() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 125;
        manager.next_state_for_user(user_id);

        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: None,
            pts_total_limit: None,
            date: i32::MAX,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let err = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .expect_err("expected date ahead to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn difference_slice_when_pts_limit_reached() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 10;

        for _ in 0..4 {
            let _ = manager.next_state_for_user(user_id);
        }
        let _ = manager.next_state_for_user(user_id);

        let update = UkUpdate { kind: None };
        manager.record_update(user_id, 1, update.clone());
        manager.record_update(user_id, 2, update.clone());
        manager.record_update(user_id, 3, update.clone());
        manager.record_update(user_id, 4, update);

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: Some(2),
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(payload)) => {
                assert_eq!(payload.other_updates.len(), 2);
                let state = payload
                    .intermediate_state
                    .and_then(|state| state.kind)
                    .expect("missing intermediate_state");
                match state {
                    updates_state::Kind::UpdatesState(inner) => assert_eq!(inner.pts, 2),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_too_long_when_pts_total_limit_exceeded() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 11;

        for _ in 0..5 {
            manager.next_state_for_user(user_id);
        }

        let update = UkUpdate { kind: None };
        for pts in 1..=5 {
            manager.record_update(user_id, pts, update.clone());
        }

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: Some(5),
            pts_total_limit: Some(3),
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(payload)) => {
                assert_eq!(payload.pts, 5);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_total_limit_without_overflow_returns_difference() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 12;

        for _ in 0..3 {
            let _ = manager.next_state_for_user(user_id);
        }
        let _ = manager.next_state_for_user(user_id);

        let update = UkUpdate { kind: None };
        manager.record_update(user_id, 1, update.clone());
        manager.record_update(user_id, 2, update.clone());
        manager.record_update(user_id, 3, update);

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: Some(5),
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 3);
                let state = payload.state.expect("missing difference state");
                let state_kind = state.kind.expect("missing state kind");
                match state_kind {
                    updates_state::Kind::UpdatesState(inner) => assert_eq!(inner.pts, 4),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_with_qts_behind_returns_difference_with_state() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 121;

        manager.next_qts_for_user(user_id);
        manager.next_qts_for_user(user_id);

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert!(payload.other_updates.is_empty());
                let state = payload.state.expect("missing difference state");
                let state_kind = state.kind.expect("missing state kind");
                match state_kind {
                    updates_state::Kind::UpdatesState(inner) => assert!(inner.qts >= 1),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_with_qts_behind_returns_qts_updates() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1211;

        let snapshot = manager.next_qts_for_user(user_id);
        manager.next_qts_for_user(user_id);
        manager.record_qts_update(
            user_id,
            snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
                let update_kind = payload.other_updates[0]
                    .kind
                    .as_ref()
                    .expect("missing qts update kind");
                assert!(matches!(update_kind, uk_update::Kind::UpdatePtsChanged(_)));
                let state = payload.state.expect("missing difference state");
                let state_kind = state.kind.expect("missing state kind");
                match state_kind {
                    updates_state::Kind::UpdatesState(inner) => assert_eq!(inner.qts, 2),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_qts_updates_isolated_by_app_id() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1212;

        manager.next_qts_for_app_user_device(8, user_id, 1);
        let app9_snapshot = manager.next_qts_for_app_user_device(9, user_id, 1);
        manager.record_qts_update_for_app_device(
            9,
            user_id,
            1,
            app9_snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(
                &context_for_user_app_device(user_id, 8, 1),
                &request.encode_to_vec(),
            )
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert!(payload.other_updates.is_empty());
                let state = payload.state.expect("missing difference state");
                let state_kind = state.kind.expect("missing state kind");
                match state_kind {
                    updates_state::Kind::UpdatesState(inner) => assert_eq!(inner.qts, 1),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_qts_updates_isolated_by_device_id() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1313;

        let first_snapshot_d1 = manager.next_qts_for_app_user_device(7, user_id, 1001);
        manager.next_qts_for_app_user_device(7, user_id, 2002);
        manager.next_qts_for_app_user_device(7, user_id, 1001);
        manager.record_qts_update_for_app_device(
            7,
            user_id,
            1001,
            first_snapshot_d1.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response_d1 = handler
            .handle(
                &context_for_user_app_device(user_id, 7, 1001),
                &request.encode_to_vec(),
            )
            .unwrap();
        let diff_d1 = decode_difference(response_d1);
        match diff_d1.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
            }
            other => panic!("unexpected diff for device1: {:?}", other),
        }

        let response_d2 = handler
            .handle(
                &context_for_user_app_device(user_id, 7, 2002),
                &request.encode_to_vec(),
            )
            .unwrap();
        let diff_d2 = decode_difference(response_d2);
        match diff_d2.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert!(payload.other_updates.is_empty());
            }
            other => panic!("unexpected diff for device2: {:?}", other),
        }
    }

    #[test]
    fn difference_normalizes_non_positive_device_id_to_default_scope() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1414;
        let app_id = 12;

        let d0_snapshot = manager.next_qts_for_app_user_device(app_id, user_id, 0);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            0,
            d0_snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let dneg_snapshot = manager.next_qts_for_app_user_device(app_id, user_id, -7);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            -7,
            dneg_snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(
                &context_for_user_app_device(user_id, app_id, -7),
                &request.encode_to_vec(),
            )
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_normalizes_non_positive_app_id_to_default_scope() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1515;
        let default_app_id = local_default_app_id();

        let default_snapshot = manager.next_qts_for_app_user_device(default_app_id, user_id, 1);
        manager.record_qts_update_for_app_device(
            default_app_id,
            user_id,
            1,
            default_snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let app0_snapshot_1 = manager.next_qts_for_app_user_device(0, user_id, 1);
        manager.record_qts_update_for_app_device(
            0,
            user_id,
            1,
            app0_snapshot_1.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );
        let app0_snapshot_2 = manager.next_qts_for_app_user_device(0, user_id, 1);
        manager.record_qts_update_for_app_device(
            0,
            user_id,
            1,
            app0_snapshot_2.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(
                &context_for_user_app_device(user_id, 0, 1),
                &request.encode_to_vec(),
            )
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_normalizes_non_positive_app_and_device_to_default_scopes() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1616;
        let default_app_id = local_default_app_id();

        let default_snapshot = manager.next_qts_for_app_user_device(default_app_id, user_id, 0);
        manager.record_qts_update_for_app_device(
            default_app_id,
            user_id,
            0,
            default_snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let app0_neg_snapshot_1 = manager.next_qts_for_app_user_device(0, user_id, -7);
        manager.record_qts_update_for_app_device(
            0,
            user_id,
            -7,
            app0_neg_snapshot_1.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );
        let app0_neg_snapshot_2 = manager.next_qts_for_app_user_device(0, user_id, -7);
        manager.record_qts_update_for_app_device(
            0,
            user_id,
            -7,
            app0_neg_snapshot_2.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(
                &context_for_user_app_device(user_id, 0, -7),
                &request.encode_to_vec(),
            )
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_keeps_positive_app_and_device_scope_ids() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 1717;
        let app_id = 9;
        let device_id = 5;

        let target_snapshot = manager.next_qts_for_app_user_device(app_id, user_id, device_id);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            target_snapshot.qts,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            0,
            1,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );
        manager.record_qts_update_for_app_device(
            app_id + 1,
            user_id,
            device_id,
            1,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );
        manager.record_qts_update_for_app_device(
            0,
            user_id,
            0,
            1,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );
        manager.record_qts_update_for_app_device(
            -7,
            user_id,
            -3,
            1,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = handler
            .handle(
                &context_for_user_app_device(user_id, app_id, device_id),
                &request.encode_to_vec(),
            )
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_qts_limit_returns_slice_when_count_limited() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 122;
        let default_app_id = local_default_app_id();

        for _ in 0..5 {
            manager.next_qts_for_app_user_device(default_app_id, user_id, 1);
        }
        let update = UkUpdate { kind: None };
        manager.record_qts_update(user_id, 1, update.clone());
        manager.record_qts_update(user_id, 2, update.clone());
        manager.record_qts_update(user_id, 3, update.clone());
        manager.record_qts_update(user_id, 4, update.clone());
        manager.record_qts_update(user_id, 5, update);

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: Some(3),
            ..Default::default()
        };
        let response = handler
            .handle(
                &context_for_user_app_device(user_id, default_app_id, 1),
                &request.encode_to_vec(),
            )
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(payload)) => {
                assert_eq!(payload.other_updates.len(), 3);
                let state = payload
                    .intermediate_state
                    .expect("missing intermediate state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.qts, 3);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn difference_rejects_qts_ahead_of_server_state() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 123;

        let snapshot = manager.next_qts_for_user(user_id);

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: snapshot.qts as i32 + 1,
            qts_limit: None,
            ..Default::default()
        };
        let err = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .expect_err("expected qts ahead to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn difference_rejects_pts_ahead_of_server_state() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 124;

        manager.next_state_for_user(user_id);

        let request = UpdatesGetDifferenceRequest {
            pts: 2,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let err = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .expect_err("expected pts ahead to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn difference_too_long_when_update_window_has_gap() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = difference_handler(manager.clone());
        let user_id = 13;

        for _ in 0..4 {
            let _ = manager.next_state_for_user(user_id);
        }
        let _ = manager.next_state_for_user(user_id);

        let update = UkUpdate { kind: None };
        manager.record_update(user_id, 2, update.clone());
        manager.record_update(user_id, 4, update);

        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let response = handler
            .handle(&context_for_user(user_id), &request.encode_to_vec())
            .unwrap();

        let diff = decode_difference(response);
        match diff.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(payload)) => {
                assert_eq!(payload.pts, 5);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn channel_difference_returns_final_false_when_limited() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = channel_difference_handler(manager.clone());
        let channel_id = 77;

        for _ in 0..3 {
            let _ = manager.next_channel_state(channel_id);
        }
        let _ = manager.next_channel_state(channel_id);

        let update = UkUpdate { kind: None };
        manager.record_channel_update(channel_id, 1, update.clone());
        manager.record_channel_update(channel_id, 2, update.clone());
        manager.record_channel_update(channel_id, 3, update);

        let request = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 0,
            limit: 2,
        };
        let response = handler
            .handle(&context_for_user(100), &request.encode_to_vec())
            .unwrap();

        let diff = decode_channel_difference(response);
        match diff.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(payload)) => {
                assert_eq!(payload.r#final, Some(false));
                assert_eq!(payload.pts, 2);
                assert_eq!(payload.other_updates.len(), 2);
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
    }

    #[test]
    fn channel_difference_returns_final_true_when_complete() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = channel_difference_handler(manager.clone());
        let channel_id = 88;

        for _ in 0..2 {
            let _ = manager.next_channel_state(channel_id);
        }
        let _ = manager.next_channel_state(channel_id);

        let update = UkUpdate { kind: None };
        manager.record_channel_update(channel_id, 1, update.clone());
        manager.record_channel_update(channel_id, 2, update);

        let request = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 0,
            limit: 10,
        };
        let response = handler
            .handle(&context_for_user(101), &request.encode_to_vec())
            .unwrap();

        let diff = decode_channel_difference(response);
        match diff.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(payload)) => {
                assert_eq!(payload.r#final, Some(true));
                assert_eq!(payload.pts, 3);
                assert_eq!(payload.other_updates.len(), 2);
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
    }

    #[test]
    fn channel_difference_handler_uses_context_app_id() {
        let shared_backend = shared_memory_trait_bundle();
        let handler =
            channel_difference_handler_for_updates_manager(UpdatesManager::with_shared_backend(
                Arc::new(UpdateStateManager::new()),
                UpdatesConfig::default(),
                shared_backend.clone(),
            ));
        let channel_id = 8800;
        let app_9_partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id,
        };
        let app_10_partition = UpdatePartitionKey::Channel {
            app_id: 10,
            channel_id,
        };

        for (partition, app_id, message_id) in
            [(app_9_partition, 9, 9001), (app_10_partition, 10, 10001)]
        {
            shared_backend
                .pts_counter
                .advance_pts(partition, 1)
                .expect("channel pts should advance");
            shared_backend
                .channel_message_store
                .append_channel_message(
                    partition,
                    UpdateMessage {
                        app_id,
                        user_id: 0,
                        device_id: 3,
                        pts: 1,
                        qts: 0,
                        seq: 0,
                        channel_id: Some(channel_id),
                        event_id: Some(format!("app-{app_id}-channel-event")),
                        update: UkUpdate {
                            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                                UpdateDeleteChannelMessagesCtor {
                                    channel_id,
                                    messages: vec![message_id],
                                    pts: 1,
                                    pts_count: 1,
                                },
                            )),
                        },
                        pts_count: 1,
                        qts_count: 0,
                        target_device_id: None,
                        account_seq: None,
                        delivery_seq: None,
                    },
                )
                .expect("channel message should append");
        }

        let request = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 0,
            limit: 10,
        };

        let app_9_response = handler
            .handle(
                &context_for_user_app_device(101, 9, 1),
                &request.encode_to_vec(),
            )
            .expect("app 9 channel difference should succeed");
        let app_10_response = handler
            .handle(
                &context_for_user_app_device(101, 10, 1),
                &request.encode_to_vec(),
            )
            .expect("app 10 channel difference should succeed");

        assert_eq!(
            channel_difference_deleted_message_ids(decode_channel_difference(app_9_response)),
            vec![9001]
        );
        assert_eq!(
            channel_difference_deleted_message_ids(decode_channel_difference(app_10_response)),
            vec![10001]
        );
    }

    #[test]
    fn channel_difference_handler_default_app_matches_manager_default() {
        let shared_backend = shared_memory_trait_bundle();
        let handler =
            channel_difference_handler_for_updates_manager(UpdatesManager::with_shared_backend(
                Arc::new(UpdateStateManager::new()),
                UpdatesConfig::default(),
                shared_backend.clone(),
            ));
        let app_id = crate::config::get_default_app_id();
        let channel_id = 8801;
        let partition = UpdatePartitionKey::Channel { app_id, channel_id };

        shared_backend
            .pts_counter
            .advance_pts(partition, 1)
            .expect("default app channel pts should advance");
        shared_backend
            .channel_message_store
            .append_channel_message(
                partition,
                UpdateMessage {
                    app_id,
                    user_id: 0,
                    device_id: 3,
                    pts: 1,
                    qts: 0,
                    seq: 0,
                    channel_id: Some(channel_id),
                    event_id: Some("default-app-channel-event".to_string()),
                    update: UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                            UpdateDeleteChannelMessagesCtor {
                                channel_id,
                                messages: vec![7001],
                                pts: 1,
                                pts_count: 1,
                            },
                        )),
                    },
                    pts_count: 1,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("default app channel message should append");

        let request = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 0,
            limit: 10,
        };
        let response = handler
            .handle(&context_for_user(101), &request.encode_to_vec())
            .expect("default app channel difference should succeed");

        assert_eq!(
            channel_difference_deleted_message_ids(decode_channel_difference(response)),
            vec![7001]
        );
    }

    #[test]
    fn channel_difference_too_long_when_update_window_has_gap() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = channel_difference_handler(manager.clone());
        let channel_id = 99;

        for _ in 0..4 {
            let _ = manager.next_channel_state(channel_id);
        }
        let _ = manager.next_channel_state(channel_id);

        let update = UkUpdate { kind: None };
        manager.record_channel_update(channel_id, 2, update.clone());
        manager.record_channel_update(channel_id, 4, update);

        let request = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 1,
            limit: 10,
        };
        let response = handler
            .handle(&context_for_user(101), &request.encode_to_vec())
            .unwrap();

        let diff = decode_channel_difference(response);
        match diff.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(payload)) => {
                let dialog = payload.dialog.expect("missing dialog");
                let dialog_kind = dialog.kind.expect("missing dialog kind");
                match dialog_kind {
                    dialog::Kind::Dialog(inner) => assert_eq!(inner.pts, Some(5)),
                    other => panic!("unexpected dialog kind: {:?}", other),
                }
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
    }

    #[test]
    fn channel_difference_rejects_negative_pts_or_limit() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = channel_difference_handler(manager);
        let channel_id = 99;

        let bad_pts = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: -1,
            limit: 10,
        };
        let err = handler
            .handle(&context_for_user(101), &bad_pts.encode_to_vec())
            .expect_err("expected bad pts to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }

        let bad_limit = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 0,
            limit: -1,
        };
        let err = handler
            .handle(&context_for_user(101), &bad_limit.encode_to_vec())
            .expect_err("expected bad limit to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "LIMIT_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn channel_difference_rejects_pts_ahead_of_server_state() {
        let manager = Arc::new(UpdateStateManager::new());
        let handler = channel_difference_handler(manager.clone());
        let channel_id = 100;
        manager.next_channel_state(channel_id);

        let bad_pts = UpdatesGetChannelDifferenceRequest {
            force: None,
            channel: Some(make_input_channel(channel_id)),
            filter: None,
            pts: 2,
            limit: 10,
        };
        let err = handler
            .handle(&context_for_user(101), &bad_pts.encode_to_vec())
            .expect_err("expected pts ahead to fail");
        match err {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }
}
