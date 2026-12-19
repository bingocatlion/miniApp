//! Distribution route quotas using the configured HTTP limiter backend.

use std::{
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use actix_web::{dev::ServiceResponse, http::Method, web, HttpMessage, HttpRequest};
use mp_contract::{DistManifestGet, MethodSpec};
use parking_lot::Mutex;
use uuid::Uuid;

use crate::{
    config::DistConfig,
    errors::{ErrorCode, JsonApiError},
    monitoring::SystemMetrics,
};

use super::{
    add_rate_limit_headers, add_retry_after_header, credential_rate_limit_policy,
    http_rate_limit_backend_from_env, CredentialKind, CredentialRateLimitRule,
    HttpRateLimitBackend, HttpRateLimitConfig, RateLimitBackendResult, RateLimitCredential,
    RateLimitDecision,
};

const WINDOW: Duration = Duration::from_secs(60);
const SEARCH_RPM_PER_HOST: u32 = 3_000;

/// One process-wide limiter for distribution routes.
pub struct DistRateLimit {
    backend: Arc<dyn HttpRateLimitBackend>,
    metrics: Arc<SystemMetrics>,
    manifest: ManifestQuota,
    last_cleanup: Mutex<Instant>,
}

/// Limits and trusted proxy state used by manifest and launch routes.
struct ManifestQuota {
    ip_limit: HttpRateLimitConfig,
    token_limit: HttpRateLimitConfig,
    host_limit: HttpRateLimitConfig,
    launch_device_limit: HttpRateLimitConfig,
    trusted_proxies: Vec<IpAddr>,
}

impl ManifestQuota {
    /// Validates the policy for the installed manifest and launch endpoints.
    fn new(config: &DistConfig) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind};

        let limits = [
            config.manifest_rpm_per_ip,
            config.manifest_rpm_per_token,
            config.manifest_rpm_per_host,
        ];
        if limits.contains(&0) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "manifest quotas must be positive",
            ));
        }
        let trusted_proxies = config
            .trusted_proxies
            .split(',')
            .map(str::trim)
            .filter(|ip| !ip.is_empty())
            .map(|ip| ip.parse::<IpAddr>().map(|ip| ip.to_canonical()))
            .collect::<Result<_, _>>()
            .map_err(|_| {
                Error::new(
                    ErrorKind::InvalidInput,
                    "invalid address in TRUSTED_PROXIES",
                )
            })?;
        let [ip_limit, token_limit, host_limit] = limits.map(|max_requests| HttpRateLimitConfig {
            window: WINDOW,
            max_requests,
        });
        let launch = credential_rate_limit_policy(CredentialRateLimitRule::LaunchCheckDevice);
        Ok(Self {
            ip_limit,
            token_limit,
            host_limit,
            launch_device_limit: HttpRateLimitConfig {
                window: launch.window,
                max_requests: config.launch_check_rpm_per_device.get(),
            },
            trusted_proxies,
        })
    }
}

impl DistRateLimit {
    /// Opens the shared limiter backend and validates the enabled route policies.
    pub fn from_env(config: &DistConfig, metrics: Arc<SystemMetrics>) -> std::io::Result<Self> {
        Ok(Self {
            manifest: ManifestQuota::new(config)?,
            backend: http_rate_limit_backend_from_env(),
            metrics,
            last_cleanup: Mutex::new(Instant::now()),
        })
    }

    /// Check the source before token verification or release lookup.
    pub(crate) async fn check_ip(
        limiter: web::Data<Self>,
        req: &HttpRequest,
    ) -> Result<(), JsonApiError> {
        let source = limiter
            .source_ip(req)
            .map_or_else(|| "unknown".into(), |ip| ip.to_string());
        let decision = tokio::task::spawn_blocking(move || {
            limiter.cleanup_if_due();
            limiter.check(
                &format!("dist:manifest:ip:{source}"),
                &limiter.manifest.ip_limit,
                "ip",
            )
        })
        .await
        .map_err(|_| unavailable())??;
        store_decision(req, decision)
    }

    /// Check verified identities before the handler loads application data.
    pub(crate) async fn check_credentials(
        limiter: web::Data<Self>,
        req: &HttpRequest,
        host: Uuid,
    ) -> Result<(), JsonApiError> {
        let token = req
            .extensions()
            .get::<RateLimitCredential>()
            .filter(|cred| cred.kind == CredentialKind::ManifestToken)
            .map(|cred| cred.identifier.clone())
            .ok_or_else(unavailable)?;
        let decision = tokio::task::spawn_blocking(move || {
            let token_decision = limiter.check(
                &format!("dist:manifest:token:{token}"),
                &limiter.manifest.token_limit,
                "token",
            )?;
            if token_decision.result.is_err() {
                return Ok(token_decision);
            }
            let host_decision = limiter.check(
                &format!("dist:manifest:host:{host}"),
                &limiter.manifest.host_limit,
                "host",
            )?;
            Ok(more_restrictive(token_decision, host_decision))
        })
        .await
        .map_err(|_| unavailable())??;
        store_decision(req, decision)
    }

    /// Count launch requests only after the request device has been authenticated.
    pub(crate) async fn check_launch(
        limiter: web::Data<Self>,
        req: &HttpRequest,
        device: Uuid,
    ) -> Result<(), JsonApiError> {
        let decision = tokio::task::spawn_blocking(move || {
            limiter.cleanup_if_due();
            limiter.check(
                &format!("dist:launch:device:{device}"),
                &limiter.manifest.launch_device_limit,
                "device",
            )
        })
        .await
        .map_err(|_| unavailable())??;
        store_decision(req, decision)
    }

    /// Limits signed event uploads using the verified Host Key ID.
    pub(crate) async fn check_events(
        limiter: web::Data<Self>,
        req: &HttpRequest,
        host_key: Uuid,
    ) -> Result<(), JsonApiError> {
        let decision = tokio::task::spawn_blocking(move || {
            limiter.cleanup_if_due();
            limiter.check(
                &format!("dist:events:host-key:{host_key}"),
                &HttpRateLimitConfig {
                    window: WINDOW,
                    max_requests: 120,
                },
                "host",
            )
        })
        .await
        .map_err(|_| unavailable())??;
        store_decision(req, decision)
    }

    /// Limits authenticated search by host App so key rotation preserves the quota.
    pub(crate) async fn check_search(
        limiter: web::Data<Self>,
        req: &HttpRequest,
        host: Uuid,
    ) -> Result<(), JsonApiError> {
        let decision = tokio::task::spawn_blocking(move || {
            limiter.cleanup_if_due();
            limiter.check(
                &format!("dist:search:host:{host}"),
                &HttpRateLimitConfig {
                    window: WINDOW,
                    max_requests: SEARCH_RPM_PER_HOST,
                },
                "host",
            )
        })
        .await
        .map_err(|_| unavailable())??;
        store_decision(req, decision)
    }

    /// Resolve the nearest untrusted address in the chain reported by a known proxy.
    fn source_ip(&self, req: &HttpRequest) -> Option<IpAddr> {
        let peer = req.peer_addr()?.ip().to_canonical();
        if !self.manifest.trusted_proxies.contains(&peer) {
            return Some(peer);
        }

        let mut values = req.headers().get_all("x-forwarded-for");
        let Some(chain) = values.next().and_then(|value| value.to_str().ok()) else {
            return Some(peer);
        };
        if values.next().is_some() {
            return Some(peer);
        }
        for address in chain.rsplit(',') {
            let Ok(address) = address.trim().parse::<IpAddr>() else {
                return Some(peer);
            };
            let address = address.to_canonical();
            if !self.manifest.trusted_proxies.contains(&address) {
                return Some(address);
            }
        }
        Some(peer)
    }

    /// Use the existing Redis or local quota storage and count each attempted check.
    fn check(
        &self,
        key: &str,
        config: &HttpRateLimitConfig,
        dimension: &str,
    ) -> Result<RateLimitDecision, JsonApiError> {
        self.metrics.record_rate_limit_hit();
        let start = Instant::now();
        let result = self.backend.check(key, config);
        self.metrics
            .record_rate_limit_check_duration_us(start.elapsed().as_micros() as u64);
        match result {
            RateLimitBackendResult::Allowed { remaining, limit } => {
                tracing::debug!(dimension, limit, remaining, "distribution quota allowed");
                Ok(RateLimitDecision {
                    result: Ok(remaining),
                    limit,
                })
            }
            RateLimitBackendResult::Limited { retry_after, limit } => {
                self.metrics.record_rate_limit_blocked();
                tracing::debug!(dimension, limit, "distribution quota exceeded");
                Ok(RateLimitDecision {
                    result: Err(retry_after),
                    limit,
                })
            }
            RateLimitBackendResult::Unavailable => Err(unavailable()),
        }
    }

    /// Retire idle keys in the local backend without blocking other cleanup checks.
    fn cleanup_if_due(&self) {
        let Some(mut last_cleanup) = self.last_cleanup.try_lock() else {
            return;
        };
        let now = Instant::now();
        if now.duration_since(*last_cleanup) >= WINDOW {
            *last_cleanup = now;
            drop(last_cleanup);
            self.backend.cleanup_expired(WINDOW);
        }
    }
}

/// Defer the generic IP limiter only when a manifest policy will run on this catalog route.
pub(crate) fn has_manifest_quota(req: &HttpRequest) -> bool {
    req.method() == Method::GET
        && req.app_data::<web::Data<DistRateLimit>>().is_some()
        && req
            .path()
            .strip_prefix(DistManifestGet::SURFACE.prefix())
            .is_some_and(|path| mp_contract::server::path_matches(DistManifestGet::PATH, path))
}

/// Apply the distribution quota when this response has a route-level report.
pub(crate) fn apply_dist_headers<B>(response: &mut ServiceResponse<B>) -> bool {
    let report = response
        .request()
        .extensions()
        .get::<DistQuotaReport>()
        .copied();
    if let Some(DistQuotaReport(decision)) = report {
        let headers = response.headers_mut();
        add_rate_limit_headers(
            headers,
            decision.limit,
            decision.result.unwrap_or(0),
            WINDOW.as_secs(),
        );
        if let Err(delay) = decision.result {
            add_retry_after_header(
                headers,
                delay.as_secs() + u64::from(delay.subsec_nanos() > 0),
            );
        }
        return true;
    }
    false
}

#[derive(Clone, Copy)]
struct DistQuotaReport(RateLimitDecision);

/// Keep any denial, or the allowance with the fewest remaining requests.
fn more_restrictive(a: RateLimitDecision, b: RateLimitDecision) -> RateLimitDecision {
    match (a.result, b.result) {
        (Ok(_), Err(_)) => b,
        (Ok(a_left), Ok(b_left)) if (b_left, b.limit) < (a_left, a.limit) => b,
        _ => a,
    }
}

/// Pass quota metadata to response middleware and stop immediately on a denied check.
fn store_decision(req: &HttpRequest, decision: RateLimitDecision) -> Result<(), JsonApiError> {
    let mut extensions = req.extensions_mut();
    let report = extensions
        .get::<DistQuotaReport>()
        .map_or(decision, |report| more_restrictive(report.0, decision));
    extensions.insert(DistQuotaReport(report));
    decision
        .result
        .map(|_| ())
        .map_err(|_| JsonApiError::new(ErrorCode::RateLimited))
}

/// Report unavailable quota state without disclosing the key or proxy address.
fn unavailable() -> JsonApiError {
    tracing::warn!("distribution quota unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
