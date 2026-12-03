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
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_types::{BigInt, Jsonb, Text, Uuid as SqlUuid},
};
use hmac::{Hmac, Mac};
use reqwest::StatusCode;
use serde_json::{json, Value};
use sha1::Sha1;
use uuid::Uuid;

const PASSWORD: &str = "fixture-console-password";

/// Creates real console accounts and a non-owner serving login.
fn fixture() -> (String, PgConnection, Uuid) {
    let url = pg_test_db::fresh_database_url_with_runner("console_runtime");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let writer = format!("console_runtime_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {writer} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app TO {writer};
         GRANT mp_audit_readonly TO {writer};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','Console','console.invalid');
         INSERT INTO mp_saas.tenant_domain (tenant_id,kind,domain,state,verify_token)
           VALUES ('{tenant}','console','console.invalid','active','fixture');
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
         (82,'00000000-0000-0000-0000-000000000000','fixture-ops','ops@fixture.invalid',$1,'operator'),
         (83,'{tenant}','fixture-staff','staff@fixture.invalid',$1,'tenant_staff')"
    )).bind::<Text, _>(hash).execute(&mut owner).unwrap();
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username(&writer).unwrap();
    runtime.set_password(None).unwrap();
    (runtime.to_string(), owner, tenant)
}

/// Reads the durable event at response time, with no asynchronous poll for its visibility.
fn audit_count(
    db: &mut PgConnection,
    tenant: Uuid,
    surface: &str,
    actor: &str,
    action: &str,
    outcome: i32,
) -> i64 {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }
    diesel::sql_query(
        "SELECT count(*) AS count FROM mp_audit.audit_log
        WHERE tenant_id=$1 AND surface=$2 AND actor_id=$3 AND action=$4
          AND after=$5 AND ip='127.0.0.1'::inet AND ua='console-audit-fixture'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(surface)
    .bind::<Text, _>(actor)
    .bind::<Text, _>(action)
    .bind::<Jsonb, _>(json!({"outcome":outcome}))
    .get_result::<Count>(db)
    .unwrap()
    .count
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
    if path.starts_with("tenant/") {
        request = request.header("host", "console.invalid");
    }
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
fn enrollment_totp(uri: &str, step_offset: i64) -> String {
    let uri = reqwest::Url::parse(uri).unwrap();
    let secret = uri
        .query_pairs()
        .find(|(key, _)| key == "secret")
        .unwrap()
        .1;
    let seed = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let counter = chrono::Utc::now().timestamp() / 30 + step_offset;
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
    let (database_url, mut audit_db, tenant) = fixture();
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
            ("AUDIT_BACKEND", "db"),
        ],
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .user_agent("console-audit-fixture")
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

    #[derive(QueryableByName)]
    struct PolicyCounts {
        #[diesel(sql_type = BigInt)]
        platform: i64,
        #[diesel(sql_type = BigInt)]
        synthetic_default: i64,
        #[diesel(sql_type = BigInt)]
        tenant_methods: i64,
    }
    let policies = diesel::sql_query(
        "SELECT count(*) FILTER (WHERE ptype='p' AND v1='*') AS platform,
                count(*) FILTER (WHERE (ptype='p' AND v1='default')
                     OR (ptype IN ('g','g2') AND v2='default')) AS synthetic_default,
                count(DISTINCT v2) FILTER (WHERE ptype='p' AND v1=$1::text AND v3='call') AS tenant_methods
         FROM public.casbin_rule",
    )
    .bind::<SqlUuid, _>(tenant)
    .get_result::<PolicyCounts>(&mut audit_db)
    .unwrap();
    assert!(policies.platform > 0);
    assert_eq!(policies.synthetic_default, 0);
    assert!(
        policies.tenant_methods > 0,
        "tenant had no policies before startup"
    );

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
    assert_eq!(
        audit_count(&mut audit_db, tenant, "dev", "81", "auth.login", 0),
        1
    );
    assert_eq!(
        audit_count(
            &mut audit_db,
            Uuid::nil(),
            "dev",
            "anonymous",
            "auth.login",
            1100
        ),
        6
    );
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
    audit_db.batch_execute(
        "CREATE FUNCTION mp_audit.fail_console_refresh_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'fixture rejects refresh audit'; END $$;
         CREATE TRIGGER fail_console_refresh_fixture BEFORE INSERT ON mp_audit.audit_log
           FOR EACH ROW WHEN (NEW.action = 'auth.refresh') EXECUTE FUNCTION mp_audit.fail_console_refresh_fixture();"
    ).unwrap();
    post(
        &client,
        &origin,
        "dev/auth/refresh",
        None,
        json!({"refresh_token":refresh}),
        StatusCode::SERVICE_UNAVAILABLE,
        1003,
    )
    .await;
    audit_db
        .batch_execute("DROP TRIGGER fail_console_refresh_fixture ON mp_audit.audit_log")
        .unwrap();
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
    assert_eq!(
        audit_count(&mut audit_db, tenant, "dev", "81", "auth.refresh", 0),
        1
    );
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
    let code = enrollment_totp(enrollment["otpauth_uri"].as_str().unwrap(), 0);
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

    let staff = post(
        &client,
        &origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        &client,
        &origin,
        "tenant/auth/refresh",
        None,
        json!({"refresh_token":staff["refresh_token"]}),
        StatusCode::OK,
        0,
    )
    .await;
    let setup = post(
        &client,
        &origin,
        "tenant/auth/mfa:enroll",
        staff["access_token"].as_str(),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    let uri = setup["otpauth_uri"].as_str().unwrap();
    let seconds_left = 30 - chrono::Utc::now().timestamp().rem_euclid(30);
    if seconds_left < 5 {
        tokio::time::sleep(Duration::from_secs(seconds_left as u64)).await;
    }
    let verified_staff = post(
        &client,
        &origin,
        "tenant/auth/mfa:verify",
        staff["access_token"].as_str(),
        json!({"challenge_id":setup["challenge_id"],"totp":enrollment_totp(uri,-1)}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        &client,
        &origin,
        "tenant/auth/mfa:disable",
        verified_staff["access_token"].as_str(),
        json!({"password":"wrong-password","totp":enrollment_totp(uri,0)}),
        StatusCode::UNAUTHORIZED,
        1100,
    )
    .await;
    let downgraded_staff = post(
        &client,
        &origin,
        "tenant/auth/mfa:disable",
        verified_staff["access_token"].as_str(),
        json!({"password":PASSWORD,"totp":enrollment_totp(uri,0)}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        &client,
        &origin,
        "tenant/auth/logout",
        downgraded_staff["access_token"].as_str(),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        &client,
        &origin,
        "admin/auth/refresh",
        None,
        json!({"refresh_token":new_ops["refresh_token"]}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        &client,
        &origin,
        "admin/auth/logout",
        new_ops["access_token"].as_str(),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;

    for (scope, surface, actor, actions) in [
        (tenant, "dev", "81", &["auth.logout"][..]),
        (
            tenant,
            "tenant",
            "83",
            &[
                "auth.login",
                "auth.refresh",
                "auth.logout",
                "auth.mfa.enroll",
                "auth.mfa.verify",
                "auth.mfa.disable",
            ][..],
        ),
        (
            Uuid::nil(),
            "admin",
            "82",
            &[
                "auth.login",
                "auth.refresh",
                "auth.logout",
                "auth.mfa.enroll",
                "auth.mfa.verify",
            ][..],
        ),
    ] {
        for action in actions {
            let expected =
                if surface == "admin" && matches!(*action, "auth.login" | "auth.mfa.verify") {
                    2
                } else {
                    1
                };
            assert_eq!(
                audit_count(&mut audit_db, scope, surface, actor, action, 0),
                expected,
                "{surface} {action}"
            );
        }
    }

    assert_eq!(
        audit_count(
            &mut audit_db,
            tenant,
            "tenant",
            "83",
            "auth.mfa.disable",
            1100
        ),
        1
    );
    for _ in 0..11 {
        post(&client,&origin,"dev/auth/login",None,
            json!({"username":"locked@fixture.invalid","password":"wrong-password","captcha":"fixture-accepted"}),
            StatusCode::UNAUTHORIZED,1100).await;
    }
    assert_eq!(
        audit_count(
            &mut audit_db,
            Uuid::nil(),
            "dev",
            "anonymous",
            "auth.login.locked",
            1100
        ),
        1
    );

    #[derive(QueryableByName)]
    struct AuditJson {
        #[diesel(sql_type = Text)]
        row: String,
    }
    let rows = diesel::sql_query(
        "SELECT to_jsonb(a)::text AS row FROM mp_audit.audit_log a WHERE action LIKE 'auth.%'",
    )
    .load::<AuditJson>(&mut audit_db)
    .unwrap();
    assert!(rows.iter().all(|entry| [
        PASSWORD,
        access,
        refresh,
        "fixture-accepted",
        "fixture-rejected",
        enrollment["recovery_codes"][0].as_str().unwrap(),
        enrollment["otpauth_uri"].as_str().unwrap(),
        "dev@fixture.invalid"
    ]
    .iter()
    .all(|secret| !entry.row.contains(secret))));

    server.kill().await.unwrap();
    captcha_handle.stop(true).await;
}
