//! f2 task 5.2: golden JSON for the success, paged and error envelopes (`api-conventions.md` §2).
//!
//! Golden files live in `tests/golden/envelope/`. Run with `UPDATE_GOLDEN=1` to rewrite them
//! after an intended envelope change, then review the diff.

use mp_server::errors::{ErrorCode, ErrorResponse, PagedResponse, SuccessResponse};
use mp_server::request_context::{sync_scope, RequestContext};
use serde::Serialize;
use serde_json::{json, Value};

const REQUEST_ID: &str = "0192f3a4-5b6c-7d8e-9f00-112233445566";

/// Compares `value` with `tests/golden/envelope/<name>.json`, or rewrites it on `UPDATE_GOLDEN=1`.
fn assert_golden(name: &str, value: &Value) {
    let path = format!(
        "{}/tests/golden/envelope/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let rendered = serde_json::to_string_pretty(value).unwrap() + "\n";
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(&path, &rendered).unwrap();
        return;
    }
    let golden = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {path}: {e}; run with UPDATE_GOLDEN=1"));
    assert_eq!(rendered, golden, "envelope {name} differs from {path}");
}

fn to_value<T: Serialize>(body: &T) -> Value {
    serde_json::to_value(body).unwrap()
}

fn in_request<R>(f: impl FnOnce() -> R) -> R {
    sync_scope(RequestContext::new(REQUEST_ID), f)
}

#[derive(Serialize)]
struct Org {
    id: &'static str,
    name: &'static str,
}

#[test]
fn success_envelope_matches_golden() {
    let body = SuccessResponse::with_data(
        "成功".to_string(),
        Org {
            id: "org_1",
            name: "Acme",
        },
    );
    assert_golden("success", &to_value(&body));
}

#[test]
fn paged_envelope_matches_golden() {
    let items = vec![
        Org {
            id: "org_1",
            name: "Acme",
        },
        Org {
            id: "org_2",
            name: "Globex",
        },
    ];
    let body = PagedResponse::new("成功".to_string(), items, 1, 20, 137);
    assert_golden("paged", &to_value(&body));
}

#[test]
fn paged_envelope_marks_estimated_total() {
    let body =
        PagedResponse::new("成功".to_string(), Vec::<Org>::new(), 1, 20, 250_000).estimated();
    let value = to_value(&body);
    assert_eq!(value["pagination"]["estimated"], json!(true));
    assert_eq!(value["pagination"]["total_pages"], json!(12_500));
}

#[test]
fn error_envelope_matches_golden() {
    let body = in_request(|| {
        ErrorResponse::new(ErrorCode::InvalidParams, "请求参数错误".to_string())
            .with_details(json!({"fields": [{"field": "page_size", "reason": "out_of_range"}]}))
    });
    assert_golden("error", &to_value(&body));
}

#[test]
fn general_error_body_hides_internal_reason() {
    let internal = "relation \"mp_platform.org\" does not exist at db.rs:42";
    let body = in_request(|| ErrorResponse::new(ErrorCode::General, internal.to_string()));
    let rendered = serde_json::to_string(&body).unwrap();
    assert!(!rendered.contains("mp_platform.org"), "{rendered}");
    assert!(!rendered.contains("db.rs"), "{rendered}");
    assert_golden("general", &to_value(&body));
}

#[test]
fn error_envelope_request_id_falls_back_to_uuid_v7_outside_request() {
    let body = ErrorResponse::new(ErrorCode::ResourceNotFound, "not found".to_string());
    let id = uuid::Uuid::parse_str(&body.request_id).expect("uuid request_id");
    assert_eq!(id.get_version_num(), 7);
}
