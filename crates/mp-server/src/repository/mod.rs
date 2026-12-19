#![allow(dead_code)]

//! 数据库抽象层模块
//!
//! 提供统一的 Repository trait，支持多种数据库后端：
//! - Diesel (PostgreSQL) - 默认
//! - ScyllaDB
//! - MongoDB
//! - FoundationDB

pub mod auth_session_outbox;
// Scylla auth-session storage shares the policy partition, so scylla-backend needs these traits too.
#[cfg(any(feature = "im", feature = "scylla-backend"))]
pub mod authorization_policy_event_outbox;
// Scylla auth-session storage shares the policy partition, so scylla-backend needs these traits too.
#[cfg(any(feature = "im", feature = "scylla-backend"))]
pub mod authorization_policy_expiry;
#[cfg(feature = "im")]
pub mod chat_channel_entities;
#[cfg(feature = "im")]
pub mod chat_channel_traits;
#[cfg(feature = "im")]
pub mod device_token_endpoint;
#[cfg(feature = "im")]
pub mod dialog_repository;
pub mod entities;
mod error;
#[cfg(feature = "diesel-backend")]
mod host_app;
#[cfg(feature = "im")]
pub mod im_extension_traits;
#[cfg(feature = "im")]
pub mod moderation_report_outbox;
mod observed;
#[cfg(feature = "im")]
pub mod state_backed_chat_channel;
pub mod traits;

#[cfg(feature = "diesel-backend")]
pub mod diesel_impl;

#[cfg(feature = "scylla-backend")]
pub mod scylla_impl;

// IM 仓储工厂方法（整文件 gate im，backend-copy-plan §9）
#[cfg(feature = "im")]
mod im_factory;

#[cfg(all(test, feature = "im"))]
pub mod mock_message_repository;

pub use auth_session_outbox::*;
// Scylla auth-session storage shares the policy partition, so scylla-backend needs these traits too.
#[cfg(any(feature = "im", feature = "scylla-backend"))]
pub use authorization_policy_event_outbox::*;
// Scylla auth-session storage shares the policy partition, so scylla-backend needs these traits too.
#[cfg(any(feature = "im", feature = "scylla-backend"))]
pub use authorization_policy_expiry::*;
#[allow(unused_imports)]
#[cfg(feature = "im")]
pub use chat_channel_entities::*;
#[cfg(feature = "im")]
pub use chat_channel_traits::*;
#[cfg(feature = "im")]
pub use device_token_endpoint::*;
#[cfg(feature = "im")]
pub use dialog_repository::*;
pub use entities::*;
pub use error::*;
#[cfg(feature = "diesel-backend")]
pub use host_app::*;
#[cfg(feature = "im")]
pub use im_extension_traits::*;
#[cfg(feature = "im")]
pub use moderation_report_outbox::*;
pub use observed::*;
pub use traits::*;

pub(crate) mod casbin_catalog;

use async_trait::async_trait;
use std::sync::Arc;

use crate::monitoring::SystemMetrics;

/// 数据库后端类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseBackend {
    Diesel,
    ScyllaDB,
    MongoDB,
    FoundationDB,
    MySql,
    Sqlite,
}

impl DatabaseBackend {
    // Inherent parser kept for existing callers; a FromStr impl would change its signature/import requirements.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "diesel" | "postgres" | "postgresql" => Some(Self::Diesel),
            "scylla" | "scylladb" | "cassandra" => Some(Self::ScyllaDB),
            "mongo" | "mongodb" => Some(Self::MongoDB),
            "fdb" | "foundationdb" => Some(Self::FoundationDB),
            "mysql" | "mariadb" => Some(Self::MySql),
            "sqlite" | "sqlite3" => Some(Self::Sqlite),
            _ => None,
        }
    }

    pub fn metric_label(self) -> &'static str {
        match self {
            Self::Diesel => "postgres",
            Self::ScyllaDB => "scylladb",
            Self::MongoDB => "mongodb",
            Self::FoundationDB => "foundationdb",
            Self::MySql => "mysql",
            Self::Sqlite => "sqlite",
        }
    }
}

fn runtime_backend_hint() -> &'static str {
    "Supported runtime DATABASE_BACKEND: diesel/postgres/postgresql, scylla/scylladb/cassandra, mongo/mongodb, fdb/foundationdb, mysql/mariadb, sqlite/sqlite3."
}

#[derive(Clone)]
pub struct DelegatingCasbinRepository {
    inner: Arc<dyn CasbinRepository>,
}

impl DelegatingCasbinRepository {
    pub fn new(inner: Arc<dyn CasbinRepository>) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl CasbinRepository for DelegatingCasbinRepository {
    async fn get_roles_for_user(
        &self,
        user_id: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.inner.get_roles_for_user(user_id, domain).await
    }

    async fn add_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.inner.add_role_for_user(user_id, role, domain).await
    }

    async fn remove_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.inner.remove_role_for_user(user_id, role, domain).await
    }

    async fn load_policies(&self) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.inner.load_policies().await
    }

    async fn save_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.inner.save_policy(rule).await
    }

    async fn save_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.inner.save_policies(rules).await
    }

    async fn remove_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.inner.remove_policy(rule).await
    }

    async fn remove_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.inner.remove_policies(rules).await
    }

    async fn clear_policies(&self) -> Result<(), RepositoryError> {
        self.inner.clear_policies().await
    }

    async fn remove_filtered_policies(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: Vec<String>,
    ) -> Result<(), RepositoryError> {
        self.inner
            .remove_filtered_policies(ptype, field_index, field_values)
            .await
    }

    async fn find_policies(
        &self,
        filter: CasbinFilter,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.inner.find_policies(filter).await
    }

    async fn get_roles_in_domain(&self, domain: &str) -> Result<Vec<String>, RepositoryError> {
        self.inner.get_roles_in_domain(domain).await
    }

    async fn get_users_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.inner.get_users_for_role(role, domain).await
    }

    async fn has_policy(&self, rule: &CasbinRule) -> Result<bool, RepositoryError> {
        self.inner.has_policy(rule).await
    }

    async fn get_policies_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.inner.get_policies_for_role(role, domain).await
    }
}

/// 数据库连接管理器
///
/// 根据配置创建对应的 Repository 实现
pub struct DatabaseManager {
    backend: DatabaseBackend,
    system_metrics: Option<Arc<SystemMetrics>>,
    #[cfg(feature = "diesel-backend")]
    diesel_pool: Option<crate::db::DbPool>,
    #[cfg(feature = "scylla-backend")]
    scylla_session: Option<Arc<scylla::client::session::Session>>,
}

impl DatabaseManager {
    /// 根据环境变量创建数据库管理器
    pub async fn from_env() -> Result<Self, RepositoryError> {
        let backend_str =
            std::env::var("DATABASE_BACKEND").unwrap_or_else(|_| "diesel".to_string());

        let backend = match DatabaseBackend::from_str(&backend_str) {
            Some(backend) => backend,
            None => {
                return Err(RepositoryError::Configuration(format!(
                    "Unknown database backend: {}. {}",
                    backend_str,
                    runtime_backend_hint()
                )));
            }
        };

        let mut manager = Self {
            backend,
            system_metrics: None,
            #[cfg(feature = "diesel-backend")]
            diesel_pool: None,
            #[cfg(feature = "scylla-backend")]
            scylla_session: None,
        };

        match backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => match crate::db::establish_connection_pool() {
                Ok(p) => manager.diesel_pool = Some(p),
                Err(e) => {
                    return Err(RepositoryError::Connection(format!(
                        "Failed to create diesel pool: {}",
                        e
                    )));
                }
            },
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                manager.scylla_session = Some(Arc::new(scylla_impl::create_session().await?));
            }
            _ => {
                return Err(RepositoryError::Configuration(format!(
                    "Backend {:?} is not enabled in features",
                    backend
                )));
            }
        }

        Ok(manager)
    }

    /// PostgreSQL (diesel) manager over an existing pool, e.g. a test's throwaway database; `from_env` builds the
    /// pool from `DATABASE_URL` instead.
    #[cfg(feature = "diesel-backend")]
    pub fn with_diesel_pool(pool: crate::db::DbPool) -> Self {
        Self {
            backend: DatabaseBackend::Diesel,
            system_metrics: None,
            diesel_pool: Some(pool),
            #[cfg(feature = "scylla-backend")]
            scylla_session: None,
        }
    }

    /// ScyllaDB manager over an existing keyspace session.
    #[cfg(feature = "scylla-backend")]
    pub fn with_scylla_session(session: Arc<scylla::client::session::Session>) -> Self {
        Self {
            backend: DatabaseBackend::ScyllaDB,
            system_metrics: None,
            #[cfg(feature = "diesel-backend")]
            diesel_pool: None,
            scylla_session: Some(session),
        }
    }

    /// 当前激活的数据库后端
    pub fn backend(&self) -> DatabaseBackend {
        self.backend
    }

    pub fn set_system_metrics(&mut self, system_metrics: Arc<SystemMetrics>) {
        #[cfg(feature = "diesel-backend")]
        crate::db::attach_system_metrics(Arc::clone(&system_metrics));
        self.system_metrics = Some(system_metrics);
    }

    fn observe_user_repository(
        &self,
        repository: Arc<dyn UserRepository>,
    ) -> Arc<dyn UserRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedUserRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_file_repository(
        &self,
        repository: Arc<dyn FileRepository>,
    ) -> Arc<dyn FileRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedFileRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    #[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
    fn observe_document_repository(
        &self,
        repository: Arc<dyn DocumentRepository>,
    ) -> Arc<dyn DocumentRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedDocumentRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_tenant_repository(
        &self,
        repository: Arc<dyn TenantRepository>,
    ) -> Arc<dyn TenantRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedTenantRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    #[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
    fn observe_tenant_app_mapping_repository(
        &self,
        repository: Arc<dyn TenantAppMappingRepository>,
    ) -> Arc<dyn TenantAppMappingRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedTenantAppMappingRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_menu_repository(
        &self,
        repository: Arc<dyn MenuRepository>,
    ) -> Arc<dyn MenuRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedMenuRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_auth_refresh_session_repository(
        &self,
        repository: Arc<dyn AuthRefreshSessionRepository>,
    ) -> Arc<dyn AuthRefreshSessionRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedAuthRefreshSessionRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    fn observe_casbin_repository(
        &self,
        repository: Arc<dyn CasbinRepository>,
    ) -> Arc<dyn CasbinRepository> {
        match &self.system_metrics {
            Some(metrics) => Arc::new(ObservedCasbinRepository::new(
                repository,
                self.backend.metric_label(),
                Arc::clone(metrics),
            )),
            None => repository,
        }
    }

    #[cfg(test)]
    fn new_for_observability_test(
        backend: DatabaseBackend,
        system_metrics: Option<Arc<SystemMetrics>>,
    ) -> Self {
        Self {
            backend,
            system_metrics,
            #[cfg(feature = "diesel-backend")]
            diesel_pool: None,
            #[cfg(feature = "scylla-backend")]
            scylla_session: None,
        }
    }

    /// 获取用户 Repository
    pub fn user_repository(&self) -> Arc<dyn UserRepository> {
        let repository: Arc<dyn UserRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselUserRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaUserRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Backend not supported"),
        };
        self.observe_user_repository(repository)
    }

    /// 获取租户 Repository
    pub fn tenant_repository(&self) -> Arc<dyn TenantRepository> {
        let repository: Arc<dyn TenantRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselTenantRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaTenantRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Backend not supported"),
        };
        self.observe_tenant_repository(repository)
    }

    #[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
    /// 获取租户 app 映射 Repository。
    pub fn tenant_app_mapping_repository(&self) -> Arc<dyn TenantAppMappingRepository> {
        let repository: Arc<dyn TenantAppMappingRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::DieselTenantAppMappingRepository::new(
                    self.diesel_pool.clone().unwrap(),
                ))
            }
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaTenantAppMappingRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            _ => panic!("Tenant app mapping repository backend not supported"),
        };
        self.observe_tenant_app_mapping_repository(repository)
    }

    /// 获取认证 refresh token 会话 Repository。
    pub fn auth_refresh_session_repository(&self) -> Arc<dyn AuthRefreshSessionRepository> {
        let repository: Arc<dyn AuthRefreshSessionRepository> = match self.backend {
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaAuthRefreshSessionRepository::new(
                    self.scylla_session.clone().unwrap(),
                ))
            }
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::DieselAuthRefreshSessionRepository::new(
                    self.diesel_pool.clone().unwrap(),
                ))
            }
            _ => panic!("Auth refresh session repository backend not supported"),
        };
        self.observe_auth_refresh_session_repository(repository)
    }

    /// Return the native transactional outbox for authorization-session events.
    ///
    /// Backends without a native implementation deliberately receive the
    /// unavailable repository. Logout then fails closed instead of claiming a
    /// durable cross-node revocation that cannot be delivered.
    pub fn auth_session_outbox_repository(&self) -> Arc<dyn AuthSessionOutboxRepository> {
        match self.backend {
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                Arc::new(scylla_impl::ScyllaAuthSessionOutboxRepository::new(
                    self.scylla_session
                        .clone()
                        .expect("Scylla session must exist"),
                ))
            }
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => {
                Arc::new(diesel_impl::DieselAuthRefreshSessionRepository::new(
                    self.diesel_pool
                        .clone()
                        .expect("PostgreSQL pool must exist"),
                ))
            }
            _ => Arc::new(UnavailableAuthSessionOutboxRepository),
        }
    }

    /// 获取菜单 Repository
    pub fn menu_repository(&self) -> Arc<dyn MenuRepository> {
        let repository: Arc<dyn MenuRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselMenuRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaMenuRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Backend not supported"),
        };
        self.observe_menu_repository(repository)
    }

    /// 获取 Casbin Repository
    pub fn casbin_repository(&self) -> Arc<dyn CasbinRepository> {
        let repository: Arc<dyn CasbinRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselCasbinRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaCasbinRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Backend not supported"),
        };
        self.observe_casbin_repository(repository)
    }

    /// 获取文件 Repository
    pub fn file_repository(&self) -> Arc<dyn FileRepository> {
        let repository: Arc<dyn FileRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselFileRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaFileRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("File repository backend not supported"),
        };
        self.observe_file_repository(repository)
    }

    #[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
    /// 获取文档 Repository
    pub fn document_repository(&self) -> Arc<dyn DocumentRepository> {
        let repository: Arc<dyn DocumentRepository> = match self.backend {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel => Arc::new(diesel_impl::DieselDocumentRepository::new(
                self.diesel_pool.clone().unwrap(),
            )),
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => Arc::new(scylla_impl::ScyllaDocumentRepository::new(
                self.scylla_session.clone().unwrap(),
            )),
            _ => panic!("Document repository backend not supported"),
        };
        self.observe_document_repository(repository)
    }

    #[cfg(feature = "diesel-backend")]
    pub fn diesel_pool(&self) -> Option<&crate::db::DbPool> {
        self.diesel_pool.as_ref()
    }

    #[cfg(feature = "scylla-backend")]
    pub fn scylla_session(&self) -> Option<Arc<scylla::client::session::Session>> {
        self.scylla_session.clone()
    }
}

// Test-only: std Mutex guards serialize env/fixture state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
#[cfg(test)]
mod backend_selection_tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn database_backend_from_str_accepts_runtime_aliases() {
        assert_eq!(
            DatabaseBackend::from_str("postgres"),
            Some(DatabaseBackend::Diesel)
        );
        assert_eq!(
            DatabaseBackend::from_str("scylla"),
            Some(DatabaseBackend::ScyllaDB)
        );
        assert_eq!(
            DatabaseBackend::from_str("mongodb"),
            Some(DatabaseBackend::MongoDB)
        );
        assert_eq!(
            DatabaseBackend::from_str("foundationdb"),
            Some(DatabaseBackend::FoundationDB)
        );
        assert_eq!(
            DatabaseBackend::from_str("mysql"),
            Some(DatabaseBackend::MySql)
        );
        assert_eq!(
            DatabaseBackend::from_str("sqlite"),
            Some(DatabaseBackend::Sqlite)
        );
    }

    #[tokio::test]
    async fn from_env_reports_mysql_feature_missing() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_backend = std::env::var("DATABASE_BACKEND").ok();

        std::env::set_var("DATABASE_BACKEND", "mysql");
        let error = match DatabaseManager::from_env().await {
            Ok(_) => panic!("expected mysql backend to require mysql-backend feature"),
            Err(error) => error.to_string(),
        };

        if let Some(value) = old_backend {
            std::env::set_var("DATABASE_BACKEND", value);
        } else {
            std::env::remove_var("DATABASE_BACKEND");
        }

        assert!(
            error.contains("not enabled in features"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn from_env_reports_sqlite_feature_missing() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_backend = std::env::var("DATABASE_BACKEND").ok();

        std::env::set_var("DATABASE_BACKEND", "sqlite");
        let error = match DatabaseManager::from_env().await {
            Ok(_) => panic!("expected sqlite backend to require sqlite-backend feature"),
            Err(error) => error.to_string(),
        };

        if let Some(value) = old_backend {
            std::env::set_var("DATABASE_BACKEND", value);
        } else {
            std::env::remove_var("DATABASE_BACKEND");
        }

        assert!(
            error.contains("not enabled in features"),
            "unexpected error: {error}"
        );
    }
}
