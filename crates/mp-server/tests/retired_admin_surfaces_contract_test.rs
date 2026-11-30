//! Contracts for the platform-facing surfaces of retired upstream features.

use actix_web::{body::to_bytes, http::StatusCode};
use mp_server::{
    api::casbin::list_permission_resources,
    middleware::{auth::AuthenticatedUser, casbin::Permission},
    roles::{RoleError, RoleSet},
};
use serde_json::Value;
use uuid::Uuid;

/// An obsolete process role must fail validation on both default and IM builds.
#[test]
fn retired_billing_role_is_rejected_at_startup() {
    assert_eq!(
        RoleSet::parse("api,billing"),
        Err(RoleError::Unknown("billing".into()))
    );
}

/// The real permissions response exposes only currently supported resources.
#[actix_web::test]
async fn retired_routes_are_absent_from_permission_resources() {
    let tenant_id = Uuid::new_v4();
    let response = list_permission_resources(
        AuthenticatedUser {
            user_id: 1,
            tenant_id,
        },
        Permission {
            user_id: "1".into(),
            domain: tenant_id.to_string(),
            resource: "/api/v1/permissions/resources".into(),
            action: "GET".into(),
            allowed: true,
        },
    )
    .await
    .expect("list permission resources");
    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body()).await.expect("response body");
    let payload: Value = serde_json::from_slice(&body).expect("JSON response body");
    let resources = payload["data"]["resources"]
        .as_array()
        .expect("permission resource array");
    let paths: Vec<&str> = resources
        .iter()
        .map(|item| item["path"].as_str().expect("resource path"))
        .collect();
    assert!(paths.contains(&"/api/v1/admin/event-bus/dlq"));
    for prefix in ["/api/v1/admin/feed", "/api/v1/admin/billing"] {
        assert!(
            !paths.iter().any(|path| path.starts_with(prefix)),
            "retired permission resource under {prefix}"
        );
    }
}
