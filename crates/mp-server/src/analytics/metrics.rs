use std::num::NonZeroU16;

use chrono::{Days, NaiveDate};
use uuid::Uuid;

use super::AnalyticsError;

pub(super) const MAX_METRIC_ROWS: usize = 1000;

/// Analytics scope selected after the caller has been authorized.
#[derive(Debug, Clone, Copy)]
pub enum MetricScope {
    Tenant {
        tenant_id: Uuid,
        retention_days: NonZeroU16,
    },
    Operations {
        tenant_id: Option<Uuid>,
    },
}

/// Requested grouping of activity and launch series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Day,
    HostApp,
    Version,
}

/// Calendar grain for active device counts.
#[derive(Debug, Clone, Copy)]
pub enum Grain {
    Day,
    Month,
}

/// Inclusive UTC dates and dimensions for an authorized metric request.
#[derive(Debug, Clone)]
pub struct MetricQuery {
    pub scope: MetricScope,
    pub app_ids: Option<Vec<String>>,
    pub host_app_id: Option<Uuid>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub group_by: GroupBy,
}

impl MetricQuery {
    /// Returns the bound tenant for tenant queries and tenant-scoped operations queries.
    pub(super) fn tenant_id(&self) -> Option<Uuid> {
        match self.scope {
            MetricScope::Tenant { tenant_id, .. } => Some(tenant_id),
            MetricScope::Operations { tenant_id } => tenant_id,
        }
    }

    /// Validates the requested span and converts the inclusive upper day to an exclusive bound.
    pub(super) fn exclusive_end(&self) -> Result<NaiveDate, AnalyticsError> {
        let max_days = match self.scope {
            MetricScope::Tenant { retention_days, .. } => i64::from(retention_days.get().min(90)),
            MetricScope::Operations { .. } => 365,
        };
        let span = self.to.signed_duration_since(self.from).num_days();
        if !(0..=max_days).contains(&span) {
            return Err(AnalyticsError::InvalidParams(
                "date span exceeds the permitted window",
            ));
        }
        if self
            .app_ids
            .as_ref()
            .is_some_and(|ids| ids.len() > MAX_METRIC_ROWS)
        {
            return Err(AnalyticsError::InvalidParams("too many app filters"));
        }
        self.to
            .succ_opt()
            .ok_or(AnalyticsError::InvalidParams("end date is out of range"))
    }
}

/// An ordered activity or launch count with a date, host UUID or version code key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesPoint {
    pub key: String,
    pub value: u64,
}

/// Count of failed update events with one normalized reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureReason {
    pub reason: String,
    pub count: u64,
}

/// Counts of the four update event types in the requested window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateFunnel {
    pub check: u64,
    pub downloaded: u64,
    pub applied: u64,
    pub failed: u64,
    pub failure_reasons: Vec<FailureReason>,
}

impl UpdateFunnel {
    /// Builds funnel totals from database counts, preserving the ordering of failure reasons.
    pub(super) fn from_counts(rows: Vec<(String, String, u64)>) -> Self {
        let mut funnel = Self::default();
        for (event, reason, count) in rows {
            match event.as_str() {
                "UpdateCheck" => funnel.check += count,
                "UpdateDownloaded" => funnel.downloaded += count,
                "UpdateApplied" => funnel.applied += count,
                "UpdateFailed" => {
                    funnel.failed += count;
                    funnel.failure_reasons.push(FailureReason { reason, count });
                }
                _ => continue,
            }
        }
        funnel
    }
}

/// Devices whose latest launch used a version, and their share as a fraction.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionShare {
    pub version_code: i64,
    pub devices: u64,
    pub share: f64,
}

impl VersionShare {
    /// Computes shares against the total number of counted devices across versions.
    pub(super) fn from_counts(rows: Vec<(i64, u64)>) -> Vec<Self> {
        let total = rows.iter().map(|(_, count)| count).sum::<u64>();
        rows.into_iter()
            .map(|(version_code, devices)| Self {
                version_code,
                devices,
                share: devices as f64 / total as f64,
            })
            .collect()
    }
}

/// First-launch cohort and return fractions, when the corresponding day is observed.
#[derive(Debug, Clone, PartialEq)]
pub struct RetentionCohort {
    pub day: NaiveDate,
    pub size: u64,
    pub d1: Option<f64>,
    pub d7: Option<f64>,
    pub d30: Option<f64>,
}

impl RetentionCohort {
    /// Rejects unsupported retention intervals before sending a query.
    pub(super) fn validate_days(days: &[u16]) -> Result<(), AnalyticsError> {
        if days.iter().any(|day| !matches!(day, 1 | 7 | 30)) {
            return Err(AnalyticsError::InvalidParams(
                "retention intervals must be 1, 7, or 30 days",
            ));
        }
        Ok(())
    }

    /// Computes return fractions only for requested dates observed within the query window.
    pub(super) fn from_counts(
        day: NaiveDate,
        sizes: [u64; 4],
        requested: &[u16],
        end: NaiveDate,
    ) -> Self {
        let [size, d1, d7, d30] = sizes;
        let rate = |offset, returns| {
            (requested.contains(&offset)
                && day
                    .checked_add_days(Days::new(u64::from(offset)))
                    .is_some_and(|check| check <= end))
            .then(|| returns as f64 / size as f64)
        };
        Self {
            day,
            size,
            d1: rate(1, d1),
            d7: rate(7, d7),
            d30: rate(30, d30),
        }
    }
}
