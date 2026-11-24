//! Validates compiled adapter availability before server dependencies are initialized.

use super::AnalyticsConfig;
use crate::analytics::{AnalyticsBackend, AnalyticsError};
use crate::roles::{Role, RoleSet};

/// Validates the configured analytics selector and returns the backend for server startup.
pub fn validate(
    analytics: &AnalyticsConfig,
    roles: &RoleSet,
) -> Result<AnalyticsBackend, AnalyticsError> {
    let backend = AnalyticsBackend::from_str(&analytics.backend).ok_or_else(|| {
        AnalyticsError::Configuration(
            "ANALYTICS_BACKEND must be none, duckdb, or clickhouse".into(),
        )
    })?;
    match backend {
        AnalyticsBackend::DuckDB if !roles.roles().eq([Role::All]) => Err(
            AnalyticsError::Configuration("ANALYTICS_BACKEND=duckdb requires MP_ROLE=all".into()),
        ),
        AnalyticsBackend::DuckDB if !cfg!(feature = "analytics-duckdb") => {
            Err(AnalyticsError::Configuration(
                "ANALYTICS_BACKEND=duckdb requires the analytics-duckdb Cargo feature".into(),
            ))
        }
        AnalyticsBackend::ClickHouse if !cfg!(feature = "analytics-clickhouse") => {
            Err(AnalyticsError::Configuration(
                "ANALYTICS_BACKEND=clickhouse requires the analytics-clickhouse Cargo feature"
                    .into(),
            ))
        }
        _ => Ok(backend),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// None and its legacy alias always select the disabled backend for any server role.
    #[test]
    fn accepts_disabled_analytics_without_backend_features() {
        for name in ["none", "disabled"] {
            let config = AnalyticsConfig {
                backend: name.into(),
                ..AnalyticsConfig::default()
            };
            assert_eq!(
                validate(&config, &RoleSet::parse("api,worker").unwrap()).unwrap(),
                AnalyticsBackend::None
            );
        }
    }

    /// Supported analytics deployments pass validation when their feature is present.
    #[test]
    fn validates_available_backends_without_opening_connections() {
        for (name, role, feature_enabled, expected) in [
            (
                "duckdb",
                "all",
                cfg!(feature = "analytics-duckdb"),
                AnalyticsBackend::DuckDB,
            ),
            (
                "clickhouse",
                "api,worker",
                cfg!(feature = "analytics-clickhouse"),
                AnalyticsBackend::ClickHouse,
            ),
        ] {
            let config = AnalyticsConfig {
                backend: name.into(),
                ..AnalyticsConfig::default()
            };
            let result = validate(&config, &RoleSet::parse(role).unwrap());
            if feature_enabled {
                assert_eq!(result.unwrap(), expected);
            } else {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains(&format!("analytics-{name} Cargo feature")));
            }
        }
    }
}
