//! f2 task 5.12: SDK version gate (1006) and `GET /api/v1/version`.

use actix_web::{test as atest, web, App, HttpResponse};
use mp_server::middleware::RequestIdMiddleware;
use mp_server::version::{self, SdkVersion, SdkVersionGate};

async fn ok() -> HttpResponse {
    HttpResponse::Ok().finish()
}

macro_rules! app {
    ($min:expr) => {
        atest::init_service(
            App::new()
                .configure(|cfg| version::configure(cfg, $min))
                .route("/v1/dist/apps", web::get().to(ok))
                .wrap(SdkVersionGate::new($min))
                .wrap(RequestIdMiddleware),
        )
        .await
    };
}

#[actix_web::test]
async fn should_return_426_1006_when_sdk_older_than_min() {
    let app = app!(SdkVersion(0, 3, 0));
    let req = atest::TestRequest::get()
        .uri("/v1/dist/apps")
        .insert_header(("X-SDK-Version", "0.2.9"))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.status().as_u16(), 426);
    let body: serde_json::Value = atest::read_body_json(res).await;
    assert_eq!(body["code"], 1006);
    assert_eq!(body["details"]["min_sdk_version"], "0.3.0");
    assert!(body["request_id"].is_string());

    for (header, expected) in [
        (Some("0.3.0"), 200),
        (Some("1.0.0-rc.1"), 200),
        (Some("junk"), 200),
        (None, 200),
    ] {
        let mut req = atest::TestRequest::get().uri("/v1/dist/apps");
        if let Some(h) = header {
            req = req.insert_header(("X-SDK-Version", h));
        }
        let res = atest::call_service(&app, req.to_request()).await;
        assert_eq!(res.status().as_u16(), expected, "{header:?}");
    }
}

#[actix_web::test]
async fn version_endpoint_matches_catalog_json() {
    let catalog: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/contracts/catalog.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let hash = catalog["contract_hash"].as_str().unwrap();

    let app = app!(SdkVersion(0, 3, 0));
    let res = atest::call_service(
        &app,
        atest::TestRequest::get()
            .uri("/api/v1/version")
            .to_request(),
    )
    .await;
    assert_eq!(res.status().as_u16(), 200);
    let body: serde_json::Value = atest::read_body_json(res).await;
    let release = body["contract_release_id"].as_str().unwrap();
    assert!(
        release.ends_with(&format!("-{hash}")),
        "{release} vs {hash}"
    );
    assert_eq!(release, version::CONTRACT_RELEASE_ID);
    assert_eq!(body["min_sdk_version"], "0.3.0");
    assert_eq!(body["build"], version::BUILD);
}
