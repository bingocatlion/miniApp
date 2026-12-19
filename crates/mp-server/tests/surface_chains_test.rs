//! f2 task 5.10: dist / OAuth / open API chains — credential slots, open API scope, RFC 6749
//! error fields, and the `routes --json` listing.

#[path = "support/console_doubles.rs"]
mod console_doubles;

use actix_web::{test as atest, web, App, HttpMessage, HttpRequest};
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::{DistAppsList, MethodSpec, OauthToken, OpenAuthorizationsList, Surface};
use mp_server::errors::{ErrorCode, JsonApiError};
use mp_server::middleware::RequestIdMiddleware;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::credentials::{
    Credential, CredentialKind, CredentialVerifier, RequireScope, WithCredential,
};
use mp_server::surfaces::{self, SurfaceChains};
use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;

/// Accepts any present credential of `kind`, granting `scopes`.
struct AcceptAll {
    kind: CredentialKind,
    scopes: &'static [&'static str],
}

impl CredentialVerifier for AcceptAll {
    fn kind(&self) -> CredentialKind {
        self.kind
    }
    fn verify(&self, _req: &HttpRequest) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
        let credential = Credential {
            kind: self.kind,
            tenant_id: Some(console_doubles::TENANT),
            subject: "test".into(),
            scopes: self.scopes.iter().map(|s| s.to_string()).collect(),
        };
        Box::pin(async move { Ok(credential) })
    }
}

#[derive(Clone)]
struct DistApps;
impl Handle<DistAppsList> for DistApps {
    type Error = JsonApiError;
    async fn handle(
        &self,
        req: HttpRequest,
        _: Vec<String>,
        _: <DistAppsList as MethodSpec>::Req,
    ) -> Result<serde_json::Value, JsonApiError> {
        let kind = req
            .extensions()
            .get::<Credential>()
            .map(|c| format!("{:?}", c.kind));
        Ok(serde_json::json!({ "items": [], "credential": kind }))
    }
}

#[derive(Clone)]
struct OpenList;
impl Handle<OpenAuthorizationsList> for OpenList {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: serde_json::Value,
    ) -> Result<serde_json::Value, JsonApiError> {
        Ok(serde_json::json!({ "items": [] }))
    }
}

#[derive(Clone)]
struct Token;
impl Handle<OauthToken> for Token {
    type Error = JsonApiError;
    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: serde_json::Value,
    ) -> Result<<OauthToken as MethodSpec>::Resp, JsonApiError> {
        Err(JsonApiError::new(ErrorCode::OAuthInvalidGrant))
    }
}

fn mount(open_scopes: &'static [&'static str]) -> impl Fn(Surface, &str, &mut web::ServiceConfig) {
    move |surface, prefix, c| match surface {
        Surface::Dist => surfaces::mount_method::<DistAppsList, _>(
            c,
            prefix,
            WithCredential::new(
                DistApps,
                Arc::new(AcceptAll {
                    kind: CredentialKind::HostSignature,
                    scopes: &[],
                }),
            ),
        ),
        Surface::Open => surfaces::mount_method::<OpenAuthorizationsList, _>(
            c,
            prefix,
            WithCredential::new(
                RequireScope::new(OpenList, "user.authorizations.read"),
                Arc::new(AcceptAll {
                    kind: CredentialKind::OAuthBearer,
                    scopes: open_scopes,
                }),
            ),
        ),
        Surface::Oauth => surfaces::mount_method::<OauthToken, _>(
            c,
            prefix,
            WithCredential::new(
                Token,
                Arc::new(AcceptAll {
                    kind: CredentialKind::OAuthClientAuth,
                    scopes: &[],
                }),
            ),
        ),
        _ => {}
    }
}

async fn send(
    req: atest::TestRequest,
    open_scopes: &'static [&'static str],
) -> (u16, serde_json::Value) {
    let served = BTreeSet::from([RoleSurface::Dist, RoleSurface::OAuth, RoleSurface::Open]);
    let chains: SurfaceChains = console_doubles::chains(Arc::default());
    let app = atest::init_service(
        App::new()
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, mount(open_scopes)))
            .default_service(web::to(surfaces::not_mounted))
            .wrap(RequestIdMiddleware),
    )
    .await;
    let res = atest::call_service(&app, req.to_request()).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

#[actix_web::test]
async fn surface_chains_test() {
    // Dist without a host signature: 3401.
    let (status, body) = send(atest::TestRequest::get().uri("/v1/dist/apps"), &[]).await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(3401)));

    // Dist with a signature (query form, as terminals send it): verifier runs, handler answers.
    let (status, body) = send(
        atest::TestRequest::get().uri("/v1/dist/apps?host=hk_1&ts=1&sign=s"),
        &[],
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["credential"], "HostSignature");

    // Open API token without the method's scope: 3419.
    let req = atest::TestRequest::get()
        .uri("/v1/open/authorizations")
        .insert_header(("Authorization", "Bearer mpat_x"));
    let (status, body) = send(req, &["user.profile"]).await;
    assert_eq!((status, body["code"].as_i64()), (403, Some(3419)));
    assert_eq!(body["details"]["scope"], "user.authorizations.read");

    let req = atest::TestRequest::get()
        .uri("/v1/open/authorizations")
        .insert_header(("Authorization", "Bearer mpat_x"));
    let (status, _) = send(req, &["user.authorizations.read"]).await;
    assert_eq!(status, 200);

    // Open API without a token: 1102.
    let (status, body) = send(
        atest::TestRequest::get().uri("/v1/open/authorizations"),
        &[],
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(1102)));

    // /oauth2 errors carry RFC 6749 fields next to the envelope.
    let req = atest::TestRequest::post()
        .uri("/oauth2/token")
        .set_json(serde_json::json!({"grant_type": "authorization_code"}));
    let (status, body) = send(req, &[]).await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(3418)));
    assert_eq!(body["error"], "invalid_client");
    assert!(body["error_description"].is_string());
    assert!(body["request_id"].is_string());

    let req = atest::TestRequest::post()
        .uri("/oauth2/token")
        .insert_header(("Authorization", "Basic Y2xpZW50OnNlY3JldA=="))
        .set_json(serde_json::json!({"grant_type": "authorization_code"}));
    let (status, body) = send(req, &[]).await;
    assert_eq!((status, body["code"].as_i64()), (400, Some(3411)));
    assert_eq!(body["error"], "invalid_grant");

    // Unmounted path under /oauth2 is still 1002, with RFC 6749 fields.
    let (status, body) = send(atest::TestRequest::get().uri("/oauth2/nope"), &[]).await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(1002)));
    assert_eq!(body["error"], "invalid_request");
}

#[actix_web::test]
async fn routes_json_lists_mounted_methods_for_coverage_report() {
    let served = BTreeSet::from([RoleSurface::Dist, RoleSurface::OAuth, RoleSurface::Open]);
    let chains: SurfaceChains = console_doubles::chains(Arc::default());
    let _ = App::new().configure(|cfg| surfaces::configure(cfg, &served, &chains, mount(&[])));
    let routes = surfaces::mounted_routes_json();
    let entries = routes.as_array().unwrap();
    for (surface, id) in [
        ("dist", "dist.apps.list"),
        ("open", "open.authorizations.list"),
        ("oauth", "oauth.token"),
    ] {
        assert!(
            entries
                .iter()
                .any(|e| e["surface"] == surface && e["id"] == id),
            "{surface} {id} missing from {routes}"
        );
    }
    // Shape read by scripts/contract/coverage.mjs: objects with exactly surface + id.
    assert!(entries.iter().all(|e| e.as_object().unwrap().len() == 2));
}

/// A fresh CLI process reports the real feature routes without other tests' fixture mounts.
#[test]
fn route_catalog_applies_the_miniapp_features() {
    let output = Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .args(["routes", "--json"])
        .output()
        .expect("run the route listing CLI");
    assert!(
        output.status.success(),
        "route listing failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let routes: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("route listing JSON");
    let entries = routes.as_array().unwrap();
    let mounted = |id: &str| entries.iter().any(|route| route["id"] == id);

    for id in [
        "dist.launch.check",
        "dist.manifest.get",
        "dist.manifest_token.rotate",
        "dist.events.batch",
    ] {
        assert_eq!(mounted(id), cfg!(feature = "miniapp-distribution"), "{id}");
    }
    for id in [
        "oauth.authorize",
        "oauth.token",
        "oauth.token.device",
        "oauth.userinfo",
        "oauth.native.login",
        "oauth.native.otp",
        "oauth.native.register",
        "open.authorizations.list",
        "open.authorizations.revoke",
        "open.files.get",
        "open.files.download",
    ] {
        assert_eq!(mounted(id), cfg!(feature = "miniapp-sdk-oauth"), "{id}");
    }
    assert_eq!(
        mounted("dist.device.register"),
        cfg!(feature = "diesel-backend")
    );
    assert_eq!(
        mounted("oauth.im.credentials"),
        cfg!(all(feature = "diesel-backend", feature = "im"))
    );
}

/// Real OAuth routes reject uncredentialed SDK callers only in the platform build.
#[actix_web::test]
async fn sdk_oauth_routes_follow_the_platform_feature() {
    let chains = SurfaceChains::offline();
    let roles = BTreeSet::from([RoleSurface::OAuth]);
    let app = atest::init_service(App::new().configure(|cfg| {
        surfaces::configure(cfg, &roles, &chains, surfaces::mount_all);
    }))
    .await;
    let requests = [
        atest::TestRequest::post()
            .uri("/oauth2/authorize")
            .set_json(serde_json::json!({
                "client_id": "ignored.sdk", "scope": "openid", "code_challenge": "ignored"
            })),
        atest::TestRequest::post().uri("/oauth2/token").set_form([
            ("client_id", "ignored.sdk"),
            ("grant_type", "authorization_code"),
        ]),
    ];
    let expected = if cfg!(feature = "miniapp-sdk-oauth") {
        (401, Some(1102))
    } else {
        (404, Some(1002))
    };
    for request in requests {
        let response = atest::call_service(&app, request.to_request()).await;
        let status = response.status().as_u16();
        let body: serde_json::Value = atest::read_body_json(response).await;
        assert_eq!((status, body["code"].as_i64()), expected, "{body}");
    }
}
