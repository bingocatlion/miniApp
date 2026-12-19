//! Console identity and navigation under the shared session and tenant chain.

use actix_web::{web, HttpMessage, HttpRequest};
use casbin::{CoreApi, Enforcer};
use mp_contract::{
    server::Handle, AuthMenuAdmin, AuthMenuDev, AuthMenuRequest, AuthMenuResponse, AuthMenuTenant,
    AuthUserInfoAdmin, AuthUserInfoDev, AuthUserInfoRequest, AuthUserInfoResponse,
    AuthUserInfoTenant, MethodSpec, Surface, TenantI18nOverridesList,
    TenantI18nOverridesListRequest, ALL_METHOD_IDS,
};
use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
use std::{collections::BTreeSet, sync::Arc};
use tokio::sync::RwLock;

use crate::{
    errors::{ErrorCode, JsonApiError},
    i18n::SUPPORTED_LOCALES,
    middleware::{i18n::get_locale, TenantContext},
    repository::{diesel_impl::console_navigation::PgConsoleNavigation, RepositoryError},
    services::MenuService,
};

use super::{
    console::{casbin_subject, ConsolePrincipal, Guarded, PermissionChecker, CASBIN_ACT},
    mount_method, surface_name,
};

/// Registers the profile and navigation endpoints inside the authenticated console scopes.
pub(super) fn mount(cfg: &mut web::ServiceConfig, surface: Surface, prefix: &str) {
    match surface {
        Surface::Dev => {
            mount_method::<AuthUserInfoDev, _>(cfg, prefix, UserInfo);
            mount_method::<AuthMenuDev, _>(cfg, prefix, Menu);
        }
        Surface::Tenant => {
            mount_method::<AuthUserInfoTenant, _>(cfg, prefix, UserInfo);
            mount_method::<AuthMenuTenant, _>(cfg, prefix, Menu);
        }
        Surface::Admin => {
            mount_method::<AuthUserInfoAdmin, _>(cfg, prefix, UserInfo);
            mount_method::<AuthMenuAdmin, _>(cfg, prefix, Menu);
        }
        _ => {}
    }
}

/// Mounts the tenant-only list behind the catalog's staff role check.
pub(super) fn mount_locale_overrides(
    cfg: &mut web::ServiceConfig,
    prefix: &str,
    permissions: Arc<dyn PermissionChecker>,
) {
    mount_method::<TenantI18nOverridesList, _>(
        cfg,
        prefix,
        Guarded::new(ListLocaleOverrides, permissions),
    );
}

#[derive(Deserialize)]
struct LocaleQuery {
    locale: String,
}

#[derive(Clone, Copy)]
struct ListLocaleOverrides;

impl Handle<TenantI18nOverridesList> for ListLocaleOverrides {
    type Error = JsonApiError;

    /// Lists overrides for the authenticated staff member and returns the corresponding ETag.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        _body: TenantI18nOverridesListRequest,
    ) -> Result<serde_json::Value, JsonApiError> {
        let LocaleQuery { locale } = web::Query::<LocaleQuery>::from_query(req.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("locale", "invalid")]))?
            .into_inner();
        if !SUPPORTED_LOCALES.contains(&locale.as_str()) {
            return Err(JsonApiError::invalid_fields(&[("locale", "unsupported")]));
        }
        let identity = req
            .extensions()
            .get::<ConsolePrincipal>()
            .and_then(|actor| actor.identity)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let result = navigation(&req)?
            .locale_overrides(identity, locale.clone())
            .await
            .map_err(navigation_error)?
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        tracing::debug!(%locale, "tenant display overrides listed");
        Ok(
            serde_json::json!({ "locale": locale, "etag": result.etag, "messages": result.messages }),
        )
    }
}

#[derive(Clone, Copy)]
struct UserInfo;

impl<M> Handle<M> for UserInfo
where
    M: MethodSpec<Req = AuthUserInfoRequest, Resp = AuthUserInfoResponse>,
{
    type Error = JsonApiError;

    /// Loads the signed actor's profile and the current console's button codes.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        _body: AuthUserInfoRequest,
    ) -> Result<AuthUserInfoResponse, JsonApiError> {
        let identity = req
            .extensions()
            .get::<ConsolePrincipal>()
            .and_then(|actor| actor.identity)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let profile = navigation(&req)?
            .profile(identity)
            .await
            .map_err(navigation_error)?
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let (roles, buttons) = if M::SURFACE == Surface::Dev {
            (
                vec!["developer_account".into()],
                console_methods(Surface::Dev).map(str::to_owned).collect(),
            )
        } else {
            effective_access(&req, M::SURFACE).await?
        };
        Ok(AuthUserInfoResponse {
            buttons: buttons.into_iter().collect(),
            home_path: "/".into(),
            i18n_override_etag: profile.i18n_override_etag,
            locale: get_locale(&req),
            orgs: serde_json::from_value(profile.orgs)
                .map_err(|error| navigation_error(RepositoryError::from(error)))?,
            roles,
            user_ref: PublicIdKind::EndUser.encode(identity.public_id.as_u128()),
            username: profile.username,
        })
    }
}

#[derive(Clone, Copy)]
struct Menu;

impl<M> Handle<M> for Menu
where
    M: MethodSpec<Req = AuthMenuRequest, Resp = AuthMenuResponse>,
{
    type Error = JsonApiError;

    /// Returns the active menu tree filtered by the same effective permissions as route guards.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        _body: AuthMenuRequest,
    ) -> Result<AuthMenuResponse, JsonApiError> {
        let tenant = req
            .extensions()
            .get::<TenantContext>()
            .map(|ctx| ctx.tenant_id)
            .ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
        let (_, buttons) = effective_access(&req, M::SURFACE).await?;
        let menus = navigation(&req)?
            .menus(tenant, surface_name(M::SURFACE))
            .await
            .map_err(navigation_error)?;
        serde_json::to_value(MenuService::build_console_tree(menus, &buttons))
            .map_err(|error| navigation_error(RepositoryError::from(error)))
    }
}

/// Reuses the account app data installed by the runtime.
fn navigation(req: &HttpRequest) -> Result<&PgConsoleNavigation, JsonApiError> {
    req.app_data::<web::Data<PgConsoleNavigation>>()
        .map(web::Data::get_ref)
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))
}

/// Selects known methods for the mounted console surface from the contract.
fn console_methods(surface: Surface) -> impl Iterator<Item = &'static str> {
    let namespace = surface_name(surface);
    ALL_METHOD_IDS.iter().copied().filter(move |id| {
        id.split_once('.')
            .is_some_and(|(prefix, _)| prefix == namespace)
    })
}

/// Lists current domain role assignments and evaluates each known console method.
async fn effective_access(
    req: &HttpRequest,
    surface: Surface,
) -> Result<(Vec<String>, BTreeSet<String>), JsonApiError> {
    let (subject, domain) =
        casbin_subject(req).ok_or_else(|| JsonApiError::new(ErrorCode::TokenInvalid))?;
    let enforcer = req
        .app_data::<web::Data<Arc<RwLock<Enforcer>>>>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?
        .read()
        .await;
    let mut roles = enforcer
        .get_role_manager()
        .write()
        .get_roles(&subject, Some(&domain));
    roles.sort_unstable();
    roles.dedup();
    let mut buttons = BTreeSet::new();
    for method in console_methods(surface) {
        let allowed = enforcer
            .enforce((subject.as_str(), domain.as_str(), method, CASBIN_ACT))
            .map_err(|error| {
                tracing::error!(%error, method, "console navigation policy lookup failed");
                JsonApiError::new(ErrorCode::ServiceUnavailable)
            })?;
        if allowed {
            buttons.insert(method.to_string());
        }
    }
    Ok((roles, buttons))
}

/// Keeps database details out of the console payload.
fn navigation_error(error: RepositoryError) -> JsonApiError {
    tracing::error!(%error, "console navigation read failed");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
