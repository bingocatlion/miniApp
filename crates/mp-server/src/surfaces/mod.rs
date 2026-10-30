//! The seven API surfaces (`_conventions/api-conventions.md` §1, `services/mp-server.md` §5–6).
//!
//! Each surface served by the process role gets its catalog methods (mounted by the domain modules
//! with `mp_contract::server::mount`) followed by a catch-all `web::Scope` for its prefix. A path inside a scope
//! that no method claims, and any path outside every scope, answers HTTP 404 with the 1002
//! envelope (`http-surface` spec「七个面的路径前缀与身份」).

pub mod state;

pub use state::AppState;

use crate::errors::{ErrorCode, JsonApiError};
use crate::roles::Surface as RoleSurface;
use actix_web::{web, HttpRequest, HttpResponse, ResponseError};
use mp_contract::Surface;
use std::collections::BTreeSet;

/// URL prefix of each business surface scope, in mount order.
pub const SURFACE_PREFIXES: &[(Surface, &str)] = &[
    (Surface::Public, "/api/v1/public"),
    (Surface::Dev, "/api/v1/dev"),
    (Surface::Tenant, "/api/v1/tenant"),
    (Surface::Admin, "/api/v1/admin"),
    (Surface::Dist, "/v1/dist"),
    (Surface::Oauth, "/oauth2"),
    (Surface::Oauth, "/.well-known"),
    (Surface::Open, "/v1/open"),
];

/// Role-level surface that serves a contract surface scope (`roles::RoleSet::surfaces`).
fn role_surface(surface: Surface, prefix: &str) -> RoleSurface {
    match surface {
        Surface::Dev | Surface::Tenant | Surface::Admin => RoleSurface::Console,
        Surface::Public => RoleSurface::Public,
        Surface::Dist => RoleSurface::Dist,
        Surface::Oauth if prefix == "/.well-known" => RoleSurface::WellKnown,
        Surface::Oauth => RoleSurface::OAuth,
        Surface::Open => RoleSurface::Open,
    }
}

/// `mp_contract::server::Wrap` for mounted catalog methods: success bodies get the
/// `{code:0,message,data}` envelope, undecodable input gets 1001.
#[derive(Debug, Clone, Copy, Default)]
pub struct Envelope;

impl mp_contract::server::Wrap for Envelope {
    fn wrap<T: serde::Serialize>(&self, value: T) -> HttpResponse {
        let message = crate::i18n::global()
            .map(|i| i.success(&crate::request_context::current_locale(), "ok"))
            .unwrap_or_else(|| "ok".to_string());
        HttpResponse::Ok().json(crate::errors::SuccessResponse::with_data(message, value))
    }

    fn invalid_input(&self, reason: String) -> HttpResponse {
        tracing::debug!(%reason, "request input rejected");
        JsonApiError::invalid_fields(&[("body", "invalid")]).error_response()
    }
}

/// Default service: 404 with the `ResourceNotFound` (1002) envelope.
pub async fn not_mounted(req: HttpRequest) -> HttpResponse {
    tracing::debug!(method = %req.method(), path = %req.path(), "route not mounted");
    JsonApiError::new(ErrorCode::ResourceNotFound).error_response()
}

/// Mounts every business surface in `served`: first `mount` registers the surface's catalog
/// methods (full paths, via `mp_contract::server::mount`), then a catch-all scope for the surface
/// prefix sends unclaimed paths to [`not_mounted`]. Actix matches in registration order, so
/// mounted methods win over the catch-all.
pub fn configure(
    cfg: &mut web::ServiceConfig,
    served: &BTreeSet<RoleSurface>,
    mount: impl Fn(Surface, &mut web::ServiceConfig),
) {
    let mut mounted_surfaces = BTreeSet::new();
    for (surface, prefix) in SURFACE_PREFIXES {
        if !served.contains(&role_surface(*surface, prefix)) {
            continue;
        }
        if mounted_surfaces.insert(*surface) {
            mount(*surface, cfg);
        }
        tracing::debug!(?surface, prefix, "mounting surface scope");
        cfg.service(web::scope(prefix).default_service(web::to(not_mounted)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_contract_surface_has_a_scope() {
        for s in [
            Surface::Public,
            Surface::Dev,
            Surface::Tenant,
            Surface::Admin,
            Surface::Dist,
            Surface::Oauth,
            Surface::Open,
        ] {
            assert!(SURFACE_PREFIXES.iter().any(|(x, _)| *x == s), "{s:?}");
        }
    }

    #[test]
    fn contract_prefixes_match_scopes() {
        for (surface, prefix) in SURFACE_PREFIXES {
            if *surface != Surface::Oauth {
                assert_eq!(surface.prefix(), *prefix);
            }
        }
    }

    #[test]
    fn well_known_belongs_to_its_role_surface() {
        assert_eq!(
            role_surface(Surface::Oauth, "/.well-known"),
            RoleSurface::WellKnown
        );
        assert_eq!(role_surface(Surface::Oauth, "/oauth2"), RoleSurface::OAuth);
        assert_eq!(
            role_surface(Surface::Tenant, "/api/v1/tenant"),
            RoleSurface::Console
        );
    }
}
