//! The seven API surfaces (`_conventions/api-conventions.md` §1, `services/mp-server.md` §5–6).
//!
//! Each surface served by the process role is one `web::Scope` with its own middleware chain; the
//! domain modules mount their catalog methods inside it with [`mount_method`]. A path inside a scope
//! that no method claims, and any path outside every scope, answers HTTP 404 with the 1002
//! envelope (`http-surface` spec「七个面的路径前缀与身份」).

pub mod console;
pub mod state;

pub use console::ConsoleDeps;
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

/// Per-surface chain collaborators.
#[derive(Clone)]
pub struct SurfaceChains {
    pub console: ConsoleDeps,
}

/// Mounts every business surface in `served` as a `web::Scope` carrying its middleware chain.
/// `mount(surface, scope_prefix, cfg)` registers the surface's catalog methods inside the scope
/// (see [`mount_method`]); unclaimed paths in the scope answer [`not_mounted`].
pub fn configure(
    cfg: &mut web::ServiceConfig,
    served: &BTreeSet<RoleSurface>,
    chains: &SurfaceChains,
    mount: impl Fn(Surface, &str, &mut web::ServiceConfig),
) {
    for (surface, prefix) in SURFACE_PREFIXES {
        if !served.contains(&role_surface(*surface, prefix)) {
            continue;
        }
        tracing::debug!(?surface, prefix, "mounting surface scope");
        let scope = web::scope(prefix)
            .configure(|c| mount(*surface, prefix, c))
            .default_service(web::to(not_mounted));
        match surface {
            Surface::Dev | Surface::Tenant | Surface::Admin => {
                let deps = &chains.console;
                // actix runs the last `wrap` first: Auth → TenantIsolation → handler (Casbin).
                cfg.service(
                    scope
                        .wrap(console::ConsoleTenant::new(*surface, deps.tenants.clone()))
                        .wrap(console::ConsoleAuth::new(*surface, deps.verifier.clone())),
                );
            }
            // Public / dist / oauth / open chains: f2 task 5.10.
            _ => {
                cfg.service(scope);
            }
        }
    }
}

/// Registers method `M` inside the scope `scope_prefix` when its path belongs there (the OAuth
/// surface spans `/oauth2` and `/.well-known`).
pub fn mount_method<M, H>(cfg: &mut web::ServiceConfig, scope_prefix: &str, handler: H)
where
    M: mp_contract::MethodSpec + 'static,
    H: mp_contract::server::Handle<M>,
{
    let full = format!("{}{}", M::SURFACE.prefix(), M::PATH);
    if full == scope_prefix || full.starts_with(&format!("{scope_prefix}/")) {
        mp_contract::server::mount_scoped::<M, H, Envelope>(cfg, scope_prefix, handler, Envelope);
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
