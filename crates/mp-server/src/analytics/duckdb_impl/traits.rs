use async_trait::async_trait;

use super::DuckDbAnalyticsStore;
use crate::analytics::{
    AnalyticsError, AnalyticsReader, AnalyticsWriter, Grain, MetricQuery, NormalizedAnalyticsEvent,
    RetentionCohort, SeriesPoint, UpdateFunnel, VersionShare,
};

impl DuckDbAnalyticsStore {
    /// Isolates file I/O and synchronous DuckDB SQL from Tokio executor threads.
    async fn blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Self) -> Result<T, AnalyticsError> + Send + 'static,
    ) -> Result<T, AnalyticsError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || operation(&store))
            .await
            .map_err(|_| {
                AnalyticsError::Connection("DuckDB analytics blocking task failed".into())
            })?
    }
}

#[async_trait]
impl AnalyticsWriter for DuckDbAnalyticsStore {
    /// Writes through the file store's transactional appender.
    async fn write_batch_idempotent(
        &self,
        events: &[NormalizedAnalyticsEvent],
    ) -> Result<(), AnalyticsError> {
        crate::analytics::events::outbox_batch_bounds(events.iter().map(|event| event.outbox_id))?;
        let events = events.to_vec();
        self.blocking(move |store| store.write_normalized_batch(&events))
            .await
    }

    /// Probes the schema on the blocking pool.
    async fn health(&self) -> Result<(), AnalyticsError> {
        self.blocking(DuckDbAnalyticsStore::health).await
    }
}

#[async_trait]
impl AnalyticsReader for DuckDbAnalyticsStore {
    /// Reads the active device series through the store's read-only connection.
    async fn query_active_devices(
        &self,
        query: &MetricQuery,
        grain: Grain,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        let query = query.clone();
        self.blocking(move |store| store.query_active_devices(&query, grain))
            .await
    }

    /// Reads launch counts on the blocking pool.
    async fn query_launches(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        let query = query.clone();
        self.blocking(move |store| store.query_launches(&query))
            .await
    }

    /// Reads the update funnel on the blocking pool.
    async fn query_update_funnel(
        &self,
        query: &MetricQuery,
    ) -> Result<UpdateFunnel, AnalyticsError> {
        let query = query.clone();
        self.blocking(move |store| store.query_update_funnel(&query))
            .await
    }

    /// Reads the last-seen version distribution on the blocking pool.
    async fn query_version_distribution(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<VersionShare>, AnalyticsError> {
        let query = query.clone();
        self.blocking(move |store| store.query_version_distribution(&query))
            .await
    }

    /// Reads retention cohorts on the blocking pool.
    async fn query_retention(
        &self,
        query: &MetricQuery,
        days: &[u16],
    ) -> Result<Vec<RetentionCohort>, AnalyticsError> {
        let query = query.clone();
        let days = days.to_vec();
        self.blocking(move |store| store.query_retention(&query, &days))
            .await
    }
}
