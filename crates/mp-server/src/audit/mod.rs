#![allow(dead_code)]

//! 审计日志模块
//!
//! 支持将操作日志写入多种后端：
//! - Quickwit (全文搜索)
//! - 文件系统
//! - 数据库
//!
//! 通过配置文件或环境变量控制是否启用

#[cfg(feature = "diesel-backend")]
mod db_audit;
mod file_audit;
#[cfg(feature = "diesel-backend")]
mod mirror;
#[cfg(feature = "diesel-backend")]
mod mirror_worker;
mod models;
mod quickwit;
mod traits;
#[cfg(feature = "diesel-backend")]
mod transactional;

#[cfg(feature = "diesel-backend")]
pub use db_audit::DatabaseAuditLogger;
pub use file_audit::FileAuditLogger;
#[cfg(feature = "diesel-backend")]
pub use mirror::AuditMirrorTarget;
#[cfg(feature = "diesel-backend")]
pub use mirror_worker::AuditMirrorWorker;
pub use models::*;
pub use quickwit::QuickwitAuditLogger;
pub use traits::*;
#[cfg(feature = "diesel-backend")]
pub(crate) mod console;
#[cfg(feature = "diesel-backend")]
pub use transactional::{AuditDetails, AuditEntry, AuditWriter};

use crate::config::{get_config, AuditConfig};
#[cfg(feature = "diesel-backend")]
use crate::db::DbPool;
use std::sync::Arc;
use tokio::sync::mpsc;

/// 审计日志后端类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditLogBackend {
    Quickwit,
    File,
    Database,
    None,
}

impl AuditLogBackend {
    /// Builds from str.
    // Inherent parser kept for existing callers; a FromStr impl would change its signature/import requirements.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "quickwit" => Some(Self::Quickwit),
            "file" => Some(Self::File),
            "database" | "db" => Some(Self::Database),
            "none" | "disabled" | "" => Some(Self::None),
            _ => None,
        }
    }
}

/// 审计日志管理器
pub struct AuditLogManager {
    sender: mpsc::Sender<AuditLog>,
    enabled: bool,
    logger: Option<Arc<dyn AuditLogger>>,
    #[cfg(feature = "diesel-backend")]
    mirror_target: Option<AuditMirrorTarget>,
}

impl AuditLogManager {
    /// 创建审计日志管理器（使用全局配置）
    pub async fn new(
        #[cfg(feature = "diesel-backend")] pool: Option<DbPool>,
    ) -> Result<Self, AuditLogError> {
        let config = get_config();
        #[cfg(feature = "diesel-backend")]
        let database_available = pool.is_some();
        #[cfg(not(feature = "diesel-backend"))]
        let database_available = false;
        if config.audit.is_enabled() && !database_available {
            return Err(AuditLogError::Configuration(
                "PostgreSQL required for enabled audit logging".into(),
            ));
        }
        Self::with_config(
            &config.audit,
            #[cfg(feature = "diesel-backend")]
            pool,
        )
        .await
    }

    /// 使用指定配置创建审计日志管理器
    pub async fn with_config(
        config: &AuditConfig,
        #[cfg(feature = "diesel-backend")] pool: Option<DbPool>,
    ) -> Result<Self, AuditLogError> {
        if !config.is_enabled() {
            log::info!("Audit logging is disabled by configuration");
            return Ok(Self::disabled());
        }

        let backend = AuditLogBackend::from_str(&config.backend).ok_or_else(|| {
            AuditLogError::Configuration(format!("Unknown audit log backend: {}", config.backend))
        })?;

        #[cfg(feature = "diesel-backend")]
        if let Some(pool) = pool {
            let target = match backend {
                AuditLogBackend::File => Some(AuditMirrorTarget::File),
                AuditLogBackend::Quickwit => Some(AuditMirrorTarget::Quickwit),
                _ => None,
            };
            let logger = Arc::new(DatabaseAuditLogger::with_mirror(pool, target));
            logger.health_check().await?;
            let (batch_size, flush_interval) = if backend == AuditLogBackend::Quickwit {
                (config.quickwit.batch_size, config.quickwit.flush_interval)
            } else {
                (100, 5)
            };
            let mut manager = Self::running(logger, batch_size, flush_interval);
            manager.mirror_target = target;
            return Ok(manager);
        }

        // Standalone adapter callers can supply no pool. The server entry point requires PostgreSQL.
        match backend {
            AuditLogBackend::Quickwit => {
                log::info!("Initializing Quickwit audit logger");
                let logger: Arc<dyn AuditLogger> =
                    Arc::new(QuickwitAuditLogger::with_config(&config.quickwit).await?);
                logger.health_check().await?;
                Ok(Self::running(
                    logger,
                    config.quickwit.batch_size,
                    config.quickwit.flush_interval,
                ))
            }
            AuditLogBackend::File => {
                log::info!("Initializing file audit logger at {}", config.file.path);
                let logger: Arc<dyn AuditLogger> =
                    Arc::new(FileAuditLogger::new(&config.file).await?);
                Ok(Self::running(logger, 100, 5))
            }
            AuditLogBackend::Database => Err(AuditLogError::Configuration(
                "PostgreSQL pool required for database audit backend".into(),
            )),
            AuditLogBackend::None => Ok(Self::disabled()),
        }
    }

    /// Starts the legacy event queue with one authoritative logger.
    fn running(logger: Arc<dyn AuditLogger>, batch_size: usize, flush_interval: u64) -> Self {
        let (sender, receiver) = mpsc::channel(1000);
        tokio::spawn(Self::process_logs_with_config(
            receiver,
            logger.clone(),
            batch_size.max(1),
            flush_interval.max(1),
        ));
        Self {
            sender,
            enabled: true,
            logger: Some(logger),
            #[cfg(feature = "diesel-backend")]
            mirror_target: None,
        }
    }

    /// Builds a disabled manager with no audit sink.
    fn disabled() -> Self {
        let (sender, receiver) = mpsc::channel(1);
        tokio::spawn(Self::discard_logs(receiver));
        Self {
            sender,
            enabled: false,
            logger: None,
            #[cfg(feature = "diesel-backend")]
            mirror_target: None,
        }
    }

    /// Records an audit action on the business transaction with the configured mirror.
    #[cfg(feature = "diesel-backend")]
    pub fn write_in(
        &self,
        tx: &mut crate::outbox::TenantTxConn<'_>,
        entry: AuditEntry,
    ) -> Result<(), crate::repository::RepositoryError> {
        match self.mirror_target {
            Some(target) => AuditWriter.write_in_with_mirror(tx, entry, target),
            None => AuditWriter.write_in(tx, entry),
        }
    }

    /// 检查是否启用
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 健康检查：检查审计日志后端是否可用
    /// 未启用时返回 Ok(())，已启用时委托给具体后端
    pub async fn health_check(&self) -> Result<(), AuditLogError> {
        if !self.enabled {
            return Ok(());
        }
        let logger = self.logger.as_ref().ok_or_else(|| {
            AuditLogError::Configuration("audit logger backend not initialized".to_string())
        })?;
        logger.health_check().await
    }

    /// 查询审计日志
    pub async fn query(&self, query: &AuditLogQuery) -> Result<Vec<AuditLog>, AuditLogError> {
        if !self.enabled {
            return Ok(Vec::new());
        }
        let logger = self.logger.as_ref().ok_or_else(|| {
            AuditLogError::Configuration("audit logger backend not initialized".to_string())
        })?;
        logger.query(query).await
    }

    /// 查询审计日志总数
    pub async fn count(&self, query: &AuditLogQuery) -> Result<u64, AuditLogError> {
        if !self.enabled {
            return Ok(0);
        }
        let logger = self.logger.as_ref().ok_or_else(|| {
            AuditLogError::Configuration("audit logger backend not initialized".to_string())
        })?;
        logger.count(query).await
    }

    /// 记录审计日志
    pub async fn log(&self, audit_log: AuditLog) {
        if !self.enabled {
            return;
        }
        if let Err(e) = self.sender.send(audit_log).await {
            log::error!("Failed to send audit log: {}", e);
        }
    }

    /// 记录登录事件
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub async fn log_login(
        &self,
        tenant_id: uuid::Uuid,
        user_id: i64,
        username: &str,
        platform_id: Option<&str>,
        ip_address: Option<&str>,
        user_agent: Option<&str>,
        success: bool,
    ) {
        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Login,
            "auth".to_string(),
            None,
        )
        .with_platform_id(platform_id.map(String::from))
        .with_ip_address(ip_address.map(String::from))
        .with_user_agent(user_agent.map(String::from))
        .with_success(success)
        .with_details(serde_json::json!({
            "username": username,
        }));

        self.log(log).await;
    }

    /// 记录登出事件
    pub async fn log_logout(&self, tenant_id: uuid::Uuid, user_id: i64, ip_address: Option<&str>) {
        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Logout,
            "auth".to_string(),
            None,
        )
        .with_ip_address(ip_address.map(String::from))
        .with_success(true);

        self.log(log).await;
    }

    /// 记录用户注册
    pub async fn log_register(
        &self,
        tenant_id: uuid::Uuid,
        user_id: i64,
        username: &str,
        platform_id: Option<&str>,
        ip_address: Option<&str>,
    ) {
        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Register,
            "user".to_string(),
            Some(user_id.to_string()),
        )
        .with_platform_id(platform_id.map(String::from))
        .with_ip_address(ip_address.map(String::from))
        .with_success(true)
        .with_details(serde_json::json!({
            "username": username,
        }));

        self.log(log).await;
    }

    /// 记录资源创建
    pub async fn log_create(
        &self,
        tenant_id: uuid::Uuid,
        user_id: i64,
        resource_type: &str,
        resource_id: &str,
        details: serde_json::Value,
    ) {
        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Create,
            resource_type.to_string(),
            Some(resource_id.to_string()),
        )
        .with_success(true)
        .with_details(details);

        self.log(log).await;
    }

    /// 记录资源更新
    pub async fn log_update(
        &self,
        tenant_id: uuid::Uuid,
        user_id: i64,
        resource_type: &str,
        resource_id: &str,
        changes: serde_json::Value,
    ) {
        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Update,
            resource_type.to_string(),
            Some(resource_id.to_string()),
        )
        .with_success(true)
        .with_details(changes);

        self.log(log).await;
    }

    /// 记录资源删除
    pub async fn log_delete(
        &self,
        tenant_id: uuid::Uuid,
        user_id: i64,
        resource_type: &str,
        resource_id: &str,
    ) {
        let log = AuditLog::new(
            tenant_id,
            user_id,
            AuditAction::Delete,
            resource_type.to_string(),
            Some(resource_id.to_string()),
        )
        .with_success(true);

        self.log(log).await;
    }

    /// 处理日志队列（使用默认配置）
    async fn process_logs(receiver: mpsc::Receiver<AuditLog>, logger: Arc<dyn AuditLogger>) {
        Self::process_logs_with_config(receiver, logger, 100, 5).await
    }

    /// 处理日志队列（使用指定配置）
    async fn process_logs_with_config(
        mut receiver: mpsc::Receiver<AuditLog>,
        logger: Arc<dyn AuditLogger>,
        batch_size: usize,
        flush_interval_secs: u64,
    ) {
        let mut batch = Vec::with_capacity(batch_size);
        let mut interval =
            tokio::time::interval(tokio::time::Duration::from_secs(flush_interval_secs));

        loop {
            tokio::select! {
                Some(log) = receiver.recv() => {
                    batch.push(log);
                    if batch.len() >= batch_size {
                        if let Err(e) = logger.write_batch(&batch).await {
                            log::error!("Failed to write audit log batch: {}", e);
                        }
                        batch.clear();
                    }
                }
                _ = interval.tick() => {
                    if !batch.is_empty() {
                        if let Err(e) = logger.write_batch(&batch).await {
                            log::error!("Failed to write audit log batch: {}", e);
                        }
                        batch.clear();
                    }
                }
            }
        }
    }

    /// 丢弃日志（用于禁用模式）
    async fn discard_logs(mut receiver: mpsc::Receiver<AuditLog>) {
        while receiver.recv().await.is_some() {
            // 丢弃日志
        }
    }
}

impl Clone for AuditLogManager {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            enabled: self.enabled,
            logger: self.logger.clone(),
            #[cfg(feature = "diesel-backend")]
            mirror_target: self.mirror_target,
        }
    }
}
