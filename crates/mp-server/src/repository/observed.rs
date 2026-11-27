use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
#[cfg(feature = "im")]
use im_protocol::{
    protocol::{
        MessagesGetDialogsRequest, MessagesGetDialogsResponse, MessagesGetPeerDialogsResponse,
        StateEntry,
    },
    ProtocolResult,
};

use crate::monitoring::SystemMetrics;

use super::{
    AuthRefreshSessionEntity, AuthRefreshSessionFilter, AuthRefreshSessionRepository,
    AuthSessionScope, CasbinFilter, CasbinRepository, CasbinRule, DocumentEntity, DocumentFilter,
    DocumentRepository, FileEntity, FileFilter, FileRepository, MenuEntity, MenuFilter,
    MenuRepository, NewAuthRefreshSessionEntity, NewDocumentEntity, NewFileEntity, NewMenuEntity,
    NewTenantEntity, NewUserEntity, PagedResult, Pagination, RepositoryError,
    TenantAppMappingEntity, TenantAppMappingFilter, TenantAppMappingRepository, TenantEntity,
    TenantFilter, TenantRepository, UpdateDocumentEntity, UpdateFileEntity, UpdateMenuEntity,
    UpdateTenantEntity, UpdateUserEntity, UserEntity, UserFilter, UserRepository,
};

// IM / social repository wrappers (feature `im`, backend-copy-plan §2.4).
#[cfg(feature = "im")]
use super::{
    chat_channel_entities::{
        ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole, ChatEntity,
        ChatParticipantEntity, FeedAuthorFollowStateEntity, FeedMessageRefEntity,
        FeedPostInteractionEntity, FeedShareEntity, ForumTopicEntity, JoinRequestEntity,
        MatchmakingFilter, NewChannelEntity, NewChannelParticipantEntity, NewChatEntity,
        NewChatParticipantEntity, NewForumTopicEntity, NewMatchmakingEntity,
        NewMatchmakingTemplateEntity, NewModerationKeywordEntity, NewReportEntity, ParticipantRole,
        PrivacyRuleEntity, ReportFilter, ReportStatus, UpdateChannelEntity, UpdateChatEntity,
        UpdateForumTopicEntity, UpdateMatchmakingEntity, UpdateMatchmakingTemplateEntity,
        UpdateModerationKeywordEntity,
    },
    chat_channel_traits::{
        ChannelFilter, ChannelParticipantRepository, ChannelRepository, ChatFilter,
        ChatParticipantRepository, ChatRepository, ContactRepository, FeedInteractionRepository,
        ForumTopicRepository, JoinRequestRepository, MatchmakingRepository,
        MatchmakingTemplateRepository, ModerationKeywordRepository, ReportRepository,
    },
    dialog_repository::{DialogData, DialogRepository, EnvelopeDmRead},
    AdminBotAccountEntity, AdminBotAccountFilter, AdminBotAccountRepository, AdminLogEventEntity,
    AdminLogRepository, EnvelopeHistoryPage, EnvelopeHistoryQuery, HistoryDeleteScope,
    MatchmakingEntity, MatchmakingTemplateEntity, MessageEntity, MessageRepository,
    ModerationKeywordEntity, NewAdminLogEventEntity, NewMessageEntity, PrivateHistoryQuery,
    ReportEntity,
};

pub struct ObservedUserRepository {
    inner: Arc<dyn UserRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedUserRepository {
    pub fn new(
        inner: Arc<dyn UserRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    #[allow(async_fn_in_trait)]
    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "user", operation, status, duration_ms);
        result
    }
}

#[async_trait]
impl UserRepository for ObservedUserRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    #[cfg(feature = "im")]
    async fn find_platform_im_profile(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<super::PlatformImUserProfile>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .find_platform_im_profile(tenant_id, app_id, user_id),
        )
        .await
    }

    async fn find_by_username_global(
        &self,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_username_global(username))
            .await
    }

    async fn find_by_username(
        &self,
        tenant_id: uuid::Uuid,
        username: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_username(tenant_id, username))
            .await
    }

    async fn find_by_email(
        &self,
        tenant_id: uuid::Uuid,
        email: &str,
    ) -> Result<Option<UserEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_email(tenant_id, email))
            .await
    }

    async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
        self.observe("write", self.inner.create(user)).await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateUserEntity,
    ) -> Result<UserEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn update_username(
        &self,
        id: i64,
        username: &str,
    ) -> Result<UserEntity, RepositoryError> {
        self.observe("update", self.inner.update_username(id, username))
            .await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.soft_delete(id)).await
    }

    async fn list(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<UserEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }

    async fn username_exists(
        &self,
        tenant_id: uuid::Uuid,
        username: &str,
    ) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.username_exists(tenant_id, username))
            .await
    }

    async fn email_exists(
        &self,
        tenant_id: uuid::Uuid,
        email: &str,
    ) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.email_exists(tenant_id, email))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedMessageRepository {
    inner: Arc<dyn MessageRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedMessageRepository {
    pub fn new(
        inner: Arc<dyn MessageRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "message",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl MessageRepository for ObservedMessageRepository {
    async fn find_by_id(&self, id: uuid::Uuid) -> Result<Option<MessageEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn create(&self, message: NewMessageEntity) -> Result<MessageEntity, RepositoryError> {
        self.observe("write", self.inner.create(message)).await
    }

    #[cfg(feature = "diesel-backend")]
    fn transactional_pool(&self) -> Option<crate::db::DbPool> {
        self.inner.transactional_pool()
    }

    async fn find_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_user(user_id, pagination))
            .await
    }

    /// Preserves the inner repository's scoped private message feed.
    async fn find_private_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<Option<PagedResult<MessageEntity>>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .find_private_by_user_for_app(app_id, user_id, pagination),
        )
        .await
    }

    async fn find_latest_by_target(
        &self,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .find_latest_by_target(target_type, target_id, limit),
        )
        .await
    }

    async fn find_latest_by_target_for_app(
        &self,
        app_id: i64,
        target_type: &str,
        target_id: &str,
        limit: u32,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .find_latest_by_target_for_app(app_id, target_type, target_id, limit),
        )
        .await
    }

    /// Preserves the inner repository's native private-history capability.
    async fn read_private_history(
        &self,
        query: PrivateHistoryQuery,
    ) -> Result<Option<Vec<MessageEntity>>, RepositoryError> {
        self.observe("read", self.inner.read_private_history(query))
            .await
    }

    /// Records canonical history reads while preserving the verified native query.
    async fn read_envelope_history(
        &self,
        query: EnvelopeHistoryQuery,
    ) -> Result<Option<EnvelopeHistoryPage>, RepositoryError> {
        self.observe("read", self.inner.read_envelope_history(query))
            .await
    }

    async fn find_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .find_by_protocol_message_ids(app_id, protocol_message_ids),
        )
        .await
    }

    async fn delete_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
    ) -> Result<usize, RepositoryError> {
        self.observe(
            "delete",
            self.inner
                .delete_by_protocol_message_ids(app_id, protocol_message_ids),
        )
        .await
    }

    async fn delete_history(
        &self,
        scope: HistoryDeleteScope,
    ) -> Result<Vec<MessageEntity>, RepositoryError> {
        self.observe("delete", self.inner.delete_history(scope))
            .await
    }

    async fn merge_metadata_by_protocol_message_id(
        &self,
        app_id: i64,
        protocol_message_id: i32,
        metadata_patch: serde_json::Value,
    ) -> Result<usize, RepositoryError> {
        self.observe(
            "update",
            self.inner.merge_metadata_by_protocol_message_id(
                app_id,
                protocol_message_id,
                metadata_patch,
            ),
        )
        .await
    }

    async fn mark_contents_read_by_protocol_message_ids(
        &self,
        app_id: i64,
        protocol_message_ids: &[i32],
        user_id: i64,
        read_at: i64,
    ) -> Result<usize, RepositoryError> {
        self.observe(
            "update",
            self.inner.mark_contents_read_by_protocol_message_ids(
                app_id,
                protocol_message_ids,
                user_id,
                read_at,
            ),
        )
        .await
    }

    async fn mark_as_read(
        &self,
        message_id: uuid::Uuid,
        user_id: i64,
    ) -> Result<(), RepositoryError> {
        self.observe("update", self.inner.mark_as_read(message_id, user_id))
            .await
    }

    async fn store_offline_message(
        &self,
        message: &crate::messaging::offline_handler::OfflineMessage,
    ) -> Result<(), RepositoryError> {
        self.observe("write", self.inner.store_offline_message(message))
            .await
    }

    async fn update_offline_message(
        &self,
        message: &crate::messaging::offline_handler::OfflineMessage,
    ) -> Result<(), RepositoryError> {
        self.observe("update", self.inner.update_offline_message(message))
            .await
    }

    async fn delete_offline_message(&self, message_id: uuid::Uuid) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.delete_offline_message(message_id))
            .await
    }

    async fn load_all_offline_messages(
        &self,
    ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError> {
        self.observe("read", self.inner.load_all_offline_messages())
            .await
    }

    async fn load_user_offline_messages(
        &self,
        user_id: i64,
    ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError> {
        self.observe("read", self.inner.load_user_offline_messages(user_id))
            .await
    }
}

pub struct ObservedFileRepository {
    inner: Arc<dyn FileRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedFileRepository {
    pub fn new(
        inner: Arc<dyn FileRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "file", operation, status, duration_ms);
        result
    }
}

#[async_trait]
impl FileRepository for ObservedFileRepository {
    async fn find_by_id(&self, id: uuid::Uuid) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn find_by_file_id(&self, file_id: &str) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_file_id(file_id))
            .await
    }

    async fn find_by_md5(
        &self,
        tenant_id: uuid::Uuid,
        bucket: &str,
        md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_md5(tenant_id, bucket, md5))
            .await
    }

    async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
        self.observe("write", self.inner.create(file)).await
    }

    async fn update(
        &self,
        id: uuid::Uuid,
        update: UpdateFileEntity,
    ) -> Result<FileEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn update_uploaded_parts(
        &self,
        id: uuid::Uuid,
        count: i32,
    ) -> Result<(), RepositoryError> {
        self.observe("update", self.inner.update_uploaded_parts(id, count))
            .await
    }

    async fn soft_delete(&self, id: uuid::Uuid) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.soft_delete(id)).await
    }

    async fn list(
        &self,
        filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }

    async fn list_by_uploader(
        &self,
        uploader_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_uploader(uploader_id, pagination))
            .await
    }
}

pub struct ObservedTenantRepository {
    inner: Arc<dyn TenantRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedTenantRepository {
    pub fn new(
        inner: Arc<dyn TenantRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "tenant", operation, status, duration_ms);
        result
    }
}

#[async_trait]
impl TenantRepository for ObservedTenantRepository {
    async fn find_by_id(&self, id: uuid::Uuid) -> Result<Option<TenantEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn find_by_domain(&self, domain: &str) -> Result<Option<TenantEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_domain(domain))
            .await
    }

    async fn create(&self, tenant: NewTenantEntity) -> Result<TenantEntity, RepositoryError> {
        self.observe("write", self.inner.create(tenant)).await
    }

    async fn update(
        &self,
        id: uuid::Uuid,
        update: UpdateTenantEntity,
    ) -> Result<TenantEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn delete(&self, id: uuid::Uuid) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.delete(id)).await
    }

    async fn list(
        &self,
        filter: TenantFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }
}

pub struct ObservedTenantAppMappingRepository {
    inner: Arc<dyn TenantAppMappingRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedTenantAppMappingRepository {
    pub fn new(
        inner: Arc<dyn TenantAppMappingRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "tenant_app_mapping",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[async_trait]
impl TenantAppMappingRepository for ObservedTenantAppMappingRepository {
    async fn list(
        &self,
        filter: TenantAppMappingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }

    /// Preserves the inner repository's ability to check the exact app binding.
    async fn is_bound_to_tenant(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.is_bound_to_tenant(tenant_id, app_id))
            .await
    }

    async fn upsert(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        label: Option<String>,
    ) -> Result<(), RepositoryError> {
        self.observe("write", self.inner.upsert(tenant_id, app_id, label))
            .await
    }

    async fn delete(&self, tenant_id: uuid::Uuid, app_id: i64) -> Result<usize, RepositoryError> {
        self.observe("delete", self.inner.delete(tenant_id, app_id))
            .await
    }

    async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
        self.observe("read", self.inner.list_negative_app_ids())
            .await
    }
}

pub struct ObservedMenuRepository {
    inner: Arc<dyn MenuRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedMenuRepository {
    pub fn new(
        inner: Arc<dyn MenuRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "menu", operation, status, duration_ms);
        result
    }
}

#[async_trait]
impl MenuRepository for ObservedMenuRepository {
    async fn find_by_id(&self, id: i32) -> Result<Option<MenuEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn find_by_tenant(
        &self,
        tenant_id: Option<uuid::Uuid>,
    ) -> Result<Vec<MenuEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_tenant(tenant_id))
            .await
    }

    async fn find_children(&self, parent_id: i32) -> Result<Vec<MenuEntity>, RepositoryError> {
        self.observe("read", self.inner.find_children(parent_id))
            .await
    }

    async fn create(&self, menu: NewMenuEntity) -> Result<MenuEntity, RepositoryError> {
        self.observe("write", self.inner.create(menu)).await
    }

    async fn update(
        &self,
        id: i32,
        update: UpdateMenuEntity,
    ) -> Result<MenuEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn soft_delete(&self, id: i32) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.soft_delete(id)).await
    }

    async fn list(
        &self,
        filter: MenuFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MenuEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedChatRepository {
    inner: Arc<dyn ChatRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedChatRepository {
    pub fn new(
        inner: Arc<dyn ChatRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "chat", operation, status, duration_ms);
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ChatRepository for ObservedChatRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn create(&self, chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
        self.observe("write", self.inner.create(chat)).await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateChatEntity,
    ) -> Result<ChatEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.soft_delete(id)).await
    }

    async fn list_by_user(&self, user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_user(user_id)).await
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Vec<ChatEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_user_for_app(app_id, user_id))
            .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChatFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
        self.observe("read", self.inner.search(query, filter, pagination))
            .await
    }

    async fn increment_pts(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        self.observe("update", self.inner.increment_pts(chat_id))
            .await
    }

    async fn update_participant_count(
        &self,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe(
            "update",
            self.inner.update_participant_count(chat_id, delta),
        )
        .await
    }

    async fn update_participant_count_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe(
            "update",
            self.inner
                .update_participant_count_for_app(app_id, chat_id, delta),
        )
        .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedChatParticipantRepository {
    inner: Arc<dyn ChatParticipantRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedChatParticipantRepository {
    pub fn new(
        inner: Arc<dyn ChatParticipantRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "chat_participant",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ChatParticipantRepository for ObservedChatParticipantRepository {
    async fn add(
        &self,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        self.observe("write", self.inner.add(participant)).await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        participant: NewChatParticipantEntity,
    ) -> Result<ChatParticipantEntity, RepositoryError> {
        self.observe("write", self.inner.add_for_app(app_id, participant))
            .await
    }

    async fn remove(&self, chat_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.remove(chat_id, user_id))
            .await
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "delete",
            self.inner.remove_for_app(app_id, chat_id, user_id),
        )
        .await
    }

    async fn get(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.get(chat_id, user_id)).await
    }

    async fn get_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.get_for_app(app_id, chat_id, user_id))
            .await
    }

    async fn list_by_chat(
        &self,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_chat(chat_id, pagination))
            .await
    }

    async fn count(&self, chat_id: i64) -> Result<i64, RepositoryError> {
        self.observe("read", self.inner.count(chat_id)).await
    }

    async fn update_role(
        &self,
        chat_id: i64,
        user_id: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner.update_role(chat_id, user_id, role, admin_rights),
        )
        .await
    }

    async fn update_role_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
        role: ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner
                .update_role_for_app(app_id, chat_id, user_id, role, admin_rights),
        )
        .await
    }

    async fn list_by_chat_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner.list_by_chat_for_app(app_id, chat_id, pagination),
        )
        .await
    }

    async fn is_member(&self, chat_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.is_member(chat_id, user_id))
            .await
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        chat_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe(
            "read",
            self.inner.is_member_for_app(app_id, chat_id, user_id),
        )
        .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedContactRepository {
    inner: Arc<dyn ContactRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedContactRepository {
    pub fn new(
        inner: Arc<dyn ContactRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "contact",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ContactRepository for ObservedContactRepository {
    async fn add_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        self.observe("write", self.inner.add_contacts(user_id, contact_user_ids))
            .await
    }

    async fn get_contacts(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        self.observe("read", self.inner.get_contacts(user_id)).await
    }

    async fn remove_contacts(
        &self,
        user_id: i64,
        contact_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "delete",
            self.inner.remove_contacts(user_id, contact_user_ids),
        )
        .await
    }

    async fn has_contact(
        &self,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.has_contact(user_id, contact_user_id))
            .await
    }

    async fn block_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<Vec<i64>, RepositoryError> {
        self.observe("write", self.inner.block_users(user_id, blocked_user_ids))
            .await
    }

    async fn unblock_users(
        &self,
        user_id: i64,
        blocked_user_ids: Vec<i64>,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "delete",
            self.inner.unblock_users(user_id, blocked_user_ids),
        )
        .await
    }

    async fn get_blocked_users(&self, user_id: i64) -> Result<Vec<i64>, RepositoryError> {
        self.observe("read", self.inner.get_blocked_users(user_id))
            .await
    }

    async fn is_blocked(
        &self,
        user_id: i64,
        blocked_user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.is_blocked(user_id, blocked_user_id))
            .await
    }

    async fn set_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: String,
        rules: Vec<PrivacyRuleEntity>,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner.set_privacy_rules(user_id, privacy_key, rules),
        )
        .await
    }

    async fn get_privacy_rules(
        &self,
        user_id: i64,
        privacy_key: &str,
    ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError> {
        self.observe("read", self.inner.get_privacy_rules(user_id, privacy_key))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedChannelRepository {
    inner: Arc<dyn ChannelRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedChannelRepository {
    pub fn new(
        inner: Arc<dyn ChannelRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "channel",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ChannelRepository for ObservedChannelRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn find_by_id_for_app(
        &self,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id_for_app(app_id, id))
            .await
    }

    async fn list_by_ids_for_app(
        &self,
        app_id: i64,
        ids: &[i64],
    ) -> Result<Vec<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_ids_for_app(app_id, ids))
            .await
    }

    async fn list_by_creator_for_app(
        &self,
        app_id: i64,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .list_by_creator_for_app(app_id, creator_id, pagination),
        )
        .await
    }

    async fn list_for_app(
        &self,
        app_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.list_for_app(app_id, pagination))
            .await
    }

    async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_ids(ids)).await
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_username(username))
            .await
    }

    async fn create(&self, channel: NewChannelEntity) -> Result<ChannelEntity, RepositoryError> {
        self.observe("write", self.inner.create(channel)).await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.soft_delete(id)).await
    }

    async fn username_exists(&self, username: &str) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.username_exists(username))
            .await
    }

    async fn increment_pts(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe("update", self.inner.increment_pts(channel_id))
            .await
    }

    async fn update_participant_count(
        &self,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe(
            "update",
            self.inner.update_participant_count(channel_id, delta),
        )
        .await
    }

    async fn update_participant_count_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, RepositoryError> {
        self.observe(
            "update",
            self.inner
                .update_participant_count_for_app(app_id, channel_id, delta),
        )
        .await
    }

    async fn search(
        &self,
        query: &str,
        filter: ChannelFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
        self.observe("read", self.inner.search(query, filter, pagination))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedChannelParticipantRepository {
    inner: Arc<dyn ChannelParticipantRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedChannelParticipantRepository {
    pub fn new(
        inner: Arc<dyn ChannelParticipantRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "channel_participant",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ChannelParticipantRepository for ObservedChannelParticipantRepository {
    async fn add(
        &self,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        self.observe("write", self.inner.add(participant)).await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, RepositoryError> {
        self.observe("write", self.inner.add_for_app(app_id, participant))
            .await
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.remove(channel_id, user_id))
            .await
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "delete",
            self.inner.remove_for_app(app_id, channel_id, user_id),
        )
        .await
    }

    async fn get(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.get(channel_id, user_id))
            .await
    }

    async fn get_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.get_for_app(app_id, channel_id, user_id))
            .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_channel(channel_id, pagination))
            .await
    }

    async fn list_by_user(
        &self,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_user(user_id, pagination))
            .await
    }

    async fn list_by_user_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner.list_by_user_for_app(app_id, user_id, pagination),
        )
        .await
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe("read", self.inner.count(channel_id)).await
    }

    async fn count_for_app(&self, app_id: i64, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe("read", self.inner.count_for_app(app_id, channel_id))
            .await
    }

    async fn update_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner
                .update_role(channel_id, user_id, role, admin_rights, banned_rights),
        )
        .await
    }

    async fn update_role_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner.update_role_for_app(
                app_id,
                channel_id,
                user_id,
                role,
                admin_rights,
                banned_rights,
            ),
        )
        .await
    }

    async fn list_by_channel_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .list_by_channel_for_app(app_id, channel_id, pagination),
        )
        .await
    }

    async fn set_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner
                .set_banned(channel_id, user_id, banned_rights, banned_until),
        )
        .await
    }

    async fn set_banned_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "update",
            self.inner
                .set_banned_for_app(app_id, channel_id, user_id, banned_rights, banned_until),
        )
        .await
    }

    async fn is_member(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.is_member(channel_id, user_id))
            .await
    }

    async fn is_member_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe(
            "read",
            self.inner.is_member_for_app(app_id, channel_id, user_id),
        )
        .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedJoinRequestRepository {
    inner: Arc<dyn JoinRequestRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedJoinRequestRepository {
    pub fn new(
        inner: Arc<dyn JoinRequestRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "join_request",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl JoinRequestRepository for ObservedJoinRequestRepository {
    async fn add(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe("write", self.inner.add(channel_id, user_id))
            .await
    }

    async fn add_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe("write", self.inner.add_for_app(app_id, channel_id, user_id))
            .await
    }

    async fn remove(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe("delete", self.inner.remove(channel_id, user_id))
            .await
    }

    async fn remove_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe(
            "delete",
            self.inner.remove_for_app(app_id, channel_id, user_id),
        )
        .await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_channel(channel_id, pagination))
            .await
    }

    async fn list_by_channel_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner
                .list_by_channel_for_app(app_id, channel_id, pagination),
        )
        .await
    }

    async fn take_all(&self, channel_id: i64) -> Result<Vec<i64>, RepositoryError> {
        self.observe("read", self.inner.take_all(channel_id)).await
    }

    async fn take_all_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> Result<Vec<i64>, RepositoryError> {
        self.observe("read", self.inner.take_all_for_app(app_id, channel_id))
            .await
    }

    async fn exists(&self, channel_id: i64, user_id: i64) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.exists(channel_id, user_id))
            .await
    }

    async fn exists_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, RepositoryError> {
        self.observe(
            "read",
            self.inner.exists_for_app(app_id, channel_id, user_id),
        )
        .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedForumTopicRepository {
    inner: Arc<dyn ForumTopicRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedForumTopicRepository {
    pub fn new(
        inner: Arc<dyn ForumTopicRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "forum_topic",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ForumTopicRepository for ObservedForumTopicRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<ForumTopicEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn create(
        &self,
        topic: NewForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        self.observe("write", self.inner.create(topic)).await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateForumTopicEntity,
    ) -> Result<ForumTopicEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.delete(id)).await
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ForumTopicEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_channel(channel_id, pagination))
            .await
    }

    async fn count(&self, channel_id: i64) -> Result<i64, RepositoryError> {
        self.observe("read", self.inner.count(channel_id)).await
    }
}

#[cfg(feature = "im")]
pub struct ObservedFeedInteractionRepository {
    inner: Arc<dyn FeedInteractionRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedFeedInteractionRepository {
    pub fn new(
        inner: Arc<dyn FeedInteractionRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "feed_interaction",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl FeedInteractionRepository for ObservedFeedInteractionRepository {
    async fn bind_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefEntity, RepositoryError> {
        self.observe(
            "write",
            self.inner.bind_message_feed(
                channel_id,
                message_id,
                feed_id,
                source_channel_id,
                source_message_id,
            ),
        )
        .await
    }

    async fn get_message_feed(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
        self.observe("read", self.inner.get_message_feed(channel_id, message_id))
            .await
    }

    async fn list_message_feeds(
        &self,
        feed_id: Option<String>,
        pagination: Pagination,
    ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError> {
        self.observe("read", self.inner.list_message_feeds(feed_id, pagination))
            .await
    }

    async fn get_post_interaction(
        &self,
        feed_id: &str,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        self.observe("read", self.inner.get_post_interaction(feed_id, user_id))
            .await
    }

    async fn set_post_favorite(
        &self,
        user_id: i64,
        feed_id: &str,
        favorited: bool,
    ) -> Result<FeedPostInteractionEntity, RepositoryError> {
        self.observe(
            "update",
            self.inner.set_post_favorite(user_id, feed_id, favorited),
        )
        .await
    }

    async fn create_post_share(
        &self,
        user_id: i64,
        feed_id: &str,
        target: Option<String>,
    ) -> Result<FeedShareEntity, RepositoryError> {
        self.observe(
            "write",
            self.inner.create_post_share(user_id, feed_id, target),
        )
        .await
    }

    async fn get_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        self.observe(
            "read",
            self.inner.get_author_follow_state(author_id, user_id),
        )
        .await
    }

    async fn set_author_follow(
        &self,
        user_id: i64,
        author_id: i64,
        followed: bool,
    ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
        self.observe(
            "update",
            self.inner.set_author_follow(user_id, author_id, followed),
        )
        .await
    }
}

pub struct ObservedDocumentRepository {
    inner: Arc<dyn DocumentRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedDocumentRepository {
    pub fn new(
        inner: Arc<dyn DocumentRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "document",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[async_trait]
impl DocumentRepository for ObservedDocumentRepository {
    async fn find_by_id(&self, id: uuid::Uuid) -> Result<Option<DocumentEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn find_by_document_id(
        &self,
        document_id: &str,
    ) -> Result<Option<DocumentEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_document_id(document_id))
            .await
    }

    async fn find_by_file_id(
        &self,
        file_id: uuid::Uuid,
    ) -> Result<Vec<DocumentEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_file_id(file_id))
            .await
    }

    async fn create(&self, document: NewDocumentEntity) -> Result<DocumentEntity, RepositoryError> {
        self.observe("write", self.inner.create(document)).await
    }

    async fn update(
        &self,
        id: uuid::Uuid,
        update: UpdateDocumentEntity,
    ) -> Result<DocumentEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn soft_delete(&self, id: uuid::Uuid) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.soft_delete(id)).await
    }

    async fn list(
        &self,
        filter: DocumentFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }

    async fn list_by_creator(
        &self,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_creator(creator_id, pagination))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedMatchmakingRepository {
    inner: Arc<dyn MatchmakingRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedMatchmakingRepository {
    pub fn new(
        inner: Arc<dyn MatchmakingRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "matchmaking",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl MatchmakingRepository for ObservedMatchmakingRepository {
    async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn find_by_chat_message(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_chat_message(chat_id, message_id))
            .await
    }

    async fn create(
        &self,
        entity: NewMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        self.observe("write", self.inner.create(entity)).await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingEntity,
    ) -> Result<MatchmakingEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn search(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError> {
        self.observe("read", self.inner.search(filter, pagination))
            .await
    }

    async fn increment_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        self.observe("update", self.inner.increment_seats(id)).await
    }

    async fn decrement_seats(&self, id: i64) -> Result<i32, RepositoryError> {
        self.observe("update", self.inner.decrement_seats(id)).await
    }
}

#[cfg(feature = "im")]
pub struct ObservedMatchmakingTemplateRepository {
    inner: Arc<dyn MatchmakingTemplateRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedMatchmakingTemplateRepository {
    pub fn new(
        inner: Arc<dyn MatchmakingTemplateRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "matchmaking_template",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl MatchmakingTemplateRepository for ObservedMatchmakingTemplateRepository {
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<Option<MatchmakingTemplateEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(id)).await
    }

    async fn create(
        &self,
        entity: NewMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        self.observe("write", self.inner.create(entity)).await
    }

    async fn update(
        &self,
        id: i64,
        update: UpdateMatchmakingTemplateEntity,
    ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
        self.observe("update", self.inner.update(id, update)).await
    }

    async fn delete(&self, id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.delete(id)).await
    }

    async fn list(
        &self,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingTemplateEntity>, RepositoryError> {
        self.observe("read", self.inner.list(pagination)).await
    }
}

#[cfg(feature = "im")]
pub struct ObservedReportRepository {
    inner: Arc<dyn ReportRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedReportRepository {
    pub fn new(
        inner: Arc<dyn ReportRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "report", operation, status, duration_ms);
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ReportRepository for ObservedReportRepository {
    async fn find_by_id(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ReportEntity>, RepositoryError> {
        self.observe("read", self.inner.find_by_id(tenant_id, app_id, id))
            .await
    }

    async fn create(&self, entity: NewReportEntity) -> Result<ReportEntity, RepositoryError> {
        self.observe("write", self.inner.create(entity)).await
    }

    async fn create_or_get(
        &self,
        entity: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError> {
        self.observe("write", self.inner.create_or_get(entity))
            .await
    }

    async fn search(
        &self,
        tenant_id: uuid::Uuid,
        filter: ReportFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ReportEntity>, RepositoryError> {
        self.observe("read", self.inner.search(tenant_id, filter, pagination))
            .await
    }

    async fn update_status(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        id: i64,
        status: ReportStatus,
        reviewed_by: Option<String>,
        review_reason: Option<String>,
    ) -> Result<ReportEntity, RepositoryError> {
        self.observe(
            "update",
            self.inner
                .update_status(tenant_id, app_id, id, status, reviewed_by, review_reason),
        )
        .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedModerationKeywordRepository {
    inner: Arc<dyn ModerationKeywordRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedModerationKeywordRepository {
    pub fn new(
        inner: Arc<dyn ModerationKeywordRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "moderation_keyword",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl ModerationKeywordRepository for ObservedModerationKeywordRepository {
    async fn list_by_tenant(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<Vec<ModerationKeywordEntity>, RepositoryError> {
        self.observe("read", self.inner.list_by_tenant(tenant_id))
            .await
    }

    async fn create(
        &self,
        entity: NewModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        self.observe("write", self.inner.create(entity)).await
    }

    async fn update(
        &self,
        tenant_id: uuid::Uuid,
        id: i64,
        update: UpdateModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        self.observe("update", self.inner.update(tenant_id, id, update))
            .await
    }

    async fn delete(&self, tenant_id: uuid::Uuid, id: i64) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.delete(tenant_id, id))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedAdminLogRepository {
    inner: Arc<dyn AdminLogRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedAdminLogRepository {
    pub fn new(
        inner: Arc<dyn AdminLogRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "admin_log",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl AdminLogRepository for ObservedAdminLogRepository {
    async fn create(
        &self,
        event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError> {
        self.observe("write", self.inner.create(event)).await
    }

    async fn list_by_peer(
        &self,
        peer_id: i64,
        peer_type: &str,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
        self.observe(
            "read",
            self.inner.list_by_peer(peer_id, peer_type, pagination),
        )
        .await
    }
}

pub struct ObservedAuthRefreshSessionRepository {
    inner: Arc<dyn AuthRefreshSessionRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedAuthRefreshSessionRepository {
    pub fn new(
        inner: Arc<dyn AuthRefreshSessionRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "auth_refresh_session",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[async_trait]
impl AuthRefreshSessionRepository for ObservedAuthRefreshSessionRepository {
    async fn upsert(
        &self,
        session: NewAuthRefreshSessionEntity,
    ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
        self.observe("write", self.inner.upsert(session)).await
    }

    async fn touch(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        self.observe("update", self.inner.touch(token_hash)).await
    }

    async fn revoke_by_hash(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        self.observe("update", self.inner.revoke_by_hash(token_hash))
            .await
    }

    async fn revoke_for_user(&self, user_id: i64) -> Result<usize, RepositoryError> {
        self.observe("update", self.inner.revoke_for_user(user_id))
            .await
    }

    async fn find_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        self.observe("read", self.inner.find_active_by_scope(scope))
            .await
    }

    async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.validate_active(scope))
            .await
    }

    /// Preserves the native active-session lookup through the metrics wrapper.
    async fn has_active_device_owner(
        &self,
        scope: &super::DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.has_active_device_owner(scope))
            .await
    }

    async fn revoke_current_session(
        &self,
        scope: &AuthSessionScope,
        reason: &str,
    ) -> Result<bool, RepositoryError> {
        self.observe("update", self.inner.revoke_current_session(scope, reason))
            .await
    }

    async fn get_by_token_prefix(
        &self,
        token_prefix: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        self.observe("read", self.inner.get_by_token_prefix(token_prefix))
            .await
    }

    async fn list(
        &self,
        filter: AuthRefreshSessionFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedAdminBotAccountRepository {
    inner: Arc<dyn AdminBotAccountRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedAdminBotAccountRepository {
    pub fn new(
        inner: Arc<dyn AdminBotAccountRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics.record_db_operation(
            self.db_backend,
            "admin_bot_account",
            operation,
            status,
            duration_ms,
        );
        result
    }
}

#[cfg(feature = "im")]
#[async_trait]
impl AdminBotAccountRepository for ObservedAdminBotAccountRepository {
    async fn list(
        &self,
        filter: AdminBotAccountFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AdminBotAccountEntity>, RepositoryError> {
        self.observe("read", self.inner.list(filter, pagination))
            .await
    }

    async fn upsert(
        &self,
        tenant_id: uuid::Uuid,
        username: String,
        display_name: Option<String>,
        active: bool,
        capabilities: Vec<String>,
    ) -> Result<AdminBotAccountEntity, RepositoryError> {
        self.observe(
            "write",
            self.inner
                .upsert(tenant_id, username, display_name, active, capabilities),
        )
        .await
    }

    async fn update_status(
        &self,
        id: i64,
        tenant_id: Option<uuid::Uuid>,
        active: bool,
    ) -> Result<Option<AdminBotAccountEntity>, RepositoryError> {
        self.observe("update", self.inner.update_status(id, tenant_id, active))
            .await
    }
}

pub struct ObservedCasbinRepository {
    inner: Arc<dyn CasbinRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

impl ObservedCasbinRepository {
    pub fn new(
        inner: Arc<dyn CasbinRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    async fn observe<T, Fut>(
        &self,
        operation: &'static str,
        future: Fut,
    ) -> Result<T, RepositoryError>
    where
        Fut: std::future::Future<Output = Result<T, RepositoryError>>,
    {
        let started_at = Instant::now();
        let result = future.await;
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "casbin", operation, status, duration_ms);
        result
    }
}

#[async_trait]
impl CasbinRepository for ObservedCasbinRepository {
    async fn get_roles_for_user(
        &self,
        user_id: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.observe("read", self.inner.get_roles_for_user(user_id, domain))
            .await
    }

    async fn add_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.observe("write", self.inner.add_role_for_user(user_id, role, domain))
            .await
    }

    async fn remove_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "delete",
            self.inner.remove_role_for_user(user_id, role, domain),
        )
        .await
    }

    async fn load_policies(&self) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe("read", self.inner.load_policies()).await
    }

    async fn save_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.observe("write", self.inner.save_policy(rule)).await
    }

    async fn save_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.observe("write", self.inner.save_policies(rules)).await
    }

    async fn remove_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.remove_policy(rule)).await
    }

    async fn remove_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.remove_policies(rules))
            .await
    }

    async fn clear_policies(&self) -> Result<(), RepositoryError> {
        self.observe("delete", self.inner.clear_policies()).await
    }

    async fn remove_filtered_policies(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: Vec<String>,
    ) -> Result<(), RepositoryError> {
        self.observe(
            "delete",
            self.inner
                .remove_filtered_policies(ptype, field_index, field_values),
        )
        .await
    }

    async fn find_policies(
        &self,
        filter: CasbinFilter,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe("read", self.inner.find_policies(filter)).await
    }

    async fn get_roles_in_domain(&self, domain: &str) -> Result<Vec<String>, RepositoryError> {
        self.observe("read", self.inner.get_roles_in_domain(domain))
            .await
    }

    async fn get_users_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.observe("read", self.inner.get_users_for_role(role, domain))
            .await
    }

    async fn has_policy(&self, rule: &CasbinRule) -> Result<bool, RepositoryError> {
        self.observe("read", self.inner.has_policy(rule)).await
    }

    async fn get_policies_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe("read", self.inner.get_policies_for_role(role, domain))
            .await
    }
}

#[cfg(feature = "im")]
pub struct ObservedDialogRepository {
    inner: Arc<dyn DialogRepository>,
    db_backend: &'static str,
    metrics: Arc<SystemMetrics>,
}

#[cfg(feature = "im")]
impl ObservedDialogRepository {
    pub fn new(
        inner: Arc<dyn DialogRepository>,
        db_backend: &'static str,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            inner,
            db_backend,
            metrics,
        }
    }

    fn observe<T>(
        &self,
        operation: &'static str,
        op: impl FnOnce() -> ProtocolResult<T>,
    ) -> ProtocolResult<T> {
        let started_at = Instant::now();
        let result = op();
        let duration_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let status = if result.is_ok() { "ok" } else { "error" };
        self.metrics
            .record_db_operation(self.db_backend, "dialog", operation, status, duration_ms);
        result
    }
}

#[cfg(feature = "im")]
impl DialogRepository for ObservedDialogRepository {
    /// Observes canonical list reads and preserves the underlying backend's capability.
    fn read_envelope_dialog_page(
        &self,
        scope: &AuthSessionScope,
        request: &MessagesGetDialogsRequest,
    ) -> ProtocolResult<Option<MessagesGetDialogsResponse>> {
        self.observe("read", || {
            self.inner.read_envelope_dialog_page(scope, request)
        })
    }

    /// Observes canonical targeted reads through the same repository as the list.
    fn read_envelope_peer_dialogs(
        &self,
        scope: &AuthSessionScope,
        peer_ids: &[i64],
        push_ref: Option<uuid::Uuid>,
    ) -> ProtocolResult<Option<MessagesGetPeerDialogsResponse>> {
        self.observe("read", || {
            self.inner
                .read_envelope_peer_dialogs(scope, peer_ids, push_ref)
        })
    }

    /// Forwards the private read transaction through the production metrics wrapper.
    fn mark_envelope_dm_read(
        &self,
        scope: &AuthSessionScope,
        peer_id: i64,
        max_conv_seq: i64,
    ) -> ProtocolResult<Option<EnvelopeDmRead>> {
        self.observe("write", || {
            self.inner
                .mark_envelope_dm_read(scope, peer_id, max_conv_seq)
        })
    }

    /// Forwards canonical pin writes and keeps their SEQ entry available to the handler.
    fn set_envelope_dm_pinned(
        &self,
        scope: &AuthSessionScope,
        peer_id: i64,
        pinned: bool,
    ) -> ProtocolResult<Option<StateEntry>> {
        self.observe("write", || {
            self.inner.set_envelope_dm_pinned(scope, peer_id, pinned)
        })
    }

    /// Forwards the canonical reorder and its committed SEQ entries.
    fn reorder_envelope_dm_pins(
        &self,
        scope: &AuthSessionScope,
        folder_id: i32,
        peer_ids: &[i64],
        contains_other_peers: bool,
        force: bool,
    ) -> ProtocolResult<Option<Vec<StateEntry>>> {
        self.observe("write", || {
            self.inner.reorder_envelope_dm_pins(
                scope,
                folder_id,
                peer_ids,
                contains_other_peers,
                force,
            )
        })
    }

    fn upsert_dialog(&self, dialog: &DialogData) -> ProtocolResult<()> {
        self.observe("write", || self.inner.upsert_dialog(dialog))
    }

    fn get_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        self.observe("read", || self.inner.get_dialog(app_id, peer_type, peer_id))
    }

    fn get_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        self.observe("read", || {
            self.inner
                .get_dialog_for_owner(app_id, owner_user_id, peer_type, peer_id)
        })
    }

    fn get_pinned_dialogs(&self, app_id: i64, limit: i32) -> ProtocolResult<Vec<DialogData>> {
        self.observe("read", || self.inner.get_pinned_dialogs(app_id, limit))
    }

    fn list_dialogs_by_folder(
        &self,
        app_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe("read", || {
            self.inner.list_dialogs_by_folder(app_id, folder_id, limit)
        })
    }

    fn list_all_dialogs(
        &self,
        app_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe("read", || {
            self.inner.list_all_dialogs(app_id, offset, limit)
        })
    }

    fn list_all_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe("read", || {
            self.inner
                .list_all_dialogs_for_owner(app_id, owner_user_id, offset, limit)
        })
    }

    fn update_pinned_order(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe("update", || {
            self.inner
                .update_pinned_order(app_id, peer_type, peer_id, pinned_order)
        })
    }

    fn bulk_update_pinned_orders(
        &self,
        app_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()> {
        self.observe("update", || {
            self.inner.bulk_update_pinned_orders(app_id, updates)
        })
    }

    fn update_dialog_fields(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        unread_count: Option<i32>,
        read_inbox_max: Option<i64>,
        pts: Option<i64>,
        folder_id: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe("update", || {
            self.inner.update_dialog_fields(
                app_id,
                peer_type,
                peer_id,
                unread_count,
                read_inbox_max,
                pts,
                folder_id,
            )
        })
    }

    fn delete_dialog(&self, app_id: i64, peer_type: &str, peer_id: i64) -> ProtocolResult<()> {
        self.observe("delete", || {
            self.inner.delete_dialog(app_id, peer_type, peer_id)
        })
    }

    fn delete_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<()> {
        self.observe("delete", || {
            self.inner
                .delete_dialog_for_owner(app_id, owner_user_id, peer_type, peer_id)
        })
    }

    fn get_next_pinned_order(&self, app_id: i64) -> ProtocolResult<i32> {
        self.observe("read", || self.inner.get_next_pinned_order(app_id))
    }

    fn count_dialogs(&self, app_id: i64) -> ProtocolResult<i64> {
        self.observe("read", || self.inner.count_dialogs(app_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    #[cfg(feature = "im")]
    use im_protocol::ProtocolError;
    use uuid::Uuid;

    #[cfg(feature = "im")]
    use super::super::chat_channel_entities::{ChannelParticipantRole, ChannelType, ChatType};

    #[derive(Default)]
    struct StubUserRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubMessageRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubDialogRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubFileRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubTenantRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubTenantAppMappingRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubMenuRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubChatRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubChatParticipantRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubContactRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubChannelRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubChannelParticipantRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubJoinRequestRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubForumTopicRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubFeedInteractionRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubAuthRefreshSessionRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubAdminBotAccountRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubCasbinRepository {
        fail_reads: bool,
    }

    #[derive(Default)]
    struct StubDocumentRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubMatchmakingRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubMatchmakingTemplateRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubReportRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubModerationKeywordRepository {
        fail_reads: bool,
    }

    #[cfg(feature = "im")]
    #[derive(Default)]
    struct StubAdminLogRepository {
        fail_reads: bool,
    }

    impl StubUserRepository {
        fn entity(id: i64) -> UserEntity {
            let now = Utc::now();
            UserEntity {
                id,
                tenant_id: Uuid::nil(),
                username: "user".to_string(),
                email: "user@example.com".to_string(),
                password_hash: "hash".to_string(),
                real_name: None,
                avatar: None,
                phone: None,
                is_active: true,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            }
        }
    }

    #[async_trait]
    impl UserRepository for StubUserRepository {
        async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn find_by_username_global(
            &self,
            _username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(None)
        }

        async fn find_by_username(
            &self,
            _tenant_id: Uuid,
            _username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(None)
        }

        async fn find_by_email(
            &self,
            _tenant_id: Uuid,
            _email: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(None)
        }

        async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
            Ok(Self::entity(user.id))
        }

        async fn update(
            &self,
            id: i64,
            _update: UpdateUserEntity,
        ) -> Result<UserEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn update_username(
            &self,
            id: i64,
            _username: &str,
        ) -> Result<UserEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list(
            &self,
            _filter: UserFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<UserEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn username_exists(
            &self,
            _tenant_id: Uuid,
            _username: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(false)
        }

        async fn email_exists(
            &self,
            _tenant_id: Uuid,
            _email: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(false)
        }
    }

    #[cfg(feature = "im")]
    impl StubMessageRepository {
        fn entity(id: uuid::Uuid) -> MessageEntity {
            MessageEntity {
                id,
                app_id: 100,
                protocol_message_id: Some(200),
                sender_id: 1,
                message_type: "text".to_string(),
                target_type: "user".to_string(),
                target_id: Some("2".to_string()),
                content: "hello".to_string(),
                metadata: None,
                created_at: Utc::now(),
            }
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl MessageRepository for StubMessageRepository {
        async fn find_by_id(
            &self,
            id: uuid::Uuid,
        ) -> Result<Option<MessageEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn create(
            &self,
            message: NewMessageEntity,
        ) -> Result<MessageEntity, RepositoryError> {
            Ok(Self::entity(message.id))
        }

        async fn find_by_user(
            &self,
            _user_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<MessageEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn find_latest_by_target(
            &self,
            _target_type: &str,
            _target_id: &str,
            _limit: u32,
        ) -> Result<Vec<MessageEntity>, RepositoryError> {
            Ok(Vec::new())
        }

        async fn find_latest_by_target_for_app(
            &self,
            _app_id: i64,
            _target_type: &str,
            _target_id: &str,
            _limit: u32,
        ) -> Result<Vec<MessageEntity>, RepositoryError> {
            Ok(Vec::new())
        }

        async fn find_by_protocol_message_ids(
            &self,
            _app_id: i64,
            _protocol_message_ids: &[i32],
        ) -> Result<Vec<MessageEntity>, RepositoryError> {
            Ok(Vec::new())
        }

        async fn delete_by_protocol_message_ids(
            &self,
            _app_id: i64,
            _protocol_message_ids: &[i32],
        ) -> Result<usize, RepositoryError> {
            Ok(0)
        }

        async fn delete_history(
            &self,
            _scope: HistoryDeleteScope,
        ) -> Result<Vec<MessageEntity>, RepositoryError> {
            Ok(Vec::new())
        }

        async fn merge_metadata_by_protocol_message_id(
            &self,
            _app_id: i64,
            _protocol_message_id: i32,
            _metadata_patch: serde_json::Value,
        ) -> Result<usize, RepositoryError> {
            Ok(0)
        }

        async fn mark_contents_read_by_protocol_message_ids(
            &self,
            _app_id: i64,
            _protocol_message_ids: &[i32],
            _user_id: i64,
            _read_at: i64,
        ) -> Result<usize, RepositoryError> {
            Ok(0)
        }

        async fn mark_as_read(
            &self,
            _message_id: uuid::Uuid,
            _user_id: i64,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn store_offline_message(
            &self,
            _message: &crate::messaging::offline_handler::OfflineMessage,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn update_offline_message(
            &self,
            _message: &crate::messaging::offline_handler::OfflineMessage,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn delete_offline_message(
            &self,
            _message_id: uuid::Uuid,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn load_all_offline_messages(
            &self,
        ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError>
        {
            Ok(Vec::new())
        }

        async fn load_user_offline_messages(
            &self,
            _user_id: i64,
        ) -> Result<Vec<crate::messaging::offline_handler::OfflineMessage>, RepositoryError>
        {
            Ok(Vec::new())
        }
    }

    #[cfg(feature = "im")]
    impl StubDialogRepository {
        fn dialog() -> DialogData {
            DialogData {
                app_id: 100,
                owner_user_id: Some(1),
                peer_type: "user".to_string(),
                peer_id: 2,
                top_message: 10,
                read_inbox_max: 0,
                unread_count: 1,
                pts: 1,
                folder_id: 0,
                pinned_order: None,
                notify_settings: None,
                notify_settings_from: None,
                updated_at: 123,
            }
        }
    }

    impl StubFileRepository {
        fn entity(id: uuid::Uuid) -> FileEntity {
            let now = Utc::now();
            FileEntity {
                id,
                tenant_id: uuid::Uuid::from_u128(100),
                uploader_id: 1,
                file_id: "file-1".to_string(),
                original_name: "example.bin".to_string(),
                file_size: 10,
                md5_hash: "md5".to_string(),
                mime_type: None,
                encrypt_type: super::super::AttachmentEncryptType::None,
                content_type: super::super::FileContentType::Unknown,
                storage_mode: super::super::StorageMode::Local,
                bucket: "default".to_string(),
                storage_path: "/tmp/example.bin".to_string(),
                is_multipart: None,
                multipart_upload_id: None,
                total_parts: None,
                uploaded_parts: None,
                upload_status: super::super::UploadStatus::Pending,
                created_at: now,
                updated_at: now,
                completed_at: None,
                deleted_at: None,
                encryption_key: None,
                media_role: None,
                relation_flags: None,
                variant_type: None,
                variant_param_hash: None,
                source_uuid: None,
                source_file_id: None,
                cover_file_id: None,
                cover_params_json: None,
                media_metadata_json: None,
                processing_status: None,
                processing_error_json: None,
            }
        }
    }

    impl StubTenantRepository {
        fn entity(id: Uuid) -> TenantEntity {
            let now = Utc::now();
            TenantEntity {
                id,
                name: "Tenant".to_string(),
                domain: "tenant.example.com".to_string(),
                config: None,
                status: Some("active".to_string()),
                created_at: now,
                updated_at: now,
            }
        }
    }

    impl StubTenantAppMappingRepository {
        fn entity(tenant_id: Uuid, app_id: i64) -> TenantAppMappingEntity {
            let now = Utc::now();
            TenantAppMappingEntity {
                tenant_id,
                tenant_name: "Tenant".to_string(),
                tenant_domain: "tenant.example.com".to_string(),
                tenant_status: "active".to_string(),
                app_id,
                label: Some("Primary app".to_string()),
                created_at: now,
                updated_at: now,
            }
        }
    }

    impl StubMenuRepository {
        fn entity(id: i32, tenant_id: Option<Uuid>) -> MenuEntity {
            let now = Utc::now();
            MenuEntity {
                id,
                tenant_id,
                parent_id: 0,
                path: "/dashboard".to_string(),
                name: "Dashboard".to_string(),
                component: Some("views/dashboard/index".to_string()),
                redirect: None,
                title: "Dashboard".to_string(),
                icon: Some("dashboard".to_string()),
                order_no: 0,
                status: 1,
                hide_menu: false,
                hide_breadcrumb: false,
                hide_children_in_menu: false,
                affix: false,
                frame_src: None,
                permission_code: Some("dashboard:view".to_string()),
                created_at: now,
                updated_at: now,
                deleted_at: None,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubChatRepository {
        fn entity(id: i64) -> ChatEntity {
            let now = Utc::now();
            ChatEntity {
                id,
                title: "Chat".to_string(),
                chat_type: ChatType::Private,
                photo_id: None,
                about: None,
                creator_id: 1,
                participant_count: 1,
                max_participants: 200,
                admin_rights_default: 0,
                banned_rights_default: 0,
                pts: 1,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubChatParticipantRepository {
        fn entity(chat_id: i64, user_id: i64) -> ChatParticipantEntity {
            ChatParticipantEntity {
                chat_id,
                user_id,
                role: ParticipantRole::Member,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(1),
                joined_at: Utc::now(),
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubChannelRepository {
        fn entity(id: i64) -> ChannelEntity {
            let now = Utc::now();
            ChannelEntity {
                id,
                title: "Channel".to_string(),
                channel_type: ChannelType::Broadcast,
                username: Some("channel".to_string()),
                photo_id: None,
                about: None,
                creator_id: 1,
                participant_count: 1,
                pts: 1,
                slowmode_seconds: 0,
                forum_enabled: false,
                antispam_enabled: false,
                join_request_required: false,
                invite_link: None,
                admin_rights_default: 0,
                banned_rights_default: 0,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubChannelParticipantRepository {
        fn entity(channel_id: i64, user_id: i64) -> ChannelParticipantEntity {
            ChannelParticipantEntity {
                channel_id,
                user_id,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(1),
                joined_at: Utc::now(),
                banned_until: None,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubJoinRequestRepository {
        fn entity(channel_id: i64, user_id: i64) -> JoinRequestEntity {
            JoinRequestEntity {
                channel_id,
                user_id,
                requested_at: Utc::now(),
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubForumTopicRepository {
        fn entity(id: i64, channel_id: i64) -> ForumTopicEntity {
            let now = Utc::now();
            ForumTopicEntity {
                id,
                channel_id,
                title: "Topic".to_string(),
                icon_color: Some(0x6fb9f0),
                icon_emoji_id: None,
                creator_id: 1,
                pinned: false,
                closed: false,
                message_count: 0,
                last_message_id: None,
                created_at: now,
                updated_at: now,
            }
        }
    }

    impl StubDocumentRepository {
        fn entity(id: Uuid) -> DocumentEntity {
            let now = Utc::now();
            DocumentEntity {
                id,
                document_id: "doc-1".to_string(),
                file_id: Uuid::new_v4(),
                decrypt_key: None,
                doc_type: super::super::DocumentType::Other,
                creator_id: 1,
                metadata: None,
                description: Some("Document".to_string()),
                created_at: now,
                updated_at: now,
                deleted_at: None,
                app_id: 100,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubMatchmakingRepository {
        fn entity(id: i64) -> MatchmakingEntity {
            let now = Utc::now();
            MatchmakingEntity {
                id,
                title: "Match".to_string(),
                game: "Game".to_string(),
                mode: None,
                rank: None,
                start_time: None,
                total_seats: 5,
                filled_seats: 1,
                chat_id: 10,
                message_id: 20,
                status: super::super::MatchmakingStatus::Waiting,
                creator_id: 1,
                template_id: None,
                metadata: None,
                created_at: now,
                updated_at: now,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubMatchmakingTemplateRepository {
        fn entity(id: i64) -> MatchmakingTemplateEntity {
            let now = Utc::now();
            MatchmakingTemplateEntity {
                id,
                title: "Template".to_string(),
                game: "Game".to_string(),
                mode: None,
                rank: None,
                total_seats: 5,
                enabled: true,
                source_matchmaking_id: None,
                metadata: None,
                created_at: now,
                updated_at: now,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubReportRepository {
        fn entity(id: i64, tenant_id: Uuid) -> ReportEntity {
            let now = Utc::now();
            ReportEntity {
                id,
                tenant_id,
                app_id: 1,
                reporter_user_id: Some(1),
                idempotency_key: "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
                    .to_string(),
                target_type: "message".to_string(),
                target_id: Some("20".to_string()),
                reason: Some("spam".to_string()),
                details: None,
                status: ReportStatus::Open,
                reviewed_by: None,
                review_reason: None,
                reviewed_at: None,
                created_at: now,
                updated_at: now,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubModerationKeywordRepository {
        fn entity(id: i64, tenant_id: Uuid, keyword: impl Into<String>) -> ModerationKeywordEntity {
            let now = Utc::now();
            ModerationKeywordEntity {
                id,
                tenant_id,
                keyword: keyword.into(),
                enabled: true,
                version: 1,
                created_at: now,
                updated_at: now,
            }
        }
    }

    #[cfg(feature = "im")]
    impl StubAdminLogRepository {
        fn entity(id: i64, peer_id: i64, peer_type: impl Into<String>) -> AdminLogEventEntity {
            AdminLogEventEntity {
                id,
                peer_id,
                peer_type: peer_type.into(),
                admin_id: 1,
                action: "update".to_string(),
                action_data: None,
                created_at: Utc::now(),
            }
        }
    }

    #[async_trait]
    impl FileRepository for StubFileRepository {
        async fn find_by_id(&self, id: uuid::Uuid) -> Result<Option<FileEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn find_by_file_id(
            &self,
            _file_id: &str,
        ) -> Result<Option<FileEntity>, RepositoryError> {
            Ok(Some(Self::entity(uuid::Uuid::new_v4())))
        }

        async fn find_by_md5(
            &self,
            _tenant_id: uuid::Uuid,
            _bucket: &str,
            _md5: &str,
        ) -> Result<Option<FileEntity>, RepositoryError> {
            Ok(None)
        }

        async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
            Ok(Self::entity(file.id))
        }

        async fn update(
            &self,
            id: uuid::Uuid,
            _update: UpdateFileEntity,
        ) -> Result<FileEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn update_uploaded_parts(
            &self,
            _id: uuid::Uuid,
            _count: i32,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn soft_delete(&self, _id: uuid::Uuid) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list(
            &self,
            _filter: FileFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<FileEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn list_by_uploader(
            &self,
            _uploader_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<FileEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }
    }

    #[cfg(feature = "im")]
    impl DialogRepository for StubDialogRepository {
        fn upsert_dialog(&self, _dialog: &DialogData) -> ProtocolResult<()> {
            Ok(())
        }

        fn get_dialog(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
        ) -> ProtocolResult<Option<DialogData>> {
            if self.fail_reads {
                Err(ProtocolError::InternalError("boom".to_string()))
            } else {
                Ok(Some(Self::dialog()))
            }
        }

        fn get_dialog_for_owner(
            &self,
            _app_id: i64,
            _owner_user_id: Option<i64>,
            _peer_type: &str,
            _peer_id: i64,
        ) -> ProtocolResult<Option<DialogData>> {
            Ok(Some(Self::dialog()))
        }

        fn get_pinned_dialogs(&self, _app_id: i64, _limit: i32) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn list_dialogs_by_folder(
            &self,
            _app_id: i64,
            _folder_id: i32,
            _limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn list_all_dialogs(
            &self,
            _app_id: i64,
            _offset: i32,
            _limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn list_all_dialogs_for_owner(
            &self,
            _app_id: i64,
            _owner_user_id: i64,
            _offset: i32,
            _limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn update_pinned_order(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
            _pinned_order: Option<i32>,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn bulk_update_pinned_orders(
            &self,
            _app_id: i64,
            _updates: Vec<(String, i64, i32)>,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn update_dialog_fields(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
            _unread_count: Option<i32>,
            _read_inbox_max: Option<i64>,
            _pts: Option<i64>,
            _folder_id: Option<i32>,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn delete_dialog(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn get_next_pinned_order(&self, _app_id: i64) -> ProtocolResult<i32> {
            Ok(1)
        }

        fn count_dialogs(&self, _app_id: i64) -> ProtocolResult<i64> {
            Ok(0)
        }
    }

    #[async_trait]
    impl TenantRepository for StubTenantRepository {
        async fn find_by_id(&self, id: Uuid) -> Result<Option<TenantEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn find_by_domain(
            &self,
            _domain: &str,
        ) -> Result<Option<TenantEntity>, RepositoryError> {
            Ok(Some(Self::entity(Uuid::new_v4())))
        }

        async fn create(&self, tenant: NewTenantEntity) -> Result<TenantEntity, RepositoryError> {
            Ok(Self::entity(tenant.id))
        }

        async fn update(
            &self,
            id: Uuid,
            _update: UpdateTenantEntity,
        ) -> Result<TenantEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn delete(&self, _id: Uuid) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list(
            &self,
            _filter: TenantFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<TenantEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }
    }

    #[async_trait]
    impl TenantAppMappingRepository for StubTenantAppMappingRepository {
        async fn list(
            &self,
            filter: TenantAppMappingFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(PagedResult::new(
                    vec![Self::entity(
                        filter.tenant_id.unwrap_or_else(Uuid::nil),
                        100,
                    )],
                    1,
                    &pagination,
                ))
            }
        }

        async fn upsert(
            &self,
            _tenant_id: Uuid,
            _app_id: i64,
            _label: Option<String>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn delete(&self, _tenant_id: Uuid, _app_id: i64) -> Result<usize, RepositoryError> {
            Ok(1)
        }

        async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(vec![-100])
            }
        }
    }

    #[async_trait]
    impl MenuRepository for StubMenuRepository {
        async fn find_by_id(&self, id: i32) -> Result<Option<MenuEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id, Some(Uuid::nil()))))
            }
        }

        async fn find_by_tenant(
            &self,
            tenant_id: Option<Uuid>,
        ) -> Result<Vec<MenuEntity>, RepositoryError> {
            Ok(vec![Self::entity(1, tenant_id)])
        }

        async fn find_children(&self, _parent_id: i32) -> Result<Vec<MenuEntity>, RepositoryError> {
            Ok(vec![Self::entity(2, Some(Uuid::nil()))])
        }

        async fn create(&self, menu: NewMenuEntity) -> Result<MenuEntity, RepositoryError> {
            Ok(Self::entity(1, menu.tenant_id))
        }

        async fn update(
            &self,
            id: i32,
            update: UpdateMenuEntity,
        ) -> Result<MenuEntity, RepositoryError> {
            let mut entity = Self::entity(id, Some(Uuid::nil()));
            if let Some(title) = update.title {
                entity.title = title;
            }
            Ok(entity)
        }

        async fn soft_delete(&self, _id: i32) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list(
            &self,
            _filter: MenuFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<MenuEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(PagedResult::new(
                    vec![Self::entity(1, Some(Uuid::nil()))],
                    1,
                    &pagination,
                ))
            }
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ChatRepository for StubChatRepository {
        async fn find_by_id(&self, id: i64) -> Result<Option<ChatEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn create(&self, _chat: NewChatEntity) -> Result<ChatEntity, RepositoryError> {
            Ok(Self::entity(1))
        }

        async fn update(
            &self,
            id: i64,
            _update: UpdateChatEntity,
        ) -> Result<ChatEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list_by_user(&self, _user_id: i64) -> Result<Vec<ChatEntity>, RepositoryError> {
            Ok(vec![Self::entity(1)])
        }

        async fn search(
            &self,
            _query: &str,
            _filter: ChatFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<ChatEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn increment_pts(&self, _chat_id: i64) -> Result<i64, RepositoryError> {
            Ok(2)
        }

        async fn update_participant_count(
            &self,
            _chat_id: i64,
            _delta: i32,
        ) -> Result<i32, RepositoryError> {
            Ok(2)
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ChatParticipantRepository for StubChatParticipantRepository {
        async fn add(
            &self,
            participant: NewChatParticipantEntity,
        ) -> Result<ChatParticipantEntity, RepositoryError> {
            Ok(Self::entity(participant.chat_id, participant.user_id))
        }

        async fn remove(&self, _chat_id: i64, _user_id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn get(
            &self,
            chat_id: i64,
            user_id: i64,
        ) -> Result<Option<ChatParticipantEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(chat_id, user_id)))
            }
        }

        async fn list_by_chat(
            &self,
            _chat_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChatParticipantEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn count(&self, _chat_id: i64) -> Result<i64, RepositoryError> {
            Ok(1)
        }

        async fn update_role(
            &self,
            _chat_id: i64,
            _user_id: i64,
            _role: ParticipantRole,
            _admin_rights: i64,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn is_member(&self, _chat_id: i64, _user_id: i64) -> Result<bool, RepositoryError> {
            Ok(true)
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ContactRepository for StubContactRepository {
        async fn add_contacts(
            &self,
            _user_id: i64,
            mut contact_user_ids: Vec<i64>,
        ) -> Result<Vec<i64>, RepositoryError> {
            contact_user_ids.sort_unstable();
            contact_user_ids.dedup();
            Ok(contact_user_ids)
        }

        async fn get_contacts(&self, _user_id: i64) -> Result<Vec<i64>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(vec![2, 3])
            }
        }

        async fn remove_contacts(
            &self,
            _user_id: i64,
            _contact_user_ids: Vec<i64>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn has_contact(
            &self,
            _user_id: i64,
            _contact_user_id: i64,
        ) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn block_users(
            &self,
            _user_id: i64,
            mut blocked_user_ids: Vec<i64>,
        ) -> Result<Vec<i64>, RepositoryError> {
            blocked_user_ids.sort_unstable();
            blocked_user_ids.dedup();
            Ok(blocked_user_ids)
        }

        async fn unblock_users(
            &self,
            _user_id: i64,
            _blocked_user_ids: Vec<i64>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn get_blocked_users(&self, _user_id: i64) -> Result<Vec<i64>, RepositoryError> {
            Ok(vec![4])
        }

        async fn is_blocked(
            &self,
            _user_id: i64,
            _blocked_user_id: i64,
        ) -> Result<bool, RepositoryError> {
            Ok(false)
        }

        async fn set_privacy_rules(
            &self,
            _user_id: i64,
            _privacy_key: String,
            _rules: Vec<PrivacyRuleEntity>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn get_privacy_rules(
            &self,
            _user_id: i64,
            _privacy_key: &str,
        ) -> Result<Vec<PrivacyRuleEntity>, RepositoryError> {
            Ok(Vec::new())
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ChannelRepository for StubChannelRepository {
        async fn find_by_id(&self, id: i64) -> Result<Option<ChannelEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn list_by_ids(&self, ids: &[i64]) -> Result<Vec<ChannelEntity>, RepositoryError> {
            Ok(ids.iter().copied().map(Self::entity).collect())
        }

        async fn find_by_username(
            &self,
            _username: &str,
        ) -> Result<Option<ChannelEntity>, RepositoryError> {
            Ok(Some(Self::entity(1)))
        }

        async fn create(
            &self,
            _channel: NewChannelEntity,
        ) -> Result<ChannelEntity, RepositoryError> {
            Ok(Self::entity(1))
        }

        async fn update(
            &self,
            id: i64,
            _update: UpdateChannelEntity,
        ) -> Result<ChannelEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn soft_delete(&self, _id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn username_exists(&self, _username: &str) -> Result<bool, RepositoryError> {
            Ok(false)
        }

        async fn increment_pts(&self, _channel_id: i64) -> Result<i64, RepositoryError> {
            Ok(2)
        }

        async fn update_participant_count(
            &self,
            _channel_id: i64,
            _delta: i32,
        ) -> Result<i32, RepositoryError> {
            Ok(2)
        }

        async fn search(
            &self,
            _query: &str,
            _filter: ChannelFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ChannelParticipantRepository for StubChannelParticipantRepository {
        async fn add(
            &self,
            participant: NewChannelParticipantEntity,
        ) -> Result<ChannelParticipantEntity, RepositoryError> {
            Ok(Self::entity(participant.channel_id, participant.user_id))
        }

        async fn remove(&self, _channel_id: i64, _user_id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn get(
            &self,
            channel_id: i64,
            user_id: i64,
        ) -> Result<Option<ChannelParticipantEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(channel_id, user_id)))
            }
        }

        async fn list_by_channel(
            &self,
            _channel_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn list_by_user(
            &self,
            _user_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ChannelParticipantEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn count(&self, _channel_id: i64) -> Result<i64, RepositoryError> {
            Ok(1)
        }

        async fn update_role(
            &self,
            _channel_id: i64,
            _user_id: i64,
            _role: ChannelParticipantRole,
            _admin_rights: i64,
            _banned_rights: i64,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn set_banned(
            &self,
            _channel_id: i64,
            _user_id: i64,
            _banned_rights: i64,
            _banned_until: Option<chrono::DateTime<chrono::Utc>>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn is_member(
            &self,
            _channel_id: i64,
            _user_id: i64,
        ) -> Result<bool, RepositoryError> {
            Ok(true)
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl JoinRequestRepository for StubJoinRequestRepository {
        async fn add(&self, _channel_id: i64, _user_id: i64) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn remove(&self, _channel_id: i64, _user_id: i64) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn list_by_channel(
            &self,
            channel_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<JoinRequestEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(PagedResult::new(
                    vec![Self::entity(channel_id, 2)],
                    1,
                    &pagination,
                ))
            }
        }

        async fn take_all(&self, _channel_id: i64) -> Result<Vec<i64>, RepositoryError> {
            Ok(vec![2, 3])
        }

        async fn exists(&self, _channel_id: i64, _user_id: i64) -> Result<bool, RepositoryError> {
            Ok(true)
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ForumTopicRepository for StubForumTopicRepository {
        async fn find_by_id(&self, id: i64) -> Result<Option<ForumTopicEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id, 1)))
            }
        }

        async fn create(
            &self,
            topic: NewForumTopicEntity,
        ) -> Result<ForumTopicEntity, RepositoryError> {
            Ok(Self::entity(1, topic.channel_id))
        }

        async fn update(
            &self,
            id: i64,
            _update: UpdateForumTopicEntity,
        ) -> Result<ForumTopicEntity, RepositoryError> {
            Ok(Self::entity(id, 1))
        }

        async fn delete(&self, _id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list_by_channel(
            &self,
            channel_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<ForumTopicEntity>, RepositoryError> {
            Ok(PagedResult::new(
                vec![Self::entity(1, channel_id)],
                1,
                &pagination,
            ))
        }

        async fn count(&self, _channel_id: i64) -> Result<i64, RepositoryError> {
            Ok(1)
        }
    }

    #[cfg(feature = "im")]
    impl StubFeedInteractionRepository {
        fn message_ref(
            channel_id: i64,
            message_id: i64,
            feed_id: impl Into<String>,
        ) -> FeedMessageRefEntity {
            let now = Utc::now();
            FeedMessageRefEntity {
                channel_id,
                message_id,
                feed_id: feed_id.into(),
                source_channel_id: None,
                source_message_id: None,
                created_at: now,
                updated_at: now,
            }
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl FeedInteractionRepository for StubFeedInteractionRepository {
        async fn bind_message_feed(
            &self,
            channel_id: i64,
            message_id: i64,
            feed_id: String,
            source_channel_id: Option<i64>,
            source_message_id: Option<i64>,
        ) -> Result<FeedMessageRefEntity, RepositoryError> {
            let mut entity = Self::message_ref(channel_id, message_id, feed_id);
            entity.source_channel_id = source_channel_id;
            entity.source_message_id = source_message_id;
            Ok(entity)
        }

        async fn get_message_feed(
            &self,
            channel_id: i64,
            message_id: i64,
        ) -> Result<Option<FeedMessageRefEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::message_ref(channel_id, message_id, "feed-1")))
            }
        }

        async fn list_message_feeds(
            &self,
            feed_id: Option<String>,
            pagination: Pagination,
        ) -> Result<PagedResult<FeedMessageRefEntity>, RepositoryError> {
            Ok(PagedResult::new(
                vec![Self::message_ref(
                    1,
                    2,
                    feed_id.unwrap_or_else(|| "feed-1".to_string()),
                )],
                1,
                &pagination,
            ))
        }

        async fn get_post_interaction(
            &self,
            feed_id: &str,
            _user_id: Option<i64>,
        ) -> Result<FeedPostInteractionEntity, RepositoryError> {
            Ok(FeedPostInteractionEntity {
                feed_id: feed_id.to_string(),
                favorited: false,
                favorite_count: 0,
                share_count: 0,
            })
        }

        async fn set_post_favorite(
            &self,
            _user_id: i64,
            feed_id: &str,
            favorited: bool,
        ) -> Result<FeedPostInteractionEntity, RepositoryError> {
            Ok(FeedPostInteractionEntity {
                feed_id: feed_id.to_string(),
                favorited,
                favorite_count: i64::from(favorited),
                share_count: 0,
            })
        }

        async fn create_post_share(
            &self,
            user_id: i64,
            feed_id: &str,
            target: Option<String>,
        ) -> Result<FeedShareEntity, RepositoryError> {
            Ok(FeedShareEntity {
                share_id: 1,
                feed_id: feed_id.to_string(),
                user_id,
                target,
                favorited: false,
                favorite_count: 0,
                share_count: 1,
                created_at: Utc::now(),
            })
        }

        async fn get_author_follow_state(
            &self,
            author_id: i64,
            _user_id: Option<i64>,
        ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
            Ok(FeedAuthorFollowStateEntity {
                author_id,
                followed: false,
                follower_count: 0,
            })
        }

        async fn set_author_follow(
            &self,
            _user_id: i64,
            author_id: i64,
            followed: bool,
        ) -> Result<FeedAuthorFollowStateEntity, RepositoryError> {
            Ok(FeedAuthorFollowStateEntity {
                author_id,
                followed,
                follower_count: i64::from(followed),
            })
        }
    }

    #[async_trait]
    impl DocumentRepository for StubDocumentRepository {
        async fn find_by_id(&self, id: Uuid) -> Result<Option<DocumentEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn find_by_document_id(
            &self,
            _document_id: &str,
        ) -> Result<Option<DocumentEntity>, RepositoryError> {
            Ok(Some(Self::entity(Uuid::new_v4())))
        }

        async fn find_by_file_id(
            &self,
            file_id: Uuid,
        ) -> Result<Vec<DocumentEntity>, RepositoryError> {
            let mut entity = Self::entity(Uuid::new_v4());
            entity.file_id = file_id;
            Ok(vec![entity])
        }

        async fn create(
            &self,
            document: NewDocumentEntity,
        ) -> Result<DocumentEntity, RepositoryError> {
            let mut entity = Self::entity(document.id);
            entity.document_id = document.document_id;
            entity.file_id = document.file_id;
            entity.creator_id = document.creator_id;
            Ok(entity)
        }

        async fn update(
            &self,
            id: Uuid,
            update: UpdateDocumentEntity,
        ) -> Result<DocumentEntity, RepositoryError> {
            let mut entity = Self::entity(id);
            entity.description = update.description;
            entity.metadata = update.metadata;
            entity.deleted_at = update.deleted_at;
            Ok(entity)
        }

        async fn soft_delete(&self, _id: Uuid) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list(
            &self,
            _filter: DocumentFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }

        async fn list_by_creator(
            &self,
            _creator_id: i64,
            pagination: Pagination,
        ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
            Ok(PagedResult::new(Vec::new(), 0, &pagination))
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl MatchmakingRepository for StubMatchmakingRepository {
        async fn find_by_id(&self, id: i64) -> Result<Option<MatchmakingEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn find_by_chat_message(
            &self,
            _chat_id: i64,
            _message_id: i64,
        ) -> Result<Option<MatchmakingEntity>, RepositoryError> {
            Ok(Some(Self::entity(1)))
        }

        async fn create(
            &self,
            _entity: NewMatchmakingEntity,
        ) -> Result<MatchmakingEntity, RepositoryError> {
            Ok(Self::entity(1))
        }

        async fn update(
            &self,
            id: i64,
            _update: UpdateMatchmakingEntity,
        ) -> Result<MatchmakingEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn search(
            &self,
            _filter: MatchmakingFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<MatchmakingEntity>, RepositoryError> {
            Ok(PagedResult::new(vec![Self::entity(1)], 1, &pagination))
        }

        async fn increment_seats(&self, _id: i64) -> Result<i32, RepositoryError> {
            Ok(2)
        }

        async fn decrement_seats(&self, _id: i64) -> Result<i32, RepositoryError> {
            Ok(1)
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl MatchmakingTemplateRepository for StubMatchmakingTemplateRepository {
        async fn find_by_id(
            &self,
            id: i64,
        ) -> Result<Option<MatchmakingTemplateEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id)))
            }
        }

        async fn create(
            &self,
            _entity: NewMatchmakingTemplateEntity,
        ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
            Ok(Self::entity(1))
        }

        async fn update(
            &self,
            id: i64,
            _update: UpdateMatchmakingTemplateEntity,
        ) -> Result<MatchmakingTemplateEntity, RepositoryError> {
            Ok(Self::entity(id))
        }

        async fn delete(&self, _id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn list(
            &self,
            pagination: Pagination,
        ) -> Result<PagedResult<MatchmakingTemplateEntity>, RepositoryError> {
            Ok(PagedResult::new(vec![Self::entity(1)], 1, &pagination))
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ReportRepository for StubReportRepository {
        async fn find_by_id(
            &self,
            tenant_id: Uuid,
            _app_id: i64,
            id: i64,
        ) -> Result<Option<ReportEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(id, tenant_id)))
            }
        }

        async fn create(&self, entity: NewReportEntity) -> Result<ReportEntity, RepositoryError> {
            Ok(Self::entity(1, entity.tenant_id))
        }

        async fn create_or_get(
            &self,
            entity: NewReportEntity,
        ) -> Result<(ReportEntity, bool), RepositoryError> {
            Ok((Self::entity(1, entity.tenant_id), true))
        }

        async fn search(
            &self,
            tenant_id: Uuid,
            _filter: ReportFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<ReportEntity>, RepositoryError> {
            Ok(PagedResult::new(
                vec![Self::entity(1, tenant_id)],
                1,
                &pagination,
            ))
        }

        async fn update_status(
            &self,
            tenant_id: Uuid,
            _app_id: i64,
            id: i64,
            status: ReportStatus,
            reviewed_by: Option<String>,
            review_reason: Option<String>,
        ) -> Result<ReportEntity, RepositoryError> {
            let mut entity = Self::entity(id, tenant_id);
            entity.status = status;
            entity.reviewed_by = reviewed_by;
            entity.review_reason = review_reason;
            Ok(entity)
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl ModerationKeywordRepository for StubModerationKeywordRepository {
        async fn list_by_tenant(
            &self,
            tenant_id: Uuid,
        ) -> Result<Vec<ModerationKeywordEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(vec![Self::entity(1, tenant_id, "spam")])
            }
        }

        async fn create(
            &self,
            entity: NewModerationKeywordEntity,
        ) -> Result<ModerationKeywordEntity, RepositoryError> {
            Ok(Self::entity(1, entity.tenant_id, entity.keyword))
        }

        async fn update(
            &self,
            tenant_id: Uuid,
            id: i64,
            update: UpdateModerationKeywordEntity,
        ) -> Result<ModerationKeywordEntity, RepositoryError> {
            Ok(Self::entity(
                id,
                tenant_id,
                update.keyword.unwrap_or_else(|| "spam".to_string()),
            ))
        }

        async fn delete(&self, _tenant_id: Uuid, _id: i64) -> Result<(), RepositoryError> {
            Ok(())
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl AdminLogRepository for StubAdminLogRepository {
        async fn create(
            &self,
            event: NewAdminLogEventEntity,
        ) -> Result<AdminLogEventEntity, RepositoryError> {
            Ok(Self::entity(1, event.peer_id, event.peer_type))
        }

        async fn list_by_peer(
            &self,
            peer_id: i64,
            peer_type: &str,
            pagination: Pagination,
        ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(PagedResult::new(
                    vec![Self::entity(1, peer_id, peer_type)],
                    1,
                    &pagination,
                ))
            }
        }
    }

    impl StubAuthRefreshSessionRepository {
        fn entity(token_hash: impl Into<String>) -> AuthRefreshSessionEntity {
            let now = Utc::now();
            AuthRefreshSessionEntity {
                tenant_id: Uuid::nil(),
                app_id: 1,
                user_id: 1,
                device_id: 1,
                protocol_session_id: 1,
                auth_session_id: Uuid::new_v4(),
                token_hash: token_hash.into(),
                token_prefix: "tok".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                created_at: now,
                last_seen_at: now,
                expires_at: now + chrono::Duration::days(7),
                revoked_at: None,
            }
        }
    }

    #[async_trait]
    impl AuthRefreshSessionRepository for StubAuthRefreshSessionRepository {
        async fn upsert(
            &self,
            session: NewAuthRefreshSessionEntity,
        ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
            Ok(AuthRefreshSessionEntity {
                tenant_id: session.tenant_id,
                app_id: session.app_id,
                user_id: session.user_id,
                device_id: session.device_id,
                protocol_session_id: session.protocol_session_id,
                auth_session_id: session.auth_session_id,
                token_hash: session.token_hash,
                token_prefix: session.token_prefix,
                user_agent: session.user_agent,
                platform_id: session.platform_id,
                ip: session.ip,
                created_at: Utc::now(),
                last_seen_at: Utc::now(),
                expires_at: session.expires_at,
                revoked_at: None,
            })
        }

        async fn touch(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn revoke_by_hash(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn revoke_for_user(&self, _user_id: i64) -> Result<usize, RepositoryError> {
            Ok(1)
        }

        async fn find_active_by_scope(
            &self,
            _scope: &AuthSessionScope,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            Ok(Some(Self::entity("token-hash")))
        }

        async fn validate_active(
            &self,
            _scope: &AuthSessionScope,
        ) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn revoke_current_session(
            &self,
            _scope: &AuthSessionScope,
            _reason: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn get_by_token_prefix(
            &self,
            token_prefix: &str,
        ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(Some(Self::entity(format!("{token_prefix}-hash"))))
            }
        }

        async fn list(
            &self,
            _filter: AuthRefreshSessionFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
            Ok(PagedResult::new(
                vec![Self::entity("token-hash")],
                1,
                &pagination,
            ))
        }
    }

    #[cfg(feature = "im")]
    impl StubAdminBotAccountRepository {
        fn entity(id: i64, tenant_id: Uuid, username: impl Into<String>) -> AdminBotAccountEntity {
            let now = Utc::now();
            AdminBotAccountEntity {
                id,
                tenant_id,
                username: username.into(),
                display_name: Some("Admin Bot".to_string()),
                active: true,
                capabilities: vec!["matchmaking".to_string()],
                created_at: now,
                updated_at: now,
            }
        }
    }

    #[cfg(feature = "im")]
    #[async_trait]
    impl AdminBotAccountRepository for StubAdminBotAccountRepository {
        async fn list(
            &self,
            filter: AdminBotAccountFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<AdminBotAccountEntity>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(PagedResult::new(
                    vec![Self::entity(
                        1,
                        filter.tenant_id.unwrap_or_else(Uuid::nil),
                        "admin_bot",
                    )],
                    1,
                    &pagination,
                ))
            }
        }

        async fn upsert(
            &self,
            tenant_id: Uuid,
            username: String,
            display_name: Option<String>,
            active: bool,
            capabilities: Vec<String>,
        ) -> Result<AdminBotAccountEntity, RepositoryError> {
            let mut entity = Self::entity(1, tenant_id, username);
            entity.display_name = display_name;
            entity.active = active;
            entity.capabilities = capabilities;
            Ok(entity)
        }

        async fn update_status(
            &self,
            id: i64,
            tenant_id: Option<Uuid>,
            active: bool,
        ) -> Result<Option<AdminBotAccountEntity>, RepositoryError> {
            let mut entity = Self::entity(id, tenant_id.unwrap_or_else(Uuid::nil), "admin_bot");
            entity.active = active;
            Ok(Some(entity))
        }
    }

    #[async_trait]
    impl CasbinRepository for StubCasbinRepository {
        async fn get_roles_for_user(
            &self,
            _user_id: &str,
            _domain: &str,
        ) -> Result<Vec<String>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(vec!["admin".to_string()])
            }
        }

        async fn add_role_for_user(
            &self,
            _user_id: &str,
            _role: &str,
            _domain: &str,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn remove_role_for_user(
            &self,
            _user_id: &str,
            _role: &str,
            _domain: &str,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn load_policies(&self) -> Result<Vec<CasbinRule>, RepositoryError> {
            if self.fail_reads {
                Err(RepositoryError::Query("boom".to_string()))
            } else {
                Ok(vec![CasbinRule::new_policy(
                    "admin",
                    "tenant",
                    "/api/admin",
                    "GET",
                )])
            }
        }

        async fn save_policy(&self, _rule: CasbinRule) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn save_policies(&self, _rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn remove_policy(&self, _rule: CasbinRule) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn remove_policies(&self, _rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn clear_policies(&self) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn remove_filtered_policies(
            &self,
            _ptype: &str,
            _field_index: usize,
            _field_values: Vec<String>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn find_policies(
            &self,
            _filter: CasbinFilter,
        ) -> Result<Vec<CasbinRule>, RepositoryError> {
            Ok(vec![CasbinRule::new_policy(
                "admin",
                "tenant",
                "/api/admin",
                "GET",
            )])
        }

        async fn get_roles_in_domain(&self, _domain: &str) -> Result<Vec<String>, RepositoryError> {
            Ok(vec!["admin".to_string()])
        }

        async fn get_users_for_role(
            &self,
            _role: &str,
            _domain: &str,
        ) -> Result<Vec<String>, RepositoryError> {
            Ok(vec!["user-1".to_string()])
        }

        async fn has_policy(&self, _rule: &CasbinRule) -> Result<bool, RepositoryError> {
            Ok(true)
        }

        async fn get_policies_for_role(
            &self,
            _role: &str,
            _domain: &str,
        ) -> Result<Vec<CasbinRule>, RepositoryError> {
            Ok(vec![CasbinRule::new_policy(
                "admin",
                "tenant",
                "/api/admin",
                "GET",
            )])
        }
    }

    #[tokio::test]
    async fn observed_user_repository_records_successful_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedUserRepository::new(
            Arc::new(StubUserRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.find_by_id(1).await.expect("read user");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"user\",operation=\"read\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_user_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedUserRepository::new(
            Arc::new(StubUserRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo.find_by_id(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"user\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_message_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMessageRepository::new(
            Arc::new(StubMessageRepository::default()),
            "mongodb",
            metrics.clone(),
        );

        let message = NewMessageEntity::new(
            100,
            1,
            "text".to_string(),
            "group".to_string(),
            "hello".to_string(),
        );
        repo.create(message).await.expect("write message");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"message\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_message_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMessageRepository::new(
            Arc::new(StubMessageRepository { fail_reads: true }),
            "foundationdb",
            metrics.clone(),
        );

        let error = repo
            .find_by_id(Uuid::new_v4())
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"message\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"foundationdb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_file_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedFileRepository::new(
            Arc::new(StubFileRepository::default()),
            "postgres",
            metrics.clone(),
        );

        let file = NewFileEntity::new(
            uuid::Uuid::from_u128(100),
            1,
            "file-1".to_string(),
            "example.bin".to_string(),
            10,
            "md5".to_string(),
            "default".to_string(),
            "/tmp/example.bin".to_string(),
        );
        repo.create(file).await.expect("write file");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"file\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_file_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedFileRepository::new(
            Arc::new(StubFileRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .find_by_id(uuid::Uuid::new_v4())
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"file\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_tenant_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedTenantRepository::new(
            Arc::new(StubTenantRepository::default()),
            "scylladb",
            metrics.clone(),
        );

        let tenant = NewTenantEntity::new("Tenant".to_string(), "tenant.example.com".to_string());
        repo.create(tenant).await.expect("write tenant");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"tenant\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_tenant_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedTenantRepository::new(
            Arc::new(StubTenantRepository { fail_reads: true }),
            "sqlite",
            metrics.clone(),
        );

        let error = repo
            .find_by_id(Uuid::new_v4())
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"tenant\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"sqlite\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_tenant_app_mapping_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedTenantAppMappingRepository::new(
            Arc::new(StubTenantAppMappingRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.upsert(Uuid::nil(), 100, Some("Primary app".to_string()))
            .await
            .expect("write tenant app mapping");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"tenant_app_mapping\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_tenant_app_mapping_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedTenantAppMappingRepository::new(
            Arc::new(StubTenantAppMappingRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .list(TenantAppMappingFilter::default(), Pagination::new(1, 20))
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"tenant_app_mapping\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_menu_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMenuRepository::new(
            Arc::new(StubMenuRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.create(NewMenuEntity::new(
            Uuid::nil(),
            "/dashboard".to_string(),
            "Dashboard".to_string(),
        ))
        .await
        .expect("write menu");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"menu\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_menu_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMenuRepository::new(
            Arc::new(StubMenuRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .list(MenuFilter::default(), Pagination::new(1, 20))
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"menu\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_chat_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChatRepository::new(
            Arc::new(StubChatRepository::default()),
            "mongodb",
            metrics.clone(),
        );

        let chat = NewChatEntity::new("Chat".to_string(), 1);
        repo.create(chat).await.expect("write chat");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"chat\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_chat_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChatRepository::new(
            Arc::new(StubChatRepository { fail_reads: true }),
            "foundationdb",
            metrics.clone(),
        );

        let error = repo.find_by_id(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"chat\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"foundationdb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn app_scoped_chat_lookup_fails_closed_when_backend_has_no_native_scope() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChatRepository::new(
            Arc::new(StubChatRepository::default()),
            "memory",
            metrics.clone(),
        );

        let error = repo
            .list_by_user_for_app(7, 42)
            .await
            .expect_err("default app fallback must be rejected");
        assert!(matches!(error, RepositoryError::Configuration(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"other\",repository=\"chat\",operation=\"read\",status=\"error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_chat_participant_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChatParticipantRepository::new(
            Arc::new(StubChatParticipantRepository::default()),
            "postgres",
            metrics.clone(),
        );

        let participant = NewChatParticipantEntity {
            chat_id: 1,
            user_id: 2,
            role: ParticipantRole::Member,
            inviter_id: Some(1),
        };
        repo.add(participant).await.expect("write participant");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"chat_participant\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_chat_participant_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChatParticipantRepository::new(
            Arc::new(StubChatParticipantRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo.get(1, 2).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"chat_participant\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_contact_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedContactRepository::new(
            Arc::new(StubContactRepository::default()),
            "sqlite",
            metrics.clone(),
        );

        repo.add_contacts(1, vec![3, 2, 2])
            .await
            .expect("write contacts");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"contact\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_contact_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedContactRepository::new(
            Arc::new(StubContactRepository { fail_reads: true }),
            "scylladb",
            metrics.clone(),
        );

        let error = repo.get_contacts(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"contact\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"scylladb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_channel_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChannelRepository::new(
            Arc::new(StubChannelRepository::default()),
            "mongodb",
            metrics.clone(),
        );

        let channel = NewChannelEntity::new_broadcast("Channel".to_string(), 1);
        repo.create(channel).await.expect("write channel");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"channel\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_channel_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChannelRepository::new(
            Arc::new(StubChannelRepository { fail_reads: true }),
            "foundationdb",
            metrics.clone(),
        );

        let error = repo.find_by_id(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"channel\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"foundationdb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_channel_participant_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChannelParticipantRepository::new(
            Arc::new(StubChannelParticipantRepository::default()),
            "postgres",
            metrics.clone(),
        );

        let participant = NewChannelParticipantEntity {
            channel_id: 1,
            user_id: 2,
            role: ChannelParticipantRole::Subscriber,
            inviter_id: Some(1),
        };
        repo.add(participant)
            .await
            .expect("write channel participant");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"channel_participant\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_channel_participant_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedChannelParticipantRepository::new(
            Arc::new(StubChannelParticipantRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo.get(1, 2).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"channel_participant\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_join_request_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedJoinRequestRepository::new(
            Arc::new(StubJoinRequestRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.add(1, 2).await.expect("write join request");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"join_request\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_join_request_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedJoinRequestRepository::new(
            Arc::new(StubJoinRequestRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .list_by_channel(1, Pagination::new(1, 20))
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"join_request\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_forum_topic_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedForumTopicRepository::new(
            Arc::new(StubForumTopicRepository::default()),
            "postgres",
            metrics.clone(),
        );

        let topic = NewForumTopicEntity {
            channel_id: 1,
            title: "Topic".to_string(),
            creator_id: 2,
            icon_color: Some(0x6fb9f0),
            icon_emoji_id: None,
        };
        repo.create(topic).await.expect("write forum topic");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"forum_topic\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_forum_topic_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedForumTopicRepository::new(
            Arc::new(StubForumTopicRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo.find_by_id(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"forum_topic\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_feed_interaction_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedFeedInteractionRepository::new(
            Arc::new(StubFeedInteractionRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.bind_message_feed(1, 2, "feed-1".to_string(), None, None)
            .await
            .expect("write feed interaction");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"feed_interaction\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_feed_interaction_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedFeedInteractionRepository::new(
            Arc::new(StubFeedInteractionRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .get_message_feed(1, 2)
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"feed_interaction\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_auth_refresh_session_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedAuthRefreshSessionRepository::new(
            Arc::new(StubAuthRefreshSessionRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.upsert(NewAuthRefreshSessionEntity {
            tenant_id: Uuid::nil(),
            app_id: 1,
            user_id: 1,
            device_id: 1,
            protocol_session_id: 1,
            auth_session_id: Uuid::new_v4(),
            token_hash: "token-hash".to_string(),
            token_prefix: "tok".to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + chrono::Duration::days(7),
        })
        .await
        .expect("write auth refresh session");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"auth_refresh_session\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_auth_refresh_session_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedAuthRefreshSessionRepository::new(
            Arc::new(StubAuthRefreshSessionRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .get_by_token_prefix("tok")
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"auth_refresh_session\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_admin_bot_account_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedAdminBotAccountRepository::new(
            Arc::new(StubAdminBotAccountRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.upsert(
            Uuid::nil(),
            "admin_bot".to_string(),
            Some("Admin Bot".to_string()),
            true,
            vec!["matchmaking".to_string()],
        )
        .await
        .expect("write admin bot account");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"admin_bot_account\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_admin_bot_account_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedAdminBotAccountRepository::new(
            Arc::new(StubAdminBotAccountRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .list(AdminBotAccountFilter::default(), Pagination::new(1, 20))
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"admin_bot_account\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_casbin_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedCasbinRepository::new(
            Arc::new(StubCasbinRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.save_policy(CasbinRule::new_policy(
            "admin",
            "tenant",
            "/api/admin",
            "GET",
        ))
        .await
        .expect("write casbin policy");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"casbin\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_casbin_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedCasbinRepository::new(
            Arc::new(StubCasbinRepository { fail_reads: true }),
            "foundationdb",
            metrics.clone(),
        );

        let error = repo.load_policies().await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"casbin\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"foundationdb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_document_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedDocumentRepository::new(
            Arc::new(StubDocumentRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.create(NewDocumentEntity {
            id: Uuid::new_v4(),
            app_id: 100,
            document_id: "doc-1".to_string(),
            file_id: Uuid::new_v4(),
            decrypt_key: None,
            doc_type: super::super::DocumentType::Other,
            creator_id: 1,
            metadata: None,
            description: None,
        })
        .await
        .expect("write document");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"document\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[tokio::test]
    async fn observed_document_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedDocumentRepository::new(
            Arc::new(StubDocumentRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .find_by_id(Uuid::new_v4())
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"document\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_matchmaking_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMatchmakingRepository::new(
            Arc::new(StubMatchmakingRepository::default()),
            "scylladb",
            metrics.clone(),
        );

        repo.create(NewMatchmakingEntity {
            title: "Match".to_string(),
            game: "Game".to_string(),
            mode: None,
            rank: None,
            start_time: None,
            total_seats: 5,
            chat_id: 10,
            message_id: 20,
            creator_id: 1,
            template_id: None,
            metadata: None,
        })
        .await
        .expect("write matchmaking");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"matchmaking\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_matchmaking_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMatchmakingRepository::new(
            Arc::new(StubMatchmakingRepository { fail_reads: true }),
            "mongodb",
            metrics.clone(),
        );

        let error = repo.find_by_id(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"matchmaking\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mongodb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_matchmaking_template_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMatchmakingTemplateRepository::new(
            Arc::new(StubMatchmakingTemplateRepository::default()),
            "foundationdb",
            metrics.clone(),
        );

        repo.create(NewMatchmakingTemplateEntity {
            title: "Template".to_string(),
            game: "Game".to_string(),
            mode: None,
            rank: None,
            total_seats: 5,
            enabled: true,
            source_matchmaking_id: None,
            metadata: None,
        })
        .await
        .expect("write matchmaking template");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"matchmaking_template\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_matchmaking_template_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedMatchmakingTemplateRepository::new(
            Arc::new(StubMatchmakingTemplateRepository { fail_reads: true }),
            "sqlite",
            metrics.clone(),
        );

        let error = repo.find_by_id(1).await.expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"matchmaking_template\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"sqlite\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_report_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedReportRepository::new(
            Arc::new(StubReportRepository::default()),
            "postgres",
            metrics.clone(),
        );

        repo.create(NewReportEntity {
            tenant_id: Uuid::nil(),
            app_id: 1,
            reporter_user_id: Some(1),
            idempotency_key: "1111111111111111111111111111111111111111111111111111111111111111"
                .to_string(),
            target_type: "message".to_string(),
            target_id: Some("20".to_string()),
            reason: Some("spam".to_string()),
            details: None,
        })
        .await
        .expect("write report");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"postgres\",repository=\"report\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_report_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedReportRepository::new(
            Arc::new(StubReportRepository { fail_reads: true }),
            "mysql",
            metrics.clone(),
        );

        let error = repo
            .find_by_id(Uuid::nil(), 1, 1)
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mysql\",repository=\"report\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mysql\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_moderation_keyword_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedModerationKeywordRepository::new(
            Arc::new(StubModerationKeywordRepository::default()),
            "scylladb",
            metrics.clone(),
        );

        repo.create(NewModerationKeywordEntity {
            tenant_id: Uuid::nil(),
            keyword: "spam".to_string(),
        })
        .await
        .expect("write moderation keyword");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"moderation_keyword\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_moderation_keyword_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedModerationKeywordRepository::new(
            Arc::new(StubModerationKeywordRepository { fail_reads: true }),
            "mongodb",
            metrics.clone(),
        );

        let error = repo
            .list_by_tenant(Uuid::nil())
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"mongodb\",repository=\"moderation_keyword\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"mongodb\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_admin_log_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedAdminLogRepository::new(
            Arc::new(StubAdminLogRepository::default()),
            "foundationdb",
            metrics.clone(),
        );

        repo.create(NewAdminLogEventEntity {
            peer_id: 10,
            peer_type: "chat".to_string(),
            admin_id: 1,
            action: "update".to_string(),
            action_data: None,
        })
        .await
        .expect("write admin log");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"foundationdb\",repository=\"admin_log\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn observed_admin_log_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedAdminLogRepository::new(
            Arc::new(StubAdminLogRepository { fail_reads: true }),
            "sqlite",
            metrics.clone(),
        );

        let error = repo
            .list_by_peer(10, "chat", Pagination::new(1, 20))
            .await
            .expect_err("read should fail");
        assert!(matches!(error, RepositoryError::Query(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"admin_log\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"sqlite\",error_class=\"repository_error\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[test]
    fn observed_dialog_repository_records_successful_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedDialogRepository::new(
            Arc::new(StubDialogRepository::default()),
            "scylladb",
            metrics.clone(),
        );

        repo.upsert_dialog(&StubDialogRepository::dialog())
            .expect("write dialog");

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"scylladb\",repository=\"dialog\",operation=\"write\",status=\"ok\"} 1"
        ));
    }

    #[cfg(feature = "im")]
    #[test]
    fn observed_dialog_repository_records_failed_read() {
        let metrics = Arc::new(SystemMetrics::default());
        let repo = ObservedDialogRepository::new(
            Arc::new(StubDialogRepository { fail_reads: true }),
            "sqlite",
            metrics.clone(),
        );

        let error = repo
            .get_dialog(100, "user", 2)
            .expect_err("read should fail");
        assert!(matches!(error, ProtocolError::InternalError(_)));

        let mut output = String::new();
        metrics.db.append_prometheus_metrics(&mut output);
        assert!(output.contains(
            "backend_db_operations_total{db_backend=\"sqlite\",repository=\"dialog\",operation=\"read\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_db_errors_total{db_backend=\"sqlite\",error_class=\"repository_error\"} 1"
        ));
    }
}
