//! Wire responses for the authenticated message envelope v2 difference RPC.

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    uk_update, updates_difference::Kind, updates_state, SyncState, UkMessage, UkUpdate,
    UpdatesDifference, UpdatesDifferenceCtor, UpdatesDifferenceSliceCtor,
    UpdatesDifferenceTooLongCtor, UpdatesGetDifferenceResponse,
};

use crate::repository::diesel_impl::envelope_difference::{
    EnvelopeDifferenceRead, EnvelopePositions, EnvelopeQueue,
};
use crate::updates::computation::{build_updates_difference_empty, build_updates_state};

/// Maps one scoped difference read to the appropriate v2 wire constructor.
pub(super) fn compose(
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

/// Reports an authoritative queue head in the shared Wire2 position-error format.
pub(super) fn sync_position_ahead_error(
    queue: EnvelopeQueue,
    client: i64,
    server: i64,
) -> ProtocolError {
    let queue = match queue {
        EnvelopeQueue::Pts => "pts",
        EnvelopeQueue::Seq => "seq",
        EnvelopeQueue::Qts => "qts",
    };
    ProtocolError::RpcErrorWithDetails {
        code: 400,
        message: "SYNC_POSITION_AHEAD".to_owned(),
        details: serde_json::json!({
            "queue": queue,
            "client": client.to_string(),
            "server": server.to_string(),
        })
        .to_string(),
    }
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
