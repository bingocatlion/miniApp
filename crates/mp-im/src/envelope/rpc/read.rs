//! Scoped dialog and history reads for negotiated Wire2 sessions.

use std::time::Duration;

use im_protocol::protocol::{
    user, ApiMethodId, ConversationKind, MessagesGetDialogsRequest, MessagesGetHistoryRequest,
    MessagesGetHistoryResponse, User, UserEmptyCtor,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use tracing::debug;

use crate::envelope::dialogs::read_dialog_page;
use crate::envelope::history::{
    read_page, EnvelopeHistoryPage, EnvelopeHistoryPosition, EnvelopeHistoryQuery,
};
use crate::envelope::EnvelopeStorageError;
use crate::protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope};

use super::{rpc_error, PgPool};

/// Selects the verified Wire2 scope once the connection has opened its sync gate.
pub fn dialog_snapshot_scope(context: &RpcContext) -> ProtocolResult<Option<AuthSessionScope>> {
    if !context.message_envelope_v2() {
        return Ok(None);
    }
    let scope = auth_session_scope_from_context(context)?;
    if !context.envelope_sync_gate_open() {
        return Err(ProtocolError::RpcError {
            code: 428,
            message: "SYNC_BASELINE_REQUIRED".into(),
        });
    }
    Ok(Some(scope))
}

/// Serves an explicitly selected Wire2 timeline using the authenticated session's scope.
pub fn read_canonical_history(
    context: &RpcContext,
    request: &MessagesGetHistoryRequest,
    read: impl FnOnce(EnvelopeHistoryQuery) -> ProtocolResult<Option<EnvelopeHistoryPage>>,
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
                && conversation.user_hi >= conversation.user_lo
        })
        .ok_or_else(|| rpc_error(400, "CONVERSATION_INVALID"))?;
    let peer_id = match scope.user_id {
        id if id == conversation.user_lo => conversation.user_hi,
        id if id == conversation.user_hi => conversation.user_lo,
        _ => return Err(rpc_error(403, "NOT_A_MEMBER")),
    };
    let position = match (
        request.before_conv_seq,
        request.after_conv_seq,
        request.around_conv_seq,
    ) {
        (0, 0, 0) => EnvelopeHistoryPosition::Latest,
        (seq, 0, 0) if seq > 0 => EnvelopeHistoryPosition::Before(seq),
        (0, seq, 0) if seq > 0 => EnvelopeHistoryPosition::After(seq),
        (0, 0, seq) if seq > 0 => EnvelopeHistoryPosition::Around(seq),
        _ => return Err(rpc_error(400, "LIMIT_INVALID")),
    };
    let limit = match request.limit {
        value if value < 0 => return Err(rpc_error(400, "LIMIT_INVALID")),
        0 => 50,
        value => i64::from(value.min(100)),
    };
    let page = match read(EnvelopeHistoryQuery {
        scope: scope.clone(),
        peer_id,
        position,
        limit,
    }) {
        Ok(Some(page)) => page,
        Ok(None) => return Err(rpc_error(501, "IM_HISTORY_UNSUPPORTED")),
        Err(ProtocolError::RpcError { code: 400, message })
            if message == "IM_HISTORY_POLICY_UNSUPPORTED" =>
        {
            return Err(rpc_error(501, "IM_HISTORY_POLICY_UNSUPPORTED"));
        }
        Err(error) => {
            debug!(app_id = scope.app_id, %error, "canonical history snapshot failed");
            return Err(rpc_error(503, "IM_HISTORY_UNAVAILABLE"));
        }
    };
    let users = page
        .messages
        .iter()
        .filter_map(|message| message.key.as_ref().map(|key| key.author_user_id))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|id| User {
            kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
        })
        .collect();
    debug!(
        app_id = scope.app_id,
        reader_id = scope.user_id,
        peer_id,
        ?position,
        limit,
        returned = page.messages.len(),
        head = page.top_conv_seq,
        "read canonical private history"
    );
    Ok(MessagesGetHistoryResponse {
        top_conv_seq: page.top_conv_seq,
        messages: page.messages,
        users,
        ..Default::default()
    }
    .encode_to_vec())
}

/// Serves the scoped canonical dialog page for independent gateways.
pub(super) struct GetDialogs(pub(super) PgPool);

impl RpcHandler for GetDialogs {
    /// Reads the account and device positions together with its dialog page.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let scope = dialog_snapshot_scope(context)?
            .ok_or_else(|| rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"))?;
        let request = MessagesGetDialogsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let unavailable = || rpc_error(503, "IM_DIALOG_SNAPSHOT_UNAVAILABLE");
        let mut conn = self.0.get().map_err(|_| unavailable())?;
        let page = read_dialog_page(&mut conn, &scope, &request).map_err(|error| match error {
            EnvelopeStorageError::Validation(reason) if reason == "LIMIT_INVALID" => {
                rpc_error(400, reason)
            }
            error => {
                debug!(app_id = scope.app_id, %error, "Wire2 dialog snapshot unavailable");
                unavailable()
            }
        })?;
        Ok(page.encode_to_vec())
    }

    /// Returns the existing dialog-list method number.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdialogs as i32
    }

    /// Uses the same deadline as the compatibility gateway.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Serves canonical private history for independent gateways.
pub(super) struct GetHistory(pub(super) PgPool);

impl RpcHandler for GetHistory {
    /// Reads the requested conversation position through the shared history contract.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = MessagesGetHistoryRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        read_canonical_history(context, &request, |query| {
            let mut conn = self
                .0
                .get()
                .map_err(|error| ProtocolError::InternalError(error.to_string()))?;
            read_page(&mut conn, &query)
                .map(Some)
                .map_err(|error| match error {
                    EnvelopeStorageError::Validation(reason) => rpc_error(400, reason),
                    error => ProtocolError::InternalError(error.to_string()),
                })
        })
    }

    /// Returns the existing history method number.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGethistory as i32
    }

    /// Uses the same deadline as the compatibility gateway.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
