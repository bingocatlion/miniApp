#![allow(dead_code)]

//! 分析数据模块
//!
//! 支持将用户活跃数据写入分析数据库：
//! - DuckDB (本地分析)
//! - ClickHouse (分布式分析)
//!
//! 支持按租户和平台号区分统计：
//! - 日活跃用户 (DAU)
//! - 月活跃用户 (MAU)
//! - 注册统计

mod catalog;
#[cfg(feature = "analytics-clickhouse")]
mod clickhouse_impl;
#[cfg(feature = "analytics-duckdb")]
mod duckdb_impl;
mod events;
#[cfg(feature = "diesel-backend")]
pub mod flusher;
mod metrics;
mod models;
mod runtime;
mod traits;

#[cfg(feature = "miniapp-distribution")]
pub(crate) use catalog::dist_event_metadata;
pub use catalog::NormalizedAnalyticsEvent;
#[cfg(feature = "analytics-clickhouse")]
pub use clickhouse_impl::ClickHouseAnalyticsStore;
#[cfg(feature = "analytics-duckdb")]
pub use duckdb_impl::{DuckDbAnalyticsStore, DuckDbMaintenance};
pub use events::*;
pub use metrics::*;
pub use models::*;
pub use runtime::AnalyticsRuntime;
pub use traits::*;

use std::sync::Arc;
use tokio::sync::mpsc;

/// 分析数据后端类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalyticsBackend {
    DuckDB,
    ClickHouse,
    None,
}

impl AnalyticsBackend {
    // Inherent parser kept for existing callers; a FromStr impl would change its signature/import requirements.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "duckdb" => Some(Self::DuckDB),
            "clickhouse" => Some(Self::ClickHouse),
            "none" | "disabled" => Some(Self::None),
            _ => None,
        }
    }
}

/// 分析数据管理器
pub struct AnalyticsManager {
    sender: mpsc::Sender<AnalyticsEvent>,
}

impl AnalyticsManager {
    /// 创建分析数据管理器
    pub async fn new() -> Result<Self, AnalyticsError> {
        let backend_str = std::env::var("ANALYTICS_BACKEND").unwrap_or_else(|_| "none".to_string());

        let backend = AnalyticsBackend::from_str(&backend_str).ok_or_else(|| {
            AnalyticsError::Configuration(format!("Unknown analytics backend: {}", backend_str))
        })?;

        let (sender, receiver) = mpsc::channel(10000);

        match backend {
            AnalyticsBackend::None => {
                tokio::spawn(Self::discard_events(receiver));
            }
            _ => {
                return Err(AnalyticsError::Configuration(format!(
                    "Backend {:?} is not enabled in features",
                    backend
                )));
            }
        }

        Ok(Self { sender })
    }

    /// 记录用户活跃事件
    pub async fn track_activity(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        user_id: i64,
    ) {
        let event = AnalyticsEvent::UserActivity {
            tenant_id,
            platform_id: platform_id.map(String::from),
            user_id,
            timestamp: chrono::Utc::now(),
        };

        if let Err(e) = self.sender.send(event).await {
            log::error!("Failed to send analytics event: {}", e);
        }
    }

    /// 记录用户注册事件
    pub async fn track_registration(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        user_id: i64,
    ) {
        let event = AnalyticsEvent::UserRegistration {
            tenant_id,
            platform_id: platform_id.map(String::from),
            user_id,
            timestamp: chrono::Utc::now(),
        };

        if let Err(e) = self.sender.send(event).await {
            log::error!("Failed to send analytics event: {}", e);
        }
    }

    /// 记录用户登录事件
    pub async fn track_login(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        user_id: i64,
    ) {
        let event = AnalyticsEvent::UserLogin {
            tenant_id,
            platform_id: platform_id.map(String::from),
            user_id,
            timestamp: chrono::Utc::now(),
        };

        if let Err(e) = self.sender.send(event).await {
            log::error!("Failed to send analytics event: {}", e);
        }
    }

    /// 处理事件队列
    async fn process_events(
        mut receiver: mpsc::Receiver<AnalyticsEvent>,
        writer: Arc<dyn AnalyticsWriter>,
    ) {
        let mut batch = Vec::with_capacity(1000);
        let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(10));

        loop {
            tokio::select! {
                Some(event) = receiver.recv() => {
                    batch.push(event);
                    if batch.len() >= 1000 {
                        if let Err(e) = writer.write_batch(&batch).await {
                            log::error!("Failed to write analytics batch: {}", e);
                        }
                        batch.clear();
                    }
                }
                _ = interval.tick() => {
                    if !batch.is_empty() {
                        if let Err(e) = writer.write_batch(&batch).await {
                            log::error!("Failed to write analytics batch: {}", e);
                        }
                        batch.clear();
                    }
                }
            }
        }
    }

    /// 丢弃事件
    async fn discard_events(mut receiver: mpsc::Receiver<AnalyticsEvent>) {
        while receiver.recv().await.is_some() {
            // 丢弃事件
        }
    }
}

impl Clone for AnalyticsManager {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
        }
    }
}

/// 分析查询服务
pub struct AnalyticsQueryService {}

impl AnalyticsQueryService {
    pub async fn new() -> Result<Self, AnalyticsError> {
        let backend_str = std::env::var("ANALYTICS_BACKEND").unwrap_or_else(|_| "none".to_string());

        let _backend = AnalyticsBackend::from_str(&backend_str).unwrap_or(AnalyticsBackend::None);

        Ok(Self {})
    }

    /// 查询日活跃用户数
    #[allow(unused_variables)]
    pub async fn get_dau(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        date: chrono::NaiveDate,
    ) -> Result<u64, AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "No analytics backend configured".to_string(),
        ))
    }

    /// 查询月活跃用户数
    #[allow(unused_variables)]
    pub async fn get_mau(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        year: i32,
        month: u32,
    ) -> Result<u64, AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "No analytics backend configured".to_string(),
        ))
    }

    /// 查询日活跃用户趋势
    #[allow(unused_variables)]
    pub async fn get_dau_trend(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        start_date: chrono::NaiveDate,
        end_date: chrono::NaiveDate,
    ) -> Result<Vec<DailyActiveStats>, AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "No analytics backend configured".to_string(),
        ))
    }

    /// 查询注册统计
    #[allow(unused_variables)]
    pub async fn get_registration_stats(
        &self,
        tenant_id: uuid::Uuid,
        platform_id: Option<&str>,
        start_date: chrono::NaiveDate,
        end_date: chrono::NaiveDate,
    ) -> Result<Vec<RegistrationStats>, AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "No analytics backend configured".to_string(),
        ))
    }
}
