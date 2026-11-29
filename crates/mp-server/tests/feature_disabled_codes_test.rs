//! f2 task 5.13: switched-off capabilities answer their own code, not 1002.

#[path = "support/console_doubles.rs"]
mod console_doubles;

use actix_web::{test as atest, web, App};
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::{self, disabled::FeatureSwitches, SurfaceChains};
use std::collections::BTreeSet;
use std::sync::Arc;

async fn call(
    features: FeatureSwitches,
    method: actix_web::http::Method,
    uri: &str,
    token: Option<&str>,
) -> (u16, serde_json::Value) {
    let served = BTreeSet::from([
        RoleSurface::Console,
        RoleSurface::Dist,
        RoleSurface::OAuth,
        RoleSurface::Open,
    ]);
    let chains = SurfaceChains {
        features,
        ..console_doubles::chains(Arc::default())
    };
    let app = atest::init_service(
        App::new()
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all))
            .default_service(web::to(surfaces::not_mounted)),
    )
    .await;
    let mut req = atest::TestRequest::default().method(method).uri(uri);
    if let Some(t) = token {
        req = req.insert_header(("Authorization", format!("Bearer {t}")));
    }
    let res = atest::call_service(&app, req.to_request()).await;
    let status = res.status().as_u16();
    (status, atest::read_body_json(res).await)
}

/// The enabled credential route runs OAuth authentication before issuing a protocol token.
#[cfg(all(feature = "im", feature = "diesel-backend"))]
#[actix_web::test]
async fn should_require_device_credentials_when_im_is_enabled() {
    let (status, body) = call(switches(false, false), POST, "/oauth2/im:credentials", None).await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(1102)));
    assert_eq!(body["error"], "invalid_request");
}

fn switches(search: bool, analytics: bool) -> FeatureSwitches {
    FeatureSwitches {
        im: cfg!(feature = "im"),
        search,
        analytics,
    }
}

const GET: actix_web::http::Method = actix_web::http::Method::GET;
const POST: actix_web::http::Method = actix_web::http::Method::POST;

#[cfg(not(feature = "im"))]
#[actix_web::test]
async fn feature_disabled_codes_test() {
    // Default build: IM-gated routes answer 3800 on every surface that has one.
    for (method, uri, token) in [
        (POST, "/v1/open/im/messages:send", None),
        (POST, "/oauth2/im:credentials", None),
        (
            actix_web::http::Method::PUT,
            "/api/v1/tenant/host-apps/h1/push/apns",
            Some("tenant-admin"),
        ),
    ] {
        let (status, body) = call(switches(true, true), method, uri, token).await;
        assert_eq!((status, body["code"].as_i64()), (404, Some(3800)), "{uri}");
        assert_eq!(body["error_key"], "error.im.disabled");
    }
}

/// The entire Open IM scope reports the disabled capability without claiming adjacent paths.
#[actix_web::test]
async fn should_return_3800_when_im_feature_disabled() {
    let features = switches(true, true);
    let expected_im_code = if features.im { 1002 } else { 3800 };
    for uri in ["/v1/open/im", "/v1/open/im/", "/v1/open/im/messages"] {
        let (status, body) = call(features, GET, uri, None).await;
        assert_eq!(
            (status, body["code"].as_i64()),
            (404, Some(expected_im_code)),
            "{uri}"
        );
        if !features.im {
            assert_eq!(body["error_key"], "error.im.disabled", "{uri}");
        }
    }

    let (status, body) = call(features, GET, "/v1/open/imitation", None).await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(1002)));
}

/// The notification conversation uses IM even though its endpoint is outside the IM path.
#[actix_web::test]
async fn notification_send_reports_disabled_im() {
    let features = switches(true, true);
    let (status, body) = call(features, POST, "/v1/open/notify:send", None).await;
    let expected_im_code = if features.im { 1002 } else { 3800 };
    assert_eq!(
        (status, body["code"].as_i64()),
        (404, Some(expected_im_code))
    );
    if !features.im {
        assert_eq!(body["error_key"], "error.im.disabled");
    }
}

#[actix_web::test]
async fn search_none_answers_3500() {
    let (status, body) = call(switches(false, true), GET, "/v1/dist/search", None).await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(3500)));
    let (status, body) = call(
        switches(false, true),
        GET,
        "/api/v1/tenant/search",
        Some("tenant-admin"),
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(3500)));
    // Engine on but not implemented yet in this build: plain 1002.
    let (status, body) = call(switches(true, true), GET, "/v1/dist/search", None).await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(1002)));
}

#[actix_web::test]
async fn analytics_off_answers_3600_after_auth() {
    let (status, body) = call(
        switches(true, false),
        GET,
        "/api/v1/tenant/analytics/dau",
        Some("tenant-admin"),
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (404, Some(3600)));
    // The console chain still authenticates first.
    let (status, body) = call(
        switches(true, false),
        GET,
        "/api/v1/tenant/analytics/dau",
        None,
    )
    .await;
    assert_eq!((status, body["code"].as_i64()), (401, Some(1102)));
}

#[actix_web::test]
async fn disabled_routes_are_not_listed_as_mounted() {
    let served = BTreeSet::from([RoleSurface::Dist]);
    let chains = SurfaceChains {
        features: switches(false, false),
        ..console_doubles::chains(Arc::default())
    };
    let _ =
        App::new().configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all));
    let routes = surfaces::mounted_routes_json();
    assert!(
        !routes
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "dist.search"),
        "{routes}"
    );
}
