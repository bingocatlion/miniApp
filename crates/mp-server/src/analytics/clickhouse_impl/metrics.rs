use chrono::NaiveDate;
use clickhouse::Row;
use serde::de::DeserializeOwned;

use super::ClickHouseAnalyticsStore;
use crate::analytics::{
    metrics::MAX_METRIC_ROWS, AnalyticsError, Grain, GroupBy, MetricQuery, RetentionCohort,
    SeriesPoint, UpdateFunnel, VersionShare,
};

const BOUNDS: &str = "
    fromUnixTimestamp64Milli({from_ms:Int64}, 'UTC') AS metric_start,
    fromUnixTimestamp64Milli({to_ms:Int64}, 'UTC') AS metric_end,
    now('UTC') AS metric_now,
    toStartOfDay(metric_now) AS utc_today";

const VIEW_WINDOW: &str =
    "day >= toDate(utc_today) AND day >= toDate(metric_start) AND day < toDate(metric_end)";

const UPDATE_COUNTS: &str = "
    SELECT event, if(reason = '', 'other', reason) AS failure_reason, count()
    FROM filtered
    WHERE event IN ('UpdateCheck', 'UpdateDownloaded', 'UpdateApplied', 'UpdateFailed')
    GROUP BY event, if(reason = '', 'other', reason) ORDER BY event, failure_reason";

const VERSION_COUNTS: &str = "
    SELECT toInt64(version), count() FROM (
        SELECT argMax(version_code, (ts, outbox_id)) AS version
        FROM filtered WHERE event = 'MiniAppLaunch' GROUP BY tenant_id, app_id, device_hash
    ) GROUP BY version ORDER BY version";

const RETENTION_COUNTS: &str = "
    , activity AS (
        SELECT groupUniqArray(toDate(ts)) AS visit_days
        FROM filtered WHERE event = 'MiniAppLaunch' GROUP BY tenant_id, device_hash
    ), cohorts AS (
        SELECT arrayMin(visit_days) AS cohort_day, visit_days FROM activity
    )
    SELECT toString(cohort_day), count(), countIf(has(visit_days, addDays(cohort_day, 1))),
        countIf(has(visit_days, addDays(cohort_day, 7))), countIf(has(visit_days, addDays(cohort_day, 30)))
    FROM cohorts WHERE cohort_day >= toDate(metric_start) GROUP BY cohort_day ORDER BY cohort_day";

impl ClickHouseAnalyticsStore {
    /// Returns exact distinct device counts by the requested grouping and grain.
    pub async fn query_active_devices(
        &self,
        query: &MetricQuery,
        grain: Grain,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        let dimensions = dimension_filter(query);
        let details = event_filter(&dimensions, false);
        let sql = if query.group_by == GroupBy::Version {
            // The DAU materialized view does not retain version_code.
            format!(
                "WITH {BOUNDS}
                SELECT toString(version_code), uniqExact((tenant_id, device_hash))
                FROM mp_events WHERE event = 'MiniAppLaunch' AND {details}
                GROUP BY version_code ORDER BY version_code"
            )
        } else {
            let key = series_group(query.group_by, grain);
            // Current UTC days cannot expire under a positive retention period. For past days
            // merge exact states from the surviving details with those from the recent view.
            format!("WITH {BOUNDS}, active_states AS (
                    SELECT tenant_id, host_app_id, day, devices
                    FROM mp_dau_mv WHERE {VIEW_WINDOW}{dimensions}
                    UNION ALL
                    SELECT tenant_id, host_app_id, toDate(ts) AS day, uniqExactState(device_hash) AS devices
                    FROM mp_events WHERE ts < utc_today AND event = 'MiniAppLaunch' AND {details}
                    GROUP BY tenant_id, host_app_id, day
                ), tenant_counts AS (
                    SELECT tenant_id, {key} AS metric_key, uniqExactMerge(devices) AS unique_devices
                    FROM active_states GROUP BY tenant_id, metric_key
                )
                SELECT toString(metric_key), sum(unique_devices) FROM tenant_counts
                GROUP BY metric_key ORDER BY metric_key")
        };
        self.query_series(query, &sql).await
    }

    /// Returns counts of launch events in the requested scope.
    pub async fn query_launches(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        let dimensions = dimension_filter(query);
        let details = event_filter(&dimensions, false);
        let key = series_group(query.group_by, Grain::Day);
        let sql = format!(
            "WITH {BOUNDS}, launch_counts AS (
                SELECT host_app_id, version_code, day, launches
                FROM mp_launch_mv WHERE {VIEW_WINDOW}{dimensions}
                UNION ALL
                SELECT host_app_id, version_code, toDate(ts) AS day, count() AS launches
                FROM mp_events WHERE ts < utc_today AND event = 'MiniAppLaunch' AND {details}
                GROUP BY host_app_id, version_code, day
            )
            SELECT toString({key}), sum(launches) FROM launch_counts GROUP BY {key} ORDER BY {key}"
        );
        self.query_series(query, &sql).await
    }

    /// Returns counts of each update event and normalized failure reason.
    pub async fn query_update_funnel(
        &self,
        query: &MetricQuery,
    ) -> Result<UpdateFunnel, AnalyticsError> {
        let rows = self.detail_rows(query, false, UPDATE_COUNTS).await?;
        Ok(UpdateFunnel::from_counts(rows))
    }

    /// Returns the distribution of each device's latest launch version.
    pub async fn query_version_distribution(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<VersionShare>, AnalyticsError> {
        let rows = self.detail_rows(query, false, VERSION_COUNTS).await?;
        Ok(VersionShare::from_counts(rows))
    }

    /// Returns first-launch cohorts and their observed return fractions.
    pub async fn query_retention(
        &self,
        query: &MetricQuery,
        days: &[u16],
    ) -> Result<Vec<RetentionCohort>, AnalyticsError> {
        RetentionCohort::validate_days(days)?;
        let rows: Vec<(String, u64, u64, u64, u64)> =
            self.detail_rows(query, true, RETENTION_COUNTS).await?;
        rows.into_iter()
            .map(|(day, size, d1, d7, d30)| {
                let day = day
                    .parse::<NaiveDate>()
                    .map_err(|_| AnalyticsError::Query("invalid ClickHouse cohort date".into()))?;
                Ok(RetentionCohort::from_counts(
                    day,
                    [size, d1, d7, d30],
                    days,
                    query.to,
                ))
            })
            .collect()
    }

    /// Maps the ordered database groups to the common series representation.
    async fn query_series(
        &self,
        query: &MetricQuery,
        sql: &str,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        let rows = self.metric_rows(query, sql).await?;
        Ok(rows
            .into_iter()
            .map(|(key, value)| SeriesPoint { key, value })
            .collect())
    }

    /// Exposes only retention-valid event details to the fixed aggregate statement.
    async fn detail_rows<T: Row + DeserializeOwned>(
        &self,
        query: &MetricQuery,
        include_history: bool,
        statement: &str,
    ) -> Result<Vec<T>, AnalyticsError> {
        let filter = event_filter(&dimension_filter(query), include_history);
        let sql = format!(
            "WITH {BOUNDS}, filtered AS (SELECT * FROM mp_events WHERE {filter}) {statement}"
        );
        self.metric_rows(query, &sql).await
    }

    /// Binds time and dimension parameters, then reads one extra group to detect overflow.
    async fn metric_rows<T: Row + DeserializeOwned>(
        &self,
        query: &MetricQuery,
        sql: &str,
    ) -> Result<Vec<T>, AnalyticsError> {
        let end = query.exclusive_end()?;
        if query.app_ids.as_ref().is_some_and(Vec::is_empty) {
            return Ok(Vec::new());
        }
        let limit = MAX_METRIC_ROWS + 1;
        let sql = format!("{sql} LIMIT {limit}");
        let mut request = self
            .client
            .query(&sql)
            .param("from_ms", midnight_millis(query.from))
            .param("to_ms", midnight_millis(end));
        if let Some(tenant_id) = query.tenant_id() {
            request = request.param("tenant", tenant_id.to_string());
        }
        if let Some(host_app_id) = query.host_app_id {
            request = request.param("host", host_app_id.to_string());
        }
        if let Some(app_ids) = &query.app_ids {
            request = request.param("apps", app_ids);
        }
        tracing::debug!(from = %query.from, to = %query.to, tenant_scoped = query.tenant_id().is_some(), "query ClickHouse analytics");
        let rows = request
            .fetch_all()
            .await
            .map_err(|_| AnalyticsError::Query("ClickHouse analytics query failed".into()))?;
        if rows.len() > MAX_METRIC_ROWS {
            return Err(AnalyticsError::InvalidParams(
                "metric has more than 1000 result groups",
            ));
        }
        tracing::debug!(result_groups = rows.len(), "queried ClickHouse analytics");
        Ok(rows)
    }
}

/// Selects a stable sorting key for a grouped series.
fn series_group(group_by: GroupBy, grain: Grain) -> &'static str {
    match (group_by, grain) {
        (GroupBy::Day, Grain::Day) => "day",
        (GroupBy::Day, Grain::Month) => "formatDateTime(day, '%Y-%m')",
        (GroupBy::HostApp, _) => "toString(host_app_id)",
        (GroupBy::Version, _) => "version_code",
    }
}

/// Builds predicates shared by sources that expose the same tenant, host and app dimensions.
fn dimension_filter(query: &MetricQuery) -> String {
    let mut conditions = String::new();
    if query.tenant_id().is_some() {
        conditions.push_str(" AND tenant_id = {tenant:UUID}");
    }
    if query.host_app_id.is_some() {
        conditions.push_str(" AND host_app_id = {host:UUID}");
    }
    if query.app_ids.is_some() {
        conditions.push_str(" AND app_id IN {apps:Array(String)}");
    }
    conditions
}

/// Applies timestamp and retention bounds before aggregating ClickHouse event details.
fn event_filter(dimensions: &str, include_history: bool) -> String {
    let lower_bound = if include_history {
        ""
    } else {
        " AND ts >= metric_start"
    };
    format!("ts < metric_end AND toDateTime(ts) + toIntervalDay(retention_days) > metric_now{lower_bound}{dimensions}")
}

/// Converts an inclusive UTC calendar date's midnight to the wire timestamp unit.
fn midnight_millis(date: NaiveDate) -> i64 {
    date.and_time(chrono::NaiveTime::MIN)
        .and_utc()
        .timestamp_millis()
}
