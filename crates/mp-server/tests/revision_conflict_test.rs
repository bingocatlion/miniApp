//! f2 task 5.6: a stale `expected_revision` returns 3901 with `details.current_revision`, no write.

use actix_web::{test as atest, web, App, HttpResponse, ResponseError};
use mp_server::revision::{write_if_current, RevisionWriteError};
use serde::Deserialize;
use std::sync::Mutex;

/// In-memory resource standing in for a row with a `revision` column.
struct Store {
    name: String,
    revision: i64,
}

#[derive(Deserialize)]
struct UpdateReq {
    name: String,
    expected_revision: i64,
}

async fn update(store: web::Data<Mutex<Store>>, body: web::Json<UpdateReq>) -> HttpResponse {
    let mut guard = store.lock().unwrap();
    let current = guard.revision;
    let result = write_if_current(body.expected_revision, current, || {
        guard.name = body.name.clone();
        guard.revision += 1;
        Ok::<_, ()>(guard.revision)
    });
    match result {
        Ok(rev) => {
            HttpResponse::Ok().json(serde_json::json!({"code": 0, "data": {"revision": rev}}))
        }
        Err(RevisionWriteError::Conflict(e)) => e.error_response(),
        Err(RevisionWriteError::Write(())) => HttpResponse::InternalServerError().finish(),
    }
}

#[actix_web::test]
async fn should_return_3901_with_current_revision_when_expected_revision_stale() {
    let store = web::Data::new(Mutex::new(Store {
        name: "old".into(),
        revision: 8,
    }));
    let app = atest::init_service(
        App::new()
            .app_data(store.clone())
            .route("/r", web::put().to(update)),
    )
    .await;

    let req = atest::TestRequest::put()
        .uri("/r")
        .set_json(serde_json::json!({"name": "new", "expected_revision": 7}))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.status().as_u16(), 409);
    let body: serde_json::Value = atest::read_body_json(res).await;
    assert_eq!(body["code"], 3901);
    assert_eq!(body["error_key"], "error.request.revision");
    assert_eq!(body["details"]["current_revision"], 8);
    {
        let s = store.lock().unwrap();
        assert_eq!(
            (s.name.as_str(), s.revision),
            ("old", 8),
            "resource unchanged"
        );
    }

    let req = atest::TestRequest::put()
        .uri("/r")
        .set_json(serde_json::json!({"name": "new", "expected_revision": 8}))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(store.lock().unwrap().revision, 9);
}
