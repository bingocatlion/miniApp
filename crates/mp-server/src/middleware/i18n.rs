//! 国际化中间件
//!
//! 解析 Accept-Language 请求头并设置当前请求的语言

use crate::i18n::I18n;
use actix_web::{
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    Error, HttpMessage,
};
use futures_util::future::LocalBoxFuture;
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
        // 从 Accept-Language 头部解析语言
        let locale = req
            .headers()
            .get("Accept-Language")
            .and_then(|v| v.to_str().ok())
            .map(I18n::parse_accept_language)
            .unwrap_or_else(|| crate::i18n::DEFAULT_LOCALE.to_string());

        // 将语言存储在请求扩展中
        req.extensions_mut().insert(Locale(locale));

        let fut = self.service.call(req);

        Box::pin(async move {
            let res = fut.await?;
            Ok(res)
        })
    }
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
