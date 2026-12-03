//! Console authentication through the real API process with restricted PostgreSQL credentials.
#![cfg(all(feature = "diesel-backend", feature = "redis-cache"))]

#[allow(dead_code)]
#[path = "support/adapter_startup.rs"]
mod adapter_startup;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{fs, net::TcpListener, time::Duration};

use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use diesel::{connection::SimpleConnection, prelude::*, sql_types::Text};
use hmac::{Hmac, Mac};
use reqwest::StatusCode;
use serde_json::{json, Value};
use sha1::Sha1;
use uuid::Uuid;

const PASSWORD: &str = "fixture-console-password";

/// Creates real developer and operator accounts and a non-owner serving login.
fn fixture() -> String {
    let url = pg_test_db::fresh_database_url_with_runner("console_runtime");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let writer = format!("console_runtime_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {writer} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app TO {writer};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','Console','console.invalid');
         INSERT INTO public.tenants (id,name,domain) VALUES ('00000000-0000-0000-0000-000000000000','System','platform.invalid')
         ON CONFLICT (id) DO NOTHING;"
    )).unwrap();
    let hash = Argon2::default()
        .hash_password(
            PASSWORD.as_bytes(),
            &SaltString::encode_b64(b"console-runtime-contract").unwrap(),
        )
        .unwrap()
        .to_string();
    diesel::sql_query(format!(
        "INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind) VALUES
         (81,'{tenant}','fixture-dev','dev@fixture.invalid',$1,'developer'),
         (82,'00000000-0000-0000-0000-000000000000','fixture-ops','ops@fixture.invalid',$1,'operator')"
    )).bind::<Text, _>(hash).execute(&mut owner).unwrap();
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username(&writer).unwrap();
    runtime.set_password(None).unwrap();
    runtime.to_string()
}

/// Starts a loopback CAPTCHA verifier that accepts only the test issuer's proof and bearer.
fn captcha_fixture() -> (String, actix_web::dev::Server) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(|| {
        App::new().route(
            "/verify",
            web::post().to(
                |request: HttpRequest, payload: web::Json<Value>| async move {
                    if request
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        != Some("Bearer fixture-captcha-secret")
                    {
                        return HttpResponse::Unauthorized().finish();
                    }
                    HttpResponse::Ok()
                        .json(json!({"success":payload["response"] == "fixture-accepted"}))
                },
            ),
        )
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    (format!("http://{address}/verify"), server)
}

/// Sends an actual console POST and checks its HTTP status and API envelope.
async fn post(
    client: &reqwest::Client,
    origin: &str,
    path: &str,
    token: Option<&str>,
    input: Value,
    status: StatusCode,
    code: u64,
) -> Value {
    let mut request = client.post(format!("{origin}/api/v1/{path}")).json(&input);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    let actual_status = response.status();
    let result: Value = response.json().await.unwrap();
    assert_eq!(
        (actual_status, result["code"].as_u64()),
        (status, Some(code)),
        "{path}"
    );
    result[if code == 0 { "data" } else { "details" }].clone()
}

/// Generates a current authenticator code from the test enrollment URI.
fn enrollment_totp(uri: &str) -> String {
    let uri = reqwest::Url::parse(uri).unwrap();
    let secret = uri
        .query_pairs()
        .find(|(key, _)| key == "secret")
        .unwrap()
        .1;
    let seed = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let counter = chrono::Utc::now().timestamp() / 30;
    let mut mac = Hmac::<Sha1>::new_from_slice(&seed).unwrap();
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 15);
    let truncated = u32::from_be_bytes(digest[offset..offset + 4].try_into().unwrap());
    format!("{:06}", (truncated & 0x7fff_ffff) % 1_000_000)
}

/// Verifies the authentication adapters and persisted sessions through the shipping binary.
#[actix_web::test]
async fn console_runtime_mounts_login_refresh_mfa_and_revokes_bearer() {
    let database_url = fixture();
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis fixture");
    let directory = tempfile::tempdir().unwrap();
    let key = directory.path().join("kms.key");
    fs::write(&key, [91; 32]).unwrap();
    let (captcha_url, captcha_server) = captcha_fixture();
    let captcha_handle = captcha_server.handle();
    actix_web::rt::spawn(captcha_server);
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = adapter_startup::spawn_server(
        directory.path(),
        &database_url,
        port,
        &[
            ("JWT_SECRET_DEV", "console-runtime-dev-signing-key-01"),
            ("JWT_SECRET_TENANT", "console-runtime-tenant-signing-key-01"),
            ("JWT_SECRET_OPS", "console-runtime-ops-signing-key-01"),
            (
                "CONSOLE_THROTTLE_KEY",
                "local-fixture-console-throttle-key-01",
            ),
            ("CONSOLE_CAPTCHA_VERIFY_URL", &captcha_url),
            ("CONSOLE_CAPTCHA_VERIFY_BEARER", "fixture-captcha-secret"),
            ("KMS_BACKEND", "local"),
            ("KMS_LOCAL_KEY_FILE", key.to_str().unwrap()),
            ("KMS_CONSOLE_MFA_WRAP_REF", "console-runtime-fixture"),
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", &redis),
            ("REDIS_KEY_PREFIX", "console-runtime-contract"),
        ],
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap();
    let origin = format!("http://127.0.0.1:{port}");
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                server.try_wait().unwrap().is_none(),
                "{}",
                fs::read_to_string(directory.path().join("stderr.log")).unwrap()
            );
            if client
                .get(format!("{origin}/api/v1/health/live"))
                .send()
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the real API process must bind its local socket");

    for _ in 0..5 {
        post(
            &client,
            &origin,
            "dev/auth/login",
            None,
            json!({"username":"dev@fixture.invalid","password":"invalid-password"}),
            StatusCode::UNAUTHORIZED,
            1100,
        )
        .await;
    }
    post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD,"captcha":"fixture-rejected"}),
        StatusCode::UNAUTHORIZED,
        1100,
    )
    .await;
    let login = post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD,"captcha":"fixture-accepted"}),
        StatusCode::OK,
        0,
    )
    .await;
    let access = login["access_token"].as_str().unwrap();
    let refresh = login["refresh_token"].as_str().unwrap();
    assert!(refresh.starts_with("mpcr_"));
    post(
        &client,
        &origin,
        "tenant/auth/refresh",
        None,
        json!({"refresh_token":refresh}),
        StatusCode::UNAUTHORIZED,
        1102,
    )
    .await;
    let rotated = post(
        &client,
        &origin,
        "dev/auth/refresh",
        None,
        json!({"refresh_token":refresh}),
        StatusCode::OK,
        0,
    )
    .await;
    assert_ne!(rotated["refresh_token"], refresh);
    post(
        &client,
        &origin,
        "tenant/auth/logout",
        Some(access),
        json!({}),
        StatusCode::UNAUTHORIZED,
        1102,
    )
    .await;
    post(
        &client,
        &origin,
        "dev/auth/logout",
        Some(access),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        &client,
        &origin,
        "dev/auth/logout",
        Some(access),
        json!({}),
        StatusCode::UNAUTHORIZED,
        1102,
    )
    .await;
    post(
        &client,
        &origin,
        "dev/auth/refresh",
        None,
        json!({"refresh_token":rotated["refresh_token"]}),
        StatusCode::UNAUTHORIZED,
        1102,
    )
    .await;

    let ops = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":"fixture-ops","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let ops_access = ops["access_token"].as_str().unwrap();
    post(
        &client,
        &origin,
        "admin/auth/password:change",
        Some(ops_access),
        json!({"old":PASSWORD,"new":"new-password"}),
        StatusCode::FORBIDDEN,
        1103,
    )
    .await;
    let enrollment = post(
        &client,
        &origin,
        "admin/auth/mfa:enroll",
        Some(ops_access),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    assert!(enrollment["otpauth_uri"]
        .as_str()
        .unwrap()
        .starts_with("otpauth://totp/"));
    assert_eq!(enrollment["recovery_codes"].as_array().unwrap().len(), 10);
    let code = enrollment_totp(enrollment["otpauth_uri"].as_str().unwrap());
    post(
        &client,
        &origin,
        "admin/auth/mfa:verify",
        Some(ops_access),
        json!({"challenge_id":enrollment["challenge_id"], "totp":code}),
        StatusCode::OK,
        0,
    )
    .await;
    let challenge = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":"fixture-ops","password":PASSWORD}),
        StatusCode::UNAUTHORIZED,
        1104,
    )
    .await;
    let new_ops = post(
        &client, &origin, "admin/auth/mfa:verify", None,
        json!({"challenge_id":challenge["challenge_id"],"recovery_code":enrollment["recovery_codes"][0]}),
        StatusCode::OK, 0,
    ).await;
    assert!(new_ops["refresh_token"]
        .as_str()
        .unwrap()
        .starts_with("mpcr_"));

    server.kill().await.unwrap();
    captcha_handle.stop(true).await;
}
