#![allow(dead_code)]

//! 审计日志 Trait 定义

use super::models::{AuditLog, AuditLogError, AuditLogQuery};
use async_trait::async_trait;

/// 审计日志记录器 Trait
#[async_trait]
pub trait AuditLogger: Send + Sync {
    /// 写入单条审计日志
    async fn write(&self, log: &AuditLog) -> Result<(), AuditLogError>;

    /// 批量写入审计日志
    async fn write_batch(&self, logs: &[AuditLog]) -> Result<(), AuditLogError>;

    /// 查询审计日志
    async fn query(&self, query: &AuditLogQuery) -> Result<Vec<AuditLog>, AuditLogError>;

    /// 获取日志总数
    async fn count(&self, query: &AuditLogQuery) -> Result<u64, AuditLogError>;

    /// 健康检查：验证后端连接是否可用
    /// 默认实现返回 Ok(())，各后端应按需覆盖
    async fn health_check(&self) -> Result<(), AuditLogError> {
        Ok(())
    }
}
