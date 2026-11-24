#![allow(dead_code)]

//! 分析数据 Trait 定义

use async_trait::async_trait;
use chrono::NaiveDate;
use uuid::Uuid;

use super::models::{AnalyticsError, AnalyticsEvent, DailyActiveStats, RegistrationStats};
use super::{
    Grain, MetricQuery, NormalizedAnalyticsEvent, RetentionCohort, SeriesPoint, UpdateFunnel,
    VersionShare,
};

/// 分析数据写入 Trait
#[async_trait]
pub trait AnalyticsWriter: Send + Sync {
    /// 写入单个事件
    async fn write(&self, event: &AnalyticsEvent) -> Result<(), AnalyticsError> {
        self.write_batch(std::slice::from_ref(event)).await
    }

    /// 批量写入事件
    async fn write_batch(&self, _events: &[AnalyticsEvent]) -> Result<(), AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "legacy analytics writing is unavailable for this adapter".into(),
        ))
    }

    /// Persists an ordered batch of normalized outbox events without duplicating retries.
    async fn write_batch_idempotent(
        &self,
        _events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "analytics outbox writing is unavailable for this adapter".into(),
        ))
    }

    /// Checks whether this writer can serve requests.
    async fn health(&self) -> Result<(), AnalyticsError> {
        Err(AnalyticsError::Configuration(
            "analytics health is unavailable for this adapter".into(),
        ))
    }
}

/// 分析数据查询 Trait
#[async_trait]
pub trait AnalyticsReader: Send + Sync {
    /// 查询日活跃用户数
    async fn query_dau(
        &self,
        _tenant_id: Uuid,
        _platform_id: Option<&str>,
        _date: NaiveDate,
    ) -> Result<u64, AnalyticsError> {
        Err(query_unavailable())
    }

    /// 查询月活跃用户数
    async fn query_mau(
        &self,
        _tenant_id: Uuid,
        _platform_id: Option<&str>,
        _year: i32,
        _month: u32,
    ) -> Result<u64, AnalyticsError> {
        Err(query_unavailable())
    }

    /// 查询日活跃用户趋势
    async fn query_dau_trend(
        &self,
        _tenant_id: Uuid,
        _platform_id: Option<&str>,
        _start_date: NaiveDate,
        _end_date: NaiveDate,
    ) -> Result<Vec<DailyActiveStats>, AnalyticsError> {
        Err(query_unavailable())
    }

    /// 查询注册统计
    async fn query_registration_stats(
        &self,
        _tenant_id: Uuid,
        _platform_id: Option<&str>,
        _start_date: NaiveDate,
        _end_date: NaiveDate,
    ) -> Result<Vec<RegistrationStats>, AnalyticsError> {
        Err(query_unavailable())
    }

    /// Counts active devices using a day or month grain.
    async fn query_active_devices(
        &self,
        _query: &MetricQuery,
        _grain: Grain,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        Err(query_unavailable())
    }

    /// Counts launches by the selected dimensions and window.
    async fn query_launches(
        &self,
        _query: &MetricQuery,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        Err(query_unavailable())
    }

    /// Counts the steps and failure reasons of the update funnel.
    async fn query_update_funnel(
        &self,
        _query: &MetricQuery,
    ) -> Result<UpdateFunnel, AnalyticsError> {
        Err(query_unavailable())
    }

    /// Returns the distribution of last-seen versions.
    async fn query_version_distribution(
        &self,
        _query: &MetricQuery,
    ) -> Result<Vec<VersionShare>, AnalyticsError> {
        Err(query_unavailable())
    }

    /// Returns observed device retention by first-launch cohort.
    async fn query_retention(
        &self,
        _query: &MetricQuery,
        _days: &[u16],
    ) -> Result<Vec<RetentionCohort>, AnalyticsError> {
        Err(query_unavailable())
    }
}

/// Reports missing query support without fabricating an empty report.
fn query_unavailable() -> AnalyticsError {
    AnalyticsError::Configuration("analytics query is unavailable for this adapter".into())
}

/// Discards analytics writes when the configured backend is disabled.
pub struct NoopAnalytics;

#[async_trait]
impl AnalyticsWriter for NoopAnalytics {
    /// Discards compatibility events in a batch.
    async fn write_batch(&self, _events: &[AnalyticsEvent]) -> Result<(), AnalyticsError> {
        Ok(())
    }

    /// Discards a valid outbox batch so the worker can safely acknowledge it.
    async fn write_batch_idempotent(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        super::events::outbox_batch_bounds(events.iter().map(|event| event.outbox_id))?;
        Ok(())
    }

    /// The disabled sink is always available to consume events.
    async fn health(&self) -> Result<(), AnalyticsError> {
        Ok(())
    }
}

impl AnalyticsReader for NoopAnalytics {}
