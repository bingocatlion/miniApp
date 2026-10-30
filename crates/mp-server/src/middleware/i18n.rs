//! 国际化中间件
//!
//! 按 `?lang=` → `Accept-Language` 协商响应语言（`api-conventions.md` §7），写入请求扩展与请求上下文，
//! 并在响应上加 `Content-Language`。用户偏好与租户默认在 Auth 之后由 [`refine_locale`] 补入重新协商。

use crate::i18n::negotiation::{negotiate_locale, LocaleSources};
use crate::i18n::SUPPORTED_LOCALES;
use crate::request_context::{self, RequestContext};
use actix_web::{
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    http::header::{HeaderValue, CONTENT_LANGUAGE},
    web, Error, HttpMessage,
};
use futures_util::future::LocalBoxFuture;
use std::collections::HashMap;
use std::future::{ready, Ready};

/// 用于存储当前请求语言的 key
pub struct Locale(pub String);

/// I18n 中间件
pub struct I18nMiddleware;

impl<S, B> Transform<S, ServiceRequest> for I18nMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Transform = I18nMiddlewareService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(I18nMiddlewareService { service }))
    }
}

pub struct I18nMiddlewareService<S> {
    service: S,
}

/// 从请求中取出协商来源：`lang` 查询参数与 `Accept-Language` 头。
fn request_sources(req: &ServiceRequest) -> LocaleSources {
    let query = web::Query::<HashMap<String, String>>::from_query(req.query_string())
        .ok()
        .and_then(|q| q.get("lang").cloned());
    let accept_language = req
        .headers()
        .get("Accept-Language")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    LocaleSources {
        query,
        accept_language,
        ..Default::default()
    }
}

impl<S, B> Service<ServiceRequest> for I18nMiddlewareService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let sources = request_sources(&req);
        let locale = negotiate_locale(&sources, SUPPORTED_LOCALES);

        req.extensions_mut().insert(Locale(locale.clone()));
        req.extensions_mut().insert(sources);

        // RequestId 中间件在外层建立上下文；缺失时（如单测只挂 I18n）在这里补一个。
        let (ctx, owns_scope) = match request_context::current() {
            Some(ctx) => (ctx, false),
            None => (
                RequestContext::new(request_context::request_id_or_new()),
                true,
            ),
        };
        let ctx = ctx.with_locale(locale);

        let fut = self.service.call(req);
        Box::pin(async move {
            let mut res = if owns_scope {
                request_context::scope(ctx.clone(), fut).await?
            } else {
                fut.await?
            };
            if let Ok(value) = HeaderValue::from_str(&ctx.locale()) {
                res.headers_mut().insert(CONTENT_LANGUAGE, value);
            }
            Ok(res)
        })
    }
}

/// Auth 解析出身份后补入用户偏好与租户默认语言，按完整顺序重新协商并更新扩展与上下文。
pub fn refine_locale(
    req: &ServiceRequest,
    user_locale: Option<&str>,
    tenant_default: Option<&str>,
) -> String {
    let mut sources = req
        .extensions()
        .get::<LocaleSources>()
        .cloned()
        .unwrap_or_default();
    sources.user = user_locale.map(str::to_owned);
    sources.tenant_default = tenant_default.map(str::to_owned);
    let locale = negotiate_locale(&sources, SUPPORTED_LOCALES);
    req.extensions_mut().insert(Locale(locale.clone()));
    req.extensions_mut().insert(sources);
    request_context::set_current_locale(&locale);
    locale
}

/// 从请求中获取当前语言
pub fn get_locale(req: &actix_web::HttpRequest) -> String {
    req.extensions()
        .get::<Locale>()
        .map(|l| l.0.clone())
        .unwrap_or_else(|| crate::i18n::DEFAULT_LOCALE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_locale_struct() {
        let locale = Locale("en-US".to_string());
        assert_eq!(locale.0, "en-US");
    }
}
