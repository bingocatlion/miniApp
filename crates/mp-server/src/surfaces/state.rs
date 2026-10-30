//! Aggregated application state (`services/mp-server.md` §6).
//!
//! Handlers take `web::Data<AppState>` instead of one `web::Data` per service, so a missing
//! injection cannot surface as a 500 at request time. Domain service groups (`identity`, `saas`,
//! `developer`, `miniapp`, `review`, `release`, `dist`, `oauth`, `notify`) are added as fields by the
//! change that introduces each domain (f3 onwards); f2 carries the shared infrastructure.

use crate::audit::AuditLogManager;
use crate::config::AppConfig;
use crate::i18n::I18n;
use crate::monitoring::SystemMetrics;
use crate::pagination::CursorCodec;
use crate::services::FileService;
use casbin::Enforcer;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Shared state injected once per worker with `App::app_data(web::Data::from(state))`.
#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<AppConfig>,
    pub i18n: Arc<I18n>,
    pub metrics: Arc<SystemMetrics>,
    /// Diesel pool; only middleware and `TenantTx` use it directly.
    #[cfg(feature = "diesel-backend")]
    pub pool: Option<crate::db::DbPool>,
    /// `None` when the audit backend failed to start (logged at startup).
    pub audit: Option<Arc<AuditLogManager>>,
    /// File storage service (wraps the configured `StorageBackend`).
    pub files: Arc<RwLock<FileService>>,
    pub enforcer: Arc<RwLock<Enforcer>>,
    /// Signs and verifies list cursors (`pagination::CursorParams`).
    pub cursor: CursorCodec,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("audit", &self.audit.is_some())
            .finish_non_exhaustive()
    }
}
