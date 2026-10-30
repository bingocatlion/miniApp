//! IM repository factories for [`DatabaseManager`] (feature `im`).
//!
//! backend-copy-plan §9: instead of stacking `im` cfgs on the backend cfgs inside the factory in
//! `repository/mod.rs`, the IM / social repository constructors live in this whole-file-gated module.

use std::sync::Arc;

use super::*;

impl DatabaseManager {
    fn observe_message_repository(
        &self,
        repository: Arc<dyn MessageRepository>,
    ) -> Arc<dyn MessageRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedMessageRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_dialog_repository(
        &self,
        repository: Arc<dyn dialog_repository::DialogRepository>,
    ) -> Arc<dyn dialog_repository::DialogRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedDialogRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_chat_repository(
        &self,
        repository: Arc<dyn ChatRepository>,
    ) -> Arc<dyn ChatRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedChatRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_chat_participant_repository(
        &self,
        repository: Arc<dyn ChatParticipantRepository>,
    ) -> Arc<dyn ChatParticipantRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedChatParticipantRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_contact_repository(
        &self,
        repository: Arc<dyn ContactRepository>,
    ) -> Arc<dyn ContactRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedContactRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_channel_repository(
        &self,
        repository: Arc<dyn ChannelRepository>,
    ) -> Arc<dyn ChannelRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedChannelRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_channel_participant_repository(
        &self,
        repository: Arc<dyn ChannelParticipantRepository>,
    ) -> Arc<dyn ChannelParticipantRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedChannelParticipantRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_join_request_repository(
        &self,
        repository: Arc<dyn JoinRequestRepository>,
    ) -> Arc<dyn JoinRequestRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedJoinRequestRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_matchmaking_repository(
        &self,
        repository: Arc<dyn MatchmakingRepository>,
    ) -> Arc<dyn MatchmakingRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedMatchmakingRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_matchmaking_template_repository(
        &self,
        repository: Arc<dyn MatchmakingTemplateRepository>,
    ) -> Arc<dyn MatchmakingTemplateRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedMatchmakingTemplateRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_report_repository(
        &self,
        repository: Arc<dyn ReportRepository>,
    ) -> Arc<dyn ReportRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedReportRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_moderation_keyword_repository(
        &self,
        repository: Arc<dyn ModerationKeywordRepository>,
    ) -> Arc<dyn ModerationKeywordRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedModerationKeywordRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_forum_topic_repository(
        &self,
        repository: Arc<dyn ForumTopicRepository>,
    ) -> Arc<dyn ForumTopicRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedForumTopicRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_feed_interaction_repository(
        &self,
        repository: Arc<dyn FeedInteractionRepository>,
    ) -> Arc<dyn FeedInteractionRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedFeedInteractionRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_admin_bot_account_repository(
        &self,
        repository: Arc<dyn AdminBotAccountRepository>,
    ) -> Arc<dyn AdminBotAccountRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedAdminBotAccountRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    #[cfg(feature = "scylla-backend")]
    fn scylla_state_storage(&self) -> Arc<scylla_impl::ScyllaChatChannelStateStorage> {
        Arc::new(scylla_impl::ScyllaChatChannelStateStorage::new(
            self.scylla_session.clone().unwrap(),
        ))
    }

    /// 获取管理后台机器人账号 Repository。
    pub fn admin_bot_account_repository(&self) -> Arc<dyn AdminBotAccountRepository> {
        let repository: Arc<dyn AdminBotAccountRepository> = match self.backend {
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaAdminBotAccountRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselAdminBotAccountRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            _ => panic!("Admin bot account repository backend not supported"),
        };
        self.observe_admin_bot_account_repository(repository)
    }

    /// Return the native authorization-policy aggregate for the configured
    /// backend. Callers use its aggregate operation, never a cache or an
    /// unrelated session repository, so an unsupported backend fails closed.
    pub fn authorization_policy_repository(&self) -> Arc<dyn AuthorizationPolicyRepository> {
        match self.backend {
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaAuthorizationPolicyRepository::new(
                    self.scylla_session
                        .clone()
                        .expect("Scylla session must exist"),
                ))
            }
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::PostgresAuthorizationPolicyRepository::new(
                    self.diesel_pool
                        .clone()
                        .expect("PostgreSQL pool must exist"),
                ))
            }
            _ => Arc::new(UnavailableAuthorizationPolicyRepository),
        }
    }

    /// Expose the concrete Scylla repair source only to the Scylla lifecycle
    /// worker. The generic policy trait intentionally does not pretend that
    /// every backend shares Scylla's durable queue protocol.
    #[cfg(feature = "scylla-backend")]
    pub fn scylla_authorization_policy_repair_repository(
        &self,
    ) -> Option<Arc<scylla_impl::ScyllaAuthorizationPolicyRepository>> {
        match self.backend {
            DatabaseBackend::ScyllaDB => self.scylla_session.clone().map(|session| {
                Arc::new(scylla_impl::ScyllaAuthorizationPolicyRepository::new(
                    session,
                ))
            }),
            _ => None,
        }
    }

    /// Return the native durable authorization-policy event outbox when its
    /// policy aggregate creates the intent in the same transaction.
    ///
    /// Only backends with a transactional aggregate and native recovery are exposed.
    pub fn authorization_policy_event_outbox_repository(
        &self,
    ) -> Option<Arc<dyn AuthorizationPolicyEventOutboxRepository>> {
        match self.backend {
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => self.scylla_session.clone().map(|session| {
                Arc::new(scylla_impl::ScyllaAuthorizationPolicyEventOutboxRepository::new(session))
                    as Arc<dyn AuthorizationPolicyEventOutboxRepository>
            }),
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => self.diesel_pool.clone().map(|pool| {
                let repository = diesel_impl::PostgresAuthorizationPolicyRepository::new(pool);
                Arc::new(repository.policy_event_outbox_repository())
                    as Arc<dyn AuthorizationPolicyEventOutboxRepository>
            }),
            _ => None,
        }
    }

    /// Return the native durable queue for natural authorization-policy expiry.
    pub fn authorization_policy_expiry_repository(
        &self,
    ) -> Option<Arc<dyn AuthorizationPolicyExpiryRepository>> {
        match self.backend {
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => self.scylla_session.clone().map(|session| {
                Arc::new(scylla_impl::ScyllaAuthorizationPolicyExpiryRepository::new(
                    session,
                )) as Arc<dyn AuthorizationPolicyExpiryRepository>
            }),
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => self.diesel_pool.clone().map(|pool| {
                let repository = diesel_impl::PostgresAuthorizationPolicyRepository::new(pool);
                Arc::new(repository.policy_expiry_repository())
                    as Arc<dyn AuthorizationPolicyExpiryRepository>
            }),
            _ => None,
        }
    }

    /// Return the native device-profile repository for the active backend.
    ///
    /// This placeholder deliberately fails closed until every configured
    /// backend has a native DeviceProfileRepository implementation.
    pub fn device_profile_repository(
        &self,
    ) -> Result<Arc<dyn DeviceProfileRepository>, RepositoryError> {
        match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => self
                .diesel_pool
                .clone()
                .map(|pool| {
                    Arc::new(diesel_impl::DieselDeviceProfileRepository::new(pool))
                        as Arc<dyn DeviceProfileRepository>
                })
                .ok_or_else(|| {
                    RepositoryError::Configuration(
                        "PostgreSQL device-profile pool is not initialized".into(),
                    )
                }),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => self
                .scylla_session
                .clone()
                .map(|session| {
                    Arc::new(scylla_impl::ScyllaDeviceProfileRepository::new(session))
                        as Arc<dyn DeviceProfileRepository>
                })
                .ok_or_else(|| {
                    RepositoryError::Configuration(
                        "ScyllaDB device-profile session is not initialized".into(),
                    )
                }),
            backend => Err(RepositoryError::Configuration(format!(
                "Device-profile repository backend {backend:?} is not implemented"
            ))),
        }
    }

    /// Return the native device-token endpoint repository for the active backend.
    ///
    /// This aggregate contains encrypted endpoint material, owner relations, and
    /// durable invalidation intents, so every runtime backend must provide a
    /// native transaction boundary or fail closed.
    pub fn device_token_endpoint_repository(
        &self,
    ) -> Result<Arc<dyn DeviceTokenEndpointRepository>, RepositoryError> {
        match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => self
                .diesel_pool
                .clone()
                .map(|pool| {
                    Arc::new(diesel_impl::DieselDeviceTokenEndpointRepository::new(pool))
                        as Arc<dyn DeviceTokenEndpointRepository>
                })
                .ok_or_else(|| {
                    RepositoryError::Configuration(
                        "PostgreSQL device-token endpoint pool is not initialized".into(),
                    )
                }),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => self
                .scylla_session
                .clone()
                .map(|session| {
                    Arc::new(scylla_impl::ScyllaDeviceTokenEndpointRepository::new(
                        session,
                    )) as Arc<dyn DeviceTokenEndpointRepository>
                })
                .ok_or_else(|| {
                    RepositoryError::Configuration(
                        "ScyllaDB device-token endpoint session is not initialized".into(),
                    )
                }),
            backend => Err(RepositoryError::Configuration(format!(
                "Device-token endpoint repository backend {backend:?} is not enabled"
            ))),
        }
    }

    /// 获取群聊 Repository
    pub fn chat_repository(&self) -> Arc<dyn ChatRepository> {
        let repository: Arc<dyn ChatRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselChatRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaChatRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Chat repository backend not supported"),
        };
        self.observe_chat_repository(repository)
    }

    /// 获取群成员 Repository
    pub fn chat_participant_repository(&self) -> Arc<dyn ChatParticipantRepository> {
        let repository: Arc<dyn ChatParticipantRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselChatParticipantRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaChatParticipantRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            _ => panic!("Chat participant repository backend not supported"),
        };
        self.observe_chat_participant_repository(repository)
    }

    /// 获取联系人关系 Repository
    pub fn contact_repository(&self) -> Arc<dyn ContactRepository> {
        let repository: Arc<dyn ContactRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselContactRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaContactRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Contact repository backend not supported"),
        };
        self.observe_contact_repository(repository)
    }

    /// 获取资讯流互动 Repository（基于频道消息）
    pub fn feed_interaction_repository(&self) -> Arc<dyn FeedInteractionRepository> {
        let repository: Arc<dyn FeedInteractionRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselFeedInteractionRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaFeedInteractionRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            _ => panic!("Feed interaction repository backend not supported"),
        };
        self.observe_feed_interaction_repository(repository)
    }

    /// 获取频道 Repository
    pub fn channel_repository(&self) -> Arc<dyn ChannelRepository> {
        let repository: Arc<dyn ChannelRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselChannelRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaChannelRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Channel repository backend not supported"),
        };
        self.observe_channel_repository(repository)
    }

    /// 获取频道成员 Repository
    pub fn channel_participant_repository(&self) -> Arc<dyn ChannelParticipantRepository> {
        let repository: Arc<dyn ChannelParticipantRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::DieselChannelParticipantRepository::new(
                    self.diesel_pool.clone().unwrap(),
                ))
            }
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaChannelParticipantRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            _ => panic!("Channel participant repository backend not supported"),
        };
        self.observe_channel_participant_repository(repository)
    }

    /// 获取论坛话题 Repository
    pub fn forum_topic_repository(&self) -> Arc<dyn ForumTopicRepository> {
        let repository: Arc<dyn ForumTopicRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselForumTopicRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaForumTopicRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Forum topic repository backend not supported"),
        };
        self.observe_forum_topic_repository(repository)
    }

    /// 获取频道入群申请 Repository
    pub fn join_request_repository(&self) -> Arc<dyn JoinRequestRepository> {
        let repository: Arc<dyn JoinRequestRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselJoinRequestRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaJoinRequestRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Join request repository backend not supported"),
        };
        self.observe_join_request_repository(repository)
    }

    /// 获取组局索引 Repository
    pub fn matchmaking_repository(&self) -> Arc<dyn MatchmakingRepository> {
        let repository: Arc<dyn MatchmakingRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselMatchmakingRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaMatchmakingRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Matchmaking repository backend not supported"),
        };
        self.observe_matchmaking_repository(repository)
    }

    /// 获取组局模板 Repository
    pub fn matchmaking_template_repository(&self) -> Arc<dyn MatchmakingTemplateRepository> {
        let repository: Arc<dyn MatchmakingTemplateRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::DieselMatchmakingTemplateRepository::new(
                    self.diesel_pool.clone().unwrap(),
                ))
            }
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaMatchmakingTemplateRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            _ => panic!("Matchmaking template repository backend not supported"),
        };
        self.observe_matchmaking_template_repository(repository)
    }

    /// 获取举报审核 Repository
    pub fn report_repository(&self) -> Arc<dyn ReportRepository> {
        let repository: Arc<dyn ReportRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselReportRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaReportRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Report repository backend not supported"),
        };
        self.observe_report_repository(repository)
    }

    /// Return the native report-and-intent transaction implementation when the
    /// selected backend has one. Callers must not fall back to `ReportRepository`
    /// because that would acknowledge reports without a durable event intent.
    pub fn moderation_report_outbox_repository(
        &self,
    ) -> Option<Arc<dyn ModerationReportOutboxRepository>> {
        match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Some(Arc::new(
                diesel_impl::DieselModerationReportOutboxRepository::new_postgres(
                    self.diesel_pool
                        .clone()
                        .expect("PostgreSQL pool must exist"),
                ),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Some(Arc::new(
                scylla_impl::ScyllaModerationReportOutboxRepository::new(
                    self.scylla_session
                        .clone()
                        .expect("ScyllaDB session must exist"),
                ),
            )),
            _ => None,
        }
    }

    /// 获取敏感词管理 Repository
    pub fn moderation_keyword_repository(&self) -> Arc<dyn ModerationKeywordRepository> {
        let repository: Arc<dyn ModerationKeywordRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::DieselModerationKeywordRepository::new(
                    self.diesel_pool.clone().unwrap(),
                ))
            }
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaModerationKeywordRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            _ => panic!("Moderation keyword repository backend not supported"),
        };
        self.observe_moderation_keyword_repository(repository)
    }

    /// 获取消息 Repository
    pub fn message_repository(&self) -> Arc<dyn MessageRepository> {
        let repository: Arc<dyn MessageRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselMessageRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaMessageRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Message repository backend not supported"),
        };
        self.observe_message_repository(repository)
    }

    /// 获取对话 Repository
    pub fn dialog_repository(&self) -> Arc<dyn dialog_repository::DialogRepository> {
        let repository: Arc<dyn dialog_repository::DialogRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselDialogRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaDialogRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Dialog repository backend not supported for this configuration"),
        };
        self.observe_dialog_repository(repository)
    }

    fn observe_admin_log_repository(
        &self,
        repository: Arc<dyn AdminLogRepository>,
    ) -> Arc<dyn AdminLogRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedAdminLogRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    /// 获取管理操作日志 Repository
    pub fn admin_log_repository(&self) -> Arc<dyn AdminLogRepository> {
        let repository: Arc<dyn AdminLogRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselAdminLogRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaAdminLogRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("AdminLog repository backend not supported"),
        };
        self.observe_admin_log_repository(repository)
    }
}
