//! Readiness probes (`http-surface` spec「健康与就绪」, `services/mp-server.md` §3, f2 task 5.14).
//!
//! `GET /api/v1/health/ready` runs every registered [`ReadinessProbe`] with a timeout and answers
//! `{status, checks{db,migrations,audit,storage,redis,search,analytics,im}}`. Blocking probes (db,
//! migrations, audit, storage) failing → 503 `not_ready`; non-blocking ones (redis, search,
//! analytics, im) failing only mark the service `degraded` and keep 200. `GET /api/v1/health/live`
//! is always 200 while the process runs.

use actix_web::{web, HttpResponse};
use futures_util::future::{join_all, LocalBoxFuture};
use std::sync::Arc;
use std::time::Duration;

/// Per-probe time budget.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Probes whose failure makes the service not ready (spec list).
pub const BLOCKING_PROBES: &[&str] = &["db", "migrations", "audit", "storage", "im"];

/// Paths of the health surface (no business middleware applies to them).
pub fn is_health_path(path: &str) -> bool {
    path.starts_with("/api/v1/health/") || path == "/metrics" || path == "/api/v1/version"
}

/// Registers `GET /api/v1/health/live` and `GET /api/v1/health/ready` (every role).
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/api/v1/health/live", web::get().to(live_handler));
    cfg.route("/api/v1/health/ready", web::get().to(ready_handler));
}

/// Outcome of one probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeState {
    Ok,
    /// The capability is switched off in this deployment (never fails readiness).
    Disabled,
    /// Unreachable or failing; the message must not contain secrets.
    Down(String),
}

/// One dependency check.
pub trait ReadinessProbe: Send + Sync + 'static {
    /// Key in `checks` (`db`, `migrations`, …).
    fn name(&self) -> &'static str;
    fn check(&self) -> LocalBoxFuture<'static, ProbeState>;
}

/// Probe built from a closure (wiring code and tests).
pub struct FnProbe<F> {
    name: &'static str,
    f: F,
}

impl<F> FnProbe<F>
where
    F: Fn() -> LocalBoxFuture<'static, ProbeState> + Send + Sync + 'static,
{
    pub fn new(name: &'static str, f: F) -> Self {
        Self { name, f }
    }
}

impl<F> ReadinessProbe for FnProbe<F>
where
    F: Fn() -> LocalBoxFuture<'static, ProbeState> + Send + Sync + 'static,
{
    fn name(&self) -> &'static str {
        self.name
    }
    fn check(&self) -> LocalBoxFuture<'static, ProbeState> {
        (self.f)()
    }
}

/// Probe that always reports `Disabled` (capability off).
pub fn disabled_probe(name: &'static str) -> Arc<dyn ReadinessProbe> {
    Arc::new(FnProbe::new(name, || {
        Box::pin(async { ProbeState::Disabled })
    }))
}

/// Registered probes; inject as `web::Data<HealthProbes>`.
#[derive(Clone, Default)]
pub struct HealthProbes(pub Vec<Arc<dyn ReadinessProbe>>);

/// Result of a readiness evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct Readiness {
    pub ready: bool,
    pub body: serde_json::Value,
}

/// Runs all probes concurrently, each bounded by [`PROBE_TIMEOUT`].
pub async fn evaluate(probes: &HealthProbes) -> Readiness {
    let results = join_all(probes.0.iter().map(|p| {
        let name = p.name();
        let fut = p.check();
        async move {
            let state = tokio::time::timeout(PROBE_TIMEOUT, fut)
                .await
                .unwrap_or_else(|_| ProbeState::Down("timeout".into()));
            (name, state)
        }
    }))
    .await;

    let mut ready = true;
    let mut degraded = false;
    let mut checks = serde_json::Map::new();
    for (name, state) in results {
        let blocking = BLOCKING_PROBES.contains(&name);
        let entry = match &state {
            ProbeState::Ok => serde_json::json!({ "status": "ok" }),
            ProbeState::Disabled => serde_json::json!({ "status": "disabled" }),
            ProbeState::Down(reason) => {
                if blocking {
                    ready = false;
                } else {
                    degraded = true;
                }
                tracing::warn!(probe = name, blocking, %reason, "readiness probe failed");
                serde_json::json!({
                    "status": if blocking { "down" } else { "degraded" },
                    "error": reason,
                })
            }
        };
        checks.insert(name.to_string(), entry);
    }
    let status = match (ready, degraded) {
        (false, _) => "not_ready",
        (true, true) => "degraded",
        (true, false) => "ready",
    };
    Readiness {
        ready,
        body: serde_json::json!({ "status": status, "checks": checks }),
    }
}

/// `GET /api/v1/health/ready`.
pub async fn ready_handler(
    probes: Option<web::Data<HealthProbes>>,
    shutdown: Option<web::Data<crate::shutdown::ShutdownState>>,
    metrics: Option<web::Data<crate::monitoring::SystemMetrics>>,
) -> HttpResponse {
    let probes = probes.map(|p| p.get_ref().clone()).unwrap_or_default();
    let result = match shutdown.as_deref() {
        Some(state) => tokio::select! {
            biased;
            _ = state.draining() => {
                if let Some(metrics) = &metrics {
                    metrics.observe_readiness(false);
                }
                return HttpResponse::ServiceUnavailable()
                    .json(serde_json::json!({"status": "not_ready", "checks": {"shutdown": {"status": "draining"}}}));
            },
            result = evaluate(&probes) => result,
        },
        None => evaluate(&probes).await,
    };
    if let Some(metrics) = metrics {
        metrics.observe_readiness(result.body["status"] == "degraded");
    }
    if result.ready {
        HttpResponse::Ok().json(result.body)
    } else {
        HttpResponse::ServiceUnavailable().json(result.body)
    }
}

/// `GET /api/v1/health/live`.
pub async fn live_handler() -> HttpResponse {
    HttpResponse::Ok().json(serde_json::json!({ "status": "alive" }))
}

/// Database probe: acquire a pooled connection and run `SELECT 1` off the async runtime.
#[cfg(feature = "diesel-backend")]
pub fn db_probe(pool: crate::db::DbPool) -> Arc<dyn ReadinessProbe> {
    Arc::new(FnProbe::new("db", move || {
        let pool = pool.clone();
        Box::pin(async move {
            let res = tokio::task::spawn_blocking(move || {
                use diesel::RunQueryDsl;
                let mut conn = pool.get().map_err(|e| e.to_string())?;
                diesel::sql_query("SELECT 1")
                    .execute(&mut conn)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .await;
            match res {
                Ok(Ok(())) => ProbeState::Ok,
                Ok(Err(e)) => ProbeState::Down(e),
                Err(e) => ProbeState::Down(format!("probe task: {e}")),
            }
        })
    }))
}

/// Migrations probe: no compiled-in migration pending; the result is cached for `ttl`.
#[cfg(feature = "diesel-backend")]
pub fn migrations_probe(database_url: String, ttl: Duration) -> Arc<dyn ReadinessProbe> {
    use parking_lot::Mutex;
    use std::time::Instant;
    let cache: Arc<Mutex<Option<(Instant, ProbeState)>>> = Arc::new(Mutex::new(None));
    Arc::new(FnProbe::new("migrations", move || {
        let cache = cache.clone();
        let url = database_url.clone();
        Box::pin(async move {
            if let Some((at, state)) = cache.lock().clone() {
                if at.elapsed() < ttl {
                    return state;
                }
            }
            let state = match tokio::task::spawn_blocking(move || {
                crate::migration_gate::assert_no_pending(&url)
            })
            .await
            {
                Ok(Ok(())) => ProbeState::Ok,
                Ok(Err(f)) => ProbeState::Down(f.message),
                Err(e) => ProbeState::Down(format!("probe task: {e}")),
            };
            *cache.lock() = Some((Instant::now(), state.clone()));
            state
        })
    }))
}

/// Audit probe: the audit manager must exist and pass its health check (disabled → `Disabled`).
pub fn audit_probe(audit: Option<Arc<crate::audit::AuditLogManager>>) -> Arc<dyn ReadinessProbe> {
    Arc::new(FnProbe::new("audit", move || {
        let audit = audit.clone();
        Box::pin(async move {
            match audit {
                None => ProbeState::Down("audit manager not initialized".into()),
                Some(a) if !a.is_enabled() => ProbeState::Disabled,
                Some(a) => match a.health_check().await {
                    Ok(()) => ProbeState::Ok,
                    Err(_) => ProbeState::Down("audit backend unavailable".into()),
                },
            }
        })
    }))
}

/// Storage probe: one `exists` round trip on the first configured bucket.
pub fn storage_probe(
    files: Arc<tokio::sync::RwLock<crate::services::FileService>>,
) -> Arc<dyn ReadinessProbe> {
    Arc::new(FnProbe::new("storage", move || {
        let files = files.clone();
        Box::pin(async move {
            match files.read().await.storage_health().await {
                Ok(()) => ProbeState::Ok,
                Err(e) => ProbeState::Down(e),
            }
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(name: &'static str, state: ProbeState) -> Arc<dyn ReadinessProbe> {
        Arc::new(FnProbe::new(name, move || {
            let s = state.clone();
            Box::pin(async move { s })
        }))
    }

    #[actix_web::test]
    async fn disabled_and_ok_are_ready() {
        let r = evaluate(&HealthProbes(vec![
            fixed("db", ProbeState::Ok),
            fixed("search", ProbeState::Disabled),
        ]))
        .await;
        assert!(r.ready);
        assert_eq!(r.body["status"], "ready");
        assert_eq!(r.body["checks"]["search"]["status"], "disabled");
    }

    #[actix_web::test]
    async fn slow_probe_times_out_as_down() {
        let slow: Arc<dyn ReadinessProbe> = Arc::new(FnProbe::new("storage", || {
            Box::pin(async {
                tokio::time::sleep(PROBE_TIMEOUT * 2).await;
                ProbeState::Ok
            })
        }));
        tokio::time::pause();
        let r = evaluate(&HealthProbes(vec![slow])).await;
        assert!(!r.ready);
        assert_eq!(r.body["checks"]["storage"]["error"], "timeout");
    }

    #[actix_web::test]
    async fn missing_audit_manager_is_down() {
        let r = evaluate(&HealthProbes(vec![audit_probe(None)])).await;
        assert!(!r.ready);
    }
}
