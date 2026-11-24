use async_trait::async_trait;

use super::ClickHouseAnalyticsStore;
use crate::analytics::{
    AnalyticsError, AnalyticsReader, AnalyticsWriter, Grain, MetricQuery, NormalizedAnalyticsEvent,
    RetentionCohort, SeriesPoint, UpdateFunnel, VersionShare,
};

#[async_trait]
impl AnalyticsWriter for ClickHouseAnalyticsStore {
    /// Writes through the store's idempotent RowBinary path.
    async fn write_batch_idempotent(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        self.write_normalized_batch(events).await
    }

    /// Probes the configured ClickHouse schema.
    async fn health(&self) -> Result<(), AnalyticsError> {
        ClickHouseAnalyticsStore::health(self).await
    }
}

#[async_trait]
impl AnalyticsReader for ClickHouseAnalyticsStore {
    /// Reads the active device series.
    async fn query_active_devices(
        &self,
        query: &MetricQuery,
        grain: Grain,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        ClickHouseAnalyticsStore::query_active_devices(self, query, grain).await
    }

    /// Reads launch counts.
    async fn query_launches(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        ClickHouseAnalyticsStore::query_launches(self, query).await
    }

    /// Reads the update funnel.
    async fn query_update_funnel(
        &self,
        query: &MetricQuery,
    ) -> Result<UpdateFunnel, AnalyticsError> {
        ClickHouseAnalyticsStore::query_update_funnel(self, query).await
    }

    /// Reads the last-seen version distribution.
    async fn query_version_distribution(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<VersionShare>, AnalyticsError> {
        ClickHouseAnalyticsStore::query_version_distribution(self, query).await
    }

    /// Reads retention cohorts.
    async fn query_retention(
        &self,
        query: &MetricQuery,
        days: &[u16],
    ) -> Result<Vec<RetentionCohort>, AnalyticsError> {
        ClickHouseAnalyticsStore::query_retention(self, query, days).await
    }
}
