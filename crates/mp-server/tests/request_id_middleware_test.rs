//! f2 task 5.8: `RequestId` middleware keeps a client UUID v7, replaces anything else with a new
//! v7, and writes the same id to the response header and the error body.

use actix_web::{test as atest, web, App, HttpMessage, HttpRequest, HttpResponse};
use mp_server::errors::{ErrorCode, JsonApiError};
use mp_server::middleware::{RequestId, RequestIdMiddleware};
use mp_server::request_context::current_request_id;

async fn ok(req: HttpRequest) -> HttpResponse {
    let ext = req.extensions().get::<RequestId>().cloned().unwrap();
    HttpResponse::Ok().body(format!("{}|{}", ext.0, current_request_id().unwrap()))
}

async fn fail() -> Result<HttpResponse, JsonApiError> {
    Err(JsonApiError::new(ErrorCode::PermissionDenied))
}

macro_rules! app {
    () => {
        atest::init_service(
            App::new()
                .wrap(RequestIdMiddleware)
                .route("/ok", web::get().to(ok))
                .route("/fail", web::get().to(fail)),
        )
        .await
    };
}

fn header(res: &actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>) -> String {
    res.headers()
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

#[actix_web::test]
async fn client_uuid_v7_is_kept() {
    let app = app!();
    let id = uuid::Uuid::now_v7().to_string();
    let req = atest::TestRequest::get()
        .uri("/ok")
        .insert_header(("X-Request-Id", id.as_str()))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(header(&res), id);
    let body = atest::read_body(res).await;
    assert_eq!(body, format!("{id}|{id}"));
}

#[actix_web::test]
async fn non_v7_or_missing_id_is_regenerated() {
    let app = app!();
    for client in [
        Some(uuid::Uuid::new_v4().to_string()),
        Some("abc".into()),
        None,
    ] {
        let mut req = atest::TestRequest::get().uri("/ok");
        if let Some(c) = &client {
            req = req.insert_header(("X-Request-Id", c.as_str()));
        }
        let res = atest::call_service(&app, req.to_request()).await;
        let id = header(&res);
        assert_ne!(Some(&id), client.as_ref());
        assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 7);
    }
}

#[actix_web::test]
async fn error_body_request_id_matches_header() {
    let app = app!();
    let res = atest::call_service(&app, atest::TestRequest::get().uri("/fail").to_request()).await;
    assert_eq!(res.status().as_u16(), 403);
    let id = header(&res);
    let body: serde_json::Value = atest::read_body_json(res).await;
    assert_eq!(body["code"], 1103);
    assert_eq!(body["request_id"], id);
}

#[actix_web::test]
async fn not_mounted_404_carries_header_and_same_body_id() {
    let app = atest::init_service(
        App::new()
            .wrap(RequestIdMiddleware)
            .default_service(web::to(mp_server::surfaces::not_mounted)),
    )
    .await;
    let req = atest::TestRequest::get()
        .uri("/api/v2/dev/orgs")
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.status().as_u16(), 404);
    let id = header(&res);
    let body: serde_json::Value = atest::read_body_json(res).await;
    assert_eq!(body["code"], 1002);
    assert_eq!(body["request_id"], id);
}
