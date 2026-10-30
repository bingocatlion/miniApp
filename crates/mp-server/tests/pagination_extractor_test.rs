//! f2 task 5.5: page and cursor extractors return 1001 / 1004 envelopes for bad input.

use actix_web::{test as atest, web, App, HttpResponse};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use mp_server::pagination::{
    CursorCodec, CursorParams, CursorPosition, PageParams, SortWhitelist, CURSOR_TTL_SECS,
};
use serde_json::Value;

struct OrgSort;
impl SortWhitelist for OrgSort {
    const FIELDS: &'static [&'static str] = &["created_at", "name"];
}

async fn list_orgs(p: PageParams<OrgSort>) -> HttpResponse {
    HttpResponse::Ok().body(format!(
        "{}|{}|{}|{:?}",
        p.page, p.page_size, p.sort.field, p.sort.dir
    ))
}

async fn list_apps(p: CursorParams) -> HttpResponse {
    let after = p.after.map(|a| a.id).unwrap_or_default();
    HttpResponse::Ok().body(format!("{}|{}", p.limit, after))
}

fn codec() -> CursorCodec {
    CursorCodec::from_server_secret(b"test-secret")
}

macro_rules! app {
    () => {
        atest::init_service(
            App::new()
                .app_data(web::Data::new(codec()))
                .route("/orgs", web::get().to(list_orgs))
                .route("/apps", web::get().to(list_apps)),
        )
        .await
    };
}

async fn get(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    uri: &str,
) -> (u16, String) {
    let res = atest::call_service(app, atest::TestRequest::get().uri(uri).to_request()).await;
    let status = res.status().as_u16();
    let body = atest::read_body(res).await;
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn json(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

fn fields(body: &Value) -> Vec<String> {
    body["details"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["field"].as_str().unwrap().to_string())
        .collect()
}

#[actix_web::test]
async fn page_params_accept_valid_query() {
    let app = app!();
    assert_eq!(
        get(&app, "/orgs").await,
        (200, "1|20|created_at|Desc".into())
    );
    assert_eq!(
        get(&app, "/orgs?page=2&page_size=200&sort=name:asc").await,
        (200, "2|200|name|Asc".into())
    );
}

#[actix_web::test]
async fn page_size_out_of_range_returns_1001_with_field() {
    let app = app!();
    for uri in [
        "/orgs?page_size=500",
        "/orgs?page_size=0",
        "/orgs?page_size=abc",
    ] {
        let (status, body) = get(&app, uri).await;
        let body = json(&body);
        assert_eq!(status, 400, "{uri}");
        assert_eq!(body["code"], 1001);
        assert_eq!(fields(&body), vec!["page_size"], "{uri}");
    }
    let (_, body) = get(&app, "/orgs?page=0&page_size=500").await;
    assert_eq!(fields(&json(&body)), vec!["page", "page_size"]);
}

#[actix_web::test]
async fn sort_outside_whitelist_returns_1001() {
    let app = app!();
    for uri in ["/orgs?sort=password_hash:asc", "/orgs?sort=name:sideways"] {
        let (status, body) = get(&app, uri).await;
        let body = json(&body);
        assert_eq!(status, 400, "{uri}");
        assert_eq!(body["code"], 1001);
        assert_eq!(fields(&body), vec!["sort"]);
    }
}

#[actix_web::test]
async fn cursor_round_trip_and_limit_bounds() {
    let app = app!();
    let now = chrono::Utc::now().timestamp();
    let c = codec().encode(
        &CursorPosition {
            sort_key: "2026-10-31T00:00:00Z".into(),
            id: "app_7".into(),
        },
        now,
    );
    assert_eq!(
        get(&app, &format!("/apps?cursor={c}&limit=100")).await,
        (200, "100|app_7".into())
    );
    assert_eq!(get(&app, "/apps").await, (200, "20|".into()));
    let (status, body) = get(&app, "/apps?limit=101").await;
    assert_eq!(status, 400);
    assert_eq!(fields(&json(&body)), vec!["limit"]);
}

#[actix_web::test]
async fn expired_cursor_returns_1004() {
    let app = app!();
    let issued = chrono::Utc::now().timestamp() - CURSOR_TTL_SECS - 3600; // 25 h ago
    let c = codec().encode(
        &CursorPosition {
            sort_key: "k".into(),
            id: "1".into(),
        },
        issued,
    );
    let (status, body) = get(&app, &format!("/apps?cursor={c}")).await;
    assert_eq!(status, 400);
    assert_eq!(json(&body)["code"], 1004);
    assert_eq!(json(&body)["error_key"], "error.cursor.expired");
}

#[actix_web::test]
async fn tampered_cursor_returns_1004() {
    let app = app!();
    let now = chrono::Utc::now().timestamp();
    let c = codec().encode(
        &CursorPosition {
            sort_key: "k".into(),
            id: "1".into(),
        },
        now,
    );
    let (_, tag) = c.split_once('.').unwrap();
    let forged_payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"k":"k","id":"999","iat":{now}}}"#));
    let foreign = CursorCodec::from_server_secret(b"other-secret").encode(
        &CursorPosition {
            sort_key: "k".into(),
            id: "1".into(),
        },
        now,
    );
    for bad in [
        format!("{forged_payload}.{tag}"),
        foreign,
        "not-a-cursor".to_string(),
        "%%%.%%%".to_string(),
    ] {
        let (status, body) = get(&app, &format!("/apps?cursor={bad}")).await;
        assert_eq!(status, 400, "{bad}");
        assert_eq!(json(&body)["code"], 1004, "{bad}");
    }
}
