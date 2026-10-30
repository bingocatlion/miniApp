//! `RequestId` 中间件（`services/mp-server.md` §5）
//!
//! 读 `X-Request-Id`：是 UUID v7 就沿用，否则（缺失、非法、其他版本）生成新的 v7。该 id 写入请求扩展、
//! 请求上下文（[`crate::request_context`]）与响应头；内层返回的错误在上下文内转成响应，
//! 所以错误体的 `request_id` 与响应头相同。

use crate::request_context::{self, RequestContext};
use actix_web::{
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    error::InternalError,
    http::header::{HeaderMap, HeaderName, HeaderValue},
    Error, HttpMessage,
};
use futures_util::future::LocalBoxFuture;
use std::future::{ready, Ready};

/// 请求 / 响应头名。
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// 请求扩展中的 request id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(pub String);

/// 客户端给出的值是 UUID v7 时原样返回（规范为小写连字符形式），否则返回 `None`。
pub fn accept_client_id(raw: &str) -> Option<String> {
    let id = uuid::Uuid::parse_str(raw.trim()).ok()?;
    (id.get_version_num() == 7).then(|| id.hyphenated().to_string())
}

/// `RequestId` 中间件。
#[derive(Debug, Clone, Copy, Default)]
pub struct RequestIdMiddleware;

impl<S, B> Transform<S, ServiceRequest> for RequestIdMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Transform = RequestIdService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(RequestIdService { service }))
    }
}

pub struct RequestIdService<S> {
    service: S,
}

impl<S, B> Service<ServiceRequest> for RequestIdService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let client = req
            .headers()
            .get(REQUEST_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let request_id = match client.as_deref().and_then(accept_client_id) {
            Some(id) => id,
            None => {
                if client.is_some() {
                    tracing::debug!(client = ?client, "X-Request-Id is not a UUID v7, regenerated");
                }
                uuid::Uuid::now_v7().to_string()
            }
        };
        req.extensions_mut().insert(RequestId(request_id.clone()));
        let ctx = RequestContext::new(request_id.clone());

        let fut = self.service.call(req);
        Box::pin(request_context::scope(ctx, async move {
            match fut.await {
                Ok(mut res) => {
                    set_header(res.headers_mut(), &request_id);
                    Ok(res)
                }
                // 在上下文内生成错误响应（错误体带同一 request_id），包成预渲染的 InternalError 外传。
                Err(e) => {
                    let mut resp = e.error_response();
                    set_header(resp.headers_mut(), &request_id);
                    Err(InternalError::from_response(e.to_string(), resp).into())
                }
            }
        }))
    }
}

fn set_header(headers: &mut HeaderMap, request_id: &str) {
    if let Ok(value) = HeaderValue::from_str(request_id) {
        headers.insert(HeaderName::from_static(REQUEST_ID_HEADER), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_uuid_v7() {
        let v7 = uuid::Uuid::now_v7().to_string();
        assert_eq!(accept_client_id(&v7), Some(v7.clone()));
        assert_eq!(accept_client_id(&v7.to_uppercase()), Some(v7));
        assert_eq!(accept_client_id(&uuid::Uuid::new_v4().to_string()), None);
        assert_eq!(accept_client_id("req_01J"), None);
        assert_eq!(accept_client_id(""), None);
    }
}
