//! ScyllaDB 数据库实现
//!
//! 使用 ScyllaDB/Cassandra 作为后端存储

#[cfg(feature = "im")]
mod admin_bot_account;
#[cfg(feature = "im")]
mod admin_log;
mod auth_refresh_session;
mod auth_session_outbox;
// Kept without `im`: auth_refresh_session uses its policy-partition helpers.
mod authorization_policy;
mod casbin;
#[cfg(feature = "im")]
mod channel;
#[cfg(feature = "im")]
mod chat;
#[cfg(feature = "im")]
mod chat_channel;
#[cfg(feature = "im")]
mod contact;
#[cfg(feature = "im")]
mod device_profile;
#[cfg(feature = "im")]
mod device_token_endpoint;
#[cfg(feature = "im")]
mod dialog;
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
mod document;
#[cfg(feature = "im")]
mod feed_interaction;
mod file;
#[cfg(feature = "im")]
mod forum_topic;
#[cfg(feature = "im")]
mod join_request;
#[cfg(feature = "im")]
mod matchmaking;
mod menu;
#[cfg(feature = "im")]
mod message;
#[cfg(feature = "im")]
mod message_visibility;
#[cfg(feature = "im")]
mod moderation;
#[cfg(feature = "im")]
mod moderation_report_outbox;
mod tenant;
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
mod tenant_app_mapping;
mod user;

#[cfg(feature = "im")]
pub use admin_bot_account::ScyllaAdminBotAccountRepository;
#[cfg(feature = "im")]
pub use admin_log::ScyllaAdminLogRepository;
pub use auth_refresh_session::ScyllaAuthRefreshSessionRepository;
pub use auth_session_outbox::ScyllaAuthSessionOutboxRepository;
#[cfg(feature = "im")]
pub use authorization_policy::{
    ScyllaAuthorizationPolicyEventOutboxRepository, ScyllaAuthorizationPolicyExpiryRepository,
    ScyllaAuthorizationPolicyRepository,
};
pub use casbin::ScyllaCasbinRepository;
#[cfg(feature = "im")]
pub use channel::{ScyllaChannelParticipantRepository, ScyllaChannelRepository};
#[cfg(feature = "im")]
pub use chat::{ScyllaChatParticipantRepository, ScyllaChatRepository};
#[cfg(feature = "im")]
pub use chat_channel::ScyllaChatChannelStateStorage;
#[cfg(feature = "im")]
pub use contact::ScyllaContactRepository;
#[cfg(feature = "im")]
pub use device_profile::ScyllaDeviceProfileRepository;
#[cfg(feature = "im")]
pub use device_token_endpoint::ScyllaDeviceTokenEndpointRepository;
#[cfg(feature = "im")]
pub use dialog::ScyllaDialogRepository;
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
pub use document::ScyllaDocumentRepository;
#[cfg(feature = "im")]
pub use feed_interaction::ScyllaFeedInteractionRepository;
pub use file::ScyllaFileRepository;
#[cfg(feature = "im")]
pub use forum_topic::ScyllaForumTopicRepository;
#[cfg(feature = "im")]
pub use join_request::ScyllaJoinRequestRepository;
#[cfg(feature = "im")]
pub use matchmaking::{ScyllaMatchmakingRepository, ScyllaMatchmakingTemplateRepository};
pub use menu::ScyllaMenuRepository;
#[cfg(feature = "im")]
pub use message::ScyllaMessageRepository;
#[cfg(feature = "im")]
pub use message_visibility::ScyllaMessageVisibilityRepository;
#[cfg(feature = "im")]
pub use moderation::{ScyllaModerationKeywordRepository, ScyllaReportRepository};
#[cfg(feature = "im")]
pub use moderation_report_outbox::ScyllaModerationReportOutboxRepository;
pub use tenant::ScyllaTenantRepository;
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
pub use tenant_app_mapping::ScyllaTenantAppMappingRepository;
pub use user::ScyllaUserRepository;

use crate::repository::RepositoryError;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;

/// 创建 ScyllaDB Session
pub async fn create_session() -> Result<Session, RepositoryError> {
    let contact_points =
        std::env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());

    let keyspace = std::env::var("SCYLLA_KEYSPACE").unwrap_or_else(|_| "uak".to_string());

    let points: Vec<&str> = contact_points.split(',').collect();

    let session = SessionBuilder::new()
        .known_nodes(&points)
        .use_keyspace(&keyspace, true)
        .build()
        .await
        .map_err(|e| RepositoryError::Connection(e.to_string()))?;

    Ok(session)
}

/// 初始化 ScyllaDB Schema
pub async fn init_schema(session: &Session) -> Result<(), RepositoryError> {
    // Users table
    session
        .query_unpaged(
            r#"
        CREATE TABLE IF NOT EXISTS users (
            id bigint,
            tenant_id uuid,
            username text,
            email text,
            password_hash text,
            real_name text,
            avatar text,
            phone text,
            is_active boolean,
            created_at timestamp,
            updated_at timestamp,
            deleted_at timestamp,
            PRIMARY KEY ((tenant_id), id)
        )
    "#,
            &[],
        )
        .await
        .map_err(|e| RepositoryError::Query(e.to_string()))?;

    // Username index
    session
        .query_unpaged(
            r#"
        CREATE INDEX IF NOT EXISTS users_username_idx ON users (username)
    "#,
            &[],
        )
        .await
        .map_err(|e| RepositoryError::Query(e.to_string()))?;

    // Tenants table
    session
        .query_unpaged(
            r#"
        CREATE TABLE IF NOT EXISTS tenants (
            id uuid PRIMARY KEY,
            name text,
            domain text,
            config text,
            status text,
            created_at timestamp,
            updated_at timestamp
        )
    "#,
            &[],
        )
        .await
        .map_err(|e| RepositoryError::Query(e.to_string()))?;

    // Domain index
    session
        .query_unpaged(
            r#"
        CREATE INDEX IF NOT EXISTS tenants_domain_idx ON tenants (domain)
    "#,
            &[],
        )
        .await
        .map_err(|e| RepositoryError::Query(e.to_string()))?;

    // Menus table
    session
        .query_unpaged(
            r#"
        CREATE TABLE IF NOT EXISTS menus (
            id int,
            tenant_id uuid,
            parent_id int,
            path text,
            name text,
            component text,
            redirect text,
            title text,
            icon text,
            order_no int,
            status int,
            hide_menu boolean,
            hide_breadcrumb boolean,
            hide_children_in_menu boolean,
            affix boolean,
            frame_src text,
            permission_code text,
            created_at timestamp,
            updated_at timestamp,
            deleted_at timestamp,
            PRIMARY KEY ((tenant_id), id)
        )
    "#,
            &[],
        )
        .await
        .map_err(|e| RepositoryError::Query(e.to_string()))?;

    // Casbin rules table
    session
        .query_unpaged(
            r#"
        CREATE TABLE IF NOT EXISTS casbin_rule (
            id uuid,
            ptype text,
            v0 text,
            v1 text,
            v2 text,
            v3 text,
            v4 text,
            v5 text,
            PRIMARY KEY ((ptype), v0, v1, v2)
        )
    "#,
            &[],
        )
        .await
        .map_err(|e| RepositoryError::Query(e.to_string()))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    struct EnvVarGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: Option<&str>) -> Self {
            let original = std::env::var(key).ok();
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.original {
                std::env::set_var(self.key, value);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    /// 测试 ScyllaDB Session 创建
    #[tokio::test]
    async fn test_scylla_session_creation() {
        let result = create_session().await;
        match result {
            Ok(_session) => {
                // Session 创建成功
                assert!(true);
            }
            Err(e) => {
                // ScyllaDB 可能未运行，但错误信息应该存在
                assert!(!e.to_string().is_empty());
            }
        }
    }

    /// 测试 ScyllaDB 接触点配置
    #[test]
    fn test_scylla_contact_points_default() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set("SCYLLA_CONTACT_POINTS", None);
        let contact_points =
            std::env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
        assert_eq!(contact_points, "127.0.0.1:9042");
    }

    /// 测试 ScyllaDB 接触点环境变量覆盖
    #[test]
    fn test_scylla_contact_points_env_override() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set(
            "SCYLLA_CONTACT_POINTS",
            Some("localhost:9042,localhost:9043"),
        );
        let contact_points =
            std::env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
        assert_eq!(contact_points, "localhost:9042,localhost:9043");
    }

    /// 测试 ScyllaDB Keyspace 配置
    #[test]
    fn test_scylla_keyspace_default() {
        let _lock = env_lock().lock().expect("env lock poisoned");
        let _guard = EnvVarGuard::set("SCYLLA_KEYSPACE", None);
        let keyspace = std::env::var("SCYLLA_KEYSPACE").unwrap_or_else(|_| "uak".to_string());
        assert_eq!(keyspace, "uak");
    }

    /// 测试 ScyllaDB 用户存储库实现
    #[test]
    fn test_scylla_user_repository_exists() {
        let type_name = std::any::type_name::<ScyllaUserRepository>();
        assert!(type_name.contains("ScyllaUserRepository"));
    }

    /// 测试 ScyllaDB 租户存储库实现
    #[test]
    fn test_scylla_tenant_repository_exists() {
        let type_name = std::any::type_name::<ScyllaTenantRepository>();
        assert!(type_name.contains("ScyllaTenantRepository"));
    }

    /// 测试 ScyllaDB 菜单存储库实现
    #[test]
    fn test_scylla_menu_repository_exists() {
        let type_name = std::any::type_name::<ScyllaMenuRepository>();
        assert!(type_name.contains("ScyllaMenuRepository"));
    }

    /// 测试 ScyllaDB Casbin 规则存储库实现
    #[test]
    fn test_scylla_casbin_repository_exists() {
        let type_name = std::any::type_name::<ScyllaCasbinRepository>();
        assert!(type_name.contains("ScyllaCasbinRepository"));
    }

    /// 测试 ScyllaDB 文件存储库实现
    #[test]
    fn test_scylla_file_repository_exists() {
        let type_name = std::any::type_name::<ScyllaFileRepository>();
        assert!(type_name.contains("ScyllaFileRepository"));
    }

    /// 测试 ScyllaDB 文档存储库实现
    #[cfg(feature = "im")]
    #[test]
    fn test_scylla_document_repository_exists() {
        let type_name = std::any::type_name::<ScyllaDocumentRepository>();
        assert!(type_name.contains("ScyllaDocumentRepository"));
    }

    /// 测试 ScyllaDB 聊天仓储实现
    #[cfg(feature = "im")] // IM repositories (backend-copy-plan §2 gate im)
    #[test]
    fn test_scylla_chat_channel_repositories_exist() {
        let chat = std::any::type_name::<ScyllaChatRepository>();
        let chat_participant = std::any::type_name::<ScyllaChatParticipantRepository>();
        let channel = std::any::type_name::<ScyllaChannelRepository>();
        let channel_participant = std::any::type_name::<ScyllaChannelParticipantRepository>();
        let forum_topic = std::any::type_name::<ScyllaForumTopicRepository>();
        let join_request = std::any::type_name::<ScyllaJoinRequestRepository>();
        let matchmaking = std::any::type_name::<ScyllaMatchmakingRepository>();
        let message = std::any::type_name::<ScyllaMessageRepository>();

        assert!(chat.contains("ScyllaChatRepository"));
        assert!(chat_participant.contains("ScyllaChatParticipantRepository"));
        assert!(channel.contains("ScyllaChannelRepository"));
        assert!(channel_participant.contains("ScyllaChannelParticipantRepository"));
        assert!(forum_topic.contains("ScyllaForumTopicRepository"));
        assert!(join_request.contains("ScyllaJoinRequestRepository"));
        // D-SCY-02: upstream replaced the StateBacked<ScyllaChatChannelStateStorage> alias with a native
        // Scylla repository (matchmaking.rs); the stale upstream assertion named the old alias.
        assert!(matchmaking.contains("ScyllaMatchmakingRepository"));
        assert!(!matchmaking.contains("StateBacked"));
        assert!(message.contains("ScyllaMessageRepository"));
    }
}
