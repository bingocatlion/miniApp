//! History RPC orchestration with an injected storage and authorization adapter.

use im_protocol::protocol::{peer, Chat, MessagesGetHistoryRequest, Peer, UkMessage};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use uuid::Uuid;

use super::{history_response, selects_canonical_history, LegacyHistoryWindow};
use crate::routing::{enforce_user_peer_app, resolve_input_peer_with_default};

/// Application and caller coordinates of an authenticated history read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub caller_id: i64,
}

impl HistoryScope {
    /// Reads the required compatibility coordinates from the authenticated connection.
    pub(super) fn from_context(context: &RpcContext) -> ProtocolResult<Self> {
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
        let app_id = context
            .app_id()
            .filter(|app_id| *app_id > 0)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "APP_ID_REQUIRED".into(),
            })?;
        let tenant_id = context
            .tenant_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".into()))?
            .parse()
            .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".into()))?;
        Ok(Self {
            tenant_id,
            app_id,
            caller_id,
        })
    }
}

/// Authorized room metadata and its newest-first candidate window.
pub struct LegacyRoomHistory<Row> {
    pub chats: Vec<Chat>,
    pub peer: Option<Peer>,
    pub rows: Vec<Row>,
}

/// Supplies tenant bindings and history storage for the shared RPC.
pub trait HistoryReadHost {
    type Row;

    /// Confirms the application's ownership by the supplied tenant.
    fn require_tenant_app(&self, scope: HistoryScope) -> ProtocolResult<()>;

    /// Applies canonical Wire2 authorization and reads the explicitly selected timeline.
    fn read_canonical(
        &self,
        context: &RpcContext,
        request: &MessagesGetHistoryRequest,
    ) -> ProtocolResult<Vec<u8>>;

    /// Reads one bounded private dialog, including both directions, in storage order.
    fn read_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        window: LegacyHistoryWindow,
        limit: usize,
    ) -> ProtocolResult<Option<Vec<Self::Row>>>;

    /// Checks room membership, then loads ordered candidates and current room metadata.
    fn read_room(
        &self,
        scope: HistoryScope,
        peer: &Peer,
        fetch_limit: usize,
    ) -> ProtocolResult<LegacyRoomHistory<Self::Row>>;

    /// Resolves the legacy wire ID of a stored candidate for pagination.
    fn message_id(&self, row: &Self::Row) -> i32;

    /// Converts a selected message into its compatibility representation.
    fn project_row(&self, row: &Self::Row, peer: Option<&Peer>, app_id: i64) -> Option<UkMessage>;
}

/// Dispatches canonical history coordinates and legacy peers using separate ID spaces.
pub fn read_message_history(
    host: &impl HistoryReadHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let scope = HistoryScope::from_context(context)?;
    host.require_tenant_app(scope)?;
    let request = MessagesGetHistoryRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if selects_canonical_history(&request) {
        return host.read_canonical(context, &request);
    }

    let input = request
        .peer
        .as_ref()
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
    let (peer, _) = resolve_input_peer_with_default(input, scope.caller_id, Some(scope.app_id))?;
    let limit = request.limit.clamp(1, 100) as usize;
    let window = LegacyHistoryWindow::new(
        request.max_id,
        request.min_id,
        request.offset_id,
        request.add_offset,
    );

    if let Some(peer::Kind::PeerUser(user)) = peer.kind.as_ref() {
        enforce_user_peer_app(user, scope.app_id)?;
        let rows = host
            .read_private(scope, user.user_id, window, limit)?
            .ok_or_else(|| ProtocolError::RpcError {
                code: 501,
                message: "messages.getHistory private dialog source is not implemented".into(),
            })?;
        tracing::debug!(
            app_id = scope.app_id,
            returned = rows.len(),
            "read private message history"
        );
        let messages = rows
            .into_iter()
            .filter_map(|row| host.project_row(&row, Some(&peer), scope.app_id))
            .collect();
        return Ok(history_response(messages, Vec::new()));
    }

    let fetch_limit = (limit * 4).clamp(20, 400);
    let room = host.read_room(scope, &peer, fetch_limit)?;
    let messages = window
        .select(room.rows, |row| host.message_id(row))
        .take(limit)
        .filter_map(|row| host.project_row(&row, room.peer.as_ref(), scope.app_id))
        .collect();
    Ok(history_response(messages, room.chats))
}
