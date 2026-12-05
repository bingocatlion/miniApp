//! The seven API surfaces (`_conventions/api-conventions.md` §1, `services/mp-server.md` §5–6).
//!
//! Each surface served by the process role is one `web::Scope` with its own middleware chain; the
//! domain modules mount their catalog methods inside it with [`mount_method`]. A path inside a scope
//! that no method claims, and any path outside every scope, answers HTTP 404 with the 1002
//! envelope (`http-surface` spec「七个面的路径前缀与身份」).

pub mod console;
#[cfg(feature = "diesel-backend")]
mod console_account;
#[cfg(feature = "diesel-backend")]
pub mod console_login;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub mod console_mfa_enroll;
#[cfg(feature = "diesel-backend")]
mod console_navigation;
pub mod credentials;
#[cfg(feature = "miniapp-distribution")]
mod dev_app_metadata;
#[cfg(feature = "miniapp-distribution")]
pub(crate) mod dev_release;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub mod device_challenge;
#[cfg(feature = "diesel-backend")]
pub mod device_registration;
#[cfg(feature = "diesel-backend")]
pub mod device_session;
pub mod disabled;
#[cfg(feature = "miniapp-distribution")]
mod dist_events;
#[cfg(feature = "diesel-backend")]
pub mod host_session;
#[cfg(feature = "diesel-backend")]
pub mod host_signature;
pub mod idempotent;
#[cfg(all(feature = "im", feature = "diesel-backend"))]
mod im_credentials;
#[cfg(feature = "diesel-backend")]
mod issuer_host;
#[cfg(feature = "miniapp-distribution")]
pub mod launch;
#[cfg(feature = "miniapp-distribution")]
pub mod manifest;
#[cfg(feature = "miniapp-distribution")]
pub mod manifest_rotation;
#[cfg(feature = "miniapp-distribution")]
pub mod manifest_token;
#[cfg(feature = "miniapp-sdk-oauth")]
mod native_account;
pub mod oauth;
#[cfg(feature = "diesel-backend")]
pub mod oauth_jwks;
#[cfg(feature = "miniapp-sdk-oauth")]
mod open_files;
#[cfg(feature = "diesel-backend")]
mod ops_approvals;
#[cfg(feature = "diesel-backend")]
mod ops_tenants;
#[cfg(feature = "diesel-backend")]
pub(crate) mod public_website;
#[cfg(all(feature = "diesel-backend", feature = "im"))]
pub mod push_credentials;
#[cfg(feature = "miniapp-sdk-oauth")]
mod sdk_authorize;
#[cfg(feature = "miniapp-sdk-oauth")]
mod sdk_token;
#[cfg(feature = "miniapp-distribution")]
pub mod search;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
mod tenant_approval_request;
#[cfg(feature = "miniapp-sdk-oauth")]
pub use sdk_token::IdTokenRuntime;
pub mod state;
pub mod tenancy;
#[cfg(feature = "miniapp-sdk-oauth")]
mod tenant_authorizations;
#[cfg(feature = "diesel-backend")]
pub(crate) mod tenant_branding;
#[cfg(feature = "diesel-backend")]
mod tenant_inbox;
#[cfg(feature = "miniapp-distribution")]
mod tenant_review_decision;

pub use console::ConsoleDeps;
#[cfg(feature = "miniapp-distribution")]
pub use dev_release::ReleaseRuntime;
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

/// Localized `message` of a success envelope for the current request (also saved with idempotency records).
pub fn success_message() -> String {
    crate::i18n::global()
        .map(|i| i.success(&crate::request_context::current_locale(), "ok"))
        .unwrap_or_else(|| "ok".to_string())
}

impl mp_contract::server::Wrap for Envelope {
    fn wrap<T: serde::Serialize>(&self, value: T) -> HttpResponse {
        HttpResponse::Ok().json(crate::errors::SuccessResponse::with_data(
            success_message(),
            value,
        ))
    }

    fn invalid_input(&self, reason: String) -> HttpResponse {
        tracing::debug!(%reason, "request input rejected");
        JsonApiError::invalid_fields(&[("body", "invalid")]).error_response()
    }
}

/// Default service: 404 with the `ResourceNotFound` (1002) envelope.
pub async fn not_mounted(_: HttpRequest) -> HttpResponse {
    JsonApiError::new(ErrorCode::ResourceNotFound).error_response()
}

/// Per-surface chain collaborators.
#[derive(Clone)]
pub struct SurfaceChains {
    pub console: ConsoleDeps,
    /// Optional capabilities; switched-off ones answer 3500 / 3600 / 3800 (`disabled`).
    pub features: disabled::FeatureSwitches,
    /// Idempotency store; `None` (no database) runs every write without replay.
    pub idempotency: Option<std::sync::Arc<crate::idempotency::IdempotencyDeps>>,
}

impl SurfaceChains {
    /// Chains with no backing services (route listing, startup without identity wiring): every
    /// console token is rejected (1102), tenant lookups fail with 1003, Casbin denies.
    pub fn offline() -> Self {
        Self {
            console: ConsoleDeps {
                verifier: std::sync::Arc::new(console::RejectAllTokens),
                tenants: std::sync::Arc::new(console::NoTenantDirectory),
                permissions: std::sync::Arc::new(console::DenyAll),
            },
            features: disabled::FeatureSwitches::all_off(),
            idempotency: None,
        }
    }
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
    let tenant_rate_limiter = crate::middleware::TenantRateLimiter::from_env();
    for (surface, prefix) in SURFACE_PREFIXES {
        if !served.contains(&role_surface(*surface, prefix)) {
            continue;
        }
        tracing::debug!(?surface, prefix, "mounting surface scope");
        let idempotency = idempotent::Idempotency::new(*surface, chains.idempotency.clone());
        let scope = web::scope(prefix)
            .app_data(web::Data::from(chains.console.permissions.clone()))
            .configure(|c| {
                disabled::mount(*surface, prefix, c, &chains.features);
                #[cfg(feature = "diesel-backend")]
                if *surface == Surface::Tenant {
                    tenant_inbox::mount(c, prefix, chains.console.permissions.clone());
                    console_navigation::mount_locale_overrides(
                        c,
                        prefix,
                        chains.console.permissions.clone(),
                    );
                }
                #[cfg(feature = "miniapp-sdk-oauth")]
                if *surface == Surface::Tenant {
                    tenant_authorizations::mount(c, prefix, chains.console.permissions.clone());
                }
                #[cfg(all(feature = "diesel-backend", feature = "im"))]
                if *surface == Surface::Tenant && chains.features.im {
                    push_credentials::mount(c, prefix, chains.console.permissions.clone());
                }
                #[cfg(all(feature = "im", feature = "diesel-backend"))]
                if *surface == Surface::Oauth && *prefix == "/oauth2" && chains.features.im {
                    im_credentials::mount(c, prefix);
                }
                mount(*surface, prefix, c);
                disabled::mount_search_fallback(*surface, prefix, c, &chains.features);
            })
            .default_service(web::to(not_mounted));
        match surface {
            Surface::Dev | Surface::Tenant | Surface::Admin => {
                let deps = &chains.console;
                // actix runs the last `wrap` first: auth → tenant lookup → tenant RPM →
                // idempotency → handler (Casbin).
                cfg.service(
                    scope
                        .wrap(idempotency)
                        .wrap(tenant_rate_limiter.clone())
                        .wrap(console::ConsoleTenant::new(*surface, deps.tenants.clone()))
                        .wrap(console::ConsoleAuth::new(*surface, deps.verifier.clone())),
                );
            }
            // OAuth scopes add RFC 6749 `error` / `error_description` to error bodies.
            Surface::Oauth => {
                cfg.service(scope.wrap(idempotency).wrap(oauth::OAuthErrorFields));
            }
            // Public, dist and open API: app-level chain plus Idempotency; dist / OAuth / open
            // credentials and open API scopes are per-method decorators (`credentials`, and
            // `idempotent::Idempotent` after them), because they differ by method and actix scope
            // middleware runs before route matching.
            Surface::Public | Surface::Dist | Surface::Open => {
                cfg.service(scope.wrap(idempotency));
            }
        }
    }
}

/// Mounts every catalog method this build implements (the domain modules add theirs here from
/// f3 on); `surface` / `scope_prefix` select the scope being built.
pub fn mount_all(surface: Surface, scope_prefix: &str, _cfg: &mut web::ServiceConfig) {
    #[cfg(feature = "diesel-backend")]
    if surface == Surface::Public {
        tenant_branding::mount(_cfg, scope_prefix);
        public_website::mount(_cfg, scope_prefix);
    }
    #[cfg(feature = "diesel-backend")]
    if matches!(surface, Surface::Dev | Surface::Tenant | Surface::Admin) {
        #[cfg(feature = "miniapp-distribution")]
        if surface == Surface::Dev {
            dev_app_metadata::mount(_cfg, scope_prefix);
            dev_release::mount(_cfg, scope_prefix);
        }
        #[cfg(feature = "miniapp-distribution")]
        if surface == Surface::Tenant {
            tenant_review_decision::mount(_cfg, scope_prefix);
        }
        if surface == Surface::Admin {
            ops_approvals::mount(_cfg, scope_prefix);
            #[cfg(feature = "redis-cache")]
            tenant_approval_request::mount(_cfg, scope_prefix);
            ops_tenants::mount(_cfg, scope_prefix);
        }
        console_account::mount(_cfg, surface, scope_prefix);
        console_navigation::mount(_cfg, surface, scope_prefix);
        #[cfg(feature = "redis-cache")]
        console_mfa_enroll::mount(_cfg, surface, scope_prefix);
        return;
    }
    #[cfg(feature = "miniapp-sdk-oauth")]
    if surface == Surface::Open {
        sdk_token::authorizations::mount(_cfg, scope_prefix);
        sdk_token::store_sync::mount(_cfg, scope_prefix);
        open_files::mount(_cfg, scope_prefix);
        return;
    }
    #[cfg(feature = "diesel-backend")]
    if surface == Surface::Dist {
        #[cfg(feature = "miniapp-distribution")]
        {
            dist_events::mount(_cfg, scope_prefix);
            launch::mount(_cfg, scope_prefix);
            manifest::mount(_cfg, scope_prefix);
            manifest_rotation::mount(_cfg, scope_prefix);
        }
        device_registration::mount(_cfg, scope_prefix);
        host_session::mount(_cfg, scope_prefix);
        return;
    }
    #[cfg(feature = "diesel-backend")]
    if surface == Surface::Oauth && scope_prefix == "/oauth2" {
        #[cfg(feature = "miniapp-sdk-oauth")]
        {
            sdk_authorize::mount(_cfg, scope_prefix);
            sdk_token::mount(_cfg, scope_prefix);
            sdk_token::userinfo::mount(_cfg, scope_prefix);
            native_account::mount(_cfg, scope_prefix);
        }
        device_session::mount(_cfg, scope_prefix);
        #[cfg(feature = "redis-cache")]
        device_challenge::mount(_cfg, scope_prefix);
        return;
    }
    #[cfg(feature = "diesel-backend")]
    if surface == Surface::Oauth && scope_prefix == "/.well-known" {
        oauth_jwks::mount(_cfg, scope_prefix);
        return;
    }
    tracing::debug!(
        ?surface,
        scope_prefix,
        "no domain methods mounted for scope"
    );
}

/// Catalog surface name used by `docs/contracts/catalog.json` and the coverage report.
pub fn surface_name(surface: Surface) -> &'static str {
    match surface {
        Surface::Public => "public",
        Surface::Dev => "dev",
        Surface::Tenant => "tenant",
        Surface::Admin => "admin",
        Surface::Dist => "dist",
        Surface::Oauth => "oauth",
        Surface::Open => "open",
    }
}

/// `mp-server routes --json` output: `[{"surface":"dev","id":"auth.login"}, …]` for every method
/// registered with `mp_contract::server::mount*` in this process, sorted.
pub fn mounted_routes_json() -> serde_json::Value {
    let routes: Vec<serde_json::Value> = mp_contract::server::mounted()
        .into_iter()
        .map(|(surface, id)| serde_json::json!({ "surface": surface_name(surface), "id": id }))
        .collect();
    serde_json::Value::Array(routes)
}

/// Builds the full surface configuration once (all roles) so the mount registry is filled,
/// then returns [`mounted_routes_json`]; used by the `routes` CLI command.
pub fn collect_routes(chains: &SurfaceChains) -> serde_json::Value {
    let all = BTreeSet::from([
        RoleSurface::Console,
        RoleSurface::Public,
        RoleSurface::Dist,
        RoleSurface::OAuth,
        RoleSurface::WellKnown,
        RoleSurface::Open,
        RoleSurface::Health,
    ]);
    #[cfg(feature = "miniapp-distribution")]
    let search = search::ConsoleSearchRuntime::offline();
    #[cfg(feature = "miniapp-distribution")]
    let dist_search = search::DistSearchRuntime::offline();
    let _ = actix_web::App::new().configure(|cfg| {
        #[cfg(feature = "diesel-backend")]
        console_login::mount_routes(cfg);
        configure(cfg, &all, chains, |surface, prefix, cfg| {
            mount_all(surface, prefix, cfg);
            #[cfg(feature = "miniapp-distribution")]
            search.mount(cfg, surface, prefix, chains.console.permissions.clone());
            #[cfg(feature = "miniapp-distribution")]
            if surface == mp_contract::Surface::Dist {
                search::mount_dist(cfg, prefix, dist_search.clone());
            }
        });
    });
    mounted_routes_json()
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
