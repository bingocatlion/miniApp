//! Scoped legacy history queries over host repositories.

use im_protocol::protocol::{peer, InputPeer, Peer, UkMessage};
use im_protocol::{ProtocolResult, RpcContext};

use super::discussion::LegacyDiscussionQuery;
use super::read::{HistoryScope, LegacyRoomHistory};
use super::recent::{LegacyRecentMessage, LegacyRecentQuery};
use super::replies::{replies_response, LegacyRepliesQuery};
use super::views::LegacyViewsQuery;
use super::LegacyHistoryWindow;
use crate::routing::{enforce_user_peer_app, resolve_input_peer_with_default};

/// The compatibility RPC to decode and serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyHistoryMethod {
    Replies,
    Discussion,
    UnreadMentions,
    RecentLocations,
    Views,
}

/// Selectors understood by an app-scoped native private repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePrivateHistoryQuery {
    Replies {
        parent_id: i32,
        limit: u32,
        window: LegacyHistoryWindow,
    },
    Discussion {
        parent_id: i32,
    },
    Recent {
        limit: usize,
    },
}

/// Tenant authorization, storage, and message projection for legacy queries.
pub trait LegacyHistoryQueryHost {
    type Row;

    /// Checks that the tenant owns the authenticated app before decoding the request.
    fn require_tenant_app(&self, scope: HistoryScope) -> ProtocolResult<()>;

    /// Reads ordered rows from a native app-scoped private repository, if supported.
    fn read_native_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        query: NativePrivateHistoryQuery,
    ) -> ProtocolResult<Option<Vec<Self::Row>>>;

    /// Reads the bounded compatibility window in both directions of the private dialog.
    fn read_compat_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        fetch_limit: usize,
    ) -> ProtocolResult<Vec<Self::Row>>;

    /// Authorizes the room and reads its ordered candidate window and metadata.
    fn read_room(
        &self,
        scope: HistoryScope,
        peer: &Peer,
        fetch_limit: usize,
    ) -> ProtocolResult<LegacyRoomHistory<Self::Row>>;

    /// Exposes the legacy ID, sender and metadata used for filtering and counters.
    fn describe<'a>(&self, row: &'a Self::Row) -> LegacyRecentMessage<'a>;

    /// Returns the sender used to compute the discussion's outbox position.
    fn sender_id(&self, row: &Self::Row) -> i64;

    /// Projects a selected row to a compatibility wire message.
    fn project_row(&self, row: &Self::Row, peer: Option<&Peer>, app_id: i64) -> Option<UkMessage>;
}

/// Authorizes the peer, selects its repository path, and returns the original legacy response.
pub fn read_legacy_history_query(
    host: &impl LegacyHistoryQueryHost,
    context: &RpcContext,
    method: LegacyHistoryMethod,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let scope = HistoryScope::from_context(context)?;
    host.require_tenant_app(scope)?;
    match method {
        LegacyHistoryMethod::Replies => {
            read_replies(host, scope, LegacyRepliesQuery::decode(params)?)
        }
        LegacyHistoryMethod::Discussion => {
            read_discussion(host, scope, LegacyDiscussionQuery::decode(params)?)
        }
        LegacyHistoryMethod::UnreadMentions => {
            read_recent(host, scope, LegacyRecentQuery::mentions(params)?)
        }
        LegacyHistoryMethod::RecentLocations => {
            read_recent(host, scope, LegacyRecentQuery::locations(params)?)
        }
        LegacyHistoryMethod::Views => read_views(host, scope, LegacyViewsQuery::decode(params)?),
    }
}

/// Loads either a scoped private dialog or a room authorized by the host adapter.
fn read_candidates<H: LegacyHistoryQueryHost>(
    host: &H,
    scope: HistoryScope,
    input: &InputPeer,
    query: NativePrivateHistoryQuery,
    fetch_limit: usize,
) -> ProtocolResult<(LegacyRoomHistory<H::Row>, bool)> {
    let (peer, _) = resolve_input_peer_with_default(input, scope.caller_id, Some(scope.app_id))?;
    let Some(peer::Kind::PeerUser(user)) = peer.kind.as_ref() else {
        return Ok((host.read_room(scope, &peer, fetch_limit)?, false));
    };
    enforce_user_peer_app(user, scope.app_id)?;

    let native = host.read_native_private(scope, user.user_id, query)?;
    let filtered_thread =
        native.is_some() && !matches!(query, NativePrivateHistoryQuery::Recent { .. });
    let rows = match native {
        Some(rows) => rows,
        None => host.read_compat_private(scope, user.user_id, fetch_limit)?,
    };
    Ok((
        LegacyRoomHistory {
            chats: Vec::new(),
            peer: Some(peer),
            rows,
        },
        filtered_thread,
    ))
}

/// Falls back to filtering ordered candidates only when the native reply page is unavailable.
fn read_replies(
    host: &impl LegacyHistoryQueryHost,
    scope: HistoryScope,
    query: LegacyRepliesQuery,
) -> ProtocolResult<Vec<u8>> {
    let native = NativePrivateHistoryQuery::Replies {
        parent_id: query.parent_id,
        limit: query.limit,
        window: query.window,
    };
    let fetch_limit = (query.limit as usize * 6).clamp(30, 600);
    let (page, filtered_thread) = read_candidates(host, scope, &query.peer, native, fetch_limit)?;
    let rows = if filtered_thread {
        page.rows
    } else {
        query.select(
            page.rows,
            |row| host.describe(row).metadata,
            |row| host.describe(row).id,
        )
    };
    tracing::debug!(
        app_id = scope.app_id,
        returned = rows.len(),
        "read legacy message replies"
    );
    let messages = rows
        .into_iter()
        .filter_map(|row| host.project_row(&row, page.peer.as_ref(), scope.app_id))
        .collect();
    Ok(replies_response(messages, page.chats))
}

/// Reads the discussion's parent and direct replies without re-filtering its native page.
fn read_discussion(
    host: &impl LegacyHistoryQueryHost,
    scope: HistoryScope,
    query: LegacyDiscussionQuery,
) -> ProtocolResult<Vec<u8>> {
    let native = NativePrivateHistoryQuery::Discussion {
        parent_id: query.parent_id,
    };
    let (page, filtered_thread) = read_candidates(host, scope, &query.peer, native, 600)?;
    let rows = if filtered_thread {
        page.rows
    } else {
        query.select(
            page.rows,
            |row| host.describe(row).id,
            |row| host.describe(row).metadata,
        )
    };
    tracing::debug!(
        app_id = scope.app_id,
        returned = rows.len(),
        "read legacy message discussion"
    );
    let projected = rows.into_iter().map(|row| {
        (
            host.describe(&row).id,
            host.sender_id(&row) == scope.caller_id,
            host.project_row(&row, page.peer.as_ref(), scope.app_id),
        )
    });
    Ok(query.response(page.chats, projected))
}

/// Classifies a bounded recent window before applying the legacy mentions or locations page.
fn read_recent(
    host: &impl LegacyHistoryQueryHost,
    scope: HistoryScope,
    query: LegacyRecentQuery,
) -> ProtocolResult<Vec<u8>> {
    let limit = query.fetch_limit();
    let (page, _) = read_candidates(
        host,
        scope,
        &query.peer,
        NativePrivateHistoryQuery::Recent { limit },
        limit,
    )?;
    let rows = query.select(page.rows, scope.caller_id, |row| host.describe(row));
    let messages: Vec<_> = rows
        .iter()
        .filter_map(|row| host.project_row(row, page.peer.as_ref(), scope.app_id))
        .collect();
    tracing::debug!(
        app_id = scope.app_id,
        returned = messages.len(),
        "read filtered message history"
    );
    Ok(query.response(messages, page.chats))
}

/// Uses the authorized recent window to project read-only message counters.
fn read_views(
    host: &impl LegacyHistoryQueryHost,
    scope: HistoryScope,
    query: LegacyViewsQuery,
) -> ProtocolResult<Vec<u8>> {
    let limit = query.fetch_limit();
    let (page, _) = read_candidates(
        host,
        scope,
        &query.peer,
        NativePrivateHistoryQuery::Recent { limit },
        limit,
    )?;
    tracing::debug!(
        app_id = scope.app_id,
        candidates = page.rows.len(),
        "read scoped message counters"
    );
    Ok(query.response(
        page.chats,
        page.rows.iter().map(|row| {
            let row = host.describe(row);
            (row.id, row.metadata)
        }),
    ))
}
