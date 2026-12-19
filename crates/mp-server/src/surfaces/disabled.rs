//! "Mounted but disabled" routes (`http-surface` spec「编译关闭的可选能力返回专用码」, f2 task 5.13).
//!
//! When an optional capability is compiled out or switched off, its catalog methods still answer
//! with the capability's code instead of 1002: IM 3800 (build without feature `im`), search 3500
//! (`SEARCH_ENGINE=none`), analytics 3600 (`ANALYTICS_BACKEND=none`). These routes are registered
//! directly, not through `mp_contract::server::mount`, so `routes --json` and the coverage report do
//! not count them as implemented.

use crate::config::AppConfig;
use crate::errors::{ErrorCode, JsonApiError};
use actix_web::{web, HttpRequest, HttpResponse, ResponseError};
use mp_contract::{HttpMethod, MethodSpec, Surface};

/// Which optional capabilities this process serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureSwitches {
    /// Compiled with feature `im`.
    pub im: bool,
    /// `SEARCH_ENGINE` is not `none`.
    pub search: bool,
    /// `ANALYTICS_BACKEND` is not `none` / `disabled`.
    pub analytics: bool,
}

impl FeatureSwitches {
    /// Switches from the loaded configuration and the build features.
    pub fn from_config(cfg: &AppConfig) -> Self {
        Self {
            im: cfg!(feature = "im"),
            search: !cfg.search.engine.eq_ignore_ascii_case("none"),
            analytics: cfg.analytics.enabled,
        }
    }

    /// Everything off except what the build compiled in (route listing, tests).
    pub fn all_off() -> Self {
        Self {
            im: cfg!(feature = "im"),
            search: false,
            analytics: false,
        }
    }
}

fn route_for(method: HttpMethod) -> actix_web::Route {
    match method {
        HttpMethod::Get => web::get(),
        HttpMethod::Post => web::post(),
        HttpMethod::Put => web::put(),
        HttpMethod::Patch => web::patch(),
        HttpMethod::Delete => web::delete(),
    }
}

/// Registers `M` inside the scope `scope_prefix` (when its path belongs there) answering `code`.
fn disabled<M: MethodSpec>(cfg: &mut web::ServiceConfig, scope_prefix: &str, code: ErrorCode) {
    let full = format!("{}{}", M::SURFACE.prefix(), M::PATH);
    let Some(rel) = full.strip_prefix(scope_prefix) else {
        return;
    };
    if !(rel.is_empty() || rel.starts_with('/')) {
        return;
    }
    let id = M::ID;
    cfg.route(
        rel,
        route_for(M::METHOD).to(move |req: HttpRequest| async move {
            tracing::debug!(method = id, path = %req.path(), code = code.code(), "capability disabled");
            JsonApiError::new(code).error_response()
        }),
    );
}

/// Answers for the Open IM path and its descendants when IM is compiled out.
async fn open_im_disabled(req: HttpRequest) -> HttpResponse {
    let code = ErrorCode::ImDisabled;
    tracing::debug!(method = %req.method(), code = code.code(), "Open IM disabled");
    JsonApiError::new(code).error_response()
}

/// Mounts the disabled-capability routes of `surface` into the scope being built.
pub fn mount(
    surface: Surface,
    scope_prefix: &str,
    cfg: &mut web::ServiceConfig,
    switches: &FeatureSwitches,
) {
    use mp_contract::*;
    if !switches.im {
        let c = ErrorCode::ImDisabled;
        match surface {
            Surface::Tenant => {
                disabled::<TenantHostAppsPushCredentialsPut>(cfg, scope_prefix, c);
                disabled::<TenantHostAppsPushCredentialsDelete>(cfg, scope_prefix, c);
            }
            Surface::Admin => disabled::<AdminRealtimeCredentialsIssue>(cfg, scope_prefix, c),
            Surface::Oauth => disabled::<OauthImCredentials>(cfg, scope_prefix, c),
            Surface::Open => {
                cfg.service(web::scope("/im").default_service(web::to(open_im_disabled)));
                disabled::<OpenNotifySend>(cfg, scope_prefix, c);
            }
            _ => {}
        }
    }
    if !switches.search {
        let c = ErrorCode::SearchDisabled;
        match surface {
            Surface::Admin => {
                disabled::<AdminSearchIndexesHealth>(cfg, scope_prefix, c);
                disabled::<AdminSearchIndexesList>(cfg, scope_prefix, c);
                disabled::<AdminSearchIndexesRebuild>(cfg, scope_prefix, c);
            }
            _ => {}
        }
    }
    if !switches.analytics {
        let c = ErrorCode::AnalyticsDisabled;
        match surface {
            Surface::Admin => {
                disabled::<AdminAnalyticsBackendBackfill>(cfg, scope_prefix, c);
                disabled::<AdminAnalyticsBackendGet>(cfg, scope_prefix, c);
                disabled::<AdminAnalyticsBackendSwitch>(cfg, scope_prefix, c);
                disabled::<AdminAnalyticsQuery>(cfg, scope_prefix, c);
            }
            Surface::Dev => disabled::<DevAnalyticsQuery>(cfg, scope_prefix, c),
            Surface::Tenant => {
                disabled::<TenantAnalyticsExport>(cfg, scope_prefix, c);
                disabled::<TenantAnalyticsQuery>(cfg, scope_prefix, c);
            }
            _ => {}
        }
    }
}

/// Registers disabled search routes after any available business handlers.
pub(super) fn mount_search_fallback(
    surface: Surface,
    scope_prefix: &str,
    cfg: &mut web::ServiceConfig,
    switches: &FeatureSwitches,
) {
    use mp_contract::{DevSearch, DistSearch, TenantSearch};
    if switches.search {
        return;
    }
    let code = ErrorCode::SearchDisabled;
    match surface {
        Surface::Dev => disabled::<DevSearch>(cfg, scope_prefix, code),
        Surface::Dist => disabled::<DistSearch>(cfg, scope_prefix, code),
        Surface::Tenant => disabled::<TenantSearch>(cfg, scope_prefix, code),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_off_keeps_compiled_im() {
        let s = FeatureSwitches::all_off();
        assert_eq!(s.im, cfg!(feature = "im"));
        assert!(!s.search && !s.analytics);
    }
}
