//! Idempotency on the HTTP surfaces (`reliable-processing` spec「幂等重放与冲突」, f2 task 9.2).
//!
//! [`Idempotency`] wraps every surface scope. For `POST/PUT/PATCH/DELETE` it buffers the body,
//! takes the fingerprint (`idempotency::request`) and puts an [`IdempotencySlot`] in the request
//! extensions. The key `(tenant, surface, principal, request_id)` is resolved where the caller is
//! known:
//!
//! - console surfaces: in the middleware, which runs after `ConsoleTenant` and before the Casbin
//!   decorator (`http-surface` spec「控制台面中间件执行顺序」); principal `u:{id}`;
//! - public surface: in the middleware; system tenant, principal `anon:<HMAC(ip)>`;
//! - dist / OAuth / open API: credentials are per-method decorators, so the [`Idempotent`]
//!   decorator (mounted after `WithCredential`) resolves the key from the verified credential.
//!
//! Writes guarded by resource membership defer the record lookup to the handler's tenant transaction.
//!
//! A live record with the same hash is replayed (same status and body, `X-Idempotent-Replay: true`)
//! without running the handler; a different hash answers 3900. Otherwise the slot keeps the key so
//! the handler's transaction can save the response before commit (task 9.3): the handler takes
//! [`tx_context`] before its database task, runs `idempotency::tx::run`, and maps the outcome with
//! [`settle`] (a duplicate that lost the key race is replayed the same way).

use crate::errors::{ErrorCode, JsonApiError};
use crate::idempotency::{
    fingerprint, Decision, Fingerprint, IdempotencyCtx, IdempotencyDeps, IdempotencyKey,
    StoredResponse, TxOutcome,
};
use crate::middleware::auth::AuthenticatedUser;
use crate::middleware::rate_limit::extract_client_ip;
use crate::middleware::request_id::REQUEST_ID_HEADER;
use crate::middleware::tenant::{TenantContext, SYSTEM_ADMIN_TENANT_ID};
use crate::surfaces::credentials::Credential;
use actix_web::{
    body::EitherBody,
    dev::{Payload, Service, ServiceRequest, ServiceResponse, Transform},
    http::{header::HeaderValue, Method, StatusCode},
    web::Bytes,
    Error, HttpMessage, HttpRequest, HttpResponse,
};
use futures_util::future::LocalBoxFuture;
use futures_util::StreamExt;
use mp_contract::server::Handle;
use mp_contract::{MethodSpec, Surface};
use std::cell::RefCell;
use std::future::{ready, Ready};
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;

/// Response header marking a replayed response.
pub const REPLAY_HEADER: &str = "x-idempotent-replay";
/// Largest body buffered for the fingerprint; larger writes run without idempotency.
pub const MAX_FINGERPRINT_BODY: usize = 16 * 1024 * 1024;

#[derive(Debug)]
struct SlotState {
    fingerprint: Fingerprint,
    key: Option<IdempotencyKey>,
    replay: Option<StoredResponse>,
}

/// Idempotency state of one write request, shared by the middleware, the decorator and the
/// handler's transaction (request extensions).
#[derive(Debug, Clone)]
pub struct IdempotencySlot(Rc<RefCell<SlotState>>);

impl IdempotencySlot {
    fn new(fingerprint: Fingerprint) -> Self {
        Self(Rc::new(RefCell::new(SlotState {
            fingerprint,
            key: None,
            replay: None,
        })))
    }

    /// Slot of the current request, when it takes part in idempotency.
    pub fn of(req: &HttpRequest) -> Option<Self> {
        req.extensions().get::<Self>().cloned()
    }

    /// Request id and hash of the request.
    pub fn fingerprint(&self) -> Fingerprint {
        self.0.borrow().fingerprint.clone()
    }

    /// Key decided for execution (set once the lookup found no live record).
    pub fn key(&self) -> Option<IdempotencyKey> {
        self.0.borrow().key.clone()
    }

    fn set_key(&self, key: IdempotencyKey) {
        self.0.borrow_mut().key = Some(key);
    }

    /// Asks the middleware to answer with `stored` instead of the handler's response.
    pub fn set_replay(&self, stored: StoredResponse) {
        self.0.borrow_mut().replay = Some(stored);
    }

    fn take_replay(&self) -> Option<StoredResponse> {
        self.0.borrow_mut().replay.take()
    }
}

/// Context for the handler's idempotent transaction: `Some` when method `M` is idempotent in the
/// catalog and the request's key was decided for execution. Call it in async code (it reads the
/// request and the negotiated locale) and move the result into the database task.
pub fn tx_context<M: MethodSpec>(req: &HttpRequest) -> Option<IdempotencyCtx> {
    if !M::IDEMPOTENT {
        return None;
    }
    let slot = IdempotencySlot::of(req)?;
    let key = slot.key()?;
    Some(IdempotencyCtx {
        key,
        request_hash: slot.fingerprint().request_hash.to_vec(),
        message: super::success_message(),
    })
}

/// Maps a transaction outcome to the handler result: a replay is handed to the middleware (which
/// answers with the stored response), a hash conflict is 3900.
pub fn settle<T>(req: &HttpRequest, outcome: TxOutcome<T>) -> Result<T, JsonApiError> {
    match outcome {
        TxOutcome::Done(value) => Ok(value),
        TxOutcome::Conflict => Err(JsonApiError::new(ErrorCode::RequestConflict)),
        TxOutcome::Replay(stored) => {
            let slot = IdempotencySlot::of(req).ok_or_else(|| {
                tracing::error!("idempotent replay without a slot");
                JsonApiError::new(ErrorCode::General)
            })?;
            slot.set_replay(stored);
            // Placeholder: the middleware swaps in the replayed response.
            Err(JsonApiError::new(ErrorCode::RequestConflict))
        }
    }
}

/// Replayed response: first status and body plus `X-Idempotent-Replay: true`.
pub fn replay_response(stored: &StoredResponse) -> HttpResponse {
    let status = StatusCode::from_u16(stored.status_code).unwrap_or(StatusCode::OK);
    let mut resp = HttpResponse::build(status)
        .insert_header((actix_web::http::header::CACHE_CONTROL, "no-store"))
        .json(&stored.response);
    resp.headers_mut().insert(
        actix_web::http::header::HeaderName::from_static(REPLAY_HEADER),
        HeaderValue::from_static("true"),
    );
    resp
}

fn is_write(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

/// Defers lookups until the handler validates the current resource and write permission.
fn needs_resource_authorization(surface: Surface, method: &Method, path: &str) -> bool {
    if surface == Surface::Admin && *method == Method::POST {
        return matches_tenant_approval_write(path);
    }
    #[cfg(feature = "miniapp-distribution")]
    {
        if surface == Surface::Dev && *method == Method::PATCH {
            return matches_resource::<mp_contract::DevAppsUpdate>(path, "{app}");
        }
        if surface == Surface::Dev && *method == Method::POST {
            return matches_resource::<mp_contract::DevReleasesCreate>(path, "{app}")
                || matches_resource::<mp_contract::DevReleasesRollout>(path, "{rel}")
                || matches_resource::<mp_contract::DevReleasesRollback>(path, "{app}")
                || matches_resource::<mp_contract::DevAppsRelist>(path, "{app}")
                || matches_resource::<mp_contract::DevAppsDelist>(path, "{app}");
        }
        if surface == Surface::Tenant && *method == Method::POST {
            return matches_resource::<mp_contract::TenantReviewsDecide>(path, "{id}");
        }
    }
    false
}

/// Matches the tenant-state commands whose handlers bind the target under lock.
pub(super) fn matches_tenant_approval_write(path: &str) -> bool {
    matches_resource::<mp_contract::AdminTenantsSuspend>(path, "{tnt}")
        || matches_resource::<mp_contract::AdminTenantsUnsuspend>(path, "{tnt}")
        || matches_resource::<mp_contract::AdminApprovalsApprove>(path, "{id}")
        || matches_resource::<mp_contract::AdminApprovalsReject>(path, "{id}")
}

/// Matches a catalog path with a single resource placeholder and optional action suffix.
pub(super) fn matches_resource<M: MethodSpec>(path: &str, parameter: &str) -> bool {
    let scope = super::SURFACE_PREFIXES
        .iter()
        .find_map(|(surface, prefix)| (*surface == M::SURFACE).then_some(*prefix));
    scope
        .zip(M::PATH.split_once(parameter))
        .and_then(|(scope, (prefix, suffix))| {
            path.strip_prefix(scope)?
                .strip_prefix(prefix)?
                .strip_suffix(suffix)
        })
        .is_some_and(|segment| !segment.is_empty() && !segment.contains('/'))
}

fn system_tenant() -> Uuid {
    Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid system tenant id")
}

/// Key resolvable before route matching: console user in its tenant, or the anonymous public caller.
fn scope_key(
    req: &ServiceRequest,
    surface: Surface,
    deps: &IdempotencyDeps,
    request_id: Uuid,
) -> Option<IdempotencyKey> {
    let surface_name = super::surface_name(surface).to_string();
    let ext = req.extensions();
    if let (Some(user), Some(ctx)) = (ext.get::<AuthenticatedUser>(), ext.get::<TenantContext>()) {
        return Some(IdempotencyKey {
            tenant_id: ctx.tenant_id,
            surface: surface_name,
            principal: format!("u:{}", user.user_id),
            request_id,
        });
    }
    (surface == Surface::Public).then(|| IdempotencyKey {
        tenant_id: system_tenant(),
        surface: surface_name,
        principal: deps.anon_principal(&extract_client_ip(req)),
        request_id,
    })
}

/// Reads the whole body up to `limit`. `Err` returns a payload that replays what was read
/// followed by the rest of the stream (the body is too large to fingerprint).
async fn buffer_body(mut payload: Payload, limit: usize) -> Result<Bytes, Payload> {
    let mut buf = actix_web::web::BytesMut::new();
    while let Some(chunk) = payload.next().await {
        match chunk {
            Ok(chunk) if buf.len() + chunk.len() <= limit => buf.extend_from_slice(&chunk),
            Ok(chunk) => {
                let head = futures_util::stream::iter([Ok(buf.freeze()), Ok(chunk)]);
                return Err(Payload::Stream {
                    payload: Box::pin(head.chain(payload)),
                });
            }
            Err(e) => {
                let head = futures_util::stream::iter([Ok(buf.freeze()), Err(e)]);
                return Err(Payload::Stream {
                    payload: Box::pin(head),
                });
            }
        }
    }
    Ok(buf.freeze())
}

fn payload_of(body: Bytes) -> Payload {
    Payload::Stream {
        payload: Box::pin(futures_util::stream::once(ready(Ok(body)))),
    }
}

fn reject<B>(
    req: ServiceRequest,
    code: ErrorCode,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    use actix_web::ResponseError;
    tracing::debug!(code = code.code(), path = %req.path(), "idempotency rejected request");
    Ok(req
        .into_response(JsonApiError::new(code).error_response())
        .map_into_right_body())
}

/// Scope middleware; `deps = None` (no database) passes every request through.
pub struct Idempotency {
    surface: Surface,
    deps: Option<Arc<IdempotencyDeps>>,
}

impl Idempotency {
    pub fn new(surface: Surface, deps: Option<Arc<IdempotencyDeps>>) -> Self {
        Self { surface, deps }
    }
}

impl<S, B> Transform<S, ServiceRequest> for Idempotency
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = IdempotencyService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(IdempotencyService {
            service: Rc::new(service),
            surface: self.surface,
            deps: self.deps.clone(),
        }))
    }
}

pub struct IdempotencyService<S> {
    service: Rc<S>,
    surface: Surface,
    deps: Option<Arc<IdempotencyDeps>>,
}

impl<S, B> Service<ServiceRequest> for IdempotencyService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    actix_web::dev::forward_ready!(service);

    fn call(&self, mut req: ServiceRequest) -> Self::Future {
        let service = self.service.clone();
        let surface = self.surface;
        let deps = self.deps.clone().filter(|_| is_write(req.method()));
        Box::pin(async move {
            let Some(deps) = deps else {
                return Ok(service.call(req).await?.map_into_left_body());
            };
            let body = match buffer_body(req.take_payload(), MAX_FINGERPRINT_BODY).await {
                Ok(body) => body,
                Err(rest) => {
                    tracing::debug!(path = %req.path(), "body too large to fingerprint, idempotency skipped");
                    req.set_payload(rest);
                    return Ok(service.call(req).await?.map_into_left_body());
                }
            };
            let header_id = req
                .headers()
                .get(REQUEST_ID_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            // The full header: `HttpMessage::content_type` drops parameters such as `boundary`.
            let content_type = req
                .headers()
                .get(actix_web::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let fp = fingerprint(
                req.method().as_str(),
                req.path(),
                &content_type,
                &body,
                header_id.as_deref(),
            );
            req.set_payload(payload_of(body));
            let Some(fp) = fp else {
                return Ok(service.call(req).await?.map_into_left_body());
            };
            let slot = IdempotencySlot::new(fp.clone());
            req.extensions_mut().insert(slot.clone());
            if let Some(key) = scope_key(&req, surface, &deps, fp.request_id) {
                if !needs_resource_authorization(surface, req.method(), req.path()) {
                    match deps.lookup(key.clone(), &fp.request_hash).await {
                        Err(code) => return reject(req, code),
                        Ok(Decision::Conflict) => return reject(req, ErrorCode::RequestConflict),
                        Ok(Decision::Replay(stored)) => {
                            return Ok(req
                                .into_response(replay_response(&stored))
                                .map_into_right_body());
                        }
                        Ok(Decision::Execute) => {}
                    }
                }
                slot.set_key(key);
            }
            let res = service.call(req).await?;
            match slot.take_replay() {
                Some(stored) => {
                    let (req, _) = res.into_parts();
                    Ok(ServiceResponse::new(req, replay_response(&stored)).map_into_right_body())
                }
                None => Ok(res.map_into_left_body()),
            }
        })
    }
}

/// Handler decorator for the credential surfaces (dist / OAuth / open API): resolves the key
/// from the verified [`Credential`] and replays or rejects before the inner handler. Mount it
/// inside `WithCredential` (after verification). A no-op when the middleware already decided or
/// the method is not idempotent in the catalog.
#[derive(Clone)]
pub struct Idempotent<H> {
    inner: H,
    deps: Arc<IdempotencyDeps>,
}

impl<H> Idempotent<H> {
    pub fn new(inner: H, deps: Arc<IdempotencyDeps>) -> Self {
        Self { inner, deps }
    }
}

impl<M, H> Handle<M> for Idempotent<H>
where
    M: MethodSpec + 'static,
    H: Handle<M, Error = JsonApiError>,
{
    type Error = JsonApiError;

    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, JsonApiError> {
        // Catalog `idempotent: false` writes (login, refresh, mark_read …) never replay.
        let slot = IdempotencySlot::of(&req).filter(|s| M::IDEMPOTENT && s.key().is_none());
        let credential = req.extensions().get::<Credential>().cloned();
        if let (Some(slot), Some(credential)) = (slot, credential) {
            let fp = slot.fingerprint();
            let key = IdempotencyKey {
                tenant_id: credential.tenant_id.unwrap_or_else(system_tenant),
                surface: super::surface_name(M::SURFACE).to_string(),
                principal: credential.subject,
                request_id: fp.request_id,
            };
            match self
                .deps
                .lookup(key.clone(), &fp.request_hash)
                .await
                .map_err(JsonApiError::new)?
            {
                Decision::Conflict => return Err(JsonApiError::new(ErrorCode::RequestConflict)),
                Decision::Replay(stored) => {
                    tracing::debug!(method = M::ID, "idempotent replay requested");
                    slot.set_replay(stored);
                    // Placeholder: the middleware swaps in the replayed response.
                    return Err(JsonApiError::new(ErrorCode::RequestConflict));
                }
                Decision::Execute => slot.set_key(key),
            }
        }
        self.inner.handle(req, path, body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;
    use mp_contract::{AuthLoginDev, TenantAppsSuspend};

    fn slot_with_key(req: &HttpRequest) -> IdempotencySlot {
        let fp = Fingerprint {
            request_id: Uuid::now_v7(),
            request_hash: [7; 32],
        };
        let slot = IdempotencySlot::new(fp.clone());
        slot.set_key(IdempotencyKey {
            tenant_id: Uuid::nil(),
            surface: "tenant".into(),
            principal: "u:1".into(),
            request_id: fp.request_id,
        });
        req.extensions_mut().insert(slot.clone());
        slot
    }

    fn stored() -> StoredResponse {
        StoredResponse {
            request_hash: vec![7; 32],
            status_code: 200,
            response: serde_json::json!({"code": 0}),
            expires_at: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        }
    }

    #[test]
    fn tx_context_only_for_idempotent_methods_with_a_decided_key() {
        let req = TestRequest::default().to_http_request();
        assert!(tx_context::<TenantAppsSuspend>(&req).is_none(), "no slot");
        slot_with_key(&req);
        let ctx = tx_context::<TenantAppsSuspend>(&req).expect("idempotent method");
        assert_eq!(ctx.request_hash, vec![7; 32]);
        assert_eq!(ctx.key.principal, "u:1");
        assert!(
            tx_context::<AuthLoginDev>(&req).is_none(),
            "login is never stored"
        );
    }

    #[test]
    fn settle_maps_outcomes() {
        let req = TestRequest::default().to_http_request();
        let slot = slot_with_key(&req);
        assert_eq!(settle(&req, TxOutcome::Done(5)).unwrap(), 5);
        let conflict = settle::<i32>(&req, TxOutcome::Conflict).unwrap_err();
        assert_eq!(conflict.code, ErrorCode::RequestConflict);
        assert!(settle::<i32>(&req, TxOutcome::Replay(stored())).is_err());
        assert_eq!(
            slot.take_replay(),
            Some(stored()),
            "replay handed to the middleware"
        );
    }

    #[test]
    fn replay_without_slot_is_internal() {
        let req = TestRequest::default().to_http_request();
        let err = settle::<i32>(&req, TxOutcome::Replay(stored())).unwrap_err();
        assert_eq!(err.code, ErrorCode::General);
    }
}
