//! Full-width cursors for negotiated Wire2 account synchronization.

use super::update_applier::is_valid_envelope_plain_message;
use crate::errors::SdkError;
use crate::update_state::UpdatesStateSnapshot;
use im_protocol::protocol::{
    updates_difference, updates_state, SyncState, UpdatesDifference, UpdatesGetStateResponse,
};

/// Encodes all account positions for the current Wire2 difference request.
pub(super) fn encode_cursor(state: UpdatesStateSnapshot) -> SyncState {
    SyncState {
        pts: state.pts,
        qts: state.qts,
        seq: state.seq,
        date: state.date,
    }
}

/// Reads a v2 baseline established on the authenticated connection.
pub(super) fn decode_baseline(
    response: UpdatesGetStateResponse,
) -> Result<UpdatesStateSnapshot, SdkError> {
    let legacy = response.result.and_then(|state| state.kind);
    if !matches!(legacy, Some(updates_state::Kind::UpdatesState(state)) if state.has_im_state) {
        return Err(SdkError::Serialization(
            "envelope v2 getState lacks an established baseline".into(),
        ));
    }
    decode_cursor(response.sync_state)
}

/// Validates a full-width response position before it goes into local storage.
fn decode_cursor(value: Option<SyncState>) -> Result<UpdatesStateSnapshot, SdkError> {
    let value = value
        .ok_or_else(|| SdkError::Serialization("envelope v2 response lacks sync_state".into()))?;
    if value.pts < 0 || value.qts < 0 || value.seq < 0 || value.date < 0 {
        return Err(SdkError::Serialization(
            "envelope v2 response contains a negative position".into(),
        ));
    }
    Ok(UpdatesStateSnapshot {
        pts: value.pts,
        qts: value.qts,
        seq: value.seq,
        date: value.date,
    })
}

/// Accepts a page only when each PTS position can be applied by the current plain-message pipeline.
pub(super) fn decode_plain_page_cursor(
    from: &SyncState,
    difference: &UpdatesDifference,
    sync_state: Option<SyncState>,
) -> Result<UpdatesStateSnapshot, SdkError> {
    let covered = decode_cursor(sync_state)?;
    if covered.qts != from.qts || covered.seq != from.seq {
        return Err(unsupported_page());
    }
    let messages = match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(page))
            if page.new_encrypted_messages.is_empty()
                && page.other_updates.is_empty()
                && page.state_entries.is_empty()
                && page.qts_entries.is_empty()
                && page.channel_hints.is_empty() =>
        {
            page.new_messages.as_slice()
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(page))
            if page.new_encrypted_messages.is_empty()
                && page.other_updates.is_empty()
                && page.state_entries.is_empty()
                && page.qts_entries.is_empty()
                && page.channel_hints.is_empty() =>
        {
            page.new_messages.as_slice()
        }
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => &[],
        _ => return Err(unsupported_page()),
    };
    let count = i64::try_from(messages.len()).map_err(|_| unsupported_page())?;
    if from.pts.checked_add(count) != Some(covered.pts)
        || !messages.iter().all(is_valid_envelope_plain_message)
    {
        return Err(unsupported_page());
    }
    Ok(covered)
}

/// Reports that the caller must keep the previous cursor because the page needs more sync handlers.
fn unsupported_page() -> SdkError {
    SdkError::Serialization(
        "envelope v2 difference is outside the supported plain-message page contract".into(),
    )
}
