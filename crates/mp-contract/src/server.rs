//! Route mounting for `mp-server` (feature `server`).
//!
//! Only methods passed to [`mount`] get a route; every other catalog method stays unmounted and
//! falls through to the application's default service (404). [`mounted`] lists what is mounted,
//! which the coverage report reads via `mp-server routes --json`.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Mutex, OnceLock};

use actix_web::{
    dev::HttpServiceFactory, guard, http::Method, web, HttpMessage, HttpRequest, HttpResponse,
    Responder, ResponseError,
};

use crate::{HttpMethod, MethodSpec, Surface};

/// Implemented by the service that handles method `M`.
pub trait Handle<M: MethodSpec>: Clone + Send + Sync + 'static {
    type Error: ResponseError + 'static;

    /// `path` holds the path parameters in the order of `M::PATH_PARAMS`.
    fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> impl Future<Output = Result<M::Resp, Self::Error>>;
}

/// Turns a handler result into an HTTP response (for example the `{code, message, data}` envelope).
pub trait Wrap: Clone + Send + Sync + 'static {
    fn wrap<T: serde::Serialize>(&self, value: T) -> HttpResponse;

    /// Response for a request body or query that does not deserialize into `M::Req`.
    fn invalid_input(&self, reason: String) -> HttpResponse {
        HttpResponse::BadRequest().body(reason)
    }
}

/// Plain JSON body without an envelope; `mp-server` supplies its envelope wrapper instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawJson;

impl Wrap for RawJson {
    fn wrap<T: serde::Serialize>(&self, value: T) -> HttpResponse {
        HttpResponse::Ok().json(value)
    }
}

fn registry() -> &'static Mutex<BTreeSet<(Surface, &'static str)>> {
    static REG: OnceLock<Mutex<BTreeSet<(Surface, &'static str)>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Method ids mounted in this process, with their surface.
pub fn mounted() -> Vec<(Surface, &'static str)> {
    registry()
        .lock()
        .expect("route registry poisoned")
        .iter()
        .copied()
        .collect()
}

fn actix_method(m: HttpMethod) -> Method {
    match m {
        HttpMethod::Get => Method::GET,
        HttpMethod::Post => Method::POST,
        HttpMethod::Put => Method::PUT,
        HttpMethod::Patch => Method::PATCH,
        HttpMethod::Delete => Method::DELETE,
    }
}

/// Registers the catalog identity and creates the relative resource for either body codec.
fn scoped_resource<M: MethodSpec>(scope_prefix: &str) -> actix_web::Resource {
    let full = format!("{}{}", M::SURFACE.prefix(), M::PATH);
    let path = full
        .strip_prefix(scope_prefix)
        .unwrap_or_else(|| panic!("{} ({full}) is outside scope {scope_prefix}", M::ID))
        .to_owned();
    registry()
        .lock()
        .expect("route registry poisoned")
        .insert((M::SURFACE, M::ID));
    web::resource(path).guard(guard::Method(actix_method(M::METHOD)))
}

/// Mounts a catalog method with a custom HTTP response, preserving its route identity.
pub fn mount_scoped_http_response<M, F, Fut, R>(
    cfg: &mut web::ServiceConfig,
    scope_prefix: &str,
    handler: F,
    configure: impl FnOnce(actix_web::Resource) -> R,
) where
    M: MethodSpec,
    F: Fn(HttpRequest) -> Fut + Clone + 'static,
    Fut: Future + 'static,
    Fut::Output: Responder + 'static,
    R: HttpServiceFactory + 'static,
{
    let resource =
        scoped_resource::<M>(scope_prefix).route(web::route().to(move |request: HttpRequest| {
            request.extensions_mut().insert(MountedMethod(M::ID));
            handler(request)
        }));
    cfg.service(configure(resource));
}

/// Mounts a catalog resource for a bounded, URL-encoded form.
pub fn mount_scoped_form<M, H, W, R>(
    cfg: &mut web::ServiceConfig,
    scope_prefix: &str,
    handler: H,
    wrap: W,
    limit: usize,
    configure: impl FnOnce(actix_web::Resource) -> R,
) where
    M: MethodSpec + 'static,
    M::Req: 'static,
    H: Handle<M>,
    W: Wrap,
    R: HttpServiceFactory + 'static,
{
    let resource = scoped_resource::<M>(scope_prefix)
        .app_data(web::FormConfig::default().limit(limit))
        .route(web::route().to(
            move |req: HttpRequest, body: Result<web::Form<M::Req>, actix_web::Error>| {
                let handler = handler.clone();
                let wrap = wrap.clone();
                async move {
                    req.extensions_mut().insert(MountedMethod(M::ID));
                    let Ok(body) = body else {
                        return wrap.invalid_input("invalid form".into());
                    };
                    let path_args = M::PATH_PARAMS
                        .iter()
                        .map(|p| req.match_info().get(p).unwrap_or_default().to_owned())
                        .collect();
                    match handler
                        .handle(req.clone(), path_args, body.into_inner())
                        .await
                    {
                        Ok(resp) => wrap.wrap(resp),
                        Err(e) => e.error_response().respond_to(&req).map_into_boxed_body(),
                    }
                }
            },
        ));
    cfg.service(configure(resource));
}

/// Method id of the matched route, inserted into the request extensions before the handler runs
/// (Casbin `obj`, idempotency and logs read it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MountedMethod(pub &'static str);

/// Match a catalog route template where a parameter consumes one nonempty path segment.
pub fn path_matches(template: &str, path: &str) -> bool {
    let mut segments = path.split('/');
    template.split('/').all(|part| {
        segments.next().is_some_and(|segment| {
            part == segment || (!segment.is_empty() && part.starts_with('{') && part.ends_with('}'))
        })
    }) && segments.next().is_none()
}

/// Mounts method `M` at `{surface prefix}{M::PATH}` and records it in the registry.
pub fn mount<M, H, W>(cfg: &mut web::ServiceConfig, handler: H, wrap: W)
where
    M: MethodSpec + 'static,
    M::Req: 'static,
    H: Handle<M>,
    W: Wrap,
{
    mount_scoped::<M, H, W>(cfg, "", handler, wrap)
}

/// Like [`mount`], but inside a `web::scope(scope_prefix)`: the route is registered relative to
/// the scope, so the scope's middleware chain applies to it.
///
/// # Panics
/// When the method's full path does not start with `scope_prefix` (a wiring bug).
pub fn mount_scoped<M, H, W>(cfg: &mut web::ServiceConfig, scope_prefix: &str, handler: H, wrap: W)
where
    M: MethodSpec + 'static,
    M::Req: 'static,
    H: Handle<M>,
    W: Wrap,
{
    mount_scoped_resource::<M, _, _, _>(cfg, scope_prefix, handler, wrap, std::convert::identity);
}

/// Mounts a catalog resource with middleware that runs before the request is deserialized.
pub fn mount_scoped_resource<M, H, W, R>(
    cfg: &mut web::ServiceConfig,
    scope_prefix: &str,
    handler: H,
    wrap: W,
    configure: impl FnOnce(actix_web::Resource) -> R,
) where
    M: MethodSpec + 'static,
    M::Req: 'static,
    H: Handle<M>,
    W: Wrap,
    R: HttpServiceFactory + 'static,
{
    let has_body = !matches!(M::METHOD, HttpMethod::Get | HttpMethod::Delete);
    let resource = scoped_resource::<M>(scope_prefix).route(web::route().to(
        move |req: HttpRequest, body: web::Bytes| {
            let handler = handler.clone();
            let wrap = wrap.clone();
            async move {
                req.extensions_mut().insert(MountedMethod(M::ID));
                let parsed: M::Req = if M::TYPED_QUERY {
                    match web::Query::<M::Req>::from_query(req.query_string()) {
                        Ok(query) => query.into_inner(),
                        Err(_) => return wrap.invalid_input("invalid query parameters".into()),
                    }
                } else if has_body && !body.is_empty() {
                    match serde_json::from_slice(&body) {
                        Ok(v) => v,
                        Err(e) => return wrap.invalid_input(e.to_string()),
                    }
                } else {
                    // Preserve the legacy string-valued query map for loose inputs.
                    let query: serde_json::Map<String, serde_json::Value> = req
                        .query_string()
                        .split('&')
                        .filter(|kv| !kv.is_empty())
                        .map(|kv| {
                            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                            (k.to_owned(), serde_json::Value::String(v.to_owned()))
                        })
                        .collect();
                    match serde_json::from_value(serde_json::Value::Object(query)) {
                        Ok(v) => v,
                        Err(e) => return wrap.invalid_input(e.to_string()),
                    }
                };
                let path_args = M::PATH_PARAMS
                    .iter()
                    .map(|p| req.match_info().get(p).unwrap_or_default().to_owned())
                    .collect();
                match handler.handle(req.clone(), path_args, parsed).await {
                    Ok(resp) => wrap.wrap(resp),
                    Err(e) => e.error_response().respond_to(&req).map_into_boxed_body(),
                }
            }
        },
    ));
    cfg.service(configure(resource));
}
