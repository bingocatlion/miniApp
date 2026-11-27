//! SQL 仓储统一入口
//!
//! - `diesel-backend`：PostgreSQL Diesel 实现
//! - `sqlite-backend` / `mysql-backend`：使用同一套 Diesel 仓储实现（非 runtime 适配）

#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod admin_bot_account;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod admin_log;
#[cfg(feature = "diesel-backend")]
mod auth_refresh_session;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod authorization_policy_postgres;
#[cfg(feature = "diesel-backend")]
mod casbin;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod chat_channel;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod contact;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod contact_request;
#[cfg(feature = "diesel-backend")]
pub mod device_binding;
#[cfg(feature = "diesel-backend")]
pub mod device_certificate_keys;
#[cfg(feature = "diesel-backend")]
pub(crate) mod device_certificate_status;
#[cfg(feature = "diesel-backend")]
pub mod device_key;
#[cfg(feature = "im")]
mod device_profile;
#[cfg(feature = "diesel-backend")]
pub mod device_session;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod device_token_endpoint;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod dialog;
#[cfg(feature = "diesel-backend")]
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
mod document;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod envelope_dialogs;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub mod envelope_difference;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod envelope_history;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub mod envelope_inbox;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod envelope_read;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub(crate) mod envelope_send;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod envelope_state;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub mod envelope_sync;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod feed_interaction;
#[cfg(feature = "diesel-backend")]
mod file;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub(crate) mod group_membership;
#[cfg(feature = "diesel-backend")]
pub mod host_app;
#[cfg(feature = "diesel-backend")]
pub mod host_session;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod join_request;
#[cfg(feature = "diesel-backend")]
pub mod launch_ticket;
#[cfg(feature = "diesel-backend")]
mod like_utils;
#[cfg(feature = "diesel-backend")]
pub mod manifest_token;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod matchmaking;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod matchmaking_template;
#[cfg(feature = "diesel-backend")]
mod menu;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub(crate) mod message;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod message_visibility;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod moderation_keyword;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod moderation_report_outbox;
#[cfg(feature = "diesel-backend")]
pub(crate) mod oauth_jwks;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub(crate) mod peer_certificate_binding;
#[cfg(feature = "diesel-backend")]
pub mod release_snapshot;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
mod report;
#[cfg(feature = "diesel-backend")]
mod revocation;
pub(crate) mod sdk_authorize;
pub(crate) mod sdk_token;
#[cfg(feature = "tenant-audit")]
pub mod sql_audit;
#[cfg(feature = "diesel-backend")]
pub mod subject_mapping;
#[cfg(feature = "diesel-backend")]
mod tenant;
#[cfg(feature = "diesel-backend")]
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
mod tenant_app_mapping;
#[cfg(feature = "diesel-backend")]
pub(crate) mod tenant_inbox;
#[cfg(feature = "diesel-backend")]
pub mod tenant_tx;
#[cfg(feature = "diesel-backend")]
pub mod terminal_user;
#[cfg(feature = "diesel-backend")]
pub mod upload_session;
#[cfg(feature = "diesel-backend")]
mod user;

#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use admin_bot_account::DieselAdminBotAccountRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use admin_log::DieselAdminLogRepository;
#[cfg(feature = "diesel-backend")]
pub use auth_refresh_session::DieselAuthRefreshSessionRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use authorization_policy_postgres::{
    PostgresAuthorizationPolicyEventOutboxRepository, PostgresAuthorizationPolicyRepository,
};
#[cfg(feature = "diesel-backend")]
pub use casbin::DieselCasbinRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use chat_channel::{
    DieselChannelParticipantRepository, DieselChannelRepository, DieselChatParticipantRepository,
    DieselChatRepository, DieselForumTopicRepository,
};
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use contact::DieselContactRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use contact_request::DieselContactRequestRepository;
#[cfg(feature = "im")]
pub use device_profile::DieselDeviceProfileRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use device_token_endpoint::DieselDeviceTokenEndpointRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use dialog::DieselDialogRepository;
#[cfg(feature = "diesel-backend")]
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
pub use document::DieselDocumentRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use feed_interaction::DieselFeedInteractionRepository;
#[cfg(feature = "diesel-backend")]
pub use file::DieselFileRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use group_membership::DieselGroupMembershipRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use join_request::DieselJoinRequestRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use matchmaking::DieselMatchmakingRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use matchmaking_template::DieselMatchmakingTemplateRepository;
#[cfg(feature = "diesel-backend")]
pub use menu::DieselMenuRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use message::DieselMessageRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use message_visibility::DieselMessageVisibilityRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use moderation_keyword::DieselModerationKeywordRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use moderation_report_outbox::DieselModerationReportOutboxRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use report::DieselReportRepository;
#[cfg(feature = "diesel-backend")]
pub use tenant::DieselTenantRepository;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub use tenant_app_mapping::enable_host_im;
#[cfg(feature = "diesel-backend")]
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
pub use tenant_app_mapping::{legacy_ab_app_id, DieselTenantAppMappingRepository};
#[cfg(feature = "diesel-backend")]
pub use tenant_tx::{SystemScope, TenantTx};
#[cfg(feature = "diesel-backend")]
pub use user::DieselUserRepository;

#[cfg(all(test, feature = "diesel-backend"))]
mod tests {
    use super::*;

    /// 测试 Diesel PostgreSQL 连接
    #[test]
    fn test_diesel_backend_available() {
        // 这是一个基础测试来验证 Diesel 特性是否启用：本模块能编译即说明 Diesel backend 可用
    }

    /// 测试用户存储库实现
    #[test]
    fn test_diesel_user_repository_exists() {
        // 验证 DieselUserRepository 类型存在
        let type_name = std::any::type_name::<DieselUserRepository>();
        assert!(type_name.contains("DieselUserRepository"));
    }

    /// 测试租户存储库实现
    #[test]
    fn test_diesel_tenant_repository_exists() {
        let type_name = std::any::type_name::<DieselTenantRepository>();
        assert!(type_name.contains("DieselTenantRepository"));
    }

    /// 测试菜单存储库实现
    #[test]
    fn test_diesel_menu_repository_exists() {
        let type_name = std::any::type_name::<DieselMenuRepository>();
        assert!(type_name.contains("DieselMenuRepository"));
    }

    /// 测试 Casbin 规则存储库实现
    #[test]
    fn test_diesel_casbin_repository_exists() {
        let type_name = std::any::type_name::<DieselCasbinRepository>();
        assert!(type_name.contains("DieselCasbinRepository"));
    }

    /// 测试 Chat/Channel 相关存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_chat_channel_repositories_exist() {
        assert!(std::any::type_name::<DieselChatRepository>().contains("DieselChatRepository"));
        assert!(std::any::type_name::<DieselChatParticipantRepository>()
            .contains("DieselChatParticipantRepository"));
        assert!(
            std::any::type_name::<DieselChannelRepository>().contains("DieselChannelRepository")
        );
        assert!(std::any::type_name::<DieselChannelParticipantRepository>()
            .contains("DieselChannelParticipantRepository"));
        assert!(std::any::type_name::<DieselForumTopicRepository>()
            .contains("DieselForumTopicRepository"));
    }

    /// 测试文件存储库实现
    #[test]
    fn test_diesel_file_repository_exists() {
        let type_name = std::any::type_name::<DieselFileRepository>();
        assert!(type_name.contains("DieselFileRepository"));
    }

    /// 测试文档存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_document_repository_exists() {
        let type_name = std::any::type_name::<DieselDocumentRepository>();
        assert!(type_name.contains("DieselDocumentRepository"));
    }

    /// 测试入群申请存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_join_request_repository_exists() {
        let type_name = std::any::type_name::<DieselJoinRequestRepository>();
        assert!(type_name.contains("DieselJoinRequestRepository"));
    }

    /// 测试组局索引存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_matchmaking_repository_exists() {
        let type_name = std::any::type_name::<DieselMatchmakingRepository>();
        assert!(type_name.contains("DieselMatchmakingRepository"));
    }

    /// 测试组局模板存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_matchmaking_template_repository_exists() {
        let type_name = std::any::type_name::<DieselMatchmakingTemplateRepository>();
        assert!(type_name.contains("DieselMatchmakingTemplateRepository"));
    }

    /// 测试消息存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_message_repository_exists() {
        let type_name = std::any::type_name::<DieselMessageRepository>();
        assert!(type_name.contains("DieselMessageRepository"));
    }

    /// 测试举报存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_report_repository_exists() {
        let type_name = std::any::type_name::<DieselReportRepository>();
        assert!(type_name.contains("DieselReportRepository"));
    }

    /// 测试敏感词存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_moderation_keyword_repository_exists() {
        let type_name = std::any::type_name::<DieselModerationKeywordRepository>();
        assert!(type_name.contains("DieselModerationKeywordRepository"));
    }

    /// 测试联系人存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_contact_repository_exists() {
        let type_name = std::any::type_name::<DieselContactRepository>();
        assert!(type_name.contains("DieselContactRepository"));
    }

    /// 测试所有 Diesel 存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_diesel_all_repositories() {
        // 验证所有存储库实现都存在
        assert!(!std::any::type_name::<DieselUserRepository>().is_empty());
        assert!(!std::any::type_name::<DieselTenantRepository>().is_empty());
        assert!(!std::any::type_name::<DieselMenuRepository>().is_empty());
        assert!(!std::any::type_name::<DieselCasbinRepository>().is_empty());
        assert!(!std::any::type_name::<DieselChatRepository>().is_empty());
        assert!(!std::any::type_name::<DieselChatParticipantRepository>().is_empty());
        assert!(!std::any::type_name::<DieselChannelRepository>().is_empty());
        assert!(!std::any::type_name::<DieselChannelParticipantRepository>().is_empty());
        assert!(!std::any::type_name::<DieselForumTopicRepository>().is_empty());
        assert!(!std::any::type_name::<DieselFileRepository>().is_empty());
        assert!(!std::any::type_name::<DieselDocumentRepository>().is_empty());
        assert!(!std::any::type_name::<DieselMessageRepository>().is_empty());
        assert!(!std::any::type_name::<DieselModerationKeywordRepository>().is_empty());
        assert!(!std::any::type_name::<DieselReportRepository>().is_empty());
        assert!(!std::any::type_name::<DieselContactRepository>().is_empty());
        assert!(!std::any::type_name::<DieselJoinRequestRepository>().is_empty());
        assert!(!std::any::type_name::<DieselMatchmakingRepository>().is_empty());
        assert!(!std::any::type_name::<DieselMatchmakingTemplateRepository>().is_empty());
    }
}
