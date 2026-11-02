#![cfg(not(target_arch = "wasm32"))]

use serde_json::Value;

#[tokio::test]
#[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
async fn backend_auth_login_smoke() {
    let base_url = std::env::var("SDK_BACKEND_BASE_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:8080".to_string());
    let username = std::env::var("E2E_TEST_USERNAME").unwrap_or_else(|_| "testuser2".to_string());
    let password = std::env::var("E2E_TEST_PASSWORD").unwrap_or_else(|_| "test123".to_string());

    let client = reqwest::Client::new();
    let response = client
        .post(format!("{}/api/v1/auth/login", base_url))
        .json(&serde_json::json!({
            "username": username,
            "password": password
        }))
        .send()
        .await
        .expect("backend auth login request should be sent");

    let status = response.status();
    let body = response
        .text()
        .await
        .expect("backend auth login response should be readable");

    assert!(
        status.is_success(),
        "login status should be success, status={}, body={}",
        status,
        body
    );

    let json: Value = serde_json::from_str(&body).expect("login response should be json");
    assert_eq!(
        json.get("code").and_then(Value::as_i64),
        Some(0),
        "login response code should be 0, body={}",
        body
    );

    let access_token = json
        .get("data")
        .and_then(|v| v.get("accessToken"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !access_token.is_empty(),
        "accessToken should not be empty, body={}",
        body
    );

    let refresh_token = json
        .get("data")
        .and_then(|v| v.get("refreshToken"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !refresh_token.is_empty(),
        "refreshToken should not be empty, body={}",
        body
    );
}
