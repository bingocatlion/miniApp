//! Canonical PLAIN private read receipts for Wire2.

use std::time::Duration;

use im_protocol::protocol::{
    messages_affected_messages, ApiMethodId, ConversationKind, MessagesAffectedMessages,
    MessagesAffectedMessagesCtor, MessagesReadHistoryRequest, MessagesReadHistoryResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use crate::envelope::read_receipt::{mark_dm_read, EnvelopeDmRead};
use crate::envelope::EnvelopeStorageError;
use crate::protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope};
use crate::updates::types::{UpdateMessage, UpdatesStorageError};

use super::{rpc_error, PgPool};

/// Applies an explicitly selected PLAIN DM position on an authenticated Wire2 connection.
pub fn read_canonical_private_history(
    context: &RpcContext,
    request: &MessagesReadHistoryRequest,
    apply: impl FnOnce(&AuthSessionScope, i64, i64) -> ProtocolResult<Option<EnvelopeDmRead>>,
    publish: impl Fn(&UpdateMessage) -> Result<(), UpdatesStorageError>,
) -> ProtocolResult<Vec<u8>> {
    if !context.message_envelope_v2() {
        return Err(rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"));
    }
    let scope = auth_session_scope_from_context(context)?;
    if !context.envelope_sync_gate_open() {
        return Err(rpc_error(428, "SYNC_BASELINE_REQUIRED"));
    }
    let conversation = request
        .conversation
        .as_ref()
        .filter(|conversation| {
            conversation.kind == ConversationKind::Dm as i32
                && conversation.id == 0
                && conversation.user_lo > 0
                && conversation.user_lo <= conversation.user_hi
        })
        .ok_or_else(|| rpc_error(400, "CONVERSATION_INVALID"))?;
    let peer_id = match scope.user_id {
        id if id == conversation.user_lo => conversation.user_hi,
        id if id == conversation.user_hi => conversation.user_lo,
        _ => return Err(rpc_error(403, "NOT_A_MEMBER")),
    };
    if request.max_conv_seq <= 0
        || request.max_hlc != 0
        || request.still_unread.is_some()
        || request.peer.is_some()
        || request.max_id != 0
    {
        return Err(rpc_error(400, "POSITION_INVALID"));
    }
    let receipt = apply(&scope, peer_id, request.max_conv_seq)?
        .ok_or_else(|| rpc_error(501, "IM_PRIVATE_READ_UNSUPPORTED"))?;
    let pts_count = i32::from(!receipt.updates.is_empty());
    for update in receipt.updates {
        if publish(&update).is_err() {
            tracing::warn!(
                app_id = scope.app_id,
                pts = update.pts,
                "committed read push unavailable"
            );
        }
    }
    Ok(read_history_response(receipt.pts, pts_count))
}

/// Encodes the read receipt with its account position at wire width.
pub fn read_history_response(pts: i64, pts_count: i32) -> Vec<u8> {
    let resp = MessagesReadHistoryResponse {
        result: Some(MessagesAffectedMessages {
            kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                MessagesAffectedMessagesCtor { pts, pts_count },
            )),
        }),
    };
    resp.encode_to_vec()
}

/// Applies a validated read request through the shared IM serving pool.
pub fn mark_dm_read_with_pool(
    pool: &PgPool,
    scope: &AuthSessionScope,
    peer_id: i64,
    max_conv_seq: i64,
) -> ProtocolResult<EnvelopeDmRead> {
    let mut conn = pool.get().map_err(|error| {
        envelope_read_error(scope, EnvelopeStorageError::Internal(error.to_string()))
    })?;
    let receipt = mark_dm_read(&mut conn, scope, peer_id, max_conv_seq)
        .map_err(|error| envelope_read_error(scope, error))?;
    tracing::debug!(
        app_id = scope.app_id,
        max_conv_seq,
        pts = receipt.pts,
        update_count = receipt.updates.len(),
        "finished canonical private read transaction"
    );
    Ok(receipt)
}

/// Maps read transaction failures to stable public errors.
fn envelope_read_error(scope: &AuthSessionScope, error: EnvelopeStorageError) -> ProtocolError {
    if let EnvelopeStorageError::Validation(message) = &error {
        let code = match message.as_str() {
            "SYNC_BASELINE_REQUIRED" => Some(428),
            "NOT_A_MEMBER" => Some(403),
            "IM_READ_POLICY_UNSUPPORTED" => Some(501),
            _ => None,
        };
        if let Some(code) = code {
            return ProtocolError::RpcError {
                code,
                message: message.clone(),
            };
        }
    }
    tracing::warn!(
        app_id = scope.app_id,
        "canonical private read transaction failed"
    );
    ProtocolError::RpcError {
        code: 503,
        message: "IM_READ_UNAVAILABLE".into(),
    }
}

/// Serves canonical private read receipts on an independently assembled gateway.
pub(super) struct ReadHistory<F> {
    pub(super) pool: PgPool,
    pub(super) publish: F,
}

impl<F> RpcHandler for ReadHistory<F>
where
    F: Fn(&UpdateMessage) -> Result<(), UpdatesStorageError> + Send + Sync + 'static,
{
    /// Applies one authenticated private read and delivers the committed PTS records.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = MessagesReadHistoryRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        read_canonical_private_history(
            context,
            &request,
            |scope, peer_id, position| {
                mark_dm_read_with_pool(&self.pool, scope, peer_id, position).map(Some)
            },
            &self.publish,
        )
    }

    /// Returns the existing read-history method number.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReadhistory as i32
    }

    /// Uses the same deadline as the hosted read-history handler.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
