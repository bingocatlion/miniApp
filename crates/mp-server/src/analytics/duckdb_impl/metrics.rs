use chrono::NaiveDate;
use duckdb::{params_from_iter, types::Value, Row};

use super::DuckDbAnalyticsStore;
use crate::analytics::{
    metrics::MAX_METRIC_ROWS, AnalyticsError, Grain, GroupBy, MetricQuery, RetentionCohort,
    SeriesPoint, UpdateFunnel, VersionShare,
};

const UPDATE_COUNTS: &str = "
    SELECT event, coalesce(nullif(reason, ''), 'other') AS failure_reason, count(*)
    FROM filtered
    WHERE event IN ('UpdateCheck', 'UpdateDownloaded', 'UpdateApplied', 'UpdateFailed')
    GROUP BY event, coalesce(nullif(reason, ''), 'other') ORDER BY event, failure_reason";

const VERSION_COUNTS: &str = "
    , latest AS (
        SELECT version_code, row_number() OVER (
            PARTITION BY tenant_id, app_id, device_hash ORDER BY ts DESC, outbox_id DESC
        ) AS rank
        FROM filtered WHERE event = 'MiniAppLaunch' AND device_hash IS NOT NULL
    )
    SELECT version_code, count(*) FROM latest WHERE rank = 1 AND version_code IS NOT NULL
    GROUP BY version_code ORDER BY version_code";

const RETENTION_COUNTS: &str = "
    , activity AS (
        SELECT DISTINCT tenant_id, device_hash, ts::DATE AS activity_day
        FROM filtered WHERE event = 'MiniAppLaunch' AND device_hash IS NOT NULL
    ), cohorts AS (
        SELECT tenant_id, device_hash, min(activity_day) AS cohort_day
        FROM activity GROUP BY tenant_id, device_hash HAVING min(activity_day) >= ?::DATE
    ), visits AS (
        SELECT c.cohort_day, c.tenant_id, c.device_hash,
            date_diff('day', c.cohort_day, a.activity_day) AS elapsed
        FROM cohorts c LEFT JOIN activity a ON a.tenant_id = c.tenant_id
            AND a.device_hash = c.device_hash
            AND date_diff('day', c.cohort_day, a.activity_day) IN (1, 7, 30)
    )
    SELECT cohort_day::VARCHAR, count(DISTINCT (tenant_id, device_hash)),
        count(*) FILTER (WHERE elapsed = 1), count(*) FILTER (WHERE elapsed = 7),
        count(*) FILTER (WHERE elapsed = 30)
    FROM visits GROUP BY cohort_day ORDER BY cohort_day";

impl DuckDbAnalyticsStore {
    /// Returns exact distinct device counts by the requested grouping and grain.
    pub fn query_active_devices(
        &self,
        query: &MetricQuery,
        grain: Grain,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        self.query_series(
            query,
            grain,
            "count(DISTINCT (tenant_id, device_hash))",
            "AND device_hash IS NOT NULL",
        )
    }

    /// Returns counts of launch events in the requested scope.
    pub fn query_launches(&self, query: &MetricQuery) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        self.query_series(query, Grain::Day, "count(*)", "")
    }

    /// Returns counts of each update event and normalized failure reason.
    pub fn query_update_funnel(&self, query: &MetricQuery) -> Result<UpdateFunnel, AnalyticsError> {
        let rows = self.metric_rows(query, false, UPDATE_COUNTS, |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(UpdateFunnel::from_counts(rows))
    }

    /// Returns the distribution of each device's latest launch version.
    pub fn query_version_distribution(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<VersionShare>, AnalyticsError> {
        let rows = self.metric_rows(query, false, VERSION_COUNTS, |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(VersionShare::from_counts(rows))
    }

    /// Returns first-launch cohorts and their observed return fractions.
    pub fn query_retention(
        &self,
        query: &MetricQuery,
        days: &[u16],
    ) -> Result<Vec<RetentionCohort>, AnalyticsError> {
        RetentionCohort::validate_days(days)?;
        let rows = self.metric_rows(query, true, RETENTION_COUNTS, |row| {
            Ok((
                row.get::<_, String>(0)?,
                [row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?],
            ))
        })?;
        rows.into_iter()
            .map(|(day, sizes)| {
                let day = day
                    .parse::<NaiveDate>()
                    .map_err(|_| AnalyticsError::Query("invalid DuckDB cohort date".into()))?;
                Ok(RetentionCohort::from_counts(day, sizes, days, query.to))
            })
            .collect()
    }

    /// Aggregates a launch series using a fixed grouping and aggregate expression.
    fn query_series(
        &self,
        query: &MetricQuery,
        grain: Grain,
        aggregate: &str,
        condition: &str,
    ) -> Result<Vec<SeriesPoint>, AnalyticsError> {
        let group = match (query.group_by, grain) {
            (GroupBy::Day, Grain::Day) => "strftime(ts, '%Y-%m-%d')",
            (GroupBy::Day, Grain::Month) => "strftime(ts, '%Y-%m')",
            (GroupBy::HostApp, _) => "host_app_id::VARCHAR",
            (GroupBy::Version, _) => "version_code",
        };
        self.metric_rows(
            query,
            false,
            &format!(
                "SELECT ({group})::VARCHAR, {aggregate} FROM filtered
             WHERE event = 'MiniAppLaunch' AND {group} IS NOT NULL {condition}
             GROUP BY {group} ORDER BY {group}"
            ),
            |row| {
                Ok(SeriesPoint {
                    key: row.get(0)?,
                    value: row.get(1)?,
                })
            },
        )
    }

    /// Binds all caller-controlled values before running a bounded read-only metric query.
    fn metric_rows<T>(
        &self,
        query: &MetricQuery,
        include_history: bool,
        statement: &str,
        map_row: impl FnMut(&Row<'_>) -> duckdb::Result<T>,
    ) -> Result<Vec<T>, AnalyticsError> {
        let end = query.exclusive_end()?;
        let mut values = vec![Value::Text(end.to_string())];
        let mut filter = String::from("ts < ?::DATE");
        if !include_history {
            filter.push_str(" AND ts >= ?::DATE");
            values.push(Value::Text(query.from.to_string()));
        }
        if let Some(tenant_id) = query.tenant_id() {
            filter.push_str(" AND tenant_id = ?::UUID");
            values.push(Value::Text(tenant_id.to_string()));
        }
        if let Some(host_app_id) = query.host_app_id {
            filter.push_str(" AND host_app_id = ?::UUID");
            values.push(Value::Text(host_app_id.to_string()));
        }
        if let Some(app_ids) = &query.app_ids {
            if app_ids.is_empty() {
                return Ok(Vec::new());
            }
            let placeholders = vec!["?"; app_ids.len()].join(", ");
            filter.push_str(&format!(" AND app_id IN ({placeholders})"));
            values.extend(app_ids.iter().cloned().map(Value::Text));
        }
        if include_history {
            // The cohort predicate uses the start date after first launches have been found.
            values.push(Value::Text(query.from.to_string()));
        }

        let limit = MAX_METRIC_ROWS + 1;
        let sql = format!(
            "WITH filtered AS (SELECT * FROM events WHERE {filter}) {statement} LIMIT {limit}"
        );
        tracing::debug!(from = %query.from, to = %query.to, tenant_scoped = query.tenant_id().is_some(), "query DuckDB analytics");
        let rows = self.read(|conn| {
            conn.prepare(&sql)?
                .query_map(params_from_iter(values), map_row)?
                .collect::<duckdb::Result<Vec<_>>>()
        })?;
        if rows.len() > MAX_METRIC_ROWS {
            return Err(AnalyticsError::InvalidParams(
                "metric has more than 1000 result groups",
            ));
        }
        tracing::debug!(result_groups = rows.len(), "queried DuckDB analytics");
        Ok(rows)
    }
}
