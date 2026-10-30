#![allow(dead_code)]

//! 分析数据 Trait 定义

use async_trait::async_trait;
use chrono::NaiveDate;
use uuid::Uuid;

use super::models::{AnalyticsError, AnalyticsEvent, DailyActiveStats, RegistrationStats};

/// 分析数据写入 Trait
#[async_trait]
pub trait AnalyticsWriter: Send + Sync {
    /// 写入单个事件
    async fn write(&self, event: &AnalyticsEvent) -> Result<(), AnalyticsError>;

    /// 批量写入事件
    async fn write_batch(&self, events: &[AnalyticsEvent]) -> Result<(), AnalyticsError>;
}

/// 分析数据查询 Trait
#[async_trait]
pub trait AnalyticsReader: Send + Sync {
    /// 查询日活跃用户数
    async fn query_dau(
        &self,
        tenant_id: Uuid,
        platform_id: Option<&str>,
        date: NaiveDate,
    ) -> Result<u64, AnalyticsError>;

    /// 查询月活跃用户数
    async fn query_mau(
        &self,
        tenant_id: Uuid,
        platform_id: Option<&str>,
        year: i32,
        month: u32,
    ) -> Result<u64, AnalyticsError>;

    /// 查询日活跃用户趋势
    async fn query_dau_trend(
        &self,
        tenant_id: Uuid,
        platform_id: Option<&str>,
        start_date: NaiveDate,
        end_date: NaiveDate,
    ) -> Result<Vec<DailyActiveStats>, AnalyticsError>;

    /// 查询注册统计
    async fn query_registration_stats(
        &self,
        tenant_id: Uuid,
        platform_id: Option<&str>,
        start_date: NaiveDate,
        end_date: NaiveDate,
    ) -> Result<Vec<RegistrationStats>, AnalyticsError>;
}
