//! Scoped dialog and history reads for negotiated Wire2 sessions.

use std::{collections::BTreeSet, time::Duration};

use diesel::PgConnection;
use im_protocol::protocol::{
    input_dialog_peer, user, ApiMethodId, ConversationKind, ConversationRef, InputDialogPeer,
    MessagesGetDialogsRequest, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetPeerDialogsRequest, User, UserEmptyCtor,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_kernel::ids::PublicIdKind;
use prost::Message;
use tracing::debug;
use uuid::Uuid;

use crate::envelope::dialogs::{read_dialog_page, read_peer_dialogs};
use crate::envelope::history::{
    read_page, EnvelopeHistoryPage, EnvelopeHistoryPosition, EnvelopeHistoryQuery,
    EnvelopeHistoryTarget,
};
use crate::envelope::EnvelopeStorageError;
use crate::protocol::auth_scope::{auth_session_scope_from_context, AuthSessionScope};
use crate::routing::{enforce_user_peer_app, resolve_user_peer};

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

/// Validates the mutually exclusive dialog selectors and decodes an opaque notification reference.
pub fn peer_dialog_push_ref(
    request: &MessagesGetPeerDialogsRequest,
    envelope_v2: bool,
) -> ProtocolResult<Option<Uuid>> {
    if let Some(session_ref) = request.session_ref.as_deref() {
        if !request.peers.is_empty() {
            return Err(rpc_error(400, "DIALOG_SELECTOR_CONFLICT"));
        }
        if !envelope_v2 {
            return Err(rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"));
        }
        return PublicIdKind::ImConversation
            .decode(session_ref)
            .map(|value| Some(Uuid::from_u128(value)))
            .ok_or_else(|| rpc_error(400, "SESSION_REF_INVALID"));
    }
    if request.peers.is_empty() {
        return Err(rpc_error(400, "peers must not be empty"));
    }
    if envelope_v2 && request.peers.len() > 100 {
        return Err(rpc_error(400, "LIMIT_INVALID"));
    }
    Ok(None)
}

/// Resolves canonical private account selectors within the verified host.
fn resolve_dialog_peers(
    peers: &[InputDialogPeer],
    scope: &AuthSessionScope,
) -> ProtocolResult<Vec<i64>> {
    let mut accounts = BTreeSet::new();
    for peer in peers {
        match peer.kind.as_ref() {
            Some(input_dialog_peer::Kind::InputDialogPeer(dialog)) => {
                let peer = dialog
                    .peer
                    .as_ref()
                    .ok_or_else(|| rpc_error(400, "input dialog peer is missing peer"))?;
                let user = resolve_user_peer(peer, scope.user_id, Some(scope.app_id))?
                    .ok_or_else(|| rpc_error(400, "invalid or missing peer"))?;
                enforce_user_peer_app(&user, scope.app_id)?;
                accounts.insert(user.user_id);
            }
            Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) => {
                if folder.folder_id < 0 {
                    return Err(rpc_error(400, "folder_id must be non-negative"));
                }
            }
            None => return Err(rpc_error(400, "invalid input dialog peer")),
        }
    }
    Ok(accounts.into_iter().collect())
}

/// Resolves an exact canonical history target using the authenticated reader.
pub(super) fn canonical_history_target(
    scope: &AuthSessionScope,
    conversation: Option<&ConversationRef>,
) -> ProtocolResult<EnvelopeHistoryTarget> {
    let conversation = conversation.ok_or_else(|| rpc_error(400, "CONVERSATION_INVALID"))?;
    match ConversationKind::try_from(conversation.kind) {
        Ok(ConversationKind::Dm)
            if conversation.id == 0
                && conversation.user_lo > 0
                && conversation.user_hi >= conversation.user_lo =>
        {
            let peer_id = match scope.user_id {
                id if id == conversation.user_lo => conversation.user_hi,
                id if id == conversation.user_hi => conversation.user_lo,
                _ => return Err(rpc_error(403, "NOT_A_MEMBER")),
            };
            Ok(EnvelopeHistoryTarget::Private(peer_id))
        }
        Ok(ConversationKind::Chat)
            if conversation.id > 0 && conversation.user_lo == 0 && conversation.user_hi == 0 =>
        {
            Ok(EnvelopeHistoryTarget::BasicGroup(conversation.id))
        }
        _ => Err(rpc_error(400, "CONVERSATION_INVALID")),
    }
}

/// Serves an explicitly selected Wire2 timeline using the authenticated session's scope.
pub fn read_canonical_history(
    context: &RpcContext,
    request: &MessagesGetHistoryRequest,
    read: impl FnOnce(EnvelopeHistoryQuery) -> ProtocolResult<Option<EnvelopeHistoryPage>>,
) -> ProtocolResult<Vec<u8>> {
    let scope = dialog_snapshot_scope(context)?
        .ok_or_else(|| rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"))?;
    let target = canonical_history_target(&scope, request.conversation.as_ref())?;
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
        target,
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
        Err(ProtocolError::RpcError {
            code: 400 | 404,
            message,
        }) if message == "GROUP_HISTORY_NOT_AVAILABLE" => {
            return Err(rpc_error(404, "GROUP_HISTORY_NOT_AVAILABLE"));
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
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|id| User {
            kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
        })
        .collect();
    debug!(
        app_id = scope.app_id,
        basic_group = matches!(target, EnvelopeHistoryTarget::BasicGroup(_)),
        ?position,
        limit,
        returned = page.messages.len(),
        head = page.top_conv_seq,
        "read canonical history"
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
        encode_dialog_snapshot(&self.0, &scope, |conn| {
            read_dialog_page(conn, &scope, &request)
        })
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

/// Serves a stored private dialog by account selector or notification reference.
pub(super) struct GetPeerDialogs(pub(super) PgPool);

impl RpcHandler for GetPeerDialogs {
    /// Resolves only dialogs visible to the authenticated host and participant.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let scope = dialog_snapshot_scope(context)?;
        let request = MessagesGetPeerDialogsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let push_ref = peer_dialog_push_ref(&request, scope.is_some())?;
        let scope = scope.ok_or_else(|| rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"))?;
        let peers = if push_ref.is_some() {
            Vec::new()
        } else {
            resolve_dialog_peers(&request.peers, &scope)?
        };
        encode_dialog_snapshot(&self.0, &scope, |conn| {
            read_peer_dialogs(conn, &scope, &peers, push_ref)
        })
    }

    /// Returns the existing peer-dialog method number.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetpeerdialogs as i32
    }

    /// Uses the same deadline as the compatibility gateway.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Executes a dialog snapshot and encodes it without exposing storage errors on the wire.
fn encode_dialog_snapshot<T: Message>(
    pool: &PgPool,
    scope: &AuthSessionScope,
    read: impl FnOnce(&mut PgConnection) -> Result<T, EnvelopeStorageError>,
) -> ProtocolResult<Vec<u8>> {
    let unavailable = || rpc_error(503, "IM_DIALOG_SNAPSHOT_UNAVAILABLE");
    let mut conn = pool.get().map_err(|_| unavailable())?;
    let page = read(&mut conn).map_err(|error| match error {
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

/// Serves canonical private and basic-group history for independent gateways.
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
