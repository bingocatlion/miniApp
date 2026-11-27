//! RFC 6749 error fields on `/oauth2` and `/.well-known` (`http-surface` spec「授权中心错误体兼容
//! RFC 6749」, `_conventions/error-codes.md`「映射到 OAuth 标准 error」).
//!
//! [`OAuthErrorFields`] rewrites every error envelope on the OAuth scopes so that, next to `code`,
//! `error_key`, `message` and `request_id`, the body also carries `error` and `error_description`.

use actix_web::{
    body::{to_bytes, BoxBody, MessageBody},
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    error::InternalError,
    http::header::{HeaderValue, CONTENT_LENGTH, CONTENT_TYPE},
    Error, HttpResponse,
};
use futures_util::future::LocalBoxFuture;
use std::future::{ready, Ready};
use std::rc::Rc;

/// RFC 6749 / OIDC `error` value for an envelope code and HTTP status.
pub fn oauth_error(code: i64, status: u16) -> &'static str {
    match code {
        3410 | 3418 => "invalid_client",
        3411 | 3414 | 3415 | 3402 => "invalid_grant",
        3412 => "invalid_scope",
        3413 => "consent_required",
        3417 => "invalid_request",
        1005 => "slow_down",
        _ if status == 503 => "temporarily_unavailable",
        _ if status >= 500 => "server_error",
        _ => "invalid_request",
    }
}

/// Adds `error` / `error_description` to an envelope body; `None` when it is not one.
fn with_oauth_fields(body: &[u8], status: u16) -> Option<Vec<u8>> {
    let mut value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let obj = value.as_object_mut()?;
    let code = obj.get("code")?.as_i64()?;
    let description = obj
        .get("message")
        .and_then(|m| m.as_str())
        .unwrap_or_default()
        .to_string();
    obj.insert("error".into(), oauth_error(code, status).into());
    obj.insert("error_description".into(), description.into());
    serde_json::to_vec(&value).ok()
}

/// Rewrites an error response; other responses pass through unchanged.
async fn rewrite(res: HttpResponse<BoxBody>) -> HttpResponse<BoxBody> {
    let status = res.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return res;
    }
    let (head, body) = res.into_parts();
    let Ok(bytes) = to_bytes(body).await else {
        return head.set_body(BoxBody::new(()));
    };
    match with_oauth_fields(&bytes, status.as_u16()) {
        Some(new_body) => {
            let mut res = head.set_body(BoxBody::new(new_body));
            res.headers_mut().remove(CONTENT_LENGTH);
            res.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            res
        }
        None => head.set_body(BoxBody::new(bytes)),
    }
}

/// Middleware for the OAuth scopes.
#[derive(Debug, Clone, Copy, Default)]
pub struct OAuthErrorFields;

impl<S, B> Transform<S, ServiceRequest> for OAuthErrorFields
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<BoxBody>;
    type Error = Error;
    type Transform = OAuthErrorFieldsService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(OAuthErrorFieldsService {
            service: Rc::new(service),
        }))
    }
}

pub struct OAuthErrorFieldsService<S> {
    service: Rc<S>,
}

impl<S, B> Service<ServiceRequest> for OAuthErrorFieldsService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<BoxBody>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let fut = self.service.call(req);
        Box::pin(async move {
            match fut.await {
                Ok(res) => {
                    let (req, res) = res.map_into_boxed_body().into_parts();
                    Ok(ServiceResponse::new(req, rewrite(res).await))
                }
                Err(e) => {
                    let res = rewrite(e.error_response()).await;
                    Err(InternalError::from_response(e.to_string(), res).into())
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_follows_dictionary() {
        assert_eq!(oauth_error(3418, 401), "invalid_client");
        assert_eq!(oauth_error(3402, 400), "invalid_grant");
        assert_eq!(oauth_error(3413, 403), "consent_required");
        assert_eq!(oauth_error(1005, 429), "slow_down");
        assert_eq!(oauth_error(1003, 503), "temporarily_unavailable");
        assert_eq!(oauth_error(1000, 500), "server_error");
        assert_eq!(oauth_error(1002, 404), "invalid_request");
    }

    #[test]
    fn non_envelope_body_is_left_alone() {
        assert!(with_oauth_fields(b"plain", 400).is_none());
        assert!(with_oauth_fields(br#"{"no":"code"}"#, 400).is_none());
        let out = with_oauth_fields(br#"{"code":3411,"message":"m"}"#, 400).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["error"], "invalid_grant");
        assert_eq!(v["error_description"], "m");
    }
}
