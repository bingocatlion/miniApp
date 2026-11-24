//! Startup dependency policies for required services and degradable adapters.

use std::io;

/// Validates the Redis topology up front and checks reachability only through readiness.
#[cfg(feature = "redis-cache")]
pub fn redis_readiness_probe(
    backend: &str,
) -> Result<std::sync::Arc<dyn crate::health::ReadinessProbe>, crate::cache::CacheError> {
    use crate::cache::{CacheError, RedisConfig, UnifiedRedisClient};
    use crate::health::{self, FnProbe, ProbeState};
    use std::sync::Arc;

    if !backend.eq_ignore_ascii_case("redis") {
        return Ok(health::disabled_probe("redis"));
    }
    let client = Arc::new(
        UnifiedRedisClient::new_lazy(RedisConfig::from_platform_env()?).map_err(|_| {
            CacheError::Configuration("invalid Redis topology seed configuration".into())
        })?,
    );
    tracing::debug!(
        "configured platform Redis cache in {} mode",
        client.mode_name()
    );
    Ok(Arc::new(FnProbe::new("redis", move || {
        let client = client.clone();
        Box::pin(async move {
            if client.is_healthy().await {
                ProbeState::Ok
            } else {
                ProbeState::Down("Redis unavailable".into())
            }
        })
    })))
}

/// Reports disabled, healthy or degraded without exposing the endpoint or credentials.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub fn search_readiness_probe(
    client: Option<std::sync::Arc<crate::search::client::SearchClient>>,
) -> std::sync::Arc<dyn crate::health::ReadinessProbe> {
    use crate::health::{self, FnProbe, ProbeState};
    use std::sync::Arc;

    let Some(client) = client else {
        return health::disabled_probe("search");
    };
    Arc::new(FnProbe::new("search", move || {
        let client = client.clone();
        Box::pin(async move {
            if matches!(client.check_health().await, Ok(health) if health.healthy) {
                ProbeState::Ok
            } else {
                ProbeState::Down("search backend unavailable".into())
            }
        })
    }))
}

/// Returns a required dependency or a sanitized startup error.
pub fn required_dependency<T, E>(name: &'static str, result: Result<T, E>) -> io::Result<T> {
    match result {
        Ok(dependency) => Ok(dependency),
        Err(_) => {
            log::error!("required startup dependency failed: {name}");
            Err(io::Error::other(format!("{name} initialization failed")))
        }
    }
}

/// Returns an optional dependency, logging a sanitized warning when it is unavailable.
pub fn optional_dependency<T>(name: &'static str, result: Option<T>) -> Option<T> {
    if result.is_none() {
        log::warn!("optional startup dependency unavailable; degraded mode selected: {name}");
    }
    result
}
