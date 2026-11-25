//! Validates compiled adapter availability before server dependencies are initialized.

use config::{Config, ConfigError, Map, Source, Value, ValueKind};

use super::{AppConfig, StorageModeConfig};
use crate::analytics::{AnalyticsBackend, AnalyticsError};
use crate::audit::AuditLogBackend;
use crate::roles::{Role, RoleSet};
use crate::search::{config::SearchBackend, error::SearchError};

/// Selectors shared by the platform's six adapter groups.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
pub struct AdaptersConfig {
    pub storage: BackendSelector,
    pub cache: BackendSelector,
    pub mq: BackendSelector,
    pub search: BackendSelector,
    pub analytics: BackendSelector,
    pub audit: BackendSelector,
}

/// Configuration selector for one adapter group.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct BackendSelector {
    pub backend: String,
}

impl Default for AdaptersConfig {
    /// Defaults match the service's behavior when no adapter selector is supplied.
    fn default() -> Self {
        Self {
            storage: BackendSelector {
                backend: "local".into(),
            },
            cache: BackendSelector {
                backend: "none".into(),
            },
            mq: BackendSelector {
                backend: "basu".into(),
            },
            search: BackendSelector {
                backend: "none".into(),
            },
            analytics: BackendSelector {
                backend: "none".into(),
            },
            audit: BackendSelector {
                backend: super::default_audit_backend(),
            },
        }
    }
}

const LEGACY_SELECTORS: [(&str, &str, &str); 4] = [
    ("filesystem", "storage_mode", "storage"),
    ("search", "engine", "search"),
    ("analytics", "backend", "analytics"),
    ("audit", "backend", "audit"),
];

/// Projects legacy keys into the canonical table within one configuration layer.
#[derive(Debug, Clone)]
pub(super) struct SelectorLayer<S>(pub S);

impl<S: Source + Clone + Send + Sync + 'static> Source for SelectorLayer<S> {
    /// Preserves the configuration source when cloning a builder.
    fn clone_into_box(&self) -> Box<dyn Source + Send + Sync> {
        Box::new(self.clone())
    }

    /// Normalizes legacy names before this layer can override earlier values.
    fn collect(&self) -> Result<Map<String, Value>, ConfigError> {
        let mut root = Value::from(Map::<String, Value>::new());
        // Environment sources contain dotted paths while TOML already has nested tables.
        self.0.collect_to(&mut root)?;
        let ValueKind::Table(mut layer) = root.kind else {
            return Err(ConfigError::Message(
                "configuration layer must be a table".into(),
            ));
        };
        for (section, key, name) in LEGACY_SELECTORS {
            let legacy = layer.get(section).and_then(|entry| match &entry.kind {
                ValueKind::Table(table) => table.get(key).cloned(),
                _ => None,
            });
            let Some(value) = legacy else { continue };
            let Some(adapters) = table_entry(&mut layer, "adapters") else {
                continue;
            };
            let Some(selector) = table_entry(adapters, name) else {
                continue;
            };
            selector.entry("backend".into()).or_insert(value);
        }
        Ok(layer)
    }
}

/// Returns a nested table while leaving malformed settings for deserialization to reject.
fn table_entry<'a>(
    table: &'a mut Map<String, Value>,
    key: &str,
) -> Option<&'a mut Map<String, Value>> {
    let entry = table
        .entry(key.into())
        .or_insert_with(|| Value::from(Map::<String, Value>::new()));
    match &mut entry.kind {
        ValueKind::Table(table) => Some(table),
        _ => None,
    }
}

/// Applies resolved selectors to existing adapter consumers and preserves legacy defaults.
pub(super) fn apply_selectors(source: &Config, app: &mut AppConfig) {
    if source.get::<Value>("adapters.storage.backend").is_err() {
        app.adapters.storage.backend = app.filesystem.storage_mode.backend_name().into();
    } else if let Some(mode) = StorageModeConfig::from_backend(&app.adapters.storage.backend) {
        app.filesystem.storage_mode = mode;
    }
    for (path, selector, legacy) in [
        (
            "adapters.search.backend",
            &mut app.adapters.search,
            &mut app.search.engine,
        ),
        (
            "adapters.analytics.backend",
            &mut app.adapters.analytics,
            &mut app.analytics.backend,
        ),
        (
            "adapters.audit.backend",
            &mut app.adapters.audit,
            &mut app.audit.backend,
        ),
    ] {
        if source.get::<Value>(path).is_ok() {
            legacy.clone_from(&selector.backend);
        } else {
            selector.backend.clone_from(legacy);
        }
    }
    let defaults = AdaptersConfig::default();
    if source.get::<Value>("adapters.cache.backend").is_err() {
        app.adapters.cache = defaults.cache;
    }
    if source.get::<Value>("adapters.mq.backend").is_err() {
        app.adapters.mq = defaults.mq;
    }
}

/// Adapter selections that have passed startup validation.
pub struct ValidatedAdapters {
    pub analytics: AnalyticsBackend,
    pub search: Option<SearchBackend>,
    pub mq: crate::mq::MqBackend,
}

/// A configuration error reported before server dependencies are initialized.
#[derive(Debug, thiserror::Error)]
pub enum AdapterConfigError {
    #[error(transparent)]
    Analytics(#[from] AnalyticsError),
    #[error(transparent)]
    Search(#[from] SearchError),
    #[error("{key} must be {allowed}")]
    InvalidSelector {
        key: &'static str,
        allowed: &'static str,
    },
    #[error("{key} requires the {feature} Cargo feature")]
    MissingFeature {
        key: &'static str,
        feature: &'static str,
    },
}

/// Resolves the configured adapters without contacting services.
pub fn validate(
    config: &AppConfig,
    roles: &RoleSet,
) -> Result<ValidatedAdapters, AdapterConfigError> {
    let mq = validate_platform_adapters(&config.adapters)?;
    let search = validate_search(&config.adapters.search.backend)?;
    let analytics = validate_analytics(&config.adapters.analytics.backend, roles)?;
    tracing::debug!(?search, ?analytics, %mq, "validated adapter selectors");
    Ok(ValidatedAdapters {
        analytics,
        search,
        mq,
    })
}

/// Checks the storage, cache, bus and audit selectors without starting their clients.
fn validate_platform_adapters(
    config: &AdaptersConfig,
) -> Result<crate::mq::MqBackend, AdapterConfigError> {
    use crate::mq::MqBackend;
    let storage = StorageModeConfig::from_backend(&config.storage.backend).ok_or(
        AdapterConfigError::InvalidSelector {
            key: "STORAGE_BACKEND",
            allowed: "local, proxy_s3, or direct_s3",
        },
    )?;
    if storage != StorageModeConfig::Local {
        require_feature(
            "STORAGE_BACKEND",
            "s3-storage",
            cfg!(feature = "s3-storage"),
        )?;
    }
    match config.cache.backend.to_ascii_lowercase().as_str() {
        "none" => {}
        "redis" => require_feature(
            "CACHE_BACKEND",
            "redis-cache",
            cfg!(feature = "redis-cache"),
        )?,
        _ => {
            return Err(AdapterConfigError::InvalidSelector {
                key: "CACHE_BACKEND",
                allowed: "none or redis",
            })
        }
    }
    let mq = match config.mq.backend.to_ascii_lowercase().as_str() {
        "basu" => MqBackend::Basu,
        "nats" => {
            require_feature("MQ_BACKEND", "mq-nats", cfg!(feature = "mq-nats"))?;
            MqBackend::Nats
        }
        _ => {
            return Err(AdapterConfigError::InvalidSelector {
                key: "MQ_BACKEND",
                allowed: "basu or nats",
            })
        }
    };
    let audit = AuditLogBackend::from_str(&config.audit.backend).ok_or(
        AdapterConfigError::InvalidSelector {
            key: "AUDIT_BACKEND",
            allowed: "db, file, quickwit, or none",
        },
    )?;
    if audit == AuditLogBackend::Database {
        require_feature(
            "AUDIT_BACKEND",
            "diesel-backend",
            cfg!(feature = "diesel-backend"),
        )?;
    }
    Ok(mq)
}

/// Names the required Cargo feature when the selected platform adapter is unavailable.
fn require_feature(
    key: &'static str,
    feature: &'static str,
    compiled: bool,
) -> Result<(), AdapterConfigError> {
    if !compiled {
        return Err(AdapterConfigError::MissingFeature { key, feature });
    }
    Ok(())
}

/// Resolves the search selector, rejecting engines absent from this binary.
fn validate_search(engine: &str) -> Result<Option<SearchBackend>, SearchError> {
    let (backend, compiled, feature) = match engine.to_ascii_lowercase().as_str() {
        "none" => return Ok(None),
        "typesense" => (
            SearchBackend::Typesense,
            cfg!(feature = "search-typesense"),
            "search-typesense",
        ),
        "meilisearch" => (
            SearchBackend::Meilisearch,
            cfg!(feature = "search-meilisearch"),
            "search-meilisearch",
        ),
        _ => {
            return Err(SearchError::ConfigError(
                "SEARCH_ENGINE must be none, typesense, or meilisearch".into(),
            ))
        }
    };
    if !compiled {
        return Err(SearchError::ConfigError(format!(
            "selected SEARCH_ENGINE requires the {feature} Cargo feature"
        )));
    }
    Ok(Some(backend))
}

/// Validates the configured analytics selector and returns the backend for server startup.
fn validate_analytics(name: &str, roles: &RoleSet) -> Result<AnalyticsBackend, AnalyticsError> {
    let backend = AnalyticsBackend::from_str(name).ok_or_else(|| {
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
            assert_eq!(
                validate_analytics(name, &RoleSet::parse("api,worker").unwrap()).unwrap(),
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
            let result = validate_analytics(name, &RoleSet::parse(role).unwrap());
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
