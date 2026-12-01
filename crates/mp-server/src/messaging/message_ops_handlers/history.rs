//! messages.getHistory / getReplies / getDiscussionMessage / getUnreadMentions / getRecentLocations handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use crate::repository::PrivateHistoryQuery;
use mp_im::envelope::rpc::read::read_canonical_history;
use mp_im::routing::history::legacy_queries::{
    read_legacy_history_query, LegacyHistoryMethod, LegacyHistoryQueryHost,
    NativePrivateHistoryQuery,
};
use mp_im::routing::history::read::{
    read_message_history, HistoryReadHost, HistoryScope, LegacyRoomHistory,
};
use mp_im::routing::history::recent::LegacyRecentMessage;
use mp_im::routing::history::LegacyHistoryWindow;

/// Adapts one set of native message and room repositories to the shared history handlers.
pub(super) struct HistoryRepositories {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl HistoryRepositories {
    /// Captures the same platform repositories for every history query.
    pub(super) fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        }
    }
}

pub struct MessagesGetHistoryHandler(HistoryRepositories);

impl MessagesGetHistoryHandler {
    /// Creates the RPC handler using the platform history repositories.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self(HistoryRepositories::new(
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        ))
    }
}

impl RpcHandler for MessagesGetHistoryHandler {
    /// Dispatches explicit canonical coordinates and legacy peer requests in their own ID spaces.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_message_history(&self.0, context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGethistory as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

impl HistoryReadHost for HistoryRepositories {
    type Row = MessageEntity;

    /// Verifies ownership with the platform's app mapping repository.
    fn require_tenant_app(&self, scope: HistoryScope) -> ProtocolResult<()> {
        ensure_tenant_app_scope(&self.tenant_app_mappings, scope.tenant_id, scope.app_id)
    }

    /// Supplies the platform's canonical history repository to the shared V2 handler.
    fn read_canonical(
        &self,
        context: &RpcContext,
        request: &MessagesGetHistoryRequest,
    ) -> ProtocolResult<Vec<u8>> {
        read_canonical_history(context, request, |query| {
            block_on_repo(self.message_repo.read_envelope_history(query))
        })
    }

    /// Reads the private window inside the authenticated application's repository scope.
    fn read_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        window: LegacyHistoryWindow,
        limit: usize,
    ) -> ProtocolResult<Option<Vec<MessageEntity>>> {
        block_on_repo(
            self.message_repo
                .read_private_history(private_history_query(scope, peer_id, window, limit as u32)),
        )
    }

    /// Authorizes the requested room and loads its application-scoped history candidates.
    fn read_room(
        &self,
        scope: HistoryScope,
        peer: &Peer,
        fetch_limit: usize,
    ) -> ProtocolResult<LegacyRoomHistory<MessageEntity>> {
        let (chats, target_type, target_id, peer) = resolve_messages_peer_scope_for_app(
            scope.app_id,
            scope.caller_id,
            peer,
            &self.chat_repo,
            &self.chat_participant_repo,
            &self.channel_repo,
            &self.channel_participant_repo,
        )?;
        let rows = load_target_messages(
            &self.message_repo,
            scope.app_id,
            target_type,
            &target_id,
            fetch_limit,
        )?;
        Ok(LegacyRoomHistory { chats, peer, rows })
    }

    /// Retains ID recovery for legacy rows whose ID only exists in metadata.
    fn message_id(&self, row: &MessageEntity) -> i32 {
        protocol_message_id_from_entity(row)
    }

    /// Projects platform rows using the existing file and message conversion.
    fn project_row(
        &self,
        row: &MessageEntity,
        peer: Option<&Peer>,
        app_id: i64,
    ) -> Option<UkMessage> {
        uk_message_zymix_from_entity(row, peer.cloned(), Some(app_id))
    }
}

/// Translates the shared legacy coordinates to the current repository query.
fn private_history_query(
    scope: HistoryScope,
    peer_id: i64,
    window: LegacyHistoryWindow,
    limit: u32,
) -> PrivateHistoryQuery {
    PrivateHistoryQuery {
        tenant_id: scope.tenant_id,
        app_id: scope.app_id,
        caller_id: scope.caller_id,
        peer_id,
        before_id: window.before_id,
        after_id: window.after_id,
        skip: window.skip,
        limit,
    }
}

impl LegacyHistoryQueryHost for HistoryRepositories {
    type Row = MessageEntity;

    /// Uses the same tenant binding as the primary history route.
    fn require_tenant_app(&self, scope: HistoryScope) -> ProtocolResult<()> {
        HistoryReadHost::require_tenant_app(self, scope)
    }

    /// Reads a native reply, discussion, or recent window in the authorized private dialog.
    fn read_native_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        query: NativePrivateHistoryQuery,
    ) -> ProtocolResult<Option<Vec<MessageEntity>>> {
        match query {
            NativePrivateHistoryQuery::Replies {
                parent_id,
                limit,
                window,
            } => {
                let query = private_history_query(scope, peer_id, window, limit);
                block_on_repo(self.message_repo.read_private_replies(query, parent_id))
            }
            NativePrivateHistoryQuery::Discussion { parent_id } => {
                let window = LegacyHistoryWindow::new(0, 0, 0, 0);
                let query = private_history_query(
                    scope,
                    peer_id,
                    window,
                    mp_im::routing::history::discussion::LegacyDiscussionQuery::LIMIT,
                );
                block_on_repo(self.message_repo.read_private_discussion(query, parent_id))
            }
            NativePrivateHistoryQuery::Recent { limit } => {
                let mut rows = block_on_repo(self.message_repo.read_recent_private_dialog(
                    scope.tenant_id,
                    scope.app_id,
                    scope.caller_id,
                    peer_id,
                    limit as u32,
                ))?;
                if let Some(rows) = &mut rows {
                    sort_history_rows(rows);
                }
                Ok(rows)
            }
        }
    }

    /// Reuses the compatibility window assembled from both participants' native feeds.
    fn read_compat_private(
        &self,
        scope: HistoryScope,
        peer_id: i64,
        fetch_limit: usize,
    ) -> ProtocolResult<Vec<MessageEntity>> {
        load_private_dialog_messages(
            &self.message_repo,
            scope.app_id,
            scope.caller_id,
            peer_id,
            fetch_limit,
        )
    }

    /// Reuses the same native group and channel membership checks as primary history.
    fn read_room(
        &self,
        scope: HistoryScope,
        peer: &Peer,
        fetch_limit: usize,
    ) -> ProtocolResult<LegacyRoomHistory<MessageEntity>> {
        HistoryReadHost::read_room(self, scope, peer, fetch_limit)
    }

    /// Exposes recovered IDs and sender metadata without projecting the full wire message.
    fn describe<'a>(&self, row: &'a MessageEntity) -> LegacyRecentMessage<'a> {
        let sender_id = self.sender_id(row);
        LegacyRecentMessage {
            id: protocol_message_id_from_entity(row),
            sender_id: (sender_id > 0).then_some(sender_id),
            content: &row.content,
            message_type: &row.message_type,
            metadata: row.metadata.as_ref(),
        }
    }

    /// Preserves protocol sender overrides and the stored sender used in discussion positions.
    fn sender_id(&self, row: &MessageEntity) -> i64 {
        message_sender_id(row).unwrap_or(row.sender_id)
    }

    /// Uses the primary history route's wire projection for the selected row.
    fn project_row(
        &self,
        row: &MessageEntity,
        peer: Option<&Peer>,
        app_id: i64,
    ) -> Option<UkMessage> {
        HistoryReadHost::project_row(self, row, peer, app_id)
    }
}

pub struct MessagesGetRepliesHandler(HistoryRepositories);

impl MessagesGetRepliesHandler {
    /// Creates the RPC handler using the platform history repositories.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self(HistoryRepositories::new(
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        ))
    }
}

impl RpcHandler for MessagesGetRepliesHandler {
    /// Authorizes the peer before reading replies in its legacy message ID space.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_legacy_history_query(&self.0, context, LegacyHistoryMethod::Replies, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetreplies as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetDiscussionMessageHandler(HistoryRepositories);

impl MessagesGetDiscussionMessageHandler {
    /// Creates the RPC handler using the platform history repositories.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self(HistoryRepositories::new(
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        ))
    }
}

impl RpcHandler for MessagesGetDiscussionMessageHandler {
    /// Authorizes the discussion and reads its parent and replies in the selected peer.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_legacy_history_query(&self.0, context, LegacyHistoryMethod::Discussion, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdiscussionmessage as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetUnreadMentionsHandler(HistoryRepositories);

impl MessagesGetUnreadMentionsHandler {
    /// Creates the RPC handler using the platform history repositories.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self(HistoryRepositories::new(
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        ))
    }
}

impl RpcHandler for MessagesGetUnreadMentionsHandler {
    /// Validates the connection scope before reading the filtered history page.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_legacy_history_query(
            &self.0,
            context,
            LegacyHistoryMethod::UnreadMentions,
            params,
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetunreadmentions as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Verifies the authenticated tenant owns the application before data access.
pub(super) fn ensure_tenant_app_scope(
    tenant_app_mappings: &Arc<dyn TenantAppMappingRepository>,
    tenant_id: uuid::Uuid,
    app_id: i64,
) -> ProtocolResult<()> {
    if !block_on_repo(tenant_app_mappings.is_bound_to_tenant(tenant_id, app_id))? {
        return Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".to_string(),
        ));
    }
    Ok(())
}

pub struct MessagesGetRecentLocationsHandler(HistoryRepositories);

impl MessagesGetRecentLocationsHandler {
    /// Creates the RPC handler using the platform history repositories.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self(HistoryRepositories::new(
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        ))
    }
}

impl RpcHandler for MessagesGetRecentLocationsHandler {
    /// Validates the connection scope before reading the filtered history page.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_legacy_history_query(
            &self.0,
            context,
            LegacyHistoryMethod::RecentLocations,
            params,
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetrecentlocations as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
