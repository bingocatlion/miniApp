//! f2 task 5.11: Cache-Control and per-surface CORS (`api-conventions.md` §9).

use actix_web::{test as atest, web, App, HttpResponse};
use mp_server::middleware::{CorsConfig, SecurityHeaders, SurfaceCors};

const CONSOLE_ORIGIN: &str = "https://console.example";

fn cors() -> SurfaceCors {
    SurfaceCors::new(CorsConfig {
        allowed_origins: vec![CONSOLE_ORIGIN.to_string()],
        allowed_methods: "GET,POST,PATCH,DELETE,OPTIONS".into(),
        allowed_headers: "authorization,content-type".into(),
        supports_credentials: true,
        max_age_secs: 600,
    })
}

async fn ok() -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Cache-Control", "max-age=60"))
        .finish()
}

macro_rules! app {
    () => {
        atest::init_service(
            App::new()
                .route("/api/v1/dev/orgs", web::get().to(ok))
                .route("/.well-known/jwks.json", web::get().to(ok))
                .route("/v1/dist/search", web::get().to(ok))
                .wrap(cors())
                .wrap(SecurityHeaders),
        )
        .await
    };
}

fn header<B>(res: &actix_web::dev::ServiceResponse<B>, name: &str) -> Option<String> {
    res.headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_string())
}

#[actix_web::test]
async fn responses_are_no_store_even_when_handler_sets_cache() {
    let app = app!();
    let res = atest::call_service(
        &app,
        atest::TestRequest::get()
            .uri("/api/v1/dev/orgs")
            .to_request(),
    )
    .await;
    assert_eq!(header(&res, "cache-control").as_deref(), Some("no-store"));
    // Unmatched paths (404) too.
    let res = atest::call_service(&app, atest::TestRequest::get().uri("/nope").to_request()).await;
    assert_eq!(header(&res, "cache-control").as_deref(), Some("no-store"));
}

#[actix_web::test]
async fn well_known_is_cacheable_for_five_minutes() {
    let app = app!();
    let req = atest::TestRequest::get()
        .uri("/.well-known/jwks.json")
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(
        header(&res, "cache-control").as_deref(),
        Some("max-age=300")
    );
}

#[actix_web::test]
async fn console_cors_follows_whitelist() {
    let app = app!();
    let preflight = |origin: &str| {
        atest::TestRequest::default()
            .method(actix_web::http::Method::OPTIONS)
            .uri("/api/v1/dev/orgs")
            .insert_header(("Origin", origin.to_string()))
            .insert_header(("Access-Control-Request-Method", "GET"))
            .to_request()
    };
    let res = atest::call_service(&app, preflight("https://evil.example")).await;
    assert_eq!(header(&res, "access-control-allow-origin"), None);

    let res = atest::call_service(&app, preflight(CONSOLE_ORIGIN)).await;
    assert_eq!(
        header(&res, "access-control-allow-origin").as_deref(),
        Some(CONSOLE_ORIGIN)
    );
    assert_eq!(
        header(&res, "access-control-max-age").as_deref(),
        Some("600")
    );
    assert_eq!(header(&res, "cache-control").as_deref(), Some("no-store"));

    let req = atest::TestRequest::get()
        .uri("/api/v1/dev/orgs")
        .insert_header(("Origin", CONSOLE_ORIGIN))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        header(&res, "access-control-allow-credentials").as_deref(),
        Some("true")
    );
}

#[actix_web::test]
async fn dist_has_no_cors_and_accepts_origin_null() {
    let app = app!();
    for origin in ["null", CONSOLE_ORIGIN] {
        let req = atest::TestRequest::get()
            .uri("/v1/dist/search")
            .insert_header(("Origin", origin))
            .to_request();
        let res = atest::call_service(&app, req).await;
        assert_eq!(res.status().as_u16(), 200, "{origin}");
        assert_eq!(
            header(&res, "access-control-allow-origin"),
            None,
            "{origin}"
        );
    }
}
