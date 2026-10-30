//! f1 task 4.2: only mounted methods get routes; everything else falls through to 404.
#![cfg(feature = "server")]

use actix_web::{test, App, HttpRequest, ResponseError};
use mp_contract::server::{mount, mounted, Handle, RawJson};
use mp_contract::{AuthLoginDev, AuthLoginRequest, AuthLoginResponse, MethodSpec, Surface};

#[derive(Debug)]
struct Never;
impl std::fmt::Display for Never {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("never")
    }
}
impl ResponseError for Never {}

#[derive(Clone)]
struct Login;
impl Handle<AuthLoginDev> for Login {
    type Error = Never;
    async fn handle(
        &self,
        _req: HttpRequest,
        _path: Vec<String>,
        body: AuthLoginRequest,
    ) -> Result<AuthLoginResponse, Never> {
        Ok(AuthLoginResponse {
            access_token: format!("tok-{}", body.username),
            refresh_token: "r".into(),
            expires_in: 3600,
            user: "u".into(),
        })
    }
}

#[actix_web::test]
async fn should_route_only_mounted_methods_when_one_method_is_mounted() {
    let app = test::init_service(
        App::new().configure(|cfg| mount::<AuthLoginDev, _, _>(cfg, Login, RawJson)),
    )
    .await;

    let unmounted = test::TestRequest::post()
        .uri("/api/v1/dev/orgs")
        .set_json(serde_json::json!({}))
        .to_request();
    assert_eq!(test::call_service(&app, unmounted).await.status(), 404);

    let login = test::TestRequest::post()
        .uri("/api/v1/dev/auth/login")
        .set_json(serde_json::json!({"username": "alice", "password": "pw"}))
        .to_request();
    let login_resp = test::call_service(&app, login).await;
    let status = login_resp.status();
    let body = test::read_body(login_resp).await;
    assert_eq!(status, 200, "body: {}", String::from_utf8_lossy(&body));
    let resp: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(resp["access_token"], "tok-alice");

    let tenant_login = test::TestRequest::post()
        .uri("/api/v1/tenant/auth/login")
        .to_request();
    assert_eq!(test::call_service(&app, tenant_login).await.status(), 404);

    assert!(mounted().contains(&(Surface::Dev, AuthLoginDev::ID)));
}
