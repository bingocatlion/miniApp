//! messages.getFullChat / getMessages / getMessagesViews / getChats handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::history::HistoryRepositories;
use super::*;
use mp_im::routing::chat_details::{
    read_chat_batch, read_full_chat, FullChatMember, FullChatMemberRole, FullChatReadHost,
    FullChatRecord,
};
use mp_im::routing::history::legacy_queries::{read_legacy_history_query, LegacyHistoryMethod};
use mp_im::routing::history::lookup::{
    lookup_messages, LookupIdentity, MessageLookupHost, MessageLookupScope,
};
use mp_im::routing::tenant_scope::AuthenticatedAppScope;

pub struct MessagesGetFullChatHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetFullChatHandler {
    /// Creates a new `MessagesGetFullChatHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            chat_repo,
            chat_participant_repo,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetFullChatHandler {
    /// Authorizes group metadata and each member page in the connection's application.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_full_chat(self, context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetfullchat as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

impl FullChatReadHost for MessagesGetFullChatHandler {
    /// Resolves the tenant binding through the same repository as legacy history.
    fn require_tenant_app(&self, scope: AuthenticatedAppScope) -> ProtocolResult<()> {
        ensure_tenant_app_scope(&self.tenant_app_mappings, scope.tenant_id, scope.app_id)
    }

    /// Checks the caller's membership through the configured group repository.
    fn is_member(&self, scope: AuthenticatedAppScope, chat_id: i64) -> ProtocolResult<bool> {
        block_on_repo(self.chat_participant_repo.is_member_for_app(
            scope.app_id,
            chat_id,
            scope.caller_id,
        ))
    }

    /// Maps the application-scoped group row to the shared response fields.
    fn read_chat(
        &self,
        scope: AuthenticatedAppScope,
        chat_id: i64,
    ) -> ProtocolResult<Option<FullChatRecord>> {
        Ok(
            block_on_repo(self.chat_repo.find_by_id_for_app(scope.app_id, chat_id))?
                .filter(|chat| chat.deleted_at.is_none())
                .map(|chat| FullChatRecord {
                    summary: to_chat_result(&chat),
                    id: chat.id,
                    creator_id: chat.creator_id,
                    about: chat.about,
                    pts: chat.pts,
                }),
        )
    }

    /// Reuses the application-scoped roster pager and maps stored member roles.
    fn read_members(
        &self,
        scope: AuthenticatedAppScope,
        chat_id: i64,
    ) -> ProtocolResult<Vec<FullChatMember>> {
        Ok(
            collect_chat_members_for_app(&self.chat_participant_repo, scope.app_id, chat_id)?
                .into_iter()
                .map(|participant| FullChatMember {
                    user_id: participant.user_id,
                    role: match participant.role {
                        ParticipantRole::Creator => FullChatMemberRole::Creator,
                        ParticipantRole::Admin => FullChatMemberRole::Admin,
                        ParticipantRole::Member => FullChatMemberRole::Member,
                    },
                    inviter_id: participant.inviter_id,
                    joined_at_seconds: participant.joined_at.timestamp(),
                })
                .collect(),
        )
    }
}

pub struct MessagesGetMessagesHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
}

impl MessagesGetMessagesHandler {
    /// Creates a new `MessagesGetMessagesHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            chat_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
        }
    }
}

impl MessageLookupHost for MessagesGetMessagesHandler {
    type Row = MessageEntity;

    /// Reads a scoped account window where supported, retaining the legacy fallback.
    fn recent_account(
        &self,
        scope: MessageLookupScope,
        limit: u32,
    ) -> ProtocolResult<Vec<Self::Row>> {
        match block_on_repo(self.message_repo.find_recent_by_user_for_app(
            scope.app_id,
            scope.user_id,
            limit,
        ))? {
            Some(rows) => Ok(rows),
            None => Ok(block_on_repo(
                self.message_repo
                    .find_by_user(scope.user_id, Pagination::new(1, limit)),
            )?
            .items),
        }
    }

    /// Reads the designated stream from the existing application-scoped repository.
    fn recent_target(
        &self,
        app_id: i64,
        kind: &str,
        id: i64,
        limit: u32,
    ) -> ProtocolResult<Vec<Self::Row>> {
        block_on_repo(self.message_repo.find_latest_by_target_for_app(
            app_id,
            kind,
            &id.to_string(),
            limit,
        ))
    }

    /// Reads older rows by the requested protocol IDs in the application.
    fn indexed(&self, app_id: i64, ids: &[i32]) -> ProtocolResult<Vec<Self::Row>> {
        block_on_repo(self.message_repo.find_by_protocol_message_ids(app_id, ids))
    }

    /// Maps current non-deleted chat memberships from the platform repository.
    fn chat_ids(&self, scope: MessageLookupScope) -> ProtocolResult<Vec<i64>> {
        let chats = block_on_repo(
            self.chat_repo
                .list_by_user_for_app(scope.app_id, scope.user_id),
        )?;
        Ok(chats
            .into_iter()
            .filter(|chat| chat.deleted_at.is_none())
            .map(|chat| chat.id)
            .collect())
    }

    /// Maps active channels visible through ownership or membership in the connected app.
    fn channel_ids(&self, scope: MessageLookupScope) -> ProtocolResult<Vec<i64>> {
        let channels = list_visible_channels_for_app(
            &self.channel_repo,
            &self.channel_participant_repo,
            scope.app_id,
            scope.user_id,
        )?;
        Ok(channels.into_iter().map(|channel| channel.id).collect())
    }

    /// Resolves the native or legacy protocol ID for an unprojected storage row.
    fn identity(&self, row: &Self::Row) -> LookupIdentity {
        LookupIdentity {
            protocol_id: protocol_message_id_from_entity(row),
            app_id: row.app_id,
            sender_id: row.sender_id,
        }
    }

    /// Recovers the stored peer using the original application hint for legacy rows.
    fn target(&self, row: &Self::Row, app_id: i64) -> Option<Peer> {
        peer_from_message_target(row, Some(app_id))
    }

    /// Converts an already-authorized row to the compatibility wire model.
    fn project(&self, row: &Self::Row, target: Peer, app_id: i64) -> Option<UkMessage> {
        uk_message_zymix_from_entity(row, Some(target), Some(app_id))
    }
}

impl RpcHandler for MessagesGetMessagesHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        lookup_messages(self, context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetmessages as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetMessagesViewsHandler(HistoryRepositories);

impl MessagesGetMessagesViewsHandler {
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

impl RpcHandler for MessagesGetMessagesViewsHandler {
    /// Authorizes the peer and computes the original read-only counter response.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_legacy_history_query(&self.0, context, LegacyHistoryMethod::Views, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetmessagesviews as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetChatsHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
}

impl MessagesGetChatsHandler {
    /// Creates a new `MessagesGetChatsHandler`.
    pub fn new(chat_repo: Arc<dyn ChatRepository>) -> Self {
        Self { chat_repo }
    }
}

impl RpcHandler for MessagesGetChatsHandler {
    /// Serves the compatibility batch using the application's group membership list.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        read_chat_batch(
            context,
            params,
            |app_id, caller_id| {
                block_on_repo(self.chat_repo.list_by_user_for_app(app_id, caller_id))
            },
            |chat| chat.deleted_at.is_none().then_some(chat.id),
            to_chat_result,
        )
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetchats as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
