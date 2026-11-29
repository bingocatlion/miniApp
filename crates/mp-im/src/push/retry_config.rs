//! The shared configuration for persisted push and retry scheduling.

use std::time::Duration;

use super::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStatus, ExternalPushFailureStore,
};
use crate::updates::types::UpdatesStorageError;

/// 外部 push 重试 worker 配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPushRetryWorkerConfig {
    pub batch_size: usize,
    pub max_attempts: u32,
    pub base_backoff_seconds: i64,
}

impl Default for ExternalPushRetryWorkerConfig {
    fn default() -> Self {
        Self {
            batch_size: 100,
            max_attempts: 3,
            base_backoff_seconds: 60,
        }
    }
}

/// 外部 push retry worker 后台循环配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPushRetryRuntimeConfig {
    pub enabled: bool,
    pub interval: Duration,
}

impl Default for ExternalPushRetryRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(30),
        }
    }
}

impl ExternalPushRetryRuntimeConfig {
    /// Loads the positive overrides from the deployment environment.
    pub fn from_env() -> Self {
        let default = Self::default();
        Self {
            enabled: env_bool("EXTERNAL_PUSH_RETRY_WORKER_ENABLED", default.enabled),
            interval: Duration::from_secs(env_u64(
                "EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS",
                default.interval.as_secs(),
            )),
        }
    }
}

impl ExternalPushRetryWorkerConfig {
    /// Loads the positive overrides from the deployment environment.
    pub fn from_env() -> Self {
        let default = Self::default();
        Self {
            batch_size: env_usize("EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE", default.batch_size),
            max_attempts: env_u32(
                "EXTERNAL_PUSH_RETRY_WORKER_MAX_ATTEMPTS",
                default.max_attempts,
            ),
            base_backoff_seconds: env_i64(
                "EXTERNAL_PUSH_RETRY_WORKER_BASE_BACKOFF_SECONDS",
                default.base_backoff_seconds,
            ),
        }
    }
}

/// Returns the next due time using the bounded exponential schedule shared by both gateways.
pub fn next_retry_at(now: i64, base_backoff_seconds: i64, attempt: u32) -> i64 {
    let multiplier = 2_i64.pow(attempt.saturating_sub(1).min(10));
    now.saturating_add(base_backoff_seconds.max(1).saturating_mul(multiplier))
}

/// Reclaims an expired lease and claims the next attempt through conditional updates.
pub fn claim_due_retry(
    store: &dyn ExternalPushFailureStore,
    record: &ExternalPushFailureRecord,
    now: i64,
    lease_until: i64,
) -> Result<Option<u32>, UpdatesStorageError> {
    let key = record.failure_key();
    if record.status == ExternalPushFailureStatus::Retrying
        && !store.recover_expired_retrying(&key, record.attempt_count, now)?
    {
        return Ok(None);
    }
    let attempt = record.attempt_count.saturating_add(1);
    Ok(store
        .claim_retrying(&key, record.attempt_count, attempt, lease_until)?
        .then_some(attempt))
}

fn env_bool(key: &str, default: bool) -> bool {
    std::env::var(key)
        .ok()
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "on"))
        .unwrap_or(default)
}

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_u32(key: &str, default: u32) -> u32 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_i64(key: &str, default: i64) -> i64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}
