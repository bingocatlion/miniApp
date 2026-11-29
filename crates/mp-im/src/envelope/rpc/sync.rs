//! Wire responses for the authenticated message envelope v2 difference RPC.

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    uk_update, updates_difference::Kind, updates_state, SyncState, UkMessage, UkUpdate,
    UpdatesDifference, UpdatesDifferenceCtor, UpdatesDifferenceSliceCtor,
    UpdatesDifferenceTooLongCtor, UpdatesGetDifferenceResponse,
};

use crate::envelope::difference::{
    read_envelope_difference, EnvelopeDifferenceLimits, EnvelopeDifferenceRead, EnvelopePositions,
    EnvelopeQueue,
};
use crate::envelope::sync::{begin_envelope_sync, has_sync_baseline, refresh_sync_activity};
use crate::envelope::EnvelopeStorageError;
use crate::protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope};
use crate::updates::computation::{build_updates_difference_empty, build_updates_state};
use crate::updates::config::UpdatesConfig;
use im_protocol::protocol::UpdatesGetDifferenceRequest;
use im_protocol::protocol::{ApiMethodId, UpdatesGetStateResponse};
use im_protocol::server::RpcHandler;
use im_protocol::RpcContext;
use prost::Message;
use std::time::Duration;

use super::{rpc_error, sync_position_ahead_error, PgPool};

/// Establishes the v2 synchronization baseline using the serving pool.
pub(super) struct GetState(pub PgPool);

impl RpcHandler for GetState {
    /// Returns the full-width cursor and its compatibility projection.
    fn handle(&self, context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        if !context.message_envelope_v2() {
            return Err(rpc_error(501, "IM_ENVELOPE_SYNC_V2_NOT_NEGOTIATED"));
        }
        let positions = state(Some(&self.0), context)?;
        let mut projected =
            build_updates_state(positions.pts, positions.qts, positions.date, positions.seq);
        if let Some(updates_state::Kind::UpdatesState(legacy)) = &mut projected.kind {
            legacy.has_im_state = true;
        }
        Ok(UpdatesGetStateResponse {
            result: Some(projected),
            sync_state: Some(positions),
        }
        .encode_to_vec())
    }

    /// Selects the baseline method from the IM protocol catalog.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUpdatesGetstate as i32
    }

    /// Uses the existing synchronous Updates deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Reads the v2 PTS, SEQ and QTS interval for a connection.
pub(super) struct GetDifference {
    pub pool: PgPool,
    pub config: UpdatesConfig,
}

impl RpcHandler for GetDifference {
    /// Requires the negotiated capability and the protocol's full-width cursor.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        if !context.message_envelope_v2() {
            return Err(rpc_error(501, "IM_ENVELOPE_DIFFERENCE_V2_NOT_IMPLEMENTED"));
        }
        let request = UpdatesGetDifferenceRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let from = request
            .from_state
            .as_ref()
            .ok_or_else(|| rpc_error(400, "IM_ENVELOPE_DIFFERENCE_POSITION_REQUIRED"))?;
        Ok(difference(Some(&self.pool), &self.config, context, &request, from)?.encode_to_vec())
    }

    /// Selects the difference method from the IM protocol catalog.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUpdatesGetdifference as i32
    }

    /// Uses the existing synchronous Updates deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Maps one scoped difference read to the appropriate v2 wire constructor.
fn compose(
    read: EnvelopeDifferenceRead,
    from: &SyncState,
    date: i64,
) -> ProtocolResult<UpdatesGetDifferenceResponse> {
    let (result, state) = match read {
        EnvelopeDifferenceRead::BaselineRequired => {
            return Err(ProtocolError::RpcError {
                code: 428,
                message: "SYNC_BASELINE_REQUIRED".to_owned(),
            });
        }
        EnvelopeDifferenceRead::Ahead {
            queue,
            client,
            server,
        } => {
            return Err(sync_position_ahead_error(queue, client, server));
        }
        EnvelopeDifferenceRead::TooLong { positions, queue } => {
            let state = sync_state(positions, date);
            let too_long = UpdatesDifferenceTooLongCtor {
                pts: i32::try_from(state.pts).unwrap_or(i32::MAX),
                pts_too_long: queue == EnvelopeQueue::Pts,
                seq_too_long: queue == EnvelopeQueue::Seq,
                state: Some(state.clone()),
            };
            (
                UpdatesDifference {
                    kind: Some(Kind::UpdatesDifferenceTooLong(too_long)),
                },
                state,
            )
        }
        EnvelopeDifferenceRead::Page {
            positions,
            pts_updates,
            state_entries,
            inbox_entries,
            has_more,
        } => {
            let state = sync_state(positions, date);
            if !has_more
                && pts_updates.is_empty()
                && state_entries.is_empty()
                && inbox_entries.is_empty()
                && (state.pts, state.seq, state.qts) == (from.pts, from.seq, from.qts)
            {
                return Ok(UpdatesGetDifferenceResponse {
                    result: Some(build_updates_difference_empty(date, state.seq)),
                    sync_state: Some(state),
                });
            }
            let (new_messages, other_updates) = split_new_messages(pts_updates);
            let mut legacy_state = build_updates_state(state.pts, state.qts, state.date, state.seq);
            if let Some(updates_state::Kind::UpdatesState(legacy)) = &mut legacy_state.kind {
                legacy.has_im_state = true;
            }
            let kind = if has_more {
                Kind::UpdatesDifferenceSlice(UpdatesDifferenceSliceCtor {
                    new_messages,
                    other_updates,
                    intermediate_state: Some(legacy_state),
                    state_entries,
                    qts_entries: inbox_entries,
                    ..Default::default()
                })
            } else {
                Kind::UpdatesDifference(UpdatesDifferenceCtor {
                    new_messages,
                    other_updates,
                    state: Some(legacy_state),
                    state_entries,
                    qts_entries: inbox_entries,
                    ..Default::default()
                })
            };
            (UpdatesDifference { kind: Some(kind) }, state)
        }
    };
    Ok(UpdatesGetDifferenceResponse {
        result: Some(result),
        sync_state: Some(state),
    })
}

/// Carries the captured positions at their full wire width.
fn sync_state(positions: EnvelopePositions, date: i64) -> SyncState {
    SyncState {
        pts: positions.pts,
        seq: positions.seq,
        qts: positions.qts,
        date,
    }
}

/// Preserves legacy message delivery in the dedicated difference constructor list.
fn split_new_messages(updates: Vec<UkUpdate>) -> (Vec<UkMessage>, Vec<UkUpdate>) {
    let mut messages = Vec::new();
    let mut other_updates = Vec::new();
    for update in updates {
        match update.kind {
            Some(uk_update::Kind::UpdateNewMessage(mut legacy)) => {
                if let Some(message) = legacy.message.take() {
                    messages.push(message);
                } else {
                    other_updates.push(UkUpdate {
                        kind: Some(uk_update::Kind::UpdateNewMessage(legacy)),
                    });
                }
            }
            _ => other_updates.push(update),
        }
    }
    (messages, other_updates)
}

/// Reads the three positions in the authenticated tenant scope and records its baseline.
pub fn state(pool: Option<&PgPool>, context: &RpcContext) -> ProtocolResult<SyncState> {
    let scope = auth_session_scope_from_context(context)?;
    context.open_envelope_sync_gate()?;
    let pool = pool.ok_or_else(envelope_unavailable)?;
    let mut conn = pool.get().map_err(|_| envelope_unavailable())?;
    let positions = begin_envelope_sync(&mut conn, &scope).map_err(|error| match error {
        EnvelopeStorageError::Validation(_)
        | EnvelopeStorageError::Database(diesel::result::Error::NotFound) => {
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

/// Reads the negotiated difference from authenticated, tenant-scoped storage.
pub fn difference(
    pool: Option<&PgPool>,
    config: &UpdatesConfig,
    context: &RpcContext,
    request: &UpdatesGetDifferenceRequest,
    from: &SyncState,
) -> ProtocolResult<UpdatesGetDifferenceResponse> {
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
    let pool = pool.ok_or_else(envelope_unavailable)?;
    let mut conn = pool.get().map_err(|_| envelope_unavailable())?;
    let map_error = |error| match error {
        EnvelopeStorageError::Validation(reason)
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
        EnvelopeStorageError::Validation(_)
        | EnvelopeStorageError::Database(diesel::result::Error::NotFound) => {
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
        read_envelope_difference(&mut conn, &scope, from, limits, config).map_err(map_error)?
    } else {
        EnvelopeDifferenceRead::BaselineRequired
    };
    let response = compose(difference, from, chrono::Utc::now().timestamp())?;
    refresh_envelope_activity(&mut conn, &scope);
    Ok(response)
}

/// Report a storage failure without exposing database details in the RPC response.
fn envelope_unavailable() -> ProtocolError {
    tracing::debug!("IM envelope sync storage unavailable");
    rpc_error(503, "IM_ENVELOPE_SYNC_UNAVAILABLE")
}

/// Records sync activity on a separate write after the successful synchronization read.
fn refresh_envelope_activity(conn: &mut diesel::PgConnection, scope: &AuthSessionScope) {
    if refresh_sync_activity(conn, scope).is_err() {
        tracing::warn!(app_id = scope.app_id, "IM sync activity refresh failed");
    }
}
