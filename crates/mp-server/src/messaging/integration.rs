//! Backend Integration Module
//!
//! This module provides the integration layer that wires together all backend messaging
//! components including ProtocolServer, MessageRouter, ConnectionAdapter, and existing
//! Actix Web infrastructure.
//!
//! Requirements:
//! - 1.1: Backend messaging module initialization with im-protocol functionality
//! - 1.2: Client authentication using im-protocol's authentication mechanisms
//! - 1.3: Message processing using im-protocol's decryption and routing capabilities
//! - 1.4: Message routing using im-protocol's routing logic
//! - 1.5: Compatibility with existing Actix Web infrastructure

#![allow(dead_code)]

use actix_web::{get, post, web, Error, HttpRequest, HttpResponse};
use actix_web_actors::ws;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::audit::{AuditAction, AuditLog, AuditLogManager};
use crate::messaging::{
    backend_callback_provider::BackendCallbackProvider,
    connection_adapter::{ConnectionAdapterConfig, WsConnectionHandler},
    connection_manager::ConnectionManager,
    matchmaking_discovery_config::{get_matchmaking_discovery_config, MatchmakingSortStrategy},
    matchmaking_query_codec::{
        parse_matchmaking_sort_query, parse_preferred_creator_ids_query, resolve_search_sort,
    },
    matchmaking_service::{CreateMatchmakingRequest, MatchmakingError, MatchmakingService},
    message_router::{MessageRouter, MessageRouterConfig},
    ordering_deduplication::OrderingStats,
    permission_integrator::PermissionIntegrator,
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    repository_manager::RepositoryManager,
};
use crate::repository::chat_channel_entities::{
    ChannelEntity, ChannelParticipantEntity, ChannelParticipantRole, ChannelType,
    FeedMessageRefEntity, MatchmakingEntity, MatchmakingFilter, MatchmakingStatus,
    NewChannelEntity, NewChannelParticipantEntity, UpdateChannelEntity, UpdateMatchmakingEntity,
};
use crate::repository::chat_channel_traits::{
    ChannelFilter, ChannelParticipantRepository, ChannelRepository, ChatParticipantRepository,
    ChatRepository, FeedInteractionRepository, MatchmakingRepository,
};
use crate::repository::traits::{PagedResult, Pagination};
#[cfg(feature = "diesel-backend")]
use crate::services::configure_global_billing_sql_pool;
use crate::services::{
    global_billing_service, message_auth::MessageAuthService,
    DeviceTokenEndpointInvalidationPublisher, DeviceTokenEndpointOutboxDispatcher,
    InMemoryBillingChecker,
};
#[cfg(feature = "mq-nats")]
use crate::services::{
    MqDeviceTokenEndpointInvalidationPublisher, DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
};
use crate::updates::{config::EventBusBackend, manager::UpdatesManager};

/// Resolves optional fan-out without disabling durable endpoint recovery.
async fn device_token_invalidation_publisher(
    updates: &UpdatesManager,
) -> Result<Option<Arc<dyn DeviceTokenEndpointInvalidationPublisher>>, String> {
    if updates.config().event_bus.backend == EventBusBackend::Basu {
        return Ok(None);
    }
    #[cfg(feature = "mq-nats")]
    {
        let producer = updates
            .mq_event_bus_producer_for_internal_topic(DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| {
                "configured shared device-token invalidation transport is unavailable".to_owned()
            })?;
        Ok(Some(Arc::new(
            MqDeviceTokenEndpointInvalidationPublisher::from_producer(producer),
        )))
    }
    #[cfg(not(feature = "mq-nats"))]
    Err("shared device-token invalidations require the MQ runtime".into())
}

fn billing_enforcement_enabled() -> bool {
    matches!(
        std::env::var("BILLING_ENFORCEMENT_ENABLED")
            .ok()
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

fn billing_quota_sql_persistence_enabled() -> bool {
    let persisted_flag = std::env::var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED")
        .ok()
        .or_else(|| std::env::var("BILLING_QUOTA_DB_PERSIST_ENABLED").ok());
    !matches!(
        persisted_flag
            .as_deref()
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("0" | "false" | "no" | "off")
    )
}

/// Integrated messaging service that coordinates all backend messaging components
///
/// This service provides a unified interface for all messaging operations and ensures
/// proper coordination between im-protocol components and existing Actix Web infrastructure.
pub struct IntegratedMessagingService {
    /// Protocol server for im-protocol integration
    protocol_server: Arc<ProtocolServer>,

    /// Message router for routing and delivery
    message_router: Arc<MessageRouter>,

    /// Connection manager for existing messaging compatibility
    connection_manager: Arc<ConnectionManager>,

    /// Permission integrator for legacy policy compatibility
    permission_integrator: Arc<PermissionIntegrator>,

    /// Repository manager for data coordination
    repository_manager: Arc<RepositoryManager>,

    /// Channel repository for discover/recommend APIs
    channel_repository: Arc<dyn ChannelRepository>,

    /// Channel participant repository for recommendation filtering
    channel_participant_repository: Arc<dyn ChannelParticipantRepository>,

    /// Matchmaking service for game/group session flows
    matchmaking_service: Arc<MatchmakingService>,

    /// Message authentication service
    message_auth_service: Arc<MessageAuthService>,

    /// Configuration for connection adapters
    connection_config: ConnectionAdapterConfig,

    /// Feed interactions repository (基于频道消息流).
    feed_interaction_repository: Arc<dyn FeedInteractionRepository>,
    audit_manager: Option<Arc<AuditLogManager>>,
}

impl IntegratedMessagingService {
    fn default_feed_id(channel_id: i64, message_id: i64) -> String {
        format!("feed:{channel_id}:{message_id}")
    }

    async fn resolve_feed_message_ref(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<FeedMessageRefEntity, String> {
        let now = chrono::Utc::now();
        let entity = self
            .feed_interaction_repository
            .get_message_feed(channel_id, message_id)
            .await
            .map_err(|err| err.to_string())?;
        Ok(entity.unwrap_or(FeedMessageRefEntity {
            channel_id,
            message_id,
            feed_id: Self::default_feed_id(channel_id, message_id),
            source_channel_id: None,
            source_message_id: None,
            created_at: now,
            updated_at: now,
        }))
    }

    /// Creates a new integrated messaging service
    ///
    /// This method initializes and wires together all messaging components:
    /// - ProtocolServer for im-protocol functionality
    /// - MessageRouter for message routing and delivery
    /// - ConnectionAdapter configuration for WebSocket integration
    /// - Permission and repository managers for existing system integration
    ///
    /// # Arguments
    /// * `protocol_config` - Configuration for the protocol server
    /// * `router_config` - Configuration for the message router
    /// * `connection_config` - Configuration for connection adapters
    /// * `connection_manager` - Existing connection manager
    /// * `message_auth_service` - Message authentication service
    /// * `permission_integrator` - Permission integrator for policy compatibility
    /// * `repository_manager` - Repository manager for data coordination
    /// * `file_service` - 文件服务（协议文件网关）
    /// * `audit_manager` - 审计日志管理器（可选）
    ///
    /// # Returns
    /// * `Ok(IntegratedMessagingService)` - Successfully created service
    /// * `Err(Box<dyn std::error::Error>)` - Failed to create service
    ///
    /// # Requirements
    /// Validates: Requirements 1.1, 1.2, 1.3, 1.4, 1.5
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        protocol_config: ProtocolServerConfig,
        router_config: MessageRouterConfig,
        connection_config: ConnectionAdapterConfig,
        connection_manager: Arc<ConnectionManager>,
        message_auth_service: Arc<MessageAuthService>,
        permission_integrator: Arc<PermissionIntegrator>,
        repository_manager: Arc<RepositoryManager>,
        file_service: Arc<RwLock<crate::services::FileService>>,
        audit_manager: Option<Arc<AuditLogManager>>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        info!("Creating IntegratedMessagingService");

        let db_manager = repository_manager.database_manager();
        #[cfg(feature = "diesel-backend")]
        if billing_quota_sql_persistence_enabled() {
            if let Some(pool) = db_manager.diesel_pool().cloned() {
                if let Err(err) = configure_global_billing_sql_pool(pool) {
                    warn!("billing sql persistence initialization failed: {}", err);
                } else {
                    tracing::debug!("Billing SQL quota persistence checked");
                }
            } else {
                info!("Billing SQL quota persistence skipped: diesel pool unavailable");
            }
        } else {
            info!("Billing SQL quota persistence disabled by env");
        }

        // Step 1: Create and initialize ProtocolServer
        // Reuse repository manager protocol storage to avoid opening the same
        // redb file twice in one process.
        let protocol_storage = Arc::clone(repository_manager.protocol_storage());
        let mut protocol_server =
            ProtocolServer::new_with_storage(protocol_config, protocol_storage).await?;
        match db_manager.device_token_endpoint_repository() {
            Ok(endpoints) => {
                let key_provider = crate::services::device_token_envelope::configured_device_token_envelope_key_provider();
                protocol_server.set_device_token_key_provider(key_provider.clone());
                protocol_server.set_external_push_token_resolver(Arc::new(
                    crate::updates::push::EndpointExternalPushTokenResolver::new(
                        db_manager.user_repository(),
                        db_manager.tenant_app_mapping_repository(),
                        Arc::clone(&endpoints),
                        key_provider,
                    ),
                ));
                let publisher =
                    device_token_invalidation_publisher(protocol_server.updates_manager()).await;
                if let Err(error) = &publisher {
                    warn!("device-token invalidation fan-out unavailable: {error}");
                }
                protocol_server.set_device_token_endpoint_outbox_dispatcher(
                    DeviceTokenEndpointOutboxDispatcher::new_for_registration_recovery(
                        endpoints,
                        db_manager.auth_refresh_session_repository(),
                        publisher,
                    ),
                );
            }
            Err(error) => warn!(
                "external push endpoint resolver unavailable; external delivery is disabled: {}",
                error
            ),
        }
        #[cfg(feature = "diesel-backend")]
        if let Some(pool) = db_manager.diesel_pool().cloned() {
            protocol_server.set_device_profile_pool(pool);
        }
        if billing_enforcement_enabled() {
            let checker = Arc::new(InMemoryBillingChecker::new(global_billing_service()));
            protocol_server.set_billing_checker(checker);
            info!("Billing enforcement enabled for ProtocolServer");
        } else {
            info!("Billing enforcement disabled, using NoOp checker");
        }
        protocol_server.initialize().await?;

        // Step 2: Integrate ProtocolServer with Actix Web state
        protocol_server.integrate_with_actix_state(
            Arc::clone(&connection_manager),
            Arc::clone(&message_auth_service),
        );
        protocol_server.set_updates_callback_provider(Arc::new(BackendCallbackProvider::new(
            Arc::clone(&repository_manager),
        )));

        // Register gateway handlers with the active database backend.
        info!(
            "Using {:?} repositories for chat/channel/matchmaking",
            db_manager.backend()
        );

        let chat_repo: Arc<dyn ChatRepository> = db_manager.chat_repository();
        let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
            db_manager.chat_participant_repository();
        let channel_repo: Arc<dyn ChannelRepository> = db_manager.channel_repository();
        let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
            db_manager.channel_participant_repository();
        let contact_repo = db_manager.contact_repository();
        let message_repo = db_manager.message_repository();
        let user_repo = db_manager.user_repository();
        let dialog_repo = db_manager.dialog_repository();
        let feed_interaction_repository = db_manager.feed_interaction_repository();
        let join_request_repo: Arc<
            dyn crate::repository::chat_channel_traits::JoinRequestRepository,
        > = db_manager.join_request_repository();
        let forum_topic_repo: Arc<
            dyn crate::repository::chat_channel_traits::ForumTopicRepository,
        > = db_manager.forum_topic_repository();
        let matchmaking_repo: Arc<dyn MatchmakingRepository> = db_manager.matchmaking_repository();

        let matchmaking_service = Arc::new(MatchmakingService::new(
            matchmaking_repo.clone(),
            chat_repo.clone(),
            chat_participant_repo.clone(),
        ));

        protocol_server
            .register_gateway_handlers(
                db_manager.clone(),
                chat_repo,
                chat_participant_repo,
                matchmaking_repo,
                feed_interaction_repository.clone(),
                message_repo,
                contact_repo,
                dialog_repo,
                user_repo,
                channel_repo.clone(),
                channel_participant_repo.clone(),
                join_request_repo,
                forum_topic_repo,
                file_service,
            )
            .await?;

        let protocol_server = Arc::new(protocol_server);

        // Step 3: Create MessageRouter with all dependencies
        let message_router = MessageRouter::new(
            router_config,
            Arc::clone(&protocol_server),
            Arc::clone(&connection_manager),
            Arc::clone(&message_auth_service),
        )
        .await?;
        let message_router = Arc::new(message_router);
        info!("IntegratedMessagingService created successfully");

        Ok(Self {
            protocol_server,
            message_router,
            connection_manager,
            permission_integrator,
            repository_manager,
            channel_repository: channel_repo,
            channel_participant_repository: channel_participant_repo,
            matchmaking_service,
            message_auth_service,
            connection_config,
            feed_interaction_repository,
            audit_manager,
        })
    }

    fn feed_actor_id(user_id: i64) -> i64 {
        user_id
    }

    async fn log_feed_audit(
        &self,
        user_id: i64,
        action: AuditAction,
        resource_type: &str,
        resource_id: Option<String>,
        details: serde_json::Value,
    ) {
        let Some(audit_manager) = &self.audit_manager else {
            return;
        };

        let audit_log = AuditLog::new(
            Uuid::nil(),
            Self::feed_actor_id(user_id),
            action,
            resource_type.to_string(),
            resource_id,
        )
        .with_success(true)
        .with_details(details);

        audit_manager.log(audit_log).await;
    }

    /// Starts the integrated messaging service
    ///
    /// This method starts all underlying components and ensures they are ready
    /// to handle messaging operations.
    ///
    /// # Returns
    /// * `Ok(())` - Service started successfully
    /// * `Err(Box<dyn std::error::Error>)` - Failed to start service
    pub async fn start(&self) -> Result<(), Box<dyn std::error::Error>> {
        info!("Starting IntegratedMessagingService");

        self.protocol_server.start_shared().await?;

        info!("IntegratedMessagingService started successfully");
        Ok(())
    }

    /// Stops the integrated messaging service gracefully
    ///
    /// # Returns
    /// * `Ok(())` - Service stopped successfully
    /// * `Err(Box<dyn std::error::Error>)` - Error during shutdown
    pub async fn stop(&self) -> Result<(), Box<dyn std::error::Error>> {
        info!("Stopping IntegratedMessagingService");

        // 1. Stop protocol server (sends shutdown signal, marks not-running, cleans secure memory)
        if let Err(e) = self.protocol_server.request_shutdown().await {
            error!("Error stopping protocol server: {}", e);
        } else {
            info!("Protocol server stopped");
        }

        // 2. Log remaining in-flight state for diagnostics
        let queued = self.message_router.get_total_queue_size().await;
        if queued > 0 {
            warn!(
                "Shutting down with {} queued messages still in router",
                queued
            );
        }

        let conn_count = self.connection_manager.get_connection_count().await;
        if conn_count > 0 {
            info!(
                "{} active connections at shutdown — HTTP server will drain them",
                conn_count
            );
        }

        info!("IntegratedMessagingService stopped successfully");
        Ok(())
    }

    /// Snapshot of delivery statistics for monitoring endpoints.
    pub async fn get_delivery_stats(&self) -> crate::messaging::message_router::DeliveryStats {
        self.message_router.get_stats().await
    }

    /// Snapshot of ordering statistics for monitoring endpoints.
    pub async fn get_ordering_stats(&self) -> OrderingStats {
        self.message_router.get_ordering_stats().await
    }

    /// Total queued messages across all users.
    pub async fn get_total_queue_size(&self) -> usize {
        self.message_router.get_total_queue_size().await
    }

    /// Total pending messages for ordering across all users.
    pub async fn get_total_pending_ordering_count(&self) -> usize {
        self.message_router.get_total_pending_ordering_count().await
    }

    /// Creates a WebSocket connection handler with full integration
    ///
    /// This method creates a properly configured WebSocket handler that integrates
    /// with all messaging components.
    ///
    /// # Arguments
    /// * `remote_addr` - Remote address of the client
    ///
    /// # Returns
    /// A configured WebSocket connection handler
    ///
    /// # Requirements
    /// Validates: Requirements 1.2, 1.5
    pub fn create_websocket_handler(&self, remote_addr: Option<String>) -> WsConnectionHandler {
        WsConnectionHandler::new(
            remote_addr,
            self.connection_config.clone(),
            Arc::clone(&self.protocol_server),
            Arc::clone(&self.connection_manager),
            Arc::clone(&self.message_auth_service),
        )
    }

    /// Gets the protocol server reference
    pub fn protocol_server(&self) -> &Arc<ProtocolServer> {
        &self.protocol_server
    }

    /// Gets the updates manager reference for read-only admin diagnostics.
    pub fn updates_manager(&self) -> &Arc<UpdatesManager> {
        self.protocol_server.updates_manager()
    }

    /// Gets the message router reference
    pub fn message_router(&self) -> &Arc<MessageRouter> {
        &self.message_router
    }

    /// Gets the connection manager reference
    pub fn connection_manager(&self) -> &Arc<ConnectionManager> {
        &self.connection_manager
    }

    /// Gets the repository manager reference
    pub fn repository_manager(&self) -> &Arc<RepositoryManager> {
        &self.repository_manager
    }

    /// Discover channels by query/filter.
    pub async fn discover_channels(
        &self,
        query: &str,
        filter: ChannelFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, crate::repository::RepositoryError> {
        self.channel_repository
            .search(query, filter, pagination)
            .await
    }

    /// Recommend channels using a deterministic popularity heuristic.
    pub async fn recommend_channels(
        &self,
        user_id: Option<i64>,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelEntity>, crate::repository::RepositoryError> {
        // 拉取候选池（MVP：固定窗口），后续可替换为独立推荐服务/召回层。
        let candidate_page = self
            .channel_repository
            .search(
                "",
                ChannelFilter::default(),
                Pagination {
                    page: 1,
                    page_size: 500,
                },
            )
            .await?;

        let mut channels = candidate_page.items;

        // 对已加入频道做去重过滤，避免推荐用户已在频道内的条目。
        if let Some(uid) = user_id {
            let mut filtered = Vec::with_capacity(channels.len());
            for channel in channels.into_iter() {
                let is_member = self
                    .channel_participant_repository
                    .is_member(channel.id, uid)
                    .await
                    .unwrap_or(false);

                if !is_member {
                    filtered.push(channel);
                }
            }
            channels = filtered;
        }

        // Heuristic 排序：成员数优先，其次更新时间、最后按 ID 保证稳定。
        channels.sort_by(|left, right| {
            right
                .participant_count
                .cmp(&left.participant_count)
                .then_with(|| right.updated_at.cmp(&left.updated_at))
                .then_with(|| left.id.cmp(&right.id))
        });

        Ok(paginate_vec(channels, pagination))
    }

    /// Fetch channel details (admin usage).
    pub async fn get_channel(
        &self,
        id: i64,
    ) -> Result<Option<ChannelEntity>, crate::repository::RepositoryError> {
        self.channel_repository.find_by_id(id).await
    }

    /// Create channel (admin usage).
    pub async fn create_channel(
        &self,
        channel: NewChannelEntity,
    ) -> Result<ChannelEntity, crate::repository::RepositoryError> {
        self.channel_repository.create(channel).await
    }

    /// Update channel (admin usage).
    pub async fn update_channel(
        &self,
        id: i64,
        update: UpdateChannelEntity,
    ) -> Result<ChannelEntity, crate::repository::RepositoryError> {
        self.channel_repository.update(id, update).await
    }

    /// Soft delete channel (admin usage).
    pub async fn delete_channel(&self, id: i64) -> Result<(), crate::repository::RepositoryError> {
        self.channel_repository.soft_delete(id).await
    }

    /// List channel members (admin usage).
    pub async fn list_channel_members(
        &self,
        channel_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<ChannelParticipantEntity>, crate::repository::RepositoryError> {
        self.channel_participant_repository
            .list_by_channel(channel_id, pagination)
            .await
    }

    /// Fetch a channel member (admin usage).
    pub async fn get_channel_member(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<Option<ChannelParticipantEntity>, crate::repository::RepositoryError> {
        self.channel_participant_repository
            .get(channel_id, user_id)
            .await
    }

    /// Add a channel member (admin usage).
    pub async fn add_channel_member(
        &self,
        participant: NewChannelParticipantEntity,
    ) -> Result<ChannelParticipantEntity, crate::repository::RepositoryError> {
        self.channel_participant_repository.add(participant).await
    }

    /// Remove a channel member (admin usage).
    pub async fn remove_channel_member(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<(), crate::repository::RepositoryError> {
        self.channel_participant_repository
            .remove(channel_id, user_id)
            .await
    }

    /// Update a channel member role (admin usage).
    pub async fn update_channel_member_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), crate::repository::RepositoryError> {
        self.channel_participant_repository
            .update_role(channel_id, user_id, role, admin_rights, banned_rights)
            .await
    }

    /// Force update matchmaking status (admin usage).
    pub async fn admin_update_matchmaking_status(
        &self,
        id: i64,
        status: MatchmakingStatus,
    ) -> Result<MatchmakingEntity, crate::repository::RepositoryError> {
        let repo: Arc<dyn MatchmakingRepository> = self
            .repository_manager
            .database_manager()
            .matchmaking_repository();
        let update = UpdateMatchmakingEntity {
            status: Some(status),
            ..Default::default()
        };
        repo.update(id, update).await
    }

    /// 创建组局
    pub async fn create_matchmaking(
        &self,
        req: CreateMatchmakingRequest,
    ) -> Result<crate::messaging::matchmaking_service::MatchmakingResponse, MatchmakingError> {
        self.matchmaking_service.create(req).await
    }

    /// 加入组局
    pub async fn join_matchmaking(
        &self,
        matchmaking_id: i64,
        user_id: i64,
    ) -> Result<crate::messaging::matchmaking_service::MatchmakingResponse, MatchmakingError> {
        self.matchmaking_service.join(matchmaking_id, user_id).await
    }

    /// 退出组局
    pub async fn leave_matchmaking(
        &self,
        matchmaking_id: i64,
        user_id: i64,
    ) -> Result<MatchmakingEntity, MatchmakingError> {
        self.matchmaking_service
            .leave(matchmaking_id, user_id)
            .await
    }

    /// 完成组局
    pub async fn finish_matchmaking(
        &self,
        matchmaking_id: i64,
        caller_id: i64,
    ) -> Result<MatchmakingEntity, MatchmakingError> {
        self.matchmaking_service
            .finish(matchmaking_id, caller_id)
            .await
    }

    /// 取消组局
    pub async fn cancel_matchmaking(
        &self,
        matchmaking_id: i64,
        caller_id: i64,
    ) -> Result<MatchmakingEntity, MatchmakingError> {
        self.matchmaking_service
            .cancel(matchmaking_id, caller_id)
            .await
    }

    /// 组局搜索
    pub async fn search_matchmaking(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MatchmakingEntity>, MatchmakingError> {
        self.matchmaking_service.search(filter, pagination).await
    }

    /// 组局搜索（支持排序策略）
    pub async fn search_matchmaking_with_sort(
        &self,
        filter: MatchmakingFilter,
        pagination: Pagination,
        sort: MatchmakingSortStrategy,
        preferred_creator_ids: Option<HashSet<i64>>,
    ) -> Result<PagedResult<MatchmakingEntity>, MatchmakingError> {
        self.matchmaking_service
            .search_with_sort(filter, pagination, sort, preferred_creator_ids)
            .await
    }

    /// 获取组局详情
    pub async fn get_matchmaking(
        &self,
        id: i64,
    ) -> Result<Option<MatchmakingEntity>, MatchmakingError> {
        self.matchmaking_service.find_by_id(id).await
    }

    async fn ensure_feed_channel(&self, channel_id: i64) -> Result<(), String> {
        let channel = self
            .channel_repository
            .find_by_id(channel_id)
            .await
            .map_err(|err| err.to_string())?
            .ok_or_else(|| format!("channel {} not found", channel_id))?;

        if channel.channel_type != ChannelType::Broadcast {
            return Err("feed only supports broadcast channel mode".to_string());
        }
        Ok(())
    }

    pub async fn bind_feed_message_ref(
        &self,
        channel_id: i64,
        message_id: i64,
        feed_id: String,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Result<FeedMessageRefState, String> {
        if channel_id <= 0 || message_id <= 0 {
            return Err("channel_id/message_id must be positive".to_string());
        }
        self.ensure_feed_channel(channel_id).await?;
        if let Some(src_channel_id) = source_channel_id {
            self.ensure_feed_channel(src_channel_id).await?;
        }
        if source_channel_id.is_some() ^ source_message_id.is_some() {
            return Err(
                "source_channel_id/source_message_id must both be set or both be empty".to_string(),
            );
        }

        let entity = self
            .feed_interaction_repository
            .bind_message_feed(
                channel_id,
                message_id,
                feed_id,
                source_channel_id,
                source_message_id,
            )
            .await
            .map_err(|err| err.to_string())?;

        Ok(FeedMessageRefState {
            channel_id: entity.channel_id,
            message_id: entity.message_id,
            feed_id: entity.feed_id,
            source_channel_id: entity.source_channel_id,
            source_message_id: entity.source_message_id,
        })
    }

    pub async fn get_feed_message_ref(
        &self,
        channel_id: i64,
        message_id: i64,
    ) -> Result<FeedMessageRefState, String> {
        if channel_id <= 0 || message_id <= 0 {
            return Err("channel_id/message_id must be positive".to_string());
        }
        self.ensure_feed_channel(channel_id).await?;
        let entity = self
            .resolve_feed_message_ref(channel_id, message_id)
            .await?;
        Ok(FeedMessageRefState {
            channel_id: entity.channel_id,
            message_id: entity.message_id,
            feed_id: entity.feed_id,
            source_channel_id: entity.source_channel_id,
            source_message_id: entity.source_message_id,
        })
    }

    /// Feed post interaction state (favorite/share) for a given user.
    pub async fn get_feed_post_interaction(
        &self,
        channel_id: i64,
        message_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedPostInteractionState, String> {
        if channel_id <= 0 {
            return Err("channel_id must be positive".to_string());
        }
        if message_id <= 0 {
            return Err("message_id must be positive".to_string());
        }
        if user_id.is_some_and(|id| id <= 0) {
            return Err("user_id must be positive".to_string());
        }
        self.ensure_feed_channel(channel_id).await?;
        let feed_ref = self
            .resolve_feed_message_ref(channel_id, message_id)
            .await?;

        let entity = self
            .feed_interaction_repository
            .get_post_interaction(&feed_ref.feed_id, user_id)
            .await
            .map_err(|err| err.to_string())?;

        Ok(FeedPostInteractionState {
            channel_id,
            message_id,
            feed_id: entity.feed_id,
            source_channel_id: feed_ref.source_channel_id,
            source_message_id: feed_ref.source_message_id,
            favorited: entity.favorited,
            favorite_count: entity.favorite_count,
            share_count: entity.share_count,
        })
    }

    /// Toggle feed post favorite status.
    pub async fn set_feed_post_favorite(
        &self,
        user_id: i64,
        channel_id: i64,
        message_id: i64,
        favorited: bool,
    ) -> Result<FeedPostInteractionState, String> {
        if user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if channel_id <= 0 {
            return Err("channel_id must be positive".to_string());
        }
        if message_id <= 0 {
            return Err("message_id must be positive".to_string());
        }
        self.ensure_feed_channel(channel_id).await?;
        let feed_ref = self
            .resolve_feed_message_ref(channel_id, message_id)
            .await?;

        let entity = self
            .feed_interaction_repository
            .set_post_favorite(user_id, &feed_ref.feed_id, favorited)
            .await
            .map_err(|err| err.to_string())?;

        let result = FeedPostInteractionState {
            channel_id,
            message_id,
            feed_id: entity.feed_id.clone(),
            source_channel_id: feed_ref.source_channel_id,
            source_message_id: feed_ref.source_message_id,
            favorited: entity.favorited,
            favorite_count: entity.favorite_count,
            share_count: entity.share_count,
        };

        self.log_feed_audit(
            user_id,
            AuditAction::Update,
            "feed_post",
            Some(format!("{channel_id}:{message_id}")),
            serde_json::json!({
                "action": if favorited { "favorite" } else { "unfavorite" },
                "channel_id": channel_id,
                "message_id": message_id,
                "feed_id": result.feed_id,
                "favorited": result.favorited,
                "favorite_count": result.favorite_count,
                "share_count": result.share_count
            }),
        )
        .await;

        Ok(result)
    }

    /// Share a feed post and return latest interaction state.
    pub async fn share_feed_post(
        &self,
        user_id: i64,
        channel_id: i64,
        message_id: i64,
        target: Option<String>,
    ) -> Result<FeedShareResult, String> {
        if user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if channel_id <= 0 {
            return Err("channel_id must be positive".to_string());
        }
        if message_id <= 0 {
            return Err("message_id must be positive".to_string());
        }
        self.ensure_feed_channel(channel_id).await?;
        let feed_ref = self
            .resolve_feed_message_ref(channel_id, message_id)
            .await?;

        let entity = self
            .feed_interaction_repository
            .create_post_share(user_id, &feed_ref.feed_id, target)
            .await
            .map_err(|err| err.to_string())?;

        let result = FeedShareResult {
            share_id: entity.share_id,
            channel_id,
            message_id,
            feed_id: entity.feed_id,
            source_channel_id: feed_ref.source_channel_id,
            source_message_id: feed_ref.source_message_id,
            user_id: entity.user_id,
            target: entity.target,
            favorited: entity.favorited,
            favorite_count: entity.favorite_count,
            share_count: entity.share_count,
        };

        self.log_feed_audit(
            user_id,
            AuditAction::Create,
            "feed_share",
            Some(result.share_id.to_string()),
            serde_json::json!({
                "channel_id": channel_id,
                "message_id": message_id,
                "feed_id": result.feed_id,
                "target": result.target.clone(),
                "favorite_count": result.favorite_count,
                "share_count": result.share_count
            }),
        )
        .await;

        Ok(result)
    }

    /// Feed author follow state for a given user.
    pub async fn get_feed_author_follow_state(
        &self,
        author_id: i64,
        user_id: Option<i64>,
    ) -> Result<FeedAuthorFollowState, String> {
        if author_id <= 0 {
            return Err("author_id must be positive".to_string());
        }
        if user_id.is_some_and(|id| id <= 0) {
            return Err("user_id must be positive".to_string());
        }

        let entity = self
            .feed_interaction_repository
            .get_author_follow_state(author_id, user_id)
            .await
            .map_err(|err| err.to_string())?;

        Ok(FeedAuthorFollowState {
            author_id: entity.author_id,
            followed: entity.followed,
            follower_count: entity.follower_count,
        })
    }

    /// Toggle feed author follow status.
    pub async fn set_feed_author_follow(
        &self,
        user_id: i64,
        author_id: i64,
        followed: bool,
    ) -> Result<FeedAuthorFollowState, String> {
        if user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if author_id <= 0 {
            return Err("author_id must be positive".to_string());
        }

        let entity = self
            .feed_interaction_repository
            .set_author_follow(user_id, author_id, followed)
            .await
            .map_err(|err| err.to_string())?;

        let result = FeedAuthorFollowState {
            author_id: entity.author_id,
            followed: entity.followed,
            follower_count: entity.follower_count,
        };

        self.log_feed_audit(
            user_id,
            AuditAction::Update,
            "feed_author",
            Some(author_id.to_string()),
            serde_json::json!({
                "action": if followed { "follow" } else { "unfollow" },
                "author_id": author_id,
                "followed": result.followed,
                "follower_count": result.follower_count
            }),
        )
        .await;

        Ok(result)
    }

    /// Gets service health status
    ///
    /// # Returns
    /// A tuple of (protocol_server_running, total_connections, queued_messages)
    pub async fn get_health_status(&self) -> (bool, usize, usize) {
        let protocol_running = self.protocol_server.is_running().await;
        let total_connections = self.connection_manager.get_connection_count().await;
        let queued_messages = self.message_router.get_total_queue_size().await;

        (protocol_running, total_connections, queued_messages)
    }

    /// Reports whether the protocol server and its configured Updates storage can serve traffic.
    pub async fn readiness(&self) -> Result<(), &'static str> {
        if !self.protocol_server.is_running().await {
            return Err("protocol server not running");
        }
        if !self.protocol_server.updates_manager().storage_ready() {
            return Err("IM Updates storage unavailable");
        }
        Ok(())
    }

    /// Gets comprehensive service statistics
    pub async fn get_service_stats(&self) -> IntegratedServiceStats {
        let (devices, users) = self.protocol_server.get_stats().await;
        let router_stats = self.message_router.get_stats().await;
        let ordering_stats = self.message_router.get_ordering_stats().await;
        let security_stats = self.protocol_server.get_security_stats().await;
        let performance_metrics = self.protocol_server.get_performance_metrics().await;

        IntegratedServiceStats {
            protocol_server: ProtocolServerStats {
                online_devices: devices,
                online_users: users,
                is_running: self.protocol_server.is_running().await,
            },
            message_router: router_stats,
            ordering_stats,
            security_stats,
            performance_metrics,
        }
    }
}

#[derive(Default)]
struct InMemoryChatState {
    chats: HashMap<i64, crate::repository::chat_channel_entities::ChatEntity>,
    participants:
        HashMap<(i64, i64), crate::repository::chat_channel_entities::ChatParticipantEntity>,
}

struct InMemoryChatStore {
    next_chat_id: AtomicI64,
    state: RwLock<InMemoryChatState>,
}

impl InMemoryChatStore {
    fn new() -> Self {
        Self {
            next_chat_id: AtomicI64::new(1),
            state: RwLock::new(InMemoryChatState::default()),
        }
    }

    fn alloc_chat_id(&self) -> i64 {
        self.next_chat_id.fetch_add(1, Ordering::SeqCst)
    }
}

struct InMemoryChatRepository {
    store: Arc<InMemoryChatStore>,
}

impl InMemoryChatRepository {
    fn new(store: Arc<InMemoryChatStore>) -> Self {
        Self { store }
    }
}

struct InMemoryChatParticipantRepository {
    store: Arc<InMemoryChatStore>,
}

impl InMemoryChatParticipantRepository {
    fn new(store: Arc<InMemoryChatStore>) -> Self {
        Self { store }
    }
}

#[derive(Default)]
struct InMemoryChannelState {
    channels: HashMap<i64, crate::repository::chat_channel_entities::ChannelEntity>,
    participants:
        HashMap<(i64, i64), crate::repository::chat_channel_entities::ChannelParticipantEntity>,
    join_requests: HashMap<(i64, i64), crate::repository::chat_channel_entities::JoinRequestEntity>,
    topics: HashMap<i64, crate::repository::chat_channel_entities::ForumTopicEntity>,
}

struct InMemoryChannelStore {
    next_channel_id: AtomicI64,
    next_topic_id: AtomicI64,
    state: RwLock<InMemoryChannelState>,
}

impl InMemoryChannelStore {
    fn new() -> Self {
        Self {
            next_channel_id: AtomicI64::new(1),
            next_topic_id: AtomicI64::new(1),
            state: RwLock::new(InMemoryChannelState::default()),
        }
    }

    fn alloc_channel_id(&self) -> i64 {
        self.next_channel_id.fetch_add(1, Ordering::SeqCst)
    }

    fn alloc_topic_id(&self) -> i64 {
        self.next_topic_id.fetch_add(1, Ordering::SeqCst)
    }
}

struct InMemoryChannelRepository {
    store: Arc<InMemoryChannelStore>,
}

impl InMemoryChannelRepository {
    fn new(store: Arc<InMemoryChannelStore>) -> Self {
        Self { store }
    }
}

struct InMemoryChannelParticipantRepository {
    store: Arc<InMemoryChannelStore>,
}

impl InMemoryChannelParticipantRepository {
    fn new(store: Arc<InMemoryChannelStore>) -> Self {
        Self { store }
    }
}

struct InMemoryForumTopicRepository {
    store: Arc<InMemoryChannelStore>,
}

impl InMemoryForumTopicRepository {
    fn new(store: Arc<InMemoryChannelStore>) -> Self {
        Self { store }
    }
}

struct InMemoryJoinRequestRepository {
    store: Arc<InMemoryChannelStore>,
}

impl InMemoryJoinRequestRepository {
    fn new(store: Arc<InMemoryChannelStore>) -> Self {
        Self { store }
    }
}

fn paginate_vec<T: Clone>(
    mut items: Vec<T>,
    pagination: crate::repository::traits::Pagination,
) -> crate::repository::traits::PagedResult<T> {
    let total = items.len() as i64;
    let page = if pagination.page == 0 {
        1
    } else {
        pagination.page
    };
    let page_size = if pagination.page_size == 0 {
        20
    } else {
        pagination.page_size
    };

    let start = ((page - 1) * page_size) as usize;
    if start >= items.len() {
        items.clear();
    } else {
        items = items
            .into_iter()
            .skip(start)
            .take(page_size as usize)
            .collect();
    }

    crate::repository::traits::PagedResult {
        items,
        total,
        page,
        page_size,
    }
}

fn normalize_public_username(username: &str) -> String {
    username.trim().to_ascii_lowercase()
}

fn is_blocked_public_username(username: &str) -> bool {
    const BLOCKED_USERNAMES: &[&str] = &[
        "admin",
        "administrator",
        "support",
        "system",
        "root",
        "api",
        "official",
        "security",
        "help",
    ];

    let normalized = normalize_public_username(username);
    BLOCKED_USERNAMES
        .iter()
        .any(|blocked| *blocked == normalized)
}

#[async_trait::async_trait]
impl crate::repository::chat_channel_traits::ChatRepository for InMemoryChatRepository {
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<
        Option<crate::repository::chat_channel_entities::ChatEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        Ok(state
            .chats
            .get(&id)
            .filter(|chat| chat.deleted_at.is_none())
            .cloned())
    }

    async fn create(
        &self,
        chat: crate::repository::chat_channel_entities::NewChatEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ChatEntity,
        crate::repository::RepositoryError,
    > {
        let id = self.store.alloc_chat_id();
        let now = chrono::Utc::now();

        let entity = crate::repository::chat_channel_entities::ChatEntity {
            id,
            title: chat.title,
            chat_type: chat.chat_type,
            photo_id: None,
            about: chat.about,
            creator_id: chat.creator_id,
            participant_count: 0,
            max_participants: chat.max_participants,
            admin_rights_default: 0,
            banned_rights_default: 0,
            pts: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };

        let mut state = self.store.state.write().await;
        state.chats.insert(id, entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: i64,
        update: crate::repository::chat_channel_entities::UpdateChatEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ChatEntity,
        crate::repository::RepositoryError,
    > {
        let mut state = self.store.state.write().await;
        let chat = state.chats.get_mut(&id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("chat {} not found", id))
        })?;

        if chat.deleted_at.is_some() {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "chat {} not found",
                id
            )));
        }

        if let Some(title) = update.title {
            chat.title = title;
        }
        if let Some(photo_id) = update.photo_id {
            chat.photo_id = Some(photo_id);
        }
        if let Some(about) = update.about {
            chat.about = Some(about);
        }
        if let Some(admin_rights_default) = update.admin_rights_default {
            chat.admin_rights_default = admin_rights_default;
        }
        if let Some(banned_rights_default) = update.banned_rights_default {
            chat.banned_rights_default = banned_rights_default;
        }

        chat.updated_at = chrono::Utc::now();
        Ok(chat.clone())
    }

    async fn soft_delete(&self, id: i64) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let chat = state.chats.get_mut(&id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("chat {} not found", id))
        })?;
        chat.deleted_at = Some(chrono::Utc::now());
        chat.updated_at = chrono::Utc::now();
        Ok(())
    }

    async fn list_by_user(
        &self,
        user_id: i64,
    ) -> Result<
        Vec<crate::repository::chat_channel_entities::ChatEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let mut chats = Vec::new();
        for ((chat_id, uid), _) in state.participants.iter() {
            if *uid == user_id {
                if let Some(chat) = state.chats.get(chat_id) {
                    if chat.deleted_at.is_none() {
                        chats.push(chat.clone());
                    }
                }
            }
        }
        Ok(chats)
    }

    async fn search(
        &self,
        query: &str,
        filter: crate::repository::chat_channel_traits::ChatFilter,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::ChatEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let query_norm = query.trim().to_ascii_lowercase();
        let mut items: Vec<_> = state
            .chats
            .values()
            .filter(|chat| chat.deleted_at.is_none())
            .filter(|chat| match filter.chat_type {
                Some(chat_type) => chat.chat_type == chat_type,
                None => true,
            })
            .filter(|chat| match filter.creator_id {
                Some(creator_id) => chat.creator_id == creator_id,
                None => true,
            })
            .filter(|chat| {
                if query_norm.is_empty() {
                    return true;
                }
                let title = chat.title.to_ascii_lowercase();
                let about = chat
                    .about
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                title.contains(&query_norm) || about.contains(&query_norm)
            })
            .cloned()
            .collect();

        items.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        });

        Ok(paginate_vec(items, pagination))
    }

    async fn increment_pts(&self, chat_id: i64) -> Result<i64, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let chat = state.chats.get_mut(&chat_id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("chat {} not found", chat_id))
        })?;
        chat.pts += 1;
        chat.updated_at = chrono::Utc::now();
        Ok(chat.pts)
    }

    async fn update_participant_count(
        &self,
        chat_id: i64,
        delta: i32,
    ) -> Result<i32, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let chat = state.chats.get_mut(&chat_id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("chat {} not found", chat_id))
        })?;

        let new_count = chat.participant_count.saturating_add(delta).max(0);
        chat.participant_count = new_count;
        chat.updated_at = chrono::Utc::now();
        Ok(new_count)
    }
}

#[async_trait::async_trait]
impl crate::repository::chat_channel_traits::ChatParticipantRepository
    for InMemoryChatParticipantRepository
{
    async fn add(
        &self,
        participant: crate::repository::chat_channel_entities::NewChatParticipantEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ChatParticipantEntity,
        crate::repository::RepositoryError,
    > {
        let mut state = self.store.state.write().await;

        let chat = state.chats.get(&participant.chat_id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!(
                "chat {} not found",
                participant.chat_id
            ))
        })?;
        if chat.deleted_at.is_some() {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "chat {} not found",
                participant.chat_id
            )));
        }

        let key = (participant.chat_id, participant.user_id);
        if state.participants.contains_key(&key) {
            return Err(crate::repository::RepositoryError::AlreadyExists(format!(
                "chat participant ({}, {}) exists",
                participant.chat_id, participant.user_id
            )));
        }

        let entity = crate::repository::chat_channel_entities::ChatParticipantEntity {
            chat_id: participant.chat_id,
            user_id: participant.user_id,
            role: participant.role,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: participant.inviter_id,
            joined_at: chrono::Utc::now(),
        };
        state.participants.insert(key, entity.clone());
        Ok(entity)
    }

    async fn remove(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        state.participants.remove(&(chat_id, user_id));
        Ok(())
    }

    async fn get(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<
        Option<crate::repository::chat_channel_entities::ChatParticipantEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        Ok(state.participants.get(&(chat_id, user_id)).cloned())
    }

    async fn list_by_chat(
        &self,
        chat_id: i64,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::ChatParticipantEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let items: Vec<_> = state
            .participants
            .values()
            .filter(|participant| participant.chat_id == chat_id)
            .cloned()
            .collect();

        Ok(paginate_vec(items, pagination))
    }

    async fn count(&self, chat_id: i64) -> Result<i64, crate::repository::RepositoryError> {
        let state = self.store.state.read().await;
        let count = state
            .participants
            .values()
            .filter(|participant| participant.chat_id == chat_id)
            .count() as i64;
        Ok(count)
    }

    async fn update_role(
        &self,
        chat_id: i64,
        user_id: i64,
        role: crate::repository::chat_channel_entities::ParticipantRole,
        admin_rights: i64,
    ) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let participant = state
            .participants
            .get_mut(&(chat_id, user_id))
            .ok_or_else(|| {
                crate::repository::RepositoryError::NotFound(format!(
                    "chat participant ({}, {}) not found",
                    chat_id, user_id
                ))
            })?;
        participant.role = role;
        participant.admin_rights = admin_rights;
        Ok(())
    }

    async fn is_member(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<bool, crate::repository::RepositoryError> {
        let state = self.store.state.read().await;
        Ok(state.participants.contains_key(&(chat_id, user_id)))
    }
}

#[async_trait::async_trait]
impl crate::repository::chat_channel_traits::ChannelRepository for InMemoryChannelRepository {
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<
        Option<crate::repository::chat_channel_entities::ChannelEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        Ok(state
            .channels
            .get(&id)
            .filter(|channel| channel.deleted_at.is_none())
            .cloned())
    }

    async fn list_by_ids(
        &self,
        ids: &[i64],
    ) -> Result<
        Vec<crate::repository::chat_channel_entities::ChannelEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let mut seen_ids = std::collections::HashSet::new();
        let mut items = Vec::new();
        for id in ids {
            if !seen_ids.insert(*id) {
                continue;
            }
            if let Some(channel) = state.channels.get(id) {
                if channel.deleted_at.is_none() {
                    items.push(channel.clone());
                }
            }
        }
        Ok(items)
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<
        Option<crate::repository::chat_channel_entities::ChannelEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let channel = state
            .channels
            .values()
            .find(|channel| {
                channel.deleted_at.is_none()
                    && channel
                        .username
                        .as_ref()
                        .map(|value| value.eq_ignore_ascii_case(username))
                        .unwrap_or(false)
            })
            .cloned();
        Ok(channel)
    }

    async fn create(
        &self,
        channel: crate::repository::chat_channel_entities::NewChannelEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ChannelEntity,
        crate::repository::RepositoryError,
    > {
        if let Some(username) = channel.username.as_ref() {
            if is_blocked_public_username(username) {
                return Err(crate::repository::RepositoryError::Validation(format!(
                    "channel username '{}' is blocked",
                    username
                )));
            }

            if self.username_exists(username).await? {
                return Err(crate::repository::RepositoryError::AlreadyExists(format!(
                    "channel username '{}' already exists",
                    username
                )));
            }
        }

        let id = self.store.alloc_channel_id();
        let now = chrono::Utc::now();

        let entity = crate::repository::chat_channel_entities::ChannelEntity {
            id,
            title: channel.title,
            channel_type: channel.channel_type,
            username: channel.username,
            photo_id: None,
            about: channel.about,
            creator_id: channel.creator_id,
            participant_count: 0,
            pts: 0,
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
        };

        let mut state = self.store.state.write().await;
        state.channels.insert(id, entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: i64,
        update: crate::repository::chat_channel_entities::UpdateChannelEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ChannelEntity,
        crate::repository::RepositoryError,
    > {
        let mut state = self.store.state.write().await;

        if let Some(ref username) = update.username {
            if is_blocked_public_username(username) {
                return Err(crate::repository::RepositoryError::Validation(format!(
                    "channel username '{}' is blocked",
                    username
                )));
            }

            let conflict = state.channels.values().any(|other| {
                other.id != id
                    && other.deleted_at.is_none()
                    && other
                        .username
                        .as_ref()
                        .map(|value| value.eq_ignore_ascii_case(username))
                        .unwrap_or(false)
            });
            if conflict {
                return Err(crate::repository::RepositoryError::AlreadyExists(format!(
                    "channel username '{}' already exists",
                    username
                )));
            }
        }

        let channel = state.channels.get_mut(&id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("channel {} not found", id))
        })?;

        if channel.deleted_at.is_some() {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                id
            )));
        }

        if let Some(title) = update.title {
            channel.title = title;
        }
        if let Some(username) = update.username {
            channel.username = Some(username);
        }
        if let Some(photo_id) = update.photo_id {
            channel.photo_id = Some(photo_id);
        }
        if let Some(about) = update.about {
            channel.about = Some(about);
        }
        if let Some(value) = update.slowmode_seconds {
            channel.slowmode_seconds = value;
        }
        if let Some(value) = update.forum_enabled {
            channel.forum_enabled = value;
        }
        if let Some(value) = update.antispam_enabled {
            channel.antispam_enabled = value;
        }
        if let Some(value) = update.join_request_required {
            channel.join_request_required = value;
        }
        if let Some(value) = update.admin_rights_default {
            channel.admin_rights_default = value;
        }
        if let Some(value) = update.banned_rights_default {
            channel.banned_rights_default = value;
        }

        channel.updated_at = chrono::Utc::now();
        Ok(channel.clone())
    }

    async fn soft_delete(&self, id: i64) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let channel = state.channels.get_mut(&id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("channel {} not found", id))
        })?;
        channel.deleted_at = Some(chrono::Utc::now());
        channel.updated_at = chrono::Utc::now();
        Ok(())
    }

    async fn username_exists(
        &self,
        username: &str,
    ) -> Result<bool, crate::repository::RepositoryError> {
        if is_blocked_public_username(username) {
            return Ok(true);
        }

        let state = self.store.state.read().await;
        Ok(state.channels.values().any(|channel| {
            channel.deleted_at.is_none()
                && channel
                    .username
                    .as_ref()
                    .map(|value| value.eq_ignore_ascii_case(username))
                    .unwrap_or(false)
        }))
    }

    async fn increment_pts(
        &self,
        channel_id: i64,
    ) -> Result<i64, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let channel = state.channels.get_mut(&channel_id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                channel_id
            ))
        })?;
        channel.pts += 1;
        channel.updated_at = chrono::Utc::now();
        Ok(channel.pts)
    }

    async fn update_participant_count(
        &self,
        channel_id: i64,
        delta: i32,
    ) -> Result<i32, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let channel = state.channels.get_mut(&channel_id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                channel_id
            ))
        })?;

        let new_count = channel.participant_count.saturating_add(delta).max(0);
        channel.participant_count = new_count;
        channel.updated_at = chrono::Utc::now();
        Ok(new_count)
    }

    async fn search(
        &self,
        query: &str,
        filter: crate::repository::chat_channel_traits::ChannelFilter,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::ChannelEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let query = query.to_lowercase();

        let items: Vec<_> = state
            .channels
            .values()
            .filter(|channel| channel.deleted_at.is_none())
            .filter(|channel| {
                query.is_empty()
                    || channel.title.to_lowercase().contains(&query)
                    || channel
                        .about
                        .as_ref()
                        .map(|about| about.to_lowercase().contains(&query))
                        .unwrap_or(false)
            })
            .filter(|channel| {
                filter
                    .channel_type
                    .map(|value| value == channel.channel_type)
                    .unwrap_or(true)
            })
            .filter(|channel| {
                filter
                    .creator_id
                    .map(|value| value == channel.creator_id)
                    .unwrap_or(true)
            })
            .filter(|channel| {
                filter
                    .forum_enabled
                    .map(|value| value == channel.forum_enabled)
                    .unwrap_or(true)
            })
            .filter(|channel| {
                filter
                    .username
                    .as_ref()
                    .map(|username| {
                        channel
                            .username
                            .as_ref()
                            .map(|value| value.eq_ignore_ascii_case(username))
                            .unwrap_or(false)
                    })
                    .unwrap_or(true)
            })
            .cloned()
            .collect();

        Ok(paginate_vec(items, pagination))
    }
}

#[async_trait::async_trait]
impl crate::repository::chat_channel_traits::ChannelParticipantRepository
    for InMemoryChannelParticipantRepository
{
    async fn add(
        &self,
        participant: crate::repository::chat_channel_entities::NewChannelParticipantEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ChannelParticipantEntity,
        crate::repository::RepositoryError,
    > {
        let mut state = self.store.state.write().await;

        let channel = state.channels.get(&participant.channel_id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                participant.channel_id
            ))
        })?;
        if channel.deleted_at.is_some() {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                participant.channel_id
            )));
        }

        let key = (participant.channel_id, participant.user_id);
        if state.participants.contains_key(&key) {
            return Err(crate::repository::RepositoryError::AlreadyExists(format!(
                "channel participant ({}, {}) exists",
                participant.channel_id, participant.user_id
            )));
        }

        let entity = crate::repository::chat_channel_entities::ChannelParticipantEntity {
            channel_id: participant.channel_id,
            user_id: participant.user_id,
            role: participant.role,
            admin_rights: 0,
            banned_rights: 0,
            inviter_id: participant.inviter_id,
            joined_at: chrono::Utc::now(),
            banned_until: None,
        };
        state.participants.insert(key, entity.clone());
        Ok(entity)
    }

    async fn remove(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        state.participants.remove(&(channel_id, user_id));
        Ok(())
    }

    async fn get(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<
        Option<crate::repository::chat_channel_entities::ChannelParticipantEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        Ok(state.participants.get(&(channel_id, user_id)).cloned())
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::ChannelParticipantEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let items: Vec<_> = state
            .participants
            .values()
            .filter(|participant| participant.channel_id == channel_id)
            .cloned()
            .collect();
        Ok(paginate_vec(items, pagination))
    }

    async fn list_by_user(
        &self,
        user_id: i64,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::ChannelParticipantEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let items: Vec<_> = state
            .participants
            .values()
            .filter(|participant| {
                participant.user_id == user_id
                    && participant.role
                        != crate::repository::chat_channel_entities::ChannelParticipantRole::Banned
            })
            .cloned()
            .collect();
        Ok(paginate_vec(items, pagination))
    }

    async fn count(&self, channel_id: i64) -> Result<i64, crate::repository::RepositoryError> {
        let state = self.store.state.read().await;
        let count = state
            .participants
            .values()
            .filter(|participant| {
                participant.channel_id == channel_id
                    && participant.role
                        != crate::repository::chat_channel_entities::ChannelParticipantRole::Banned
            })
            .count() as i64;
        Ok(count)
    }

    async fn update_role(
        &self,
        channel_id: i64,
        user_id: i64,
        role: crate::repository::chat_channel_entities::ChannelParticipantRole,
        admin_rights: i64,
        banned_rights: i64,
    ) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let participant = state
            .participants
            .get_mut(&(channel_id, user_id))
            .ok_or_else(|| {
                crate::repository::RepositoryError::NotFound(format!(
                    "channel participant ({}, {}) not found",
                    channel_id, user_id
                ))
            })?;

        participant.role = role;
        participant.admin_rights = admin_rights;
        participant.banned_rights = banned_rights;
        if role != crate::repository::chat_channel_entities::ChannelParticipantRole::Banned {
            participant.banned_until = None;
        }

        Ok(())
    }

    async fn set_banned(
        &self,
        channel_id: i64,
        user_id: i64,
        banned_rights: i64,
        banned_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let key = (channel_id, user_id);

        if let Some(participant) = state.participants.get_mut(&key) {
            if banned_rights == 0 && banned_until.is_none() {
                participant.role =
                    crate::repository::chat_channel_entities::ChannelParticipantRole::Subscriber;
                participant.banned_rights = 0;
                participant.banned_until = None;
            } else {
                participant.role =
                    crate::repository::chat_channel_entities::ChannelParticipantRole::Banned;
                participant.banned_rights = banned_rights;
                participant.banned_until = banned_until;
            }
            return Ok(());
        }

        if banned_rights == 0 && banned_until.is_none() {
            return Ok(());
        }

        state.participants.insert(
            key,
            crate::repository::chat_channel_entities::ChannelParticipantEntity {
                channel_id,
                user_id,
                role: crate::repository::chat_channel_entities::ChannelParticipantRole::Banned,
                admin_rights: 0,
                banned_rights,
                inviter_id: None,
                joined_at: chrono::Utc::now(),
                banned_until,
            },
        );

        Ok(())
    }

    async fn is_member(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, crate::repository::RepositoryError> {
        let state = self.store.state.read().await;
        let is_member = state
            .participants
            .get(&(channel_id, user_id))
            .map(|participant| {
                participant.role
                    != crate::repository::chat_channel_entities::ChannelParticipantRole::Banned
            })
            .unwrap_or(false);
        Ok(is_member)
    }
}

#[async_trait::async_trait]
impl crate::repository::chat_channel_traits::ForumTopicRepository for InMemoryForumTopicRepository {
    async fn find_by_id(
        &self,
        id: i64,
    ) -> Result<
        Option<crate::repository::chat_channel_entities::ForumTopicEntity>,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        Ok(state.topics.get(&id).cloned())
    }

    async fn create(
        &self,
        topic: crate::repository::chat_channel_entities::NewForumTopicEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ForumTopicEntity,
        crate::repository::RepositoryError,
    > {
        let mut state = self.store.state.write().await;

        let Some(channel) = state.channels.get(&topic.channel_id) else {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                topic.channel_id
            )));
        };

        if channel.deleted_at.is_some() {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "channel {} not found",
                topic.channel_id
            )));
        }

        let id = self.store.alloc_topic_id();
        let now = chrono::Utc::now();

        let entity = crate::repository::chat_channel_entities::ForumTopicEntity {
            id,
            channel_id: topic.channel_id,
            title: topic.title,
            icon_color: topic.icon_color,
            icon_emoji_id: topic.icon_emoji_id,
            creator_id: topic.creator_id,
            pinned: false,
            closed: false,
            message_count: 0,
            last_message_id: None,
            created_at: now,
            updated_at: now,
        };

        state.topics.insert(id, entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: i64,
        update: crate::repository::chat_channel_entities::UpdateForumTopicEntity,
    ) -> Result<
        crate::repository::chat_channel_entities::ForumTopicEntity,
        crate::repository::RepositoryError,
    > {
        let mut state = self.store.state.write().await;

        let topic = state.topics.get_mut(&id).ok_or_else(|| {
            crate::repository::RepositoryError::NotFound(format!("forum topic {} not found", id))
        })?;

        if let Some(title) = update.title {
            topic.title = title;
        }
        if let Some(icon_color) = update.icon_color {
            topic.icon_color = Some(icon_color);
        }
        if let Some(icon_emoji_id) = update.icon_emoji_id {
            topic.icon_emoji_id = Some(icon_emoji_id);
        }
        if let Some(pinned) = update.pinned {
            topic.pinned = pinned;
        }
        if let Some(closed) = update.closed {
            topic.closed = closed;
        }

        topic.updated_at = chrono::Utc::now();
        Ok(topic.clone())
    }

    async fn delete(&self, id: i64) -> Result<(), crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let removed = state.topics.remove(&id);
        if removed.is_none() {
            return Err(crate::repository::RepositoryError::NotFound(format!(
                "forum topic {} not found",
                id
            )));
        }
        Ok(())
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::ForumTopicEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let mut items: Vec<_> = state
            .topics
            .values()
            .filter(|topic| topic.channel_id == channel_id)
            .cloned()
            .collect();
        items.sort_by_key(|left| left.id);
        Ok(paginate_vec(items, pagination))
    }

    async fn count(&self, channel_id: i64) -> Result<i64, crate::repository::RepositoryError> {
        let state = self.store.state.read().await;
        Ok(state
            .topics
            .values()
            .filter(|topic| topic.channel_id == channel_id)
            .count() as i64)
    }
}

#[async_trait::async_trait]
impl crate::repository::chat_channel_traits::JoinRequestRepository
    for InMemoryJoinRequestRepository
{
    async fn add(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let key = (channel_id, user_id);
        if state.join_requests.contains_key(&key) {
            return Ok(false);
        }
        state.join_requests.insert(
            key,
            crate::repository::chat_channel_entities::JoinRequestEntity {
                channel_id,
                user_id,
                requested_at: chrono::Utc::now(),
            },
        );
        Ok(true)
    }

    async fn remove(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        Ok(state.join_requests.remove(&(channel_id, user_id)).is_some())
    }

    async fn list_by_channel(
        &self,
        channel_id: i64,
        pagination: crate::repository::traits::Pagination,
    ) -> Result<
        crate::repository::traits::PagedResult<
            crate::repository::chat_channel_entities::JoinRequestEntity,
        >,
        crate::repository::RepositoryError,
    > {
        let state = self.store.state.read().await;
        let mut rows: Vec<_> = state
            .join_requests
            .values()
            .filter(|request| request.channel_id == channel_id)
            .cloned()
            .collect();
        rows.sort_by(|left, right| {
            left.requested_at
                .cmp(&right.requested_at)
                .then(left.user_id.cmp(&right.user_id))
        });
        Ok(paginate_vec(rows, pagination))
    }

    async fn take_all(
        &self,
        channel_id: i64,
    ) -> Result<Vec<i64>, crate::repository::RepositoryError> {
        let mut state = self.store.state.write().await;
        let mut rows: Vec<(i64, chrono::DateTime<chrono::Utc>)> = state
            .join_requests
            .iter()
            .filter_map(|((cid, uid), req)| {
                if *cid == channel_id {
                    Some((*uid, req.requested_at))
                } else {
                    None
                }
            })
            .collect();

        rows.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));

        state.join_requests.retain(|(cid, _), _| *cid != channel_id);

        Ok(rows.into_iter().map(|(uid, _)| uid).collect())
    }

    async fn exists(
        &self,
        channel_id: i64,
        user_id: i64,
    ) -> Result<bool, crate::repository::RepositoryError> {
        let state = self.store.state.read().await;
        Ok(state.join_requests.contains_key(&(channel_id, user_id)))
    }
}

/// Comprehensive statistics for the integrated messaging service
#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegratedServiceStats {
    /// Protocol server statistics
    pub protocol_server: ProtocolServerStats,

    /// Message router statistics
    pub message_router: crate::messaging::message_router::DeliveryStats,

    /// Message ordering statistics
    pub ordering_stats: crate::messaging::ordering_deduplication::OrderingStats,

    /// Security statistics
    pub security_stats: crate::security::SecurityMemoryStats,

    /// Performance metrics
    pub performance_metrics: crate::messaging::performance::DeliveryMetrics,
}

/// Protocol server specific statistics
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProtocolServerStats {
    /// Number of online devices
    pub online_devices: usize,

    /// Number of online users
    pub online_users: usize,

    /// Whether the protocol server is running
    pub is_running: bool,
}

/// Enhanced WebSocket route that uses the integrated messaging service
///
/// This route replaces the existing WebSocket route and provides full integration
/// with im-protocol and all messaging components.
///
/// # Arguments
/// * `req` - HTTP request
/// * `stream` - WebSocket payload stream
/// * `messaging_service` - Integrated messaging service
/// * `authenticated_user` - Authenticated user from middleware
///
/// # Returns
/// * `Ok(HttpResponse)` - WebSocket upgrade response
/// * `Err(Error)` - Connection error
///
/// # Requirements
/// Validates: Requirements 1.2, 1.5
#[get("/ws/integrated")]
pub async fn integrated_websocket_route(
    req: HttpRequest,
    stream: web::Payload,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    // Note: In a real implementation, you would extract the authenticated user from middleware
    // authenticated_user: AuthenticatedUser,
) -> Result<HttpResponse, Error> {
    info!("New integrated WebSocket connection request");

    // Extract remote address
    let remote_addr = req
        .connection_info()
        .realip_remote_addr()
        .map(|s| s.to_string());

    // For now, we'll skip authentication check since we don't have the middleware setup
    // In a real implementation, you would check permissions here:
    // let permitted = messaging_service.message_auth_service
    //     .can_connect_websocket(authenticated_user.id).await;
    // if !permitted {
    //     return Ok(HttpResponse::Forbidden().json("Permission denied"));
    // }

    // Create integrated WebSocket handler
    let handler = messaging_service.create_websocket_handler(remote_addr);

    // Start WebSocket connection
    match ws::start(handler, &req, stream) {
        Ok(response) => {
            info!("Integrated WebSocket connection established");
            Ok(response)
        }
        Err(e) => {
            error!("Failed to establish integrated WebSocket connection: {}", e);
            Err(e)
        }
    }
}

/// Health check endpoint for the integrated messaging service
#[get("/health/messaging")]
pub async fn messaging_health_check(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
) -> Result<HttpResponse, Error> {
    let (protocol_running, connections, queued) = messaging_service.get_health_status().await;

    let health_status = serde_json::json!({
        "status": if protocol_running { "healthy" } else { "unhealthy" },
        "protocol_server_running": protocol_running,
        "total_connections": connections,
        "queued_messages": queued,
        "timestamp": chrono::Utc::now().to_rfc3339()
    });

    if protocol_running {
        Ok(HttpResponse::Ok().json(health_status))
    } else {
        Ok(HttpResponse::ServiceUnavailable().json(health_status))
    }
}

/// Statistics endpoint for the integrated messaging service
#[get("/stats/messaging")]
pub async fn messaging_stats(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
) -> Result<HttpResponse, Error> {
    let stats = messaging_service.get_service_stats().await;
    Ok(HttpResponse::Ok().json(stats))
}

#[derive(Debug, serde::Deserialize)]
pub struct DiscoverChannelsQuery {
    pub q: Option<String>,
    pub channel_type: Option<String>,
    pub username: Option<String>,
    pub creator_id: Option<i64>,
    pub forum_enabled: Option<bool>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[derive(Debug, serde::Deserialize)]
pub struct RecommendChannelsQuery {
    pub user_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[derive(Debug, serde::Deserialize)]
pub struct MatchmakingCreateBody {
    pub title: String,
    pub game: String,
    pub mode: Option<String>,
    pub rank: Option<String>,
    pub start_time: Option<chrono::DateTime<chrono::Utc>>,
    pub total_seats: i32,
    pub chat_id: i64,
    pub creator_id: i64,
    pub template_id: Option<i64>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, serde::Deserialize)]
pub struct MatchmakingJoinBody {
    pub user_id: i64,
}

#[derive(Debug, serde::Deserialize)]
pub struct MatchmakingSearchQuery {
    pub game: Option<String>,
    pub mode: Option<String>,
    pub status: Option<String>,
    pub sort: Option<String>,
    pub creator_id: Option<i64>,
    pub start_time_after: Option<chrono::DateTime<chrono::Utc>>,
    pub start_time_before: Option<chrono::DateTime<chrono::Utc>>,
    pub has_open_seats: Option<bool>,
    pub preferred_creator_ids: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[derive(Debug, serde::Deserialize)]
pub struct FeedUserActionBody {
    pub user_id: i64,
}

#[derive(Debug, serde::Deserialize)]
pub struct FeedShareBody {
    pub user_id: i64,
    pub target: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct FeedInteractionQuery {
    pub user_id: Option<i64>,
}

#[derive(Debug, serde::Deserialize)]
pub struct FeedBindMessageBody {
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
}

#[derive(Debug, serde::Serialize)]
pub struct FeedMessageRefState {
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
}

#[derive(Debug, serde::Serialize)]
pub struct FeedPostInteractionState {
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub favorited: bool,
    pub favorite_count: i64,
    pub share_count: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct FeedShareResult {
    pub share_id: i64,
    pub channel_id: i64,
    pub message_id: i64,
    pub feed_id: String,
    pub source_channel_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub user_id: i64,
    pub target: Option<String>,
    pub favorited: bool,
    pub favorite_count: i64,
    pub share_count: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct FeedAuthorFollowState {
    pub author_id: i64,
    pub followed: bool,
    pub follower_count: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct ChannelListResponse {
    pub items: Vec<ChannelEntity>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, serde::Serialize)]
pub struct MatchmakingListResponse {
    pub items: Vec<MatchmakingEntity>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}

impl From<PagedResult<MatchmakingEntity>> for MatchmakingListResponse {
    fn from(result: PagedResult<MatchmakingEntity>) -> Self {
        Self {
            items: result.items,
            total: result.total,
            page: result.page,
            page_size: result.page_size,
        }
    }
}

impl From<PagedResult<ChannelEntity>> for ChannelListResponse {
    fn from(result: PagedResult<ChannelEntity>) -> Self {
        Self {
            items: result.items,
            total: result.total,
            page: result.page,
            page_size: result.page_size,
        }
    }
}

fn parse_channel_type(channel_type: Option<&str>) -> Result<Option<ChannelType>, String> {
    let Some(raw) = channel_type else {
        return Ok(None);
    };

    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "broadcast" => Ok(Some(ChannelType::Broadcast)),
        "megagroup" => Ok(Some(ChannelType::Megagroup)),
        _ => Err(format!("invalid channel_type: {}", raw)),
    }
}

fn normalize_pagination(page: Option<u32>, page_size: Option<u32>) -> Pagination {
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(20).clamp(1, 100);
    Pagination { page, page_size }
}

fn parse_matchmaking_status(status: Option<&str>) -> Result<Option<MatchmakingStatus>, String> {
    let Some(raw) = status else {
        return Ok(None);
    };

    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "waiting" => Ok(Some(MatchmakingStatus::Waiting)),
        "in_progress" => Ok(Some(MatchmakingStatus::InProgress)),
        "finished" => Ok(Some(MatchmakingStatus::Finished)),
        "cancelled" => Ok(Some(MatchmakingStatus::Cancelled)),
        _ => Err(format!("invalid matchmaking status: {}", raw)),
    }
}

fn map_matchmaking_error(err: MatchmakingError) -> HttpResponse {
    match err {
        MatchmakingError::Validation(message) => {
            HttpResponse::BadRequest().json(serde_json::json!({
                "error": message,
            }))
        }
        MatchmakingError::PermissionDenied(message) => {
            HttpResponse::Forbidden().json(serde_json::json!({
                "error": message,
            }))
        }
        MatchmakingError::NotFound(id) => HttpResponse::NotFound().json(serde_json::json!({
            "error": format!("matchmaking {} not found", id),
        })),
        MatchmakingError::Full { filled, total } => {
            HttpResponse::Conflict().json(serde_json::json!({
                "error": "matchmaking is full",
                "filled": filled,
                "total": total,
            }))
        }
        MatchmakingError::InvalidTransition { from, to } => {
            HttpResponse::Conflict().json(serde_json::json!({
                "error": format!("invalid state transition: {} -> {}", from, to),
            }))
        }
        MatchmakingError::Repository(message) => {
            error!("matchmaking repository error: {}", message);
            HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "matchmaking storage error",
            }))
        }
    }
}

/// Feed favorite API.
#[post("/feed/posts/{channel_id}/{message_id}/favorite")]
pub async fn feed_favorite_post(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<(i64, i64)>,
    body: web::Json<FeedUserActionBody>,
) -> Result<HttpResponse, Error> {
    let (channel_id, message_id) = path.into_inner();
    match messaging_service
        .set_feed_post_favorite(body.user_id, channel_id, message_id, true)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed message reference bind API.
#[post("/feed/messages/bind")]
pub async fn feed_bind_message_ref(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    body: web::Json<FeedBindMessageBody>,
) -> Result<HttpResponse, Error> {
    match messaging_service
        .bind_feed_message_ref(
            body.channel_id,
            body.message_id,
            body.feed_id.clone(),
            body.source_channel_id,
            body.source_message_id,
        )
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed message reference query API.
#[get("/feed/messages/{channel_id}/{message_id}/reference")]
pub async fn feed_get_message_ref(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<(i64, i64)>,
) -> Result<HttpResponse, Error> {
    let (channel_id, message_id) = path.into_inner();
    match messaging_service
        .get_feed_message_ref(channel_id, message_id)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed unfavorite API.
#[post("/feed/posts/{channel_id}/{message_id}/unfavorite")]
pub async fn feed_unfavorite_post(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<(i64, i64)>,
    body: web::Json<FeedUserActionBody>,
) -> Result<HttpResponse, Error> {
    let (channel_id, message_id) = path.into_inner();
    match messaging_service
        .set_feed_post_favorite(body.user_id, channel_id, message_id, false)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed share API.
#[post("/feed/posts/{channel_id}/{message_id}/share")]
pub async fn feed_share_post(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<(i64, i64)>,
    body: web::Json<FeedShareBody>,
) -> Result<HttpResponse, Error> {
    let (channel_id, message_id) = path.into_inner();
    match messaging_service
        .share_feed_post(body.user_id, channel_id, message_id, body.target.clone())
        .await
    {
        Ok(result) => Ok(HttpResponse::Ok().json(result)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed post interaction state API.
#[get("/feed/posts/{channel_id}/{message_id}/interaction")]
pub async fn feed_post_interaction(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<(i64, i64)>,
    query: web::Query<FeedInteractionQuery>,
) -> Result<HttpResponse, Error> {
    let (channel_id, message_id) = path.into_inner();
    match messaging_service
        .get_feed_post_interaction(channel_id, message_id, query.user_id)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed follow author API.
#[post("/feed/authors/{author_id}/follow")]
pub async fn feed_follow_author(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    body: web::Json<FeedUserActionBody>,
) -> Result<HttpResponse, Error> {
    let author_id = path.into_inner();
    match messaging_service
        .set_feed_author_follow(body.user_id, author_id, true)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed unfollow author API.
#[post("/feed/authors/{author_id}/unfollow")]
pub async fn feed_unfollow_author(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    body: web::Json<FeedUserActionBody>,
) -> Result<HttpResponse, Error> {
    let author_id = path.into_inner();
    match messaging_service
        .set_feed_author_follow(body.user_id, author_id, false)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Feed author follow state API.
#[get("/feed/authors/{author_id}/follow-state")]
pub async fn feed_author_follow_state(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    query: web::Query<FeedInteractionQuery>,
) -> Result<HttpResponse, Error> {
    let author_id = path.into_inner();
    match messaging_service
        .get_feed_author_follow_state(author_id, query.user_id)
        .await
    {
        Ok(state) => Ok(HttpResponse::Ok().json(state)),
        Err(message) => Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": message,
        }))),
    }
}

/// Channel discover API (MVP).
#[get("/channels/discover")]
pub async fn channel_discover(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    query: web::Query<DiscoverChannelsQuery>,
) -> Result<HttpResponse, Error> {
    let channel_type = match parse_channel_type(query.channel_type.as_deref()) {
        Ok(value) => value,
        Err(message) => {
            return Ok(HttpResponse::BadRequest().json(serde_json::json!({
                "error": message,
            })));
        }
    };

    let filter = ChannelFilter {
        channel_type,
        username: query.username.clone(),
        creator_id: query.creator_id,
        forum_enabled: query.forum_enabled,
    };

    let pagination = normalize_pagination(query.page, query.page_size);
    let q = query.q.as_deref().unwrap_or("");

    match messaging_service
        .discover_channels(q, filter, pagination)
        .await
    {
        Ok(result) => Ok(HttpResponse::Ok().json(ChannelListResponse::from(result))),
        Err(err) => {
            error!("channel discover failed: {}", err);
            Ok(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "channel discover failed",
            })))
        }
    }
}

/// Channel recommend API (MVP).
#[get("/channels/recommend")]
pub async fn channel_recommend(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    query: web::Query<RecommendChannelsQuery>,
) -> Result<HttpResponse, Error> {
    let pagination = normalize_pagination(query.page, query.page_size);

    match messaging_service
        .recommend_channels(query.user_id, pagination)
        .await
    {
        Ok(result) => Ok(HttpResponse::Ok().json(ChannelListResponse::from(result))),
        Err(err) => {
            error!("channel recommend failed: {}", err);
            Ok(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "channel recommend failed",
            })))
        }
    }
}

/// Matchmaking create API.
#[post("/matchmaking/create")]
pub async fn matchmaking_create(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    body: web::Json<MatchmakingCreateBody>,
) -> Result<HttpResponse, Error> {
    let request = CreateMatchmakingRequest {
        title: body.title.clone(),
        game: body.game.clone(),
        mode: body.mode.clone(),
        rank: body.rank.clone(),
        start_time: body.start_time,
        total_seats: body.total_seats,
        chat_id: body.chat_id,
        creator_id: body.creator_id,
        template_id: body.template_id,
        metadata: body.metadata.clone(),
    };

    match messaging_service.create_matchmaking(request).await {
        Ok(result) => Ok(HttpResponse::Ok().json(result)),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Matchmaking join API.
#[post("/matchmaking/{id}/join")]
pub async fn matchmaking_join(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    body: web::Json<MatchmakingJoinBody>,
) -> Result<HttpResponse, Error> {
    let id = path.into_inner();
    match messaging_service.join_matchmaking(id, body.user_id).await {
        Ok(result) => Ok(HttpResponse::Ok().json(result)),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Matchmaking leave API.
#[post("/matchmaking/{id}/leave")]
pub async fn matchmaking_leave(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    body: web::Json<MatchmakingJoinBody>,
) -> Result<HttpResponse, Error> {
    let id = path.into_inner();
    match messaging_service.leave_matchmaking(id, body.user_id).await {
        Ok(result) => Ok(HttpResponse::Ok().json(result)),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Matchmaking finish API.
#[post("/matchmaking/{id}/finish")]
pub async fn matchmaking_finish(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    body: web::Json<MatchmakingJoinBody>,
) -> Result<HttpResponse, Error> {
    let id = path.into_inner();
    match messaging_service.finish_matchmaking(id, body.user_id).await {
        Ok(result) => Ok(HttpResponse::Ok().json(result)),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Matchmaking cancel API.
#[post("/matchmaking/{id}/cancel")]
pub async fn matchmaking_cancel(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
    body: web::Json<MatchmakingJoinBody>,
) -> Result<HttpResponse, Error> {
    let id = path.into_inner();
    match messaging_service.cancel_matchmaking(id, body.user_id).await {
        Ok(result) => Ok(HttpResponse::Ok().json(result)),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Matchmaking detail API.
#[get("/matchmaking/{id}")]
pub async fn matchmaking_get(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    path: web::Path<i64>,
) -> Result<HttpResponse, Error> {
    let id = path.into_inner();
    match messaging_service.get_matchmaking(id).await {
        Ok(Some(entity)) => Ok(HttpResponse::Ok().json(entity)),
        Ok(None) => Ok(HttpResponse::NotFound().json(serde_json::json!({
            "error": format!("matchmaking {} not found", id),
        }))),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Matchmaking search API.
#[get("/matchmaking/search")]
pub async fn matchmaking_search(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    query: web::Query<MatchmakingSearchQuery>,
) -> Result<HttpResponse, Error> {
    let discovery_config = get_matchmaking_discovery_config();

    let status = match parse_matchmaking_status(query.status.as_deref()) {
        Ok(value) => value,
        Err(message) => {
            return Ok(HttpResponse::BadRequest().json(serde_json::json!({
                "error": message,
            })));
        }
    };
    let requested_sort = match parse_matchmaking_sort_query(query.sort.as_deref()) {
        Ok(value) => value,
        Err(message) => {
            return Ok(HttpResponse::BadRequest().json(serde_json::json!({
                "error": message,
            })));
        }
    };
    let preferred_creator_ids =
        match parse_preferred_creator_ids_query(query.preferred_creator_ids.as_deref()) {
            Ok(value) => value,
            Err(message) => {
                return Ok(HttpResponse::BadRequest().json(serde_json::json!({
                    "error": message,
                })));
            }
        };
    let effective_sort = resolve_search_sort(
        requested_sort,
        discovery_config.default_sort,
        discovery_config.recommend_enabled,
    );

    let filter = MatchmakingFilter {
        game: query.game.clone(),
        mode: query.mode.clone(),
        status: status.or(discovery_config.default_status),
        creator_id: query.creator_id,
        start_time_after: query.start_time_after,
        start_time_before: query.start_time_before,
        has_open_seats: query
            .has_open_seats
            .or(discovery_config.default_has_open_seats),
    };
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query
        .page_size
        .unwrap_or(discovery_config.default_page_size)
        .clamp(1, discovery_config.max_page_size.max(1));
    let pagination = Pagination { page, page_size };

    match messaging_service
        .search_matchmaking_with_sort(filter, pagination, effective_sort, preferred_creator_ids)
        .await
    {
        Ok(result) => Ok(HttpResponse::Ok().json(MatchmakingListResponse::from(result))),
        Err(err) => Ok(map_matchmaking_error(err)),
    }
}

/// Configures the integrated messaging routes
pub fn configure_integrated_messaging(cfg: &mut web::ServiceConfig) {
    cfg.service(integrated_websocket_route)
        .service(crate::messaging::wire2_keyset::wire2_keyset)
        .service(messaging_health_check)
        .service(messaging_stats)
        .service(feed_bind_message_ref)
        .service(feed_get_message_ref)
        .service(feed_favorite_post)
        .service(feed_unfavorite_post)
        .service(feed_share_post)
        .service(feed_post_interaction)
        .service(feed_follow_author)
        .service(feed_unfollow_author)
        .service(feed_author_follow_state)
        .service(channel_discover)
        .service(channel_recommend)
        .service(matchmaking_create)
        .service(matchmaking_join)
        .service(matchmaking_leave)
        .service(matchmaking_finish)
        .service(matchmaking_cancel)
        .service(matchmaking_get)
        .service(matchmaking_search);
}

// Test-only: std Mutex guards serialize env/fixture state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::billing::UpdateBillingQuotaRequest;
    use crate::i18n::I18n;
    use crate::messaging::update_state::UpdateStateManager;
    use crate::messaging::{
        connection_adapter::ConnectionAdapterConfig, message_router::MessageRouterConfig,
        permission_integrator::PermissionIntegratorConfig, protocol_server::ProtocolServerConfig,
        repository_manager::RepositoryManagerConfig,
    };
    use crate::middleware::{
        tenant_status, AuthenticatedUser, TenantContext, SYSTEM_ADMIN_TENANT_ID,
    };
    use crate::repository::chat_channel_traits::JoinRequestRepository;
    #[cfg(feature = "diesel-backend")]
    use crate::repository::{
        AuthSessionScope, AuthorizationPolicyScope, NewAuthRefreshSessionEntity,
    };
    use crate::updates::config::{UpdatesConfig, UpdatesStorageBackend};
    #[cfg(feature = "diesel-backend")]
    use actix_http::ws::{Frame as WsFrame, Message as WsMessage};
    use actix_web::{
        dev::Service,
        http::StatusCode,
        test::{self, TestRequest},
        web, App, HttpMessage,
    };
    use casbin::{CoreApi, MgmtApi};
    #[cfg(feature = "diesel-backend")]
    use diesel::connection::SimpleConnection;
    #[cfg(feature = "diesel-backend")]
    use futures_util::{SinkExt, StreamExt};
    use im_protocol::protocol::{ApiInvokeModeValue, ApiMethodId, ApiRequest};
    #[cfg(feature = "diesel-backend")]
    use im_protocol::{
        protocol::{AccountSetAuthorizationTtlRequest, AccountSetAuthorizationTtlResponse},
        server::{DeviceRecord, ServerStorage},
        wire2::{uk, ClientEndpoint, ClientEvent, SessionHandle},
    };
    use prost::Message;

    use serde_json::Value;
    use std::sync::Mutex;
    #[cfg(feature = "diesel-backend")]
    use tokio::time::{timeout, Duration};
    use uuid::Uuid;

    static ADMIN_REPORTS_ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Seal one public API request as a wire2 REQUEST record (test client side).
    #[cfg(feature = "diesel-backend")]
    fn encode_public_api_request(session: &SessionHandle, request: ApiRequest) -> Vec<u8> {
        let id = session.session.lock().next_request_id();
        let mut frames = session
            .seal(&uk::request_message(id, &request, 10_000))
            .expect("seal public API request");
        assert_eq!(frames.len(), 1);
        frames.remove(0)
    }

    /// Open the RESPONSE record of a public API call.
    #[cfg(feature = "diesel-backend")]
    fn decode_public_api_response(
        session: &SessionHandle,
        payload: &[u8],
    ) -> im_protocol::protocol::ApiResponse {
        let opened = session
            .open(payload)
            .expect("open public API response record");
        let message = opened
            .messages
            .into_iter()
            .next()
            .expect("one RESPONSE message");
        uk::decode_response(&message).expect("decode public API response")
    }

    /// Device Noise static key of the integrated WebSocket test client (TEST ONLY).
    #[cfg(feature = "diesel-backend")]
    const INTEGRATED_TEST_CLIENT_KEY: [u8; 32] = [0x7d; 32];

    /// Device id of [`INTEGRATED_TEST_CLIENT_KEY`] (tokens must name it: wire2 device binding).
    #[cfg(feature = "diesel-backend")]
    fn integrated_test_device_id() -> i64 {
        im_protocol::wire2::device_id_for_static_key(&im_protocol::wire2::keys::x25519_public(
            &INTEGRATED_TEST_CLIENT_KEY,
        ))
    }

    /// Noise XK handshake against the integrated WebSocket (server key pinned from the service's key manager)
    /// carrying `access_token` in msg3; waits for SESSION(AUTHENTICATED) (replaces the retired JSON text auth).
    #[cfg(feature = "diesel-backend")]
    async fn wire2_handshake_integrated<S, E>(
        service: &IntegratedMessagingService,
        socket: &mut S,
        access_token: &str,
    ) -> SessionHandle
    where
        S: futures_util::Sink<WsMessage> + futures_util::Stream<Item = Result<WsFrame, E>> + Unpin,
        S::Error: std::fmt::Debug,
        E: std::fmt::Debug,
    {
        let pinned = service
            .protocol_server()
            .message_server()
            .read()
            .await
            .key_manager()
            .pinned_key()
            .expect("active wire2 key");
        let config = im_protocol::wire2::ClientHandshakeConfig {
            server_key: pinned,
            app_ref: "app_test".into(),
            client_build: "backend-integration-tests".into(),
            transport: im_protocol::wire2::TransportKind::Wss,
            client_static_private: INTEGRATED_TEST_CLIENT_KEY,
            offer: Default::default(),
            rekey: Default::default(),
        };
        let auth = im_protocol::wire2::control::ClientAuth {
            access_token: access_token.to_string(),
            ..Default::default()
        };
        let (mut endpoint, init) = ClientEndpoint::connect(config, auth).expect("HS_INIT");
        socket
            .send(WsMessage::Binary(init.into()))
            .await
            .expect("HS_INIT should send");
        loop {
            let frame = timeout(Duration::from_secs(3), socket.next())
                .await
                .expect("handshake / SESSION frame in time")
                .expect("handshake frame")
                .expect("valid handshake frame");
            let WsFrame::Binary(bytes) = frame else {
                continue;
            };
            let (event, out) = endpoint.on_frame(&bytes).expect("wire2 frame accepted");
            for f in out {
                socket
                    .send(WsMessage::Binary(f.into()))
                    .await
                    .expect("HS_FINISH should send");
            }
            if let ClientEvent::Messages(messages) = event {
                for m in &messages {
                    if let Some((state, body)) = im_protocol::wire2::auth::decode_session_state(m) {
                        assert_eq!(
                            state,
                            im_protocol::wire2::control::session_state::AUTHENTICATED,
                            "msg3 token must authenticate: {:?}",
                            body.reason
                        );
                        return endpoint.session().expect("established");
                    }
                }
            }
        }
    }

    #[cfg(feature = "diesel-backend")]
    async fn call_authenticated_public_ttl_websocket(
        service: Arc<IntegratedMessagingService>,
        scope: &AuthSessionScope,
        access_token: String,
        authorization_ttl_days: i32,
        request_id: i64,
        backend_name: &'static str,
    ) -> im_protocol::protocol::ApiResponse {
        let app_service = Arc::clone(&service);
        let server = actix_test::start(move || {
            App::new()
                .app_data(web::Data::new(Arc::clone(&app_service)))
                .service(integrated_websocket_route)
        });
        let (_response, mut socket) = awc::Client::new()
            .ws(server.url("/ws/integrated"))
            .connect()
            .await
            .unwrap_or_else(|error| {
                panic!("{backend_name} public TTL WebSocket should connect: {error}")
            });
        let session = wire2_handshake_integrated(&service, &mut socket, &access_token).await;

        socket
            .send(WsMessage::Binary(
                encode_public_api_request(
                    &session,
                    ApiRequest {
                        request_id,
                        method: "account.setAuthorizationTTL".to_string(),
                        method_id: ApiMethodId::ApiAccountSetauthorizationttl as i32,
                        params: AccountSetAuthorizationTtlRequest {
                            authorization_ttl_days,
                        }
                        .encode_to_vec(),
                        request_time: 1_727_172_330,
                        timeout: 10,
                        app_id: scope.app_id,
                        invoke_mode: ApiInvokeModeValue::ApiInvokeModeDefault as i32,
                        invoke_layer: 0,
                        invoke_scope: None,
                    },
                )
                .into(),
            ))
            .await
            .unwrap_or_else(|error| {
                panic!("{backend_name} public TTL API request should send: {error}")
            });
        let response_frame = timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap_or_else(|_| panic!("{backend_name} public TTL API response should arrive"))
            .unwrap_or_else(|| panic!("{backend_name} public TTL stream should yield a response"))
            .unwrap_or_else(|error| {
                panic!("{backend_name} public TTL response should be valid: {error}")
            });
        let response = match response_frame {
            WsFrame::Binary(bytes) => decode_public_api_response(&session, &bytes),
            other => panic!("expected {backend_name} public TTL API response, got {other:?}"),
        };
        let _ = socket.send(WsMessage::Close(None)).await;
        drop(server);
        response
    }

    fn i18n_data() -> web::Data<I18n> {
        let locales_dir = format!("{}/locales", env!("CARGO_MANIFEST_DIR"));
        let i18n = I18n::new(&locales_dir).expect("i18n should load locale files");
        web::Data::new(i18n)
    }

    fn system_admin_ctx() -> TenantContext {
        TenantContext {
            tenant_id: Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid admin tenant id"),
            tenant_domain: "system".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: true,
        }
    }

    fn unique_app_id() -> i64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time should be after epoch");
        9_100_000_000_i64 + (now.as_nanos() % 1_000_000) as i64
    }

    #[cfg(feature = "diesel-backend")]
    fn ensure_protocol_message_schema(db_manager: &crate::repository::DatabaseManager) {
        use diesel::RunQueryDsl;

        let Some(pool) = db_manager.diesel_pool() else {
            return;
        };
        let mut conn = pool
            .get()
            .expect("protocol message schema init should get DB connection");

        #[cfg(feature = "diesel-backend")]
        {
            let statements = [
                r#"CREATE TABLE IF NOT EXISTS protocol_messages (
                    id UUID PRIMARY KEY,
                    app_id BIGINT NOT NULL DEFAULT 0,
                    sender_protocol_user_id BIGINT NOT NULL DEFAULT 0,
                    message_type VARCHAR(64) NOT NULL,
                    target_type VARCHAR(64) NOT NULL,
                    target_id VARCHAR(255),
                    content TEXT NOT NULL,
                    metadata JSONB,
                    protocol_message_id INTEGER,
                    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                )"#,
                r#"CREATE TABLE IF NOT EXISTS protocol_offline_messages (
                    id UUID PRIMARY KEY,
                    app_id BIGINT NOT NULL DEFAULT 0,
                    target_protocol_user_id BIGINT NOT NULL DEFAULT 0,
                    payload JSONB NOT NULL,
                    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                )"#,
                r#"CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_sender_protocol_user
                    ON protocol_messages(app_id, sender_protocol_user_id)"#,
                r#"ALTER TABLE protocol_messages
                    ADD COLUMN IF NOT EXISTS protocol_message_id INTEGER"#,
                r#"CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_protocol_message_id
                    ON protocol_messages(app_id, protocol_message_id)"#,
                r#"CREATE INDEX IF NOT EXISTS idx_protocol_messages_target
                    ON protocol_messages(target_type, target_id)"#,
                r#"CREATE INDEX IF NOT EXISTS idx_protocol_messages_created_at
                    ON protocol_messages(created_at DESC)"#,
                r#"CREATE INDEX IF NOT EXISTS idx_protocol_offline_messages_app_target_protocol_user
                    ON protocol_offline_messages(app_id, target_protocol_user_id)"#,
            ];
            for statement in statements {
                diesel::sql_query(statement)
                    .execute(&mut conn)
                    .expect("protocol message schema init should succeed for postgres");
            }
        }
    }

    async fn update_quota_via_admin_api(
        app_id: i64,
        body: UpdateBillingQuotaRequest,
    ) -> (StatusCode, Value) {
        let tenant_ctx = system_admin_ctx();
        let app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .wrap_fn(move |req, srv| {
                    req.extensions_mut().insert(tenant_ctx.clone());
                    srv.call(req)
                })
                .configure(crate::api::billing::configure),
        )
        .await;

        let req = TestRequest::put()
            .uri(&format!("/api/v1/admin/billing/quotas/{app_id}"))
            .set_json(body)
            .to_request();
        let resp = test::call_service(&app, req).await;
        let status = resp.status();
        let json: Value = test::read_body_json(resp).await;
        (status, json)
    }

    async fn allow_admin_updates_diagnostic_enforcer(
        user_id: i64,
        tenant_id: Uuid,
    ) -> Arc<RwLock<casbin::Enforcer>> {
        let model = casbin::DefaultModel::from_str(
            r#"
            [request_definition]
            r = sub, dom, obj, act

            [policy_definition]
            p = sub, dom, obj, act

            [policy_effect]
            e = some(where (p.eft == allow))

            [matchers]
            m = r.sub == p.sub && r.dom == p.dom && keyMatch2(r.obj, p.obj) && (r.act == p.act || p.act == "*")
        "#,
        )
        .await
        .expect("admin diagnostics permission model should build");

        let mut enforcer = casbin::Enforcer::new(model, casbin::MemoryAdapter::default())
            .await
            .expect("admin diagnostics enforcer should build");
        enforcer
            .add_policy(vec![
                user_id.to_string(),
                tenant_id.to_string(),
                "/api/v1/admin/protocol/updates".to_string(),
                "read".to_string(),
            ])
            .await
            .expect("admin diagnostics policy should be installed");

        Arc::new(RwLock::new(enforcer))
    }

    async fn admin_reports_enforcer(
        user_id: i64,
        tenant_id: Uuid,
        allow: bool,
    ) -> Arc<RwLock<casbin::Enforcer>> {
        let model = casbin::DefaultModel::from_str(
            r#"
            [request_definition]
            r = sub, dom, obj, act

            [policy_definition]
            p = sub, dom, obj, act

            [policy_effect]
            e = some(where (p.eft == allow))

            [matchers]
            m = r.sub == p.sub && r.dom == p.dom && keyMatch2(r.obj, p.obj) && r.act == p.act
        "#,
        )
        .await
        .expect("admin reports permission model should build");
        let mut enforcer = casbin::Enforcer::new(model, casbin::MemoryAdapter::default())
            .await
            .expect("admin reports enforcer should build");
        if allow {
            for (resource, action) in [
                ("/api/v1/admin/reports", "read"),
                ("/api/v1/admin/reports/:id/resolve", "write"),
                ("/api/v1/admin/reports/:id/reject", "write"),
            ] {
                enforcer
                    .add_policy(vec![
                        user_id.to_string(),
                        tenant_id.to_string(),
                        resource.to_string(),
                        action.to_string(),
                    ])
                    .await
                    .expect("admin reports policy should be installed");
            }
        }
        Arc::new(RwLock::new(enforcer))
    }

    #[cfg(feature = "diesel-backend")]
    fn initialize_postgres_admin_reports_schema(
        db_manager: &crate::repository::DatabaseManager,
        tenant_id: Uuid,
    ) {
        let pool = db_manager
            .diesel_pool()
            .expect("PostgreSQL database manager must expose a pool");
        let mut connection = pool
            .get()
            .expect("admin reports PostgreSQL test should get a connection");
        for migration in [
            include_str!("../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
            include_str!("../../migrations-im/2026-08-04-000025_create_authorization_policies/up.sql"),
            include_str!(
                "../../migrations-im/2026-08-06-000026_create_authorization_policy_event_outbox/up.sql"
            ),
            include_str!("../../migrations-im/2026-02-16-000006_create_moderation_reports/up.sql"),
            include_str!("../../migrations-im/2026-07-23-000001_scope_moderation_reports/up.sql"),
            include_str!(
                "../../migrations-im/2026-07-25-000001_create_moderation_report_outbox/up.sql"
            ),
        ] {
            connection
                .batch_execute(migration)
                .expect("admin reports PostgreSQL migration should apply");
        }
        connection
            .batch_execute(&format!(
                "CREATE TABLE IF NOT EXISTS public.tenants (id UUID PRIMARY KEY, name VARCHAR(100) NOT NULL, domain VARCHAR(100) UNIQUE NOT NULL, config JSONB NOT NULL DEFAULT '{{}}'::jsonb, status VARCHAR(20) NOT NULL DEFAULT 'active', created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW());\
                 CREATE TABLE IF NOT EXISTS tenant_app_id_mappings (tenant_id UUID NOT NULL, app_id BIGINT NOT NULL, label VARCHAR(128), created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), PRIMARY KEY (tenant_id, app_id));\
                 INSERT INTO tenants (id, name, domain, config, status) VALUES ('{tenant_id}'::uuid, 'PostgreSQL Moderation HTTP Tenant', 'postgres-moderation-http-{tenant_id}', '{{}}'::jsonb, 'active') ON CONFLICT (id) DO NOTHING;"
            ))
            .expect("admin reports PostgreSQL tenant schema should initialize");
    }

    #[cfg(feature = "diesel-backend")]
    async fn create_postgres_admin_reports_service(
        tenant_id: Uuid,
    ) -> Arc<IntegratedMessagingService> {
        let db_manager = crate::repository::DatabaseManager::from_env()
            .await
            .expect("create isolated PostgreSQL database manager");
        initialize_postgres_admin_reports_schema(&db_manager, tenant_id);

        let message_auth_enforcer = Arc::new(
            casbin::Enforcer::new(
                casbin::DefaultModel::from_str(
                    "[request_definition]\nr = sub, obj, act\n[policy_definition]\np = sub, obj, act\n[policy_effect]\ne = some(where (p.eft == allow))\n[matchers]\nm = r.sub == p.sub && r.obj == p.obj && r.act == p.act",
                )
                .await
                .expect("message auth model should build"),
                casbin::MemoryAdapter::default(),
            )
            .await
            .expect("message auth enforcer should build"),
        );
        let message_auth_service = Arc::new(MessageAuthService::new(message_auth_enforcer));
        let permission_integrator = Arc::new(
            PermissionIntegrator::new(
                PermissionIntegratorConfig::default(),
                Arc::clone(&message_auth_service),
            )
            .await
            .expect("permission integrator should build"),
        );
        let app_config = crate::config::AppConfig::default();
        let file_service = Arc::new(RwLock::new(crate::services::FileService::new(
            crate::storage::create_storage_backend(&app_config.filesystem),
            app_config.filesystem,
            db_manager.file_repository(),
            None,
        )));
        let repository_manager = Arc::new(
            RepositoryManager::new(db_manager, RepositoryManagerConfig::default())
                .await
                .expect("repository manager should build"),
        );
        Arc::new(
            IntegratedMessagingService::new(
                ProtocolServerConfig::default(),
                MessageRouterConfig::default(),
                ConnectionAdapterConfig::default(),
                Arc::new(ConnectionManager::new()),
                message_auth_service,
                permission_integrator,
                repository_manager,
                file_service,
                None,
            )
            .await
            .expect("integrated service should build"),
        )
    }

    #[cfg(feature = "diesel-backend")]
    async fn create_postgres_public_ttl_service(
        tenant_id: Uuid,
    ) -> (Arc<IntegratedMessagingService>, AuthSessionScope, String) {
        let service = create_postgres_admin_reports_service(tenant_id).await;
        let database_manager = service.repository_manager().database_manager();
        let refresh_sessions = database_manager.auth_refresh_session_repository();
        let scope = AuthSessionScope {
            tenant_id,
            app_id: 8_703,
            user_id: 8_704,
            device_id: integrated_test_device_id(),
            protocol_session_id: 8_706,
            auth_session_id: Uuid::new_v4(),
        };
        let auth_service = crate::services::AuthService::new()
            .with_refresh_session_repository(Arc::clone(&refresh_sessions));
        refresh_sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: format!("public-postgres-ttl-{}", scope.auth_session_id),
                token_prefix: "public-pg-ttl".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: chrono::Utc::now() + chrono::Duration::days(1),
            })
            .await
            .expect("seed native PostgreSQL public TTL authorization session");
        database_manager
            .tenant_app_mapping_repository()
            .upsert(
                tenant_id,
                scope.app_id,
                Some("PostgreSQL Public TTL App".to_string()),
            )
            .await
            .expect("map native PostgreSQL public TTL app");
        service
            .repository_manager()
            .protocol_storage()
            .store_device_record(DeviceRecord {
                device_id: scope.device_id,
                symmetric_key: vec![7; 32],
                device_info: Some("public-postgres-ttl-device".to_string()),
                user_id: Some(scope.user_id),
                created_at: 0,
                expires_at: i64::MAX,
            })
            .await
            .expect("store native PostgreSQL public TTL device");
        let access_token = auth_service
            .generate_access_token(&scope)
            .expect("sign native PostgreSQL public TTL token");
        (service, scope, access_token)
    }

    #[cfg(feature = "diesel-backend")]
    #[actix_rt::test]
    async fn should_persist_authorization_ttl_when_authenticated_postgres_public_websocket_uses_gateway(
    ) {
        let _environment_lock = ADMIN_REPORTS_ENV_LOCK
            .lock()
            .expect("public PostgreSQL TTL environment lock poisoned");
        if std::env::var("DATABASE_URL").is_err() {
            eprintln!("skipping PostgreSQL public TTL WebSocket contract: DATABASE_URL not set");
            return;
        }
        let previous_backend = std::env::var("DATABASE_BACKEND").ok();
        let previous_billing_persistence =
            std::env::var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED").ok();
        unsafe {
            std::env::set_var("DATABASE_BACKEND", "postgres");
            std::env::set_var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED", "false");
        }

        let tenant_id = Uuid::new_v4();
        let (service, scope, access_token) = create_postgres_public_ttl_service(tenant_id).await;
        let policy_repository = service
            .repository_manager()
            .database_manager()
            .authorization_policy_repository();
        let sibling_scope = AuthorizationPolicyScope {
            tenant_id,
            app_id: scope.app_id + 1,
            user_id: scope.user_id,
        };
        let app_service = Arc::clone(&service);
        let server = actix_test::start(move || {
            App::new()
                .app_data(web::Data::new(Arc::clone(&app_service)))
                .service(integrated_websocket_route)
        });
        let (_response, mut socket) = awc::Client::new()
            .ws(server.url("/ws/integrated"))
            .connect()
            .await
            .expect("public PostgreSQL TTL WebSocket should connect");
        let session = wire2_handshake_integrated(&service, &mut socket, &access_token).await;

        let request_id = 8_707_i64;
        socket
            .send(WsMessage::Binary(
                encode_public_api_request(
                    &session,
                    ApiRequest {
                        request_id,
                        method: "account.setAuthorizationTTL".to_string(),
                        method_id: ApiMethodId::ApiAccountSetauthorizationttl as i32,
                        params: AccountSetAuthorizationTtlRequest {
                            authorization_ttl_days: 30,
                        }
                        .encode_to_vec(),
                        request_time: 1_727_172_330,
                        timeout: 10,
                        app_id: scope.app_id,
                        invoke_mode: ApiInvokeModeValue::ApiInvokeModeDefault as i32,
                        invoke_layer: 0,
                        invoke_scope: None,
                    },
                )
                .into(),
            ))
            .await
            .expect("public PostgreSQL TTL API request should send");
        let response_frame = timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("public PostgreSQL TTL API response should arrive")
            .expect("public PostgreSQL TTL stream should yield a response")
            .expect("public PostgreSQL TTL response should be valid");
        let response = match response_frame {
            WsFrame::Binary(bytes) => decode_public_api_response(&session, &bytes),
            other => panic!("expected public PostgreSQL TTL API response, got {other:?}"),
        };
        assert_eq!(response.request_id, request_id);
        assert!(
            response.success,
            "public PostgreSQL TTL request must report success"
        );
        let body = match response.result {
            Some(im_protocol::protocol::api_response::Result::Data(payload)) => payload,
            other => panic!("expected public PostgreSQL TTL response payload, got {other:?}"),
        };
        assert!(
            AccountSetAuthorizationTtlResponse::decode(body.as_slice())
                .expect("decode public PostgreSQL TTL response")
                .result
        );
        let persisted = policy_repository
            .get(&AuthorizationPolicyScope {
                tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
            })
            .await
            .expect("read public PostgreSQL TTL policy")
            .expect("public PostgreSQL TTL policy must persist");
        assert_eq!(persisted.authorization_ttl_days, 30);
        assert_eq!(persisted.version, 1);
        assert_eq!(
            policy_repository
                .get(&sibling_scope)
                .await
                .expect("read sibling PostgreSQL app policy"),
            None,
            "public PostgreSQL TTL mutation must preserve cross-app isolation"
        );

        let _ = socket.send(WsMessage::Close(None)).await;
        drop(server);
        if let Some(value) = previous_backend {
            unsafe { std::env::set_var("DATABASE_BACKEND", value) };
        } else {
            unsafe { std::env::remove_var("DATABASE_BACKEND") };
        }
        if let Some(value) = previous_billing_persistence {
            unsafe { std::env::set_var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED", value) };
        } else {
            unsafe { std::env::remove_var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED") };
        }
    }

    #[cfg(feature = "diesel-backend")]
    #[actix_rt::test]
    async fn should_reject_invalid_authorization_ttl_without_persisting_when_authenticated_postgres_public_websocket_uses_gateway(
    ) {
        let _environment_lock = ADMIN_REPORTS_ENV_LOCK
            .lock()
            .expect("public PostgreSQL TTL environment lock poisoned");
        if std::env::var("DATABASE_URL").is_err() {
            eprintln!("skipping PostgreSQL public TTL WebSocket contract: DATABASE_URL not set");
            return;
        }
        let previous_backend = std::env::var("DATABASE_BACKEND").ok();
        let previous_billing_persistence =
            std::env::var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED").ok();
        unsafe {
            std::env::set_var("DATABASE_BACKEND", "postgres");
            std::env::set_var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED", "false");
        }

        let tenant_id = Uuid::new_v4();
        let (service, scope, access_token) = create_postgres_public_ttl_service(tenant_id).await;
        let policy_repository = service
            .repository_manager()
            .database_manager()
            .authorization_policy_repository();
        let app_service = Arc::clone(&service);
        let server = actix_test::start(move || {
            App::new()
                .app_data(web::Data::new(Arc::clone(&app_service)))
                .service(integrated_websocket_route)
        });
        let (_response, mut socket) = awc::Client::new()
            .ws(server.url("/ws/integrated"))
            .connect()
            .await
            .expect("invalid public PostgreSQL TTL WebSocket should connect");
        let session = wire2_handshake_integrated(&service, &mut socket, &access_token).await;

        let request_id = 8_708_i64;
        socket
            .send(WsMessage::Binary(
                encode_public_api_request(
                    &session,
                    ApiRequest {
                        request_id,
                        method: "account.setAuthorizationTTL".to_string(),
                        method_id: ApiMethodId::ApiAccountSetauthorizationttl as i32,
                        params: AccountSetAuthorizationTtlRequest {
                            authorization_ttl_days: 0,
                        }
                        .encode_to_vec(),
                        request_time: 1_727_172_330,
                        timeout: 10,
                        app_id: scope.app_id,
                        invoke_mode: ApiInvokeModeValue::ApiInvokeModeDefault as i32,
                        invoke_layer: 0,
                        invoke_scope: None,
                    },
                )
                .into(),
            ))
            .await
            .expect("invalid public PostgreSQL TTL API request should send");
        let response_frame = timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("invalid public PostgreSQL TTL API response should arrive")
            .expect("invalid public PostgreSQL TTL stream should yield a response")
            .expect("invalid public PostgreSQL TTL response should be valid");
        let response = match response_frame {
            WsFrame::Binary(bytes) => decode_public_api_response(&session, &bytes),
            other => panic!("expected invalid public PostgreSQL TTL API response, got {other:?}"),
        };
        assert_eq!(response.request_id, request_id);
        assert!(
            !response.success,
            "invalid public PostgreSQL TTL must not report success"
        );
        match response.result {
            Some(im_protocol::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 400);
                assert!(error.message.contains("authorization_ttl_days"));
            }
            other => panic!("expected invalid public PostgreSQL TTL response error, got {other:?}"),
        }
        assert_eq!(
            policy_repository
                .get(&AuthorizationPolicyScope {
                    tenant_id,
                    app_id: scope.app_id,
                    user_id: scope.user_id,
                })
                .await
                .expect("read invalid public PostgreSQL TTL policy"),
            None,
            "invalid public PostgreSQL TTL mutation must not persist a policy"
        );

        let _ = socket.send(WsMessage::Close(None)).await;
        drop(server);
        if let Some(value) = previous_backend {
            unsafe { std::env::set_var("DATABASE_BACKEND", value) };
        } else {
            unsafe { std::env::remove_var("DATABASE_BACKEND") };
        }
        if let Some(value) = previous_billing_persistence {
            unsafe { std::env::set_var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED", value) };
        } else {
            unsafe { std::env::remove_var("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED") };
        }
    }

    async fn create_admin_reports_service(
        db_manager: crate::repository::DatabaseManager,
    ) -> Arc<IntegratedMessagingService> {
        let message_auth_enforcer = Arc::new(
            casbin::Enforcer::new(
                casbin::DefaultModel::from_str(
                    "[request_definition]\nr = sub, obj, act\n[policy_definition]\np = sub, obj, act\n[policy_effect]\ne = some(where (p.eft == allow))\n[matchers]\nm = r.sub == p.sub && r.obj == p.obj && r.act == p.act",
                )
                .await
                .expect("message auth model should build"),
                casbin::MemoryAdapter::default(),
            )
            .await
            .expect("message auth enforcer should build"),
        );
        let message_auth_service = Arc::new(MessageAuthService::new(message_auth_enforcer));
        let permission_integrator = Arc::new(
            PermissionIntegrator::new(
                PermissionIntegratorConfig::default(),
                Arc::clone(&message_auth_service),
            )
            .await
            .expect("permission integrator should build"),
        );
        let app_config = crate::config::AppConfig::default();
        let file_service = Arc::new(RwLock::new(crate::services::FileService::new(
            crate::storage::create_storage_backend(&app_config.filesystem),
            app_config.filesystem,
            db_manager.file_repository(),
            None,
        )));
        let repository_manager = Arc::new(
            RepositoryManager::new(db_manager, RepositoryManagerConfig::default())
                .await
                .expect("repository manager should build"),
        );
        Arc::new(
            IntegratedMessagingService::new(
                ProtocolServerConfig::default(),
                MessageRouterConfig::default(),
                ConnectionAdapterConfig::default(),
                Arc::new(ConnectionManager::new()),
                message_auth_service,
                permission_integrator,
                repository_manager,
                file_service,
                None,
            )
            .await
            .expect("integrated service should build"),
        )
    }

    async fn assert_native_admin_reports_http_contract(
        service: Arc<IntegratedMessagingService>,
        tenant_id: Uuid,
        expected_backend: crate::repository::DatabaseBackend,
        backend_name: &'static str,
    ) {
        use crate::repository::{NewReportEntity, Pagination, ReportFilter};
        use im_protocol::protocol::{updates_difference, UpdatesGetDifferenceRequest};

        let user_id = 9_801_i64;
        let app_id = 9_802_i64 + (chrono::Utc::now().timestamp_millis() % 1_000_000);
        let unmapped_app_id = app_id + 1;
        let audit_log = tempfile::NamedTempFile::new().expect("create isolated report audit log");
        let audit_manager = Arc::new(
            crate::audit::AuditLogManager::with_config(
                &crate::config::AuditConfig {
                    enabled: true,
                    backend: "file".to_string(),
                    quickwit: crate::config::QuickwitConfig::default(),
                    file: crate::config::FileLogConfig {
                        path: audit_log.path().display().to_string(),
                        ..crate::config::FileLogConfig::default()
                    },
                },
                #[cfg(feature = "diesel-backend")]
                None,
            )
            .await
            .expect("file audit manager should initialize"),
        );
        let database_manager = service.repository_manager().database_manager();
        assert_eq!(
            database_manager.backend(),
            expected_backend,
            "{backend_name} HTTP contract must use its native DatabaseManager"
        );
        let updates_before = service
            .updates_manager()
            .compute_get_state(app_id, user_id, 0);
        database_manager
            .tenant_app_mapping_repository()
            .upsert(
                tenant_id,
                app_id,
                Some(format!("{backend_name} Moderation HTTP App")),
            )
            .await
            .expect("map report app to tenant");
        assert_eq!(
            database_manager
                .tenant_app_mapping_repository()
                .list(
                    crate::repository::TenantAppMappingFilter {
                        tenant_id: Some(tenant_id),
                        app_id: Some(app_id),
                        search: None,
                    },
                    Pagination::new(1, 1),
                )
                .await
                .expect("native mapping lookup should succeed")
                .total,
            1,
            "{backend_name} tenant-app mapping must authorize the report app"
        );
        let outbox_repository = database_manager
            .moderation_report_outbox_repository()
            .expect("native moderation report outbox must be available");
        let (report, created) = outbox_repository
            .create_report_with_outbox(NewReportEntity {
                tenant_id,
                app_id,
                reporter_user_id: Some(user_id),
                idempotency_key: "a".repeat(64),
                target_type: "message".to_string(),
                target_id: Some(format!("{backend_name}-message-1")),
                reason: Some("unsafe content".to_string()),
                details: Some(
                    serde_json::json!({"source": format!("{backend_name}-admin-http-contract")}),
                ),
            })
            .await
            .expect("native outbox should atomically create the report");
        assert!(created);
        assert!(
            database_manager
                .report_repository()
                .search(
                    tenant_id,
                    ReportFilter {
                        app_id: Some(app_id),
                        ..ReportFilter::default()
                    },
                    Pagination::new(1, 20),
                )
                .await
                .is_ok(),
            "{backend_name} native report search must decode the report"
        );

        let no_auth_app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(Arc::clone(&service)))
                .app_data(web::Data::new(Arc::clone(&audit_manager)))
                .app_data(web::Data::new(
                    admin_reports_enforcer(user_id, tenant_id, true).await,
                ))
                .service(crate::api::admin::list_admin_reports),
        )
        .await;
        assert_eq!(
            test::call_service(
                &no_auth_app,
                TestRequest::get()
                    .uri(&format!("/api/v1/admin/reports?app_id={app_id}"))
                    .to_request(),
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );

        let forbidden_user = AuthenticatedUser { user_id, tenant_id };
        let forbidden_app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(Arc::clone(&service)))
                .app_data(web::Data::new(
                    admin_reports_enforcer(user_id, tenant_id, false).await,
                ))
                .wrap_fn(move |request, next| {
                    request.extensions_mut().insert(forbidden_user.clone());
                    next.call(request)
                })
                .service(crate::api::admin::list_admin_reports),
        )
        .await;
        assert_eq!(
            test::call_service(
                &forbidden_app,
                TestRequest::get()
                    .uri(&format!("/api/v1/admin/reports?app_id={app_id}"))
                    .to_request(),
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );

        let authorized_user = AuthenticatedUser { user_id, tenant_id };
        let authorized_app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(Arc::clone(&service)))
                .app_data(web::Data::new(Arc::clone(&audit_manager)))
                .app_data(web::Data::new(
                    admin_reports_enforcer(user_id, tenant_id, true).await,
                ))
                .wrap_fn(move |request, next| {
                    request.extensions_mut().insert(authorized_user.clone());
                    next.call(request)
                })
                .service(crate::api::admin::list_admin_reports)
                .service(crate::api::admin::resolve_admin_report)
                .service(crate::api::admin::reject_admin_report),
        )
        .await;
        assert_eq!(
            test::call_service(
                &authorized_app,
                TestRequest::get()
                    .uri(&format!("/api/v1/admin/reports?app_id={unmapped_app_id}"))
                    .to_request(),
            )
            .await
            .status(),
            StatusCode::FORBIDDEN,
            "{backend_name} route must reject an unmapped app"
        );
        let listed = test::call_service(
            &authorized_app,
            TestRequest::get()
                .uri(&format!("/api/v1/admin/reports?app_id={app_id}"))
                .to_request(),
        )
        .await;
        let listed_status = listed.status();
        let body: Value = test::read_body_json(listed).await;
        assert_eq!(
            listed_status,
            StatusCode::OK,
            "{backend_name} list response: {body}"
        );
        assert_eq!(body["pagination"]["total"].as_i64(), Some(1));
        assert_eq!(body["data"][0]["id"].as_i64(), Some(report.id));
        assert_eq!(
            body["data"][0]["details"],
            serde_json::json!({"source": format!("{backend_name}-admin-http-contract")})
        );

        assert_eq!(
            test::call_service(
                &authorized_app,
                TestRequest::post()
                    .uri(&format!("/api/v1/admin/reports/{}/resolve", report.id))
                    .set_json(serde_json::json!({"app_id": app_id, "reason": "reviewed"}))
                    .to_request(),
            )
            .await
            .status(),
            StatusCode::OK
        );
        let persisted = database_manager
            .report_repository()
            .find_by_id(tenant_id, app_id, report.id)
            .await
            .expect("resolved report readback should succeed")
            .expect("resolved report must remain durable");
        assert_eq!(persisted.status.to_string(), "resolved");
        assert_eq!(
            persisted.reviewed_by.as_deref(),
            Some(user_id.to_string().as_str())
        );
        assert_eq!(persisted.review_reason.as_deref(), Some("reviewed"));

        let (rejected_report, created) = outbox_repository
            .create_report_with_outbox(NewReportEntity {
                tenant_id,
                app_id,
                reporter_user_id: Some(user_id + 1),
                idempotency_key: "b".repeat(64),
                target_type: "message".to_string(),
                target_id: Some(format!("{backend_name}-message-2")),
                reason: Some("duplicate report".to_string()),
                details: None,
            })
            .await
            .expect("native outbox should create a report for rejection");
        assert!(created);
        assert_eq!(
            test::call_service(
                &authorized_app,
                TestRequest::post()
                    .uri(&format!(
                        "/api/v1/admin/reports/{}/reject",
                        rejected_report.id
                    ))
                    .set_json(serde_json::json!({"app_id": app_id, "reason": "duplicate"}))
                    .to_request(),
            )
            .await
            .status(),
            StatusCode::OK
        );
        let rejected = database_manager
            .report_repository()
            .find_by_id(tenant_id, app_id, rejected_report.id)
            .await
            .expect("rejected report readback should succeed")
            .expect("rejected report must remain durable");
        assert_eq!(rejected.status.to_string(), "rejected");
        assert_eq!(
            rejected.reviewed_by.as_deref(),
            Some(user_id.to_string().as_str())
        );
        assert_eq!(rejected.review_reason.as_deref(), Some("duplicate"));

        let resolved_report_id = report.id.to_string();
        let rejected_report_id = rejected_report.id.to_string();
        let audit_query = crate::audit::AuditLogQuery {
            tenant_id: Some(tenant_id),
            user_id: Some(user_id),
            action: Some(crate::audit::AuditAction::Update),
            resource_type: Some("report".to_string()),
            ..crate::audit::AuditLogQuery::default()
        };
        let mut audit_logs = Vec::new();
        for _ in 0..130 {
            audit_logs = audit_manager
                .query(&audit_query)
                .await
                .expect("audit query should succeed");
            let has_status = |report_id: &str, status: &str| {
                audit_logs.iter().any(|entry| {
                    entry.resource_id.as_deref() == Some(report_id)
                        && entry
                            .details
                            .as_ref()
                            .and_then(|details| details.get("status"))
                            == Some(&serde_json::json!(status))
                })
            };
            if has_status(&resolved_report_id, "resolved")
                && has_status(&rejected_report_id, "rejected")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        for (report_id, status) in [
            (resolved_report_id.as_str(), "resolved"),
            (rejected_report_id.as_str(), "rejected"),
        ] {
            assert!(
                audit_logs.iter().any(|entry| {
                    entry.resource_id.as_deref() == Some(report_id)
                        && entry
                            .details
                            .as_ref()
                            .and_then(|details| details.get("status"))
                            == Some(&serde_json::json!(status))
                }),
                "{backend_name} {status} must write a tenant-scoped report audit record"
            );
        }

        let updates_after = service
            .updates_manager()
            .compute_get_state(app_id, user_id, 0);
        assert_eq!(
            (updates_after.pts, updates_after.qts, updates_after.seq),
            (updates_before.pts, updates_before.qts, updates_before.seq),
            "{backend_name} moderation review must not allocate user PTS/QTS/SEQ"
        );
        let difference = service
            .updates_manager()
            .compute_get_difference(
                app_id,
                user_id,
                0,
                &UpdatesGetDifferenceRequest {
                    pts: updates_after.pts as i32,
                    pts_limit: Some(100),
                    pts_total_limit: Some(100),
                    date: updates_after.date as i32,
                    qts: updates_after.qts as i32,
                    qts_limit: Some(100),
                    ..Default::default()
                },
            )
            .expect("moderation review difference lookup should succeed");
        assert!(
            matches!(
                difference.kind,
                Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
            ),
            "{backend_name} moderation review must not appear in user getDifference"
        );
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn postgres_admin_reports_http_contract_requires_native_report_and_outbox_storage() {
        use crate::repository::{NewReportEntity, Pagination, ReportFilter};
        use im_protocol::protocol::{updates_difference, UpdatesGetDifferenceRequest};

        let _environment_lock = ADMIN_REPORTS_ENV_LOCK
            .lock()
            .expect("admin reports environment lock poisoned");
        if std::env::var("DATABASE_URL").is_err() {
            eprintln!("skipping PostgreSQL admin reports HTTP contract: DATABASE_URL not set");
            return;
        }

        let tenant_id = Uuid::new_v4();
        let user_id = 9_401_i64;
        let app_id = 9_402_i64 + (chrono::Utc::now().timestamp_millis() % 1_000_000);
        let service = create_postgres_admin_reports_service(tenant_id).await;
        let audit_log =
            tempfile::NamedTempFile::new().expect("create isolated PostgreSQL audit log");
        let audit_manager = Arc::new(
            crate::audit::AuditLogManager::with_config(
                &crate::config::AuditConfig {
                    enabled: true,
                    backend: "file".to_string(),
                    quickwit: crate::config::QuickwitConfig::default(),
                    file: crate::config::FileLogConfig {
                        path: audit_log.path().display().to_string(),
                        ..crate::config::FileLogConfig::default()
                    },
                },
                None,
            )
            .await
            .expect("PostgreSQL file audit manager should initialize"),
        );
        let updates_before = service
            .updates_manager()
            .compute_get_state(app_id, user_id, 0);
        assert_eq!(
            service.repository_manager().database_manager().backend(),
            crate::repository::DatabaseBackend::Diesel,
            "the management HTTP contract must exercise the PostgreSQL DatabaseManager path"
        );
        let database_manager = service.repository_manager().database_manager();
        database_manager
            .tenant_app_mapping_repository()
            .upsert(
                tenant_id,
                app_id,
                Some("PostgreSQL Moderation HTTP App".to_string()),
            )
            .await
            .expect("map PostgreSQL report app to tenant");
        let mapping_lookup = database_manager
            .tenant_app_mapping_repository()
            .list(
                crate::repository::TenantAppMappingFilter {
                    tenant_id: Some(tenant_id),
                    app_id: Some(app_id),
                    search: None,
                },
                Pagination::new(1, 1),
            )
            .await;
        assert!(
            mapping_lookup.is_ok(),
            "PostgreSQL tenant-app mapping lookup must decode the native mapping: {mapping_lookup:?}"
        );
        assert_eq!(
            mapping_lookup.expect("mapping lookup should succeed").total,
            1,
            "PostgreSQL tenant-app mapping must authorize the report app"
        );
        let outbox_repository = database_manager
            .moderation_report_outbox_repository()
            .expect("PostgreSQL must provide native moderation outbox");
        let (report, created) = outbox_repository
            .create_report_with_outbox(NewReportEntity {
                tenant_id,
                app_id,
                reporter_user_id: Some(user_id),
                idempotency_key: "a".repeat(64),
                target_type: "message".to_string(),
                target_id: Some("postgres-message-1".to_string()),
                reason: Some("unsafe content".to_string()),
                details: Some(serde_json::json!({"source":"postgres-admin-http-contract"})),
            })
            .await
            .expect("PostgreSQL outbox should atomically create the report");
        assert!(created);
        let direct_search = database_manager
            .report_repository()
            .search(
                tenant_id,
                ReportFilter {
                    app_id: Some(app_id),
                    ..ReportFilter::default()
                },
                Pagination::new(1, 20),
            )
            .await;
        assert!(
            direct_search.is_ok(),
            "PostgreSQL management report search must decode the native report: {direct_search:?}"
        );

        let no_auth_app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(Arc::clone(&service)))
                .app_data(web::Data::new(Arc::clone(&audit_manager)))
                .app_data(web::Data::new(
                    admin_reports_enforcer(user_id, tenant_id, true).await,
                ))
                .service(crate::api::admin::list_admin_reports),
        )
        .await;
        let unauthenticated = test::call_service(
            &no_auth_app,
            TestRequest::get()
                .uri(&format!("/api/v1/admin/reports?app_id={app_id}"))
                .to_request(),
        )
        .await;
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

        let forbidden_user = AuthenticatedUser { user_id, tenant_id };
        let forbidden_app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(Arc::clone(&service)))
                .app_data(web::Data::new(Arc::clone(&audit_manager)))
                .app_data(web::Data::new(
                    admin_reports_enforcer(user_id, tenant_id, false).await,
                ))
                .wrap_fn(move |request, next| {
                    request.extensions_mut().insert(forbidden_user.clone());
                    next.call(request)
                })
                .service(crate::api::admin::list_admin_reports),
        )
        .await;
        let forbidden = test::call_service(
            &forbidden_app,
            TestRequest::get()
                .uri(&format!("/api/v1/admin/reports?app_id={app_id}"))
                .to_request(),
        )
        .await;
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

        let authorized_user = AuthenticatedUser { user_id, tenant_id };
        let authorized_app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(Arc::clone(&service)))
                .app_data(web::Data::new(Arc::clone(&audit_manager)))
                .app_data(web::Data::new(
                    admin_reports_enforcer(user_id, tenant_id, true).await,
                ))
                .wrap_fn(move |request, next| {
                    request.extensions_mut().insert(authorized_user.clone());
                    next.call(request)
                })
                .service(crate::api::admin::list_admin_reports)
                .service(crate::api::admin::resolve_admin_report)
                .service(crate::api::admin::reject_admin_report),
        )
        .await;
        let listed = test::call_service(
            &authorized_app,
            TestRequest::get()
                .uri(&format!("/api/v1/admin/reports?app_id={app_id}"))
                .to_request(),
        )
        .await;
        let listed_status = listed.status();
        let body: Value = test::read_body_json(listed).await;
        assert_eq!(listed_status, StatusCode::OK, "list response: {body}");
        assert_eq!(body["pagination"]["total"].as_i64(), Some(1));
        assert_eq!(body["data"][0]["id"].as_i64(), Some(report.id));
        assert_eq!(
            body["data"][0]["details"],
            serde_json::json!({"source":"postgres-admin-http-contract"})
        );
        let resolved = test::call_service(
            &authorized_app,
            TestRequest::post()
                .uri(&format!("/api/v1/admin/reports/{}/resolve", report.id))
                .set_json(serde_json::json!({"app_id": app_id, "reason": "reviewed"}))
                .to_request(),
        )
        .await;
        assert_eq!(resolved.status(), StatusCode::OK);
        let persisted = database_manager
            .report_repository()
            .find_by_id(tenant_id, app_id, report.id)
            .await
            .expect("PostgreSQL report readback should succeed")
            .expect("resolved PostgreSQL report should remain durable");
        assert_eq!(persisted.status.to_string(), "resolved");
        assert_eq!(
            persisted.reviewed_by.as_deref(),
            Some(user_id.to_string().as_str())
        );
        assert_eq!(persisted.review_reason.as_deref(), Some("reviewed"));

        let (rejected_report, created) = outbox_repository
            .create_report_with_outbox(NewReportEntity {
                tenant_id,
                app_id,
                reporter_user_id: Some(user_id + 1),
                idempotency_key: "b".repeat(64),
                target_type: "message".to_string(),
                target_id: Some("postgres-message-2".to_string()),
                reason: Some("duplicate report".to_string()),
                details: None,
            })
            .await
            .expect("PostgreSQL outbox should create a report for rejection");
        assert!(created);
        let rejected = test::call_service(
            &authorized_app,
            TestRequest::post()
                .uri(&format!(
                    "/api/v1/admin/reports/{}/reject",
                    rejected_report.id
                ))
                .set_json(serde_json::json!({"app_id": app_id, "reason": "duplicate"}))
                .to_request(),
        )
        .await;
        assert_eq!(rejected.status(), StatusCode::OK);
        let rejected_persisted = database_manager
            .report_repository()
            .find_by_id(tenant_id, app_id, rejected_report.id)
            .await
            .expect("PostgreSQL rejected report readback should succeed")
            .expect("rejected PostgreSQL report should remain durable");
        assert_eq!(rejected_persisted.status.to_string(), "rejected");
        assert_eq!(
            rejected_persisted.reviewed_by.as_deref(),
            Some(user_id.to_string().as_str())
        );
        assert_eq!(
            rejected_persisted.review_reason.as_deref(),
            Some("duplicate")
        );

        let resolved_report_id = report.id.to_string();
        let rejected_report_id = rejected_report.id.to_string();
        let audit_query = crate::audit::AuditLogQuery {
            tenant_id: Some(tenant_id),
            user_id: Some(user_id),
            action: Some(crate::audit::AuditAction::Update),
            resource_type: Some("report".to_string()),
            ..crate::audit::AuditLogQuery::default()
        };
        let mut audit_logs = Vec::new();
        for _ in 0..130 {
            audit_logs = audit_manager
                .query(&audit_query)
                .await
                .expect("PostgreSQL audit query should succeed");
            let resolved_audited = audit_logs.iter().any(|entry| {
                entry.resource_id.as_deref() == Some(resolved_report_id.as_str())
                    && entry
                        .details
                        .as_ref()
                        .and_then(|details| details.get("status"))
                        == Some(&serde_json::json!("resolved"))
            });
            let rejected_audited = audit_logs.iter().any(|entry| {
                entry.resource_id.as_deref() == Some(rejected_report_id.as_str())
                    && entry
                        .details
                        .as_ref()
                        .and_then(|details| details.get("status"))
                        == Some(&serde_json::json!("rejected"))
            });
            if resolved_audited && rejected_audited {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            audit_logs.iter().any(|entry| {
                entry.resource_id.as_deref() == Some(resolved_report_id.as_str())
                    && entry
                        .details
                        .as_ref()
                        .and_then(|details| details.get("status"))
                        == Some(&serde_json::json!("resolved"))
            }),
            "PostgreSQL resolve must write a tenant-scoped report audit record"
        );
        assert!(
            audit_logs.iter().any(|entry| {
                entry.resource_id.as_deref() == Some(rejected_report_id.as_str())
                    && entry
                        .details
                        .as_ref()
                        .and_then(|details| details.get("status"))
                        == Some(&serde_json::json!("rejected"))
            }),
            "PostgreSQL reject must write a tenant-scoped report audit record"
        );

        let updates_after = service
            .updates_manager()
            .compute_get_state(app_id, user_id, 0);
        assert_eq!(
            (updates_after.pts, updates_after.qts, updates_after.seq),
            (updates_before.pts, updates_before.qts, updates_before.seq),
            "PostgreSQL moderation review must not allocate user PTS/QTS/SEQ state"
        );
        let difference = service
            .updates_manager()
            .compute_get_difference(
                app_id,
                user_id,
                0,
                &UpdatesGetDifferenceRequest {
                    pts: updates_after.pts as i32,
                    pts_limit: Some(100),
                    pts_total_limit: Some(100),
                    date: updates_after.date as i32,
                    qts: updates_after.qts as i32,
                    qts_limit: Some(100),
                    ..Default::default()
                },
            )
            .expect("PostgreSQL moderation review difference lookup should succeed");
        assert!(
            matches!(
                difference.kind,
                Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
            ),
            "PostgreSQL moderation review must not appear in user getDifference"
        );
    }

    async fn create_test_messaging_service(
    ) -> Result<IntegratedMessagingService, Box<dyn std::error::Error>> {
        // Create mock dependencies
        let connection_manager = Arc::new(ConnectionManager::new());

        let enforcer = Arc::new(
            casbin::Enforcer::new(
                casbin::DefaultModel::from_str(
                    r#"
                    [request_definition]
                    r = sub, obj, act
                    
                    [policy_definition]
                    p = sub, obj, act
                    
                    [policy_effect]
                    e = some(where (p.eft == allow))
                    
                    [matchers]
                    m = r.sub == p.sub && r.obj == p.obj && r.act == p.act
                "#,
                )
                .await?,
                casbin::MemoryAdapter::default(),
            )
            .await?,
        );
        let message_auth_service = Arc::new(MessageAuthService::new(enforcer.clone()));

        let permission_integrator = Arc::new(
            PermissionIntegrator::new(
                PermissionIntegratorConfig::default(),
                message_auth_service.clone(),
            )
            .await?,
        );

        let db_manager = crate::repository::DatabaseManager::from_env()
            .await
            .expect("Failed to create database manager");
        #[cfg(feature = "diesel-backend")]
        ensure_protocol_message_schema(&db_manager);

        let app_config = crate::config::AppConfig::load().unwrap_or_default();
        let storage_backend = crate::storage::create_storage_backend(&app_config.filesystem);
        let file_repository = db_manager.file_repository();
        let file_service = Arc::new(RwLock::new(crate::services::FileService::new(
            storage_backend,
            app_config.filesystem.clone(),
            file_repository,
            None,
        )));

        let repository_manager =
            Arc::new(RepositoryManager::new(db_manager, RepositoryManagerConfig::default()).await?);

        let service = IntegratedMessagingService::new(
            ProtocolServerConfig::default(),
            MessageRouterConfig::default(),
            ConnectionAdapterConfig::default(),
            connection_manager,
            message_auth_service,
            permission_integrator,
            repository_manager,
            file_service,
            None,
        )
        .await?;

        Ok(service)
    }

    #[tokio::test]
    async fn test_admin_updates_diagnostic_route_returns_mq_backlog_envelope() {
        let updates_manager = Arc::new(UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                ..UpdatesConfig::default()
            },
        ));
        let user_id = 1001_i64;
        let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid admin tenant id");
        let auth_user = AuthenticatedUser { user_id, tenant_id };
        let tenant_ctx = system_admin_ctx();
        let enforcer = allow_admin_updates_diagnostic_enforcer(user_id, tenant_id).await;

        let app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .app_data(web::Data::new(enforcer))
                .app_data(web::Data::new(updates_manager))
                .wrap_fn(move |req, srv| {
                    req.extensions_mut().insert(auth_user.clone());
                    req.extensions_mut().insert(tenant_ctx.clone());
                    srv.call(req)
                })
                .service(crate::api::admin::get_admin_updates_diagnostic_state),
        )
        .await;

        let req = TestRequest::get()
            .uri("/api/v1/admin/protocol/updates")
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);

        let body: Value = test::read_body_json(resp).await;
        assert_eq!(body["code"].as_i64(), Some(0));
        assert_eq!(body["message"].as_str(), Some("success"));
        assert!(
            body.pointer("/data/backend").is_some(),
            "diagnostic backend envelope should be present: {body}"
        );
        assert!(
            body.pointer("/data/backend/mq_backlog").is_some(),
            "mq_backlog diagnostic key should be present in admin route JSON: {body}"
        );
        assert_eq!(
            body.pointer("/data/pending_queue")
                .and_then(|value| value.as_array())
                .map(Vec::len),
            Some(0)
        );
    }

    #[tokio::test]
    async fn test_integrated_messaging_service_creation() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await;
        assert!(service.is_ok());
    }

    #[tokio::test]
    async fn test_admin_billing_update_drives_protocol_quota_denied_then_recovered() {
        if !billing_enforcement_enabled() {
            return;
        }

        let service = create_test_messaging_service().await.unwrap();
        let gateway_registry = service
            .protocol_server()
            .gateway_registry()
            .expect("gateway registry should be available");
        let local_app_id = crate::config::get_default_app_id();

        let app_id = local_app_id;
        let method_id = im_protocol::protocol::ApiMethodId::ApiMessagesEditmessage as i32;
        let rpc_context = im_protocol::rpc_context::RpcContext::builder()
            .connection_id("sdk-backend-billing-e2e".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(42))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(method_id)
            .timestamp(chrono::Utc::now().timestamp())
            .build();
        let request = im_protocol::protocol::MessagesEditMessageRequest {
            no_webpage: None,
            invert_media: None,
            peer: Some(im_protocol::protocol::InputPeer {
                kind: Some(im_protocol::protocol::input_peer::Kind::InputPeerUser(
                    im_protocol::protocol::InputPeerUserCtor {
                        user_id: 1001,
                        access_hash: 0,
                        app_id: Some(app_id),
                    },
                )),
            }),
            id: 9001,
            message: Some("quota-e2e-edit".to_string()),
            media: None,
            reply_markup: None,
            entities: vec![],
            schedule_date: None,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
        };
        let payload = request.encode_to_vec();

        let (deny_status, deny_body) = update_quota_via_admin_api(
            app_id,
            UpdateBillingQuotaRequest {
                message_per_minute: None,
                upload_bytes_per_day: None,
                supergroup_total: None,
                disabled_features: Some(vec!["messages.edit".to_string()]),
            },
        )
        .await;
        assert_eq!(deny_status, StatusCode::OK);
        assert_eq!(deny_body["code"].as_i64(), Some(0));

        let denied = gateway_registry
            .handle_request(&rpc_context, method_id, payload.as_slice())
            .expect_err("messages.edit should be denied after admin disables feature");
        match denied {
            im_protocol::error::ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 403);
                assert!(
                    message.contains("feature disabled"),
                    "unexpected denied message: {message}"
                );
            }
            other => panic!("unexpected protocol error: {other:?}"),
        }

        let (recover_status, recover_body) = update_quota_via_admin_api(
            app_id,
            UpdateBillingQuotaRequest {
                message_per_minute: None,
                upload_bytes_per_day: None,
                supergroup_total: None,
                disabled_features: Some(vec![]),
            },
        )
        .await;
        assert_eq!(recover_status, StatusCode::OK);
        assert_eq!(recover_body["code"].as_i64(), Some(0));

        let recovered = gateway_registry
            .handle_request(&rpc_context, method_id, payload.as_slice())
            .expect("messages.edit should recover after admin re-enables feature");
        let decoded =
            im_protocol::protocol::MessagesEditMessageResponse::decode(recovered.as_slice())
                .expect("messages.edit response should decode");
        assert!(
            decoded.result.is_some(),
            "messages.edit should return updates payload"
        );
    }

    #[tokio::test]
    async fn test_admin_billing_update_drives_send_message_quota_denied_then_recovered() {
        if !billing_enforcement_enabled() {
            return;
        }

        let service = create_test_messaging_service().await.unwrap();
        let gateway_registry = service
            .protocol_server()
            .gateway_registry()
            .expect("gateway registry should be available");

        let app_id = unique_app_id();
        let method_id = im_protocol::protocol::ApiMethodId::ApiMessagesSendmessage as i32;
        let rpc_context = im_protocol::rpc_context::RpcContext::builder()
            .connection_id("sdk-backend-billing-send-message".to_string())
            .session_id(11)
            .device_id(22)
            .user_id(Some(42))
            .app_id(Some(app_id))
            .request_id(101)
            .method_id(method_id)
            .timestamp(chrono::Utc::now().timestamp())
            .build();
        let make_payload = |random_id: i64, message: &str| {
            im_protocol::protocol::MessagesSendMessageRequest {
                no_webpage: None,
                silent: None,
                background: None,
                clear_draft: None,
                noforwards: None,
                update_stickersets_order: None,
                invert_media: None,
                allow_paid_floodskip: None,
                peer: Some(im_protocol::protocol::InputPeer {
                    kind: Some(im_protocol::protocol::input_peer::Kind::InputPeerUser(
                        im_protocol::protocol::InputPeerUserCtor {
                            user_id: 1002,
                            access_hash: 0,
                            app_id: Some(app_id),
                        },
                    )),
                }),
                reply_to: None,
                message: message.to_string(),
                random_id,
                reply_markup: None,
                entities: vec![],
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
            }
            .encode_to_vec()
        };

        let (set_status, set_body) = update_quota_via_admin_api(
            app_id,
            UpdateBillingQuotaRequest {
                message_per_minute: Some(1),
                upload_bytes_per_day: None,
                supergroup_total: None,
                disabled_features: None,
            },
        )
        .await;
        assert_eq!(set_status, StatusCode::OK);
        assert_eq!(set_body["code"].as_i64(), Some(0));

        let first = gateway_registry.handle_request(
            &rpc_context,
            method_id,
            make_payload(501, "first").as_slice(),
        );
        assert!(
            first.is_ok(),
            "first sendMessage should pass under message_per_minute=1, got: {:?}",
            first
        );

        let denied = gateway_registry
            .handle_request(
                &rpc_context,
                method_id,
                make_payload(502, "second").as_slice(),
            )
            .expect_err("second sendMessage should be denied by quota");
        match denied {
            im_protocol::error::ProtocolError::RpcError { code, .. } => assert_eq!(code, 429),
            other => panic!("unexpected protocol error: {other:?}"),
        }

        let (recover_status, recover_body) = update_quota_via_admin_api(
            app_id,
            UpdateBillingQuotaRequest {
                message_per_minute: Some(3),
                upload_bytes_per_day: None,
                supergroup_total: None,
                disabled_features: None,
            },
        )
        .await;
        assert_eq!(recover_status, StatusCode::OK);
        assert_eq!(recover_body["code"].as_i64(), Some(0));

        let recovered = gateway_registry.handle_request(
            &rpc_context,
            method_id,
            make_payload(503, "third").as_slice(),
        );
        assert!(
            recovered.is_ok(),
            "sendMessage should recover after raising message quota, got: {:?}",
            recovered
        );
    }

    #[tokio::test]
    async fn test_integrated_messaging_service_health_status() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();
        let (protocol_running, connections, queued) = service.get_health_status().await;

        // Protocol server should be running after initialization
        assert!(protocol_running);
        assert_eq!(connections, 0); // No connections initially
        assert_eq!(queued, 0); // No queued messages initially
    }

    #[tokio::test]
    async fn test_integrated_messaging_service_stats() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();
        let stats = service.get_service_stats().await;

        assert_eq!(stats.protocol_server.online_devices, 0);
        assert_eq!(stats.protocol_server.online_users, 0);
        assert!(stats.protocol_server.is_running);
        assert_eq!(stats.message_router.messages_processed, 0);
    }

    #[tokio::test]
    async fn test_websocket_handler_creation() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();
        let _handler = service.create_websocket_handler(Some("127.0.0.1:8080".to_string()));

        // Handler should be created successfully
        // We can't test much more without actually starting a WebSocket connection
    }

    #[tokio::test]
    async fn test_feed_post_interaction_closed_loop() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();
        let channel = service
            .create_channel(NewChannelEntity::new_broadcast(
                "feed-posts".to_string(),
                2001,
            ))
            .await
            .expect("create broadcast channel");

        let initial = service
            .get_feed_post_interaction(channel.id, 100, Some(2001))
            .await
            .expect("initial interaction should succeed");
        assert!(!initial.favorited);
        assert_eq!(initial.favorite_count, 0);
        assert_eq!(initial.share_count, 0);

        let favored = service
            .set_feed_post_favorite(2001, channel.id, 100, true)
            .await
            .expect("favorite should succeed");
        assert_eq!(favored.feed_id, format!("feed:{}:{}", channel.id, 100));
        assert!(favored.favorited);
        assert_eq!(favored.favorite_count, 1);

        let favored_again = service
            .set_feed_post_favorite(2001, channel.id, 100, true)
            .await
            .expect("idempotent favorite should succeed");
        assert_eq!(favored_again.favorite_count, 1);

        let shared = service
            .share_feed_post(2001, channel.id, 100, Some("chat:3001".to_string()))
            .await
            .expect("share should succeed");
        assert_eq!(shared.favorite_count, 1);
        assert_eq!(shared.share_count, 1);
        assert_eq!(shared.target.as_deref(), Some("chat:3001"));

        let unfavored = service
            .set_feed_post_favorite(2001, channel.id, 100, false)
            .await
            .expect("unfavorite should succeed");
        assert!(!unfavored.favorited);
        assert_eq!(unfavored.favorite_count, 0);
        assert_eq!(unfavored.share_count, 1);
    }

    #[tokio::test]
    async fn test_feed_shared_interaction_via_feed_id_binding() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();
        let source_channel = service
            .create_channel(NewChannelEntity::new_broadcast(
                "feed-source".to_string(),
                2001,
            ))
            .await
            .expect("create source channel");
        let forward_channel = service
            .create_channel(NewChannelEntity::new_broadcast(
                "feed-forward".to_string(),
                2001,
            ))
            .await
            .expect("create forward channel");

        let feed_id = "feed:review:valorant:demo".to_string();
        service
            .bind_feed_message_ref(
                source_channel.id,
                101,
                feed_id.clone(),
                Some(source_channel.id),
                Some(101),
            )
            .await
            .expect("bind source feed ref");
        service
            .bind_feed_message_ref(
                forward_channel.id,
                501,
                feed_id.clone(),
                Some(source_channel.id),
                Some(101),
            )
            .await
            .expect("bind forwarded feed ref");

        let source_favored = service
            .set_feed_post_favorite(2001, source_channel.id, 101, true)
            .await
            .expect("favorite source feed");
        assert_eq!(source_favored.feed_id, feed_id);
        assert_eq!(source_favored.favorite_count, 1);

        let forwarded_state = service
            .get_feed_post_interaction(forward_channel.id, 501, Some(2001))
            .await
            .expect("query forwarded feed interaction");
        assert!(forwarded_state.favorited);
        assert_eq!(forwarded_state.favorite_count, 1);
        assert_eq!(forwarded_state.source_channel_id, Some(source_channel.id));
        assert_eq!(forwarded_state.source_message_id, Some(101));

        let shared_from_forward = service
            .share_feed_post(2001, forward_channel.id, 501, Some("chat:3001".to_string()))
            .await
            .expect("share forwarded feed");
        assert_eq!(shared_from_forward.feed_id, "feed:review:valorant:demo");
        assert_eq!(shared_from_forward.share_count, 1);

        let source_after_share = service
            .get_feed_post_interaction(source_channel.id, 101, Some(2001))
            .await
            .expect("query source after forwarded share");
        assert_eq!(source_after_share.share_count, 1);
    }

    #[tokio::test]
    async fn test_feed_author_follow_closed_loop() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();

        let initial = service
            .get_feed_author_follow_state(9001, Some(2001))
            .await
            .expect("initial follow state should succeed");
        assert!(!initial.followed);
        assert_eq!(initial.follower_count, 0);

        let followed = service
            .set_feed_author_follow(2001, 9001, true)
            .await
            .expect("follow should succeed");
        assert!(followed.followed);
        assert_eq!(followed.follower_count, 1);

        let followed_again = service
            .set_feed_author_follow(2001, 9001, true)
            .await
            .expect("idempotent follow should succeed");
        assert_eq!(followed_again.follower_count, 1);

        let unfollowed = service
            .set_feed_author_follow(2001, 9001, false)
            .await
            .expect("unfollow should succeed");
        assert!(!unfollowed.followed);
        assert_eq!(unfollowed.follower_count, 0);
    }

    #[tokio::test]
    async fn test_feed_rejects_non_broadcast_channel() {
        if std::env::var("DATABASE_URL").is_err() {
            return;
        }
        let service = create_test_messaging_service().await.unwrap();
        let channel = service
            .create_channel(NewChannelEntity::new_megagroup(
                "chat-group".to_string(),
                2001,
            ))
            .await
            .expect("create megagroup channel");

        let error = service
            .set_feed_post_favorite(2001, channel.id, 100, true)
            .await
            .expect_err("megagroup should be rejected by feed endpoint");
        assert!(error.contains("broadcast"));
    }

    #[tokio::test]
    async fn test_in_memory_join_request_take_all_ordered_by_requested_at() {
        let store = Arc::new(InMemoryChannelStore::new());
        let repo = InMemoryJoinRequestRepository::new(store);

        assert!(repo.add(77, 1001).await.unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        assert!(repo.add(77, 1002).await.unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        assert!(repo.add(77, 1003).await.unwrap());

        let users = repo.take_all(77).await.unwrap();
        assert_eq!(users, vec![1001, 1002, 1003]);

        let users_after_clear = repo.take_all(77).await.unwrap();
        assert!(users_after_clear.is_empty());
    }

    #[tokio::test]
    async fn test_in_memory_join_request_take_all_tie_break_by_user_id() {
        let store = Arc::new(InMemoryChannelStore::new());
        let repo = InMemoryJoinRequestRepository::new(store.clone());

        {
            let mut state = store.state.write().await;
            let same_time = chrono::Utc::now();
            state.join_requests.insert(
                (88, 30),
                crate::repository::chat_channel_entities::JoinRequestEntity {
                    channel_id: 88,
                    user_id: 30,
                    requested_at: same_time,
                },
            );
            state.join_requests.insert(
                (88, 10),
                crate::repository::chat_channel_entities::JoinRequestEntity {
                    channel_id: 88,
                    user_id: 10,
                    requested_at: same_time,
                },
            );
            state.join_requests.insert(
                (88, 20),
                crate::repository::chat_channel_entities::JoinRequestEntity {
                    channel_id: 88,
                    user_id: 20,
                    requested_at: same_time,
                },
            );
        }

        let users = repo.take_all(88).await.unwrap();
        assert_eq!(users, vec![10, 20, 30]);
    }

    #[test]
    fn parse_matchmaking_sort_accepts_known_values() {
        assert_eq!(
            parse_matchmaking_sort_query(Some("recommended")).unwrap(),
            Some(MatchmakingSortStrategy::Recommended)
        );
        assert_eq!(
            parse_matchmaking_sort_query(Some(" start_time ")).unwrap(),
            Some(MatchmakingSortStrategy::StartTime)
        );
    }

    #[test]
    fn parse_matchmaking_sort_rejects_unknown_values() {
        let err = parse_matchmaking_sort_query(Some("unknown")).unwrap_err();
        assert!(err.contains("invalid sort"));
    }

    #[test]
    fn parse_preferred_creator_ids_accepts_and_deduplicates() {
        let parsed = parse_preferred_creator_ids_query(Some(" 1001,1002,1001, ,1003 ")).unwrap();
        let set = parsed.expect("should parse positive creator ids");
        assert_eq!(set.len(), 3);
        assert!(set.contains(&1001));
        assert!(set.contains(&1002));
        assert!(set.contains(&1003));
    }

    #[test]
    fn parse_preferred_creator_ids_rejects_invalid_values() {
        let err = parse_preferred_creator_ids_query(Some("abc")).unwrap_err();
        assert!(err.contains("invalid preferred_creator_id"));
        let err = parse_preferred_creator_ids_query(Some("0,1001")).unwrap_err();
        assert!(err.contains("must be positive"));
    }
}
