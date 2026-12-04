//! f2 task 9.2: idempotency middleware and decorator — `request_id` from body, form, multipart and
//! header; replay with `X-Idempotent-Replay`; 3900 on a different hash; principals never share a
//! record; anonymous public callers keyed by HMAC(ip); credential surfaces via `Idempotent`.
//!
//! The store is an in-memory double; the test handlers save their response the way the handler
//! transaction does from task 9.3 on.

#[path = "support/console_doubles.rs"]
mod console_doubles;

use actix_web::{test as atest, web, App, HttpRequest, HttpResponse};
use chrono::Utc;
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::{AdminTenantsSuspend, DistHostSessionsRevoke, MethodSpec, Surface};
use mp_server::errors::{ErrorCode, JsonApiError};
use mp_server::idempotency::{
    fingerprint, IdempotencyDeps, IdempotencyKey, IdempotencyStore, StoredResponse,
};
use mp_server::middleware::RequestIdMiddleware;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::console::Guarded;
use mp_server::surfaces::credentials::{
    Credential, CredentialKind, CredentialVerifier, WithCredential,
};
use mp_server::surfaces::idempotent::{IdempotencySlot, Idempotent, REPLAY_HEADER};
use mp_server::surfaces::{self, SurfaceChains};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// In-memory idempotency records.
#[derive(Default, Clone)]
struct MemStore(Arc<Mutex<HashMap<IdempotencyKey, StoredResponse>>>);

impl MemStore {
    fn save(&self, key: IdempotencyKey, hash: Vec<u8>, status_code: u16, body: serde_json::Value) {
        self.0.lock().unwrap().insert(
            key,
            StoredResponse {
                request_hash: hash,
                status_code,
                response: body,
                expires_at: Utc::now() + chrono::Duration::hours(24),
            },
        );
    }

    fn principals(&self) -> BTreeSet<String> {
        self.0
            .lock()
            .unwrap()
            .keys()
            .map(|k| k.principal.clone())
            .collect()
    }
}

impl IdempotencyStore for MemStore {
    fn find(
        &self,
        key: IdempotencyKey,
    ) -> LocalBoxFuture<'static, Result<Option<StoredResponse>, ErrorCode>> {
        let found = self.0.lock().unwrap().get(&key).cloned();
        Box::pin(async move { Ok(found) })
    }
}

/// Store that is down.
struct DownStore;

impl IdempotencyStore for DownStore {
    fn find(
        &self,
        _: IdempotencyKey,
    ) -> LocalBoxFuture<'static, Result<Option<StoredResponse>, ErrorCode>> {
        Box::pin(async { Err(ErrorCode::ServiceUnavailable) })
    }
}

struct Harness {
    store: MemStore,
    runs: Arc<AtomicUsize>,
}

impl Harness {
    fn new() -> Self {
        Self {
            store: MemStore::default(),
            runs: Arc::default(),
        }
    }

    fn deps(&self) -> Arc<IdempotencyDeps> {
        Arc::new(IdempotencyDeps::new(
            Arc::new(self.store.clone()),
            b"test-secret",
        ))
    }
}

/// Plain route body: counts the run, echoes the body length, saves the response like task 9.3.
async fn create(
    req: HttpRequest,
    body: web::Bytes,
    store: web::Data<MemStore>,
    runs: web::Data<Arc<AtomicUsize>>,
) -> HttpResponse {
    let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
    let out = serde_json::json!({"code": 0, "data": {"run": n, "len": body.len()}});
    if let Some(slot) = IdempotencySlot::of(&req) {
        if let Some(key) = slot.key() {
            store.save(
                key,
                slot.fingerprint().request_hash.to_vec(),
                201,
                out.clone(),
            );
        }
    }
    HttpResponse::Created().json(out)
}

/// Accepts any host signature as tenant TENANT, subject `host:k1`.
struct HostKey;

impl CredentialVerifier for HostKey {
    fn kind(&self) -> CredentialKind {
        CredentialKind::HostSignature
    }
    fn verify(&self, req: &HttpRequest) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
        let subject = req
            .headers()
            .get("x-host-key")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("k1")
            .to_string();
        Box::pin(async move {
            Ok(Credential {
                kind: CredentialKind::HostSignature,
                tenant_id: Some(console_doubles::TENANT),
                subject: format!("host:{subject}"),
                scopes: BTreeSet::new(),
            })
        })
    }
}

#[derive(Clone)]
struct Revoke {
    store: MemStore,
    runs: Arc<AtomicUsize>,
}

impl Handle<DistHostSessionsRevoke> for Revoke {
    type Error = JsonApiError;
    async fn handle(
        &self,
        req: HttpRequest,
        _: Vec<String>,
        body: <DistHostSessionsRevoke as MethodSpec>::Req,
    ) -> Result<serde_json::Value, JsonApiError> {
        let n = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        let data = serde_json::json!({"run": n, "user": body.host_user_id});
        if let Some(slot) = IdempotencySlot::of(&req) {
            if let Some(key) = slot.key() {
                let out = serde_json::json!({"code": 0, "message": "ok", "data": data});
                self.store
                    .save(key, slot.fingerprint().request_hash.to_vec(), 200, out);
            }
        }
        Ok(data)
    }
}

async fn app(
    h: &Harness,
    deps: Arc<IdempotencyDeps>,
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> {
    let served = BTreeSet::from([RoleSurface::Console, RoleSurface::Public, RoleSurface::Dist]);
    let chains = SurfaceChains {
        idempotency: Some(deps.clone()),
        ..console_doubles::chains(Arc::default())
    };
    let revoke = Revoke {
        store: h.store.clone(),
        runs: h.runs.clone(),
    };
    atest::init_service(
        App::new()
            .app_data(web::Data::new(h.store.clone()))
            .app_data(web::Data::new(h.runs.clone()))
            .app_data(web::PayloadConfig::new(64 * 1024 * 1024))
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, prefix, c| match surface {
                    Surface::Tenant | Surface::Public => {
                        c.route("/things", web::post().to(create));
                    }
                    Surface::Dist => surfaces::mount_method::<DistHostSessionsRevoke, _>(
                        c,
                        prefix,
                        WithCredential::new(
                            Idempotent::new(revoke.clone(), deps.clone()),
                            Arc::new(HostKey),
                        ),
                    ),
                    _ => {}
                })
            })
            .wrap(RequestIdMiddleware),
    )
    .await
}

struct Resp {
    status: u16,
    replay: bool,
    request_id: String,
    body: serde_json::Value,
}

async fn send<S>(app: &S, req: atest::TestRequest) -> Resp
where
    S: actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
{
    let res = atest::call_service(app, req.to_request()).await;
    let status = res.status().as_u16();
    let replay = res
        .headers()
        .get(REPLAY_HEADER)
        .is_some_and(|v| v == "true");
    let request_id = res
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = atest::read_body(res).await;
    Resp {
        status,
        replay,
        request_id,
        body: serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    }
}

fn v7() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn tenant_post(token: &str) -> atest::TestRequest {
    atest::TestRequest::post()
        .uri("/api/v1/tenant/things")
        .insert_header(("Authorization", format!("Bearer {token}")))
}

fn json(id: &str, extra: &str) -> String {
    format!(r#"{{"request_id":"{id}","name":"{extra}"}}"#)
}

#[actix_web::test]
async fn json_body_request_id_replays_first_response() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    let first = send(
        &app,
        tenant_post("tenant-admin")
            .set_payload(json(&id, "a"))
            .insert_header(("content-type", "application/json")),
    )
    .await;
    assert_eq!((first.status, first.replay), (201, false));
    let second = send(
        &app,
        tenant_post("tenant-admin")
            .set_payload(json(&id, "a"))
            .insert_header(("content-type", "application/json")),
    )
    .await;
    assert_eq!((second.status, second.replay), (201, true));
    assert_eq!(second.body, first.body);
    assert_eq!(h.runs.load(Ordering::SeqCst), 1, "business ran once");
    assert_eq!(h.store.principals(), BTreeSet::from(["u:1".to_string()]));
}

#[actix_web::test]
async fn header_request_id_replays() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    let req = || {
        tenant_post("tenant-admin")
            .insert_header(("x-request-id", id.clone()))
            .insert_header(("content-type", "application/json"))
            .set_payload(r#"{"name":"a"}"#)
    };
    let first = send(&app, req()).await;
    assert_eq!(first.request_id, id, "a v7 header id is echoed");
    let second = send(&app, req()).await;
    assert!(second.replay);
    assert_eq!(h.runs.load(Ordering::SeqCst), 1);
}

#[actix_web::test]
async fn urlencoded_form_request_id_replays() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    let req = |order: &str| {
        let body = if order == "a" {
            format!("request_id={id}&name=x&n=1")
        } else {
            format!("n=1&name=x&request_id={id}")
        };
        tenant_post("tenant-admin")
            .insert_header(("content-type", "application/x-www-form-urlencoded"))
            .set_payload(body)
    };
    assert!(!send(&app, req("a")).await.replay);
    assert!(
        send(&app, req("b")).await.replay,
        "pair order does not matter"
    );
    assert_eq!(h.runs.load(Ordering::SeqCst), 1);
}

#[actix_web::test]
async fn multipart_field_request_id_replays_and_file_bytes_count() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    let body = |file: &str| {
        format!(
            "--B\r\nContent-Disposition: form-data; name=\"request_id\"\r\n\r\n{id}\r\n\
             --B\r\nContent-Disposition: form-data; name=\"pkg\"; filename=\"a.zip\"\r\n\r\n{file}\r\n--B--\r\n"
        )
    };
    let req = |file: &str| {
        tenant_post("tenant-admin")
            .insert_header(("content-type", "multipart/form-data; boundary=B"))
            .set_payload(body(file))
    };
    let first = send(&app, req("ZIP1")).await;
    assert_eq!(
        first.body["data"]["len"],
        body("ZIP1").len(),
        "handler still reads the whole body"
    );
    assert!(send(&app, req("ZIP1")).await.replay);
    let other = send(&app, req("ZIP2")).await;
    assert_eq!(other.status, 409);
    assert_eq!(other.body["code"], 3900);
    assert_eq!(h.runs.load(Ordering::SeqCst), 1);
}

#[actix_web::test]
async fn different_body_same_id_is_3900() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    send(
        &app,
        tenant_post("tenant-admin")
            .insert_header(("content-type", "application/json"))
            .set_payload(json(&id, "a")),
    )
    .await;
    let conflict = send(
        &app,
        tenant_post("tenant-admin")
            .insert_header(("content-type", "application/json"))
            .set_payload(json(&id, "b")),
    )
    .await;
    assert_eq!(conflict.status, 409);
    assert_eq!(conflict.body["code"], 3900);
    assert_eq!(conflict.body["error_key"], "error.request.conflict");
    assert!(!conflict.replay);
    assert_eq!(h.runs.load(Ordering::SeqCst), 1);
}

#[actix_web::test]
async fn different_principals_do_not_replay_each_other() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    for token in ["tenant-admin", "tenant-auditor"] {
        let r = send(
            &app,
            tenant_post(token)
                .insert_header(("content-type", "application/json"))
                .set_payload(json(&id, "a")),
        )
        .await;
        assert_eq!((r.status, r.replay), (201, false), "{token}");
    }
    assert_eq!(h.runs.load(Ordering::SeqCst), 2);
    assert_eq!(
        h.store.principals(),
        BTreeSet::from(["u:1".to_string(), "u:2".to_string()])
    );
}

#[actix_web::test]
async fn non_v7_request_id_runs_every_time_with_a_new_server_id() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    for _ in 0..2 {
        let r = send(
            &app,
            tenant_post("tenant-admin")
                .insert_header(("x-request-id", "123"))
                .insert_header(("content-type", "application/json"))
                .set_payload(r#"{"name":"a"}"#),
        )
        .await;
        assert!(!r.replay);
        assert_ne!(r.request_id, "123");
        assert_eq!(
            uuid::Uuid::parse_str(&r.request_id)
                .unwrap()
                .get_version_num(),
            7
        );
    }
    assert_eq!(h.runs.load(Ordering::SeqCst), 2);
    assert!(h.store.principals().is_empty(), "no record written");
}

#[actix_web::test]
async fn rejected_by_the_chain_writes_no_record() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let r = send(
        &app,
        tenant_post("suspended")
            .insert_header(("content-type", "application/json"))
            .set_payload(json(&v7(), "a")),
    )
    .await;
    assert_eq!(r.status, 403);
    assert_eq!(h.runs.load(Ordering::SeqCst), 0);
    assert!(h.store.principals().is_empty());
}

#[actix_web::test]
async fn public_callers_are_keyed_by_hmac_of_ip() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    let req = |ip: &str| {
        atest::TestRequest::post()
            .uri("/api/v1/public/things")
            .insert_header(("x-forwarded-for", ip.to_string()))
            .insert_header(("content-type", "application/json"))
            .set_payload(json(&id, "a"))
    };
    assert!(!send(&app, req("10.0.0.1")).await.replay);
    assert!(send(&app, req("10.0.0.1")).await.replay);
    assert!(!send(&app, req("10.0.0.2")).await.replay, "another caller");
    assert_eq!(h.runs.load(Ordering::SeqCst), 2);
    let principals = h.store.principals();
    assert_eq!(principals.len(), 2);
    assert!(principals
        .iter()
        .all(|p| p.starts_with("anon:") && !p.contains("10.0.0")));
}

fn dist_revoke(key: &str, id: &str, user: &str) -> atest::TestRequest {
    atest::TestRequest::post()
        .uri("/v1/dist/host-sessions:revoke")
        .insert_header(("X-Host-Key", key.to_string()))
        .insert_header(("X-Host-Ts", "1"))
        .insert_header(("X-Host-Sign", "s"))
        .insert_header(("content-type", "application/json"))
        .set_payload(format!(
            r#"{{"request_id":"{id}","host_user_id":"{user}"}}"#
        ))
}

#[actix_web::test]
async fn credential_surface_replays_through_the_decorator() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let id = v7();
    let first = send(&app, dist_revoke("k1", &id, "hu1")).await;
    assert_eq!((first.status, first.replay), (200, false));
    let second = send(&app, dist_revoke("k1", &id, "hu1")).await;
    assert_eq!((second.status, second.replay), (200, true));
    assert_eq!(second.body, first.body);
    let conflict = send(&app, dist_revoke("k1", &id, "hu2")).await;
    assert_eq!(
        (conflict.status, conflict.body["code"].as_i64()),
        (409, Some(3900))
    );
    let other_key = send(&app, dist_revoke("k2", &id, "hu1")).await;
    assert!(!other_key.replay, "another credential subject");
    assert_eq!(h.runs.load(Ordering::SeqCst), 2);
    assert_eq!(
        h.store.principals(),
        BTreeSet::from(["host:k1".to_string(), "host:k2".to_string()])
    );
}

#[actix_web::test]
async fn store_down_is_1003_and_nothing_runs() {
    let h = Harness::new();
    let deps = Arc::new(IdempotencyDeps::new(Arc::new(DownStore), b"s"));
    let app = app(&h, deps).await;
    let r = send(
        &app,
        tenant_post("tenant-admin")
            .insert_header(("content-type", "application/json"))
            .set_payload(json(&v7(), "a")),
    )
    .await;
    assert_eq!(r.body["code"], 1003);
    assert_eq!(h.runs.load(Ordering::SeqCst), 0);
    // Without a request id the store is not consulted.
    let r = send(
        &app,
        tenant_post("tenant-admin")
            .insert_header(("content-type", "application/json"))
            .set_payload(r#"{"name":"a"}"#),
    )
    .await;
    assert_eq!(r.status, 201);
}

#[actix_web::test]
async fn reads_skip_idempotency() {
    let h = Harness::new();
    let deps = Arc::new(IdempotencyDeps::new(Arc::new(DownStore), b"s"));
    let app = app(&h, deps).await;
    let r = send(
        &app,
        atest::TestRequest::get()
            .uri("/api/v1/tenant/things")
            .insert_header(("Authorization", "Bearer tenant-admin"))
            .insert_header(("x-request-id", v7())),
    )
    .await;
    assert_ne!(r.body["code"], 1003, "GET never consults the store");
}

#[actix_web::test]
async fn oversized_body_runs_without_idempotency() {
    let h = Harness::new();
    let app = app(&h, h.deps()).await;
    let big = vec![b'x'; mp_server::surfaces::idempotent::MAX_FINGERPRINT_BODY + 1];
    let id = v7();
    for _ in 0..2 {
        let r = send(
            &app,
            tenant_post("tenant-admin")
                .insert_header(("x-request-id", id.clone()))
                .insert_header(("content-type", "application/octet-stream"))
                .set_payload(big.clone()),
        )
        .await;
        assert!(!r.replay);
    }
    assert_eq!(h.runs.load(Ordering::SeqCst), 2);
}

#[derive(Clone, Copy)]
struct ApprovalProbe;

impl Handle<AdminTenantsSuspend> for ApprovalProbe {
    type Error = JsonApiError;

    /// The revoked operator may reach the permission check but may never execute the command.
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: <AdminTenantsSuspend as MethodSpec>::Req,
    ) -> Result<serde_json::Value, JsonApiError> {
        panic!("a denied operator must not reach the approval command");
    }
}

/// An operator loses access to an earlier approval response when authorization is revoked.
#[actix_web::test]
async fn must_authorize_before_replaying_an_operations_approval() {
    let h = Harness::new();
    let denied = Arc::new(console_doubles::RecordingChecker::default());
    let chains = SurfaceChains {
        idempotency: Some(h.deps()),
        ..console_doubles::chains(denied.clone())
    };
    let path = "/api/v1/admin/tenants/example:suspend";
    let body = r#"{"reason":"fixture"}"#;
    let id = v7();
    let fp = fingerprint("POST", path, "application/json", body.as_bytes(), Some(&id)).unwrap();
    h.store.save(
        IdempotencyKey {
            tenant_id: console_doubles::SYSTEM,
            surface: "admin".into(),
            principal: "u:9".into(),
            request_id: fp.request_id,
        },
        fp.request_hash.to_vec(),
        202,
        serde_json::json!({"code":3902,"details":{"approval_id":"previously-authorized"}}),
    );
    let app = atest::init_service(App::new().configure(|cfg| {
        surfaces::configure(
            cfg,
            &BTreeSet::from([RoleSurface::Console]),
            &chains,
            |surface, prefix, cfg| {
                if surface == Surface::Admin {
                    surfaces::mount_method::<AdminTenantsSuspend, _>(
                        cfg,
                        prefix,
                        Guarded::new(ApprovalProbe, denied.clone()),
                    );
                }
            },
        );
    }))
    .await;
    let response = atest::call_service(
        &app,
        atest::TestRequest::post()
            .uri(path)
            .insert_header(("Authorization", "Bearer operator"))
            .insert_header(("X-Request-Id", id))
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body)
            .to_request(),
    )
    .await;
    let status = response.status();
    assert!(
        response.headers().get(REPLAY_HEADER).is_none(),
        "received a stored HTTP {status}"
    );
    assert_eq!(status.as_u16(), 403);
    let response: serde_json::Value = atest::read_body_json(response).await;
    assert_eq!(response["code"], 1103);
    assert_eq!(denied.calls().len(), 1);
}
