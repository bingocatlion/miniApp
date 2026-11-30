//! Shared wire handling for the compatibility Updates API.

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    input_channel, updates_difference, updates_state, InputChannel, InputExtendedChannelCtor,
    SyncState, UpdatesChannelDifference, UpdatesDifference, UpdatesGetChannelDifferenceRequest,
    UpdatesGetChannelDifferenceResponse, UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    UpdatesGetStateResponse, UpdatesState,
};
use im_protocol::RpcContext;
use prost::Message;

use super::types::GetStateContext;

/// Encodes the account state and attaches the baseline for a negotiated v2 connection.
pub fn get_state(
    context: &RpcContext,
    default_app_id: impl FnOnce() -> i64,
    legacy: impl FnOnce(GetStateContext) -> UpdatesState,
    envelope: impl FnOnce() -> ProtocolResult<SyncState>,
) -> ProtocolResult<Vec<u8>> {
    let scope = account_scope(context, default_app_id)?;
    tracing::info!(method = "updates.getState", "updates audit");

    let mut state = legacy(scope);
    let sync_state = if context.message_envelope_v2() {
        let positions = envelope()?;
        if let Some(updates_state::Kind::UpdatesState(legacy)) = &mut state.kind {
            legacy.has_im_state = true;
        }
        Some(positions)
    } else {
        None
    };
    Ok(UpdatesGetStateResponse {
        result: Some(state),
        sync_state,
    }
    .encode_to_vec())
}

/// Dispatches the account difference to the selected compatibility or envelope reader.
pub fn get_difference(
    context: &RpcContext,
    params: &[u8],
    default_app_id: impl FnOnce() -> i64,
    legacy: impl FnOnce(
        GetStateContext,
        &UpdatesGetDifferenceRequest,
    ) -> ProtocolResult<UpdatesDifference>,
    envelope: impl FnOnce(
        &UpdatesGetDifferenceRequest,
        &SyncState,
    ) -> ProtocolResult<UpdatesGetDifferenceResponse>,
    observe: impl FnOnce(),
) -> ProtocolResult<Vec<u8>> {
    let scope = account_scope(context, default_app_id)?;
    let request = UpdatesGetDifferenceRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    tracing::info!(method = "updates.getDifference", "updates audit");

    let response = match request.from_state.as_ref() {
        Some(from) if context.message_envelope_v2() => envelope(&request, from),
        Some(_) => Err(ProtocolError::RpcError {
            code: 501,
            message: "IM_ENVELOPE_DIFFERENCE_V2_NOT_IMPLEMENTED".to_owned(),
        }),
        None => legacy(scope, &request).map(|difference| UpdatesGetDifferenceResponse {
            result: Some(legacy_read_projection(difference)),
            sync_state: None,
        }),
    };
    observe();
    Ok(response?.encode_to_vec())
}

/// Validates a channel difference and reads it in the current application's scope.
pub fn get_channel_difference(
    context: &RpcContext,
    params: &[u8],
    default_app_id: impl FnOnce() -> i64,
    read: impl FnOnce(i64, i64, i64, i32) -> ProtocolResult<UpdatesChannelDifference>,
    observe: impl FnOnce(),
) -> ProtocolResult<Vec<u8>> {
    require_user(context)?;

    let request = UpdatesGetChannelDifferenceRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.pts < 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PERSISTENT_TIMESTAMP_INVALID".to_owned(),
        });
    }
    if request.limit < 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "LIMIT_INVALID".to_owned(),
        });
    }

    let channel_id = request
        .channel
        .as_ref()
        .and_then(extract_channel_id)
        .ok_or(ProtocolError::InvalidMessageFormat)?;
    let app_id = normalized_app_id(context, default_app_id);
    tracing::info!(method = "updates.getChannelDifference", "updates audit");

    let difference = read(app_id, channel_id, i64::from(request.pts), request.limit);
    observe();
    Ok(UpdatesGetChannelDifferenceResponse {
        result: Some(difference?),
    }
    .encode_to_vec())
}

/// Builds the account and device scope from the authenticated connection.
fn account_scope(
    context: &RpcContext,
    default_app_id: impl FnOnce() -> i64,
) -> ProtocolResult<GetStateContext> {
    let user_id = require_user(context)?;
    Ok(GetStateContext {
        app_id: normalized_app_id(context, default_app_id),
        user_id,
        device_id: context.device_id(),
    })
}

/// Requires a verified user before doing request or storage work.
fn require_user(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_owned()))
}

/// Uses the host default only when the connection lacks a positive app ID.
fn normalized_app_id(context: &RpcContext, default_app_id: impl FnOnce() -> i64) -> i64 {
    context
        .app_id()
        .filter(|value| *value > 0)
        .unwrap_or_else(default_app_id)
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

/// Reads the channel ID from each supported wire selector.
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
    use im_protocol::protocol::{uk_update, UkUpdate};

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
}
